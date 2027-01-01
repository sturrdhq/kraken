//! Lets C write a struct right into the variable that gets it in the end.
//!
//! In `let b = turn(a)`, `total += b.x`, `a = b`, the variable `b` can be `a` itself, because nothing reads the old `a`
//! after the call. Then the result isn't copied from one to the other. clang doesn't see this, also not in `a = turn(a)`.
//! This is for x86-64, where the address of the result goes to C like a first argument, and the call has a copy of `a` on
//! the stack. On ARM only clang can write such a call.

use std::collections::{HashMap, HashSet};

use crate::codegen_c::{visit_inst_defs, visit_inst_reads, visit_term_reads};
use crate::ir::{IrCallee, IrFunction, IrInst, IrPlace, LocalId};

/// A place in the function that uses a local: the block, and which instruction in it. The end of a block is `usize::MAX`.
type Use = (usize, usize);

/// `is_from_c` knows the functions in C that write their result into the memory of the caller.
pub fn write_straight(f: &mut IrFunction, is_from_c: impl Fn(&str) -> bool) {
    let mut calls = Vec::new();
    for (b, block) in f.blocks.iter().enumerate() {
        let insts = block.insts.iter().enumerate();
        calls.extend(insts.filter_map(|(i, inst)| match inst {
            IrInst::Call { callee: IrCallee::Function(name), .. } if is_from_c(name) => Some((b, i)),
            _ => None,
        }));
    }
    if calls.is_empty() {
        return;
    }
    let mut uses: HashMap<LocalId, Vec<Use>> = HashMap::new();
    let mut others: HashSet<LocalId> = f.given().collect();
    for (b, block) in f.blocks.iter().enumerate() {
        for (i, inst) in block.insts.iter().enumerate() {
            let is_by_value = uses_by_value(inst);
            each_use(inst, &mut |local| {
                uses.entry(local).or_default().push((b, i));
                if !is_by_value {
                    others.insert(local);
                }
            });
        }
        visit_term_reads(&block.term, &mut |local| uses.entry(local).or_default().push((b, usize::MAX)));
    }
    for (b, call) in calls {
        // The next variable can be one that goes to a third one.
        while let Some((from, to, copy)) = next_copy(f, &uses, &others, (b, call)) {
            let block = &mut f.blocks[b];
            block.insts[call..copy].iter_mut().for_each(|inst| rename(inst, from, to));
            // Taken out below, so that the numbers of the others stay right.
            block.insts[copy] = IrInst::CopyLocal { dst: to, src: to };
            let mut moved = uses.remove(&from).unwrap_or_default();
            moved.retain(|&(_, i)| i != copy);
            let all = uses.entry(to).or_default();
            all.retain(|&(at, i)| (at, i) != (b, copy));
            all.extend(moved);
        }
    }
    for block in &mut f.blocks {
        block.insts.retain(|inst| !does_nothing(inst));
    }
}

/// The variable that gets the result of `call`, the one that it is copied to, and the instruction that does this, if both
/// can be the same.
fn next_copy(
    f: &IrFunction,
    uses: &HashMap<LocalId, Vec<Use>>,
    others: &HashSet<LocalId>,
    (b, call): Use,
) -> Option<(LocalId, LocalId, usize)> {
    let insts = &f.blocks[b].insts;
    let IrInst::Call { dst: Some(from), args, .. } = &insts[call] else { return None };
    let of_from = uses.get(from)?;
    let copy = of_from.iter().map(|&(_, i)| i).max()?;
    let is_here = of_from.iter().all(|&(at, i)| at == b && i >= call);
    if !is_here || copy == usize::MAX || others.contains(from) || args.contains(from) {
        return None;
    }
    let to = match &insts[copy] {
        IrInst::CopyLocal { dst, src } if src == from => dst,
        IrInst::StorePlace { place: IrPlace::Local(dst), val } if val == from => dst,
        _ => return None,
    };
    let is_written_again = insts[call + 1..copy].iter().any(|inst| written(inst) == Some(*from) && !does_nothing(inst));
    let is_free = uses[to].iter().all(|&(at, i)| at != b || i <= call || i >= copy);
    let is_same = f.locals[*from].ty == f.locals[*to].ty;
    (from != to && is_same && is_free && !is_written_again && !others.contains(to)).then_some((*from, *to, copy))
}

/// What is left of a copy after both variables have become one.
fn does_nothing(inst: &IrInst) -> bool {
    matches!(inst, IrInst::CopyLocal { dst, src } if dst == src)
}

/// Whether the instruction only reads and writes values, and no address of a variable stays anywhere.
fn uses_by_value(inst: &IrInst) -> bool {
    match inst {
        IrInst::Call { callee, .. } => matches!(callee, IrCallee::Function(_)),
        IrInst::CopyLocal { .. } | IrInst::LoadPlace { .. } | IrInst::StorePlace { .. } => true,
        _ => false,
    }
}

/// The local that gets a whole new value.
fn written(inst: &IrInst) -> Option<LocalId> {
    match inst {
        IrInst::Call { dst, .. } => *dst,
        IrInst::CopyLocal { dst, .. } | IrInst::LoadPlace { dst, .. } => Some(*dst),
        IrInst::StorePlace { place: IrPlace::Local(dst), .. } => Some(*dst),
        _ => None,
    }
}

