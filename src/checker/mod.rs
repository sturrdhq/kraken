use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::ast::*;
use crate::names::REPORTED;
use crate::span::{Diagnostic, Span};
use crate::types::{
    CLayout, Closing, Conversion, EnumDef, FloatType, FnSig, FnType, FromSource, Gives, HOP, IntType, ItemsOp, LetterOp, ListOp,
    MAX_ARRAY_BYTES, NumberOp, REPLACE, SAME_PLACE, StructDef, TextOp, TotalOp, Type, TypeRegistry, UnionChange, UnionStep, VariantDef, bytes_view, has_unknown_ty, is_bytes, is_view,
    item_expected, pointee_expected,
};

mod answers;
mod borrows;
mod c_calls_back;
mod c_structs;
mod c_types;
mod closing;
pub(crate) mod closure_return;
mod closures;
mod calls;
mod chains;
mod consts;
mod decls;
mod defaults;
mod exprs;
mod generics;
mod hashable;
mod if_errors;
mod json;
mod json_fields;
mod json_own;
mod lending;
mod library;
mod limits;
mod lists;
mod fitting;
mod map_keys;
mod nothing;
mod numbers;
mod own_names;
mod quoted;
pub(crate) mod short_json;
mod stmts;
mod taken;
mod temporary;
mod traits;
mod unused_lines;
mod uses;
mod wording;
mod written;
#[cfg(test)]
mod stored_views;
#[cfg(test)]
pub(crate) mod tests;

use decls::{FromCheck, Impossible, ProgramChecker, check_array_size_limits, resolve_type_with_registry};
pub(crate) use calls::wants_view;
pub(crate) use fitting::TO_CALLER;
pub(crate) use json::type_in_impl;
pub(crate) use wording::WITHOUT_MUT;
use lending::{Origin, TakenFrom};
use map_keys::{check_map_keys, value_to_show, wrong_map_key};
use exprs::After;
pub(crate) use generics::bracket_types;
// For the language server, so hover works out types in the same order.
pub(crate) use generics::fits_several_types;
pub(crate) use generics::{replace_self, type_to_expr};
pub(crate) use generics::also_calls;
pub(crate) use json::{has_halves, is_codable};
pub(crate) use json_own::functions_of as json_functions_of;
use generics::{BodyKind, Findings, Named, Need, Templates, not_generic};
use quoted::{Values, becomes_str, gives_only_quoted, is_gone_after_block, known_so_far, points_to_text, quoted_fits, value_of};
use temporary::CHANGED_TEMPORARY;
pub(crate) use quoted::{copied_by, has_only_quoted, is_key_to_read};
pub(crate) use traits::{is_name_of, with_names};
pub(crate) use unused_lines::without_semicolon;
pub(crate) use wording::only_reads;
pub use uses::{block_reads, reads, stmts_read};
use uses::{Jump, NextUse, Search, Uses};
use wording::{
    BUILTIN_TYPES, Change, NONE_NEEDS_TYPE, OPEN_NONE, OptionalUse, Wanted, count, extra_ref, how_to_fit,
    how_to_meet, in_module_of, is_built_in_member, letter_too_large, letters_or_parts, listed, or_in_docs, or_similar,
    short, takes_no_self, takes_self, wrong_arguments,
};

/// Type-checks and safety-checks a parsed Kraken `Program`.
/// Returns the resolved `TypeRegistry` on success or all diagnostics on failure.
#[cfg(test)]
pub fn check(program: &Program) -> Result<TypeRegistry, Vec<Diagnostic>> {
    let (registry, diagnostics) = check_with_recovery(program);
    if diagnostics.is_empty() {
        Ok(registry)
    } else {
        Err(diagnostics)
    }
}

/// Checks a program and returns both the collected type registry and any diagnostics.
/// Its imports must be resolved already, as `Project::check` does.
pub fn check_with_recovery(program: &Program) -> (TypeRegistry, Vec<Diagnostic>) {
    let named = traits::with_names(program);
    let mut checker = ProgramChecker::default();
    checker.check_program(named.as_ref().unwrap_or(program));
    checker.drop_lost_calls();
    checker.diagnostics.iter_mut().for_each(traits::show_names);
    drop_consequences(&mut checker.diagnostics);
    let lost = checker.without_data.filter(|_| checker.diagnostics.is_empty());
    debug_assert!(lost.is_none(), "a lock without its data: {lost:?}");
    (checker.registry, checker.diagnostics)
}

/// Leaves out the mistakes that mention a type that couldn't be worked out. Its cause is in the list
/// too, and says more. Also leaves out the same mistake at the same place, because some types are worked
/// out twice. Never leaves the list empty.
pub fn drop_consequences(diagnostics: &mut Vec<Diagnostic>) {
    let mut seen = HashSet::new();
    diagnostics.retain(|d| seen.insert((d.span, d.message.clone())));
    let is_cause = |d: &Diagnostic| !d.mentions(REPORTED);
    if diagnostics.iter().any(is_cause) {
        diagnostics.retain(is_cause);
    }
}

/// True for the types that every program has, and for `void`.
pub(crate) fn is_builtin_type(name: &str) -> bool {
    IntType::from_name(name).is_some()
        || FloatType::from_name(name).is_some()
        || matches!(name, "char" | "bool" | "str" | "void")
}

/// True for the functions that every program has and cannot redefine.
pub(crate) fn is_builtin_function(name: &str) -> bool {
    matches!(name, "print" | "str" | "read_file")
}

/// Full name used by `names.rs` for built-in `assert` when a non-root module calls it
/// while the root module defines its own `fn assert`.
pub(crate) const BUILTIN_ASSERT: &str = "__builtin::assert";

type VarId = usize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MoveState {
    Available,
    Moved(Span),
    ConditionallyMoved(Span),
}

/// A field that was moved out of a variable: `[a, b]` for `p.a.b`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct MovedPart {
    path: Vec<String>,
    /// `Moved` or `ConditionallyMoved`.
    state: MoveState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct BorrowEntry {
    target: VarId,
    /// Inline struct field path from `target` (`[]` = whole variable).
    /// Stops at the first collection (`[T]`, `[T; N]`, `[K: V]`), optional unwrap, or indirect deref.
    fields: Vec<String>,
    /// True once the path crossed a collection/array element, optional/enum payload, or indirect deref. Also after a call
    /// that could make this a pointer to a part of the data at the path. Only without it, the names that follow are fields of
    /// the data at the path.
    deep: bool,
    /// True when the pointee of this borrow cannot hold any borrows (`!contains_borrow(pointee_ty)`).
    flat: bool,
    /// True ONLY for reborrow locks pointing at a `&mut` variable `r` (`&mut *r`, `&mut r.a`, `&r.a`),
    /// NOT for `&r` / `&mut r` taking the address of `r`'s own stack slot.
    from_mut_reborrow: bool,
    /// True if the data isn't in `target` itself, but behind a pointer kept there. `target` still
    /// stays locked, because changing it could change that pointer.
    through: bool,
    /// True if this can stand for two pointers or more, to separate parts of the data. A call that
    /// returns `Reader(text: &h.text, words: &mut h.words)` only says that both point into `h`.
    several: bool,
    /// The type of the value in which a call gave or stored these pointers, if that is known. It says
    /// what they can change: a `V` that points at `h` might only have a `&mut int` to it.
    came_in: Option<Rc<Type>>,
    /// How many values without a name lie on the way to this data. In `&V(text: &t)` it is one: the
    /// pointer leads to the new `V`, and only what is in there leads to `t`.
    in_new: u8,
    /// The new value that this points at, if it points at one. `target` is then `FnChecker::new_values`.
    new_value: Option<Rc<NewValue>>,
    /// The part of the value that holds this pointer, if that is known.
    held_in: Option<Rc<HeldIn>>,
    /// True if it is known that no `&` in the value points at this data or goes through it, so only a `&mut` does. For a
    /// lock, only what goes through it counts. See `what_can_move`.
    only_mut: bool,
    /// The call that this lock is there for, if it is there only because that call could have made a `&` out of a `&mut`, going
    /// by the types. See `what_can_move`.
    assumed: Option<Span>,
    mutable: bool,
    span: Span,
}

