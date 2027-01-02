//! Keeps a list in the program itself if it is written with fixed values and nobody changes it.
//!
//! `let lines = [[0, 1, 2], [3, 4, 5]]` in a function would get new memory at each call, fill it, and give it back at
//! the end. With only fixed values in it, one table in the program is enough for all calls, as for a `const`. rustc
//! does the same with `&[1, 2, 3]`.
//!
//! That is only right for a list that is read. If something changes it, takes it over or closes a value in it, each
//! call needs a new one, and nothing is different from before. The same is true if its address goes to C, which may
//! write there.
//!
//! The checker doesn't know about any of this. For it, the list ends with the function, and so does each `&` into it.

use std::collections::{HashMap, HashSet};

use crate::ast::{BinaryOp, UnaryOp};
use crate::c_reach::place_of;
use crate::codegen_c::{visit_inst_defs, visit_inst_reads, visit_term_reads};
use crate::divisors::{Divisors, in_registers};
use crate::ir::{IrCallee, IrConst, IrFunction, IrGlobalConst, IrInst, IrPlace, LocalId};
use crate::types::{ConstVal, IntType, Type, TypeRegistry};

/// So many values in values are looked at. It only stops the search in code that never runs.
const DEPTH: usize = 32;

/// So many values of a table can be in the program a second time, because the source has only a name for them: a `const`,
/// or an array that is used more than once. With more of them, the program would get much larger than its source.
const REPEATED: usize = 1000;

pub struct FixedTables<'a> {
    registry: &'a TypeRegistry,
    consts: HashMap<String, ConstVal>,
    /// The functions that call C, also through other functions.
    calls_c: HashSet<String>,
    divisors: Divisors,
}

impl<'a> FixedTables<'a> {
    pub fn new(registry: &'a TypeRegistry, consts: &[IrGlobalConst], functions: &[IrFunction]) -> Self {
        let consts = consts.iter().map(|c| (c.name.clone(), c.value.clone())).collect();
        Self { registry, consts, calls_c: calling_c(registry, functions), divisors: Divisors::new(functions) }
    }

    /// Puts the tables of `f` into the program.
    pub fn keep(&self, f: &mut IrFunction) {
        let is_table = |inst: &IrInst| matches!(inst, IrInst::ListConst { .. } | IrInst::ListInit { .. });
        if f.starts.is_some() || !f.blocks.iter().flat_map(|block| &block.insts).any(is_table) {
            return;
        }
        let mut found = Found::of(self, f);
        let tables = found.tables();
        if tables.is_empty() {
            return;
        }
        let (used, values) = (found.used, found.values);
        f.in_registers = in_registers(f, &tables);
        for block in &mut f.blocks {
            for inst in &mut block.insts {
                if let IrInst::ListInit { dst, elem_ty, .. } | IrInst::ListConst { dst, elem_ty, .. } = inst
                    && tables.contains(dst)
                {
                    let values = values[dst].clone();
                    *inst = IrInst::ListConst { dst: *dst, elem_ty: elem_ty.clone(), values, fixed: true };
                }
            }
        }
        close_nothing(f, &tables);
        leave_out(f, &used);
    }
}

/// The functions that call C, or a function value that nobody knows here.
fn calling_c(registry: &TypeRegistry, functions: &[IrFunction]) -> HashSet<String> {
    if registry.c_functions.is_empty() {
        return HashSet::new();
    }
    let mut callers: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut open: Vec<&str> = registry.c_functions.iter().map(String::as_str).collect();
    for f in functions {
        for inst in f.blocks.iter().flat_map(|block| &block.insts) {
            match inst {
                IrInst::Call { callee: IrCallee::Text(_), .. } => {}
                IrInst::Call { callee, .. } => match callee.function() {
                    Some(name) => callers.entry(name).or_default().push(&f.name),
                    None => open.push(&f.name),
                },
                _ => {}
            }
        }
    }
    let mut found = HashSet::new();
    while let Some(name) = open.pop() {
        if found.insert(name.to_string()) {
            open.extend(callers.remove(name).into_iter().flatten());
        }
    }
    found
}

