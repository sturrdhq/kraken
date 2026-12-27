//! Gives a function that takes a closure a version of its own for each closure.
//!
//! In `each(&xs, |x| total += x)`, `each` calls the closure through a pointer to its code. The C compiler only sees
//! where that goes if it puts all of `each` into its caller, and it doesn't do that with a large function. So `each` is
//! written out once more here, with a direct call. Rust does the same for every `impl Fn`.
//!
//! A closure that is kept, as in `let f = older(17)`, is called directly too, if `older` always gives the same one.

use std::collections::{HashMap, HashSet};

use crate::codegen_c::visit_inst_defs;
use crate::ir::{IrCallee, IrConst, IrFunction, IrInst, IrModule, IrPlace, IrTerm, LocalId};
use crate::types::Type;

/// A version can hold closures that go into the next version. A function that puts its closure into a new one, and calls
/// itself with that, would never end.
const MAX_DEPTH: usize = 4;

/// How many instructions all versions of one function can have together. After that, a closure goes through a pointer.
const MAX_SIZE: usize = 40_000;

/// The function of the closure that a local points at.
type Known = HashMap<LocalId, String>;

struct Versions {
    /// The functions that can get a version, as they were lowered.
    first: HashMap<String, IrFunction>,
    /// The names of the versions that are there, by the function and the closures it gets.
    made: HashMap<(String, Vec<(usize, String)>), String>,
    /// How many instructions the versions of a function have so far.
    sizes: HashMap<String, usize>,
    /// How many versions there are around the function of a closure.
    depths: HashMap<String, usize>,
    /// The closure that a function gives, if it is always the same one.
    gives: HashMap<String, String>,
}

pub fn write_out(module: &mut IrModule) {
    if !module.functions.iter().any(|f| f.closure.is_some()) {
        return;
    }
    let is_needed = |f: &&IrFunction| f.closure.is_some() || takes_closure(f);
    let mut versions = Versions {
        first: module.functions.iter().filter(is_needed).map(|f| (f.name.clone(), f.clone())).collect(),
        made: HashMap::new(),
        sizes: HashMap::new(),
        depths: HashMap::new(),
        gives: HashMap::new(),
    };
    let mut outside = versions.find_kept(module);
    let mut functions = Vec::with_capacity(module.functions.len());
    for f in std::mem::take(&mut module.functions) {
        let known = outside.remove(&f.name).unwrap_or_default();
        versions.write(f, known, 0, &mut functions);
    }
    for test in &mut module.tests {
        versions.write(test.func.clone(), Known::new(), 0, &mut functions);
        test.func = functions.pop().unwrap();
    }
    // Nobody needs a function any more that only has versions now.
    loop {
        let all = functions.iter().chain(module.tests.iter().map(|test| &test.func));
        let used: HashSet<&str> = all.flat_map(|f| names_in(f).filter(|name| f.name != *name)).collect();
        let is_gone = |f: &&IrFunction| versions.first.contains_key(&f.name) && !used.contains(&f.name[..]);
        let gone: HashSet<String> = functions.iter().filter(is_gone).map(|f| f.name.clone()).collect();
        if gone.is_empty() {
            break;
        }
        functions.retain(|f| !gone.contains(&f.name));
    }
    module.functions = functions;
}

impl Versions {
    /// Finds out which functions always give the same closure that is kept. Gives the locals of each closure that are such a
    /// closure outside of it.
    fn find_kept(&mut self, module: &IrModule) -> HashMap<String, Known> {
        let mut outside: HashMap<String, Known> = HashMap::new();
        let is_closure = |ty: &Type| is_value(ty) || ty.as_closure().is_some();
        let has_one = |f: &IrFunction| f.captured().iter().any(|id| is_closure(&f.locals[*id].ty));
        let is_kept = |f: &IrFunction| f.closure.as_ref().is_some_and(|closure| closure.owns);
        if !module.functions.iter().any(|f| is_kept(f) || has_one(f)) {
            return outside;
        }
        let all = || module.functions.iter().chain(module.tests.iter().map(|test| &test.func));
        loop {
            let mut found = false;
            for f in all() {
                let known = self.closures_in(f, outside.get(&f.name).cloned().unwrap_or_default());
                let mut given = f.blocks.iter().filter_map(|block| match &block.term {
                    IrTerm::Return(value) => Some(value.and_then(|id| known.get(&id))),
                    _ => None,
                });
                if let Some(Some(first)) = given.next()
                    && is_value(&f.return_type)
                    && given.all(|other| other == Some(first))
                {
                    found |= self.gives.insert(f.name.clone(), first.clone()).is_none();
                }
                for inst in f.blocks.iter().flat_map(|block| &block.insts) {
                    // What a closure uses is behind a pointer, and what it took is the value itself.
                    let (function, given): (_, Vec<_>) = match inst {
                        IrInst::MakeClosure { function, captured, .. } => {
                            (function, captured.iter().map(|pointer| pointed_at(f, *pointer)).collect())
                        }
                        IrInst::KeepClosure { function, taken, .. } => {
                            (function, taken.iter().copied().map(Some).collect())
                        }
                        _ => continue,
                    };
                    let Some(inside) = self.first.get(function) else { continue };
                    for (id, local) in inside.captured().iter().zip(given) {
                        if let Some(name) = local.and_then(|local| known.get(&local)) {
                            let known = outside.entry(function.clone()).or_default();
                            let before = known.insert(*id, name.clone());
                            debug_assert!(
                                before.as_ref().is_none_or(|old| old == name),
                                "a closure is made in one place"
                            );
                            found |= before.is_none();
                        }
                    }
                }
            }
            if !found {
                return outside;
            }
        }
    }

