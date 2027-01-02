//! Makes one variable out of two, if one of them only gets its value from the other.
//!
//! `let user = load(id)` becomes a call that writes into a variable without a name, and a copy of that into `user`.
//! `return user` copies it once more. With a value that doesn't fit in registers, each copy goes through memory, and clang
//! leaves most of them in, because it has to know that nobody sees the address of one of the variables. We know more: what
//! was moved is never read again. rustc does the same in `dest_prop.rs`, before LLVM gets the program.
//!
//! Two variables can be one if none of them gets a value while something still needs the value of the other. So a
//! variable that is replaced stays apart where the old value is closed after the call, as in `user = change(&user)`.
//!
//! After a crash, the values close in the opposite order of their flags. So the flags of two variables only become one if
//! that changes the order of nothing that can be seen.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};

use crate::codegen_c::{term_targets, visit_inst_defs, visit_inst_reads, visit_place_reads, visit_term_reads};
use crate::ir::{BlockId, IrCallee, IrFormatPart, IrFunction, IrInst, IrPlace, IrTerm, LocalId, Printed};
use crate::types::TypeRegistry;

/// The block, and which instruction in it. The end of a block is `END`.
type Site = (BlockId, usize);
const END: usize = usize::MAX;

/// Joins the variables of `f` that are too large for registers. A copy of any other costs nothing.
pub fn join(f: &mut IrFunction, registry: &TypeRegistry) {
    // Such a function only has one call, and C code around it that knows its variables.
    if f.starts.is_some() {
        return;
    }
    let captured: HashSet<LocalId> = f.captured().iter().copied().collect();
    let mut copies = Vec::new();
    for (b, block) in f.blocks.iter().enumerate() {
        for (i, inst) in block.insts.iter().enumerate() {
            // The variable of a closure is a variable of the function around it.
            if let Some((dst, src)) = copied(inst).filter(|(dst, src)| dst != src && !captured.contains(src)) {
                let ty = &f.locals[dst].ty;
                if *ty == f.locals[src].ty && registry.is_large(ty) {
                    copies.push((b, i));
                }
            }
        }
    }
    if copies.is_empty() {
        return;
    }
    let pairs = copies.iter().filter_map(|&(b, i)| copied(&f.blocks[b].insts[i]));
    let mut uses = Uses::of(f, registry, pairs.flat_map(|(dst, src)| [dst, src]));
    // One join can make another one possible: `let a = ok ? f() : g()` has a variable for the choice.
    loop {
        let before = copies.len();
        copies.retain(|&copy| !uses.join(f, registry, copy));
        if copies.len() == before {
            break;
        }
    }
    for block in &mut f.blocks {
        block.insts.retain(|inst| !does_nothing(inst));
        block.insts.dedup_by(|next, inst| match (inst, next) {
            (IrInst::SetFlag { flag, active }, IrInst::SetFlag { flag: same, active: last }) if flag == same => {
                *active = *last;
                true
            }
            _ => false,
        });
    }
}

/// The arguments too large for registers that a function of the program can have itself, and not a copy: nothing needs the
/// variable after the call. The function may change what it gets. Each has the place of the call with it.
pub fn given_for_good(f: &IrFunction, registry: &TypeRegistry) -> HashSet<(BlockId, usize, LocalId)> {
    let mut given = Vec::new();
    for (b, block) in f.blocks.iter().enumerate() {
        for (i, inst) in block.insts.iter().enumerate() {
            let IrInst::Call { dst, callee, args, .. } = inst else { continue };
            if !callee.function().is_some_and(|name| registry.c_functions.contains(name)) {
                let is_once = |arg: &&LocalId| args.iter().filter(|other| other == arg).count() == 1;
                let large = args.iter().filter(is_once).filter(|arg| registry.is_large(&f.locals[**arg].ty));
                // In `x = f(x)`, the call replaces the value.
                given.extend(large.map(|arg| (b, i, *arg, *dst == Some(*arg))));
            }
        }
    }
    if given.is_empty() {
        return HashSet::new();
    }
    let uses = Uses::of(f, registry, given.iter().map(|(_, _, arg, _)| *arg));
    let is_last = |&(b, i, arg, is_replaced): &(BlockId, usize, LocalId, bool)| {
        // What was moved has no pointers to it any more, but a value that was copied can still have some.
        let is_seen = || registry.is_auto_copy(&f.locals[arg].ty) && uses.has(f, arg, |on| on.is_seen);
        !uses.captured.contains(&arg) && (is_replaced || !uses.is_read_after(f, arg, (b, i + 1))) && !is_seen()
    };
    given.into_iter().filter(is_last).map(|(b, i, arg, _)| (b, i, arg)).collect()
}

/// The large variables that get their value out of an enum, an optional or a result, where nothing needs that one any more:
/// `let user = find(id) else { return }`, or `Person(user)` in a `when`. The value can stay where it is, and the variable is
/// only a name for this place. Each has the variable with it that the value stays in, which can be such a name itself.
pub fn stays_inside(f: &IrFunction, registry: &TypeRegistry) -> BTreeMap<LocalId, LocalId> {
    let mut found = BTreeMap::new();
    let mut sites = Vec::new();
    for (b, block) in f.blocks.iter().enumerate() {
        for (i, inst) in block.insts.iter().enumerate() {
            if let Some((dst, src)) = taken(inst)
                && registry.is_large(&f.locals[dst].ty)
                && !has_own_block(f, registry, inst, dst)
                && !f.captured().contains(&src)
            {
                sites.push((dst, src, (b, i)));
            }
        }
    }
    if f.starts.is_some() || sites.is_empty() {
        return found;
    }
    let uses = Uses::of(f, registry, sites.iter().flat_map(|&(dst, src, _)| [dst, src]));
    let around = |found: &BTreeMap<LocalId, LocalId>, local: LocalId| -> Vec<LocalId> {
        std::iter::successors(Some(local), |inner| found.get(inner).copied()).collect()
    };
    for &(dst, src, site) in &sites {
        // What is taken out of this one again is in the same place then.
        let is_inside = |&&(inner, _, _): &&(LocalId, LocalId, Site)| found.contains_key(&inner) && around(&found, inner).contains(&dst);
        let inner = sites.iter().filter(is_inside).map(|&(inner, _, site)| (inner, site)).chain([(dst, site)]);
        let outer = around(&found, src);
        if inner.into_iter().all(|(inner, site)| outer.iter().all(|outer| uses.can_stay(f, registry, inner, *outer, site))) {
            found.insert(dst, src);
        }
    }
    found
}