/// What is known about the variables of one function.
struct Found<'a> {
    all: &'a FixedTables<'a>,
    f: &'a IrFunction,
    /// The only instruction that gives a variable its value. `None` if there are several.
    set_by: HashMap<LocalId, Option<&'a IrInst>>,
    /// The variables that something changes in place, or that C could change.
    changed: HashSet<LocalId>,
    /// The variables that own memory and share a list, each with another one of the same group.
    group: Vec<LocalId>,
    /// The groups that need a list of their own at each call. For a number or a pointer, this means nothing.
    own: HashSet<LocalId>,
    /// The items of each list that could be a table.
    values: HashMap<LocalId, Vec<IrConst>>,
    /// The variables whose value is in a table now.
    used: HashSet<LocalId>,
    /// The list that has the values which a variable gets from the source.
    written_in: HashMap<LocalId, LocalId>,
}

impl<'a> Found<'a> {
    fn of(all: &'a FixedTables<'a>, f: &'a IrFunction) -> Self {
        let mut found = Self {
            all,
            f,
            set_by: f.given().map(|id| (id, None)).collect(),
            changed: HashSet::new(),
            group: (0..f.locals.len()).collect(),
            own: HashSet::new(),
            values: HashMap::new(),
            used: HashSet::new(),
            written_in: HashMap::new(),
        };
        let has_c = !all.registry.c_functions.is_empty();
        for inst in f.blocks.iter().flat_map(|block| &block.insts) {
            visit_inst_defs(inst, &mut |id| {
                found.set_by.entry(id).and_modify(|by| *by = None).or_insert(Some(inst));
            });
            // C may write behind any address that it gets, also into an array that is part of a table later.
            if let Some(place) = place_of(inst)
                && (changes(inst) || has_c && matches!(inst, IrInst::AddrOf { .. }))
            {
                found.changed.extend(root(place));
            }
        }
        found
    }

    /// The variables that own a table, or a part of one. The others with a list need one of their own at each call.
    fn tables(&mut self) -> HashSet<LocalId> {
        let f = self.f;
        for id in f.given() {
            self.needs_own(id);
        }
        for block in &f.blocks {
            block.insts.iter().for_each(|inst| self.look_at(inst));
            visit_term_reads(&block.term, &mut |id| self.needs_own(id));
        }
        self.give_to_c();
        self.give_to_division();
        let lists: Vec<LocalId> = self.values.keys().copied().collect();
        let with_table: HashSet<LocalId> = lists.into_iter().map(|id| self.group_of(id)).collect();
        let mut tables = HashSet::new();
        for id in 0..f.locals.len() {
            let group = self.group_of(id);
            if self.owns(id) && with_table.contains(&group) && !self.own.contains(&group) {
                tables.insert(id);
            }
        }
        self.values.retain(|id, _| tables.contains(id));
        tables
    }

    fn owns(&self, id: LocalId) -> bool {
        self.all.registry.needs_drop(&self.f.locals[id].ty)
    }

    fn group_of(&mut self, mut id: LocalId) -> LocalId {
        while self.group[id] != id {
            self.group[id] = self.group[self.group[id]];
            id = self.group[id];
        }
        id
    }

    fn needs_own(&mut self, id: LocalId) {
        let group = self.group_of(id);
        self.own.insert(group);
    }

    /// Notes that these two have the same list, or that one is in the other.
    fn share(&mut self, a: LocalId, b: LocalId) {
        let (a, b) = (self.group_of(a), self.group_of(b));
        self.group[a] = b;
        if self.own.contains(&a) {
            self.own.insert(b);
        }
    }

    /// `to` gets the value of `from`, or a part of it.
    fn moves(&mut self, to: LocalId, from: LocalId) {
        if self.owns(to) && self.owns(from) {
            self.share(to, from);
        } else {
            // From behind a pointer, or it is only a pointer or a number itself. Then this says nothing about `from`.
            self.needs_own(to);
        }
    }