/// Where a pointer lies in a value of the type `ty`: somewhere in the field at `path`. Without it, or in a value of
/// another type, the pointer can be anywhere in the value.
///
/// The type alone doesn't make this right: a pointer can move within a value, and the type of a struct can be inside
/// itself. So a store always writes the type of the whole variable (`store_borrows_in`), whatever can move pointers makes
/// their paths shorter first (`can_be_moved_in`), and nothing gives a path to a pointer that can be anywhere.
#[derive(Debug, PartialEq, Eq)]
struct HeldIn {
    ty: Type,
    /// Never empty.
    path: Vec<String>,
}

impl HeldIn {
    fn new(ty: &Type, path: Vec<String>) -> Option<Rc<Self>> {
        (!path.is_empty()).then(|| Rc::new(Self { ty: ty.clone(), path }))
    }

    /// The field that both are in.
    fn common(a: Option<&Rc<Self>>, b: Option<&Rc<Self>>) -> Option<Rc<Self>> {
        let (a, b) = (a?, b?);
        if a == b {
            return Some(Rc::clone(a));
        }
        let same = a.path.iter().zip(&b.path).take_while(|(x, y)| x == y).count();
        (a.ty == b.ty).then(|| Self::new(&a.ty, a.path[..same].to_vec())).flatten()
    }
}

/// A value without a name. It is gone at the end of its statement.
#[derive(Debug, PartialEq, Eq)]
struct NewValue {
    ty: Type,
    /// How long it lives: one level less than the block it is made in.
    depth: usize,
}

/// The `from` that a function could have, see `FnChecker::note_choices`.
struct Choices {
    /// The function, without its type and module.
    name: String,
    ty: Type,
    /// For each source, what the result would borrow from.
    from: Vec<(String, Vec<BorrowEntry>)>,
}

impl BorrowEntry {
    /// The same borrow, for a pointer to the new value that has it.
    fn in_new(&self, mutable: bool, span: Span) -> Self {
        let in_new = self.in_new.saturating_add(1);
        Self { deep: true, in_new, held_in: None, mutable: self.mutable && mutable, span, ..self.clone() }
    }

    /// True if this points at a value without a name, or at something behind one.
    fn leads_to_new(&self) -> bool {
        self.in_new > 0 || self.new_value.is_some()
    }

    /// Lets this stand for the pointers of `other` too, which has the same place.
    fn add_pointers(&mut self, other: &Self) {
        self.several |= other.several;
        self.in_new = self.in_new.max(other.in_new);
        if self.came_in != other.came_in {
            self.came_in = None;
        }
        self.held_in = HeldIn::common(self.held_in.as_ref(), other.held_in.as_ref());
        self.only_mut &= other.only_mut;
        self.assumed = self.assumed.and(other.assumed);
    }

    /// The same lock, for a borrow that doesn't point at this data but goes through a pointer in it.
    fn lock_only(self) -> Self {
        Self {
            deep: true,
            from_mut_reborrow: true,
            ..self
        }
    }

    /// The lock that a `&` needs that goes through this data, or through what this locks.
    fn view(&self) -> Self {
        let lock = if self.is_way_to_other_data() { self.clone() } else { self.clone().lock_only() };
        Self { mutable: false, several: false, only_mut: false, assumed: None, ..lock }
    }

    /// The same borrow, kept in some other data. Then it is no longer the reborrow of a variable.
    fn kept(&self) -> Self {
        Self {
            from_mut_reborrow: false,
            through: self.through || self.from_mut_reborrow,
            ..self.clone()
        }
    }

    /// True for a `&mut` to this data. Other entries only lock a variable on the way to it.
    fn is_pointer_mut(&self) -> bool {
        self.mutable && self.points_at_target()
    }

    /// True if this points at the target's own data, which goes away with the target.
    fn points_at_target(&self) -> bool {
        !self.is_way_to_other_data()
    }

    /// True if this only locks the target, because the way to some other data goes through a pointer there.
    fn is_way_to_other_data(&self) -> bool {
        self.from_mut_reborrow || self.through
    }

    fn hits(&self, target: VarId, fields: &[String]) -> bool {
        self.target == target && paths_overlap(&self.fields, fields)
    }

    fn sub(
        &self,
        extra_fields: &[String],
        extra_deep: bool,
        extra_flat: bool,
        mutable: bool,
        span: Span,
    ) -> Self {
        let mut fields = self.fields.clone();
        if !self.deep {
            fields.extend_from_slice(extra_fields);
        }
        Self {
            target: self.target,
            fields,
            deep: self.deep || extra_deep,
            flat: self.flat || extra_flat,
            from_mut_reborrow: self.from_mut_reborrow,
            through: self.through,
            several: self.several,
            came_in: self.came_in.clone(),
            in_new: self.in_new,
            new_value: self.new_value.clone(),
            held_in: None,
            only_mut: false,
            assumed: None,
            mutable: self.mutable && mutable,
            span,
        }
    }

    /// The fields that lead from the variable `target` to this data. Empty for data that isn't in the variable itself.
    fn path_in_target(&self) -> &[String] {
        if self.through || self.new_value.is_some() { &[] } else { &self.fields }
    }

    /// Where in a value of the type `ty` this pointer lies. Empty if it can be anywhere.
    fn path_in(&self, ty: &Type) -> &[String] {
        self.held_in.as_ref().filter(|held| held.ty == *ty).map_or(&[], |held| &held.path)
    }

    /// The same pointer, in a value of the type `ty` that keeps the value of the type `part` in its field `path`.
    fn put_in(self, ty: &Type, path: &[String], part: &Type) -> Self {
        let held_in = HeldIn::new(ty, [path, self.path_in(part)].concat());
        Self { held_in, ..self }
    }
}

/// True if two paths can lead to the same data, or one to data inside the other.
///
/// `HOP` follows any pointer kept in the value before it, including the pointers in its fields. So
/// `*` (what a call may return from all of `w`) overlaps `a.*`, but `a.*` and `b.*` stay apart.
fn paths_overlap(mut a: &[String], mut b: &[String]) -> bool {
    loop {
        let names = |path: &[String]| path.iter().take_while(|step| *step != HOP).count();
        let (in_a, in_b) = (names(a), names(b));
        if a[..in_a].iter().zip(&b[..in_b]).any(|(x, y)| x != y) {
            return false;
        }
        if in_a == a.len() || in_b == b.len() {
            return true;
        }
        (a, b) = (&a[in_a + 1..], &b[in_b + 1..]);
    }
}

/// How many pointers the path of a parameter's data goes through.
fn hops(path: &[String]) -> usize {
    path.iter().filter(|step| *step == HOP).count()
}

/// Paths stop here, because recursive types would make them endless. A path with this many stands for everything from there
/// on, so whoever asks about one has to answer as if all of it were meant, and never "nothing is there".
const MAX_HOPS: usize = 3;

/// A loop is checked again and again until nothing changes. That always happens, but a program that
/// needs more rounds than this is refused, so that the check can't take forever.
const MAX_LOOP_ROUNDS: usize = 100;

fn same_borrow_entry(a: &BorrowEntry, b: &BorrowEntry) -> bool {
    a.deep == b.deep && same_but_for_deep(a, b)
}

fn same_but_for_deep(a: &BorrowEntry, b: &BorrowEntry) -> bool {
    a.target == b.target
        && a.fields == b.fields
        && a.flat == b.flat
        && a.from_mut_reborrow == b.from_mut_reborrow
        && a.through == b.through
        && a.mutable == b.mutable
        && a.new_value == b.new_value
}

/// For two entries with the same place: true if the same is known about their pointers.
fn same_pointers(a: &BorrowEntry, b: &BorrowEntry) -> bool {
    let is_known = |b: &BorrowEntry| (b.several, b.only_mut, b.assumed.is_some());
    is_known(a) == is_known(b) && a.came_in == b.came_in && a.held_in == b.held_in
}