/// The variable that gets a value out of an enum, an optional or a result, and the variable that this one is in.
pub fn taken(inst: &IrInst) -> Option<(LocalId, LocalId)> {
    match inst {
        IrInst::UnwrapSome { dst, opt: src, .. }
        | IrInst::UnwrapOk { dst, res: src, .. }
        | IrInst::UnwrapErr { dst, res: src, .. }
        | IrInst::EnumField { dst, scrutinee: src, is_ref: false, borrow_field: false, .. } => Some((*dst, *src)),
        _ => None,
    }
}

/// Whether the value that `inst` takes out is in a block of memory of its own.
fn has_own_block(f: &IrFunction, registry: &TypeRegistry, inst: &IrInst, dst: LocalId) -> bool {
    match inst {
        IrInst::EnumField { enum_name, .. } => registry.is_boxed_enum_field(enum_name, &f.locals[dst].ty),
        IrInst::UnwrapSome { .. } => registry.is_boxed_optional(&f.locals[dst].ty),
        _ => false,
    }
}

/// The variable that gets a copy, and the one that it comes from.
fn copied(inst: &IrInst) -> Option<(LocalId, LocalId)> {
    match inst {
        IrInst::CopyLocal { dst, src } => Some((*dst, *src)),
        IrInst::StorePlace { place: IrPlace::Local(dst), val } => Some((*dst, *val)),
        _ => None,
    }
}

/// What is left of an instruction that isn't needed any more. The others keep their numbers this way.
fn does_nothing(inst: &IrInst) -> bool {
    matches!(inst, IrInst::CopyLocal { dst, src } if dst == src)
}

/// Where the function uses the variables that may be joined, and the flags that say whether they have to be closed.
struct Uses {
    /// In the order of the code.
    sites: HashMap<LocalId, Vec<Site>>,
    /// The flag of each variable that has one.
    flags: HashMap<LocalId, LocalId>,
    /// The variables that lose parts, those with two flags, and the flags that something else reads.
    odd: HashSet<LocalId>,
    /// The flags of all values that have to be closed, and whether closing one only frees memory.
    closing: BTreeMap<LocalId, bool>,
    /// Those that have a value at the start of the function.
    given: HashSet<LocalId>,
    captured: HashSet<LocalId>,
    /// The blocks where a flag can be on at the start, for the flags that were asked for.
    on: RefCell<HashMap<LocalId, HashSet<BlockId>>>,
}

/// What an instruction does with a variable.
#[derive(Default)]
struct Use {
    /// It needs the value, or changes a part of it.
    reads: bool,
    /// It gives the variable a whole new value.
    sets: bool,
    /// The address of the variable may stay somewhere.
    is_seen: bool,
    /// It can change a part of the value, now or through that address.
    changes: bool,
}

impl Uses {
    fn of(f: &IrFunction, registry: &TypeRegistry, wanted: impl IntoIterator<Item = LocalId>) -> Self {
        let mut sites: HashMap<LocalId, Vec<Site>> = wanted.into_iter().map(|local| (local, Vec::new())).collect();
        let (mut flags, mut odd, mut closing) = (HashMap::new(), HashSet::new(), BTreeMap::new());
        for inst in f.blocks.iter().flat_map(|block| &block.insts) {
            let (local, flag) = match inst {
                IrInst::Drop { local, flag } => (*local, *flag),
                IrInst::DropParts { parts, flag } => {
                    let Some((local, _)) = parts.iter().find_map(|part| part.place.path_in_local()) else { continue };
                    odd.insert(local);
                    (local, *flag)
                }
                _ => continue,
            };
            let Some(flag) = flag else { continue };
            closing.entry(flag).or_insert_with(|| registry.only_frees(&f.locals[local].ty));
            if !sites.contains_key(&local) {
                continue;
            }
            if flags.insert(local, flag).is_some_and(|other| other != flag) {
                odd.extend([local, flag]);
            }
        }
        sites.extend(flags.values().map(|flag| (*flag, Vec::new())));
        for (b, block) in f.blocks.iter().enumerate() {
            for (i, inst) in block.insts.iter().enumerate() {
                let mut add = |local: LocalId| {
                    if let Some(all) = sites.get_mut(&local)
                        && all.last() != Some(&(b, i))
                    {
                        all.push((b, i));
                    }
                };
                visit_inst_reads(inst, &mut add);
                visit_inst_defs(inst, &mut add);
            }
            visit_term_reads(&block.term, &mut |local| {
                if let Some(all) = sites.get_mut(&local) {
                    all.push((b, END));
                }
            });
        }
        let is_flag = |site: &Site, flag: LocalId| match f.blocks[site.0].insts.get(site.1) {
            Some(IrInst::SetFlag { .. }) => true,
            Some(IrInst::Drop { flag: own, .. }) => *own == Some(flag),
            Some(IrInst::DropParts { flag: own, parts }) => {
                *own == Some(flag) && parts.iter().all(|part| !part.unless.contains(&flag))
            }
            _ => false,
        };
        odd.extend(flags.values().filter(|flag| !sites[flag].iter().all(|site| is_flag(site, **flag))));
        let captured = f.captured().iter().copied().collect();
        Self { sites, flags, odd, closing, given: f.given().collect(), captured, on: RefCell::default() }
    }

    /// Makes one variable out of both sides of `copy`, if that changes nothing else.
    fn join(&mut self, f: &mut IrFunction, registry: &TypeRegistry, copy: Site) -> bool {
        let Some((to, from)) = copied(&f.blocks[copy.0].insts[copy.1]) else { return false };
        if to == from {
            return true;
        }
        if !self.can_be_one(f, registry, to, from, copy) {
            return false;
        }
        let Some(not_needed) = self.one_flag(f, to, from) else { return false };
        for (b, i) in not_needed.into_iter().chain([copy]) {
            f.blocks[b].insts[i] = IrInst::CopyLocal { dst: to, src: to };
            for local in [Some(to), Some(from), self.flags.get(&to).copied(), self.flags.get(&from).copied()].into_iter().flatten() {
                self.sites.entry(local).and_modify(|all| all.retain(|site| *site != (b, i)));
            }
        }
        // A parameter keeps its name.
        let (stays, goes) = if self.given.contains(&from) { (from, to) } else { (to, from) };
        self.rename(f, goes, stays);
        match (self.flags.get(&stays).copied(), self.flags.remove(&goes)) {
            (Some(flag), Some(other)) if flag != other => self.rename(f, other, flag),
            (None, Some(flag)) => _ = self.flags.insert(stays, flag),
            _ => {}
        }
        if self.odd.remove(&goes) {
            self.odd.insert(stays);
        }
        true
    }