    fn look_at(&mut self, inst: &'a IrInst) {
        match inst {
            // They go away with the table.
            IrInst::SetFlag { .. } | IrInst::Drop { .. } | IrInst::ListNew { .. } => {}
            IrInst::DropParts { parts, .. } => {
                let of: Vec<_> = parts.iter().map(|part| part.place.path_in_local()).collect();
                if let Some(Some((first, _))) = of.first()
                    && of.iter().any(|other| other.as_ref().is_none_or(|(id, _)| id != first))
                {
                    self.needs_own(*first);
                }
            }
            IrInst::ListConst { dst, values, .. } => {
                if values.iter().all(is_plain) && !values.iter().any(has_minus_zero) {
                    self.values.insert(*dst, values.clone());
                } else {
                    self.needs_own(*dst);
                }
            }
            IrInst::ListInit { dst, elems, .. } => {
                let mut used = HashSet::new();
                match self.all_values(elems, 0, &mut used) {
                    Some(values) if !values.iter().any(has_minus_zero) && !self.repeats(*dst, &values, &used) => {
                        self.values.insert(*dst, values);
                        self.used.extend(used);
                    }
                    _ => self.needs_own(*dst),
                }
                self.in_one(*dst, elems);
            }
            // One of these with a list in it. Its own value doesn't need to be fixed.
            IrInst::MakeStruct { dst, struct_name, fields, .. } if self.owns(*dst) => {
                if self.all.registry.closes_itself(struct_name) {
                    self.needs_own(*dst);
                }
                self.in_one(*dst, fields);
            }
            IrInst::ArrayInit { dst, elems, .. } if self.owns(*dst) => self.in_one(*dst, elems),
            IrInst::CopyLocal { dst, src } => self.moves(*dst, *src),
            IrInst::StorePlace { place: IrPlace::Local(dst), val } => self.moves(*dst, *val),
            IrInst::LoadPlace { dst, place } => match root(place) {
                Some(from) => self.moves(*dst, from),
                None => self.needs_own(*dst),
            },
            IrInst::AddrOf { mutable: false, .. }
            | IrInst::ListLen { .. }
            | IrInst::ListContains { .. }
            | IrInst::ListJoin { .. }
            | IrInst::ListSlice { .. }
            | IrInst::ReadNumber { .. }
            | IrInst::SamePlace { .. }
            | IrInst::EqBehind { .. }
            | IrInst::Print { .. }
            | IrInst::Binary { op: BinaryOp::Eq | BinaryOp::NotEq, .. } => {}
            // The new value has memory of its own.
            IrInst::CloneVal { dst, .. } | IrInst::Format { dst, .. } | IrInst::AddFormat { text: dst, .. } => {
                self.needs_own(*dst);
            }
            IrInst::ListGet { dst, .. } | IrInst::ListEnd { dst, .. } if !self.owns(*dst) => {}
            _ => {
                visit_inst_defs(inst, &mut |id| self.needs_own(id));
                visit_inst_reads(inst, &mut |id| self.needs_own(id));
            }
        }
    }

    /// Whether a table with these `values` in the list `dst` has too many that are in the program already. `used` are the
    /// variables that the values come from.
    fn repeats(&mut self, dst: LocalId, values: &[IrConst], used: &HashSet<LocalId>) -> bool {
        let mut in_source = 0;
        for id in used {
            let new = match self.set_by.get(id) {
                Some(Some(IrInst::Const { .. })) => 1,
                Some(Some(IrInst::ListConst { values, .. } | IrInst::ArrayConst { values, .. })) => count(values),
                _ => continue,
            };
            // A list in this one had them before, and is a part of it now. Any other list has them for itself.
            if self.written_in.insert(*id, dst).is_none_or(|list| used.contains(&list)) {
                in_source += new;
            }
        }
        count(values).saturating_sub(in_source) > REPEATED
    }