/// Adds a borrow, which may be the one that is already there.
fn push_borrow_unique(list: &mut Vec<BorrowEntry>, entry: BorrowEntry) {
    match list.iter_mut().find(|e| same_borrow_entry(e, &entry)) {
        Some(e) => e.add_pointers(&entry),
        None => list.push(entry),
    }
}

/// Marks two `&mut` pointers that have the same place. They must go to separate parts of the data there,
/// so they don't have to point at the same type: `&mut h.list` and `&mut h.text`.
fn mark_two_pointers(a: &mut BorrowEntry, b: &mut BorrowEntry) {
    if a.is_pointer_mut() && b.is_pointer_mut() && a.target == b.target && a.fields == b.fields {
        a.several = true;
        b.several = true;
    }
}

/// Adds the borrows of another part of the same value.
fn combine_borrows(list: &mut Vec<BorrowEntry>, more: Vec<BorrowEntry>) {
    let before = list.len();
    for mut entry in more {
        list[..before].iter_mut().for_each(|old| mark_two_pointers(old, &mut entry));
        push_borrow_unique(list, entry);
    }
}

/// The entries of a pointer, for new pointers to what is behind it. Each of those can be a `&`.
fn for_new_pointers(mut borrows: Vec<BorrowEntry>) -> Vec<BorrowEntry> {
    borrows.iter_mut().for_each(|b| b.only_mut = false);
    borrows
}

