//! Finds what a program divides by, for the lists that stay in the program (see `fixed_tables`).
//!
//! If clang knows all numbers of a list, it does several divisions by them at once in vector registers. On ARM, it takes
//! long to get the results out of there. Where the next division needs them, the whole loop would take longer than with a
//! list of its own at each call. So the results stay in normal registers there. On x86-64, a loop like that is as fast as
//! before, and it would only get slower.

use std::collections::{HashMap, HashSet};

use crate::ast::BinaryOp;
use crate::c_reach::place_of;
use crate::codegen_c::{visit_inst_defs, visit_inst_reads, visit_term_reads};
use crate::ir::{IrCallee, IrConst, IrFunction, IrInst, IrPlace, LocalId};
use crate::types::Type;

/// How a function gets a value from outside.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Way {
    Param(usize),
    /// The variable outside of a closure with this place in its list.
    Captured(usize),
}

/// Stands for all function values, because nobody knows here which function they are.
const ANY: &str = "";

/// What each function divides by, itself or in a function that it calls.
pub struct Divisors(HashMap<String, HashSet<Way>>);

impl Divisors {
    pub fn new(functions: &[IrFunction]) -> Self {
        let mut open = Vec::new();
        let mut gets: HashMap<(&str, Way), Vec<(usize, LocalId)>> = HashMap::new();
        let mut values = HashSet::new();
        for (at, f) in functions.iter().enumerate() {
            for inst in f.blocks.iter().flat_map(|block| &block.insts) {
                open.extend(division(f, inst).map(|(_, by)| (at, by)));
                for (name, way, id) in given(inst) {
                    gets.entry((name, way)).or_default().push((at, id));
                }
                if let IrInst::Const { value: IrConst::Function(name), .. }
                | IrInst::MakeClosure { function: name, .. }
                | IrInst::KeepClosure { function: name, .. } = inst
                {
                    values.insert(name.as_str());
                }
            }
        }
        let mut found: HashMap<String, HashSet<Way>> = HashMap::new();
        let mut origins = HashMap::new();
        while let Some((at, by)) = open.pop() {
            let f = &functions[at];
            for id in origins.entry(at).or_insert_with(|| Origins::of(f)).all(by) {
                let param = f.params.iter().position(|(param, ..)| *param == id).map(Way::Param);
                let captured = || f.captured().iter().position(|captured| *captured == id).map(Way::Captured);
                let Some(way) = param.or_else(captured) else { continue };
                let names = [Some(f.name.as_str()), values.contains(f.name.as_str()).then_some(ANY)];
                for name in names.into_iter().flatten() {
                    if found.entry(name.to_string()).or_default().insert(way) {
                        open.extend(gets.get(&(name, way)).into_iter().flatten());
                    }
                }
            }
        }
        Self(found)
    }

    /// The variables that come from `f` into another function, which divides by them or by a part of them.
    pub fn given_away(&self, f: &IrFunction) -> HashSet<LocalId> {
        let insts = || f.blocks.iter().flat_map(|block| &block.insts);
        let divides = |(name, way, _): &(&str, Way, LocalId)| self.0.get(*name).is_some_and(|ways| ways.contains(way));
        let mut given = insts().flat_map(given).filter(divides).peekable();
        if given.peek().is_none() {
            return HashSet::new();
        }
        let origins = Origins::of(f);
        given.flat_map(|(.., id)| origins.all(id)).collect()
    }
}

/// The results that have to stay in a normal register on ARM, because `f` divides by something from the `tables`.
pub fn in_registers(f: &IrFunction, tables: &HashSet<LocalId>) -> HashSet<LocalId> {
    let insts = || f.blocks.iter().flat_map(|block| &block.insts);
    if !insts().any(|inst| division(f, inst).is_some()) {
        return HashSet::new();
    }
    let origins = Origins::of(f);
    let mut found = HashSet::new();
    for inst in insts() {
        if let IrInst::Binary { left, .. } = inst
            && let Some((result, by)) = division(f, inst)
            && !origins.all(by).is_disjoint(tables)
            // In `n /= by`, each division needs the last one. Then clang does one after the other anyway.
            && !origins.all(*left).contains(&result)
        {
            found.insert(compared(f, result).unwrap_or(result));
        }
    }
    found
}