    /// `dst` takes over what `parts` own.
    fn in_one(&mut self, dst: LocalId, parts: &[LocalId]) {
        for &part in parts {
            if self.owns(part) {
                self.share(part, dst);
            }
        }
    }

    fn all_values(&self, ids: &[LocalId], depth: usize, used: &mut HashSet<LocalId>) -> Option<Vec<IrConst>> {
        ids.iter().map(|id| self.value(*id, depth + 1, used)).collect()
    }

    /// The value of a variable, if it always has the same one. `used` gets the variables that it comes from.
    fn value(&self, id: LocalId, depth: usize, used: &mut HashSet<LocalId>) -> Option<IrConst> {
        let inst = (*self.set_by.get(&id)?)?;
        if depth > DEPTH || self.changed.contains(&id) {
            return None;
        }
        let ty = &self.f.locals[id].ty;
        let value = match inst {
            IrInst::Const { value, .. } if is_plain(value) => value.clone(),
            IrInst::CopyLocal { src, .. } if self.f.locals[*src].ty == *ty => self.value(*src, depth + 1, used)?,
            IrInst::LoadPlace { place: IrPlace::Const(name), .. } => from_const(self.all.consts.get(name)?)?,
            IrInst::Cast { val, to: Type::Int(to), .. } => match self.value(*val, depth + 1, used)? {
                IrConst::Int(size, negative, _) => whole(size, negative, *to)?,
                _ => return None,
            },
            IrInst::Unary { op: UnaryOp::Neg, val, .. } => match self.value(*val, depth + 1, used)? {
                IrConst::Int(size, negative, ty) => whole(size, !negative, ty)?,
                IrConst::Float(value, ty) => IrConst::Float(-value, ty),
                _ => return None,
            },
            IrInst::Binary { op, left, right, .. } => {
                let sides = (self.value(*left, depth + 1, used)?, self.value(*right, depth + 1, used)?);
                let (IrConst::Int(a, a_negative, ty), IrConst::Int(b, b_negative, other)) = sides else { return None };
                if ty != other {
                    return None;
                }
                let signed = |size: u128, negative| {
                    let size = i128::try_from(size).ok()?;
                    Some(if negative { -size } else { size })
                };
                let (a, b) = (signed(a, a_negative)?, signed(b, b_negative)?);
                let result = match op {
                    BinaryOp::Add => a.checked_add(b)?,
                    BinaryOp::Sub => a.checked_sub(b)?,
                    BinaryOp::Mul => a.checked_mul(b)?,
                    _ => return None,
                };
                whole(result.unsigned_abs(), result < 0, ty)?
            }
            IrInst::ListNew { .. } => IrConst::List(Vec::new()),
            IrInst::ListConst { values, .. } if values.iter().all(is_plain) => IrConst::List(values.clone()),
            IrInst::ArrayConst { values, .. } if values.iter().all(is_plain) => IrConst::Array(values.clone()),
            IrInst::ListInit { elems, .. } => IrConst::List(self.all_values(elems, depth, used)?),
            IrInst::ArrayInit { elems, .. } => IrConst::Array(self.all_values(elems, depth, used)?),
            IrInst::MakeStruct { struct_name, fields, only: None, .. } => {
                let registry = self.all.registry;
                if registry.closes_itself(struct_name) || registry.c_layouts.contains_key(struct_name) {
                    return None;
                }
                IrConst::Struct(self.all_values(fields, depth, used)?)
            }
            _ => return None,
        };
        used.insert(id);
        Some(value)
    }

    /// Finds the lists that another function divides by. It would take longer there if clang knows the numbers, see
    /// `divisors`, and nothing in that function shows that they can come from a table.
    fn give_to_division(&mut self) {
        if self.values.is_empty() {
            return;
        }
        for id in self.all.divisors.given_away(self.f) {
            if self.owns(id) {
                self.needs_own(id);
            }
        }
    }