fn dedup_borrows(list: &mut Vec<BorrowEntry>) {
    let mut out = Vec::with_capacity(list.len());
    for entry in list.drain(..) {
        push_borrow_unique(&mut out, entry);
    }
    *list = out;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlaceKind {
    DirectVar,
    Const,
    ThroughField,
    ThroughIndex,
    ThroughArrayIndex,
    ThroughDeref,
}

#[derive(Debug, Clone)]
struct PlaceInfo {
    /// Root local/parameter variable for borrow-locking (`None` only for deref/field/index of an anonymous temp).
    root: Option<VarId>,
    kind: PlaceKind,
    /// Inline struct field path from `root` (or from the dereferenced ref when `through_ref`).
    fields: Vec<String>,
    /// True once the place crossed a collection/array element, optional unwrap, or indirect deref.
    deep: bool,
    /// The path from the last pointer on, and if it is deep, where that pointer isn't in a variable itself:
    /// `lines` in `b.page.lines`. Then `fields` ends at the pointer.
    behind: Option<(Vec<String>, bool)>,
    /// True if this place dereferenced at least one `&T` or `&mut T` pointer.
    through_ref: bool,
    /// True if `root` is a direct `&mut T` variable dereferenced directly (`*q`, `q.a`, `q.a[i]`).
    deref_of_mut_var: bool,
    /// True if `root` is a direct `&T` variable dereferenced directly (`*s`, `s.a`, `s.a[i]`).
    deref_of_imm_var: bool,
    /// Pointee targets of the dereferenced ref when `through_ref` is true.
    ref_targets: Vec<BorrowEntry>,
    /// The data holding each `&mut` that was followed on the way here, apart from `root`. That data
    /// can change what this place reads, so a borrow of this place has to lock it as well. Data
    /// behind a `&` can't change, so following one empties this list.
    passed: Vec<BorrowEntry>,
    /// Whether mutating or taking `&mut` through this place is permitted.
    mutable: bool,
    /// True if this place is rooted at a top-level `const`.
    is_const: bool,
    /// Whether this place crossed an immutable `&T` pointer.
    through_immutable_ref: bool,
    /// Lifetime depth of the memory address of this place (for `&place` / `&mut place`).
    place_depth: usize,
    /// Invariant minimum target depth when writing through this place.
    write_depth: usize,
    /// Mutable variables whose contents are mutated when writing through this place.
    /// Borrows held by map keys inside this place (`m[k].f`): the key is read again when the
    /// place is written, so it must stay alive until then.
    key_borrows: Vec<BorrowEntry>,
    /// A struct with its own `close` that this place is a part of, if there is one. Nothing can be
    /// moved out of it, because `close` gets all of it.
    closer: Option<String>,
    /// Only there if this place is in a union of C. It is one pointer, because every place is copied often.
    unions: Option<Box<InUnions>>,
}

/// The unions of C that a place is in, and the way to it from each of them.
#[derive(Debug, Clone, Default)]
struct InUnions {
    ways: Vec<(String, Vec<UnionStep>)>,
}

impl PlaceInfo {
    /// The path from the last pointer on, and if it is deep.
    fn after_pointer(&self) -> (&[String], bool) {
        match &self.behind {
            Some((path, deep)) => (path, *deep),
            None => (&self.fields, self.deep),
        }
    }

    /// The same step from each union around this place.
    fn step_in_unions(&mut self, step: impl Fn() -> UnionStep) {
        if let Some(unions) = &mut self.unions {
            unions.ways.iter_mut().for_each(|(_, path)| path.push(step()));
        }
    }

    /// Goes on to a part that has no path of its own, such as an item of a list.
    fn go_deep(&mut self) {
        self.deep = true;
        if let Some((_, deep)) = &mut self.behind {
            *deep = true;
        }
    }

    /// True for `p.a`, where `p` is a `&mut` variable. It is always at the same place behind `p`.
    fn is_field_behind_mut(&self) -> bool {
        let only_fields = !self.deep && self.passed.is_empty() && self.key_borrows.is_empty();
        self.deref_of_mut_var && !self.through_immutable_ref && only_fields
    }

    /// True for a part of a new value that no variable holds, like `make().items`.
    fn is_temporary(&self) -> bool {
        self.root.is_none() && !self.through_ref && !self.is_const
    }
}

#[derive(Debug, Clone)]
struct ExprInfo {
    ty: Type,
    /// Read depth: shortest-lived borrow depth carried inside this value (`0` = static / caller / owned).
    value_depth: usize,
    /// Write depth: longest-lived target reachable through any `&mut` inside this value (`min` across branches).
    write_depth: usize,
    /// For `Type::Fallible`, error-channel lifetime and borrows metadata.
    err_depth: usize,
    err_borrows: Vec<BorrowEntry>,
    /// Root variables borrowed by this expression (propagated into local/returned borrow locks).
    borrowed_vars: Vec<BorrowEntry>,
    place: Option<PlaceInfo>,
    diverges: bool,
    /// For `&x`, how long the data `x` itself borrows lives. It can outlive `x`: a word taken from
    /// a parser's text is still good after the parser is gone.
    beyond_depth: Option<usize>,
    /// Set for a new value that closes itself and that nothing keeps yet (see `OpenTemp`).
    temp: Option<usize>,
    /// For a new closure, what the values that it gives lead to. Nobody can get at anything else behind it, unless they
    /// keep the closure itself.
    gives: Option<Box<closures::Gives>>,
}

impl ExprInfo {
    /// Leaves nothing of the value, after an error about it. Only whether it `diverges` stays.
    #[cold]
    #[inline(never)]
    fn become_error(&mut self) {
        *self = Self { diverges: self.diverges, ..Self::error() };
    }

    fn error() -> Self {
        Self {
            ty: Type::Error,
            value_depth: 0,
            write_depth: usize::MAX,
            err_depth: 0,
            err_borrows: Vec::new(),
            borrowed_vars: Vec::new(),
            place: None,
            diverges: false,
            beyond_depth: None,
            temp: None,
            gives: None,
        }
    }

    fn void() -> Self {
        Self {
            ty: Type::Void,
            ..Self::error()
        }
    }

    fn never() -> Self {
        Self {
            ty: Type::Never,
            diverges: true,
            ..Self::error()
        }
    }

    fn primitive(ty: Type) -> Self {
        Self {
            ty,
            ..Self::error()
        }
    }

    /// This value once the variables from `first_var` on are gone, because the block they are in has ended. It has to
    /// forget them right there: the next variables get the same ids. If the value points at something through such a
    /// variable, it also has an entry for what the variable pointed at.
    fn leave_block(mut self, first_var: VarId) -> Self {
        self.borrowed_vars.retain(|b| b.target < first_var);
        self.err_borrows.retain(|b| b.target < first_var);
        if let Some(gives) = &mut self.gives {
            gives.borrows.retain(|b| b.target < first_var);
        }
        self
    }
}

#[derive(Debug, Clone)]
struct VarInfo {
    name: String,
    ty: Type,
    is_mut: bool,
    /// The name in its declaration.
    decl_span: Span,
    /// Lexical block depth where this variable's stack slot lives (`1` for parameters, `2+` for body/inner blocks).
    declared_depth: usize,
    /// Read depth: shortest-lived borrow depth carried inside this variable's value.
    value_depth: usize,
    /// Write depth: longest-lived target reachable through any `&mut` stored in this variable.
    write_depth: usize,
    move_state: MoveState,
    /// The fields that were moved out of it. The rest can still be used.
    moved_parts: Vec<MovedPart>,
    /// The `id`s of the locks that went through the pointer in this variable, before it got another one.
    /// They don't count any more. This is here, and not in the locks, because it can be different on
    /// every path.
    ended_locks: Vec<usize>,
    /// Active borrows held by this variable (released when this variable is no longer used).
    holds_borrows: Vec<BorrowEntry>,
    /// For a parameter's stand-in: what this function stored in the caller's data, and where. It
    /// never shrinks, because the caller can still see it after the function returns.
    stored: Stored,
    /// True if this variable has been shadowed or its branch scope ended.
    shadowed: bool,
    /// True once the block it is in has ended.
    gone: bool,
    /// What it does with its pointers when it closes itself at the end of its block. That is a use,
    /// so until then the data they point at has to stay as it is.
    closing: Closing,
}

impl VarInfo {
    /// A variable that no program can name.
    fn hidden(name: &str) -> Self {
        Self {
            name: name.to_string(),
            ty: Type::Void,
            is_mut: false,
            decl_span: Span::default(),
            declared_depth: 0,
            value_depth: 0,
            write_depth: 0,
            move_state: MoveState::Available,
            moved_parts: Vec::new(),
            ended_locks: Vec::new(),
            holds_borrows: Vec::new(),
            stored: Stored::default(),
            shadowed: false,
            gone: false,
            closing: Closing::Nothing,
        }
    }

    /// True if this variable may still hold a value that uses its pointers when it closes.
    fn still_closes(&self) -> bool {
        self.closing != Closing::Nothing && !self.gone && !matches!(self.move_state, MoveState::Moved(_))
    }

    /// Changes whenever something is added to the pointers in this variable, or to what is known about
    /// them. Nothing is ever taken away while a call is checked, so equal counts mean equal pointers.
    fn known_pointers(&self) -> (usize, usize, usize, usize, usize) {
        let entries = || self.holds_borrows.iter().chain(self.stored.entries());
        let several = entries().filter(|b| b.several).count();
        let mixed = entries().filter(|b| b.came_in.is_none()).count();
        let placed: usize = entries().filter_map(|b| b.held_in.as_ref()).map(|held| held.path.len()).sum();
        (self.value_depth, entries().count(), several, mixed, placed)
    }

    /// True if closing this variable can change data that pointers made through it lead to.
    fn closing_changes(&self) -> bool {
        self.closing.changes() && self.still_closes()
    }

    /// Copies what happened to the same variable in `other`, before `merge_moves` adds other paths.
    fn start_moves_as(&mut self, other: &Self) {
        self.ended_locks.clone_from(&other.ended_locks);
        self.move_state = other.move_state;
        self.moved_parts.clone_from(&other.moved_parts);
        self.closing = other.closing;
    }

    /// A moved part that `path` is in, or that is in the value at `path`.
    fn moved_part(&self, path: &[String]) -> Option<&MovedPart> {
        self.moved_parts.iter().find(|part| part.path.starts_with(path) || path.starts_with(&part.path))
    }

    /// The paths that are certainly moved.
    fn gone_paths(&self) -> Vec<&[String]> {
        let is_gone = |part: &&MovedPart| matches!(part.state, MoveState::Moved(_));
        self.moved_parts.iter().filter(is_gone).map(|part| part.path.as_slice()).collect()
    }
}

/// A variable in a copy of all variables. The copies share it for as long as nothing changes it in one of them: each branch
/// and each round of a loop needs some, and in a large function only a few variables change there.
#[derive(Debug, Clone)]
struct SharedVar(Rc<VarInfo>);

impl SharedVar {
    fn new(var: VarInfo) -> Self {
        Self(Rc::new(var))
    }

    fn is_same(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    /// True if nothing has to be done to merge it with `other`, because both are the same. Two entries of one pointer
    /// become one when they are merged.
    fn stays_as(&self, other: &Self) -> bool {
        let is_single = |list: &[BorrowEntry]| {
            list.iter().enumerate().all(|(i, b)| !list[..i].iter().any(|before| same_borrow_entry(before, b)))
        };
        self.is_same(other) && is_single(&self.holds_borrows) && self.stored.places.iter().all(|(_, entries)| is_single(entries))
    }
}

impl std::ops::Deref for SharedVar {
    type Target = VarInfo;

    fn deref(&self) -> &VarInfo {
        &self.0
    }
}

impl std::ops::DerefMut for SharedVar {
    fn deref_mut(&mut self) -> &mut VarInfo {
        Rc::make_mut(&mut self.0)
    }
}

/// A new value that closes itself, while nothing keeps it. It closes at the end of the statement, so
/// what it borrows stays locked until then.
#[derive(Debug, Clone)]
struct OpenTemp {
    id: usize,
    value: ClosingValue,
    err_depth: usize,
}

/// A value that closes itself.
#[derive(Debug, Clone)]
struct ClosingValue {
    /// Its type, or the types of the parts that are left to close.
    types: Vec<Type>,
    borrows: Vec<BorrowEntry>,
    /// How long the pointers in it live. While a new value is only read in place they count as
    /// shorter, if closing it can change what they point at.
    value_depth: usize,
    /// Where it is kept, if it isn't a new value.
    place: Option<PlaceInfo>,
}

impl ClosingValue {
    fn new(info: &ExprInfo) -> Self {
        Self {
            types: vec![info.ty.clone()],
            borrows: info.borrowed_vars.clone(),
            value_depth: info.value_depth,
            place: info.place.clone(),
        }
    }
}

/// How the variables that are about to go away are left.
#[derive(Clone, Copy)]
enum Way {
    /// The end of a block.
    End,
    /// `return`, `fail`, `try`, or the end of the function.
    Out,
}

/// The borrows that a function stored in the data behind one of its parameters.
#[derive(Debug, Clone, Default)]
struct Stored {
    /// Each path is there once, with at least one borrow. A path to the data they were stored in is like
    /// `BorrowEntry::fields`.
    places: Vec<(Vec<String>, Vec<BorrowEntry>)>,
}

impl Stored {
    fn entries(&self) -> impl Iterator<Item = &BorrowEntry> {
        self.places.iter().flat_map(|(_, entries)| entries)
    }

    fn at(&self, path: &[String]) -> &[BorrowEntry] {
        self.places.iter().find(|(at, _)| at == path).map_or(&[], |(_, entries)| entries)
    }

    /// The borrows at `path`, for adding one there.
    fn place(&mut self, path: &[String]) -> &mut Vec<BorrowEntry> {
        let known = self.places.iter().position(|(at, _)| at == path);
        let at = known.unwrap_or_else(|| {
            self.places.push((path.to_vec(), Vec::new()));
            self.places.len() - 1
        });
        &mut self.places[at].1
    }

    /// After a call that could change the pointers at `path`: each can point at a part of its data now.
    fn can_be_parts(&mut self, path: &[String]) {
        for (_, entries) in self.places.iter_mut().filter(|(at, _)| paths_overlap(at, path)) {
            let before = std::mem::take(entries);
            before.into_iter().for_each(|b| push_borrow_unique(entries, BorrowEntry { deep: true, ..b }));
        }
    }

    /// Adds those of `other` that point at a variable below `end`.
    fn add_all(&mut self, other: &Self, end: VarId) {
        for (at, entries) in &other.places {
            let mut entries = entries.iter().filter(|b| b.target < end).peekable();
            if entries.peek().is_some() {
                let place = self.place(at);
                entries.for_each(|b| push_borrow_unique(place, b.clone()));
            }
        }
    }

    fn keep_below(&mut self, end: VarId) {
        self.places.iter_mut().for_each(|(_, entries)| entries.retain(|b| b.target < end));
        self.places.retain(|(_, entries)| !entries.is_empty());
    }

    fn is_same(&self, other: &Self) -> bool {
        let has = |list: &[BorrowEntry], b: &BorrowEntry| {
            list.iter().any(|e| same_borrow_entry(e, b) && same_pointers(e, b))
        };
        let same_place = |(at, entries): &(Vec<String>, Vec<BorrowEntry>)| {
            let own = self.at(at);
            own.len() == entries.len() && entries.iter().all(|b| has(own, b))
        };
        self.places.len() == other.places.len() && other.places.iter().all(same_place)
    }
}

#[derive(Debug, Clone)]
struct ScopedLock {
    /// No two locks of a function have the same number.
    id: usize,
    entry: BorrowEntry,
    in_call: bool,
    /// For what a `for` loop goes over: where the loop is in `remaining_scopes`.
    of_loop: Option<usize>,
}

/// How much a statement had locked, waiting and pinned at some moment (see `FnChecker::held`).
#[derive(Debug, Clone, Copy)]
struct Held {
    locks: usize,
    waiting: usize,
    pinned: usize,
}

#[derive(Debug, Default)]
struct LoopFrame {
    break_states: Vec<Vec<SharedVar>>,
    continue_states: Vec<Vec<SharedVar>>,
    /// The first variable that belongs to one round of the loop.
    first_var: VarId,
    /// The first new value that belongs to it, and the first argument (see `waiting`).
    first_temp: usize,
    first_waiting: usize,
    /// How many entries of `remaining_scopes` still matter for the next round.
    scopes: usize,
}

#[derive(Clone, Copy)]
struct RemainingScope<'a> {
    block_depth: usize,
    remaining: &'a [Stmt],
    /// Present for loop bodies: any outer variable used anywhere in the loop stays live across iterations.
    loop_depth: Option<usize>,
    loop_stmts: Option<&'a [Stmt]>,
    loop_cond: Option<&'a Expr>,
    /// True for the body of a closure. A `return` in it ends one round, and what comes after the closure still runs.
    /// So whoever follows a `Jump::Return` from the inner scopes to the outer ones has to stop here.
    is_closure: bool,
}

// =============================================================================
// Per-function type, ownership, borrow-lock, and block-depth lifetime checker
// =============================================================================

struct FnChecker<'a> {
    registry: &'a TypeRegistry,
    answers: answers::TypeAnswers,
    fn_name: String,
    /// The same without its type and the types in brackets: `add` for `Stack[i64].add`.
    short_name: String,
    /// The signature being checked. Missing only when its declaration was already rejected.
    sig: Option<Rc<FnSig>>,
    return_type: Type,
    error_type: Option<Type>,
    diagnostics: Vec<Diagnostic>,
    /// Where each of the first `reported_len` diagnostics is in the list. If one was taken back, the place
    /// is out of date.
    reported: HashMap<Span, HashMap<String, usize>>,
    reported_len: usize,

    /// Append-only table of all variables declared in this function, indexed by `VarId`.
    vars: Vec<SharedVar>,
    /// The value in every `let` so far, by the place of the variable's name.
    first_values: HashMap<Span, &'a Expr>,
    /// The names of the variables that were made with a type, as in `let n: int = 1`, and the place of that type.
    with_type: HashMap<Span, Span>,
    /// The names of the variables that were compared with `none`, as in `if n != none`.
    asked_for_none: HashSet<Span>,
    /// The value in the last `if let` or in front of the last `else`.
    unwraps: Option<Span>,
    /// The longest calculation such as `a + b + c` that the checker is in.
    sum: Option<&'a Expr>,
    /// The type of the statement that was checked last, if it was an expression.
    last_type: Type,
    /// Each block that gets to its end in a function with a result, and the type of its last line.
    open_ends: HashMap<Span, Type>,
    /// Each `*x` that is given to a generic function with a `&T` there. Nothing says which type `T` is while it is checked.
    stars_for_reads: HashSet<Span>,
    /// What the variables of loops, `if let` and `when` come from, by the place of the name.
    taken_from: HashMap<Span, TakenFrom<'a>>,
    /// What a result could borrow from if its function had a `from`, by the place of the call.
    choices: HashMap<Span, Choices>,
    /// Stack of lexical scopes mapping variable name -> `VarId`.
    scopes: Vec<HashMap<String, VarId>>,
    /// The first variable of each of those scopes.
    scope_starts: Vec<VarId>,
    /// What was held when each of those scopes started. A block can be in the middle of a statement:
    /// `f(&xs[0], { 0 }, change(&mut xs))`.
    held_outside: Vec<Held>,
    /// Active lexical block depth (`1` = params frame, `2` = fn body, `3+` = nested blocks).
    block_depth: usize,
    /// Recorded `break` and `continue` states for active loops.
    loop_frames: Vec<LoopFrame>,
    /// How many loops are around the `while` whose condition is being checked. A `break` can't leave one of them there.
    condition_at: Option<usize>,
    /// Temporary locks held by `for` loops, multi-arg calls, and two-phase mutations.
    scoped_locks: Vec<ScopedLock>,
    next_lock: usize,
    /// The new values in this statement that close at its end.
    open_temps: Vec<OpenTemp>,
    /// The block of the `let .. else` that is being checked, and the first temporary value of its statement.
    let_else: Option<(Span, usize)>,
    /// The `if` in `if let x = f(); x > 5 { .. }`, if nothing handles the error of `f`, and that has been reported.
    failed_condition: Option<Span>,
    /// The variable that a closure is for, while that is checked: the `f` of `let f = |x: int| ..`.
    named_closure: Option<String>,
    /// How many of those there have been.
    temp_count: usize,
    /// Arguments and parts of a new value that are worked out already, while the others are not. If
    /// one of the others leaves the function, these close.
    waiting: Vec<ClosingValue>,
    /// Pointer variables that the statement goes through to its target, while the new value or the
    /// arguments are worked out. They can't point somewhere else before it is done.
    pinned: Vec<VarId>,
    /// Set for the `p.a` of `p.a.b`: only the whole path has to be there, not everything in `p.a`.
    path_goes_on: bool,
    /// The next expression is only read, so its text isn't copied: see `check_read`.
    only_reads: bool,
    /// The next expression has to be a number, so a pointer to one is read: see `check_number`.
    needs_number: bool,
    /// The name in the call that is being checked, if it is the value of a `try` or stands right before an `else`.
    call_before_else: Option<(Span, After)>,
    /// The expression that is a statement of its own right now, so nothing uses its value.
    statement: Option<Span>,
    /// Where in its block the statement stands that is checked now.
    line: unused_lines::Line,
    /// Lines that are only a value that the function could give back. They are reported only if the function can't get
    /// to its end, because otherwise the error that a `return` is missing says it better.
    kept_values: Vec<Diagnostic>,
    /// Where the operator is at the start of a line that gets the error that it does nothing, as the end of the line
    /// before. A `*` there is that of a product then, so it isn't an error that there is no pointer behind it. And a
    /// `||` there is that of a condition, so its closure is never kept, and what it can't take along doesn't count.
    line_start: Option<usize>,
    /// The last line of an `else` block that has to give a value. If it ends with `;`, the block has an error of its own.
    else_value_end: Option<Span>,
    /// What is closing right now, for error messages.
    closing_now: Option<String>,
    /// Stack of remaining statements in active enclosing blocks for exact NLL last-use checking.
    remaining_scopes: Vec<RemainingScope<'a>>,
    /// The body being checked, and which of its statements mention a name. That is only worked out if a
    /// variable holds a pointer.
    body: Option<&'a Block>,
    uses: OnceCell<Uses<'a>>,
    /// See `ProgramChecker::without_data`.
    without_data: RefCell<Option<String>>,
    /// Spans of already-finished conditions and inactive sibling branches skipped during NLL liveness scans.
    skip_spans: Vec<Span>,
    /// A hidden variable that stands for the caller's data. It holds every borrow stored through a
    /// `&mut` parameter, because the caller can still use those after this function returns.
    caller_var: VarId,
    /// A hidden variable that stands for all values without a name.
    new_values: VarId,
    /// One hidden variable per parameter, in order, right after the parameters. Each stands for the
    /// caller's data that the parameter points at, so a borrow can be traced back to where it came
    /// from and compared with `from`. They never lock anything.
    ///
    /// The first entry has the parameters of this function. After it come those of each closure around what is being
    /// checked, and `sig` has all of them in the same order.
    params: Vec<closures::Params>,
    /// The closures around what is being checked, the innermost one last.
    closures: Vec<closures::Around>,
    /// What a closure has to fit in a call of a generic function, as far as that is known. None if the function doesn't
    /// take a closure there.
    closure_types: HashMap<Span, Option<Type>>,
    /// The bodies of the closures that run exactly once, before the call that they are written in is over.
    runs_once: HashSet<Span>,
    /// The closures that C gets with a `void *`.
    given_to_c: HashSet<Span>,
    /// Where the `*f` of a `&*f` or `&mut *f` is that is being checked, and whether it is a `&mut`.
    lends_closure: Option<(bool, Span)>,
    /// The state each loop settled on when it was last checked, by where its body starts.
    settled_loops: HashMap<usize, Vec<SharedVar>>,

    templates: &'a Templates<'a>,
    /// What each type parameter stands for in this version.
    env: &'a HashMap<String, Type>,
    kind: BodyKind,
    /// The limits of the type parameters in this function.
    limits: &'a [crate::types::Limit],
    findings: Findings,
    /// Generic code this function uses that isn't written out yet. If there is any, the function is
    /// checked again afterwards.
    needs: Vec<Need>,
    /// True if `check_own_names` has to know what this version leads to.
    two_names: bool,
    /// The types that `note_closing` has seen.
    closing: HashSet<Type>,
    /// The type of each argument that was looked at to work out a type parameter.
    probed: HashMap<Span, (Type, bool)>,
    /// What `is_right_as` has found out.
    tried: HashMap<short_json::Question, bool>,
    /// The type parameters of the function that is called right now that a closure can make nothing, see `nothing`.
    open_results: Vec<String>,
    /// The type parameters of that function that are a `Json` if only a closure would say what they are, see `short_json`.
    json_results: Vec<String>,
    /// Inside of a value that becomes a `Json`, and only there, it is noted which calls give something that closes itself.
    in_json: bool,
    /// The bodies of the closures that can give nothing, although nobody has said yet what they give.
    can_give_nothing: HashSet<Span>,
    /// The bodies of the closures that own what they use and whose place doesn't say whether they give a value.
    open_closures: HashSet<Span>,
    /// The bodies of the closures in a call whose value nobody uses, see `closure_return`.
    in_unused_calls: HashSet<Span>,
    /// The function that a call gets and that gives nothing, so that the call gives nothing either. The key is the place
    /// of the name in front of the brackets.
    gives_nothing_because: HashMap<Span, Span>,
    /// The same for one that can't fail.
    cannot_fail_because: HashMap<Span, Span>,
    /// Whether this is a version of a generic function where one of the types is nothing.
    has_nothing: bool,
    /// Where the signature of the function in each call is, for calls that can fail or that give nothing.
    callees: HashMap<Span, crate::types::SigPlaces>,
    /// True inside the arguments of a call that can't be checked itself.
    in_open_call: bool,
    /// True once a literal decided a type parameter.
    guessed: bool,
    /// True inside an `auto fn close(self)`.
    closes_self: bool,
}

