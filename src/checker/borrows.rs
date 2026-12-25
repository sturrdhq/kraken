use super::*;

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
        for (v, live) in self.vars.iter_mut().zip(live) {
            if !live && !v.holds_borrows.is_empty() {
                v.holds_borrows.clear();
            }
        }
    }

    /// Keeps `entry` locked until `unlock_to` lets go of it.
    pub(super) fn lock(&mut self, entry: BorrowEntry, in_call: bool) {
        self.scoped_locks.push(ScopedLock { id: self.next_lock, entry, in_call });
        self.next_lock += 1;
    }

    fn active_locks(&self) -> impl Iterator<Item = &ScopedLock> {
        let has_ended = |lock: &ScopedLock| {
            self.vars.get(lock.entry.target).is_some_and(|var| var.ended_locks.contains(&lock.id))
        };
        self.scoped_locks.iter().filter(move |lock| !has_ended(lock))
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
        let locks = self.active_locks().map(|l| &l.entry);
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
            let entry = var.holds_borrows.iter().find(&wanted)?;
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
        self.stand_ins.contains(&id).then(|| id - self.stand_ins.start)
    }

    pub(super) fn param_ty(&self, param: usize) -> &Type {
        &self.vars[self.stand_ins.start + param].ty
    }

    /// The types of the data at a borrow.
    pub(super) fn types_at_borrow(&self, b: &BorrowEntry) -> Vec<Type> {
        match self.stand_in_param(b.target) {
            Some(_) if hops(&b.fields) >= MAX_HOPS => vec![Type::Unknown],
            Some(param) => self.registry.types_at(self.param_ty(param), &b.fields),
            None => {
                let whole = &self.vars[b.target].ty;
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
        let mut ty = &self.vars[b.target].ty;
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
    pub(super) fn points_into_itself(
        &self,
        from: &BorrowEntry,
        to: &BorrowEntry,
        holders: &[Type],
        new: bool,
    ) -> bool {
        if from.target != to.target {
            return false;
        }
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
        let pointers: Vec<(bool, Type)> =
            holders.iter().flat_map(|t| self.registry.direct_pointees(t)).collect();
        let mut risky = pointers.iter().filter(aims).peekable();
        if risky.peek().is_none() {
            return false;
        }
        if !new {
            let kept = self.registry.types_at(ty, &from.fields[..last_hop]);
            let kept: Vec<(bool, Type)> =
                kept.iter().flat_map(|t| self.registry.direct_pointees(t)).collect();
            if cut_off || risky.all(|pointer| kept.contains(pointer)) {
                return false;
            }
        }
        // The pointers in a parameter passed by value are separate borrows, and the caller locks
        // each of them. Anything further in, it can still reach another way.
        matches!(ty, Type::Ref { .. })
            || hops(&from.fields) > 1
            || paths_overlap(&from.fields[..=last_hop], &to.fields)
    }

    pub(super) fn report_points_into_itself(&mut self, id: VarId, span: Span) {
        let name = self.vars[id].name.clone();
        self.error(
            format!("cannot store a borrow of `{name}` into `{name}` itself"),
            span,
        );
    }

    /// Rejects storing a borrow from one parameter in another unless the signature says so.
    pub(super) fn check_store_in_param(&mut self, target: usize, borrows: &[BorrowEntry], span: Span) {
        let Some(sig) = self.sig.clone() else {
            return;
        };
        let (name, ty, _) = &sig.params[target];
        let stores = self.registry.mut_ref_inner_types(ty);
        for b in borrows {
            let Some(source) = self.stand_in_param(b.target) else {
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
                let what = match &self.closing_now {
                    Some(value) => format!("closing {value} may store"),
                    None => "this stores".to_string(),
                };
                self.error(
                    format!(
                        "{what} a borrow from `{source_name}` in `{name}`, so the signature has to say so: `{written} from {}`",
                        sources.join(", ")
                    ),
                    span,
                );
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
            Gives::Stored(param) => self.registry.mut_ref_inner_types(&sig.params[param].1),
            _ => sig.type_of(what).cloned().into_iter().collect(),
        };
        let sources = sig.sources_of(what);
        let points_into = |b: &&BorrowEntry| {
            let Some(param) = self.stand_in_param(b.target) else {
                return false;
            };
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
        let param = b.target - self.stand_ins.start;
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
        let fix = if b.fields.is_empty() || !self.registry.can_name(&sig, what, &field) {
            format!("copy that data instead, or take `{owner}` as a `&`")
        } else {
            let lends = |s: &&FromSource| {
                let types = self.registry.types_at(&sig.params[s.param].1, &s.fields);
                types.iter().any(|t| holders.iter().any(|holder| self.registry.output_can_borrow_from(holder, t)))
            };
            let listed = sources.iter().filter(lends).map(|s| sig.source_name(s.param, &s.fields));
            let mut listed: Vec<String> = listed.filter(|s| *s != owner).collect();
            listed.push(part.clone());
            format!("write `{start} from {}`", listed.join(", "))
        };
        self.error(
            format!(
                "`{}` {gives} a value that points into `{part}`, but callers take it to be moved out of `{owner}`: {fix}",
                self.fn_name
            ),
            span,
        );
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
        let why = if !has_from {
            "but a method's result borrows from `self` unless it says otherwise"
        } else {
            "but its `from` doesn't list it"
        };
        self.error(
            format!(
                "`{}` can {verb} a borrow from `{}`, {why}: write `{before} {ty} from {}`",
                self.fn_name,
                bad,
                sources.join(", ")
            ),
            span,
        );
    }

    pub(super) fn is_var_live_after_current(&self, id: VarId) -> bool {
        if id == self.caller_var {
            return true;
        }
        let var = &self.vars[id];
        let name = var.name.as_str();
        let decl_depth = var.declared_depth;

        for scope in self.remaining_scopes.iter().rev() {
            if scope.block_depth < decl_depth {
                break;
            }
            // An inner variable can have the same name. These statements then mean that one.
            if self.lookup_var_at(name, scope.block_depth) == Some(id) {
                match next_use(scope.remaining, name, &self.skip_spans) {
                    NextUse::Read => return true,
                    NextUse::Overwritten => return false,
                    NextUse::None => {}
                }
            }
            if let Some(loop_d) = scope.loop_depth
                && decl_depth < loop_d
            {
                if let Some(cond) = scope.loop_cond
                    && expr_references_name(cond, name, &[])
                {
                    return true;
                }
                if let Some(body) = scope.loop_stmts
                    && stmts_reference_name(body, name, &[])
                {
                    return true;
                }
            }
        }
        false
    }

    /// Checks whether `(target, fields)` currently has any overlapping active borrow lock.
    /// Returns `(entry, is_call_arg_lock)`.
    pub(super) fn find_active_lock(
        &self,
        target: VarId,
        fields: &[String],
        need_mut: bool,
        ignore_mut_reborrow: bool,
    ) -> Option<(BorrowEntry, bool)> {
        for lock in self.active_locks() {
            let entry = &lock.entry;
            if ignore_mut_reborrow && entry.from_mut_reborrow {
                continue;
            }
            if entry.hits(target, fields) && (need_mut || entry.mutable) {
                return Some((entry.clone(), lock.in_call));
            }
        }
        let locks = |b: &&BorrowEntry| {
            !(ignore_mut_reborrow && b.from_mut_reborrow) && b.hits(target, fields) && (need_mut || b.mutable)
        };
        let of_temp = self.open_temps.iter().find_map(|t| t.value.borrows.iter().find(locks));
        let entry = of_temp.or_else(|| Some(self.live_holder(&[], locks)?.1))?;
        Some((entry.clone(), false))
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
        if let Some((lock, in_call)) =
            self.find_active_lock(target, fields, need_mut, ignore_mut_reborrow)
        {
            let name = self.vars[target].name.clone();
            let label = if fields.is_empty() {
                name.clone()
            } else {
                format!("{name}.{}", fields.join("."))
            };
            let msg = if in_call && (action == "borrow" || action == "mutably borrow") {
                format!(
                    "cannot borrow `{label}` multiple times in the same call when one borrow is `&mut`"
                )
            } else {
                let kind = if lock.mutable { "mutably " } else { "" };
                let why = if self.vars[self.caller_var]
                    .holds_borrows
                    .iter()
                    .any(|b| {
                        !(ignore_mut_reborrow && b.from_mut_reborrow)
                            && b.hits(target, fields)
                            && (need_mut || b.mutable)
                    })
                {
                    " (a pointer to it was stored through a `&mut` parameter, so the caller can still use it)"
                } else {
                    &self.closing_holder(&lock).unwrap_or_default()
                };
                format!("cannot {action} `{label}` while it is {kind}borrowed{why}")
            };
            let dup = self.diagnostics.last().is_some_and(|d| {
                (d.message.contains(&format!("`{label}` while it is"))
                    || d.message.contains(&format!("`{name}` while it is"))
                    || d.message.contains(&format!("borrow `{label}` multiple times"))
                    || d.message.contains(&format!("borrow `{name}` multiple times")))
                    && d.span.start >= span.start
                    && d.span.end <= span.end
            });
            if !dup {
                self.error(msg, span);
            }
            return false;
        }
        true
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
            let message = format!("`{name}` can't change here, because this statement still uses what it points at");
            self.error(message, span);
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
            let message = format!(
                "a value made here closes at the end of this statement and points at `{name}`, but `{name}` changes before that: keep the result in a variable with `let`, and change `{name}` in the next statement"
            );
            self.error(message, entry.span);
            return;
        }
        let Some((id, entry)) = self.live_holder(moving, points_there) else {
            return;
        };
        let name = &self.vars[entry.target].name;
        let holder = match self.vars[id].declared_depth {
            0 => "the caller gets".to_string(),
            _ => format!("`{}` keeps", self.vars[id].name),
        };
        self.error(format!("{holder} a pointer to `{name}` here, but `{name}` changes right after that"), entry.span);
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
                        mutable,
                        span,
                    },
                );
            }
            for b in &place.ref_targets {
                push_borrow_unique(
                    &mut out,
                    self.sub_borrow(b, &place.fields, deep, flat, mutable && b.mutable, span),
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
    /// Returns `(content_borrows, max_value_depth, min_write_depth)`.
    pub(super) fn collect_content_borrows(
        &self,
        targets: &[BorrowEntry],
        inside: Option<&PlaceInfo>,
        mark_deep: bool,
    ) -> (Vec<BorrowEntry>, usize, usize) {
        let mut out = Vec::new();
        let mut max_depth = 0usize;
        let mut min_write_depth = usize::MAX;
        for b in targets {
            if b.from_mut_reborrow || b.flat {
                continue;
            }
            let Some(j) = self.vars.get(b.target) else {
                continue;
            };
            max_depth = max_depth.max(j.value_depth);
            min_write_depth = min_write_depth.min(j.write_depth);
            let content = match inside {
                Some(p) => {
                    let part = self.sub_borrow(b, &p.fields, p.deep, false, b.mutable, b.span);
                    self.content_of(&part)
                }
                None => self.content_of(b),
            };
            for mut e in content {
                e.deep |= mark_deep;
                push_borrow_unique(&mut out, e);
            }
        }
        (out, max_depth, min_write_depth)
    }

    /// Where the pointers stored in the data at `b` may point.
    pub(super) fn content_of(&self, b: &BorrowEntry) -> Vec<BorrowEntry> {
        if b.from_mut_reborrow || b.flat {
            return Vec::new();
        }
        if let Some(param) = self.stand_in_param(b.target) {
            let Some(from_caller) = self.stand_in_content(param, b) else {
                return Vec::new();
            };
            let mut out = vec![from_caller];
            let holders = self.types_at_borrow(b);
            for Stored { at, entry } in &self.vars[b.target].stored {
                if paths_overlap(at, &b.fields)
                    && let Some(kept) = holders.iter().find_map(|h| self.borrow_or_lock(h, entry))
                {
                    push_borrow_unique(&mut out, kept);
                }
            }
            return out;
        }
        // Nothing can be changed through a `&`, whatever pointers are kept behind it.
        let held = self.vars[b.target].holds_borrows.iter();
        let seen = held.map(|e| BorrowEntry { mutable: e.mutable && b.mutable, ..e.kept() });
        seen.collect()
    }

    /// The caller's data one pointer further in than `b`, or `None` if `b` holds no pointers.
    pub(super) fn stand_in_content(&self, param: usize, b: &BorrowEntry) -> Option<BorrowEntry> {
        // `came_in` is about the pointer to `b`, and not about the ones kept there.
        let mut further = BorrowEntry { deep: true, came_in: None, ..b.clone() };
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

    /// Computes the value-content lifetime depth stored inside `place` (for non-flat `&place`).
    pub(super) fn place_content_depth(&self, place: &PlaceInfo, info: &ExprInfo) -> usize {
        if !place.through_ref || place.place_depth > self.block_depth {
            info.value_depth
        } else {
            let (_, d, _) =
                self.collect_content_borrows(&place.ref_targets, Some(place), false);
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
        // Deref of a temporary ref (`(&Pair(a: [&local], b: 0)).a[0]`): keep its temporary borrows & depth.
        if place.place_depth > self.block_depth {
            return;
        }
        let (content, depth, wdepth) =
            self.collect_content_borrows(&place.ref_targets, Some(place), false);
        info.borrowed_vars = content;
        info.value_depth = depth;
        info.write_depth = if place.ref_targets.is_empty() {
            place.write_depth
        } else {
            wdepth
        };
    }

    pub(super) fn check_var_available(&mut self, id: VarId, span: Span) -> bool {
        match self.vars[id].move_state {
            MoveState::Available => true,
            MoveState::Moved(_) => {
                let name = self.vars[id].name.clone();
                self.error(format!("use of moved value `{name}`"), span);
                false
            }
            MoveState::ConditionallyMoved(_) => {
                let name = self.vars[id].name.clone();
                self.error(
                    format!("use of `{name}`, which may have been moved in an earlier branch"),
                    span,
                );
                false
            }
        }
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
        let name = |path: &[String]| [std::slice::from_ref(&var.name), path].concat().join(".");
        let (whole, moved) = (name(fields), name(&part.path));
        let is_certain = matches!(part.state, MoveState::Moved(_));
        let message = match fields.starts_with(&part.path) {
            true if is_certain => format!("use of moved value `{moved}`"),
            true => format!("use of `{moved}`, which may have been moved in an earlier branch"),
            false => {
                let was = if is_certain { "was" } else { "may have been" };
                format!("`{moved}` {was} moved out of `{whole}`, so only the other parts of `{whole}` can be used")
            }
        };
        self.error(message, span);
    }

    /// Checks that a value can be stored at `path` in the variable `root`. The value there may be gone, but
    /// not the one around it.
    pub(super) fn check_place_is_there(&mut self, root: VarId, path: &[String], span: Span) -> bool {
        let var = &self.vars[root];
        let gone = |part: &&MovedPart| part.path.len() < path.len() && path.starts_with(&part.path);
        let around = match var.move_state {
            MoveState::Available => var.moved_parts.iter().find(gone).map(|part| part.path.as_slice()),
            _ => Some(&[][..]),
        };
        let Some(around) = around else {
            return true;
        };
        let name = |path: &[String]| [std::slice::from_ref(&var.name), path].concat().join(".");
        let (around, target) = (name(around), name(path));
        self.error(format!("`{around}` was moved, so `{target}` can't be set: give `{around}` a new value first"), span);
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
        // How to get the value out in another way.
        let instead = match place.kind {
            _ if matches!(info.ty, Type::Optional(_)) => "`.take()`",
            PlaceKind::ThroughIndex => "`.pop()`, `.remove(...)` or `replace(...)`",
            _ => "`replace(...)`",
        };
        match place.kind {
            PlaceKind::Const => {}
            PlaceKind::DirectVar => {
                let Some(root) = place.root else {
                    return;
                };
                if root == 0 && self.closes_self {
                    self.error(
                        "`self` can't be moved away inside `auto fn close(self)`, because it is closing already",
                        span,
                    );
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
                self.error(
                    format!(
                        "cannot move non-copy value of type `{}` out of a container (borrow with `&`, copy with `.copy()`, or use {instead})",
                        info.ty
                    ),
                    span,
                );
            }
            PlaceKind::ThroughDeref => {
                self.error(
                    format!(
                        "cannot move non-copy value of type `{}` through a pointer (borrow with `&`, copy with `.copy()`, or use {instead})",
                        info.ty
                    ),
                    span,
                );
            }
            PlaceKind::ThroughField => {
                if let Some(owner) = &place.closer {
                    let message = format!(
                        "nothing can be moved out of a `{owner}`, because its `close` gets all of it (borrow with `&`, copy with `.copy()`, or use {instead})"
                    );
                    self.error(message, span);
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
                mutable: true,
                span: Span::default(),
            });
            return own.into_iter().collect();
        }
        let behind = place.ref_targets.iter();
        behind
            .filter(|b| b.mutable && !b.from_mut_reborrow)
            .map(|b| self.sub_borrow(b, &place.fields, place.deep, false, true, b.span))
            .collect()
    }

    /// Enforces lifetime, self-borrow, and borrow/depth propagation when storing `val` into `place`.
    pub(super) fn record_place_write(
        &mut self,
        place: &PlaceInfo,
        val: &ExprInfo,
        span: Span,
        verb: &str,
    ) {
        let targets = self.written_data(place);
        let limits = targets.iter().map(|t| self.write_limit(t.target));
        let min_write_depth = limits.fold(place.write_depth, usize::min);

        if val.value_depth > min_write_depth {
            let target_name = targets
                .first()
                .map(|t| t.target)
                .or(place.root)
                .map_or("target", |id| self.vars[id].name.as_str());
            let msg = if matches!(verb, "push" | "insert" | "append") {
                format!(
                    "cannot {verb} value with shorter lifetime into `{target_name}` (use `.copy()` to store an owned copy)"
                )
            } else {
                format!(
                    "cannot {verb} value with shorter lifetime into outer variable `{target_name}` (use `.copy()` to store an owned copy)"
                )
            };
            self.error(msg, span);
        }
        if val.ty.is_error() || !self.registry.contains_borrow(&val.ty) {
            return;
        }

        // Rejects self-referential stores too (`r.a = &r.b`, `xs.push(&xs[0])`, `m[k] = &m`).
        for t in &targets {
            let holders = std::slice::from_ref(&val.ty);
            self.store_borrows_in(t, holders, val.value_depth, &val.borrowed_vars, true, span);
        }
        if min_write_depth == 0 {
            self.keep_borrows_for_caller(&val.borrowed_vars);
        }
    }
}

// =============================================================================
// AST reference scan for NLL last-use borrow unlocking (respecting shadowing)
// =============================================================================

/// What happens next to a variable's value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NextUse {
    Read,
    /// The variable gets a new value first, so nothing can read the old one.
    Overwritten,
    None,
}

/// Looked up as a name, this finds any `break` or `continue` that leaves the statements.
const JUMP: &str = "break";

/// What the statements do first with the value that `name` has now. Parts in `skip` are over already,
/// or on another branch.
fn next_use(stmts: &[Stmt], name: &str, skip: &[Span]) -> NextUse {
    let reads = |expr| expr_references_name(expr, name, skip);
    let block_reads =
        |block: &Block| !skip.contains(&block.span) && stmts_reference_name(&block.stmts, name, skip);
    for (i, stmt) in stmts.iter().enumerate() {
        let read = match &stmt.kind {
            StmtKind::Let {
                name: binding,
                value,
                ..
            } => {
                if !reads(value) && binding.name == name {
                    return NextUse::None;
                }
                reads(value)
            }
            StmtKind::Assign { op, target, value } => {
                let whole = matches!(&target.kind, ExprKind::Ident(n) if n == name);
                if whole && *op == AssignOp::Assign && !reads(value) {
                    // A `break` on the way there would skip the new value.
                    if !stmts_reference_name(&stmts[..=i], JUMP, &[]) {
                        return NextUse::Overwritten;
                    }
                    false
                } else {
                    reads(target) || reads(value)
                }
            }
            StmtKind::Return(Some(e)) | StmtKind::Fail(e) | StmtKind::Expr { expr: e, .. } => {
                reads(e)
            }
            StmtKind::Return(None) => false,
            StmtKind::Break | StmtKind::Continue => name == JUMP,
            // A `break` inside a loop only leaves that loop.
            StmtKind::While { cond, body } => reads(cond) || (name != JUMP && block_reads(body)),
            StmtKind::For {
                binding,
                value,
                iter,
                body,
            } => {
                let hidden = binding.name == name || value.as_ref().is_some_and(|v| v.name == name);
                reads(iter) || (name != JUMP && !hidden && block_reads(body))
            }
        };
        if read {
            return NextUse::Read;
        }
    }
    NextUse::None
}

fn stmts_reference_name(stmts: &[Stmt], name: &str, skip: &[Span]) -> bool {
    next_use(stmts, name, skip) == NextUse::Read
}

fn expr_references_name(expr: &Expr, name: &str, skip: &[Span]) -> bool {
    if skip.contains(&expr.span) {
        return false;
    }
    match &expr.kind {
        ExprKind::Ident(s) => s == name,
        ExprKind::Literal(_) => false,
        ExprKind::Format(parts) => {
            let mentions = |part: &FormatPart| match part {
                FormatPart::Text(_) => false,
                FormatPart::Value { expr: e, .. } => expr_references_name(e, name, skip),
            };
            parts.iter().any(mentions)
        }
        ExprKind::List(xs) => xs.iter().any(|x| expr_references_name(x, name, skip)),
        ExprKind::ArrayRepeat { value, .. } => expr_references_name(value, name, skip),
        ExprKind::Map(entries) => entries.iter().any(|(k, v)| {
            expr_references_name(k, name, skip) || expr_references_name(v, name, skip)
        }),
        ExprKind::Unary { expr, .. }
        | ExprKind::Cast { expr, .. }
        | ExprKind::Field { object: expr, .. }
        | ExprKind::TypeArgs { object: expr, .. }
        | ExprKind::Try(expr) => expr_references_name(expr, name, skip),
        ExprKind::Range { start, end } => start.iter().chain(end).any(|e| expr_references_name(e, name, skip)),
        ExprKind::Binary { left, right, .. }
        | ExprKind::Index {
            object: left,
            index: right,
        }
        | ExprKind::ElseValue {
            expr: left,
            fallback: right,
        } => expr_references_name(left, name, skip) || expr_references_name(right, name, skip),
        ExprKind::Ternary {
            cond,
            then_expr,
            else_expr,
        } => {
            expr_references_name(cond, name, skip)
                || expr_references_name(then_expr, name, skip)
                || expr_references_name(else_expr, name, skip)
        }
        ExprKind::If {
            cond,
            then_branch,
            else_branch,
        } => {
            if expr_references_name(cond, name, skip)
                || (!skip.contains(&then_branch.span)
                    && stmts_reference_name(&then_branch.stmts, name, skip))
            {
                return true;
            }
            match else_branch.as_deref() {
                Some(ElseBranch::Block(b)) => {
                    !skip.contains(&b.span) && stmts_reference_name(&b.stmts, name, skip)
                }
                Some(ElseBranch::If(e)) => expr_references_name(e, name, skip),
                None => false,
            }
        }
        ExprKind::When { scrutinee, arms } => {
            if expr_references_name(scrutinee, name, skip) {
                return true;
            }
            arms.iter().any(|arm| {
                let names = |p: &Pattern| matches!(p, Pattern::Variant { bindings, .. } if bindings.iter().any(|b| b.name == name));
                let shadowed = arm.patterns().any(names);
                !shadowed
                    && !skip.contains(&arm.body.span)
                    && stmts_reference_name(&arm.body.stmts, name, skip)
            })
        }
        ExprKind::Call { callee, args } => {
            expr_references_name(callee, name, skip)
                || args
                    .iter()
                    .any(|a| expr_references_name(&a.value, name, skip))
        }
        ExprKind::ElseBlock {
            expr,
            binding,
            block,
        } => {
            if expr_references_name(expr, name, skip) {
                return true;
            }
            let shadowed = binding.as_ref().is_some_and(|b| b.name == name);
            !shadowed
                && !skip.contains(&block.span)
                && stmts_reference_name(&block.stmts, name, skip)
        }
        ExprKind::Block(b) => !skip.contains(&b.span) && stmts_reference_name(&b.stmts, name, skip),
    }
}