    fn rename(&mut self, f: &mut IrFunction, from: LocalId, to: LocalId) {
        let moved = self.sites.remove(&from).unwrap_or_default();
        for &(b, i) in &moved {
            let block = &mut f.blocks[b];
            let mut change = |local: &mut LocalId| {
                if *local == from {
                    *local = to;
                }
            };
            match block.insts.get_mut(i) {
                Some(inst) => each_local(inst, &mut change),
                None => each_local_at_end(&mut block.term, &mut change),
            }
        }
        let all = self.sites.entry(to).or_default();
        all.extend(moved);
        all.sort_unstable();
        all.dedup();
        self.on.get_mut().remove(&from);
        self.on.get_mut().remove(&to);
    }

    fn can_be_one(&self, f: &IrFunction, registry: &TypeRegistry, to: LocalId, from: LocalId, copy: Site) -> bool {
        // A value that has lost a part is closed in another way.
        if self.odd.contains(&from) || self.captured.contains(&from) || self.given.contains(&from) && self.given.contains(&to) {
            return false;
        }
        let after = |(b, i): Site| (b, i + 1);
        if self.is_read_after(f, from, after(copy)) {
            return false;
        }
        let (sets_from, sets_to) = (self.sets(f, from), self.sets(f, to));
        if self.odd.contains(&to) && !self.is_next(f, &sets_from, copy) {
            return false;
        }
        if self.is_next(f, &sets_from, copy) && self.is_only_read_at(f, from, copy) && is_call(f, registry, sets_from[0]) {
            // `user = change(user)` in C sets `user` after the call is done.
            return true;
        }
        if sets_from.iter().any(|set| self.is_read_after(f, to, *set)) {
            return false;
        }
        // What was moved has no pointers to it any more, but a value that was copied can still have some.
        let is_copied = registry.is_auto_copy(&f.locals[from].ty);
        if is_copied && self.has(f, from, |on| on.is_seen) && (sets_to.len() > 1 || self.has(f, to, |on| on.changes)) {
            return false;
        }
        if let [_] = sets_to[..] {
            // There is no `let` without a value. So this is where `to` starts, and each time it is a new variable.
            sets_from.len() == 1
                || !self.has(f, to, |on| on.is_seen)
                || sets_from.iter().all(|set| self.is_over(f, to, *set) || !reaches(f, after(copy), *set))
        } else {
            let is_set_before = |set: &Site| self.is_read_after(f, from, *set);
            !self.has(f, to, |on| on.is_seen)
                && sets_from.iter().all(|&(b, i)| i > 0 && is_call(f, registry, (b, i)))
                && !sets_to.iter().any(is_set_before)
        }
    }

    /// Whether `inner` can be a name for a part of `outer`, which it gets at `site`.
    fn can_stay(&self, f: &IrFunction, registry: &TypeRegistry, inner: LocalId, outer: LocalId, site: Site) -> bool {
        // Another value of the same variant is at another place.
        let is_other = |other: &IrInst| match (&f.blocks[site.0].insts[site.1], other) {
            (
                IrInst::EnumField { scrutinee, variant_idx, field_idx, .. },
                IrInst::EnumField { scrutinee: from, variant_idx: variant, field_idx: field, borrow_field: false, .. },
            ) => (scrutinee, variant_idx) == (from, variant) && field_idx != field,
            _ => false,
        };
        let after = (site.0, site.1 + 1);
        if self.odd.contains(&outer) || self.is_needed_after(f, outer, after, |inst| !is_other(inst)) {
            return false;
        }
        let ([_], sets) = (&self.sets(f, inner)[..], self.sets(f, outer)) else { return false };
        // Something that is made out of the inner value can't be written over it.
        let needs_inner = |&(b, i): &Site| self.is_read_after(f, inner, (b, i)) || i > 0 && self.at(f, (b, i - 1), inner).reads;
        if sets.iter().any(needs_inner) {
            return false;
        }
        // The same as in `can_be_one`.
        let is_copied = registry.is_auto_copy(&f.locals[outer].ty);
        if is_copied && self.has(f, outer, |on| on.is_seen) && self.has(f, inner, |on| on.changes) {
            return false;
        }
        sets.len() == 1
            || !self.has(f, inner, |on| on.is_seen)
            || sets.iter().all(|set| self.is_over(f, inner, *set) || !reaches(f, after, *set))
    }

    /// The places right after something gave `local` a whole new value.
    fn sets(&self, f: &IrFunction, local: LocalId) -> Vec<Site> {
        let is_set = |&&site: &&Site| self.at(f, site, local).sets;
        let start = self.given.contains(&local).then_some((0, 0));
        start.into_iter().chain(self.sites[&local].iter().filter(is_set).map(|&(b, i)| (b, i + 1))).collect()
    }

    fn has(&self, f: &IrFunction, local: LocalId, is_it: impl Fn(&Use) -> bool) -> bool {
        self.captured.contains(&local) || self.sites[&local].iter().any(|site| is_it(&self.at(f, *site, local)))
    }

    fn is_only_read_at(&self, f: &IrFunction, local: LocalId, copy: Site) -> bool {
        self.sites[&local].iter().all(|site| *site == copy || !self.at(f, *site, local).reads)
    }

    /// Whether the only instruction that sets a variable is right before `copy`, with nothing in between that can do more
    /// than change a flag.
    fn is_next(&self, f: &IrFunction, sets: &[Site], copy: Site) -> bool {
        let &[(b, start)] = sets else { return false };
        let is_quiet = |i: usize| match &f.blocks[b].insts[i] {
            IrInst::SetFlag { .. } | IrInst::Const { .. } => true,
            IrInst::Drop { flag: Some(flag), .. } => !self.odd.contains(flag) && !self.is_on(f, *flag, (b, i)),
            inst => does_nothing(inst),
        };
        b == copy.0 && start > 0 && start <= copy.1 && (start..copy.1).all(is_quiet)
    }