impl<'a> FnChecker<'a> {
    fn new(
        registry: &'a TypeRegistry,
        templates: &'a Templates<'a>,
        env: &'a HashMap<String, Type>,
        kind: BodyKind,
        decl: &FnDecl,
    ) -> Self {
        let mut dummy_diags = Vec::new();
        let return_type = decl
            .return_type
            .as_ref()
            .map(|t| resolve_type_with_registry(registry, t, true, &mut dummy_diags))
            .unwrap_or(Type::Void);
        let error_type = decl
            .error_type
            .as_ref()
            .map(|t| resolve_type_with_registry(registry, t, false, &mut dummy_diags));

        let mut checker = Self {
            registry,
            answers: answers::TypeAnswers::default(),
            fn_name: decl.key(),
            short_name: decl.name.name.split('[').next().unwrap_or_default().to_string(),
            sig: registry.functions.get(&decl.key()).cloned().map(Rc::new),
            return_type,
            error_type,
            diagnostics: Vec::new(),
            reported: HashMap::new(),
            reported_len: 0,
            vars: Vec::new(),
            first_values: HashMap::new(),
            with_type: HashMap::new(),
            asked_for_none: HashSet::new(),
            unwraps: None,
            sum: None,
            last_type: Type::Void,
            open_ends: HashMap::new(),
            stars_for_reads: HashSet::new(),
            taken_from: HashMap::new(),
            choices: HashMap::new(),
            scopes: vec![HashMap::new()],
            scope_starts: vec![0],
            held_outside: Vec::new(),
            block_depth: 1,
            loop_frames: Vec::new(),
            condition_at: None,
            scoped_locks: Vec::new(),
            next_lock: 0,
            open_temps: Vec::new(),
            let_else: None,
            failed_condition: None,
            named_closure: None,
            temp_count: 0,
            waiting: Vec::new(),
            pinned: Vec::new(),
            path_goes_on: false,
            only_reads: false,
            needs_number: false,
            call_before_else: None,
            statement: None,
            line: unused_lines::Line::First,
            kept_values: Vec::new(),
            line_start: None,
            else_value_end: None,
            closing_now: None,
            remaining_scopes: Vec::new(),
            body: None,
            uses: OnceCell::new(),
            without_data: RefCell::default(),
            skip_spans: Vec::new(),
            settled_loops: HashMap::new(),
            templates,
            env,
            kind,
            limits: registry.written_from.get(&decl.key()).map_or(&[], |template| registry.limits_in(template)),
            findings: Findings::default(),
            needs: Vec::new(),
            two_names: false,
            closing: HashSet::new(),
            probed: HashMap::new(),
            tried: HashMap::new(),
            open_results: Vec::new(),
            json_results: Vec::new(),
            in_json: false,
            can_give_nothing: HashSet::new(),
            open_closures: HashSet::new(),
            in_unused_calls: HashSet::new(),
            gives_nothing_because: HashMap::new(),
            cannot_fail_because: HashMap::new(),
            has_nothing: env.values().any(|ty| *ty == Type::Void),
            callees: HashMap::new(),
            in_open_call: false,
            guessed: false,
            closes_self: decl.is_auto,
            caller_var: 0,
            new_values: 0,
            params: vec![closures::Params { first: 0, count: decl.params.len() }],
            closures: Vec::new(),
            closure_types: HashMap::new(),
            runs_once: HashSet::new(),
            given_to_c: HashSet::new(),
            lends_closure: None,
        };

        // Parameters live on the function's stack frame (`declared_depth = 1`),
        // while any borrows/pointers inside them point to caller data (`value_depth = 0`, `write_depth = 0`).
        for p in &decl.params {
            let mut p_diags = Vec::new();
            let ty = resolve_type_with_registry(registry, &p.ty, false, &mut p_diags);
            let id = checker.vars.len();
            let holds_borrows = closures::first_borrows(registry, &ty, decl.params.len() + id, p.span);
            let mut closers = registry.closers(&ty);
            if decl.is_auto
                && let Type::Struct(name) = &ty
            {
                // It is closed already: only its fields still go away.
                closers.remove(name);
            }
            checker.vars.push(SharedVar::new(VarInfo {
                name: p.name.name.clone(),
                closing: registry.closing(&ty, &closers),
                gone: false,
                ty,
                is_mut: false,
                decl_span: p.name.span,
                declared_depth: 1,
                value_depth: 0,
                write_depth: 0,
                move_state: MoveState::Available,
                moved_parts: Vec::new(),
                ended_locks: Vec::new(),
                holds_borrows,
                stored: Stored::default(),
                shadowed: false,
            }));
            checker.scopes[0].insert(p.name.name.clone(), id);
        }
        for id in 0..decl.params.len() {
            let mut stand_in = VarInfo::clone(&checker.vars[id]);
            stand_in.declared_depth = 0;
            stand_in.closing = Closing::Nothing;
            stand_in.holds_borrows = Vec::new();
            checker.vars.push(SharedVar::new(stand_in));
        }

        checker.caller_var = checker.vars.len();
        checker.vars.push(SharedVar::new(VarInfo::hidden("the caller's data")));
        checker.new_values = checker.vars.len();
        checker.vars.push(SharedVar::new(VarInfo::hidden("a new value")));

        checker
    }

