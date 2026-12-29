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

/// So many variables are looked at to find out whether a division needs its own last result. In a loop, that is near.
const NEAR: usize = 100;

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
            // What one division of a function comes from doesn't have to be looked at again for the next one.
            let (ways, seen) = origins.entry(at).or_insert_with(|| (ways(f, false), HashSet::new()));
            for id in follow(ways, [by], seen, usize::MAX) {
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
        let given: Vec<_> = insts().flat_map(given).filter(divides).map(|(.., id)| id).collect();
        let mut found = HashSet::new();
        if !given.is_empty() {
            follow(&ways(f, false), given, &mut found, usize::MAX);
        }
        found
    }
}

/// The results that have to stay in a normal register on ARM, because `f` divides by something from the `tables`.
pub fn in_registers(f: &IrFunction, tables: &HashSet<LocalId>) -> HashSet<LocalId> {
    let insts = || f.blocks.iter().flat_map(|block| &block.insts);
    if !insts().any(|inst| division(f, inst).is_some()) {
        return HashSet::new();
    }
    let mut by_table = HashSet::new();
    follow(&ways(f, true), tables.iter().copied(), &mut by_table, usize::MAX);
    let mut divisions = HashSet::new();
    let origins = ways(f, false);
    for inst in insts() {
        if let IrInst::Binary { left, .. } = inst
            && let Some((result, by)) = division(f, inst)
            && by_table.contains(&by)
            // In `n /= by`, each division needs the last one. Then clang does one after the other anyway.
            && !follow(&origins, [*left], &mut HashSet::new(), NEAR).contains(&result)
        {
            divisions.insert(result);
        }
    }
    compared(f, divisions)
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

/// Puts the result of a comparison in place of each one of `divisions` that only this comparison needs. For `n % 3 == 0`,
/// clang needs no rest, so the rest shouldn't have to be in a register.
fn compared(f: &IrFunction, divisions: HashSet<LocalId>) -> HashSet<LocalId> {
    let mut uses: HashMap<LocalId, Vec<Option<LocalId>>> = HashMap::new();
    let mut add = |id: LocalId, by| {
        if divisions.contains(&id) {
            uses.entry(id).or_default().push(by);
        }
    };
    for block in &f.blocks {
        for inst in &block.insts {
            let comparison = match inst {
                IrInst::Binary { dst, .. } if f.locals[*dst].ty == Type::Bool => Some(*dst),
                _ => None,
            };
            visit_inst_reads(inst, &mut |id| add(id, comparison));
        }
        visit_term_reads(&block.term, &mut |id| add(id, None));
    }
    let result = |id: LocalId| match uses.get(&id).map(Vec::as_slice) {
        Some([Some(comparison)]) => *comparison,
        _ => id,
    };
    divisions.iter().map(|id| result(*id)).collect()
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

/// For each variable, the ones that its value comes from, or with `forward` the ones that it goes to. The place in a list
/// isn't one of them.
fn ways(f: &IrFunction, forward: bool) -> HashMap<LocalId, Vec<LocalId>> {
    let mut found: HashMap<LocalId, Vec<LocalId>> = HashMap::new();
    for inst in f.blocks.iter().flat_map(|block| &block.insts) {
        let (mut from, mut to) = (Vec::new(), Vec::new());
        match (inst, place_of(inst)) {
            (IrInst::StorePlace { place, val }, _) => {
                from.push(*val);
                to.extend(start(place));
            }
            (IrInst::ListGet { list, .. }, _) => from.push(*list),
            (_, Some(place)) => from.extend(start(place)),
            (_, None) => visit_inst_reads(inst, &mut |id| from.push(id)),
        }
        visit_inst_defs(inst, &mut |id| to.push(id));
        let (from, to) = if forward { (from, to) } else { (to, from) };
        for id in from {
            found.entry(id).or_default().extend(&to);
        }
    }
    found
}

/// Goes along the `ways` from the variables in `from`, and gives those that weren't `seen` before, the nearest ones first.
/// It stops when it has found `most` of them.
fn follow(
    ways: &HashMap<LocalId, Vec<LocalId>>,
    from: impl IntoIterator<Item = LocalId>,
    seen: &mut HashSet<LocalId>,
    most: usize,
) -> Vec<LocalId> {
    let mut found: Vec<LocalId> = from.into_iter().filter(|id| seen.insert(*id)).collect();
    let mut at = 0;
    while at < found.len() && found.len() < most {
        let next = ways.get(&found[at]).into_iter().flatten();
        let room = most - found.len();
        found.extend(next.filter(|id| seen.insert(**id)).take(room));
        at += 1;
    }
    found
}

/// The variable where the way to this place starts, also if that is a pointer.
fn start(place: &IrPlace) -> Option<LocalId> {
    match place {
        IrPlace::Local(id) | IrPlace::Deref(id) => Some(*id),
        IrPlace::Const(_) => None,
        IrPlace::Field { base, .. } | IrPlace::Index { base, .. } => start(base),
    }
}
