use super::wording::NEEDS_MUT;
use super::*;

/// What a `&` can do with the data of an entry.
pub(super) enum View {
    /// No `&` leads there.
    None,
    /// One can point at the data itself, and none goes further.
    ToData,
    /// One can go through a `&mut` that is kept there.
    Through,
}

/// The label of the place that still needs a borrow.
pub(super) const STILL_USED: &str = "borrow is still used here";

impl<'a> FnChecker<'a> {
    /// Releases locks held by any local borrow variable that is never referenced again
    /// in any remaining statement (or enclosing loop body if declared outside the loop)
    /// and is not transitively reachable through another live non-reborrow reference.
    ///
    /// Only between statements. In `xs.push(f)`, nothing holds `f` for a moment, but what it points at
    /// still has pointers of its own.
    pub(super) fn release_dead_borrows(&mut self) {
        if !self.scoped_locks.is_empty() || !self.waiting.is_empty() {
            return;
        }
        let live = self.live_vars(&[]);
        // What a closure stores in a parameter is checked by what the parameter points at. That has to stay known, no
        // matter if anything reads the parameter later.
        let of_closures = &self.params[1..];
        let of_closure = |id: VarId| of_closures.iter().any(|p| (p.first..p.first + p.count).contains(&id));
        for (id, (v, live)) in self.vars.iter_mut().zip(live).enumerate() {
            if !live && !v.holds_borrows.is_empty() && !of_closure(id) {
                v.holds_borrows.clear();
            }
        }
    }

    /// Keeps `entry` locked until `unlock_to` lets go of it.
    pub(super) fn lock(&mut self, entry: BorrowEntry, in_call: bool) {
        self.scoped_locks.push(ScopedLock { id: self.next_lock, entry, in_call, of_loop: None });
        self.next_lock += 1;
    }

    /// Locks what the `for` loop goes over that starts now.
    pub(super) fn lock_for_loop(&mut self, entry: BorrowEntry) {
        self.lock(entry, false);
        self.scoped_locks.last_mut().unwrap().of_loop = Some(self.remaining_scopes.len());
    }

    fn has_ended(&self, lock: &ScopedLock) -> bool {
        self.vars.get(lock.entry.target).is_some_and(|var| var.ended_locks.contains(&lock.id))
            || lock.of_loop.is_some_and(|at| self.has_no_next_round(at))
    }

    /// True if the loop at `at` in `remaining_scopes` surely ends in this round, because the statements after this one
    /// lead to a `break` or a `return`. Then nothing reads what it goes over any more.
    fn has_no_next_round(&self, at: usize) -> bool {
        let uses = self.uses();
        let search = Search::new(uses, "", &self.skip_spans);
        let mut jump = None;
        let mut in_loop = self.remaining_scopes.len();
        for (i, scope) in self.remaining_scopes.iter().enumerate().skip(at + 1).rev() {
            if scope.loop_depth.is_some() {
                // What comes after an inner loop runs next, however that loop ends.
                jump = None;
                in_loop = i;
            } else if jump.is_none()
                && let Some(end) = uses.end(scope.remaining)
            {
                let inner = self.remaining_scopes[i + 1..in_loop].iter().map(|inner| inner.remaining);
                let passed = inner.chain([&scope.remaining[..=end]]);
                jump = passed.map(|stmts| search.jump(stmts, false)).max();
                // A `return` in a closure only leaves the closure, and the loop around that goes on.
                if jump == Some(Jump::Return) && !self.remaining_scopes[at + 1..i].iter().any(|around| around.is_closure) {
                    return true;
                }
            }
        }
        // The loop isn't in there any more while a `break` is checked.
        jump == Some(Jump::Break) || self.remaining_scopes.len() <= at
    }

    /// Ends the locks that went through the `&mut` in the variable `id`, because it gets another one.
    pub(super) fn end_locks_through(&mut self, id: VarId) {
        let through = |lock: &&ScopedLock| lock.entry.target == id && lock.entry.from_mut_reborrow;
        self.vars[id].ended_locks = self.scoped_locks.iter().filter(through).map(|lock| lock.id).collect();
    }

    /// Which variables can still be reached, by name or through a pointer. `escaping` is what a
    /// value borrows that is on its way out of a block.
    pub(super) fn live_vars(&self, escaping: &[BorrowEntry]) -> Vec<bool> {
        let n = self.vars.len();
        let mut live = vec![false; n];

        for (id, v) in self.vars.iter().enumerate() {
            // A variable that holds nothing keeps nothing locked, so its uses don't matter here.
            if !v.holds_borrows.is_empty()
                && (v.still_closes() || (!v.shadowed && self.is_var_live_after_current(id)))
            {
                live[id] = true;
            }
        }
        let locks = self.scoped_locks.iter().filter(|lock| !self.has_ended(lock)).map(|lock| &lock.entry);
        let temps = self.open_temps.iter().flat_map(|t| &t.value.borrows);
        for entry in locks.chain(temps).chain(escaping) {
            if !entry.from_mut_reborrow && entry.target < n {
                live[entry.target] = true;
            }
        }

        let mut changed = true;
        while changed {
            changed = false;
            for id in 0..n {
                if !live[id] {
                    continue;
                }
                for b in &self.vars[id].holds_borrows {
                    if !b.from_mut_reborrow && b.target < n && !live[b.target] {
                        live[b.target] = true;
                        changed = true;
                    }
                }
            }
        }

        live
    }

    /// The first variable that is still in use and holds a borrow that `wanted` is true for. `moving` is
    /// what the values that are on their way to a new place point at.
    fn live_holder(
        &self,
        moving: &[&[BorrowEntry]],
        wanted: impl Fn(&&BorrowEntry) -> bool,
    ) -> Option<(VarId, &BorrowEntry)> {
        let mut live = None;
        self.vars.iter().enumerate().find_map(|(id, var)| {
            // A pointer into the variable's own data that a call could have put there is no reason to leave the variable alone.
            // It is only one for whoever takes it out.
            let is_own = |b: &&BorrowEntry| b.assumed.is_some() && b.target == id;
            let entry = var.holds_borrows.iter().filter(|b| !is_own(b)).find(&wanted)?;
            let live = live.get_or_insert_with(|| self.live_vars(&moving.concat()));
            live[id].then_some((id, entry))
        })
    }

    /// Keeps `borrows` locked until the function ends, because they were stored in the caller's data.
    pub(super) fn keep_borrows_for_caller(&mut self, borrows: &[BorrowEntry]) {
        let held = &mut self.vars[self.caller_var].holds_borrows;
        for b in borrows {
            push_borrow_unique(held, b.clone());
        }
    }

    /// The parameter a hidden stand-in belongs to (`None` for every other variable).
    pub(super) fn stand_in_param(&self, id: VarId) -> Option<usize> {
        let mut before = 0;
        self.params.iter().find_map(|p| {
            let first = p.first + p.count;
            let found = (first..first + p.count).contains(&id).then(|| before + id - first);
            before += p.count;
            found
        })
    }

    /// The hidden stand-in of the variable `id`, if that is a parameter.
    pub(super) fn stand_in_of(&self, id: VarId) -> Option<VarId> {
        self.params.iter().find(|p| (p.first..p.first + p.count).contains(&id)).map(|p| id + p.count)
    }

    pub(super) fn param_ty(&self, mut param: usize) -> &Type {
        let mut params = self.params.iter();
        let of = params.find(|p| {
            let is_here = param < p.count;
            param -= if is_here { 0 } else { p.count };
            is_here
        });
        &self.vars[of.unwrap().first + param].ty
    }

    /// Whether the parameter `param` belongs to a closure.
    pub(super) fn is_of_closure(&self, param: usize) -> bool {
        param >= self.params[0].count
    }

    /// True if the data at `path` can change through the parameter, because every pointer on the way is
    /// a `&mut`.
    pub(super) fn can_change_through(&self, param: usize, path: &[String]) -> bool {
        !self.registry.types_behind_mut(self.param_ty(param), path).is_empty()
    }

    /// The type of the variable, or of the new value, that `b` points at.
    pub(super) fn ty_of_target<'b>(&'b self, b: &'b BorrowEntry) -> &'b Type {
        b.new_value.as_ref().map_or(&self.vars[b.target].ty, |new| &new.ty)
    }

    /// The type of the field that `b` locks, if it is a lock on a known field. The data behind it is only reached through
    /// that field.
    pub(super) fn locked_field(&self, b: &BorrowEntry) -> Option<Type> {
        if b.fields.is_empty() || !b.is_way_to_other_data() {
            return None;
        }
        let ty = self.registry.types_at(self.ty_of_target(b), &b.fields).pop()?;
        (!matches!(ty, Type::Unknown | Type::Error)).then_some(ty)
    }

    /// True if each lock in the borrows of a value of type `held` comes with a borrow of data that isn't locked only. The same
    /// goes for a borrow of a variable that the pointers in there can't point at: it only leads to the data. After a
    /// mistake that was reported, there can be data behind a lock that came there later than the value was taken out. And if
    /// the function needs a version of a generic one that isn't there yet, some types are unknown and it is checked again.
    ///
    /// It only sees what is missing if the variable itself says what is behind it, and if the entry can't be the data. Of 11
    /// programs in which a closure gave too little, it stopped at two.
    pub(super) fn has_data_behind_locks(&self, held: &Type, borrows: &[BorrowEntry]) -> bool {
        let aims = self.registry.direct_pointees(held);
        let leads_on = |lock: &BorrowEntry| {
            let var = &self.vars[lock.target];
            // `line.words` goes through the pointer `line`. What that one points at isn't the data behind `words`.
            let on_the_way = |n| match n {
                0 => vec![var.ty.clone()],
                _ => self.registry.types_at(&var.ty, &lock.fields[..n]),
            };
            let on_the_way: Vec<Type> = (0..lock.fields.len()).flat_map(on_the_way).collect();
            let is_on_the_way = |e: &BorrowEntry| {
                on_the_way.iter().any(|ty| matches!(ty, Type::Ref { .. }) && self.could_hold(ty, e))
            };
            // The lock of `page.line.words` is on `page.line`, and the value comes from further behind.
            let locked = self.registry.direct_pointees(self.locked_field(lock).as_ref().unwrap_or(&var.ty));
            let is_direct = locked.iter().any(|(_, data)| aims.iter().any(|(_, aim)| aim == data));
            let is_there = |e: &BorrowEntry| paths_overlap(e.path_in(&var.ty), lock.path_in_target()) && !is_on_the_way(e);
            let mut data = var.holds_borrows.iter().filter(|e| e.points_at_target() && is_there(e)).peekable();
            is_direct && data.peek().is_some() && !data.any(|e| borrows.iter().any(|b| b.target == e.target))
        };
        let is_data = |b: &BorrowEntry| {
            let is_at = || self.stand_in_param(b.target).is_some() || self.points_into(held, self.ty_of_target(b));
            b.points_at_target() && is_at()
        };
        let is_final = self.diagnostics.is_empty() && self.needs.is_empty();
        !is_final || !borrows.iter().filter(|b| !is_data(b)).any(leads_on)
    }

