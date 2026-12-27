//! A closure in a variable that never leaves its function needs no block with a counter.
//!
//! In `let f = |x| x > least; xs.filter(f)`, `f` could go anywhere, so it is lowered as a function value that owns what it
//! took. If the program only calls `f`, or passes it to something that calls it, then its values become variables of the
//! function around it, and `f` a pointer to a closure on the stack, as if `|x| x > least` were written into each call. The
//! C compiler can put the code of such a closure where it is called.

use std::collections::{HashMap, HashSet};

use crate::codegen_c::{visit_inst_defs, visit_inst_reads, visit_term_reads};
use crate::crashes::targets;
use crate::ir::{BlockId, IrCallee, IrFunction, IrInst, IrLocal, IrModule, IrPlace, LocalId};
use crate::types::{FnType, Type, TypeRegistry};

/// Changes all closures in the program that never leave their function.
pub fn keep_here(module: &mut IrModule, registry: &TypeRegistry) {
    let is_kept = |f: &IrFunction| f.closure.as_ref().is_some_and(|closure| closure.owns);
    if !module.functions.iter().any(is_kept) {
        return;
    }
    let count = module.functions.len();
    let mut all = std::mem::take(&mut module.functions);
    all.extend(module.tests.iter().map(|test| test.func.clone()));
    let mut program = Program::of(all);
    for i in 0..program.functions.len() {
        for value in program.kept_in(i) {
            let place = program.place_of(i, value);
            if let Some(plan) = program.plan(i, place, registry) {
                program.apply(i, place, plan);
            }
        }
    }
    let tests = program.functions.split_off(count);
    module.tests.iter_mut().zip(tests).for_each(|(test, func)| test.func = func);
    module.functions = program.functions;
}

struct Program {
    functions: Vec<IrFunction>,
    /// Where the function of each closure is. One that is made in several places isn't in here.
    closures: HashMap<String, usize>,
}

/// What has to change so that one closure stays in its function.
struct Plan {
    /// The first value, and the variable that it goes into.
    value: LocalId,
    variable: LocalId,
    /// The value that has to be closed with the variable, by its number in the closure.
    closes: Option<usize>,
    uses: Uses,
}

/// Where a closure is used.
#[derive(Default)]
struct Uses {
    /// The locals that are the closure, and the pointers to them, by the function that they are in.
    same: HashMap<usize, HashSet<LocalId>>,
    pointers: HashMap<usize, HashSet<LocalId>>,
    /// The locals of these that are copies with an owner of their own.
    copies: HashMap<usize, HashSet<LocalId>>,
}

impl Program {
    fn of(functions: Vec<IrFunction>) -> Self {
        let mut made: HashMap<&str, usize> = HashMap::new();
        for inst in functions.iter().flat_map(insts) {
            if let IrInst::MakeClosure { function, .. } | IrInst::KeepClosure { function, .. } = inst {
                *made.entry(function).or_insert(0) += 1;
            }
        }
        let once = functions.iter().enumerate().filter(|(_, f)| made.get(&f.name[..]) == Some(&1));
        let closures = once.map(|(i, f)| (f.name.clone(), i)).collect();
        Self { functions, closures }
    }

    /// The closures that function `i` makes and that can be kept, the last one first: it can hold the ones before it.
    fn kept_in(&self, i: usize) -> Vec<LocalId> {
        let kept = insts(&self.functions[i]).filter_map(|inst| match inst {
            IrInst::KeepClosure { dst, .. } => Some(*dst),
            _ => None,
        });
        let mut kept: Vec<LocalId> = kept.collect();
        kept.reverse();
        kept
    }

    /// Where the closure `value` is made. A change of another one can move that.
    fn place_of(&self, i: usize, value: LocalId) -> (BlockId, usize) {
        let is_made = |inst: &IrInst| matches!(inst, IrInst::KeepClosure { dst, .. } if *dst == value);
        let mut blocks = self.functions[i].blocks.iter().enumerate();
        blocks.find_map(|(id, block)| Some((id, block.insts.iter().position(is_made)?))).expect("it is made once")
    }