    /// An error with a code. In generic code, only the code tells whether it is one for every type.
    fn mistake(&mut self, code: &'static str, msg: impl Into<String>, span: Span) {
        self.report(Diagnostic::error(msg, span).with_code(code));
    }

    fn report(&mut self, diagnostic: Diagnostic) {
        // Avoid duplicating the exact same diagnostic on loop fixed-point re-checks.
        match self.same_error(&diagnostic.message, diagnostic.span) {
            None => self.diagnostics.push(diagnostic),
            // Two checks can find one mistake, and only one of them can know what to do about it.
            Some(i) if self.diagnostics[i].help.is_none() => {
                (self.diagnostics[i].help, self.diagnostics[i].change) = (diagnostic.help, diagnostic.change);
            }
            Some(_) => {}
        }
    }

    /// Reports what `make` gives. For the functions that call themselves: each value in them needs room on the stack in
    /// every step, without optimization also if this step has no mistake.
    #[cold]
    #[inline(never)]
    fn report_made(&mut self, make: impl FnOnce(&Self) -> Diagnostic) {
        let found = make(self);
        self.report(found);
    }

    /// Where the same error already is in `diagnostics`.
    fn same_error(&mut self, message: &str, span: Span) -> Option<usize> {
        let is_there = |i: usize, message: &str, span: Span| {
            self.diagnostics.get(i).is_some_and(|d| d.span == span && d.message == message)
        };
        for (i, d) in self.diagnostics.iter().enumerate().skip(self.reported_len) {
            let place = self.reported.entry(d.span).or_default();
            if !place.get(&d.message).is_some_and(|old| is_there(*old, &d.message, d.span)) {
                place.insert(d.message.clone(), i);
            }
        }
        self.reported_len = self.diagnostics.len();
        let known = *self.reported.get(&span)?.get(message)?;
        is_there(known, message, span).then_some(known)
    }