fn each_use(inst: &IrInst, on: &mut impl FnMut(LocalId)) {
    visit_inst_reads(inst, on);
    match inst {
        IrInst::StorePlace { place: IrPlace::Local(dst), .. } => on(*dst),
        _ => visit_inst_defs(inst, on),
    }
}

/// Only for instructions that `uses_by_value` knows.
fn rename(inst: &mut IrInst, from: LocalId, to: LocalId) {
    let change = |local: &mut LocalId| {
        if *local == from {
            *local = to;
        }
    };
    match inst {
        IrInst::Call { dst, args, .. } => args.iter_mut().chain(dst).for_each(change),
        IrInst::CopyLocal { dst, src } => [dst, src].into_iter().for_each(change),
        IrInst::LoadPlace { dst, place } => {
            change(dst);
            rename_in_place(place, from, to);
        }
        IrInst::StorePlace { place, val } => {
            change(val);
            rename_in_place(place, from, to);
        }
        _ => {}
    }
}

fn rename_in_place(place: &mut IrPlace, from: LocalId, to: LocalId) {
    match place {
        IrPlace::Local(local) if *local == from => *local = to,
        IrPlace::Field { base, .. } | IrPlace::Index { base, .. } => rename_in_place(base, from, to),
        IrPlace::Local(_) | IrPlace::Deref(_) | IrPlace::Const(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{IrBlock, IrLocal, IrTerm};
    use crate::span::Span;
    use crate::types::{IntType, Type};

    const A: LocalId = 0;
    const B: LocalId = 1;
    const C: LocalId = 2;
    const NUMBER: LocalId = 3;

    fn turn(dst: LocalId, arg: LocalId) -> IrInst {
        let callee = IrCallee::Function("turn".to_string());
        IrInst::Call { dst: Some(dst), callee, args: vec![arg], at: Span::default() }
    }

    fn copy(dst: LocalId, src: LocalId) -> IrInst {
        IrInst::CopyLocal { dst, src }
    }

    fn field(of: LocalId) -> IrPlace {
        let (base, struct_name, field_name) = (Box::new(IrPlace::Local(of)), "Ball".to_string(), "x".to_string());
        IrPlace::Field { base, struct_name, field_name, field_idx: 0, auto_deref_count: 0 }
    }

    fn read(of: LocalId) -> IrInst {
        IrInst::LoadPlace { dst: NUMBER, place: field(of) }
    }

    /// The instructions of the first block, after `turn` may write its result straight. The second block reads `a`.
    fn after(insts: Vec<IrInst>, last: Vec<IrInst>) -> String {
        let ty = |id| if id == NUMBER { Type::Int(IntType::I64) } else { Type::Struct("Ball".to_string()) };
        let mut f = IrFunction {
            name: "f".to_string(),
            params: Vec::new(),
            return_type: Type::Void,
            error_type: None,
            locals: (0..4).map(|id| IrLocal { id, name: String::new(), ty: ty(id) }).collect(),
            blocks: vec![
                IrBlock { id: 0, insts, term: IrTerm::Jump(1) },
                IrBlock { id: 1, insts: last, term: IrTerm::Return(None) },
            ],
            loop_regions: Vec::new(),
            closure: None,
            with_next: false,
            declared_at: None,
            starts: None,
            in_registers: Default::default(),
        };
        write_straight(&mut f, |name| name == "turn");
        format!("{:?}", f.blocks[0].insts)
    }

    fn stays(insts: Vec<IrInst>, last: Vec<IrInst>, why: &str) {
        assert_eq!(after(insts.clone(), last), format!("{insts:?}"), "{why}");
    }

    #[test]
    fn a_result_goes_straight_into_the_last_variable() {
        let change = |of| IrInst::StorePlace { place: field(of), val: NUMBER };
        let store = |dst, val| IrInst::StorePlace { place: IrPlace::Local(dst), val };
        let end = || vec![read(A)];
        assert_eq!(after(vec![turn(B, A), store(A, B)], end()), format!("{:?}", [turn(A, A)]));
        let through = vec![turn(B, A), read(B), change(B), copy(C, B), copy(A, C)];
        assert_eq!(after(through, end()), format!("{:?}", [turn(A, A), read(A), change(A)]));
        let twice = vec![turn(B, A), copy(A, B), turn(C, A), copy(A, C)];
        assert_eq!(after(twice, end()), format!("{:?}", [turn(A, A), turn(A, A)]));
    }

    #[test]
    fn a_result_stays_apart_if_something_can_see_it() {
        let pointer = |to| IrInst::AddrOf { dst: NUMBER, place: IrPlace::Local(to), mutable: false };
        let end = || vec![read(A)];
        stays(vec![turn(B, A), read(A), copy(A, B)], end(), "the old value is read after the call");
        stays(vec![turn(B, A), copy(A, B), read(B)], end(), "both are read after the copy");
        stays(vec![turn(B, A), copy(A, B)], vec![read(B)], "both are read in the next block");
        stays(vec![pointer(A), turn(B, A), copy(A, B)], end(), "a pointer leads to the variable");
        stays(vec![turn(B, A), pointer(B), copy(A, B)], end(), "a pointer leads to the result");
        stays(vec![turn(B, A), copy(B, C), copy(A, B)], end(), "the result is replaced by another one");
        stays(vec![read(B), turn(B, A), copy(A, B)], end(), "the result of the round before is read");
        stays(vec![turn(B, B), copy(A, B)], end(), "the call gets the result of the round before");
    }
}