    fn plan(&self, i: usize, (block, at): (BlockId, usize), registry: &TypeRegistry) -> Option<Plan> {
        let f = &self.functions[i];
        let IrInst::KeepClosure { dst: value, function, .. } = &f.blocks[block].insts[at] else { return None };
        // It goes into its variable at once.
        let next = f.blocks[block].insts[at + 1..].iter().find(|inst| !matches!(inst, IrInst::SetFlag { .. }));
        let Some(IrInst::CopyLocal { dst: variable, src }) = next else { return None };
        if src != value {
            return None;
        }
        let closure = &self.functions[*self.closures.get(function)?];
        let types = closure.captured().iter().map(|id| &closure.locals[*id].ty);
        let closed: Vec<usize> = types.enumerate().filter(|(_, ty)| registry.needs_drop(ty)).map(|(n, _)| n).collect();
        // With several of them, a crash would close them after everything else in the function, and not in their turn.
        let closes = match closed[..] {
            [] => None,
            [one] => Some(one),
            _ => return None,
        };
        let mut uses = Uses::default();
        self.find_uses(i, *variable, (Some(*value), true), &mut uses)?;
        let plan = Plan { value: *value, variable: *variable, closes, uses };
        (!self.is_used_after_the_end(i, (block, at), &plan)).then_some(plan)
    }

    /// Finds all locals of function `i` that are the closure in `first`. None if something else happens to one of them than
    /// that it is called. `value` is what `first` got it from, and `owns` says whether it is closed with `first`.
    fn find_uses(
        &self,
        i: usize,
        first: LocalId,
        (value, owns): (Option<LocalId>, bool),
        uses: &mut Uses,
    ) -> Option<()> {
        let f = &self.functions[i];
        let mut defs = vec![0; f.locals.len()];
        insts(f).for_each(|inst| visit_inst_defs(inst, &mut |id| defs[id] += 1));
        let is_once = |id: LocalId| defs[id] == 1;
        let given = usize::from(value.is_some());
        if defs[first] != given || value.is_some_and(|id| !is_once(id)) {
            return None;
        }
        let mut same: HashSet<LocalId> = value.into_iter().chain([first]).collect();
        let (mut copies, mut pointers) = (HashSet::new(), HashSet::new());
        loop {
            let before = same.len() + pointers.len();
            for inst in insts(f) {
                match inst {
                    IrInst::CopyLocal { dst, src } | IrInst::LoadPlace { dst, place: IrPlace::Local(src) }
                        if same.contains(src) =>
                    {
                        same.insert(*dst);
                        if copies.contains(src) {
                            copies.insert(*dst);
                        }
                    }
                    IrInst::CloneVal { dst, src, .. } if same.contains(src) => {
                        same.insert(*dst);
                        copies.insert(*dst);
                    }
                    IrInst::AddrOf { dst, place: IrPlace::Local(src), .. } if same.contains(src) => {
                        pointers.insert(*dst);
                    }
                    _ => {}
                }
            }
            if same.len() + pointers.len() == before {
                break;
            }
        }
        if !same.iter().filter(|id| **id != first).chain(&pointers).all(|id| is_once(*id)) {
            return None;
        }
        let is_other = |id: &LocalId| !same.contains(id) && !pointers.contains(id);
        let mut inside = Vec::new();
        for inst in insts(f) {
            match inst {
                IrInst::CopyLocal { src, .. }
                | IrInst::LoadPlace { place: IrPlace::Local(src), .. }
                | IrInst::CloneVal { src, .. }
                | IrInst::AddrOf { place: IrPlace::Local(src), .. }
                    if same.contains(src) => {}
                IrInst::Call { callee: IrCallee::Value(_), args, .. } if args.iter().all(is_other) => {}
                IrInst::Drop { local, .. } if same.contains(local) => {
                    let can_close = copies.contains(local) || Some(*local) == value || owns && *local == first;
                    if !can_close {
                        return None;
                    }
                }
                IrInst::MakeClosure { function, captured, .. } => {
                    for (n, _) in captured.iter().enumerate().filter(|(_, id)| pointers.contains(id)) {
                        inside.push((*self.closures.get(function)?, n));
                    }
                }
                _ => {
                    let mut is_free = true;
                    visit_inst_reads(inst, &mut |id| is_free &= is_other(&id));
                    if !is_free {
                        return None;
                    }
                }
            }
        }
        let mut is_free = true;
        f.blocks.iter().for_each(|block| visit_term_reads(&block.term, &mut |id| is_free &= is_other(&id)));
        if !is_free || uses.same.contains_key(&i) {
            return None;
        }
        uses.same.insert(i, same);
        uses.pointers.insert(i, pointers);
        uses.copies.insert(i, copies);
        inside
            .into_iter()
            .try_for_each(|(j, n)| self.find_uses(j, self.functions[j].captured()[n], (None, false), uses))
    }