    /// Takes back the last error at `span` with one of these codes, because another one says more about the same mistake.
    /// Where a generic function is checked by itself, that other one can be left out, because it has a `T` in it.
    fn take_back(&mut self, span: Span, codes: &[&str]) {
        if self.kind == BodyKind::Alone {
            return;
        }
        let is_it = |d: &Diagnostic| d.span == span && d.code.is_some_and(|code| codes.contains(&code));
        if let Some(i) = self.diagnostics.iter().rposition(is_it) {
            self.diagnostics.remove(i);
            self.reported_len = self.reported_len.min(i);
        }
    }

    /// Takes back the errors that came after the first `before`.
    fn take_errors_after(&mut self, before: usize) -> Vec<Diagnostic> {
        self.reported_len = self.reported_len.min(before);
        self.diagnostics.split_off(before)
    }

    fn resolve_value_type(&mut self, te: &TypeExpr) -> Type {
        let ty = resolve_type_with_registry(self.registry, te, false, &mut self.diagnostics);
        check_array_size_limits(self.registry, &ty, te.span, &mut self.diagnostics);
        check_map_keys(self.registry, &ty, te, &mut self.diagnostics);
        // One version of generic code can't have more mistakes here than the code by itself.
        let impossible = match self.kind {
            BodyKind::Ordinary => Impossible::Refuse,
            BodyKind::Alone => Impossible::RefuseIfCertain,
            BodyKind::Version => return ty,
        };
        let mut check = FromCheck::new(self.registry, impossible, &self.fn_name);
        check.check_type(te);
        check.found.into_iter().for_each(|d| self.report(d));
        ty
    }

    fn lookup_var(&self, name: &str) -> Option<VarId> {
        self.lookup_var_at(name, self.scopes.len())
    }

    /// The variable that `name` means in the block at `block_depth`, which is this one or one
    /// around it.
    fn lookup_var_at(&self, name: &str, block_depth: usize) -> Option<VarId> {
        let around = &self.scopes[..block_depth.min(self.scopes.len())];
        around.iter().rev().find_map(|scope| scope.get(name).copied())
    }

    fn define_var(
        &mut self,
        name: &Ident,
        ty: Type,
        is_mut: bool,
        value_depth: usize,
        write_depth: usize,
        mut holds_borrows: Vec<BorrowEntry>,
    ) -> VarId {
        let Ident { name, span } = name.clone();
        self.add_views(&ty, &mut holds_borrows);
        if let Some(old_id) = self.lookup_var(&name)
            && self.vars[old_id].declared_depth == self.block_depth
        {
            // Keep `old_id.holds_borrows` intact until `release_dead_borrows()` confirms
            // no live reference still points to the shadowed stack slot.
            self.vars[old_id].shadowed = true;
        }
        let id = self.vars.len();
        self.vars.push(SharedVar::new(VarInfo {
            name: name.clone(),
            closing: self.registry.closing_of(&ty),
            gone: false,
            ty,
            is_mut,
            decl_span: span,
            declared_depth: self.block_depth,
            value_depth,
            write_depth,
            move_state: MoveState::Available,
            moved_parts: Vec::new(),
            ended_locks: Vec::new(),
            holds_borrows,
            stored: Stored::default(),
            shadowed: false,
        }));
        self.scopes.last_mut().unwrap().insert(name, id);
        id
    }

    fn push_scope(&mut self) {
        self.block_depth += 1;
        self.scopes.push(HashMap::new());
        self.scope_starts.push(self.vars.len());
        self.held_outside.push(self.held());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
        let first = self.scope_starts.pop().unwrap_or(0);
        // Most blocks have no variable of their own, and then nothing can name one.
        if first < self.vars.len() {
            leave_out_from(&mut self.vars, first);
        }
        for v in self.vars.iter_mut().skip(first) {
            v.holds_borrows.clear();
            v.shadowed = true;
            v.gone = true;
        }
        if let Some(outside) = self.held_outside.pop() {
            self.unlock_to(outside);
        }
        self.block_depth = self.block_depth.saturating_sub(1);
    }
}

/// Data that is found by following the pointers in a value.
struct Reached {
    borrow: BorrowEntry,
    /// The variable that keeps the pointer to it, if `is_new`.
    kept_by: Option<VarId>,
    /// True if a `&mut` to it is kept there, and not only a `&`.
    is_mut: bool,
    /// True if a `&` to it can be kept somewhere on the way. Also for a lock on the way to other data, whatever is kept.
    is_view: bool,
    /// True only if there can be a `&` that points at this data itself, or at something it is kept in.
    has_view: bool,
    /// How long the data lives that the pointer to it is kept in.
    depth: usize,
    /// True if this function put the pointer there, and the value leads to it. The others were already
    /// in the caller's data, or are next to a pointer that the value was made from.
    is_new: bool,
}

/// Something that a call can store in data of some type.
struct Moved {
    /// Where it is in the list of everything the call can reach.
    from: usize,
    entry: BorrowEntry,
    is_new: bool,
    /// True if only what is behind it can be stored, so that it only locks the way to that.
    only_lock: bool,
    /// True for the lock that a `&` needs, next to the mutable entry for the same data.
    is_view: bool,
    /// See `could_point_back`. Most of them are never asked.
    points_back: OnceCell<bool>,
}

/// What a call can store in data of the types `holders`. `came_in` is the type that the pointer to that data had.
struct Storable {
    holders: Rc<[Type]>,
    came_in: Option<Rc<Type>>,
    moved: Rc<[Moved]>,
}