    /// Works out for every mutable entry of a value of the type `ty` whether a `&` in there goes through it, and gives that
    /// `&` a lock of its own. See `what_can_move`.
    pub(super) fn add_views(&self, ty: &Type, borrows: &mut Vec<BorrowEntry>) {
        for at in 0..borrows.len() {
            match self.view_in(ty, &borrows[at]) {
                Some(View::Through) => {
                    let lock = borrows[at].view();
                    push_borrow_unique(borrows, lock);
                }
                Some(View::None) => borrows[at].only_mut = true,
                Some(View::ToData) | None => {}
            }
        }
    }

    /// The same after the call at `call`, which could keep a `&` to everything it got to.
    pub(super) fn add_views_after(&self, ty: &Type, borrows: &mut Vec<BorrowEntry>, call: Span) {
        self.add_views(ty, borrows);
        for at in 0..borrows.len() {
            let entry = BorrowEntry { only_mut: false, ..borrows[at].clone() };
            let is_through = || matches!(self.view_in(ty, &entry), Some(View::Through));
            if borrows[at].only_mut && is_through() {
                push_borrow_unique(borrows, BorrowEntry { assumed: Some(call), ..entry.view() });
            }
        }
    }

    /// The same for a value that is made from another one, as when a `&mut` becomes a `&`.
    pub(super) fn add_new_views(&self, ty: &Type, borrows: &mut Vec<BorrowEntry>) {
        borrows.iter_mut().for_each(|b| b.only_mut = false);
        self.add_views(ty, borrows);
    }

    /// What a `&` in a value of the type `ty` can do with the data of the entry `b`. `None` if nothing has to be worked out.
    fn view_in(&self, ty: &Type, b: &BorrowEntry) -> Option<View> {
        if !b.mutable || b.only_mut {
            return None;
        }
        match b.path_in(ty) {
            [] => self.view_kept_in(std::slice::from_ref(ty), b),
            path => self.view_kept_in(&self.registry.types_at(ty, path), b),
        }
    }

    /// The same for a `&` that is kept in data of one of the types `holders`. A parameter's data is locked through the
    /// parameter itself.
    pub(super) fn view_kept_in(&self, holders: &[Type], b: &BorrowEntry) -> Option<View> {
        if self.stand_in_param(b.target).is_some() {
            return None;
        }
        let types = self.borrow_types(b);
        let mut found = View::None;
        for holder in holders {
            for leaf in self.leaves_of(holder).iter().filter(|leaf| leaf.is_shared) {
                // The data of a lock is behind the pointer that the lock is about. So a `&` to that data goes through it as
                // well: `&w.items` through `w`.
                let is_there = self.fits(*leaf, &types);
                if self.goes_beyond(*leaf, &types) || is_there && !b.points_at_target() {
                    return Some(View::Through);
                }
                if is_there {
                    found = View::ToData;
                }
            }
        }
        Some(found)
    }