    /// True if a copy of the closure is used when its variable is closed already, or if a new closure is made before the last
    /// one is closed.
    fn is_used_after_the_end(&self, i: usize, (block, at): (BlockId, usize), plan: &Plan) -> bool {
        let f = &self.functions[i];
        let same = &plan.uses.same[&i];
        let is_end = |inst: &IrInst| matches!(inst, IrInst::Drop { local, .. } if *local == plan.variable);
        let mut open: Vec<(BlockId, usize)> = Vec::new();
        for (id, block) in f.blocks.iter().enumerate() {
            open.extend(block.insts.iter().enumerate().filter(|(_, inst)| is_end(inst)).map(|(at, _)| (id, at + 1)));
        }
        let mut seen = HashSet::new();
        while let Some((id, from)) = open.pop() {
            let mut goes_on = true;
            for (n, inst) in f.blocks[id].insts.iter().enumerate().skip(from) {
                if (id, n) == (block, at) {
                    goes_on = false;
                    break;
                }
                let mut is_used = false;
                match inst {
                    IrInst::Drop { local, .. } => is_used = plan.uses.copies[&i].contains(local),
                    _ => visit_inst_reads(inst, &mut |local| is_used |= same.contains(&local)),
                }
                if is_used {
                    return true;
                }
            }
            if goes_on {
                open.extend(
                    targets(&f.blocks[id].term).into_iter().filter(|next| seen.insert(*next)).map(|next| (next, 0)),
                );
            }
        }
        // An old value in the variable would be closed right before the new one goes in there.
        f.blocks[block].insts[at..].iter().take_while(|inst| !matches!(inst, IrInst::CopyLocal { .. })).any(is_end)
    }

    fn apply(&mut self, i: usize, (block, at): (BlockId, usize), plan: Plan) {
        let f = &self.functions[i];
        let IrInst::KeepClosure { function, taken, .. } = f.blocks[block].insts[at].clone() else { return };
        let inside = &mut self.functions[self.closures[&function]];
        let closure = inside.closure.as_mut().unwrap();
        closure.owns = false;
        let ty = Type::make_ref(false, Type::Fn(Box::new(FnType { is_closure: true, ..closure.ty.clone() })));
        let types: Vec<Type> = closure.captured.iter().map(|id| inside.locals[*id].ty.clone()).collect();
        for (i, same) in &plan.uses.same {
            same.iter().for_each(|id| self.functions[*i].locals[*id].ty = ty.clone());
        }
        for (i, pointers) in &plan.uses.pointers {
            pointers.iter().for_each(|id| self.functions[*i].locals[*id].ty = Type::make_ref(true, ty.clone()));
        }

        let f = &mut self.functions[i];
        let mut new_local = |name: &str, ty: Type| {
            f.locals.push(IrLocal { id: f.locals.len(), name: name.to_string(), ty });
            f.locals.len() - 1
        };
        let (mut made, mut values, mut captured) = (Vec::new(), Vec::new(), Vec::new());
        for (ty, src) in types.into_iter().zip(taken) {
            let value = new_local("_taken", ty.clone());
            let dst = new_local("_outside", Type::make_ref(true, ty));
            made.push(IrInst::CopyLocal { dst: value, src });
            made.push(IrInst::AddrOf { dst, place: IrPlace::Local(value), mutable: false });
            values.push(value);
            captured.push(dst);
        }
        made.push(IrInst::MakeClosure { dst: plan.value, function, captured });
        f.blocks[block].insts.splice(at..=at, made);

        for (i, copies) in &plan.uses.copies {
            let is_gone = |id: &LocalId| copies.contains(id) || *id == plan.value;
            for inst in self.functions[*i].blocks.iter_mut().flat_map(|block| &mut block.insts) {
                if let IrInst::CloneVal { dst, src, .. } = inst
                    && copies.contains(dst)
                    && plan.uses.same[i].contains(src)
                {
                    *inst = IrInst::CopyLocal { dst: *dst, src: *src };
                }
            }
            for block in &mut self.functions[*i].blocks {
                block.insts.retain(|inst| !matches!(inst, IrInst::Drop { local, .. } if plan.uses.same[i].contains(local) && is_gone(local)));
            }
        }
        for block in &mut self.functions[i].blocks {
            block.insts.retain_mut(|inst| match (inst, plan.closes) {
                (IrInst::Drop { local, .. }, None) => *local != plan.variable,
                (IrInst::Drop { local, .. }, Some(n)) if *local == plan.variable => {
                    *local = values[n];
                    true
                }
                _ => true,
            });
        }
    }
}

fn insts(f: &IrFunction) -> impl Iterator<Item = &IrInst> {
    f.blocks.iter().flat_map(|block| &block.insts)
}
