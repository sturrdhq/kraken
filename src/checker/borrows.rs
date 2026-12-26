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
        let scopes = &self.remaining_scopes;
        let mut i = scopes.len();
        if i <= at {
            return true; // A `break` is being checked.
        }
        while i > at + 1 {
            i -= 1;
            // Behind the end of an inner loop come the statements after it.
            if scopes[i].loop_depth.is_some() {
                continue;
            }
            // In a branch of an `if`, the other branches don't run any more.
            let inside = scopes.get(i + 1).and_then(|inner| inner.remaining.first());
            let is_over = |first: &Stmt| match (&first.kind, inside) {
                (StmtKind::Expr { expr, .. }, Some(inside)) => is_in_branch(expr, inside.span.start),
                _ => false,
            };
            let rest = match scopes[i].remaining {
                [first, rest @ ..] if is_over(first) => rest,
                all => all,
            };
            match self.way_out(rest) {
                None => {}
                Some(WayOut::Function) => return true,
                Some(way) => match (at + 1..i).rev().find(|&at| scopes[at].loop_depth.is_some()) {
                    Some(inner_loop) => i = inner_loop,
                    None => return way == WayOut::Loop,
                },
            }
        }
        false
    }

    /// Where the last statements of a block surely lead before they reach its end.
    fn way_out(&self, stmts: &[Stmt]) -> Option<WayOut> {
        let last = stmts.last()?;
        // This is asked for each statement of a block, so what is known about its end is kept.
        let known = self.block_ends.borrow().get(&std::ptr::from_ref(last)).copied();
        let mut end = known.unwrap_or_else(|| BlockEnd { seen: 0, since_continue: None, way: self.way_out_of(last) });
        if end.since_continue.is_none() && stmts.len() > end.seen {
            let has_continue = |stmt: &Stmt| use_in_stmts(std::slice::from_ref(stmt), NEXT_ROUND, &[]).is_some();
            let at = stmts[..stmts.len() - end.seen].iter().rposition(has_continue);
            end.since_continue = at.map(|at| stmts.len() - at);
            end.seen = stmts.len();
            self.block_ends.borrow_mut().insert(last, end);
        }
        match end.since_continue {
            Some(count) if stmts.len() >= count => Some(WayOut::Unsure),
            _ => end.way,
        }
    }

    fn way_out_of(&self, stmt: &Stmt) -> Option<WayOut> {
        match &stmt.kind {
            StmtKind::Return(_) | StmtKind::Fail(_) => Some(WayOut::Function),
            StmtKind::Break => Some(WayOut::Loop),
            StmtKind::Expr { expr, .. } => self.way_out_of_all(expr),
            _ => None,
        }
    }

    /// The same for an `if` or a `when`, if each of its branches leads out.
    fn way_out_of_all(&self, expr: &Expr) -> Option<WayOut> {
        let both = |a: WayOut, b: WayOut| if a == b { a } else { WayOut::Loop };
        match &expr.kind {
            ExprKind::Block(block) => self.way_out(&block.stmts),
            ExprKind::If { then_branch, else_branch, .. } => {
                let other = match &**else_branch.as_ref()? {
                    ElseBranch::If(expr) => self.way_out_of_all(expr)?,
                    ElseBranch::Block(block) => self.way_out(&block.stmts)?,
                };
                Some(both(self.way_out(&then_branch.stmts)?, other))
            }
            ExprKind::When { arms, .. } => {
                let mut ways = arms.iter().map(|arm| self.way_out(&arm.body.stmts));
                let first = ways.next()??;
                ways.try_fold(first, |all, way| Some(both(all, way?)))
            }
            _ => None,
        }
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

    /// True if the data at `path` can change through the parameter, because every pointer on the way is
    /// a `&mut`.
    pub(super) fn can_change_through(&self, param: usize, path: &[String]) -> bool {
        !self.registry.types_behind_mut(self.param_ty(param), path).is_empty()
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
        let pointers: Vec<(bool, Type)> = holders.iter().flat_map(|t| self.registry.aims(t)).collect();
        let mut risky = pointers.iter().filter(aims).peekable();
        if risky.peek().is_none() {
            return false;
        }
        if !new {
            let kept = self.registry.types_at(ty, &from.fields[..last_hop]);
            let kept: Vec<(bool, Type)> = kept.iter().flat_map(|t| self.registry.aims(t)).collect();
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
        let name = &self.vars[id].name;
        let message = format!("cannot store a borrow of `{name}` into `{name}` itself");
        self.report(Diagnostic::error(message, span).with_code("self-borrow"));
    }

    /// Rejects storing a borrow from one parameter in another unless the signature says so.
    pub(super) fn check_store_in_param(&mut self, target: usize, borrows: &[BorrowEntry], span: Span) {
        let Some(sig) = self.sig.clone() else {
            return;
        };
        let (name, ty, param_span) = &sig.params[target];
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
                let message = match &self.closing_now {
                    Some(value) => format!("closing {value} may store a borrow from `{source_name}` in `{name}`"),
                    None => format!("`{}` stores a borrow from `{source_name}` in `{name}`", self.short_name),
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
        let message = format!("`{}` {gives} a borrow of `{part}` instead of moving out of `{owner}`", self.short_name);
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
        let found = Diagnostic::error(format!("`{}` can {verb} a borrow from `{bad}`", self.short_name), span)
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

    /// Where the value that the variable `id` has now is read next.
    fn next_read(&self, id: VarId) -> Option<NextRead> {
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
                    NextUse::Read(span) => return Some(NextRead { span, next_round: false }),
                    NextUse::Overwritten => return None,
                    NextUse::None => {}
                }
            }
            if let Some(loop_d) = scope.loop_depth
                && decl_depth < loop_d
            {
                let in_cond = scope.loop_cond.and_then(|cond| use_in_expr(cond, name, &[]));
                let found = in_cond.or_else(|| use_in_stmts(scope.loop_stmts?, name, &[]));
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
        let dup = self.diagnostics.last().is_some_and(|d| {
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
            return found.with_primary_label("second borrow here").with_label(elsewhere, "first borrow here");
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
        let Some((id, next)) = lock.holder.and_then(|holder| self.next_read_through(holder, target)) else {
            return found;
        };
        let is_new = next.span != span && next.span != start;
        let found = if is_new { found.with_label(next.span, "borrow is still used here") } else { found };
        if next.next_round {
            return found;
        }
        let var = &self.vars[id];
        let value = self.first_values.get(&var.decl_span).filter(|value| value.span == start);
        let copied = value.and_then(|value| match &value.kind {
            ExprKind::Unary { op: UnaryOp::Ref, expr } if matches!(expr.kind, ExprKind::Index { .. }) => {
                let copies = matches!(&var.ty, Type::Ref { inner, .. } if self.registry.is_auto_copy(inner));
                expr.short_text().filter(|_| copies)
            }
            _ => None,
        });
        let copied = copied.map(|item| format!(", or copy the element with `let {} = {item}`", var.name));
        found.with_help(format!("finish using `{}` before {before}{}", var.name, copied.unwrap_or_default()))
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
        let var = &self.vars[id];
        if var.move_state == MoveState::Available {
            return true;
        }
        let found = self.moved_value(&var.name, &var.ty, var.move_state, span);
        self.report(found);
        false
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
        found.with_help(format!("borrow it with `&{name}`{copy}"))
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
            self.report(found);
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
            .with_label(moved_at, format!("`{moved}` {label}"))
            .with_help(format!("borrow `{moved}` with `&`{copy}"));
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
        let is_short = |b: &&BorrowEntry| b.points_at_target() && self.vars[b.target].declared_depth > depth;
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
    /// Something reads it here.
    Read(Span),
    /// The variable gets a new value first, so nothing can read the old one.
    Overwritten,
    None,
}

/// Looked up as a name, this finds any `break` or `continue` that leaves the statements.
const JUMP: &str = "break";
/// The same for `continue` alone.
const NEXT_ROUND: &str = "continue";

/// Where statements surely lead before they reach their end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WayOut {
    /// Out of the function.
    Function,
    /// Out of the function or out of the loop.
    Loop,
    /// There is a `continue` on the way, so there can be another round.
    Unsure,
}

/// The end of a block, for `way_out`.
#[derive(Debug, Clone, Copy)]
pub(super) struct BlockEnd {
    /// How many statements at the end were searched for a `continue`.
    seen: usize,
    /// How many statements there are from the last one with a `continue` on.
    since_continue: Option<usize>,
    /// Where the last statement leads.
    way: Option<WayOut>,
}

/// True if the position `at` is in a branch of this `if` or `when`. Nothing of it runs after that branch.
fn is_in_branch(expr: &Expr, at: usize) -> bool {
    let is_in = |block: &Block| block.span.start <= at && at < block.span.end;
    match &expr.kind {
        ExprKind::Block(block) => is_in(block),
        ExprKind::If { then_branch, else_branch, .. } => {
            is_in(then_branch)
                || match else_branch.as_deref() {
                    Some(ElseBranch::If(expr)) => is_in_branch(expr, at),
                    Some(ElseBranch::Block(block)) => is_in(block),
                    None => false,
                }
        }
        ExprKind::When { arms, .. } => arms.iter().any(|arm| is_in(&arm.body)),
        _ => false,
    }
}

/// What the statements do first with the value that `name` has now. Parts in `skip` are over already,
/// or on another branch.
fn next_use(stmts: &[Stmt], name: &str, skip: &[Span]) -> NextUse {
    let read = |expr| use_in_expr(expr, name, skip);
    for (i, stmt) in stmts.iter().enumerate() {
        let found = match &stmt.kind {
            StmtKind::Let { name: binding, value, .. } => {
                let found = read(value);
                if found.is_none() && binding.name == name {
                    return NextUse::None;
                }
                found
            }
            StmtKind::Assign { op, target, value } => {
                let whole = matches!(&target.kind, ExprKind::Ident(n) if n == name);
                if whole && *op == AssignOp::Assign && read(value).is_none() {
                    // A `break` on the way there would skip the new value.
                    if use_in_stmts(&stmts[..=i], JUMP, &[]).is_none() {
                        return NextUse::Overwritten;
                    }
                    None
                } else {
                    read(target).or_else(|| read(value))
                }
            }
            StmtKind::Return(Some(e)) | StmtKind::Fail(e) | StmtKind::Expr { expr: e, .. } => read(e),
            StmtKind::Return(None) => None,
            StmtKind::Break => (name == JUMP).then_some(stmt.span),
            StmtKind::Continue => (name == JUMP || name == NEXT_ROUND).then_some(stmt.span),
            // A `break` inside a loop only leaves that loop.
            StmtKind::While { cond, body } => {
                read(cond).or_else(|| use_in_block(body, name, skip).filter(|_| name != JUMP && name != NEXT_ROUND))
            }
            StmtKind::For { binding, value, iter, body } => {
                let hidden = binding.name == name || value.as_ref().is_some_and(|v| v.name == name);
                read(iter).or_else(|| use_in_block(body, name, skip).filter(|_| name != JUMP && name != NEXT_ROUND && !hidden))
            }
        };
        if let Some(span) = found {
            return NextUse::Read(span);
        }
    }
    NextUse::None
}

fn use_in_stmts(stmts: &[Stmt], name: &str, skip: &[Span]) -> Option<Span> {
    match next_use(stmts, name, skip) {
        NextUse::Read(span) => Some(span),
        NextUse::Overwritten | NextUse::None => None,
    }
}

fn use_in_block(block: &Block, name: &str, skip: &[Span]) -> Option<Span> {
    match skip.contains(&block.span) {
        true => None,
        false => use_in_stmts(&block.stmts, name, skip),
    }
}

/// The first place in `expr` that reads the variable `name`.
fn use_in_expr(expr: &Expr, name: &str, skip: &[Span]) -> Option<Span> {
    if skip.contains(&expr.span) {
        return None;
    }
    let read = |expr| use_in_expr(expr, name, skip);
    let block_reads = |block| use_in_block(block, name, skip);
    match &expr.kind {
        ExprKind::Ident(s) => (s == name).then_some(expr.span),
        ExprKind::Literal(_) => None,
        ExprKind::Format(parts) => parts.iter().find_map(|part| match part {
            FormatPart::Text(_) => None,
            FormatPart::Value { expr, .. } => read(expr),
        }),
        ExprKind::List(xs) => xs.iter().find_map(read),
        ExprKind::ArrayRepeat { value, .. } => read(value),
        ExprKind::Map(entries) => entries.iter().find_map(|(k, v)| read(k).or_else(|| read(v))),
        // `*p` is one thing to look at.
        ExprKind::Unary { op: UnaryOp::Deref, expr: inner } if matches!(inner.kind, ExprKind::Ident(_)) => {
            read(inner).map(|_| expr.span)
        }
        ExprKind::Unary { expr, .. }
        | ExprKind::Cast { expr, .. }
        | ExprKind::Field { object: expr, .. }
        | ExprKind::TypeArgs { object: expr, .. }
        | ExprKind::Try(expr) => read(expr),
        ExprKind::Range { start, end } => start.iter().chain(end).find_map(|e| read(e)),
        ExprKind::Binary { left, right, .. }
        | ExprKind::Index { object: left, index: right }
        | ExprKind::ElseValue { expr: left, fallback: right } => read(left).or_else(|| read(right)),
        ExprKind::Ternary { cond, then_expr, else_expr } => {
            read(cond).or_else(|| read(then_expr)).or_else(|| read(else_expr))
        }
        ExprKind::If { cond, then_branch, else_branch } => {
            read(cond).or_else(|| block_reads(then_branch)).or_else(|| match else_branch.as_deref()? {
                ElseBranch::Block(b) => block_reads(b),
                ElseBranch::If(e) => read(e),
            })
        }
        ExprKind::When { scrutinee, arms } => read(scrutinee).or_else(|| {
            arms.iter().find_map(|arm| {
                let names = |p: &Pattern| matches!(p, Pattern::Variant { bindings, .. } if bindings.iter().any(|b| b.name == name));
                let shadowed = arm.patterns().any(names);
                block_reads(&arm.body).filter(|_| !shadowed)
            })
        }),
        ExprKind::Call { callee, args } => read(callee).or_else(|| args.iter().find_map(|a| read(&a.value))),
        ExprKind::ElseBlock { expr, binding, block } => {
            let shadowed = binding.as_ref().is_some_and(|b| b.name == name);
            read(expr).or_else(|| block_reads(block).filter(|_| !shadowed))
        }
        ExprKind::Block(b) => block_reads(b),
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
fn place_name(root: &str, fields: &[String]) -> String {
    [&[root.to_string()], fields].concat().join(".")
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
        // `push into` is the method `push`.
        _ => {
            let method = action.split(' ').next().unwrap_or(action);
            return ("modified here", format!("calling `{label}.{method}`"));
        }
    };
    (done, format!("{doing} `{label}`"))
}