    /// Adds `f` to `out`, after all versions that it calls. `known` are the closures that it gets, and `depth` is how
    /// many versions there are around it.
    fn write(&mut self, mut f: IrFunction, known: Known, depth: usize, out: &mut Vec<IrFunction>) {
        let known = self.closures_in(&f, known);
        // In a version, the closures in it are written out, too: they can use the closure that it gets.
        let mut inside: HashMap<String, String> = HashMap::new();
        if depth > 0 {
            for i in 0..f.blocks.len() {
                for j in 0..f.blocks[i].insts.len() {
                    let IrInst::MakeClosure { function, captured, .. } = &f.blocks[i].insts[j] else { continue };
                    let Some(first) = self.first.get(function) else { continue };
                    let mut version = first.clone();
                    let number = function.split(" in ").next().unwrap_or(function);
                    let name = format!("{number} in {}", f.name);
                    version.name = name.clone();
                    let given = first.captured().iter().zip(captured).filter_map(|(id, pointer)| {
                        let closure = known.get(&pointed_at(&f, *pointer)?)?;
                        Some((*id, inside.get(closure).unwrap_or(closure).clone()))
                    });
                    let given = given.collect();
                    inside.insert(function.clone(), name.clone());
                    self.depths.insert(name.clone(), depth);
                    self.write(version, given, depth, out);
                    let IrInst::MakeClosure { function, .. } = &mut f.blocks[i].insts[j] else { unreachable!() };
                    *function = name;
                }
            }
        }
        let known: Known = known.into_iter().map(|(id, name)| (id, inside.get(&name).cloned().unwrap_or(name))).collect();
        for block in &mut f.blocks {
            for inst in &mut block.insts {
                let IrInst::Call { callee, args, .. } = inst else { continue };
                match callee {
                    IrCallee::Value(closure) => {
                        if let Some(function) = known.get(closure) {
                            *callee = IrCallee::Closure { function: function.clone(), closure: *closure };
                        }
                    }
                    IrCallee::Function(name) => {
                        let is_closure = |id: LocalId| f.locals[id].ty.as_closure().is_some();
                        let given = args.iter().enumerate().filter(|(_, id)| is_closure(**id));
                        let given: Vec<(usize, String)> =
                            given.filter_map(|(i, id)| Some((i, known.get(id)?.clone()))).collect();
                        if let Some(version) = self.version(name, given, out) {
                            *name = version;
                        }
                    }
                    IrCallee::List { function, .. } => {
                        if let Some(name) = known.get(&args[1]) {
                            *function = Some(name.clone());
                        }
                    }
                    IrCallee::Text(_) | IrCallee::Closure { .. } => {}
                }
            }
        }
        f.with_next |= depth > 0;
        out.push(f);
    }

