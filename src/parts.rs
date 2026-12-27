//! Frees what is left of a value when some of its fields were moved out of it.
//!
//! While a function is lowered, moving `p.a` away only sets a flag for that field. When the whole
//! function is lowered, and so every moved field is known, this splits each drop of such a value into
//! the parts that can still be there on their own.

use std::collections::{BTreeMap, HashMap};

use crate::ir::{DropPart, IrBlock, IrInst, IrPlace, LocalId};
use crate::types::{Type, TypeRegistry};

/// The fields that can be moved out of each local, by their path. Each has a flag that is true while
/// the field is gone.
#[derive(Default)]
pub struct MovedParts {
    of_local: HashMap<LocalId, BTreeMap<Vec<String>, LocalId>>,
}

impl MovedParts {
    /// The flag for `path` in `local`. `new_flag` makes one if this is the first move of that field.
    pub fn flag(&mut self, local: LocalId, path: Vec<String>, new_flag: impl FnOnce() -> LocalId) -> LocalId {
        *self.of_local.entry(local).or_default().entry(path).or_insert_with(new_flag)
    }

    /// The flag for `path` in `local`, if that field moves somewhere.
    pub fn known_flag(&self, local: LocalId, path: &[String]) -> Option<LocalId> {
        self.of_local.get(&local)?.get(path).copied()
    }

    /// Changes the finished code of a function so that only what is left of each value is freed.
    pub fn split_drops(&self, registry: &TypeRegistry, types: impl Fn(LocalId) -> Type, blocks: &mut [IrBlock]) {
        if self.of_local.is_empty() {
            return;
        }
        let mut owner = HashMap::new();
        for inst in blocks.iter().flat_map(|block| &block.insts) {
            if let IrInst::Drop { local, flag: Some(flag) } = inst
                && self.of_local.contains_key(local)
            {
                owner.insert(*flag, *local);
            }
        }
        for block in blocks {
            let mut insts = Vec::with_capacity(block.insts.len());
            for inst in block.insts.drain(..) {
                match inst {
                    IrInst::Drop { local, flag } if self.of_local.contains_key(&local) => {
                        let parts = self.parts(registry, local, &types(local), IrPlace::Local(local), &[]);
                        insts.push(IrInst::DropParts { flag, parts });
                    }
                    IrInst::DropPlace { place, ty } => match self.moved_in(&place) {
                        Some((local, path)) => {
                            let parts = self.parts(registry, local, &ty, place, &path);
                            insts.push(IrInst::DropParts { flag: None, parts });
                        }
                        None => insts.push(IrInst::DropPlace { place, ty }),
                    },
                    // The fields of a value that is being closed.
                    IrInst::DropParts { flag, parts } => {
                        let left = parts.into_iter().flat_map(|part| match self.moved_in(&part.place) {
                            Some((local, path)) => self.parts(registry, local, &part.ty, part.place, &path),
                            None => vec![part],
                        });
                        insts.push(IrInst::DropParts { flag, parts: left.collect() });
                    }
                    // A new value is there as a whole.
                    IrInst::SetFlag { flag, active: true } => {
                        insts.push(inst);
                        if let Some(local) = owner.get(&flag) {
                            insts.extend(self.all_there(*local, &[]));
                        }
                    }
                    IrInst::StorePlace { ref place, .. } => {
                        let moved = self.moved_in(place);
                        insts.push(inst);
                        if let Some((local, path)) = moved {
                            insts.extend(self.all_there(local, &path));
                        }
                    }
                    other => insts.push(other),
                }
            }
            block.insts = insts;
        }
    }

    /// The local and the path of `place`, if a field at that path or inside it can be moved away.
    fn moved_in(&self, place: &IrPlace) -> Option<(LocalId, Vec<String>)> {
        let (local, path) = place.path_in_local()?;
        let moved = self.of_local.get(&local)?;
        moved.keys().any(|gone| gone.starts_with(&path)).then_some((local, path))
    }

    fn all_there(&self, local: LocalId, path: &[String]) -> impl Iterator<Item = IrInst> {
        let inside = self.of_local[&local].iter().filter(move |(gone, _)| gone.starts_with(path));
        inside.map(|(_, flag)| IrInst::SetFlag { flag: *flag, active: false })
    }

    /// What has to be freed in the value of type `ty` at `place`, which is `path` in `local`. A field that
    /// can't move by itself is freed as a whole.
    fn parts(&self, registry: &TypeRegistry, local: LocalId, ty: &Type, place: IrPlace, path: &[String]) -> Vec<DropPart> {
        if !registry.needs_drop(ty) {
            return Vec::new();
        }
        let moved = &self.of_local[&local];
        let is_split = moved.keys().any(|gone| gone.len() > path.len() && gone.starts_with(path));
        if !is_split {
            let unless = moved.iter().filter(|(gone, _)| path.starts_with(gone)).map(|(_, flag)| *flag).collect();
            return vec![DropPart { place, ty: ty.clone(), unless }];
        }
        let Type::Struct(name) = ty else {
            panic!("compiler bug: a part of `{ty}` was moved");
        };
        assert!(!registry.closes_itself(name), "compiler bug: a part of `{name}` was moved, but it closes itself");
        let fields = registry.structs[name].fields.iter().enumerate();
        let parts = fields.flat_map(|(i, (field, ty, _))| {
            let place = IrPlace::Field {
                base: Box::new(place.clone()),
                struct_name: name.clone(),
                field_name: field.clone(),
                field_idx: i,
                auto_deref_count: 0,
            };
            self.parts(registry, local, ty, place, &[path, std::slice::from_ref(field)].concat())
        });
        parts.collect()
    }
}