    /// What the instruction at `site` does with `local`.
    fn at(&self, f: &IrFunction, site: Site, local: LocalId) -> Use {
        let Some(inst) = f.blocks[site.0].insts.get(site.1) else {
            return Use { reads: true, ..Use::default() };
        };
        // It does nothing if the value was moved away.
        if let IrInst::Drop { flag: Some(flag), .. } = inst
            && *flag != local
            && !self.odd.contains(flag)
            && !self.is_on(f, *flag, site)
        {
            return Use::default();
        }
        let mut found = Use::default();
        visit_inst_reads(inst, &mut |read| found.reads |= read == local);
        visit_inst_defs(inst, &mut |set| found.sets |= set == local);
        if found.reads {
            found.is_seen = !only_uses_value(inst, local);
            found.changes = match inst {
                IrInst::StorePlace { place, .. } => is_in_place(place, local),
                IrInst::AddrOf { mutable, .. } => *mutable,
                _ => found.is_seen,
            };
        }
        found
    }

    /// Whether something needs the value that `local` has at `from`.
    fn is_read_after(&self, f: &IrFunction, local: LocalId, from: Site) -> bool {
        self.is_needed_after(f, local, from, |_| true)
    }

    /// The same, where only the instructions count for which `counts` is true.
    fn is_needed_after(&self, f: &IrFunction, local: LocalId, from: Site, counts: impl Fn(&IrInst) -> bool) -> bool {
        // If the flag of the value is off here, it stays off until something turns it on. The ways through a `when` often
        // end at one instruction that closes the value, and there it is on for some of them.
        let off = self.flags.get(&local).copied().filter(|flag| !self.odd.contains(flag) && !self.is_on(f, *flag, from));
        let mut sites = Cow::from(&self.sites[&local]);
        if let Some(flag) = off {
            sites.to_mut().extend(&self.sites[&flag]);
            sites.to_mut().sort_unstable();
        }
        let mut seen = HashSet::new();
        let mut open = vec![from];
        'ways: while let Some((b, start)) = open.pop() {
            let first = sites.partition_point(|site| *site < (b, start));
            for site in sites[first..].iter().take_while(|site| site.0 == b) {
                let inst = f.blocks[b].insts.get(site.1);
                match inst {
                    Some(IrInst::SetFlag { flag, active }) if off == Some(*flag) => {
                        if *active {
                            return true;
                        }
                        continue;
                    }
                    Some(IrInst::Drop { flag, .. }) if off.is_some() && *flag == off => continue,
                    _ => {}
                }
                let here = self.at(f, *site, local);
                if here.reads && inst.is_none_or(&counts) {
                    return true;
                }
                if here.sets {
                    continue 'ways;
                }
            }
            open.extend(after_block(f, b).into_iter().filter(|to| seen.insert(*to)).map(|to| (to, 0)));
        }
        false
    }

    /// Whether `flag` can be on right before `site`.
    fn is_on(&self, f: &IrFunction, flag: LocalId, site: Site) -> bool {
        let Some(sites) = self.sites.get(&flag) else { return true };
        let turns_on = |(b, i): Site| matches!(f.blocks[b].insts[i], IrInst::SetFlag { active: true, .. });
        let before = sites.partition_point(|other| *other < site);
        if let Some(last) = sites[..before].last().filter(|last| last.0 == site.0) {
            return turns_on(*last);
        }
        let mut on = self.on.borrow_mut();
        let blocks = on.entry(flag).or_insert_with(|| {
            let is_last = |at: usize| sites.get(at + 1).is_none_or(|next| next.0 != sites[at].0);
            let ends = (0..sites.len()).filter(|at| is_last(*at) && turns_on(sites[*at])).map(|at| sites[at].0);
            let mut open: Vec<BlockId> = ends.collect();
            let mut found = HashSet::new();
            while let Some(b) = open.pop() {
                for to in after_block(f, b) {
                    let is_new = found.insert(to);
                    let at = sites.partition_point(|site| *site < (to, 0));
                    if is_new && sites.get(at).is_none_or(|site| site.0 != to) {
                        open.push(to);
                    }
                }
            }
            found
        });
        blocks.contains(&site.0)
    }

    /// Whether `local` is closed or moved away at `set`, so that nothing can point at it any more.
    fn is_over(&self, f: &IrFunction, local: LocalId, (b, i): Site) -> bool {
        let flag = self.flags.get(&local).filter(|flag| !self.odd.contains(flag));
        i > 0 && flag.is_some_and(|flag| !self.is_on(f, *flag, (b, i - 1)))
    }

    /// Both variables get one flag, because a value that a crash closes has one. That works if one flag is always off where
    /// something happens with the other. Gives the instructions that do nothing, but would do something with one flag, and
    /// those that never do anything.
    fn one_flag(&self, f: &IrFunction, to: LocalId, from: LocalId) -> Option<Vec<Site>> {
        let (Some(a), Some(b)) = (self.flags.get(&to), self.flags.get(&from)) else { return Some(Vec::new()) };
        if a == b {
            return Some(Vec::new());
        }
        if self.odd.contains(a) || self.odd.contains(b) || self.closes_in_between(*a, *b) {
            return None;
        }
        let mut not_needed = Vec::new();
        // What a crash has to close is known by the instruction that closes it otherwise. That can be one that is never
        // needed, because the value is always moved away before.
        let (mut closes, mut spare) = (false, None);
        for (flag, other) in [(a, b), (b, a)] {
            for &site in &self.sites[flag] {
                let sets = match f.blocks[site.0].insts[site.1] {
                    IrInst::SetFlag { active, .. } => Some(active),
                    _ => None,
                };
                let (is_on, is_other_on) = (self.is_on(f, *flag, site), self.is_on(f, *other, site));
                if sets.is_none() && !is_on {
                    not_needed.push(site);
                    if !is_other_on && spare.is_none() {
                        spare = Some(site);
                    }
                } else if !is_other_on {
                    closes |= sets.is_none();
                } else if sets == Some(true) || is_on {
                    return None;
                } else {
                    not_needed.push(site);
                }
            }
        }
        if !closes {
            let spare = spare?;
            not_needed.retain(|site| *site != spare);
        }
        Some(not_needed)
    }

    /// Whether a crash could close something between a value with the flag `a` and one with the flag `b`, and the order
    /// makes a difference.
    fn closes_in_between(&self, a: LocalId, b: LocalId) -> bool {
        let only_frees = |flag: LocalId| self.closing.get(&flag) == Some(&true);
        let mut between = self.closing.range(a.min(b) + 1..a.max(b)).peekable();
        between.peek().is_some() && !(only_frees(a) && only_frees(b) && between.all(|(_, only_frees)| *only_frees))
    }
}

