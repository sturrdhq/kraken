//! Finds each `if` that has to stay a branch in the machine code.
//!
//! An interpreter has a loop with a `when` over the next instruction, and a jump in it is `if x { pc = place }`. Clang
//! makes a conditional move of such an `if`. Then the processor can't start with the next instruction before it knows
//! `x`, while a branch lets it guess. That makes the whole loop much slower.
//!
//! In a binary search it is the other way round, because nobody can guess where it goes. So this looks only for an `if`
//! inside a `when` that sets the place where the same `when` finds its next value.
//!
//! A tree in a list looks like that too: `Split` goes left or right, and `Leaf` is the end. But an interpreter has other
//! instructions that go on with the next one. So at least two other cases have to come back to the `when`.

use std::collections::{HashMap, HashSet};

use crate::ir::{BlockId, IrFunction, IrInst, IrPlace, IrTerm, LocalId};

/// The blocks behind such an `if`. If both of its blocks set the place, only the first one is here: clang would take a
/// line that stands in both out of them, and make the conditional move after all.
pub fn kept_branches(f: &IrFunction) -> HashSet<BlockId> {
    let mut kept = HashSet::new();
    let mut known: Option<Known> = None;
    for block in &f.blocks {
        let IrTerm::SwitchTag { cases, default_bb, .. } = &block.term else { continue };
        let Some(IrInst::EnumTag { scrutinee, .. }) = block.insts.last() else { continue };
        let known = known.get_or_insert_with(|| Known::new(f));
        let Some(index) = known.index_of(*scrutinee) else { continue };
        let places = known.places_of(index);
        // Each `if` with a block behind it that only this `if` leads to, and that sets the place.
        let sets_place = |id: &BlockId| {
            let mut set = f.blocks[*id].insts.iter().filter_map(set_by);
            known.ways_to[*id] == 1 && set.any(|name| places.contains(&name))
        };
        let ifs: Vec<(BlockId, BlockId)> = f
            .blocks
            .iter()
            .filter_map(|asks| {
                let IrTerm::Branch { then_bb, else_bb, .. } = &asks.term else { return None };
                Some((asks.id, [*then_bb, *else_bb].into_iter().find(sets_place)?))
            })
            .collect();
        if ifs.is_empty() {
            continue;
        }
        let other_ways = reached(f, [0], block.id);
        // The blocks that each case leads to, before the `when` comes again. A block behind the `when` is in more than one.
        let starts: HashSet<BlockId> = cases.iter().map(|(_, case)| *case).chain([*default_bb]).collect();
        let cases: Vec<HashSet<BlockId>> = starts.into_iter().map(|case| reached(f, [case], block.id)).collect();
        let comes_again = |blocks: &HashSet<BlockId>| blocks.iter().any(|&id| targets(f, id).contains(&block.id));
        let jumps: Vec<(BlockId, BlockId)> = ifs
            .into_iter()
            .filter(|&(asks, id)| {
                let is_in_one_case = cases.iter().filter(|case| case.contains(&asks)).count() == 1;
                // A test in an inner loop comes again without the `when`.
                let is_in_inner_loop = || reached(f, targets(f, asks), block.id).contains(&asks);
                is_in_one_case
                    && !other_ways.contains(&asks)
                    && !is_in_inner_loop()
                    && comes_again(&reached(f, [id], block.id))
            })
            .collect();
        let has_jump = |case: &HashSet<BlockId>| jumps.iter().any(|(asks, _)| case.contains(asks));
        if cases.iter().filter(|case| !has_jump(case) && comes_again(case)).count() >= 2 {
            kept.extend(jumps.into_iter().map(|(_, id)| id));
        }
    }
    kept
}

/// What a function does with its variables, collected once.
struct Known<'a> {
    /// The instructions that set each local.
    sets: HashMap<LocalId, Vec<&'a IrInst>>,
    /// What is written to each variable or field.
    writes: HashMap<String, Vec<LocalId>>,
    /// How many blocks lead to each block.
    ways_to: Vec<usize>,
}

