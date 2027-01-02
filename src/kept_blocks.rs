//! Finds the blocks of memory that a function can use twice.
//!
//! A `Node?` is a pointer to a block, if a `Node` can hold another one. `let mut node = at else { .. }` moves the node out
//! of its block, and `node.next = insert(node.next, x)` puts a node into one. In between, the old block was freed, and then
//! a new one was taken: that cost more than everything else in such a function. So the block is kept, if it is needed
//! again.
//!
//! Nothing reads the old block any more, because without this it would be free already. But a block that is kept is memory
//! that nobody else can have. So it is only kept as long as each way to the end of the function needs it again, except the
//! ways that end with an error or a panic. As long as nothing takes memory or lasts, it is enough if one way does, like for
//! `if node.key == key { return none }`. A loop that may not need it doesn't count as a way that does.

use std::collections::{HashMap, HashSet};

use crate::crashes::targets;
use crate::ir::{BlockId, IrFunction, IrInst, IrTerm};
use crate::types::Type;

/// How many blocks of one type a function keeps at most.
const MOST: usize = 4;

/// A variable for a block that is kept: the position of its type in `Kept::types`, and its number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Slot {
    pub ty: usize,
    pub number: usize,
}

impl Slot {
    /// The variable in C.
    pub fn name(self) -> String {
        format!("kept{}_{}", self.ty, self.number)
    }
}

/// The place of an instruction. The one after the last instruction of a block is the end of the block.
type Place = (BlockId, usize);

#[derive(Default)]
pub struct Kept {
    /// What is in the blocks.
    pub types: Vec<Type>,
    /// Every variable that is needed, and whether something can crash while it has a block.
    pub slots: Vec<(Slot, bool)>,
    /// Where a value moves out of a block that is kept.
    pub taken: HashMap<Place, Slot>,
    /// Where values get a block that was kept: for each field, or for the one value.
    pub used: HashMap<Place, HashMap<usize, Slot>>,
    /// What to free before an instruction.
    pub freed: HashMap<Place, Vec<Slot>>,
}

impl Kept {
    /// What to write after the block of `slot` is gone, so that its guard doesn't free it once more.
    pub fn forget(&self, slot: Slot) -> String {
        let has_guard = self.slots.contains(&(slot, true));
        if has_guard { format!(" {} = NULL;", slot.name()) } else { String::new() }
    }
}

/// What this has to know about the program.
pub trait Blocks {
    /// The type of the block that `inst` moves a value out of, if it does.
    fn taken_by(&self, inst: &IrInst) -> Option<Type>;
    /// The types of the blocks that `inst` needs, each with the position of its field.
    fn needed_by(&self, inst: &IrInst) -> Vec<(usize, Type)>;
    /// Whether nothing is written for the instruction there.
    fn is_left_out(&self, place: Place) -> bool;
    /// Whether these are in a function of their own in C, so that they can't share a variable.
    fn is_elsewhere(&self, block: BlockId) -> bool;
    fn can_crash(&self, inst: &IrInst) -> bool;
}

pub fn kept_blocks(f: &IrFunction, program: &impl Blocks) -> Kept {
    let mut kept = Kept::default();
    let mut types: Vec<Type> = Vec::new();
    for inst in f.blocks.iter().flat_map(|block| &block.insts) {
        types.extend(program.taken_by(inst).filter(|ty| !types.contains(ty)));
    }
    if types.is_empty() {
        return kept;
    }
    let needed: Vec<Type> =
        f.blocks.iter().flat_map(|block| &block.insts).flat_map(|inst| program.needed_by(inst)).map(|(_, ty)| ty).collect();
    types.retain(|ty| needed.contains(ty));
    if types.is_empty() {
        return kept;
    }
    let ways = Ways::new(f);
    for ty in types {
        Search { f, program, ways: &ways, ty: &ty, at: kept.types.len() }.run(&mut kept);
    }
    kept
}

/// How the blocks of a function follow each other.
struct Ways {
    next: Vec<Vec<BlockId>>,
    /// How many ways lead to each block. A start of the function counts as one.
    into: Vec<usize>,
    /// The blocks where a loop begins again.
    loops: HashSet<BlockId>,
    /// Every block that runs at all, each before the ones after it, except for loops.
    order: Vec<BlockId>,
}

impl Ways {
    fn new(f: &IrFunction) -> Self {
        let next: Vec<Vec<BlockId>> = f.blocks.iter().map(|block| targets(&block.term)).collect();
        let mut into = vec![0; next.len()];
        into[0] = 1;
        let mut loops = HashSet::new();
        // 0 is a new block, 1 is one whose ways are being followed, and 2 is a finished one.
        let mut state = vec![0u8; next.len()];
        let mut order = Vec::new();
        let mut open = vec![(0, 0)];
        state[0] = 1;
        while let Some((id, done)) = open.last_mut() {
            let id = *id;
            if let Some(&to) = next[id].get(*done) {
                *done += 1;
                into[to] += 1;
                match state[to] {
                    0 => {
                        state[to] = 1;
                        open.push((to, 0));
                    }
                    1 => {
                        loops.insert(to);
                    }
                    _ => {}
                }
            } else {
                state[id] = 2;
                order.push(id);
                open.pop();
            }
        }
        order.reverse();
        Self { next, into, loops, order }
    }
}