    /// A mistake in this checker: an entry that a `&` goes through, without a lock of its own. It asks the same function as
    /// `add_views`, so it finds a value whose locks were never worked out, but not a wrong answer of `view_kept_in`, and not a
    /// wrong `only_mut`.
    fn lacks_view<'b>(&self, ty: &Type, borrows: &'b [BorrowEntry]) -> Option<&'b BorrowEntry> {
        borrows.iter().find(|b| {
            let is_lock = |other: &BorrowEntry| {
                !other.mutable && other.is_way_to_other_data() && other.target == b.target && other.fields == b.fields
            };
            matches!(self.view_in(ty, b), Some(View::Through)) && !borrows.iter().any(is_lock)
        })
    }

    /// How long the variable, or the new value, lives that `b` points at.
    fn depth_of_target(&self, b: &BorrowEntry) -> usize {
        b.new_value.as_ref().map_or(self.vars[b.target].declared_depth, |new| new.depth)
    }

    /// What a pointer to the new value `info` borrows: the value itself, and through it everything that the
    /// pointers in there lead to.
    pub(super) fn to_new_value(&self, info: &ExprInfo, mutable: bool, span: Span) -> Vec<BorrowEntry> {
        let itself = BorrowEntry {
            target: self.new_values,
            fields: Vec::new(),
            deep: true,
            flat: !self.registry.contains_borrow(&info.ty),
            from_mut_reborrow: false,
            through: false,
            several: false,
            came_in: None,
            // When this value closes, it can change the data that the pointers in it lead to. So they can't be
            // used any longer than the value.
            in_new: u8::from(self.registry.closing_of(&info.ty).changes()),
            new_value: Some(Rc::new(NewValue { ty: info.ty.clone(), depth: self.block_depth + 1 })),
            held_in: None,
            only_mut: false,
            assumed: None,
            // Nothing else can point at it, so it needs no lock.
            mutable: false,
            span,
        };
        info.borrowed_vars.iter().map(|b| b.in_new(mutable, span)).chain([itself]).collect()
    }

    /// The types of the data at a borrow.
    pub(super) fn types_at_borrow(&self, b: &BorrowEntry) -> Vec<Type> {
        match self.stand_in_param(b.target) {
            // Any type can be further in, and `Unknown` fits everything.
            Some(_) if hops(&b.fields) >= MAX_HOPS => vec![Type::Unknown],
            Some(param) => self.registry.types_at(self.param_ty(param), &b.fields),
            None => {
                if let Some(field) = self.locked_field(b) {
                    return vec![field];
                }
                let whole = self.ty_of_target(b);
                let mut found = self.registry.types_at(whole, &b.fields);
                if matches!(whole, Type::Ref { .. } | Type::StrView)
                    || found.contains(&Type::Unknown)
                {
                    found.push(whole.clone());
                }
                found
            }
        }
    }

    /// What a pointer kept in a `holder` has to keep locked at `b`: the data itself if it can point
    /// at it, or only a lock if it can point at something behind a `&mut` kept there.
    pub(super) fn borrow_or_lock(&self, holder: &Type, b: &BorrowEntry) -> Option<BorrowEntry> {
        if self.could_hold(holder, b) {
            return Some(b.clone());
        }
        self.could_go_through(holder, b).then(|| b.clone().lock_only())
    }

    /// The same for a value of one of the types `holders`. One that can point at the data itself is enough.
    pub(super) fn borrow_or_lock_in(&self, holders: &[Type], b: &BorrowEntry) -> Option<BorrowEntry> {
        if holders.iter().any(|holder| self.could_hold(holder, b)) {
            return Some(b.clone());
        }
        holders.iter().any(|holder| self.could_go_through(holder, b)).then(|| b.clone().lock_only())
    }

    /// True if a pointer kept in a `holder` could point at something behind a `&mut` in the data that `b`
    /// describes.
    pub(super) fn could_go_through(&self, holder: &Type, b: &BorrowEntry) -> bool {
        let mut types = self.types_at_borrow(b);
        while let Some(ty) = types.pop() {
            if self.leads_into(holder, &ty) {
                return true;
            }
            if let Type::Ref { inner, .. } = ty {
                types.push(*inner);
            }
        }
        false
    }

    /// True if a pointer kept in a `holder` could point at the data that `b` describes.
    pub(super) fn could_hold(&self, holder: &Type, b: &BorrowEntry) -> bool {
        if self.stand_in_param(b.target).is_some() {
            let types = self.types_at_borrow(b);
            return types.iter().any(|t| self.points_into(holder, t));
        }
        // `b` can also stand for the data behind this variable, if it is a pointer.
        let field = self.locked_field(b);
        let mut ty = field.as_ref().unwrap_or_else(|| self.ty_of_target(b));
        loop {
            if self.points_into(holder, ty) {
                return true;
            }
            match ty {
                Type::Ref { inner, .. } => ty = inner,
                _ => return false,
            }
        }
    }

    /// Finds a borrow that would leave a variable's or a parameter's data pointing into itself, if
    /// `borrows` were stored at `to` in a value of one of the types `holders`.
    pub(super) fn stored_in_itself(
        &self,
        borrows: &[BorrowEntry],
        to: &BorrowEntry,
        holders: &[Type],
    ) -> Option<VarId> {
        // A new pointer locks the variable it was made from. One that was already in the caller's
        // data, and is only moved or copied, locks nothing.
        let new = borrows.iter().any(|b| self.stand_in_param(b.target).is_none());
        let bad = borrows.iter().find(|b| self.points_into_itself(b, to, holders, new))?;
        Some(bad.target)
    }

    /// True if storing `from` at `to` could leave data pointing into itself. For a parameter's data
    /// the caller would never find out: it only knows that the data was passed in. So nothing that
    /// can still change through the parameter may be stored in the same parameter.
    fn points_into_itself(
        &self,
        from: &BorrowEntry,
        to: &BorrowEntry,
        holders: &[Type],
        new: bool,
    ) -> bool {
        from.target == to.target && self.could_point_back(from, holders, new) && !self.are_apart(from, to)
    }

    /// The path to the pointer that leads to `b`, if it is one that a parameter passed by value came with. Each of these
    /// has an entry of its own.
    pub(super) fn own_pointer<'b>(&self, b: &'b BorrowEntry) -> Option<&'b [String]> {
        let is_value = self.stand_in_param(b.target).is_some_and(|p| !matches!(self.param_ty(p), Type::Ref { .. }));
        let last_hop = b.fields.iter().position(|step| step == HOP)?;
        (is_value && hops(&b.fields) == 1).then(|| &b.fields[..=last_hop])
    }

    /// The pointers in a parameter passed by value are separate borrows, and the caller locks each of them. Anything
    /// further in, it can still reach another way.
    pub(super) fn are_apart(&self, from: &BorrowEntry, to: &BorrowEntry) -> bool {
        self.own_pointer(from).is_some_and(|pointer| !paths_overlap(pointer, &to.fields))
    }

    /// The part of `points_into_itself` that is the same for every place with the types `holders`.
    pub(super) fn could_point_back(&self, from: &BorrowEntry, holders: &[Type], new: bool) -> bool {
        let Some(param) = self.stand_in_param(from.target) else {
            return true;
        };
        let Some(last_hop) = from.fields.iter().rposition(|step| step == HOP) else {
            return true;
        };
        let ty = self.param_ty(param);
        let can_change = self.registry.types_behind_mut(ty, &from.fields);
        let cut_off = hops(&from.fields) >= MAX_HOPS;
        let aims = |pointer: &&(bool, Type)| {
            let (_, aim) = pointer;
            can_change.iter().any(|t| cut_off || self.registry.holds_inline(t, aim))
        };
        let pointers: Vec<(bool, Type)> = holders.iter().flat_map(|t| self.registry.aims(t)).collect();
        let mut risky = pointers.iter().filter(aims).peekable();
        if risky.peek().is_none() {
            return false;
        }
        if new {
            return true;
        }
        let at = self.registry.types_at(ty, &from.fields[..last_hop]);
        if !cut_off {
            let kept: Vec<(bool, Type)> = at.iter().flat_map(|t| self.registry.aims(t)).collect();
            return !risky.all(|pointer| kept.contains(pointer));
        }
        // The path stands for everything from there on, so any pointer further in can be the one that was moved. But one that
        // can also have been made out of another `&mut` there counts as new.
        let kept = self.registry.aims_further_in(&at);
        let is_made = |(mutable, aim): &(bool, Type)| {
            let others = kept.iter().filter(|(can_change, t)| *can_change && !(*mutable && t == aim));
            others.into_iter().any(|(_, t)| self.registry.holds_inline(t, aim))
        };
        !risky.all(|pointer| kept.contains(pointer) && !is_made(pointer))
    }

    /// The struct or enum that has the pointer to `b`, if a parameter leads to a list, a map or an optional of them. A
    /// caller can't pass the pointers in there as separate parameters.
    pub(super) fn held_in_many(&self, b: &BorrowEntry) -> Option<Type> {
        let last_hop = b.fields.iter().rposition(|step| step == HOP)?;
        let ty = self.param_ty(self.stand_in_param(b.target)?);
        let mut inside = self.registry.types_at(ty, &b.fields[..last_hop]);
        let (Some(whole), None) = (inside.pop(), inside.pop()) else { return None };
        let mut item = &whole;
        while let Type::List(inner) | Type::Array(inner, _) | Type::Optional(inner) | Type::Map(_, inner) = item {
            item = inner;
        }
        (*item != whole && matches!(item, Type::Struct(_) | Type::Enum(_))).then(|| item.clone())
    }

    pub(super) fn report_points_into_itself(&mut self, id: VarId, span: Span) {
        let name = &self.vars[id].name;
        let message = format!("cannot store a borrow of `{name}` into `{name}` itself");
        self.report(Diagnostic::error(message, span).with_code("self-borrow"));
    }

    /// Rejects storing a borrow from one parameter in another unless the signature says so.
    pub(super) fn check_store_in_param(&mut self, target: usize, borrows: &[BorrowEntry], span: Span) {
        let Some(sig) = self.sig.clone() else {
            return;
        };
        if self.is_of_closure(target) {
            self.check_store_in_closure_param(target, &sig, borrows, span);
            return;
        }
        let (name, ty, param_span) = &sig.params[target];
        let stores = self.registry.stores_in(ty);
        for b in borrows {
            let Some(source) = self.stand_in_param(b.target).filter(|source| !self.is_of_closure(*source)) else {
                continue;
            };
            let (source_name, source_ty, _) = &sig.params[source];
            let allowed = source == target
                || sig.store_sources(target).iter().any(|f| f.covers(source, &b.fields))
                || !stores
                    .iter()
                    .any(|u| self.registry.output_can_borrow_from(u, source_ty));
            if !allowed {
                let written = match (name.as_str(), sig.has_self && target == 0) {
                    (_, true) if matches!(ty, Type::Ref { .. }) => "&mut self".to_string(),
                    (_, true) => "self".to_string(),
                    _ => format!("{name}: {ty}"),
                };
                let listed = &sig.param_from[target];
                let useful = listed.iter().filter(|f| sig.params[f.param].1.may_hold_borrow());
                let mut sources: Vec<String> = useful.map(|f| sig.source_name(f.param, &f.fields)).collect();
                let exact = listed.iter().any(|f| f.param == source);
                sources.push(sig.source_name(source, if exact { &b.fields } else { &[] }));
                let message = match &self.closing_now {
                    Some(value) => format!("closing {value} may store a borrow from `{source_name}` in `{name}`"),
                    None => format!("{} stores a borrow from `{source_name}` in `{name}`", self.this_function()),
                };
                let found = Diagnostic::error(message, span)
                    .with_code("missing-param-from")
                    .with_label(*param_span, format!("signature does not list `{source_name}`"))
                    .with_primary_label(format!("borrow from `{source_name}` stored in `{name}`"))
                    .with_note("a function that stores a borrow in a `&mut` parameter must list its source with `from`")
                    .with_help(format!("update the parameter to `{written} from {}`", sources.join(", ")));
                self.report(found);
                return;
            }
        }
        self.check_not_taken(Gives::Stored(target), borrows, span);
    }

    /// Rejects giving the caller a pointer to a parameter's own data, if the signature says that all of
    /// this was taken out of it. The caller doesn't keep that data locked.
    fn check_not_taken(&mut self, what: Gives, borrows: &[BorrowEntry], span: Span) {
        let Some(sig) = self.sig.clone() else {
            return;
        };
        let holders = match what {
            Gives::Stored(param) => self.registry.stores_in(&sig.params[param].1),
            _ => sig.type_of(what).cloned().into_iter().collect(),
        };
        let sources = sig.sources_of(what);
        let points_into = |b: &&BorrowEntry| {
            let Some(param) = self.stand_in_param(b.target) else {
                return false;
            };
            if self.in_closure() && !self.is_of_closure(param) && !matches!(what, Gives::Stored(_)) {
                return false;
            }
            let mut covering = sources.iter().filter(|s| s.covers(param, &b.fields)).peekable();
            hops(&b.fields) == 0
                && b.points_at_target()
                && covering.peek().is_some()
                && covering.all(|s| self.registry.is_taken_out(&sig, what, s))
                && holders.iter().any(|holder| self.could_hold(holder, b))
        };
        let Some(b) = borrows.iter().find(points_into) else {
            return;
        };
        let param = self.stand_in_param(b.target).unwrap();
        let owner = sig.source_name(param, &[]);
        let part = sig.source_name(param, &b.fields);
        let (gives, start) = match what {
            Gives::Result => ("returns", format!("-> {}", sig.return_type)),
            Gives::Error => ("fails with", format!("fails {}", holders[0])),
            Gives::Stored(to) if sig.has_self && to == 0 => ("stores", "&mut self".to_string()),
            Gives::Stored(to) => ("stores", format!("{}: {}", sig.params[to].0, sig.params[to].1)),
        };
        let field = FromSource {
            param,
            fields: b.fields.clone(),
        };
        let mut note = format!("callers treat this result as moved out of `{owner}`");
        let help = if b.fields.is_empty() || !self.registry.can_name(&sig, what, &field) {
            format!("copy that data instead, or take `{owner}` as a `&` borrow")
        } else {
            note.push_str(&format!(" unless `from` names `{part}`"));
            let lends = |s: &&FromSource| {
                let types = self.registry.types_at(&sig.params[s.param].1, &s.fields);
                types.iter().any(|t| holders.iter().any(|holder| self.registry.output_can_borrow_from(holder, t)))
            };
            let listed = sources.iter().filter(lends).map(|s| sig.source_name(s.param, &s.fields));
            let mut listed: Vec<String> = listed.filter(|s| *s != owner).collect();
            listed.push(part.clone());
            format!("update the signature to `{start} from {}`", listed.join(", "))
        };
        let message = format!("{} {gives} a borrow of `{part}` instead of moving out of `{owner}`", self.this_function());
        let found = Diagnostic::error(message, span)
            .with_code("points-into-moved")
            .with_primary_label(format!("points into `{part}`"))
            .with_note(note)
            .with_help(help);
        self.report(found);
    }

    /// Rejects returning (or failing with) a borrow from a parameter the signature doesn't allow.
    pub(super) fn check_result_sources(&mut self, is_error: bool, borrows: &[BorrowEntry], span: Span) {
        let Some(sig) = self.sig.clone() else {
            return;
        };
        let (written, ty, verb, before) = if is_error {
            let Some(ty) = &sig.error_type else {
                return;
            };
            (&sig.error_from, ty, "fail with", "fails")
        } else {
            (&sig.return_from, &sig.return_type, "return", "->")
        };
        let allowed = sig.result_sources(written.as_deref());
        let has_from = written.is_some();
        let written = written.as_deref().unwrap_or_default();
        let used: Vec<(usize, &BorrowEntry)> = borrows
            .iter()
            .filter_map(|b| Some((self.stand_in_param(b.target)?, b)))
            .filter(|&(i, _)| self.registry.output_can_borrow_from(ty, &sig.params[i].1))
            .collect();
        let missing = |&&(i, b): &&(usize, &BorrowEntry)| {
            !allowed.iter().any(|f| f.covers(i, &b.fields))
        };
        // Name the whole parameter, or the exact field if other fields of it are listed already.
        let label = |&(i, b): &(usize, &BorrowEntry)| {
            let listed = written.iter().any(|f| f.param == i);
            sig.source_name(i, if listed { &b.fields } else { &[] })
        };
        if self.in_closure()
            && let Some((param, _)) = used.iter().find(missing)
        {
            self.closure_gives_other(*param, span);
            return;
        }
        let Some(bad) = used.iter().find(missing).map(label) else {
            let what = if is_error { Gives::Error } else { Gives::Result };
            self.check_not_taken(what, borrows, span);
            return;
        };
        let mut sources: Vec<String> = Vec::new();
        // Leave out what nothing can borrow from, such as an `[int]` that the function owns.
        for f in written.iter().filter(|f| sig.params[f.param].1.may_hold_borrow()) {
            sources.push(sig.source_name(f.param, &f.fields));
        }
        if !has_from {
            for &(i, _) in &used {
                sources.push(sig.source_name(i, &[]));
            }
        }
        sources.extend(used.iter().filter(missing).map(label));
        let mut seen = HashSet::new();
        sources.retain(|source| seen.insert(source.clone()));
        let result_span = if is_error { sig.places.error } else { sig.places.result };
        let found = Diagnostic::error(format!("{} can {verb} a borrow from `{bad}`", self.this_function()), span)
            .with_code("missing-result-from")
            .with_primary_label(format!("borrows from `{bad}`"))
            .with_help(format!("update the signature to `{before} {ty} from {}`", sources.join(", ")));
        self.report(match has_from {
            true => found.with_label(result_span, format!("signature does not list `{bad}`")),
            false => found
                .with_label(result_span, "method results default to borrowing from `self`")
                .with_note("a method's result borrows from `self` unless `from` lists other parameters"),
        });
    }

    pub(super) fn is_var_live_after_current(&self, id: VarId) -> bool {
        id == self.caller_var || self.next_read(id).is_some()
    }

    /// True if nothing uses the variable `id` after `span`, where it is read now, and nothing points into it.
    pub(super) fn is_last_used_at(&self, id: VarId, span: Span) -> bool {
        let skip: Vec<Span> = self.skip_spans.iter().copied().chain([span]).collect();
        self.next_read_after(id, &skip).is_none() && self.find_active_lock(id, &[], true, false).is_none()
    }

    fn uses(&self) -> &Uses<'a> {
        self.uses.get_or_init(|| self.body.map(Uses::of).unwrap_or_default())
    }

    /// Where the value that the variable `id` has now is read next.
    fn next_read(&self, id: VarId) -> Option<NextRead> {
        self.next_read_after(id, &self.skip_spans)
    }

    /// The same, where the parts in `skip` are over already or on another branch.
    fn next_read_after(&self, id: VarId, skip: &[Span]) -> Option<NextRead> {
        let var = &self.vars[id];
        let name = var.name.as_str();
        let decl_depth = var.declared_depth;
        let uses = self.uses();
        let search = Search::new(uses, name, skip);

        // Where the value goes if it can't get to the end of a block. The rest of the loop is left out then.
        let mut jump = None;
        let mut in_loop = self.remaining_scopes.len();
        for (i, scope) in self.remaining_scopes.iter().enumerate().rev() {
            if scope.block_depth < decl_depth {
                break;
            }
            if jump.is_some() && scope.loop_depth.is_none() {
                continue;
            }
            // A `return` in a closure goes past the loops in there.
            if jump == Some(Jump::Return) && !scope.is_closure {
                continue;
            }
            // An inner variable can have the same name. These statements then mean that one, and all that
            // counts here is whether they get to the end of the block.
            let is_same = |scope: &RemainingScope| self.lookup_var_at(name, scope.block_depth) == Some(id);
            let next = if is_same(scope) { search.next_use(scope.remaining) } else { NextUse::None };
            let gone = match next {
                NextUse::Read(span) => return Some(NextRead { span, next_round: false }),
                NextUse::Gone(at) => Some(at),
                NextUse::Hidden(_) | NextUse::None => uses.end(scope.remaining),
            };
            if let Some(at) = gone {
                let inner = self.remaining_scopes[i + 1..in_loop].iter().map(|inner| (inner.remaining, is_same(inner)));
                let passed = inner.chain([(&scope.remaining[..=at], is_same(scope))]);
                jump = passed.map(|(stmts, is_same)| search.jump(stmts, is_same)).max();
                if jump == Some(Jump::Return) && !self.remaining_scopes[..=i].iter().any(|around| around.is_closure) {
                    return None;
                }
                continue;
            }
            let Some(loop_d) = scope.loop_depth else {
                continue;
            };
            in_loop = i;
            if jump.take() != Some(Jump::Break) && decl_depth < loop_d {
                // In the next round, nothing is over.
                let search = Search { skip: &[], ..search };
                let in_cond = scope.loop_cond.and_then(|cond| search.in_expr(cond));
                let found = in_cond.or_else(|| search.in_stmts(scope.loop_stmts?));
                if let Some(span) = found {
                    return Some(NextRead { span, next_round: true });
                }
            }
        }
        None
    }

    /// The next place that uses the pointers in `holder`, and the variable it uses for that. It can be
    /// another one that leads to `holder`, but not `target`: that is what can't be used now.
    fn next_read_through(&self, holder: VarId, target: VarId) -> Option<(VarId, NextRead)> {
        let leads_there = |id: &VarId| {
            let (mut seen, mut waiting) = (HashSet::from([*id]), vec![*id]);
            while let Some(at) = waiting.pop() {
                if at == holder {
                    return true;
                }
                let leads_on = |b: &&BorrowEntry| !b.from_mut_reborrow && b.target < self.vars.len();
                let next = self.vars[at].holds_borrows.iter().filter(leads_on).map(|b| b.target);
                waiting.extend(next.filter(|target| seen.insert(*target)));
            }
            false
        };
        let others = (0..self.vars.len()).filter(|id| *id != holder).filter(leads_there);
        std::iter::once(holder)
            .chain(others)
            .filter(|&id| id != target && !self.vars[id].shadowed)
            .find_map(|id| Some((id, self.next_read(id)?)))
    }

    /// Checks whether `(target, fields)` currently has any overlapping active borrow lock.
    pub(super) fn find_active_lock(
        &self,
        target: VarId,
        fields: &[String],
        need_mut: bool,
        ignore_mut_reborrow: bool,
    ) -> Option<ActiveLock> {
        for lock in &self.scoped_locks {
            let entry = &lock.entry;
            if ignore_mut_reborrow && entry.from_mut_reborrow {
                continue;
            }
            if entry.hits(target, fields) && (need_mut || entry.mutable) && !self.has_ended(lock) {
                return Some(ActiveLock { entry: entry.clone(), in_call: lock.in_call, holder: None });
            }
        }
        let locks = |b: &&BorrowEntry| {
            !(ignore_mut_reborrow && b.from_mut_reborrow) && b.hits(target, fields) && (need_mut || b.mutable)
        };
        let of_temp = self.open_temps.iter().find_map(|t| t.value.borrows.iter().find(locks));
        let (holder, entry) = match of_temp {
            Some(entry) => (None, entry),
            None => self.live_holder(&[], locks).map(|(id, entry)| (Some(id), entry))?,
        };
        Some(ActiveLock { entry: entry.clone(), in_call: false, holder })
    }

    /// Verifies `(target, fields)` can be read, mutated, reassigned, or moved right now.
    pub(super) fn check_not_locked_path(
        &mut self,
        target: VarId,
        fields: &[String],
        need_mut: bool,
        ignore_mut_reborrow: bool,
        action: &str,
        span: Span,
    ) -> bool {
        let Some(lock) = self.find_active_lock(target, fields, need_mut, ignore_mut_reborrow) else {
            return true;
        };
        let name = &self.vars[target].name;
        let label = place_name(name, fields);
        // One error for each place. In a loop, others can be reported between two passes.
        let dup = self.diagnostics.iter().any(|d| {
            d.code == Some("borrow-conflict")
                && [&label, name].iter().any(|place| d.message.contains(&format!("`{place}`")))
                && d.span.start >= span.start
                && d.span.end <= span.end
        });
        if !dup {
            let for_caller = self.vars[self.caller_var].holds_borrows.iter().any(|b| {
                !(ignore_mut_reborrow && b.from_mut_reborrow) && b.hits(target, fields) && (need_mut || b.mutable)
            });
            let found = self.borrow_conflict(target, &label, &lock, for_caller, action, span);
            self.report(found);
        }
        false
    }

    /// The error for doing `action` with `label`, a place in `target`, while `lock` is there.
    fn borrow_conflict(
        &self,
        target: VarId,
        label: &str,
        lock: &ActiveLock,
        for_caller: bool,
        action: &str,
        span: Span,
    ) -> Diagnostic {
        let start = lock.entry.span;
        let elsewhere = if start == span { Span::default() } else { start };
        if lock.in_call && matches!(action, "borrow" | "mutably borrow") {
            let message =
                format!("cannot borrow `{label}` more than once in the same call when one borrow is `&mut`");
            let found = Diagnostic::error(message, span).with_code("borrow-conflict");
            let found = found.with_primary_label("second borrow here").with_label(elsewhere, "first borrow here");
            return match self.other_from(target, label, &lock.entry) {
                Some((note, help)) => found.with_note(note).with_help(help),
                None => found,
            };
        }
        let (kind, starts) = match lock.entry.mutable {
            true => ("mutably ", "mutable borrow starts here"),
            false => ("", "borrow starts here"),
        };
        let (done, before) = action_words(action, label);
        let found = Diagnostic::error(format!("cannot {action} `{label}` while it is {kind}borrowed"), span)
            .with_code("borrow-conflict")
            .with_primary_label(done)
            .with_label(elsewhere, starts);
        if for_caller {
            return found.with_note(format!(
                "a borrow of `{label}` was stored through a `&mut` parameter and stays active for the caller"
            ));
        }
        if let Some(note) = self.closing_holder(&lock.entry, label) {
            return found.with_note(note);
        }
        let call = lock.entry.assumed.filter(|call| *call != Span::default() && *call != span);
        let found = found.with_label(call.unwrap_or_default(), "this call could have kept a `&` to it");
        let (found, other) = match self.other_from(target, label, &lock.entry) {
            Some((note, help)) => (found.with_note(note), Some(help)),
            None => (found, None),
        };
        let Some((id, next)) = lock.holder.and_then(|holder| self.next_read_through(holder, target)) else {
            return found.with_some_help(other);
        };
        let is_new = next.span != span && next.span != start;
        let found = if is_new { found.with_label(next.span, STILL_USED) } else { found };
        if next.next_round {
            return found.with_some_help(other);
        }
        let var = &self.vars[id];
        let found = match needs_more_room(action) {
            true => found.with_note(format!("`{label}` can get another place in memory then, and `{}` would point at the old one", var.name)),
            false => found,
        };
        let value = self.first_values.get(&var.decl_span).filter(|value| value.span == start);
        let copied = value.and_then(|value| match &value.kind {
            ExprKind::Unary { op: UnaryOp::Ref, expr } if matches!(expr.kind, ExprKind::Index { .. }) => {
                let copies = matches!(&var.ty, Type::Ref { inner, .. } if self.registry.is_auto_copy(inner));
                expr.short_text().filter(|_| copies)
            }
            _ => None,
        });
        let copied = copied.map(|item| format!(", or copy the element with `let {} = {item}`", var.name));
        let copied = copied.or_else(|| call.map(|_| format!(", or keep copies in `{}` instead of pointers", var.name)));
        let or = copied.or(other.map(|other| format!(", or {other}"))).unwrap_or_default();
        found.with_help(format!("finish using `{}` before {before}{or}", var.name))
    }

    /// The function that gave the borrow `entry` could say that it comes from somewhere else than `label`, a place in `target`.
    /// This is a note and a help about that. In `read(&mut out, line).trim()`, it is `read`, although the borrow is one of
    /// the whole expression.
    fn other_from(&self, target: VarId, label: &str, entry: &BorrowEntry) -> Option<(String, String)> {
        let is_inside = |call: &Span| entry.span.start <= call.start && call.end <= entry.span.end;
        let mut calls: Vec<_> = self.choices.iter().filter(|(call, _)| is_inside(call)).collect();
        // The largest one first.
        calls.sort_by_key(|(call, _)| (call.start, std::cmp::Reverse(call.end)));
        calls.into_iter().find_map(|(_, Choices { name, ty, from })| {
            let hits = |borrows: &[BorrowEntry]| borrows.iter().any(|b| b.hits(target, &entry.fields));
            let (into, apart): (Vec<_>, Vec<_>) = from.iter().partition(|(_, borrows)| hits(borrows));
            if into.is_empty() || apart.is_empty() {
                return None;
            }
            let from = apart.iter().map(|(name, _)| &name[..]).collect::<Vec<_>>().join(", ");
            let note = format!("without a `from`, the result of `{name}` can point into `{label}`");
            Some((note, format!("write `-> {ty} from {from}` if the result of `{name}` only comes from there")))
        })
    }

    pub(super) fn check_not_locked(&mut self, target: VarId, need_mut: bool, action: &str, span: Span) -> bool {
        self.check_not_locked_path(target, &[], need_mut, false, action, span)
    }

    pub(super) fn check_place_not_locked(
        &mut self,
        place: &PlaceInfo,
        need_mut: bool,
        action: &str,
        span: Span,
    ) -> bool {
        self.note_place(place, need_mut, span);
        if need_mut {
            let changes = place.unions.iter().flat_map(|unions| &unions.ways);
            let changes = changes.map(|(name, path)| UnionChange { union: name.clone(), path: path.clone(), span });
            self.findings.union_changes.extend(changes);
        }
        if let Some(r) = place.root {
            self.check_not_locked_path(r, &place.fields, need_mut, false, action, span)
        } else {
            true
        }
    }

    /// The pointer variable `id` changes now, or can change. In `r[f(...)]`, that can't happen in `f(...)`.
    pub(super) fn check_not_pinned(&mut self, id: VarId, span: Span) {
        if self.pinned.contains(&id) {
            let name = &self.vars[id].name;
            let message = format!("cannot modify `{name}` while this statement still uses what it points to");
            self.report(Diagnostic::error(message, span).with_code("pinned-pointer"));
        }
    }

    /// The data at `place` changes now. The code at `during` ran after the last check, and it could read
    /// that data, so it could also store a pointer to it: `xs = read(&mut keeper, &xs[0])`. `moving` are
    /// the values that go there.
    pub(super) fn check_still_free(
        &mut self,
        place: &PlaceInfo,
        moving: &[&[BorrowEntry]],
        ignore_mut_reborrow: bool,
        during: Span,
    ) {
        let data = self.derive_place_borrows(place, true, false, false, during);
        self.check_no_new_pointer(place.root, &data, moving, ignore_mut_reborrow, during);
    }

    /// The arguments after number `i` could read what C can change through it, see `hold_address`. When C runs, none of
    /// them may still point there, and nothing else that the program uses later.
    pub(super) fn check_address_alone(&mut self, i: usize, infos: &[ExprInfo], spans: &[Span], during: Span) {
        let data = &infos[i].borrowed_vars;
        for (later, span) in infos.iter().zip(spans).skip(i + 1) {
            let is_there = |b: &&BorrowEntry| b.mutable && later.borrowed_vars.iter().any(|other| other.hits(b.target, &b.fields));
            if let Some(entry) = data.iter().find(is_there) {
                let label = place_name(&self.vars[entry.target].name, &entry.fields);
                let lock = ActiveLock { entry: entry.clone(), in_call: true, holder: None };
                let found = self.borrow_conflict(entry.target, &label, &lock, false, "borrow", *span);
                self.report(found);
                return;
            }
        }
        let moving: Vec<&[BorrowEntry]> = infos.iter().map(|arg| &arg.borrowed_vars[..]).collect();
        self.check_no_new_pointer(None, data, &moving, false, during);
    }

    /// The same for the data that `data` points at, which was reached from the variable `root`. As in the
    /// next statement, a lock on `root` is what matters. Without a variable, `data` is all there is.
    pub(super) fn check_no_new_pointer(
        &mut self,
        root: Option<VarId>,
        data: &[BorrowEntry],
        moving: &[&[BorrowEntry]],
        ignore_mut_reborrow: bool,
        during: Span,
    ) {
        if data.is_empty() {
            return;
        }
        let is_new = |b: &BorrowEntry| {
            let made_there = during.start <= b.span.start && b.span.end <= during.end;
            made_there && !(ignore_mut_reborrow && b.from_mut_reborrow)
        };
        // What is behind a pointer in the data doesn't change with it.
        let is_in = |b: &BorrowEntry, d: &BorrowEntry| {
            b.hits(d.target, &d.fields) && (root == Some(d.target) || hops(&b.fields) <= hops(&d.fields))
        };
        let changes = |d: &&BorrowEntry| d.mutable && root.is_none_or(|root| root == d.target);
        let points_there = |b: &&BorrowEntry| is_new(b) && data.iter().filter(changes).any(|d| is_in(b, d));
        let closes_later = self.open_temps.iter().find_map(|t| t.value.borrows.iter().find(points_there));
        if let Some(entry) = closes_later {
            let name = &self.vars[entry.target].name;
            let message = format!("cannot modify `{name}` while a temporary value in this statement still borrows it");
            let found = Diagnostic::error(message, entry.span)
                .with_code("closing-order")
                .with_note(format!("the temporary closes at the end of this statement and still points to `{name}`"))
                .with_help(format!("bind the value with `let` first, then modify `{name}` in the next statement"));
            self.report(found);
            return;
        }
        let Some((id, entry)) = self.live_holder(moving, points_there) else {
            return;
        };
        let name = &self.vars[entry.target].name;
        let message = match self.vars[id].declared_depth {
            0 => format!("cannot modify `{name}` after giving a borrow of it to the caller in the same statement"),
            _ => {
                let holder = &self.vars[id].name;
                format!("cannot modify `{name}` while `{holder}` keeps a borrow of it from the same statement")
            }
        };
        self.report(Diagnostic::error(message, entry.span).with_code("new-pointer"));
    }

    /// The borrow of `path` inside the data at `b`.
    ///
    /// What a variable may hold is one list for all its pointers. So `b` can be an entry that isn't
    /// for this pointer, and then its data has no such fields. The path stops there, which locks all
    /// of that data. Otherwise a loop could make the path longer in every round.
    pub(super) fn sub_borrow(
        &self,
        b: &BorrowEntry,
        path: &[String],
        deep: bool,
        flat: bool,
        mutable: bool,
        span: Span,
    ) -> BorrowEntry {
        if b.deep || path.is_empty() {
            return b.sub(path, deep, flat, mutable, span);
        }
        let known = self
            .vars
            .get(b.target)
            .map_or(0, |v| self.registry.known_steps(&v.ty, &b.fields, path));
        b.sub(&path[..known], deep || known < path.len(), flat, mutable, span)
    }

    /// Computes all borrow entries for a new pointer/view/lock targeting `place`.
    pub(super) fn derive_place_borrows(
        &self,
        place: &PlaceInfo,
        mutable: bool,
        flat: bool,
        extra_deep: bool,
        span: Span,
    ) -> Vec<BorrowEntry> {
        let mut out = Vec::new();
        let deep = place.deep || extra_deep;
        if !place.through_ref {
            if let Some(r) = place.root {
                push_borrow_unique(
                    &mut out,
                    BorrowEntry {
                        target: r,
                        fields: place.fields.clone(),
                        deep,
                        flat,
                        from_mut_reborrow: false,
                        through: false,
                        several: false,
                        came_in: None,
                        in_new: 0,
                        new_value: None,
                        held_in: None,
                        only_mut: false,
                        assumed: None,
                        mutable,
                        span,
                    },
                );
            }
        } else if place.deref_of_mut_var {
            if let Some(r) = place.root {
                push_borrow_unique(
                    &mut out,
                    BorrowEntry {
                        target: r,
                        fields: place.fields.clone(),
                        deep,
                        flat,
                        from_mut_reborrow: true,
                        through: false,
                        several: false,
                        came_in: None,
                        in_new: 0,
                        new_value: None,
                        held_in: None,
                        only_mut: false,
                        assumed: None,
                        mutable,
                        span,
                    },
                );
            }
            for b in &place.ref_targets {
                push_borrow_unique(&mut out, self.sub_borrow(b, &place.fields, deep, flat, mutable, span));
            }
        } else if place.deref_of_imm_var {
            for b in &place.ref_targets {
                push_borrow_unique(&mut out, self.sub_borrow(b, &place.fields, deep, flat, false, span));
            }
        } else {
            if let Some(r) = place.root {
                push_borrow_unique(
                    &mut out,
                    BorrowEntry {
                        target: r,
                        fields: place.fields.clone(),
                        deep: true,
                        flat,
                        from_mut_reborrow: false,
                        through: true,
                        several: false,
                        came_in: None,
                        in_new: 0,
                        new_value: None,
                        held_in: None,
                        only_mut: false,
                        assumed: None,
                        mutable,
                        span,
                    },
                );
            }
            let (path, deep) = place.after_pointer();
            for b in &place.ref_targets {
                push_borrow_unique(
                    &mut out,
                    self.sub_borrow(b, path, deep || extra_deep, flat, mutable && b.mutable, span),
                );
            }
        }
        for b in &place.passed {
            let mutable = mutable && b.mutable;
            push_borrow_unique(&mut out, BorrowEntry { mutable, span, ..b.clone() });
        }
        out
    }

    /// Collects borrows stored INSIDE the data referenced by `targets` (`Place.content` in Lean).
    /// `inside` is the place read through those pointers, so a parameter's data keeps its path.
    /// `pointer_depth` says how long the data lives that the pointers lead to. `follows` is true if a pointer that is
    /// kept at `inside` is followed now: then the fields behind it have a path too.
    /// Returns `(content_borrows, max_value_depth, min_write_depth)`.
    pub(super) fn collect_content_borrows(
        &self,
        targets: &[BorrowEntry],
        inside: Option<&PlaceInfo>,
        pointer_depth: usize,
        follows: bool,
    ) -> (Vec<BorrowEntry>, usize, usize) {
        let mut out = Vec::new();
        let mut max_depth = 0usize;
        let mut min_write_depth = usize::MAX;
        for b in targets {
            let Some(j) = self.vars.get(b.target) else {
                continue;
            };
            if b.in_new > 0 {
                // What is read is in a new value, and it leads to `b` itself.
                let depth = match b.points_at_target() {
                    _ if b.in_new > 1 => pointer_depth,
                    true => self.depth_of_target(b),
                    false => j.value_depth,
                };
                max_depth = max_depth.max(depth);
                min_write_depth = min_write_depth.min(self.depth_of_target(b));
                push_borrow_unique(&mut out, BorrowEntry { in_new: b.in_new - 1, ..b.clone() });
            }
            if b.from_mut_reborrow || b.flat {
                continue;
            }
            max_depth = max_depth.max(j.value_depth);
            min_write_depth = min_write_depth.min(j.write_depth);
            let part = inside.map(|p| {
                let (path, deep) = p.after_pointer();
                self.sub_borrow(b, path, deep, false, b.mutable, b.span)
            });
            let part = part.as_ref().unwrap_or(b);
            let mut content = self.content_of(part);
            // The first is the pointer that the caller put there. The path to it is known, unless `b` only says that
            // it leads somewhere into that data, such as the result of a call, or the path is cut off.
            let is_known = !b.deep && !b.several && hops(&part.fields) < MAX_HOPS;
            if follows
                && is_known
                && self.stand_in_param(b.target).is_some()
                && let Some(from_caller) = content.first_mut()
            {
                from_caller.deep = false;
            }
            for e in content {
                push_borrow_unique(&mut out, e);
            }
        }
        (out, max_depth, min_write_depth)
    }

    /// Where the pointers stored in the data at `b` may point.
    pub(super) fn content_of(&self, b: &BorrowEntry) -> Vec<BorrowEntry> {
        // Next to a lock, there is always a borrow of the data that the lock is about.
        if b.is_way_to_other_data() || b.flat {
            return Vec::new();
        }
        if let Some(param) = self.stand_in_param(b.target) {
            let Some(from_caller) = self.stand_in_content(param, b) else {
                return Vec::new();
            };
            let mut out = vec![from_caller];
            let holders = self.types_at_borrow(b);
            let stored = self.vars[b.target].stored.places.iter().filter(|(at, _)| paths_overlap(at, &b.fields));
            for entry in stored.flat_map(|(_, entries)| entries) {
                if let Some(kept) = self.borrow_or_lock_in(&holders, entry) {
                    push_borrow_unique(&mut out, kept);
                }
            }
            return out;
        }
        let var = &self.vars[b.target];
        debug_assert!(self.lacks_view(&var.ty, &var.holds_borrows).is_none(), "a `&` in `{}` without its own lock: {var:?}", var.name);
        let is_there = |e: &&BorrowEntry| paths_overlap(e.path_in(&var.ty), b.path_in_target());
        // Nothing can be changed through a `&`, whatever pointers are kept behind it.
        let held = var.holds_borrows.iter().filter(is_there);
        let seen = held.map(|e| BorrowEntry { held_in: None, mutable: e.mutable && b.mutable, ..e.kept() });
        seen.collect()
    }

    /// The caller's data one pointer further in than `b`, or `None` if `b` holds no pointers.
    pub(super) fn stand_in_content(&self, param: usize, b: &BorrowEntry) -> Option<BorrowEntry> {
        // `came_in` is about the pointer to `b`, and not about the ones kept there.
        let mut further = BorrowEntry { deep: true, came_in: None, held_in: None, ..b.clone() };
        // The same path again: it stands for that pointer too, and can change whatever `b` can.
        if hops(&b.fields) >= MAX_HOPS {
            return Some(further);
        }
        let holders = self.registry.types_at(self.param_ty(param), &b.fields);
        let mut held = holders.iter().flat_map(|t| self.registry.direct_pointees(t));
        let (first_mutable, _) = held.next()?;
        further.mutable = b.mutable && (first_mutable || held.any(|(mutable, _)| mutable));
        further.fields.push(HOP.to_string());
        Some(further)
    }

    /// True if the pointers that lead to `place` say what the data there borrows. A pointer that lives only
    /// as long as this statement says so if it leads to a new value.
    pub(super) fn knows_inside(&self, place: &PlaceInfo) -> bool {
        place.place_depth <= self.block_depth || place.ref_targets.iter().any(BorrowEntry::leads_to_new)
    }

    /// Computes the value-content lifetime depth stored inside `place` (for non-flat `&place`).
    pub(super) fn place_content_depth(&self, place: &PlaceInfo, info: &ExprInfo) -> usize {
        if !place.through_ref || !self.knows_inside(place) {
            info.value_depth
        } else {
            let (_, d, _) =
                self.collect_content_borrows(&place.ref_targets, Some(place), place.place_depth, false);
            d
        }
    }

    /// Converts a place `ExprInfo` into its value borrows/depths when read as a value (`as_place == false`).
    pub(super) fn materialize_place_value(&self, info: &mut ExprInfo) {
        let Some(place) = &info.place else {
            return;
        };
        if info.ty.is_error() || !self.registry.contains_borrow(&info.ty) {
            info.value_depth = 0;
            info.write_depth = usize::MAX;
            info.borrowed_vars.clear();
            return;
        }
        if !place.through_ref {
            return;
        }
        if !self.knows_inside(place) {
            return;
        }
        let (content, depth, wdepth) =
            self.collect_content_borrows(&place.ref_targets, Some(place), place.place_depth, false);
        info.borrowed_vars = content;
        info.value_depth = depth;
        info.write_depth = if place.ref_targets.is_empty() {
            place.write_depth
        } else {
            wdepth
        };
    }

    pub(super) fn check_var_available(&mut self, id: VarId, span: Span) -> bool {
        let var = &self.vars[id];
        if var.move_state == MoveState::Available {
            return true;
        }
        let name = var.name.clone();
        let found = self.moved_value(&name, &var.ty, var.move_state, span);
        self.report_moved(&name, found);
        false
    }

    /// Reports that `name` moved away, but only once for each place. In a loop, one round can know that it did, and the
    /// next one only that it may have.
    pub(super) fn report_moved(&mut self, name: &str, found: Diagnostic) {
        let ways = [format!("`{name}` was already moved"), format!("`{name}` may have already been moved")];
        if !ways.iter().any(|way| *way != found.message && self.same_error(way, found.span).is_some()) {
            self.report(found);
        }
    }

    /// The error for using `name`, of the type `ty`, after it moved away.
    fn moved_value(&self, name: &str, ty: &Type, state: MoveState, span: Span) -> Diagnostic {
        let copy = match self.registry.can_explicit_copy(ty) {
            true => format!(", or copy it with `{name}.copy()`"),
            false => " instead".to_string(),
        };
        let (found, used, moved, moved_at) = match state {
            MoveState::ConditionallyMoved(at) => {
                let found = Diagnostic::error(format!("`{name}` may have already been moved"), span)
                    .with_code("use-after-conditional-move");
                (found, "used here", "may be moved here", at)
            }
            MoveState::Moved(at) => {
                let found = Diagnostic::error(format!("`{name}` was already moved"), span)
                    .with_code("use-after-move");
                (found, "used here after move", "moved here", at)
            }
            MoveState::Available => unreachable!("only used for values that moved"),
        };
        let found = match moved_at == span {
            true => found.with_primary_label("moved in a previous loop iteration"),
            false => found.with_primary_label(used).with_label(moved_at, moved),
        };
        if self.registry.result_of_task(ty).is_some() {
            return found.with_help("a task gives its result once: keep it in a variable");
        }
        if let Some(help) = self.help_after_closure(name, ty, moved_at, span) {
            return found.with_help(help);
        }
        let found = found.with_note(format!("each `{ty}` has one owner at a time, and since then that isn't `{name}` any more"));
        // The whole name moved there, and not something that has it.
        let is_name = !moved_at.is_hidden() && moved_at.end - moved_at.start == name.len();
        if let Some(new) = self.changing_owner(moved_at).filter(|_| is_name) {
            let make = self.and_let_mut(name);
            // A loop over an iterator changes it, and nobody wrote the variable that has it then.
            let itself = match new == generics::ITERATOR {
                true => format!("this loop changes `{name}`. To go on with `{name}` after it, write `&mut {name}` there{make}"),
                false => format!("to change `{name}` itself through `{new}`, write `&mut {name}` there{make}"),
            };
            return found.with_help(match self.registry.can_explicit_copy(ty) {
                true => format!("{itself}. To change only a copy, write `{name}.copy()` there"),
                false => itself,
            });
        }
        if is_name && self.registry.can_explicit_copy(ty) {
            let help = format!("write `&{name}` there if it only has to be read, or give a copy away");
            return found.with_help(help).with_change(Span::new(moved_at.end, moved_at.end), ".copy()");
        }
        found.with_help(format!("borrow it with `&{name}`{copy}"))
    }

    /// The variable made from the value at `moved_at`, if it changes: it has its `mut`, or an error says that the `mut` is
    /// missing. It can stand for a copy, or for the value itself.
    fn changing_owner(&self, moved_at: Span) -> Option<&str> {
        let (place, _) = self.first_values.iter().find(|(_, value)| value.span == moved_at)?;
        let needs_mut = |d: &Diagnostic| d.labels.iter().any(|label| label.span == *place && label.message == NEEDS_MUT);
        let owner = self.vars.iter().find(|var| var.decl_span == *place)?;
        (owner.is_mut || self.diagnostics.iter().any(needs_mut)).then_some(owner.name.as_str())
    }

    /// What `&mut name` needs as well, if the variable at its start was made without `mut`.
    fn and_let_mut(&self, name: &str) -> String {
        let root = name.split('.').next().and_then(|root| self.lookup_var(root)).map(|id| &self.vars[id]);
        match root.filter(|root| !root.is_mut && !matches!(root.ty, Type::Ref { .. })) {
            Some(root) => format!(", and make `{}` with `let mut`", root.name),
            None => String::new(),
        }
    }

    /// What to write for a variable made at `decl_span` without its `mut`, if a `ty` moved into it and is used again. Then a copy
    /// can be meant, or the value itself.
    pub(super) fn copy_or_itself(&self, new: &str, ty: &Type, decl_span: Span) -> Option<String> {
        let value = self.first_values.get(&decl_span)?;
        let name = value.text_before_dot()?;
        let is_moved = |d: &Diagnostic| {
            matches!(d.code, Some("use-after-move" | "use-after-conditional-move")) && d.labels.iter().any(|label| label.span == value.span)
        };
        if !self.diagnostics.iter().any(is_moved) || !self.registry.can_explicit_copy(ty) {
            return None;
        }
        let make = self.and_let_mut(&name);
        Some(format!(
            "to change `{name}` itself through `{new}`, write `&mut {name}` there{make}. To change only a copy, write `let mut` and `{name}.copy()`"
        ))
    }

    /// What helps if a closure took `name` at `moved_at`, and it is used at `span` after that. This is outside of the
    /// closure, or in it if an earlier round of a loop made the closure too.
    fn help_after_closure(&self, name: &str, ty: &Type, moved_at: Span, span: Span) -> Option<String> {
        let is_in = |closure: &Span, at: Span| closure.start <= at.shown().start && at.shown().end <= closure.end;
        let in_loop = self.closures.iter().any(|around| around.gone.contains(&moved_at));
        let mut closures = self.findings.taken.keys();
        if !closures.any(|closure| is_in(closure, moved_at) && (in_loop || !is_in(closure, span))) {
            return None;
        }
        Some(if self.has_handles(ty) {
            format!("give the closure a handle of its own, made before it: `let own = {name}.share()`")
        } else if self.registry.can_explicit_copy(ty) {
            format!("give the closure a copy, made before it: `let own = {name}.copy()`")
        } else if in_loop {
            "an earlier round moved it into its closure: make a new one in each round, or share one with `sync.shared`".to_string()
        } else {
            "the closure owns it now: use it in there, or give it back as the result".to_string()
        })
    }

    /// Where the values moved away that are gone now, of the variables before `end`.
    pub(super) fn moved_places(&self, end: VarId) -> Vec<Span> {
        let states = self.vars[..end].iter().flat_map(|var| var.moved_parts.iter().map(|part| part.state).chain([var.move_state]));
        let places = states.filter_map(|state| match state {
            MoveState::Moved(at) | MoveState::ConditionallyMoved(at) => Some(at),
            MoveState::Available => None,
        });
        places.collect()
    }

    /// The type of the field at `path` in the variable `root`.
    fn type_of_part(&self, root: VarId, path: &[String]) -> Type {
        path.iter().fold(self.vars[root].ty.clone(), |ty, step| {
            let Type::Struct(name) = &ty else {
                return Type::Error;
            };
            let field = self.registry.structs[name].fields.iter().find(|(field, ..)| field == step);
            field.map_or(Type::Error, |(_, ty, _)| ty.clone())
        })
    }

    /// Checks that nothing in the place `info` was moved out of its variable.
    pub(super) fn check_parts_available(&mut self, info: &ExprInfo, span: Span) {
        let Some(PlaceInfo { root: Some(root), kind: PlaceKind::DirectVar | PlaceKind::ThroughField, fields, .. }) =
            &info.place
        else {
            return;
        };
        let var = &self.vars[*root];
        // If all of it was moved, that is reported already.
        let Some(part) = var.moved_part(fields).filter(|_| var.move_state == MoveState::Available) else {
            return;
        };
        let (whole, moved) = (place_name(&var.name, fields), place_name(&var.name, &part.path));
        let ty = self.type_of_part(*root, &part.path);
        if fields.starts_with(&part.path) {
            let found = self.moved_value(&moved, &ty, part.state, span);
            self.report_moved(&moved, found);
            return;
        }
        let (moved_at, was, label) = match part.state {
            MoveState::ConditionallyMoved(at) => (at, "may have been", "may be moved here"),
            MoveState::Moved(at) => (at, "was", "moved here"),
            MoveState::Available => return,
        };
        let copy = match self.registry.can_explicit_copy(&ty) {
            true => ", or copy it with `.copy()` instead",
            false => " instead",
        };
        let found = Diagnostic::error(format!("cannot use `{whole}` because `{moved}` {was} moved out of it"), span)
            .with_code("use-partially-moved")
            .with_primary_label("used here")
            .with_label(moved_at, format!("`{moved}` {label}"));
        let help = self.help_after_closure(&moved, &ty, moved_at, span);
        let found = found.with_help(help.unwrap_or_else(|| format!("borrow `{moved}` with `&`{copy}")));
        self.report(found);
    }

    /// Checks that a value can be stored at `path` in the variable `root`. The value there may be gone, but
    /// not the one around it.
    pub(super) fn check_place_is_there(&mut self, root: VarId, path: &[String], span: Span) -> bool {
        let var = &self.vars[root];
        let gone = |part: &&MovedPart| part.path.len() < path.len() && path.starts_with(&part.path);
        let (around, state) = match var.move_state {
            MoveState::Available => match var.moved_parts.iter().find(gone) {
                Some(part) => (part.path.as_slice(), part.state),
                None => return true,
            },
            state => (&[][..], state),
        };
        let (moved_at, was, label) = match state {
            MoveState::ConditionallyMoved(at) => (at, "may have been", "may be moved here"),
            MoveState::Moved(at) => (at, "was", "moved here"),
            MoveState::Available => return true,
        };
        let (around, target) = (place_name(&var.name, around), place_name(&var.name, path));
        let found = Diagnostic::error(format!("cannot assign to `{target}` because `{around}` {was} moved"), span)
            .with_code("assign-in-moved")
            .with_primary_label("assigned here")
            .with_label(moved_at, label)
            .with_help(format!("assign a new value to `{around}` first"));
        self.report(found);
        false
    }

    /// `path` in the variable `root` moves away.
    fn move_part(&mut self, root: VarId, path: &[String], span: Span) {
        let var = &mut self.vars[root];
        var.moved_parts.retain(|part| !part.path.starts_with(path));
        var.moved_parts.push(MovedPart { path: path.to_vec(), state: MoveState::Moved(span) });
        self.settle_closing(root);
    }

    /// `path` in the variable `root` has a new value.
    pub(super) fn bring_back(&mut self, root: VarId, path: &[String]) {
        let var = &mut self.vars[root];
        if path.is_empty() {
            var.move_state = MoveState::Available;
        }
        if !var.moved_parts.is_empty() {
            var.moved_parts.retain(|part| !part.path.starts_with(path));
            self.settle_closing(root);
        }
    }

    /// Works out again what the variable `root` does when it closes, after a part of it moved or came back.
    fn settle_closing(&mut self, root: VarId) {
        let var = &self.vars[root];
        let left = self.registry.parts_without(&var.ty, &var.gone_paths());
        let closing = left.iter().map(|ty| self.registry.closing_of(ty)).max();
        self.vars[root].closing = closing.unwrap_or(Closing::Nothing);
    }

    /// Moves a value if its type is not auto-copy and it is a place expression.
    pub(super) fn consume_value(&mut self, info: &ExprInfo, span: Span) {
        if let Some(id) = info.temp {
            self.open_temps.retain(|t| t.id != id);
        }
        if info.ty.is_error() || self.registry.is_auto_copy(&info.ty) {
            return;
        }
        let Some(place) = &info.place else {
            return;
        };
        if matches!(place.kind, PlaceKind::DirectVar | PlaceKind::ThroughField) && self.moves_from_outside(place, &info.ty, span) {
            return;
        }
        match place.kind {
            PlaceKind::Const => {}
            PlaceKind::DirectVar => {
                let Some(root) = place.root else {
                    return;
                };
                if root == 0 && self.closes_self {
                    let found = Diagnostic::error("cannot move `self` inside `auto fn close(self)`", span)
                        .with_code("move-while-closing")
                        .with_note("`self` is already being closed when `close` runs");
                    self.report(found);
                    return;
                }
                if !self.check_not_locked(root, true, "move", span) {
                    return;
                }
                self.vars[root].move_state = MoveState::Moved(span);
                self.vars[root].moved_parts.clear();
                self.vars[root].holds_borrows.clear();
            }
            PlaceKind::ThroughIndex | PlaceKind::ThroughArrayIndex => {
                let found = Diagnostic::error(format!("cannot move `{}` out of a container", info.ty), span)
                    .with_code("move-out-of-container")
                    .with_help(self.instead_of_moving(&info.ty, place, "with `&`"));
                self.report(found);
            }
            PlaceKind::ThroughDeref => {
                let found = Diagnostic::error(format!("cannot move `{}` through a pointer", info.ty), span)
                    .with_code("move-through-pointer")
                    .with_help(self.instead_of_moving(&info.ty, place, "through the pointer"));
                self.report(found);
            }
            PlaceKind::ThroughField => {
                if let Some(owner) = &place.closer {
                    let message = format!("cannot move a field out of `{owner}` because it has `auto fn close(self)`");
                    let found = Diagnostic::error(message, span)
                        .with_code("move-out-of-closing")
                        .with_note(format!("`close` needs the whole `{owner}` value when it runs"))
                        .with_help(self.instead_of_moving(&info.ty, place, "with `&`"));
                    self.report(found);
                    return;
                }
                // A field of a new value that nothing keeps has no variable.
                if let Some(root) = place.root {
                    if !self.check_not_locked_path(root, &place.fields, true, false, "move", span) {
                        return;
                    }
                    self.move_part(root, &place.fields, span);
                }
                self.findings.moved_fields.insert(span);
            }
        }
    }

    /// What to do with a value of the type `ty` at `place`, which can't be moved away.
    fn instead_of_moving(&self, ty: &Type, place: &PlaceInfo, borrow: &str) -> String {
        // A new value nobody keeps is gone right away, and nothing can be changed through a `&`.
        let is_temp_that_closes = place.closer.is_some() && place.root.is_none();
        let can_change = !place.through_immutable_ref && !is_temp_that_closes;
        let take = can_change.then_some(match place.kind {
            _ if matches!(ty, Type::Optional(_)) => "use `.take()`",
            PlaceKind::ThroughIndex => "use `.pop()`, `.remove(...)`, or `replace(...)`",
            _ => "use `replace(...)`",
        });
        match (self.registry.can_explicit_copy(ty), take) {
            (true, Some(take)) => format!("borrow it {borrow}, copy it with `.copy()`, or {take}"),
            (true, None) => format!("borrow it {borrow}, or copy it with `.copy()`"),
            (false, Some(take)) => format!("borrow it {borrow}, or {take}"),
            (false, None) => format!("borrow it {borrow} instead"),
        }
    }

    /// The data that changes when `place` is written.
    pub(super) fn written_data(&self, place: &PlaceInfo) -> Vec<BorrowEntry> {
        if !place.through_ref {
            let own = place.root.map(|target| BorrowEntry {
                target,
                fields: place.fields.clone(),
                deep: place.deep,
                flat: false,
                from_mut_reborrow: false,
                through: false,
                several: false,
                came_in: None,
                in_new: 0,
                new_value: None,
                held_in: None,
                only_mut: false,
                assumed: None,
                mutable: true,
                span: Span::default(),
            });
            return own.into_iter().collect();
        }
        let (path, deep) = place.after_pointer();
        let behind = place.ref_targets.iter();
        behind
            .filter(|b| b.mutable && !b.from_mut_reborrow)
            .map(|b| self.sub_borrow(b, path, deep, false, true, b.span))
            .collect()
    }

    /// Shows where the variable `target` is declared, and the variable that `val` borrows from but that goes
    /// away earlier. Only what is declared at `depth` or further out lives long enough.
    pub(super) fn explain_short_life(
        &self,
        found: Diagnostic,
        target: Option<VarId>,
        depth: usize,
        val: &ExprInfo,
    ) -> Diagnostic {
        let mut found = found;
        if let Some(target) = target {
            let VarInfo { name, decl_span, .. } = &self.vars[target];
            found = found.with_label(*decl_span, format!("`{name}` outlives the borrowed value"));
            if let Some(source) = self.short_lived_source(&val.borrowed_vars, depth) {
                found = found.with_label(self.vars[source].decl_span, format!("dropped before `{name}`"));
            }
        }
        let name = target.map(|target| self.vars[target].name.as_str());
        found.with_some_help(self.how_to_store(&val.ty, name))
    }

    /// The variable that `borrows` point at but that isn't declared at `depth` or further out.
    pub(super) fn short_lived_source(&self, borrows: &[BorrowEntry], depth: usize) -> Option<VarId> {
        let is_named = |b: &BorrowEntry| b.new_value.is_none() && b.points_at_target();
        let is_short = |b: &&BorrowEntry| is_named(b) && self.vars[b.target].declared_depth > depth;
        borrows.iter().find(is_short).map(|b| b.target)
    }

    /// What to do instead of storing a `ty` that doesn't live long enough in the variable `target`.
    pub(super) fn how_to_store(&self, ty: &Type, target: Option<&str>) -> Option<String> {
        let place = target.map(|name| format!(" in `{name}`")).unwrap_or_default();
        self.can_copy_out(ty).then(|| format!("store owned data{place} instead of borrows"))
    }

    /// True if `.copy()` of a `ty` gives a value that owns its data.
    pub(super) fn can_copy_out(&self, ty: &Type) -> bool {
        match ty {
            Type::StrView => true,
            Type::Ref { inner, .. } => self.registry.can_explicit_copy(inner) && !self.registry.contains_borrow(inner),
            _ => false,
        }
    }

    /// Enforces lifetime, self-borrow, and borrow/depth propagation when storing `val` into `place`, which keeps it as a
    /// `kept`. That can be another type than the one of `val`: a `&mut [int]` that is stored as a `&[int]` is a new view
    /// of data that can still change, and not a pointer that only moves.
    pub(super) fn record_place_write(
        &mut self,
        place: &PlaceInfo,
        kept: &Type,
        val: &ExprInfo,
        span: Span,
        verb: &str,
    ) {
        let targets = self.written_data(place);
        let limits = targets.iter().map(|t| self.write_limit(t.target));
        let min_write_depth = limits.fold(place.write_depth, usize::min);

        if val.value_depth > min_write_depth {
            let target = targets.first().map(|t| t.target).or(place.root);
            let name = target.map_or("target", |id| self.vars[id].name.as_str());
            let message = format!("cannot {verb} a shorter-lived borrow into `{name}`");
            let found = Diagnostic::error(message, span).with_code("short-lived-store");
            let found = self.explain_short_life(found, target, min_write_depth, val);
            self.report(found);
        }
        if val.ty.is_error() || !self.registry.contains_borrow(&val.ty) {
            return;
        }

        // Rejects self-referential stores too (`r.a = &r.b`, `xs.push(&xs[0])`, `m[k] = &m`).
        // After a shorter-lived borrow, the target keeps the depth it may have, so that the error above is the only one.
        let depth = val.value_depth.min(min_write_depth);
        for t in &targets {
            let holders = std::slice::from_ref(kept);
            self.store_borrows_in(t, holders, depth, &val.borrowed_vars, true, span);
        }
        if min_write_depth == 0 {
            self.keep_borrows_for_caller(&val.borrowed_vars);
        }
    }
}

