//! Finds the locals that need no start value in C.
//!
//! Each local starts as `{0}`, so that a mistake in the compiler can't read what was in the memory before. For a struct
//! this is slow: clang writes the zeros into the gaps between the fields too, piece by piece, and computes a value for
//! each `none`. So a local starts without a value if its whole value is written before it is read, whichever way the
//! function takes. A crash leaves the function, and nothing reads a local after that unless it has to be closed. Those
//! aren't asked for here.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::codegen_c::{term_targets, visit_inst_defs, visit_inst_reads, visit_term_reads};
use crate::ir::{BlockId, IrCallee, IrFunction, IrInst, IrTerm, LocalId};

/// The locals of `wanted` that are always written before they are read. `blocks` are the ones that run at all.
pub fn written_before_read(f: &IrFunction, blocks: &HashSet<BlockId>, wanted: &HashSet<LocalId>) -> HashSet<LocalId> {
    let mut found = wanted.clone();
    if wanted.is_empty() {
        return found;
    }
    let mut writes = vec![HashSet::new(); f.blocks.len()];
    let mut ways_to = vec![Vec::new(); f.blocks.len()];
    // The blocks that read a local before they write it, so the value has to come from the blocks before.
    let mut todo = Vec::new();
    for block in f.blocks.iter().filter(|block| block.id == 0 || blocks.contains(&block.id)) {
        let written = &mut writes[block.id];
        let mut read = |local, written: &HashSet<LocalId>| {
            if wanted.contains(&local) && !written.contains(&local) {
                todo.push((block.id, local));
            }
        };
        for inst in &block.insts {
            visit_inst_reads(inst, &mut |local| read(local, written));
            // One field or one item is no whole value, so it doesn't count here.
            visit_inst_defs(inst, &mut |local| {
                if wanted.contains(&local) {
                    written.insert(local);
                }
            });
        }
        visit_term_reads(&block.term, &mut |local| read(local, written));
        let mut targets = Vec::new();
        term_targets(&block.term, &mut targets);
        for to in targets {
            ways_to[to].push(block.id);
        }
    }
    // One local after the other. Then it is enough to know for each block which local was there last. A note for each pair
    // of a block and a local needed 1 GB for a function with 2000 of both.
    todo.sort_unstable_by_key(|&(_, local)| local);
    let mut seen_for = vec![None; f.blocks.len()];
    let mut stack = Vec::new();
    for reads in todo.chunk_by(|a, b| a.1 == b.1) {
        let local = reads[0].1;
        stack.clear();
        for &(id, _) in reads {
            if seen_for[id].replace(local) != Some(local) {
                stack.push(id);
            }
        }
        while let Some(id) = stack.pop() {
            // At the start of the function nothing is written yet.
            if id == 0 {
                found.remove(&local);
                break;
            }
            for &from in &ways_to[id] {
                if seen_for[from] != Some(local) && !writes[from].contains(&local) {
                    seen_for[from] = Some(local);
                    stack.push(from);
                }
            }
        }
    }
    found
}

/// Where a block is in the C code.
#[derive(Clone, Copy)]
pub struct Place {
    /// The braces around it: those of a loop, if there are any.
    pub braces: Option<usize>,
    pub order: (BlockId, usize),
}