/// The result of a division of whole numbers, and what it divides by. clang never does it with 128 bits in a vector.
fn division(f: &IrFunction, inst: &IrInst) -> Option<(LocalId, LocalId)> {
    match inst {
        IrInst::Binary { dst, op: BinaryOp::Div | BinaryOp::Rem, right, .. }
            if matches!(f.locals[*dst].ty, Type::Int(ty) if ty.bits() <= 64) =>
        {
            Some((*dst, *right))
        }
        _ => None,
    }
}

/// The result of the comparison that needs `id`, if that is the only use of it. For `n % 3 == 0`, clang needs no rest, so
/// `id` shouldn't have to be in a register.
fn compared(f: &IrFunction, id: LocalId) -> Option<LocalId> {
    let mut uses = 0;
    let mut result = None;
    for block in &f.blocks {
        for inst in &block.insts {
            let before = uses;
            visit_inst_reads(inst, &mut |read| uses += usize::from(read == id));
            if let IrInst::Binary { dst, .. } = inst
                && uses > before
                && f.locals[*dst].ty == Type::Bool
            {
                result = Some(*dst);
            }
        }
        visit_term_reads(&block.term, &mut |read| uses += usize::from(read == id));
    }
    result.filter(|_| uses == 1)
}

/// The values that `inst` gives to a function, or to a closure that it makes.
fn given(inst: &IrInst) -> Vec<(&str, Way, LocalId)> {
    let (name, ids, way): (_, _, fn(usize) -> Way) = match inst {
        IrInst::Call { callee: IrCallee::Text(_), .. } => return Vec::new(),
        IrInst::Call { callee, args, .. } => (callee.function().unwrap_or(ANY), args, Way::Param),
        IrInst::MakeClosure { function, captured: ids, .. } | IrInst::KeepClosure { function, taken: ids, .. } => {
            (function.as_str(), ids, Way::Captured)
        }
        _ => return Vec::new(),
    };
    ids.iter().enumerate().map(|(i, id)| (name, way(i), *id)).collect()
}

/// The instructions that give each variable of a function its value.
struct Origins<'a>(HashMap<LocalId, Vec<&'a IrInst>>);

impl<'a> Origins<'a> {
    fn of(f: &'a IrFunction) -> Self {
        let mut found: HashMap<LocalId, Vec<&IrInst>> = HashMap::new();
        for inst in f.blocks.iter().flat_map(|block| &block.insts) {
            match inst {
                IrInst::StorePlace { place, .. } => {
                    if let Some(id) = start(place) {
                        found.entry(id).or_default().push(inst);
                    }
                }
                _ => visit_inst_defs(inst, &mut |id| found.entry(id).or_default().push(inst)),
            }
        }
        Self(found)
    }

    /// All variables that the value of `id` comes from, with `id`. The place in a list isn't one of them.
    fn all(&self, id: LocalId) -> HashSet<LocalId> {
        let mut found = HashSet::new();
        let mut open = vec![id];
        while let Some(id) = open.pop() {
            if !found.insert(id) {
                continue;
            }
            for inst in self.0.get(&id).into_iter().flatten() {
                match inst {
                    IrInst::StorePlace { val, .. } => open.push(*val),
                    IrInst::ListGet { list, .. } => open.push(*list),
                    _ => match place_of(inst) {
                        Some(place) => open.extend(start(place)),
                        None => visit_inst_reads(inst, &mut |id| open.push(id)),
                    },
                }
            }
        }
        found
    }
}

/// The variable where the way to this place starts, also if that is a pointer.
fn start(place: &IrPlace) -> Option<LocalId> {
    match place {
        IrPlace::Local(id) | IrPlace::Deref(id) => Some(*id),
        IrPlace::Const(_) => None,
        IrPlace::Field { base, .. } | IrPlace::Index { base, .. } => start(base),
    }
}
