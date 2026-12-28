//! Rules for values that close themselves (`auto fn close(self)`).
//!
//! Closing is one more use of the value, at the end of its block. Without these rules that use would
//! come too late: the data it needs could be freed already, or closing could change data that
//! something else still points at.

use super::*;

impl<'a> FnChecker<'a> {
    /// Checks everything that closes when the variables from `first` on go away. They do so from the
    /// last one to the first. `escaping` is what the value on its way out borrows, and `span` is
    /// where it is.
    pub(super) fn leave(&mut self, first: VarId, escaping: &[BorrowEntry], way: Way, span: Span) {
        let stores = !self.open_temps.is_empty()
            || !self.waiting.is_empty()
            || self.vars.iter().any(|v| v.closing == Closing::Stores);
        match way {
            Way::Out if stores => {
                // After a `try` that worked, everything is still there.
                let before = self.snapshot_vars();
                self.close_unfinished(0, 0);
                self.leave_variables(first, escaping, way, span);
                self.restore_vars(before);
            }
            _ => self.leave_variables(first, escaping, way, span),
        }
    }

    fn leave_variables(&mut self, first: VarId, escaping: &[BorrowEntry], way: Way, span: Span) {
        let is_local = |v: &VarInfo| v.declared_depth > 0;
        let closing: Vec<VarId> = (first..self.vars.len())
            .rev()
            .filter(|&id| is_local(&self.vars[id]) && self.vars[id].still_closes())
            .collect();
        for &id in &closing {
            if self.vars[id].closing == Closing::Stores {
                let mut value = ClosingValue::new(&self.variable(id));
                value.types = self.registry.parts_without(&self.vars[id].ty, &self.vars[id].gone_paths());
                self.close_value(&value);
            }
            if let Some(entry) = self.freed_before(id).filter(|b| !self.is_reported(b.span)) {
                self.closes_too_late(id, &entry);
            }
        }
        if !closing.iter().any(|&id| self.vars[id].closing_changes()) {
            return;
        }

        let live = self.live_vars(escaping);
        let caller = self.caller_var;
        let stays = |id: VarId| match way {
            Way::Out => id == caller,
            Way::End => id < first,
        };
        for id in closing {
            if !self.vars[id].closing_changes() {
                continue;
            }
            let name = &self.vars[id].name;
            if escaping.iter().any(|b| b.target == id) {
                if self.is_reported(span) {
                    continue;
                }
                let when = match way {
                    Way::Out => "when the function ends",
                    Way::End => "at the end of this block",
                };
                let found = Diagnostic::error(format!("cannot borrow from `{name}` because it closes {when}"), span)
                    .with_code("closing-order")
                    .with_label(self.vars[id].decl_span, "closes at the end of scope")
                    .with_primary_label(format!("borrows from `{name}`"));
                self.report(found);
                continue;
            }
            let holder = (0..self.vars.len()).filter(|&w| stays(w) && live[w]).find_map(|w| {
                let entry = self.vars[w].holds_borrows.iter().find(|b| b.target == id)?;
                Some((w, entry.span))
            });
            if let Some((w, at)) = holder.filter(|(_, at)| !self.is_reported(*at)) {
                let declared = self.vars[id].decl_span;
                let found = if w == self.caller_var {
                    Diagnostic::error(format!("caller can still use this pointer after `{name}` closes"), at)
                        .with_code("caller-holds-closed")
                        .with_label(declared, "closes when the function ends")
                        .with_note(format!("closing `{name}` can modify or free what the pointer refers to"))
                } else {
                    let holder = &self.vars[w].name;
                    Diagnostic::error(format!("`{holder}` still borrows from `{name}` after `{name}` closes"), at)
                        .with_code("closing-order")
                        .with_label(declared, "closes at the end of its block")
                };
                self.report(found);
            }
        }
    }

    /// True if there already is a mistake at this place. Borrows that live too long often break more
    /// than one rule.
    fn is_reported(&self, span: Span) -> bool {
        let around = |d: &Diagnostic| d.span.start <= span.start && span.end <= d.span.end;
        self.diagnostics.iter().any(around)
    }

    /// Something that the variable `id` can still reach through its pointers when it closes, but that
    /// goes away first. That includes its own data: `close` takes the value, and can change or free
    /// that data before it uses the pointer.
    fn freed_before(&self, id: VarId) -> Option<BorrowEntry> {
        let mut seen = HashSet::from([id]);
        let mut waiting = vec![id];
        while let Some(at) = waiting.pop() {
            for b in &self.vars[at].holds_borrows {
                let Some(target) = self.vars.get(b.target) else {
                    continue;
                };
                // Data behind a pointer that `target` holds doesn't go away with it. It only matters
                // if closing `target` changes that data.
                let matters = b.points_at_target() || target.closing_changes();
                // What `id` holds itself was checked when it was stored.
                let is_too_early = b.target > id || (b.target == id && at != id);
                if matters && is_too_early && !target.gone && target.declared_depth > 0 {
                    return Some(b.clone());
                }
                if b.points_at_target() && seen.insert(b.target) {
                    waiting.push(b.target);
                }
            }
        }
        None
    }