/// Whether the instruction right before `site` is a call of a function of the program. In C, its result is written when it
/// is done. A function of C can get the address of the result, and write it while it still reads its arguments.
fn is_call(f: &IrFunction, registry: &TypeRegistry, (b, i): Site) -> bool {
    let Some(IrInst::Call { callee, .. }) = i.checked_sub(1).map(|i| &f.blocks[b].insts[i]) else { return false };
    !matches!(callee, IrCallee::List { .. }) && !callee.function().is_some_and(|name| registry.c_functions.contains(name))
}

fn after_block(f: &IrFunction, b: BlockId) -> Vec<BlockId> {
    let mut found = Vec::new();
    term_targets(&f.blocks[b].term, &mut found);
    found
}

/// Whether the function can get from `from` to `to`.
fn reaches(f: &IrFunction, from: Site, to: Site) -> bool {
    let mut seen = HashSet::new();
    let mut open = vec![from];
    while let Some((b, start)) = open.pop() {
        if b == to.0 && start < to.1 {
            return true;
        }
        open.extend(after_block(f, b).into_iter().filter(|next| seen.insert(*next)).map(|next| (next, 0)));
    }
    false
}

/// Whether an instruction only reads the value of `local`, and no address of it stays anywhere.
fn only_uses_value(inst: &IrInst, local: LocalId) -> bool {
    match inst {
        IrInst::ListPush { list: place, .. } | IrInst::MapSet { map: place, .. } => {
            !is_in_place(place, local)
        }
        IrInst::AddFormat { text, .. } => *text != local,
        IrInst::EnumField { borrow_field, .. } => !borrow_field,
        IrInst::CopyLocal { .. }
        | IrInst::LoadPlace { .. }
        | IrInst::StorePlace { .. }
        | IrInst::MakeStruct { .. }
        | IrInst::MakeEnum { .. }
        | IrInst::EnumTag { .. }
        | IrInst::MakeSome { .. }
        | IrInst::IsSome { .. }
        | IrInst::UnwrapSome { .. }
        | IrInst::MakeOk { .. }
        | IrInst::MakeErr { .. }
        | IrInst::IsOk { .. }
        | IrInst::UnwrapOk { .. }
        | IrInst::UnwrapErr { .. }
        | IrInst::ListInit { .. }
        | IrInst::ArrayInit { .. }
        | IrInst::KeepClosure { .. }
        | IrInst::Call { .. }
        | IrInst::Print { .. }
        | IrInst::Format { .. }
        | IrInst::Drop { .. } => true,
        _ => false,
    }
}

/// Whether the way to `place` starts at `local` or needs it, as in `local[3].name`.
fn is_in_place(place: &IrPlace, local: LocalId) -> bool {
    let mut is_there = false;
    visit_place_reads(place, &mut |read| is_there |= read == local);
    is_there
}