/// How many blocks of the type can be needed from some place on.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Need {
    /// On each way.
    always: usize,
    /// On the way that needs the most.
    most: usize,
    /// How many can be kept here. This is more than `always` as long as nothing takes memory or lasts.
    limit: usize,
}

impl Need {
    fn plus(self, more: usize) -> Self {
        let add = |n: usize| (n + more).min(MOST);
        Self { always: add(self.always), most: add(self.most), limit: add(self.limit) }
    }

    /// Before something that can take memory or last.
    fn before_work(self) -> Self {
        Self { limit: self.always.min(self.most), ..self }
    }
}

/// The search for one type.
struct Search<'s, P> {
    f: &'s IrFunction,
    program: &'s P,
    ways: &'s Ways,
    ty: &'s Type,
    /// Its position in `Kept::types`.
    at: usize,
}

impl<P: Blocks> Search<'_, P> {
    fn run(&self, kept: &mut Kept) {
        let needs = self.needs();
        // How many blocks are kept at the start of each block, and what its end allows.
        let mut at_start: Vec<Option<usize>> = vec![None; self.f.blocks.len()];
        let mut at_end = vec![MOST; self.f.blocks.len()];
        at_start[0] = Some(0);
        // Both only get smaller, so this ends.
        loop {
            let mut is_done = true;
            for &id in &self.ways.order {
                let Some(start) = at_start[id] else { continue };
                let end = self.follow(id, start, at_end[id], &needs, &mut |_| {});
                for &to in &self.ways.next[id] {
                    let start = end.min(needs[to][0].limit);
                    let start = at_start[to].map_or(start, |known| known.min(start));
                    if at_start[to] != Some(start) {
                        at_start[to] = Some(start);
                        is_done = false;
                    }
                    // A block with one way to it frees what it doesn't keep. All others have to get the same from each, and
                    // one that is elsewhere can't free anything here.
                    if start < end && (self.ways.into[to] > 1 || self.program.is_elsewhere(to)) {
                        at_end[id] = at_end[id].min(start);
                        is_done = false;
                    }
                }
            }
            if is_done {
                break;
            }
        }
        let slot = |number| Slot { ty: self.at, number };
        let mut slots: Vec<(Slot, bool)> = Vec::new();
        for &id in &self.ways.order {
            let Some(start) = at_start[id] else { continue };
            let end = self.follow(id, start, at_end[id], &needs, &mut |step| match step {
                Step::Free(at, number) => kept.freed.entry((id, at)).or_default().push(slot(number)),
                Step::Take(at, number) => {
                    kept.taken.insert((id, at), slot(number));
                    if !slots.iter().any(|(known, _)| *known == slot(number)) {
                        slots.push((slot(number), false));
                    }
                }
                Step::Use(at, field, number) => {
                    kept.used.entry((id, at)).or_default().insert(field, slot(number));
                }
                Step::Crash(count) => {
                    slots.iter_mut().filter(|(slot, _)| slot.number < count).for_each(|(_, at_risk)| *at_risk = true);
                }
            });
            for &to in &self.ways.next[id] {
                // Only a block with one way to it can start with less than the one before it has.
                let left = at_start[to].unwrap_or(end)..end;
                kept.freed.entry((to, 0)).or_default().extend(left.map(slot));
            }
        }
        kept.freed.retain(|_, slots| !slots.is_empty());
        if !slots.is_empty() {
            kept.types.push(self.ty.clone());
            kept.slots.extend(slots);
        }
    }

    /// What is needed before each instruction, and at the end of each block.
    fn needs(&self) -> Vec<Vec<Need>> {
        let mut needs: Vec<Vec<Need>> =
            self.f.blocks.iter().map(|block| vec![Need::default(); block.insts.len() + 1]).collect();
        // `always` starts at 0 and only grows. So a loop that needs nothing itself never counts as a way that does.
        loop {
            let mut is_done = true;
            for &id in self.ways.order.iter().rev() {
                let mut need = self.need_at_end(id, &needs);
                let block = &self.f.blocks[id];
                for at in (0..=block.insts.len()).rev() {
                    if at < block.insts.len() {
                        need = self.need_before(id, at, need);
                    }
                    if at == 0 && self.ways.loops.contains(&id) {
                        need = need.before_work();
                    }
                    if needs[id][at] != need {
                        needs[id][at] = need;
                        is_done = false;
                    }
                }
            }
            if is_done {
                return needs;
            }
        }
    }

    fn need_at_end(&self, id: BlockId, needs: &[Vec<Need>]) -> Need {
        let block = &self.f.blocks[id];
        if self.program.is_elsewhere(id) {
            return Need::default();
        }
        match block.term {
            // A panic or an error doesn't need the block, but that is no reason to give it away before.
            IrTerm::Unreachable => Need { always: MOST, most: 0, limit: 0 },
            IrTerm::Return(Some(result))
                if block.insts.iter().any(|inst| matches!(inst, IrInst::MakeErr { dst, .. } if *dst == result)) =>
            {
                Need { always: MOST, most: 0, limit: 0 }
            }
            IrTerm::Return(_) => Need::default(),
            _ => {
                let after = || self.ways.next[id].iter().map(|&to| needs[to][0]);
                let most = after().map(|need| need.most).max().unwrap_or(0);
                Need {
                    always: after().map(|need| need.always).min().unwrap_or(0),
                    most,
                    limit: after().map(|need| need.limit).max().unwrap_or(0).min(most),
                }
            }
        }
    }

    fn need_before(&self, id: BlockId, at: usize, after: Need) -> Need {
        if self.program.is_elsewhere(id) {
            return Need::default();
        }
        let inst = &self.f.blocks[id].insts[at];
        let need = after.plus(self.needed_by(inst).count());
        if self.program.is_left_out((id, at)) || is_short(inst) { need } else { need.before_work() }
    }

    fn needed_by(&self, inst: &IrInst) -> impl Iterator<Item = usize> {
        self.program.needed_by(inst).into_iter().filter(|(_, ty)| ty == self.ty).map(|(field, _)| field)
    }

    /// Goes through a block that starts with `count` blocks, and says what happens. Gives how many there are at its end.
    fn follow(&self, id: BlockId, mut count: usize, at_end: usize, needs: &[Vec<Need>], step: &mut impl FnMut(Step)) -> usize {
        if self.program.is_elsewhere(id) {
            return 0;
        }
        let insts = &self.f.blocks[id].insts;
        for (at, inst) in insts.iter().enumerate() {
            let limit = needs[id][at].limit;
            (limit..count).for_each(|number| step(Step::Free(at, number)));
            count = count.min(limit);
            if count > 0 && self.program.can_crash(inst) {
                step(Step::Crash(count));
            }
            for field in self.needed_by(inst) {
                if count > 0 {
                    count -= 1;
                    step(Step::Use(at, field, count));
                }
            }
            let limit = needs[id][at + 1].limit.min(if at + 1 == insts.len() { at_end } else { MOST });
            if self.program.taken_by(inst).is_some_and(|ty| ty == *self.ty) && count < limit {
                step(Step::Take(at, count));
                count += 1;
            }
        }
        let limit = needs[id][insts.len()].limit.min(at_end);
        (limit..count).for_each(|number| step(Step::Free(insts.len(), number)));
        count.min(limit)
    }
}