/// The locals that get their value in a block that leaves the function, and that only the rest of this block reads: what a
/// call gives, a text that starts empty, and the result of a function that can fail. They can be declared at this place.
/// At the start of the function, clang would write zeros into them each time, also if this block never runs.
///
/// The structs `from_c` are results too large for registers. Then it doesn't matter where the block goes: C writes such a
/// result right into a variable that is declared there, and otherwise clang copies it once more.
///
/// The variables in `large` get such a result from a function of the program. Other blocks can read these too, if they come
/// later in the C code and see what is declared at the call.
pub fn declared_later(
    f: &IrFunction,
    blocks: &HashSet<BlockId>,
    from_c: &HashSet<LocalId>,
    large: &HashSet<LocalId>,
    inside: &BTreeMap<LocalId, LocalId>,
    place: impl Fn(BlockId) -> Place,
) -> HashSet<LocalId> {
    let runs = |id: BlockId| id == 0 || blocks.contains(&id);
    let mut found: HashMap<LocalId, (BlockId, usize)> = HashMap::new();
    for block in f.blocks.iter().filter(|block| runs(block.id)) {
        let leaves = matches!(block.term, IrTerm::Return(_));
        for (at, inst) in block.insts.iter().enumerate() {
            let dst = match inst {
                IrInst::Call { dst: Some(dst), .. } if from_c.contains(dst) || large.contains(dst) => dst,
                _ if !leaves => continue,
                IrInst::Call { dst: Some(dst), callee, .. } if !matches!(callee, IrCallee::Text(_)) => dst,
                IrInst::Format { dst, parts } if parts.is_empty() => dst,
                IrInst::MakeOk { dst, .. } | IrInst::MakeErr { dst, .. } => dst,
                _ => continue,
            };
            // If it is written at two places, that is found below.
            found.entry(*dst).or_insert((block.id, at));
        }
    }
    if found.is_empty() {
        return HashSet::new();
    }
    let mut others = HashSet::new();
    // Who reads a value that stays in another variable reads that one.
    let outermost = |local| std::iter::successors(Some(local), |inner| inside.get(inner).copied()).last().unwrap_or(local);
    // Whether what is declared in the block `from` is there in another block.
    let is_seen = |local: LocalId, from: BlockId, to: BlockId| {
        let (from, to) = (place(from), place(to));
        large.contains(&local) && to.order > from.order && (from.braces.is_none() || from.braces == to.braces)
    };
    for block in f.blocks.iter().filter(|block| runs(block.id)) {
        for (at, inst) in block.insts.iter().enumerate() {
            let here = (block.id, at);
            visit_inst_defs(inst, &mut |local| {
                if found.get(&local).is_some_and(|&call| call != here) {
                    others.insert(local);
                }
            });
            visit_inst_reads(inst, &mut |local| {
                let local = outermost(local);
                let is_before = |(id, call)| if id == block.id { at <= call } else { !is_seen(local, id, block.id) };
                if found.get(&local).is_some_and(|&call| is_before(call)) {
                    others.insert(local);
                }
            });
        }
        visit_term_reads(&block.term, &mut |local| {
            let local = outermost(local);
            if found.get(&local).is_some_and(|&(id, _)| id != block.id && !is_seen(local, id, block.id)) {
                others.insert(local);
            }
        });
    }
    found.into_keys().filter(|local| !others.contains(local)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{IrBlock, IrPlace};
    use crate::span::Span;
    use crate::types::Type;

    /// Local 0 is asked for, 1 is the condition, 2 and 3 are other values.
    fn found(blocks: Vec<(Vec<IrInst>, IrTerm)>) -> bool {
        let f = function(blocks);
        let all = f.blocks.iter().map(|block| block.id).collect();
        written_before_read(&f, &all, &HashSet::from([0])).contains(&0)
    }

    fn function(blocks: Vec<(Vec<IrInst>, IrTerm)>) -> IrFunction {
        let blocks: Vec<IrBlock> =
            blocks.into_iter().enumerate().map(|(id, (insts, term))| IrBlock { id, insts, term }).collect();
        IrFunction {
            name: "f".to_string(),
            params: Vec::new(),
            return_type: Type::Void,
            error_type: None,
            locals: Vec::new(),
            blocks,
            loop_regions: Vec::new(),
            closure: None,
            starts: None,
            in_registers: Default::default(),
            with_next: false,
            declared_at: None,
        }
    }

    fn write() -> IrInst {
        IrInst::CopyLocal { dst: 0, src: 2 }
    }

    fn read() -> IrInst {
        IrInst::CopyLocal { dst: 3, src: 0 }
    }

    fn write_field() -> IrInst {
        let base = Box::new(IrPlace::Local(0));
        let place = IrPlace::Field {
            base,
            struct_name: "S".to_string(),
            field_name: "a".to_string(),
            field_idx: 0,
            auto_deref_count: 0,
        };
        IrInst::StorePlace { place, val: 2 }
    }

    fn borrow() -> IrInst {
        IrInst::AddrOf { dst: 3, place: IrPlace::Local(0), mutable: true }
    }

    fn split(then_bb: usize, else_bb: usize) -> IrTerm {
        IrTerm::Branch { cond: 1, then_bb, else_bb }
    }

    #[test]
    fn a_value_that_every_way_writes_needs_no_start() {
        assert!(found(vec![(vec![write(), read()], IrTerm::Return(None))]));
        assert!(found(vec![
            (vec![], split(1, 2)),
            (vec![write()], IrTerm::Jump(3)),
            (vec![write()], IrTerm::Jump(3)),
            (vec![read()], IrTerm::Return(None)),
        ]));
        // The other way leaves the function.
        assert!(found(vec![
            (vec![], split(1, 2)),
            (vec![write()], IrTerm::Jump(3)),
            (vec![], IrTerm::Return(None)),
            (vec![read()], IrTerm::Return(None)),
        ]));
        // Each round of the loop writes it again.
        assert!(found(vec![
            (vec![], IrTerm::Jump(1)),
            (vec![], split(2, 3)),
            (vec![write(), read(), write_field()], IrTerm::Jump(1)),
            (vec![], IrTerm::Return(None)),
        ]));
    }

    /// Whether local 0 is declared where it gets its value. The blocks from 2 on are in the braces of a loop.
    fn later(blocks: Vec<(Vec<IrInst>, IrTerm)>, from_c: &[LocalId], large: &[LocalId]) -> bool {
        let set = |locals: &[LocalId]| locals.iter().copied().collect::<HashSet<_>>();
        let place = |id| Place { braces: (id >= 2).then_some(0), order: (id, 0) };
        declared_later(&function(blocks), &set(&[0, 1, 2, 3]), &set(from_c), &set(large), &BTreeMap::new(), place).contains(&0)
    }

    /// Local 0 is a struct that a function of the program gives.
    #[test]
    fn a_large_result_is_declared_at_the_call() {
        let callee = || IrCallee::Function("g".to_string());
        let call = || IrInst::Call { dst: Some(0), callee: callee(), args: Vec::new(), at: Span::default() };
        let is_later = |blocks| later(blocks, &[], &[0]);
        let out = || (vec![], IrTerm::Return(None));
        assert!(is_later(vec![(vec![call(), borrow()], IrTerm::Jump(1)), (vec![read()], IrTerm::Jump(0))]), "a loop");
        assert!(is_later(vec![(vec![call()], IrTerm::Jump(2)), out(), (vec![read()], IrTerm::Jump(1))]), "in a loop");
        let in_loop = |last| vec![(vec![], IrTerm::Jump(2)), out(), (vec![call()], IrTerm::Jump(3)), last];
        assert!(is_later(in_loop((vec![read()], IrTerm::Jump(2)))), "inside of the same loop");
        let after = vec![(vec![], IrTerm::Jump(2)), (vec![read()], IrTerm::Return(None)), (vec![call()], IrTerm::Jump(1))];
        assert!(!is_later(after), "after the loop");
        assert!(!is_later(vec![(vec![read()], IrTerm::Jump(1)), (vec![call()], IrTerm::Jump(0))]), "earlier in the code");
        assert!(!is_later(vec![(vec![call(), read(), call()], IrTerm::Jump(1)), out()]), "two calls");
    }

    /// Local 0 is a struct that C gives.
    #[test]
    fn a_struct_from_c_is_declared_at_the_call() {
        let is_later =
            |blocks| later(blocks, &[0], &[]);
        let call = || {
            let callee = IrCallee::Function("g".to_string());
            IrInst::Call { dst: Some(0), callee, args: Vec::new(), at: Span::default() }
        };
        let read = || IrInst::CopyLocal { dst: 2, src: 0 };
        let out = || (vec![], IrTerm::Return(None));
        assert!(is_later(vec![(vec![call(), read(), read()], IrTerm::Jump(1)), out()]), "read in the same block");
        assert!(!is_later(vec![(vec![call()], IrTerm::Jump(1)), (vec![read()], IrTerm::Return(None))]), "in the next");
        assert!(!is_later(vec![(vec![read(), call()], IrTerm::Jump(0))]), "in the next round");
        assert!(!is_later(vec![(vec![call(), read(), call()], IrTerm::Jump(1)), out()]), "two calls");
    }

    #[test]
    fn a_value_for_the_way_out_is_declared_there() {
        let is_later =
            |blocks| later(blocks, &[], &[]);
        let callee = || IrCallee::Function("g".to_string());
        let call = || IrInst::Call { dst: Some(0), callee: callee(), args: Vec::new(), at: Span::default() };
        let fail = || IrInst::MakeErr { dst: 0, err: 2, res_ty: Type::Void };
        let leave = || IrTerm::Return(Some(0));
        assert!(is_later(vec![(vec![call(), read()], IrTerm::Return(None))]));
        assert!(is_later(vec![(vec![], split(1, 2)), (vec![fail()], leave()), (vec![], IrTerm::Return(None))]));
        assert!(is_later(vec![(vec![call(), borrow(), write_field()], leave())]));
        // The function goes on after it, maybe in a loop.
        assert!(!is_later(vec![(vec![call(), read()], IrTerm::Jump(1)), (vec![], IrTerm::Return(None))]));
        // Another block or something before it needs the value too.
        assert!(!is_later(vec![(vec![read()], split(1, 2)), (vec![call()], leave()), (vec![], IrTerm::Return(None))]));
        assert!(!is_later(vec![(vec![read(), call()], leave())]));
        assert!(!is_later(vec![(vec![], split(1, 2)), (vec![call()], leave()), (vec![], leave())]));
        // It is written twice.
        assert!(!is_later(vec![(vec![call(), read(), call()], leave())]));
        assert!(!is_later(vec![(vec![], split(1, 2)), (vec![call()], leave()), (vec![fail()], leave())]));
    }

    #[test]
    fn a_value_that_one_way_leaves_out_keeps_its_start() {
        assert!(!found(vec![(vec![read(), write()], IrTerm::Return(None))]));
        assert!(!found(vec![(vec![], IrTerm::Return(Some(0)))]));
        assert!(!found(vec![
            (vec![], split(1, 2)),
            (vec![write()], IrTerm::Jump(3)),
            (vec![], IrTerm::Jump(3)),
            (vec![read()], IrTerm::Return(None)),
        ]));
        // The loop may run zero times.
        assert!(!found(vec![
            (vec![], IrTerm::Jump(1)),
            (vec![], split(2, 3)),
            (vec![write()], IrTerm::Jump(1)),
            (vec![read()], IrTerm::Return(None)),
        ]));
        // Only the second round has a value.
        assert!(!found(vec![
            (vec![], IrTerm::Jump(1)),
            (vec![read(), write()], split(1, 2)),
            (vec![], IrTerm::Return(None)),
        ]));
        // One field, or a pointer that somebody could write through.
        assert!(!found(vec![(vec![write_field(), read()], IrTerm::Return(None))]));
        assert!(!found(vec![(vec![borrow(), write(), read()], IrTerm::Return(None))]));
    }
}