    /// Finds the lists that C can get a pointer to. It may write there.
    fn give_to_c(&mut self) {
        let f = self.f;
        if self.all.registry.c_functions.is_empty() {
            return;
        }
        // Which groups a pointer can lead to.
        let mut leads: HashMap<LocalId, HashSet<LocalId>> = HashMap::new();
        loop {
            let before: usize = leads.values().map(HashSet::len).sum();
            for inst in f.blocks.iter().flat_map(|block| &block.insts) {
                let mut from = HashSet::new();
                visit_inst_reads(inst, &mut |id| {
                    if self.owns(id) {
                        from.insert(self.group_of(id));
                    }
                    from.extend(leads.get(&id).into_iter().flatten());
                });
                if from.is_empty() {
                    continue;
                }
                let may_get_to_c = match inst {
                    IrInst::Call { callee: IrCallee::Text(_), .. } => false,
                    IrInst::Call { callee: IrCallee::Function(name), args, .. } => {
                        // The function can put the pointer into what another argument leads to.
                        let knows_all = |arg: &LocalId| leads.get(arg).is_some_and(|known| from.is_subset(known));
                        let keeps = |arg: &LocalId| self.can_keep(*arg) && !knows_all(arg);
                        self.all.calls_c.contains(name) || args.iter().any(keeps)
                    }
                    // A closure can put it into a variable outside.
                    IrInst::Call { .. } => true,
                    IrInst::StorePlace { place, val } => root(place).is_none() && self.can_lead(*val),
                    _ => false,
                };
                if may_get_to_c {
                    self.own.extend(from.iter().copied());
                }
                let mut to = Vec::new();
                visit_inst_defs(inst, &mut |id| to.push(id));
                if let IrInst::StorePlace { place, .. } = inst {
                    to.extend(root(place));
                }
                for id in to.into_iter().filter(|id| self.can_lead(*id)) {
                    leads.entry(id).or_default().extend(from.iter().copied());
                }
            }
            if leads.values().map(HashSet::len).sum::<usize>() == before {
                return;
            }
        }
    }

    /// Whether a value of this variable can have a pointer to a list in it. A text can't, because it is somewhere else.
    fn can_lead(&self, id: LocalId) -> bool {
        self.has_pointer(&self.f.locals[id].ty, &mut HashSet::new())
    }

    /// Whether this is a pointer to something that can have a pointer to a list in it.
    fn can_keep(&self, id: LocalId) -> bool {
        matches!(&self.f.locals[id].ty, Type::Ref { inner, .. } if self.has_pointer(inner, &mut HashSet::new()))
    }

    fn has_pointer(&self, ty: &Type, seen: &mut HashSet<String>) -> bool {
        match ty {
            Type::Ref { .. } | Type::CPtr { .. } | Type::Fn(_) => true,
            Type::List(ty) | Type::Array(ty, _) | Type::Optional(ty) => self.has_pointer(ty, seen),
            Type::Map(a, b) | Type::Fallible { ok: a, err: b } => {
                self.has_pointer(a, seen) || self.has_pointer(b, seen)
            }
            Type::Struct(name) | Type::Enum(name) => {
                seen.insert(name.clone()) && self.all.registry.parts_of(name).any(|ty| self.has_pointer(ty, seen))
            }
            _ => false,
        }
    }
}

/// The variable that this place is in. `None` if the way there goes through a pointer.
fn root(place: &IrPlace) -> Option<LocalId> {
    match place {
        IrPlace::Local(id) => Some(*id),
        IrPlace::Const(_) | IrPlace::Deref(_) => None,
        IrPlace::Field { base, .. } | IrPlace::Index { base, .. } => root(base),
    }
}

/// Whether `inst` can change what is at its place.
fn changes(inst: &IrInst) -> bool {
    !matches!(
        inst,
        IrInst::LoadPlace { .. } | IrInst::AddrOf { mutable: false, .. } | IrInst::ReadNumber { .. }
    )
}

/// Whether this can be in a table, without an address in it that only a function knows.
fn is_plain(value: &IrConst) -> bool {
    !matches!(value, IrConst::Function(_) | IrConst::StrViewPlace(_))
}