/// What happens to the variable with this number. The first number is the position of the instruction.
enum Step {
    Free(usize, usize),
    Take(usize, usize),
    /// The second number is the field.
    Use(usize, usize, usize),
    /// Something can crash while there are this many blocks.
    Crash(usize),
}

/// Whether an instruction takes no memory and doesn't last.
fn is_short(inst: &IrInst) -> bool {
    matches!(
        inst,
        IrInst::Const { .. }
            | IrInst::CopyLocal { .. }
            | IrInst::SetFlag { .. }
            | IrInst::Unary { .. }
            | IrInst::Binary { .. }
            | IrInst::Cast { .. }
            | IrInst::AddrOf { .. }
            | IrInst::LoadPlace { .. }
            | IrInst::StorePlace { .. }
            | IrInst::MakeStruct { .. }
            | IrInst::EnumTag { .. }
            | IrInst::EnumField { .. }
            | IrInst::MakeNone { .. }
            | IrInst::IsSome { .. }
            | IrInst::UnwrapSome { .. }
            | IrInst::UnwrapSomeRef { .. }
            | IrInst::TakeOptional { .. }
            | IrInst::MakeOk { .. }
            | IrInst::IsOk { .. }
            | IrInst::UnwrapOk { .. }
            | IrInst::UnwrapErr { .. }
            | IrInst::ListLen { .. }
            | IrInst::ListGet { .. }
            | IrInst::ListEnd { .. }
            | IrInst::ListTotal { .. }
            | IrInst::ArrayGet { .. }
            | IrInst::StrLen { .. }
            | IrInst::StrAsView { .. }
            | IrInst::IntMath { .. }
            | IrInst::IntUnary { .. }
            | IrInst::Is { .. }
            | IrInst::FloatMathUnary { .. }
            | IrInst::FloatMathBinary { .. }
    )
}