impl<'a> Known<'a> {
    fn new(f: &'a IrFunction) -> Self {
        let mut known = Known { sets: HashMap::new(), writes: HashMap::new(), ways_to: vec![0; f.blocks.len()] };
        for block in &f.blocks {
            for to in targets(f, block.id).into_iter().collect::<HashSet<_>>() {
                known.ways_to[to] += 1;
            }
            for inst in &block.insts {
                match inst {
                    IrInst::CopyLocal { dst, .. } | IrInst::LoadPlace { dst, .. } | IrInst::AddrOf { dst, .. } => {
                        known.sets.entry(*dst).or_default().push(inst);
                    }
                    _ => {}
                }
                let from = match inst {
                    IrInst::CopyLocal { src, .. } => src,
                    IrInst::StorePlace { val, .. } => val,
                    _ => continue,
                };
                if let Some(place) = set_by(inst) {
                    known.writes.entry(place).or_default().push(*from);
                }
            }
        }
        known
    }

    /// The local `i` if this one is `items[i]` or a pointer to it.
    fn index_of(&self, mut local: LocalId) -> Option<LocalId> {
        for _ in 0..8 {
            let [set] = self.sets.get(&local)?.as_slice() else { return None };
            match set {
                IrInst::CopyLocal { src, .. } => local = *src,
                IrInst::AddrOf { place: IrPlace::Index { index, .. }, .. }
                | IrInst::LoadPlace { place: IrPlace::Index { index, .. }, .. } => return Some(*index),
                _ => return None,
            }
        }
        None
    }

    /// The variables and fields that this local gets its value from, if they are set in more than one place.
    fn places_of(&self, local: LocalId) -> HashSet<String> {
        let (mut seen, mut next) = (HashSet::new(), vec![local]);
        let mut places = HashSet::new();
        while let Some(local) = next.pop() {
            if !seen.insert(local) {
                continue;
            }
            let loaded = self.sets.get(&local).into_iter().flatten().filter_map(|set| match set {
                IrInst::LoadPlace { place, .. } => name_of(place),
                _ => None,
            });
            for place in loaded.chain([format!("{local}")]) {
                let from = self.writes.get(&place).map_or(&[][..], |from| from);
                if from.len() > 1 && places.insert(place) {
                    next.extend(from);
                } else {
                    next.extend(from.iter().take(1));
                }
            }
        }
        places
    }
}

/// The variable or field that an instruction sets.
fn set_by(inst: &IrInst) -> Option<String> {
    match inst {
        IrInst::CopyLocal { dst, .. } => Some(format!("{dst}")),
        IrInst::StorePlace { place, .. } => name_of(place),
        _ => None,
    }
}

/// A name for a variable or a field, the same wherever it is used. An item of a list has none.
fn name_of(place: &IrPlace) -> Option<String> {
    match place {
        IrPlace::Local(id) => Some(format!("{id}")),
        IrPlace::Deref(id) => Some(format!("*{id}")),
        IrPlace::Field { base, field_name, .. } => Some(format!("{}.{field_name}", name_of(base)?)),
        IrPlace::Const(_) | IrPlace::Index { .. } => None,
    }
}

/// The blocks that can come next, once each block of `from` has started, up to the block `without`.
fn reached(f: &IrFunction, from: impl IntoIterator<Item = BlockId>, without: BlockId) -> HashSet<BlockId> {
    let mut found = HashSet::new();
    let mut next: Vec<BlockId> = from.into_iter().collect();
    while let Some(id) = next.pop() {
        if id != without && found.insert(id) {
            next.extend(targets(f, id));
        }
    }
    found
}

fn targets(f: &IrFunction, id: BlockId) -> Vec<BlockId> {
    let mut targets = Vec::new();
    crate::codegen_c::term_targets(&f.blocks[id].term, &mut targets);
    targets
}
