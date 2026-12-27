//! Finds the code that can run C code of the program, also through other functions.
//!
//! C can keep a pointer to an item of a list, and read or change the item through it at any later call. `c.read` reads
//! through such a pointer as well. So in this code, clang can't be told that a list is the only one with a pointer to its
//! items.

use std::collections::{BTreeSet, HashMap, HashSet};

use crate::ast::BinaryOp;
use crate::crashes::{is_in_c, template_of};
use crate::ir::{BlockId, IrCallee, IrFormatPart, IrFunction, IrInst, IrModule};
use crate::types::{Type, TypeRegistry};

pub struct ReachesC<'a> {
    registry: &'a TypeRegistry,
    /// The functions that run C code, and the C functions themselves. It is empty for a program without any.
    functions: HashSet<&'a str>,
}

impl<'a> ReachesC<'a> {
    pub fn new(module: &'a IrModule, registry: &'a TypeRegistry) -> Self {
        let functions = || module.functions.iter().chain(module.tests.iter().map(|test| &test.func));
        let readers = functions().filter(|f| template_of(registry, &f.name).starts_with("std/c::"));
        let mut open: Vec<&str> = registry.c_functions.iter().map(String::as_str).collect();
        open.extend(readers.map(|f| f.name.as_str()));
        let mut found = Self { registry, functions: HashSet::new() };
        if open.is_empty() {
            return found;
        }
        let mut callers: HashMap<String, Vec<&str>> = HashMap::new();
        for f in functions() {
            for inst in f.blocks.iter().flat_map(|block| &block.insts) {
                match found.called(f, inst) {
                    Some(names) => names.into_iter().for_each(|name| callers.entry(name).or_default().push(&f.name)),
                    None => open.push(&f.name),
                }
            }
        }
        while let Some(name) = open.pop() {
            if found.functions.insert(name) {
                open.extend(callers.remove(name).into_iter().flatten());
            }
        }
        found
    }

    /// Whether something in `f` can run C code.
    pub fn in_function(&self, f: &IrFunction) -> bool {
        self.functions.contains(f.name.as_str())
    }

    /// Whether something in these blocks can run C code.
    pub fn in_blocks(&self, f: &IrFunction, blocks: &[BlockId]) -> bool {
        let runs =
            |inst| self.called(f, inst).is_none_or(|names| names.iter().any(|name| self.functions.contains(&name[..])));
        self.in_function(f) && blocks.iter().flat_map(|id| &f.blocks[*id].insts).any(runs)
    }

    /// The functions that `inst` can call, also to close, compare or show a value. `None` if that isn't known.
    fn called(&self, f: &IrFunction, inst: &IrInst) -> Option<Vec<String>> {
        let ty = |local: usize| &f.locals[local].ty;
        let closing = |types: &[&Type]| self.names(types, |ty| self.registry.closers(ty), |_| "close");
        let comparing = |ty: &Type| self.names(&[ty], |ty| self.registry.compared(ty).by_equals, |_| "equals");
        let showing = |types: &[&Type]| {
            self.names(types, |ty| self.registry.shown(ty), |owner| self.registry.own_string(owner).unwrap_or_default())
        };
        Some(match inst {
            IrInst::Call { callee: IrCallee::Text(_), .. } => Vec::new(),
            IrInst::Call { callee, args, .. } => {
                let name = callee.function()?;
                // The runtime calls the closures that it gets.
                if is_in_c(self.registry, name) && args.iter().any(|arg| ty(*arg).as_fn().is_some()) {
                    return None;
                }
                vec![name.to_string()]
            }
            IrInst::Drop { local, .. } => closing(&[ty(*local)]),
            IrInst::DropPlace { ty, .. } => closing(&[ty]),
            IrInst::DropParts { parts, .. } => closing(&parts.iter().map(|part| &part.ty).collect::<Vec<_>>()),
            IrInst::ListChange { elem_ty, .. } => closing(&[elem_ty]),
            IrInst::MapSet { key_ty, val_ty, .. }
            | IrInst::MapGetOrInsert { key_ty, val_ty, .. }
            | IrInst::MapRemove { key_ty, val_ty, .. } => [closing(&[key_ty, val_ty]), comparing(key_ty)].concat(),
            IrInst::MapGet { key_ty, .. } | IrInst::MapContains { key_ty, .. } => comparing(key_ty),
            IrInst::Binary { op: BinaryOp::Eq | BinaryOp::NotEq, left, .. } => comparing(ty(*left)),
            IrInst::EqBehind { ty, .. } => comparing(ty),
            IrInst::ListContains { elem_ty, .. } | IrInst::ArrayContains { elem_ty, .. } => comparing(elem_ty),
            IrInst::Print { args } => showing(&args.iter().map(|(_, ty)| ty).collect::<Vec<_>>()),
            IrInst::Format { parts, .. } | IrInst::AddFormat { parts, .. } => {
                showing(&parts.iter().filter_map(IrFormatPart::value).map(|(_, ty)| ty).collect::<Vec<_>>())
            }
            _ => Vec::new(),
        })
    }

    /// The full name of a function of each type that `owners` finds in one of these types.
    fn names<'f>(
        &self,
        types: &[&Type],
        owners: impl Fn(&Type) -> BTreeSet<String>,
        function: impl Fn(&str) -> &'f str,
    ) -> Vec<String> {
        let owners = types.iter().flat_map(|ty| owners(ty));
        owners.map(|owner| format!("{owner}.{}", function(&owner))).collect()
    }
}