/// Every variable in an instruction, so that it can be changed.
fn each_local(inst: &mut IrInst, on: &mut impl FnMut(&mut LocalId)) {
    match inst {
        IrInst::Const { dst, .. }
        | IrInst::MakeNone { dst, .. }
        | IrInst::ListNew { dst, .. }
        | IrInst::ListConst { dst, .. }
        | IrInst::ArrayConst { dst, .. }
        | IrInst::MapNew { dst, .. }
        | IrInst::SetFlag { flag: dst, .. } => on(dst),
        IrInst::CopyLocal { dst, src: val }
        | IrInst::CloneVal { dst, src: val, .. }
        | IrInst::Unary { dst, val, .. }
        | IrInst::Cast { dst, val, .. }
        | IrInst::MakeSome { dst, val, .. }
        | IrInst::ArrayRepeat { dst, val, .. }
        | IrInst::Is { dst, val, .. }
        | IrInst::FloatMathUnary { dst, val, .. }
        | IrInst::IntUnary { dst, val, .. }
        | IrInst::EnumTag { dst, scrutinee: val, .. }
        | IrInst::EnumField { dst, scrutinee: val, .. }
        | IrInst::IsSome { dst, opt: val, .. }
        | IrInst::UnwrapSome { dst, opt: val, .. }
        | IrInst::MakeErr { dst, err: val, .. }
        | IrInst::IsOk { dst, res: val, .. }
        | IrInst::UnwrapOk { dst, res: val, .. }
        | IrInst::UnwrapErr { dst, res: val, .. }
        | IrInst::ListLen { dst, list: val, .. }
        | IrInst::ListEnd { dst, list: val, .. }
        | IrInst::ListTotal { dst, list: val, .. }
        | IrInst::MapLen { dst, map: val, .. }
        | IrInst::StrFromView { dst, view: val }
        | IrInst::ViewAsStr { dst, view: val }
        | IrInst::StrAsView { dst, str_val: val, .. }
        | IrInst::StrLen { dst, s: val, .. }
        | IrInst::StrTrim { dst, s: val, .. }
        | IrInst::StrLines { dst, s: val, .. }
        | IrInst::ReadFile { dst, path: val } => [dst, val].into_iter().for_each(on),
        IrInst::Binary { dst: a, left: b, right: c, .. }
        | IrInst::EqBehind { dst: a, left: b, right: c, .. }
        | IrInst::SamePlace { dst: a, left: b, right: c }
        | IrInst::FloatMathBinary { dst: a, left: b, right: c, .. }
        | IrInst::IntMath { dst: a, left: b, right: c, .. }
        | IrInst::ListGet { dst: a, list: b, index: c, .. }
        | IrInst::ListContains { dst: a, list: b, val: c, .. }
        | IrInst::ListJoin { dst: a, list: b, sep: c, .. }
        | IrInst::ArrayGet { dst: a, arr_ptr: b, index: c, .. }
        | IrInst::ArrayContains { dst: a, arr_ptr: b, val: c, .. }
        | IrInst::MapGet { dst: a, map: b, key: c, .. }
        | IrInst::MapContains { dst: a, map: b, key: c, .. }
        | IrInst::MapNext { found: a, pos: b, map: c }
        | IrInst::MapEntry { dst: a, map: b, pos: c, .. }
        | IrInst::StrByte { dst: a, s: b, index: c, .. } => [a, b, c].into_iter().for_each(on),
        IrInst::Clamp { dst: a, val: b, low: c, high: d, .. }
        | IrInst::TextNext { found: a, ch: b, pos: c, text: d }
        | IrInst::LinesNext { found: a, line: b, pos: c, text: d }
        | IrInst::StrSlice { dst: a, s: b, start: c, end: d, .. } => [a, b, c, d].into_iter().for_each(on),
        IrInst::SplitNext { found, part, pos, text, separator } => {
            [found, part, pos, text, separator].into_iter().for_each(on);
        }
        IrInst::PartOf { dst, text, separator, index, .. } => {
            [dst, text].into_iter().chain(separator).chain(index).for_each(on);
        }
        IrInst::ListSlice { dst, list, start, end, .. } => [dst, list, start].into_iter().chain(end).for_each(on),
        IrInst::MakeStruct { dst, fields: all, .. }
        | IrInst::MakeEnum { dst, fields: all, .. }
        | IrInst::MakeClosure { dst, captured: all, .. }
        | IrInst::KeepClosure { dst, taken: all, .. }
        | IrInst::ListInit { dst, elems: all, .. }
        | IrInst::ArrayInit { dst, elems: all, .. } => all.iter_mut().chain([dst]).for_each(on),
        IrInst::MakeOk { dst, val, .. } => val.iter_mut().chain([dst]).for_each(on),
        IrInst::AddrOf { dst: val, place, .. }
        | IrInst::LoadPlace { dst: val, place }
        | IrInst::UnwrapSomeRef { dst: val, place, .. }
        | IrInst::TakeOptional { dst: val, place, .. }
        | IrInst::StorePlace { place, val }
        | IrInst::ListPush { list: place, val, .. }
        | IrInst::ListPop { dst: val, list: place, .. }
        | IrInst::Reserve { object: place, more: val, .. } => {
            on(val);
            each_local_of_place(place, on);
        }
        IrInst::ListSwap { list: place, i: a, j: b, .. }
        | IrInst::ArraySwap { arr: place, i: a, j: b, .. }
        | IrInst::ReadNumber { data: place, dst: a, index: b, .. }
        | IrInst::WriteNumber { data: place, index: a, val: b, .. }
        | IrInst::MapSet { map: place, key: a, val: b, .. }
        | IrInst::MapRemove { map: place, dst: a, key: b, .. } => {
            [a, b].into_iter().for_each(&mut *on);
            each_local_of_place(place, on);
        }
        IrInst::MapGetOrInsert { dst, map, key, val, .. } => {
            [dst, key, val].into_iter().for_each(&mut *on);
            each_local_of_place(map, on);
        }
        IrInst::ListChange { dst, list, args, .. } => {
            args.iter_mut().chain(dst).for_each(&mut *on);
            each_local_of_place(list, on);
        }
        IrInst::AssertFail { msg, .. } => msg.iter_mut().for_each(on),
        IrInst::NullFail { .. } => {}
        IrInst::Call { dst, callee, args, .. } => {
            args.iter_mut().chain(dst).for_each(&mut *on);
            if let IrCallee::Value(value) | IrCallee::Closure { closure: value, .. } = callee {
                on(value);
            }
        }
        IrInst::Print { args } => args.iter_mut().for_each(|(local, _)| on(local)),
        IrInst::Format { dst, parts } => {
            on(dst);
            each_local_of_text(parts, on);
        }
        IrInst::AddFormat { text, parts, printed } => {
            on(text);
            each_local_of_text(parts, on);
            if let Printed::If(prints) = printed {
                on(prints);
            }
        }
        IrInst::Drop { local, flag } => flag.iter_mut().chain([local]).for_each(on),
        IrInst::DropPlace { place, .. } => each_local_of_place(place, on),
        IrInst::DropParts { flag, parts } => {
            flag.iter_mut().for_each(&mut *on);
            for part in parts {
                each_local_of_place(&mut part.place, on);
                part.unless.iter_mut().for_each(&mut *on);
            }
        }
    }
}

fn each_local_of_place(place: &mut IrPlace, on: &mut impl FnMut(&mut LocalId)) {
    match place {
        IrPlace::Local(local) | IrPlace::Deref(local) => on(local),
        IrPlace::Const(_) => {}
        IrPlace::Field { base, .. } => each_local_of_place(base, on),
        IrPlace::Index { base, index, .. } => {
            on(index);
            each_local_of_place(base, on);
        }
    }
}

fn each_local_of_text(parts: &mut [IrFormatPart], on: &mut impl FnMut(&mut LocalId)) {
    for part in parts {
        if let IrFormatPart::Value(local, ..) | IrFormatPart::Item(local, _) = part {
            on(local);
        }
    }
}