/// The place that is read next, for `FnChecker::next_read`.
#[derive(Debug, Clone, Copy)]
struct NextRead {
    span: Span,
    /// True if that is only in the next round of a loop.
    next_round: bool,
}

/// A borrow that is in the way.
pub(super) struct ActiveLock {
    entry: BorrowEntry,
    /// True if it is for another argument of the same call.
    in_call: bool,
    /// The variable that holds it.
    holder: Option<VarId>,
}

/// `p.a.b` for the variable `p` and the fields `a` and `b`.
pub(super) fn place_name(root: &str, fields: &[String]) -> String {
    [&[root.to_string()], fields].concat().join(".")
}

/// Whether a list, a map or a text can grow through this.
fn needs_more_room(action: &str) -> bool {
    let method = action.split(' ').next().unwrap_or(action);
    ["push", "push_str", "insert", "append", "extend", "reserve", "get_or_insert"].contains(&method)
}

/// How an error about a borrow says what is done here, and what has to wait for the borrow to end.
fn action_words(action: &str, label: &str) -> (&'static str, String) {
    let (done, doing) = match action {
        "move" => ("moved here", "moving"),
        "reassign" => ("reassigned here", "reassigning"),
        "mutably borrow" => ("mutably borrowed here", "mutably borrowing"),
        "borrow" => ("borrowed here", "borrowing"),
        "use" => ("used here", "using"),
        "copy" => ("copied here", "copying"),
        "match on" => ("matched here", "matching on"),
        "iterate over" => ("iterated over here", "iterating over"),
        "mutate" => ("modified here", "modifying"),
        // `push into` is the method `push`, and `reserve room in` is `reserve`.
        _ => {
            let method = match action {
                "remove a range from" => "remove_range",
                _ => action.split(' ').next().unwrap_or(action),
            };
            return ("modified here", format!("calling `{label}.{method}`"));
        }
    };
    (done, format!("{doing} `{label}`"))
}
