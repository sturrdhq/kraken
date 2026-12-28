//! Hands on the result of a call, if a function does nothing with it but take it apart and put it together again.
//!
//! In `return try f()`, the value goes out of the result of `f` and into a new one, and so does the error. If both have the
//! same type, the first result is as good. clang doesn't see that: a struct of 72 bytes was copied twice for each function
//! on the way. The same is true for `let x = try f()` before a `return x`, and for `try f()` at the end of a function that
//! gives nothing.

use std::collections::{HashMap, HashSet};

use crate::codegen_c::term_targets;
use crate::ir::{BlockId, IrFunction, IrInst, IrTerm, LocalId};
use crate::types::Type;

/// What still happens on the way from the test to the `return`.
#[derive(Clone, PartialEq)]
enum Step {
    Flag(LocalId, bool),
    /// Closes something else. With the flag that says whether to, and what the way has set it to.
    Close(LocalId, Option<(LocalId, Option<bool>)>),
}

pub fn hand_on(f: &mut IrFunction) {
    let Some(err) = f.error_type.clone() else { return };
    let own = Type::Fallible { ok: Box::new(f.return_type.clone()), err: Box::new(err) };
    let mut has_changed = false;
    for id in 0..f.blocks.len() {
        let block = &f.blocks[id];
        let IrTerm::Branch { cond, then_bb, else_bb } = block.term else { continue };
        let Some(IrInst::IsOk { dst, res, res_ty }) = block.insts.last() else { continue };
        if *dst != cond || *res_ty != own {
            continue;
        }
        let res = *res;
        let Some(steps) = steps_to_return(f, res, then_bb, true) else { continue };
        let Some(other) = steps_to_return(f, res, else_bb, false) else { continue };
        let Some(steps) = same(steps, other) else { continue };
        let block = &mut f.blocks[id];
        block.insts.pop();
        block.insts.extend(steps.into_iter().map(|step| match step {
            Step::Flag(flag, active) => IrInst::SetFlag { flag, active },
            Step::Close(local, flag) => IrInst::Drop { local, flag: flag.map(|(flag, _)| flag) },
        }));
        block.term = IrTerm::Return(Some(res));
        has_changed = true;
    }
    if has_changed {
        empty_what_never_runs(f);
    }
}

/// The steps from the block `at` to a `return` of the same result as `res`, or `None` if anything else happens there.
fn steps_to_return(f: &IrFunction, res: LocalId, mut at: BlockId, is_ok: bool) -> Option<Vec<Step>> {
    let mut steps = Vec::new();
    let mut flags: HashMap<LocalId, bool> = HashMap::new();
    // The variables with the value or the error out of `res`, and the one with the new result.
    let mut parts: HashSet<LocalId> = HashSet::new();
    let mut whole = None;
    let mut seen = HashSet::new();
    while seen.insert(at) {
        for inst in &f.blocks[at].insts {
            match inst {
                IrInst::SetFlag { flag, active } => {
                    flags.insert(*flag, *active);
                    steps.push(Step::Flag(*flag, *active));
                }
                IrInst::UnwrapOk { dst, res: from, .. } if is_ok && *from == res => _ = parts.insert(*dst),
                IrInst::UnwrapErr { dst, res: from, .. } if !is_ok && *from == res => _ = parts.insert(*dst),
                IrInst::CopyLocal { dst, src } if parts.contains(src) => _ = parts.insert(*dst),
                IrInst::MakeOk { dst, val, .. } if is_ok => {
                    // Without a value, there is only one result without an error.
                    if !val.map_or(f.return_type == Type::Void, |val| parts.contains(&val)) {
                        return None;
                    }
                    whole = Some(*dst);
                }
                IrInst::MakeErr { dst, err, .. } if !is_ok && parts.contains(err) => whole = Some(*dst),
                IrInst::Drop { local, flag } => {
                    let flag = flag.map(|flag| (flag, flags.get(&flag).copied()));
                    if matches!(flag, Some((_, Some(false)))) {
                        continue;
                    }
                    if *local == res || parts.contains(local) || whole == Some(*local) {
                        return None;
                    }
                    steps.push(Step::Close(*local, flag));
                }
                _ => return None,
            }
        }
        match f.blocks[at].term {
            IrTerm::Jump(next) => at = next,
            IrTerm::Return(Some(result)) if whole == Some(result) => return Some(steps),
            _ => return None,
        }
    }
    None
}

/// The steps of both ways, if they are the same. A flag that only one of them sets belongs to a part of the result.
fn same(one: Vec<Step>, other: Vec<Step>) -> Option<Vec<Step>> {
    let flags = |steps: &[Step]| -> HashSet<LocalId> {
        steps.iter().filter_map(|step| if let Step::Flag(flag, _) = step { Some(*flag) } else { None }).collect()
    };
    let both = &flags(&one) & &flags(&other);
    let only_both = |steps: Vec<Step>| -> Vec<Step> {
        steps.into_iter().filter(|step| !matches!(step, Step::Flag(flag, _) if !both.contains(flag))).collect()
    };
    let (one, other) = (only_both(one), only_both(other));
    (one == other).then_some(one)
}

/// The blocks keep their numbers, because the loops of the function know them.
fn empty_what_never_runs(f: &mut IrFunction) {
    let mut runs = vec![false; f.blocks.len()];
    let mut open = vec![0];
    while let Some(id) = open.pop() {
        if !std::mem::replace(&mut runs[id], true) {
            term_targets(&f.blocks[id].term, &mut open);
        }
    }
    for block in f.blocks.iter_mut().filter(|block| !runs[block.id]) {
        block.insts.clear();
        block.term = IrTerm::Unreachable;
    }
}