fn each_local_at_end(term: &mut IrTerm, on: &mut impl FnMut(&mut LocalId)) {
    match term {
        IrTerm::Branch { cond: local, .. }
        | IrTerm::BranchLikely { cond: local, .. }
        | IrTerm::SwitchTag { scrutinee: local, .. }
        | IrTerm::Return(Some(local)) => on(local),
        IrTerm::Jump(_) | IrTerm::Return(None) | IrTerm::Unreachable => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{IrBlock, IrLocal};
    use crate::span::Span;
    use crate::types::{IntType, Type};

    // Three large variables, the flags of the first two, a number and a pointer.
    const A: LocalId = 0;
    const B: LocalId = 1;
    const C: LocalId = 2;
    const FLAG_A: LocalId = 3;
    const FLAG_B: LocalId = 4;
    const N: LocalId = 5;

    type Blocks = Vec<(Vec<IrInst>, IrTerm)>;

    fn make(dst: LocalId) -> IrInst {
        call(Some(dst), &[])
    }

    fn call(dst: Option<LocalId>, args: &[LocalId]) -> IrInst {
        let callee = IrCallee::Function("f".to_string());
        IrInst::Call { dst, callee, args: args.to_vec(), at: Span::default() }
    }

    fn copy(dst: LocalId, src: LocalId) -> IrInst {
        IrInst::CopyLocal { dst, src }
    }

    fn borrow(of: LocalId, mutable: bool) -> IrInst {
        IrInst::AddrOf { dst: N, place: IrPlace::Local(of), mutable }
    }

    fn item(base: IrPlace) -> IrPlace {
        let int = Type::Int(IntType::I64);
        let container_ty = Type::Array(Box::new(int.clone()), 4);
        let at = Span::default();
        IrPlace::Index { base: Box::new(base), index: N, elem_ty: int, container_ty, auto_deref_count: 0, bounds_elided: true, at }
    }

    fn field(base: IrPlace) -> IrPlace {
        let (struct_name, field_name) = ("S".to_string(), "x".to_string());
        IrPlace::Field { base: Box::new(base), struct_name, field_name, field_idx: 0, auto_deref_count: 0 }
    }

    fn read(of: LocalId) -> IrInst {
        call(None, &[of])
    }

    fn set(flag: LocalId, active: bool) -> IrInst {
        IrInst::SetFlag { flag, active }
    }

    fn close(local: LocalId, flag: LocalId) -> IrInst {
        IrInst::Drop { local, flag: Some(flag) }
    }

    fn end() -> IrTerm {
        IrTerm::Return(None)
    }

    fn split(then_bb: BlockId, else_bb: BlockId) -> IrTerm {
        IrTerm::Branch { cond: N, then_bb, else_bb }
    }

    /// The function after its variables were joined. `ty` is the type of the large ones.
    fn joined(ty: &Type, blocks: &Blocks) -> String {
        let mut f = function(ty, blocks);
        join(&mut f, &TypeRegistry::default());
        shown(f.blocks.iter().map(|block| (block.insts.clone(), block.term.clone())))
    }

    fn function(ty: &Type, blocks: &Blocks) -> IrFunction {
        let types = [ty.clone(), ty.clone(), ty.clone(), Type::Bool, Type::Bool, Type::Int(IntType::I64)];
        let blocks = blocks.iter().cloned().enumerate();
        IrFunction {
            name: "f".to_string(),
            params: Vec::new(),
            return_type: Type::Void,
            error_type: None,
            locals: types.into_iter().enumerate().map(|(id, ty)| IrLocal { id, name: String::new(), ty }).collect(),
            blocks: blocks.map(|(id, (insts, term))| IrBlock { id, insts, term }).collect(),
            loop_regions: Vec::new(),
            closure: None,
            with_next: false,
            declared_at: None,
            starts: None,
            in_registers: Default::default(),
        }
    }

    fn shown(blocks: impl IntoIterator<Item = (Vec<IrInst>, IrTerm)>) -> String {
        blocks.into_iter().map(|block| format!("{block:?}\n")).collect()
    }

    fn becomes(blocks: Blocks, wanted: Blocks) {
        assert_eq!(joined(&Type::Str, &blocks), shown(wanted));
    }

    fn stays(ty: &Type, blocks: Blocks, why: &str) {
        assert_eq!(joined(ty, &blocks), shown(blocks), "{why}");
    }

    #[test]
    fn a_value_that_moves_on_stays_where_it_is() {
        let leave = |local| IrTerm::Return(Some(local));
        becomes(
            vec![(vec![make(A), copy(B, A), borrow(B, true), copy(C, B)], leave(C))],
            vec![(vec![make(C), borrow(C, true)], leave(C))],
        );
        // One of two results, in a loop that borrows it.
        becomes(
            vec![
                (vec![], split(1, 2)),
                (vec![make(A), copy(C, A)], IrTerm::Jump(3)),
                (vec![make(B), copy(C, B)], IrTerm::Jump(3)),
                (vec![read(C)], IrTerm::Jump(0)),
            ],
            vec![
                (vec![], split(1, 2)),
                (vec![make(C)], IrTerm::Jump(3)),
                (vec![make(C)], IrTerm::Jump(3)),
                (vec![read(C)], IrTerm::Jump(0)),
            ],
        );
        // The call reads the old value, and C sets the variable when the call is done.
        becomes(
            vec![(vec![make(A), borrow(A, false), call(Some(B), &[N]), copy(A, B), read(A)], end())],
            vec![(vec![make(A), borrow(A, false), call(Some(A), &[N]), read(A)], end())],
        );
    }

    #[test]
    fn two_values_at_the_same_time_stay_apart() {
        let text = &Type::Str;
        stays(text, vec![(vec![make(A), make(B), read(A), copy(A, B), read(A)], end())], "the old value is read");
        let both = vec![(vec![make(A)], split(1, 2)), (vec![copy(B, A), read(B)], IrTerm::Jump(2)), (vec![read(A)], end())];
        stays(text, both, "both are read later");
        let round = vec![
            (vec![make(A)], IrTerm::Jump(1)),
            (vec![copy(B, A), make(A), borrow(B, false), call(None, &[N])], split(1, 2)),
            (vec![read(A)], end()),
        ];
        stays(text, round, "the first one gets a new value while a pointer leads to the second one");
        let seen = vec![
            (vec![make(A), borrow(A, false)], IrTerm::Jump(1)),
            (vec![make(B), call(None, &[N]), copy(A, B)], split(1, 2)),
            (vec![], end()),
        ];
        stays(text, seen, "a pointer leads to the old value");
    }

    #[test]
    fn a_value_that_was_copied_stays_apart_if_one_of_them_changes() {
        let array = &Type::Array(Box::new(Type::Int(IntType::I64)), 4);
        let changes = |mutable| vec![(vec![make(A), borrow(A, false), copy(B, A), borrow(B, mutable), read(B)], end())];
        stays(array, changes(true), "a pointer leads to the first one, and the second one changes");
        for place in [item(IrPlace::Local(B)), field(IrPlace::Local(B)), field(item(IrPlace::Local(B)))] {
            let part = IrInst::StorePlace { place, val: N };
            let part = vec![(vec![make(A), borrow(A, false), copy(B, A), part, call(None, &[N])], end())];
            stays(array, part, "a pointer leads to the first one, and a part of the second one changes");
        }
        let one = vec![(vec![make(B), borrow(B, false), borrow(B, false), read(B)], end())];
        assert_eq!(joined(array, &changes(false)), shown(one));
        stays(&Type::Str, vec![(vec![make(A), copy(B, A), read(B), read(A)], end())], "both are read");
        let small = vec![(vec![make(A), copy(B, A), read(B)], end())];
        stays(&Type::Int(IntType::I64), small, "a small one goes through a register");
    }

    /// The large arguments that a function gets itself, and not a copy, as the place of the call and the variable.
    #[test]
    fn a_function_can_have_what_nobody_needs_any_more() {
        let given = |ty: &Type, blocks: Blocks| {
            let mut given: Vec<_> = given_for_good(&function(ty, &blocks), &TypeRegistry::default()).into_iter().collect();
            given.sort_unstable();
            given
        };
        let text = &Type::Str;
        let array = &Type::Array(Box::new(Type::Int(IntType::I64)), 4);
        assert_eq!(given(text, vec![(vec![make(A), read(A), read(A)], end())]), [(0, 2, A)], "the last one");
        assert_eq!(given(text, vec![(vec![make(A), make(B), call(None, &[A, B, N])], end())]), [(0, 2, A), (0, 2, B)]);
        assert_eq!(given(array, vec![(vec![make(A), call(None, &[A, A])], end())]), [], "it can change one of them");
        assert_eq!(given(text, vec![(vec![make(A), call(Some(A), &[A]), read(A)], end())]), [(0, 1, A), (0, 2, A)]);
        let round = |first| vec![(first, IrTerm::Jump(1)), (vec![read(A)], split(1, 2)), (vec![], end())];
        assert_eq!(given(array, round(vec![make(A)])), [], "the next round needs it");
        let new_one = vec![(vec![make(A), read(A)], split(0, 1)), (vec![], end())];
        assert_eq!(given(text, new_one), [(0, 1, A)], "the next round makes a new one");
        // What a pointer leads to can still be read after a copy was given, but not after a move.
        let seen = || vec![(vec![make(A), borrow(A, false), read(A), call(None, &[N])], end())];
        assert_eq!((given(array, seen()), given(text, seen())), (vec![], vec![(0, 2, A)]));
        assert_eq!(given(&Type::Int(IntType::I64), vec![(vec![make(A), read(A)], end())]), [], "it goes through a register");
    }

    #[test]
    fn two_variables_that_become_one_have_one_flag() {
        let moved = vec![(
            vec![make(A), set(FLAG_A, true), read(N), set(FLAG_A, false), copy(B, A), close(A, FLAG_A), set(FLAG_B, true)],
            split(1, 2),
        )];
        let last = || [(vec![set(FLAG_B, false), read(B)], IrTerm::Jump(2)), (vec![close(B, FLAG_B)], end())];
        let wanted = vec![(vec![make(B), set(FLAG_B, true), read(N), set(FLAG_B, true)], split(1, 2))];
        becomes(moved.into_iter().chain(last()).collect(), wanted.into_iter().chain(last()).collect());
        // The flag of the first one is off where it would be closed, but with one flag this would close the second one. Without
        // that instruction, nothing says what a crash has to close.
        let start = [make(A), set(FLAG_A, true), read(N), set(FLAG_A, false), copy(B, A), set(FLAG_B, true)];
        let late = |last: &[IrInst]| vec![([&start[..], &[close(A, FLAG_A), read(B), set(FLAG_B, false)], last].concat(), end())];
        let wanted = vec![make(B), set(FLAG_B, true), read(N), set(FLAG_B, true), read(B), set(FLAG_B, false), close(B, FLAG_B)];
        becomes(late(&[close(B, FLAG_B)]), vec![(wanted, end())]);
        // The old value is closed after the call.
        let again = vec![(
            vec![
                make(A), set(FLAG_A, true), borrow(A, false), call(Some(B), &[N]), set(FLAG_B, true), close(A, FLAG_A),
                set(FLAG_B, false), copy(A, B), set(FLAG_A, true), close(A, FLAG_A), close(B, FLAG_B),
            ],
            end(),
        )];
        stays(&Type::Str, again, "the old value is still there when the new one is made");
    }

    /// Takes field `at` of the first variant out of `src`.
    fn take(dst: LocalId, src: LocalId, at: usize) -> IrInst {
        let enum_name = String::new();
        IrInst::EnumField { dst, scrutinee: src, enum_name, variant_idx: 0, field_idx: at, is_ref: false, borrow_field: false, borrow_mut: false }
    }

    fn inside(ty: &Type, blocks: Blocks) -> Vec<(LocalId, LocalId)> {
        stays_inside(&function(ty, &blocks), &TypeRegistry::default()).into_iter().collect()
    }

    #[test]
    fn a_value_stays_in_the_one_that_it_comes_from() {
        let text = &Type::Str;
        let two = vec![make(A), take(B, A, 0), take(C, A, 1), read(B), read(C)];
        assert_eq!(inside(text, vec![(two, end())]), [(B, A), (C, A)], "two values of one variant");
        let deep = vec![make(A), take(B, A, 0), take(C, B, 0), read(C)];
        assert_eq!(inside(text, vec![(deep, end())]), [(B, A), (C, B)], "one in the other");
        // The arms of a `when` meet at an instruction that closes what nobody took.
        let when = vec![
            (vec![make(A), set(FLAG_A, true)], split(1, 2)),
            (vec![set(FLAG_A, false), take(B, A, 0), read(B)], IrTerm::Jump(3)),
            (vec![], IrTerm::Jump(3)),
            (vec![close(A, FLAG_A)], split(0, 4)),
            (vec![], end()),
        ];
        assert_eq!(inside(text, when), [(B, A)], "the flag is off on this way");
    }

    #[test]
    fn a_value_gets_its_own_place_if_somebody_needs_the_old_one() {
        let text = &Type::Str;
        let apart = |ty: &Type, insts: Vec<IrInst>, why: &str| assert_eq!(inside(ty, vec![(insts, end())]), [], "{why}");
        apart(text, vec![make(A), take(B, A, 0), read(A), read(B)], "all of it is read later");
        let twice = vec![make(A), take(B, A, 0), take(C, A, 0), read(B), read(C)];
        assert_eq!(inside(text, vec![(twice, end())]), [(C, A)], "only the last one can stay");
        apart(text, vec![make(A), take(B, A, 0), make(A), read(B)], "the outer one gets a new value");
        let mut other = take(C, A, 1);
        if let IrInst::EnumField { variant_idx, .. } = &mut other { *variant_idx = 1 }
        let variants = vec![make(A), take(B, A, 0), other, read(B), read(C)];
        assert_eq!(inside(text, vec![(variants, end())]), [(C, A)], "another variant has its values at the same place");
        apart(text, vec![make(A), take(B, A, 0), call(Some(A), &[B])], "the new value is made out of the inner one");
        apart(text, vec![make(A), take(B, A, 0), make(B), read(B)], "the inner one gets a new value");
        let array = &Type::Array(Box::new(Type::Int(IntType::I64)), 4);
        let part = IrInst::StorePlace { place: item(IrPlace::Local(B)), val: N };
        apart(array, vec![make(A), borrow(A, false), take(B, A, 0), part, call(None, &[N])], "a pointer leads to the outer one");
        let deep = vec![make(A), take(B, A, 0), take(C, B, 0), make(A), read(C)];
        assert_eq!(inside(text, vec![(deep, end())]), [(B, A)], "the outermost one gets a new value");
    }
}