/// Whether there is a `-0.0` in it. clang 14 to 18 for ARM take either zero for the smaller one if they calculate `min` or
/// `max` while they build, so they must not see the numbers of such a list. See `KR_KNOWS_ZEROS` in the runtime.
fn has_minus_zero(value: &IrConst) -> bool {
    match value {
        IrConst::Float(value, _) => *value == 0.0 && value.is_sign_negative(),
        IrConst::List(values) | IrConst::Array(values) | IrConst::Struct(values) => values.iter().any(has_minus_zero),
        _ => false,
    }
}

/// How many single values these are.
fn count(values: &[IrConst]) -> usize {
    let one = |value: &IrConst| match value {
        IrConst::List(values) | IrConst::Array(values) | IrConst::Struct(values) => count(values),
        _ => 1,
    };
    values.iter().map(one).sum()
}

/// A whole number, if it fits in this type.
fn whole(size: u128, negative: bool, ty: IntType) -> Option<IrConst> {
    let negative = negative && size != 0;
    let fits = if negative { ty.fits_negative(size) } else { ty.fits_positive(size) };
    fits.then_some(IrConst::Int(size, negative, ty))
}

fn from_const(value: &ConstVal) -> Option<IrConst> {
    Some(match value {
        ConstVal::Int(size, negative, ty) => IrConst::Int(*size, *negative, *ty),
        ConstVal::Float(value, ty) => IrConst::Float(*value, *ty),
        ConstVal::Char(ch) => IrConst::Char(*ch),
        ConstVal::Bool(value) => IrConst::Bool(*value),
        ConstVal::StrView(text) => IrConst::StrView(text.clone()),
        ConstVal::Array { elems, .. } => IrConst::Array(elems.iter().map(from_const).collect::<Option<_>>()?),
        ConstVal::ArrayRepeat { .. } | ConstVal::InC => return None,
    })
}

/// Removes everything that would close one of the `tables`.
fn close_nothing(f: &mut IrFunction, tables: &HashSet<LocalId>) {
    let mut flags = HashSet::new();
    for block in &mut f.blocks {
        block.insts.retain(|inst| match inst {
            IrInst::Drop { local, flag } if tables.contains(local) => {
                flags.extend(*flag);
                false
            }
            IrInst::DropParts { flag, parts } => {
                let of_table = |id: &LocalId| tables.contains(id);
                let is_table = parts.iter().any(|part| root(&part.place).as_ref().is_some_and(of_table));
                if is_table {
                    flags.extend(*flag);
                    flags.extend(parts.iter().flat_map(|part| &part.unless));
                }
                !is_table
            }
            _ => true,
        });
    }
    for block in &f.blocks {
        for inst in &block.insts {
            visit_inst_reads(inst, &mut |id| flags.retain(|flag| *flag != id));
        }
        visit_term_reads(&block.term, &mut |id| flags.retain(|flag| *flag != id));
    }
    for block in &mut f.blocks {
        block.insts.retain(|inst| !matches!(inst, IrInst::SetFlag { flag, .. } if flags.contains(flag)));
    }
}

/// Removes the instructions that made the values in a table, if nothing else needs them.
fn leave_out(f: &mut IrFunction, used: &HashSet<LocalId>) {
    loop {
        let mut read = HashSet::new();
        for block in &f.blocks {
            block.insts.iter().for_each(|inst| visit_inst_reads(inst, &mut |id| read.extend([id])));
            visit_term_reads(&block.term, &mut |id| read.extend([id]));
        }
        let mut is_done = true;
        for block in &mut f.blocks {
            block.insts.retain(|inst| {
                // Each of them has only one instruction that sets it, and that one does nothing else.
                let mut is_needed = true;
                visit_inst_defs(inst, &mut |id| is_needed = !used.contains(&id) || read.contains(&id));
                is_done &= is_needed;
                is_needed
            });
        }
        if is_done {
            return;
        }
    }
}