/// An argument of a call, or the field `path` of it, that something in the call can borrow from.
struct Source<'s> {
    param_ty: &'s Type,
    path: &'s [String],
    info: &'s ExprInfo,
    /// True if everything that borrows from it was taken out of there, so it doesn't point at the
    /// argument's own data.
    is_taken: bool,
    /// The data that the argument gives access to directly, and what is behind that. Worked out once.
    reach: OnceCell<(Vec<BorrowEntry>, Vec<Reached>)>,
}

impl<'s> Source<'s> {
    /// The data in the variable `id` changed. So if the argument leads there, what is behind it has to be
    /// worked out again.
    fn forget(&mut self, id: VarId) {
        let leads_there = self.reach.get().is_some_and(|(own, behind)| {
            own.iter().chain(behind.iter().map(|r| &r.borrow)).any(|b| b.target == id)
        });
        if leads_there {
            self.reach = OnceCell::new();
        }
    }
}

/// What a call's result (or error) borrows from its arguments.
struct ResultBorrows {
    depth: usize,
    write_depth: usize,
    borrows: Vec<BorrowEntry>,
}

impl Default for ResultBorrows {
    fn default() -> Self {
        Self {
            depth: 0,
            write_depth: usize::MAX,
            borrows: Vec::new(),
        }
    }
}

struct ErrMeta {
    ty: Type,
    depth: usize,
    borrows: Vec<BorrowEntry>,
}

/// Leaves only the first `len` of `vars`, a list of all variables or a copy of one, because the others are gone. No entry
/// can name one of those any more: the next variables get the same ids. Whatever shortens such a list goes through here.
fn cut_vars(vars: &mut Vec<SharedVar>, len: usize) {
    if vars.len() > len {
        vars.truncate(len);
        leave_out_from(vars, len);
    }
}

/// Leaves out what the variables hold of those from `first` on, which are gone. See `ExprInfo::leave_block`.
fn leave_out_from(vars: &mut [SharedVar], first: VarId) {
    for var in vars {
        // Most variables hold none of them, and stay shared with the other copies.
        let is_gone = |b: &BorrowEntry| b.target >= first;
        let has_empty = var.stored.places.iter().any(|(_, entries)| entries.is_empty());
        if has_empty || var.holds_borrows.iter().chain(var.stored.entries()).any(is_gone) {
            var.holds_borrows.retain(|b| b.target < first);
            var.stored.keep_below(first);
        }
    }
}

/// Whether the variable of `b` is in `vars`, and not gone.
fn is_there(vars: &[SharedVar], b: &BorrowEntry) -> bool {
    vars.get(b.target).is_some_and(|var| !var.gone)
}

/// The same for everything that `vars` hold.
fn all_are_there(vars: &[SharedVar]) -> bool {
    let live = || vars.iter().filter(|var| !var.gone);
    let stored = live().flat_map(|var| &var.stored.places).flat_map(|(_, entries)| entries);
    live().flat_map(|var| &var.holds_borrows).chain(stored).all(|b| is_there(vars, b))
}

fn merge_into_var_state(dst: &mut [SharedVar], src: &[SharedVar]) {
    debug_assert!(all_are_there(src), "a copy of the variables names one that isn't there any more");
    let n = dst.len().min(src.len());
    for i in 0..n {
        if dst[i].stays_as(&src[i]) {
            continue;
        }
        merge_moves(&mut dst[i], &src[i]);
        dst[i].value_depth = dst[i].value_depth.max(src[i].value_depth);
        dst[i].write_depth = dst[i].write_depth.min(src[i].write_depth);
        // A variable from inside the loop is gone here. Keeping its entries would grow the state.
        for b in src[i].holds_borrows.iter().filter(|b| b.target < n) {
            push_borrow_unique(&mut dst[i].holds_borrows, b.clone());
        }
        dst[i].stored.add_all(&src[i].stored, n);
    }
}

fn var_states_equiv(a: &[SharedVar], b: &[SharedVar]) -> bool {
    let n = a.len().min(b.len());
    for i in (0..n).filter(|&i| !a[i].is_same(&b[i])) {
        if a[i].move_state != b[i].move_state
            || a[i].moved_parts.len() != b[i].moved_parts.len()
            || !b[i].moved_parts.iter().all(|part| a[i].moved_parts.contains(part))
            || a[i].ended_locks != b[i].ended_locks
            || a[i].value_depth != b[i].value_depth
            || a[i].write_depth != b[i].write_depth
            || a[i].holds_borrows.len() != b[i].holds_borrows.len()
            || !a[i].stored.is_same(&b[i].stored)
        {
            return false;
        }
        for x in &b[i].holds_borrows {
            if !a[i]
                .holds_borrows
                .iter()
                .any(|y| same_borrow_entry(y, x) && same_pointers(y, x))
            {
                return false;
            }
        }
    }
    true
}

fn is_untyped_numeric_literal(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Literal(Literal::Int { suffix: None, .. } | Literal::Float { suffix: None, .. }) => {
            true
        }
        ExprKind::Unary {
            op: UnaryOp::Neg,
            expr: inner,
        } => is_untyped_numeric_literal(inner),
        _ => false,
    }
}

/// True for a number without a type, and for a letter such as `'a'`, which can also be a `u8`: `'a' <= b`.
fn takes_other_type(expr: &Expr) -> bool {
    matches!(expr.kind, ExprKind::Literal(Literal::Char(_))) || is_untyped_numeric_literal(expr)
}

/// True if the type of the index `expr` has to be worked out from its parts: it has branches, as in
/// `xs[yes ? 0 : n]`, or a number before something else, as in `xs[1 + n]`.
pub fn index_has_parts(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::If { .. }
        | ExprKind::When { .. }
        | ExprKind::Ternary { .. }
        | ExprKind::Block(_)
        | ExprKind::ElseValue { .. }
        | ExprKind::ElseBlock { .. } => true,
        ExprKind::Unary { expr, .. } => index_has_parts(expr),
        ExprKind::Binary { left, right, .. } => {
            (is_untyped_numeric_literal(left) && !is_untyped_numeric_literal(right))
                || index_has_parts(left)
                || index_has_parts(right)
        }
        _ => false,
    }
}

/// Finds the numbers that `expr` can be, if all of them are written without a type.
fn numbers_of<'a>(expr: &'a Expr, out: &mut Vec<&'a Expr>) -> bool {
    if let ExprKind::Ternary { then_expr, else_expr, .. } = &expr.kind {
        return numbers_of(then_expr, out) && numbers_of(else_expr, out);
    }
    out.push(expr);
    takes_other_type(expr)
}

/// `dst` is as it was left by one of two ways to get here, and `src` as it was left by the other.
fn merge_moves(dst: &mut VarInfo, src: &VarInfo) {
    // A lock only ends if it does on both ways.
    dst.ended_locks.retain(|lock| src.ended_locks.contains(lock));
    dst.move_state = merge_move_states(dst.move_state, src.move_state);
    // What closes at the end of the block is all that is left on one of the ways.
    dst.closing = dst.closing.max(src.closing);
    let state_in = |parts: &[MovedPart], path: &[String]| {
        parts.iter().find(|part| part.path == path).map_or(MoveState::Available, |part| part.state)
    };
    for part in &mut dst.moved_parts {
        part.state = merge_move_states(part.state, state_in(&src.moved_parts, &part.path));
    }
    for part in &src.moved_parts {
        if !dst.moved_parts.iter().any(|old| old.path == part.path) {
            let state = merge_move_states(MoveState::Available, part.state);
            dst.moved_parts.push(MovedPart { path: part.path.clone(), state });
        }
    }
}

fn merge_move_states(a: MoveState, b: MoveState) -> MoveState {
    match (a, b) {
        (MoveState::Available, MoveState::Available) => MoveState::Available,
        (MoveState::Moved(s), MoveState::Moved(_)) => MoveState::Moved(s),
        (MoveState::Moved(s) | MoveState::ConditionallyMoved(s), _)
        | (_, MoveState::Moved(s) | MoveState::ConditionallyMoved(s)) => {
            MoveState::ConditionallyMoved(s)
        }
    }
}