    fn closes_too_late(&mut self, id: VarId, entry: &BorrowEntry) {
        let (var, freed) = (&self.vars[id], &self.vars[entry.target]);
        let (name, target) = (&var.name, &freed.name);
        let found = if entry.target == id {
            Diagnostic::error(format!("`{name}` still holds a pointer to its own data when it closes"), entry.span)
                .with_code("closes-own-data")
                .with_note(format!("closing `{name}` can modify or free that data before reading the pointer"))
                .with_help(format!("point to data outside `{name}` instead"))
        } else {
            let closes_itself = matches!(&var.ty, Type::Struct(s) if self.registry.closes_itself(s));
            let early = match closes_itself {
                true => format!(", or call `{name}.close()` first"),
                false => String::new(),
            };
            Diagnostic::error(format!("`{name}` closes after `{target}` is already dropped"), entry.span)
                .with_code("closing-order")
                .with_label(var.decl_span, "declared first (closes second)")
                .with_label(freed.decl_span, "declared second (dropped first)")
                .with_primary_label(format!("borrows from `{target}`"))
                .with_help(format!("declare `{target}` before `{name}`{early}"))
        };
        self.report(found);
    }

    /// Checks a new value for the variable `id`, which borrows `borrows`. The old value goes away
    /// before the new one is stored, so the new one can't borrow from it.
    pub(super) fn check_replaced(&mut self, id: VarId, borrows: &[BorrowEntry], span: Span) {
        let mut from_old = borrows.iter().filter(|b| b.target == id).peekable();
        let closes = self.vars[id].closing_changes() && from_old.peek().is_some();
        let name = &self.vars[id].name;
        if closes {
            let message = format!("new value borrows from the old value of `{name}`, which closes first");
            self.report(Diagnostic::error(message, span).with_code("closing-order"));
        } else if from_old.any(BorrowEntry::points_at_target) {
            self.report_points_into_itself(id, span);
        }
    }

    /// The old value of the variable, field or item `target` goes away here, because it gets a new one.
    pub(super) fn close_replaced(&mut self, target: &ExprInfo, ty: &Type) {
        if self.registry.closing_of(ty) != Closing::Stores {
            return;
        }
        let mut old = target.clone();
        let mut left = vec![ty.clone()];
        if let Some(place) = &target.place
            && !place.through_ref
            && let Some(root) = place.root
        {
            if place.kind == PlaceKind::DirectVar && !self.vars[root].still_closes() {
                return;
            }
            if matches!(place.kind, PlaceKind::DirectVar | PlaceKind::ThroughField) {
                // What was moved out of it doesn't close here.
                let gone = self.vars[root].gone_paths();
                let inside: Vec<&[String]> = gone.iter().filter_map(|path| path.strip_prefix(&place.fields[..])).collect();
                left = self.registry.parts_without(ty, &inside);
            }
            old = ExprInfo { place: target.place.clone(), ..self.variable(root) };
        }
        old.ty = ty.clone();
        self.materialize_place_value(&mut old);
        self.close_value(&ClosingValue { types: left, ..ClosingValue::new(&old) });
    }

    /// `close` can store any pointer of the value in any data that the value can change. So closing by
    /// itself gets the same check as the call `value.close()`.
    fn close_value(&mut self, value: &ClosingValue) {
        let what = match &value.place {
            Some(PlaceInfo { kind: PlaceKind::DirectVar, root: Some(id), .. }) => format!("`{}`", self.vars[*id].name),
            Some(_) => "the old value".to_string(),
            None => "this value".to_string(),
        };
        let outer = self.closing_now.replace(what);
        for ty in &value.types {
            if self.registry.closing_of(ty) != Closing::Stores {
                continue;
            }
            let info = ExprInfo {
                ty: ty.clone(),
                value_depth: value.value_depth,
                borrowed_vars: value.borrows.clone(),
                place: value.place.clone(),
                ..ExprInfo::error()
            };
            let targets = self.reachable_mut_targets(&info);
            // No program is known that needs this line: without it, the next one also refused all that we tried.
            // The proof has the same rule for a `close` as for a call.
            let span = Span::default();
            self.can_be_moved_in(&targets, Some(span));
            self.share_borrows_between("", ty, &info, &targets, Some(span), span);
        }
        self.closing_now = outer;
    }