    /// The version of the function `name` for the closures `given`.
    fn version(&mut self, name: &str, given: Vec<(usize, String)>, out: &mut Vec<IrFunction>) -> Option<String> {
        if given.is_empty() {
            return None;
        }
        let key = (name.to_string(), given);
        if let Some(made) = self.made.get(&key) {
            return Some(made.clone());
        }
        let first = self.first.get(name)?;
        let depth = 1 + key.1.iter().map(|(_, closure)| self.depths.get(closure).copied().unwrap_or(0)).max()?;
        let size = self.sizes.entry(name.to_string()).or_insert(0);
        *size += first.blocks.iter().map(|block| block.insts.len()).sum::<usize>();
        if depth > MAX_DEPTH || *size > MAX_SIZE {
            return None;
        }
        let mut version = first.clone();
        let closures: Vec<&str> = key.1.iter().map(|(_, closure)| &closure[..]).collect();
        version.name = format!("{name} for {}", closures.join(" and "));
        let known = key.1.iter().map(|(i, closure)| (version.params[*i].0, closure.clone())).collect();
        let made = version.name.clone();
        self.made.insert(key, made.clone());
        self.write(version, known, depth, out);
        Some(made)
    }

    /// Adds the locals of `f` that always point at the same closure.
    fn closures_in(&self, f: &IrFunction, mut known: Known) -> Known {
        let mut defs = vec![0; f.locals.len()];
        let insts = || f.blocks.iter().flat_map(|block| &block.insts);
        insts().for_each(|inst| visit_inst_defs(inst, &mut |id| defs[id] += 1));
        known.retain(|id, _| defs[*id] == 0 && !self.changes_behind(f, *id));
        loop {
            let before = known.len();
            for inst in insts() {
                let (dst, function) = match inst {
                    IrInst::MakeClosure { dst, function, .. } | IrInst::KeepClosure { dst, function, .. } => {
                        (dst, Some(function))
                    }
                    IrInst::Call { dst: Some(dst), callee: IrCallee::Function(name), .. } => {
                        (dst, self.gives.get(name))
                    }
                    IrInst::CopyLocal { dst, src: from }
                    | IrInst::CloneVal { dst, src: from, .. }
                    | IrInst::LoadPlace { dst, place: IrPlace::Local(from) }
                    | IrInst::AddrOf { dst, place: IrPlace::Deref(from), .. } => (dst, known.get(from)),
                    _ => continue,
                };
                if let Some(function) = function.cloned()
                    && defs[*dst] == 1
                    && (f.locals[*dst].ty.as_closure().is_some() || is_value(&f.locals[*dst].ty))
                    && !self.changes_behind(f, *dst)
                {
                    known.insert(*dst, function);
                }
            }
            if known.len() == before {
                return known;
            }
        }
    }

    /// True if something can change the local `id` of `f` through a pointer. A closure only does if it assigns to it.
    fn changes_behind(&self, f: &IrFunction, id: LocalId) -> bool {
        let insts = || f.blocks.iter().flat_map(|block| &block.insts);
        let changes = |pointer: LocalId| {
            let mut closures = insts().filter_map(|inst| match inst {
                IrInst::MakeClosure { function, captured, .. } => Some((function, captured.iter().position(|p| *p == pointer)?)),
                _ => None,
            });
            let Some((function, at)) = closures.next() else { return true };
            let Some(closure) = self.first.get(function) else { return true };
            let inside = closure.captured()[at];
            let mut is_set = false;
            let all = closure.blocks.iter().flat_map(|block| &block.insts);
            all.for_each(|inst| visit_inst_defs(inst, &mut |id| is_set |= id == inside));
            is_set || self.changes_behind(closure, inside)
        };
        insts().any(|inst| match inst {
            IrInst::AddrOf { dst, place: IrPlace::Local(from), mutable: true } if *from == id => changes(*dst),
            _ => false,
        })
    }
}

/// True for the type of a closure that can be kept.
fn is_value(ty: &Type) -> bool {
    matches!(ty, Type::Fn(f) if !f.is_closure)
}

fn takes_closure(f: &IrFunction) -> bool {
    f.params.iter().any(|(_, _, ty)| ty.as_closure().is_some())
}

/// The functions that `f` names.
pub fn names_in(f: &IrFunction) -> impl Iterator<Item = &str> {
    f.blocks.iter().flat_map(|block| &block.insts).filter_map(|inst| match inst {
        IrInst::Call { callee, .. } => callee.function(),
        IrInst::Const { value: IrConst::Function(name), .. }
        | IrInst::MakeClosure { function: name, .. }
        | IrInst::KeepClosure { function: name, .. } => Some(name),
        _ => None,
    })
}

/// The local that `pointer` points at.
fn pointed_at(f: &IrFunction, pointer: LocalId) -> Option<LocalId> {
    f.blocks.iter().flat_map(|block| &block.insts).find_map(|inst| match inst {
        IrInst::AddrOf { dst, place: IrPlace::Local(id), .. } if *dst == pointer => Some(*id),
        _ => None,
    })
}