    /// Closes the new values and the arguments that the code being left has not finished with.
    fn close_unfinished(&mut self, first_temp: usize, first_waiting: usize) {
        let temps = self.open_temps.iter().filter(|t| t.id >= first_temp).map(|t| &t.value);
        let waiting = self.waiting.iter().skip(first_waiting);
        let values: Vec<ClosingValue> = temps.chain(waiting).cloned().collect();
        for value in values.iter().rev() {
            self.close_value(value);
        }
    }

    /// Keeps the borrows of `value` locked until the end of the statement, because it only closes then.
    pub(super) fn close_later(&mut self, value: ClosingValue) {
        self.open_temps.push(OpenTemp {
            id: self.temp_count,
            value,
            err_depth: 0,
        });
        self.temp_count += 1;
    }

    /// The types in `types` with values that use their pointers when they close.
    pub(super) fn that_use_pointers_to_close<'t>(&self, types: impl IntoIterator<Item = &'t Type>) -> Vec<Type> {
        let uses = |ty: &&Type| self.registry.closing_of(ty) != Closing::Nothing;
        types.into_iter().filter(uses).cloned().collect()
    }

    /// Starts one round of checking a loop. Every variable that exists already outlives the round.
    pub(super) fn start_round(&mut self) {
        self.loop_frames.push(LoopFrame {
            first_var: self.vars.len(),
            first_temp: self.temp_count,
            first_waiting: self.waiting.len(),
            scopes: self.remaining_scopes.len(),
            ..LoopFrame::default()
        });
    }

    /// Checks what closes at a `break` or a `continue`, or at a `return` with a value that points at `escaping`.
    pub(super) fn leave_round(&mut self, again: bool, escaping: &[BorrowEntry], span: Span) {
        let Some(frame) = self.loop_frames.last() else {
            return;
        };
        let (first, scopes) = (frame.first_var, frame.scopes);
        self.close_unfinished(frame.first_temp, frame.first_waiting);
        // The statements after this one don't run. Those of the loop only do if it goes on.
        let rest = self.remaining_scopes.split_off(if again { scopes } else { scopes - 1 });
        self.leave(first, escaping, Way::End, span);
        self.remaining_scopes.extend(rest);
    }

    /// Notes a new value that closes itself. It stays noted until something keeps it, or until the
    /// statement ends.
    pub(super) fn open_temp(&mut self, info: &mut ExprInfo, in_place: bool) {
        if self.registry.auto_close.is_empty() || info.place.is_some() {
            return;
        }
        let is_open = |id| self.open_temps.iter().any(|t| t.id == id);
        if info.temp.is_some_and(is_open) {
            return;
        }
        info.temp = None;
        let closing = self.registry.closing_of(&info.ty);
        if closing == Closing::Nothing {
            return;
        }
        let temp = OpenTemp {
            id: self.temp_count,
            value: ClosingValue::new(info),
            err_depth: info.err_depth,
        };
        self.temp_count += 1;
        info.temp = Some(temp.id);
        self.open_temps.push(temp);
        if in_place && closing.changes() {
            // A pointer read out of it can't be used once it has closed.
            let short = self.block_depth + 1;
            info.value_depth = info.value_depth.max(short);
            info.err_depth = info.err_depth.max(short);
        }
    }

    /// Something keeps the new value in `info`, so it doesn't close at the end of this statement.
    pub(super) fn keep_temp(&mut self, info: &mut ExprInfo) {
        let at = self.open_temps.iter().position(|t| Some(t.id) == info.temp);
        if let Some(at) = at {
            let temp = self.open_temps.remove(at);
            info.value_depth = temp.value.value_depth;
            info.err_depth = temp.err_depth;
        }
    }

    /// The new values made since there were `open` of them close here, unless something kept them.
    pub(super) fn close_temps(&mut self, open: usize) {
        while let Some(at) = self.open_temps.iter().rposition(|t| t.id >= open) {
            let temp = self.open_temps.remove(at);
            self.close_value(&temp.value);
        }
    }

    /// Explains a lock on `label` that is only there because something still has to close.
    pub(super) fn closing_holder(&self, lock: &BorrowEntry, label: &str) -> Option<String> {
        let holds = |held: &[BorrowEntry]| held.iter().any(|b| b == lock);
        if self.open_temps.iter().any(|t| holds(&t.value.borrows)) {
            return Some(format!("a temporary value that closes at the end of this statement still borrows `{label}`"));
        }
        let mut ids = 0..self.vars.len();
        let id = ids.find(|&id| self.vars[id].still_closes() && holds(&self.vars[id].holds_borrows))?;
        let used_later = !self.vars[id].shadowed && self.is_var_live_after_current(id);
        let name = &self.vars[id].name;
        (!used_later).then(|| format!("`{name}` still uses this borrow when it closes at the end of its scope"))
    }
}
