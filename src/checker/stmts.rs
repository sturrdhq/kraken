use super::*;

impl<'a> FnChecker<'a> {
    /// Checks the function body and verifies non-void functions return or fail along every path.
    pub(super) fn check_body(&mut self, body: &'a Block) {
        let (_, diverges) = self.check_block(body, None, false);
        if !diverges {
            self.leave(0, &[], Way::Out, body.span);
        }
        if self.return_type != Type::Void && !self.return_type.is_error() && !diverges {
            self.error(
                format!(
                    "function `{}` must return a value of type `{}` on all paths",
                    self.fn_name, self.return_type
                ),
                body.span,
            );
        }
    }

    pub(super) fn check_block(
        &mut self,
        block: &'a Block,
        expected_tail: Option<&Type>,
        expect_value: bool,
    ) -> (ExprInfo, bool) {
        self.push_scope();
        self.skip_spans.push(block.span);
        let first_var = self.vars.len();
        let mut diverges = false;
        let mut tail_info = ExprInfo::void();

        let len = block.stmts.len();
        for (i, stmt) in block.stmts.iter().enumerate() {
            let is_last = i + 1 == len;
            self.remaining_scopes.push(RemainingScope {
                block_depth: self.block_depth,
                remaining: &block.stmts[i..],
                loop_depth: None,
                loop_stmts: None,
                loop_cond: None,
            });

            if expect_value
                && is_last
                && let StmtKind::Expr {
                    expr,
                    has_semi: false,
                } = &stmt.kind
            {
                let open = self.temp_count;
                let mut info = self.check_expr(expr, expected_tail);
                self.reject_unhandled_fallible(&info.ty, expr.span);
                self.consume_value(&info, expr.span);
                self.close_temps(open);
                // Clear `place` before leaving this block so callers never touch inner block `VarId`s.
                info.place = None;
                if info.diverges {
                    diverges = true;
                }
                tail_info = info;
                self.remaining_scopes.pop();
                continue;
            }

            let stmt_div = self.check_stmt(stmt);
            if stmt_div {
                diverges = true;
            }
            self.remaining_scopes.pop();
        }

        // If the block produces a value, make sure no borrow created inside THIS block escapes it.
        if expect_value && !diverges && tail_info.value_depth >= self.block_depth {
            self.error(
                "block value borrows or points into data freed at the end of this block",
                block.span,
            );
        }
        if !diverges {
            let span = block.stmts.last().map_or(block.span, |s| s.span);
            self.leave(first_var, &tail_info.borrowed_vars, Way::End, span);
        }

        self.skip_spans.pop();
        self.pop_scope();
        if diverges {
            (ExprInfo::never(), true)
        } else {
            (tail_info, false)
        }
    }

    /// Returns `true` if this statement always diverges.
    pub(super) fn check_stmt(&mut self, stmt: &'a Stmt) -> bool {
        let open = self.temp_count;
        let diverges = self.check_stmt_kind(stmt);
        self.close_temps(open);
        diverges
    }

    fn check_stmt_kind(&mut self, stmt: &'a Stmt) -> bool {
        match &stmt.kind {
            StmtKind::Let {
                mutable,
                name,
                ty,
                value,
            } => {
                let annotated = ty.as_ref().map(|t| self.resolve_value_type(t));
                let mut val_info = self.check_expr(value, annotated.as_ref());
                self.needs_value(&mut val_info, value);

                let final_ty = if let Some(exp) = &annotated {
                    self.check_assignable_type(exp, &mut val_info, value.span)
                } else {
                    self.finalize_inferred_type(&val_info.ty, value.span)
                };

                self.consume_value(&val_info, value.span);

                if val_info.value_depth > self.block_depth {
                    self.error(
                        if matches!(value.kind, ExprKind::Format(_)) {
                            "formatted text is a new `str`, so a variable for it can't be a `&str`: write `let` without a type"
                        } else {
                            "cannot store reference to temporary value; bind it to a variable with `let` first"
                        },
                        value.span,
                    );
                }

                let mut holds = val_info.borrowed_vars;
                dedup_borrows(&mut holds);

                let var_write_depth = if !self.registry.mut_ref_inner_types(&final_ty).is_empty() {
                    val_info.write_depth.min(self.block_depth)
                } else {
                    self.block_depth
                };

                self.define_var(
                    name.name.clone(),
                    final_ty,
                    *mutable,
                    val_info.value_depth,
                    var_write_depth,
                    holds,
                );
                val_info.diverges
            }

            StmtKind::Assign { target, op, value } => self.check_assign_stmt(target, *op, value, stmt.span),

            StmtKind::Return(expr_opt) => {
                if let Some(expr) = expr_opt {
                    let expected = self.return_type.clone();
                    let mut info = self.check_expr(expr, Some(&expected));
                    if expected == Type::Void {
                        self.reject_unhandled_fallible(&info.ty, expr.span);
                        self.error(
                            format!("function `{}` returns `void`, not a value", self.fn_name),
                            expr.span,
                        );
                    } else {
                        self.needs_value(&mut info, expr);
                        self.check_assignable_type(&expected, &mut info, expr.span);
                        self.consume_value(&info, expr.span);
                        if info.value_depth > 0 {
                            self.error(
                                if matches!(expr.kind, ExprKind::Format(_)) {
                                    "formatted text is a new `str`, so a function that returns it needs `-> str`"
                                } else {
                                    "cannot return a value that borrows a local variable (use `.copy()` to return an owned copy)"
                                },
                                expr.span,
                            );
                        }
                        self.check_result_sources(false, &info.borrowed_vars, expr.span);
                        self.leave(0, &info.borrowed_vars, Way::Out, expr.span);
                        return true;
                    }
                } else if self.return_type != Type::Void && !self.return_type.is_error() {
                    self.error(
                        format!("missing return value: expected `{}`", self.return_type),
                        stmt.span,
                    );
                }
                self.leave(0, &[], Way::Out, stmt.span);
                true
            }

            StmtKind::Fail(expr) => {
                let Some(err_ty) = self.error_type.clone() else {
                    self.error(
                        format!(
                            "`fail` used in function `{}` which does not declare `fails`",
                            self.fn_name
                        ),
                        stmt.span,
                    );
                    let _ = self.check_expr(expr, None);
                    return true;
                };
                let mut info = self.check_expr(expr, Some(&err_ty));
                self.needs_value(&mut info, expr);
                self.check_assignable_type(&err_ty, &mut info, expr.span);
                self.consume_value(&info, expr.span);
                if info.value_depth > 0 {
                    self.error(
                        "cannot `fail` with a value that borrows a local variable",
                        expr.span,
                    );
                }
                self.check_result_sources(true, &info.borrowed_vars, expr.span);
                self.leave(0, &info.borrowed_vars, Way::Out, expr.span);
                true
            }

            StmtKind::Break => {
                self.leave_round(false, stmt.span);
                if let Some(frame) = self.loop_frames.last_mut() {
                    frame.break_states.push(self.vars.clone());
                } else {
                    self.error("`break` can only be used inside a loop", stmt.span);
                }
                true
            }

            StmtKind::Continue => {
                self.leave_round(true, stmt.span);
                if let Some(frame) = self.loop_frames.last_mut() {
                    frame.continue_states.push(self.vars.clone());
                } else {
                    self.error("`continue` can only be used inside a loop", stmt.span);
                }
                true
            }

            StmtKind::While { cond, body } => self.check_while_stmt(cond, body),

            StmtKind::For {
                binding,
                iter,
                body,
            } => self.check_for_stmt(binding, iter, body),

            StmtKind::Expr { expr, .. } => {
                let info = self.check_expr_with_mode(expr, None, false);
                self.reject_unhandled_fallible(&info.ty, expr.span);
                info.diverges
            }
        }
    }

    pub(super) fn check_assign_stmt(
        &mut self,
        target: &'a Expr,
        op: AssignOp,
        value: &'a Expr,
        span: Span,
    ) -> bool {
        // Special handling for map index assignment `m[k] = v` so key move, depth, and borrow are checked!
        if op == AssignOp::Assign
            && let ExprKind::Index { object, index } = &target.kind
        {
            let mut obj = self.check_place_no_lock(object);
            self.needs_value(&mut obj, object);
            if obj.ty.is_error() {
                self.check_alone(index);
                self.check_alone(value);
                return false;
            }
            let (cur_ty, map_place) = self.auto_deref_place(&obj, object.span);
            if let Type::Map(k_ty, v_ty) = cur_ty {
                let Some(place) = map_place else {
                    self.error("cannot assign to a temporary map", target.span);
                    return false;
                };
                if !place.mutable {
                    let msg = if place.through_immutable_ref {
                        "cannot mutate map through an immutable pointer".to_string()
                    } else if let Some(r) = place.root {
                        format!(
                            "cannot mutate immutable variable `{}` (declare with `let mut`)",
                            self.vars[r].name
                        )
                    } else {
                        "cannot mutate immutable map".to_string()
                    };
                    self.error(msg, target.span);
                }
                self.check_place_not_locked(&place, true, "mutate", target.span);
                let lock_count = self.push_two_phase_read_locks(&place, span);
                let mut k_info = self.check_expr(index, Some(&k_ty));
                self.needs_value(&mut k_info, index);
                self.check_assignable_type(&k_ty, &mut k_info, index.span);
                self.consume_value(&k_info, index.span);

                // Keep key borrows locked while evaluating value.
                let k_lock_start = self.scoped_locks.len();
                for b in &k_info.borrowed_vars {
                    self.scoped_locks.push(ScopedLock {
                        depth: self.block_depth + 1000,
                        entry: b.clone(),
                        in_call: false,
                    });
                }

                let mut v_info = self.check_expr(value, Some(&v_ty));
                self.needs_value(&mut v_info, value);
                self.check_assignable_type(&v_ty, &mut v_info, value.span);
                // Consume value while target/key locks are still active so `m[k] = m` is rejected.
                self.consume_value(&v_info, value.span);
                self.unlock_to(k_lock_start);
                self.pop_locks(lock_count);
                self.close_replaced(&ExprInfo { place: Some(place.clone()), ..obj }, &v_ty);

                self.record_place_write(&place, &k_info, index.span, "assign");
                self.record_place_write(&place, &v_info, value.span, "assign");
                return v_info.diverges;
            }
            // Fall through for list/array index assignment — re-check via standard path below.
        }

        // Plain reassignment `x = expr` on a direct variable may re-initialize a moved `let mut`.
        let target_info = if op == AssignOp::Assign
            && let ExprKind::Ident(name) = &target.kind
        {
            if let Some(id) = self.lookup_var(name) {
                let var = self.vars[id].clone();
                ExprInfo {
                    ty: var.ty.clone(),
                    value_depth: var.value_depth,
                    write_depth: var.write_depth,
                    place: Some(PlaceInfo {
                        root: Some(id),
                        kind: PlaceKind::DirectVar,
                        fields: Vec::new(),
                        deep: false,
                        through_ref: false,
                        deref_of_mut_var: false,
                        deref_of_imm_var: false,
                        ref_targets: Vec::new(),
                        passed: Vec::new(),
                        mutable: var.is_mut,
                        through_immutable_ref: false,
                        place_depth: var.declared_depth,
                        write_depth: var.declared_depth,
                        key_borrows: Vec::new(),
                    }),
                    ..ExprInfo::error()
                }
            } else {
                let message = match self.registry.functions.contains_key(name) || self.templates.functions.contains_key(name) {
                    true => format!("`{name}` is a function, so nothing can be assigned to it"),
                    false => format!("undefined variable `{name}`"),
                };
                self.error(message, target.span);
                ExprInfo::error()
            }
        } else {
            self.check_place_no_lock(target)
        };

        if target_info.ty.is_error() {
            self.check_alone(value);
            return false;
        }

        let Some(place) = target_info.place.clone() else {
            self.error("cannot assign to a temporary value", target.span);
            let _ = self.check_expr(value, Some(&target_info.ty));
            return false;
        };

        // Check mutability of target.
        if !place.mutable {
            let msg = if place.through_immutable_ref {
                "cannot assign through an immutable pointer".to_string()
            } else if let Some(r) = place.root {
                let root_name = &self.vars[r].name;
                format!(
                    "cannot assign to immutable variable `{root_name}` (declare with `let mut`)"
                )
            } else {
                "cannot assign to a temporary value".to_string()
            };
            self.error(msg, target.span);
        }

        // Check target isn't currently borrowed.
        // Rule 7: reassigning a `&mut` variable (`cur = next`) ignores `from_mut_reborrow` locks,
        // because pointers made from `cur`'s old value already hold the underlying target locks directly.
        let is_mut_ref_reassign = op == AssignOp::Assign
            && place.kind == PlaceKind::DirectVar
            && matches!(target_info.ty, Type::Ref { mutable: true, .. });

        if op == AssignOp::Assign && place.kind == PlaceKind::DirectVar {
            if let Some(root) = place.root {
                self.check_not_locked_path(
                    root,
                    &[],
                    true,
                    is_mut_ref_reassign,
                    "reassign",
                    target.span,
                );
            }
        } else {
            self.check_place_not_locked(&place, true, "mutate", target.span);
        }

        // For indirect assignments (`xs[i] = rhs`, `u.f = rhs`, `*p = rhs`), lock target read-only during RHS
        // so `xs[0] = grow(&mut xs)` is rejected while `xs[0] = xs[1]` and `u.a = bump(&mut u.b)` stay valid.
        let lock_count = if place.kind != PlaceKind::DirectVar {
            self.push_two_phase_read_locks(&place, span)
        } else {
            0
        };

        let mut val_info = if op == AssignOp::Assign {
            self.check_expr(value, Some(&target_info.ty))
        } else {
            self.check_compound_assign(op, &target_info.ty, value, span)
        };
        self.needs_value(&mut val_info, value);

        if op == AssignOp::Assign {
            self.check_assignable_type(&target_info.ty, &mut val_info, value.span);
            // Consume RHS while target locks are still active so `n.next = n` is rejected.
            self.consume_value(&val_info, value.span);
            self.pop_locks(lock_count);
            self.close_replaced(&target_info, &target_info.ty);

            if place.kind == PlaceKind::DirectVar {
                if let Some(root) = place.root {
                    let target_max_depth = self.vars[root].declared_depth;
                    if val_info.value_depth > target_max_depth {
                        let rname = self.vars[root].name.clone();
                        self.error(
                            format!(
                                "cannot assign value with shorter lifetime into outer variable `{rname}` (use `.copy()` to store an owned copy)"
                            ),
                            value.span,
                        );
                    }
                    if is_mut_ref_reassign {
                        // Detach reborrows made from `root`'s previous pointer value (`trim` in Lean).
                        val_info
                            .borrowed_vars
                            .retain(|b| !(b.target == root && b.from_mut_reborrow));
                        for v in &mut self.vars {
                            v.holds_borrows
                                .retain(|b| !(b.target == root && b.from_mut_reborrow));
                        }
                        self.scoped_locks
                            .retain(|l| !(l.entry.target == root && l.entry.from_mut_reborrow));
                    }
                    let mut new_borrows = val_info.borrowed_vars;
                    dedup_borrows(&mut new_borrows);
                    self.check_replaced(root, &new_borrows, value.span);
                    self.vars[root].move_state = MoveState::Available;
                    self.vars[root].value_depth = val_info.value_depth;
                    if !self.registry.mut_ref_inner_types(&target_info.ty).is_empty() {
                        self.vars[root].write_depth = val_info.write_depth.min(target_max_depth);
                    }
                    self.vars[root].holds_borrows = new_borrows;
                }
            } else {
                self.record_place_write(&place, &val_info, value.span, "assign");
            }
        } else {
            self.pop_locks(lock_count);
        }
        val_info.diverges
    }

    pub(super) fn push_two_phase_read_locks(&mut self, place: &PlaceInfo, span: Span) -> usize {
        let mut count = 0;
        let entries = self.derive_place_borrows(place, false, true, false, span);
        for entry in entries {
            self.scoped_locks.push(ScopedLock {
                depth: self.block_depth + 1000,
                entry,
                in_call: false,
            });
            count += 1;
        }
        for b in &place.key_borrows {
            let mut kb = b.clone();
            kb.mutable = false;
            self.scoped_locks.push(ScopedLock {
                depth: self.block_depth + 1000,
                entry: kb,
                in_call: false,
            });
            count += 1;
        }
        count
    }

    pub(super) fn pop_locks(&mut self, count: usize) {
        let new_len = self.scoped_locks.len().saturating_sub(count);
        self.unlock_to(new_len);
    }

    /// The state to start checking a loop body with. A loop inside another loop is checked once for
    /// every round of the outer one. Each round only adds to what is known, so the state this loop
    /// settled on last time still holds, and starting from it saves most of the work.
    pub(super) fn loop_entry(&self, entry: &[VarInfo], body: Span) -> Vec<VarInfo> {
        let mut state = entry.to_vec();
        if let Some(settled) = self.settled_loops.get(&body.start)
            && settled.len() == state.len()
        {
            merge_into_var_state(&mut state, settled);
        }
        state
    }

    pub(super) fn check_while_stmt(&mut self, cond: &'a Expr, body: &'a Block) -> bool {
        let loop_depth = self.block_depth + 1;
        let entry_len = self.vars.len();
        let entry_snap = self.snapshot_vars();
        let mut iter_entry = self.loop_entry(&entry_snap, body.span);
        let mut all_break_states: Vec<Vec<VarInfo>> = Vec::new();

        self.remaining_scopes.push(RemainingScope {
            block_depth: loop_depth,
            remaining: &[],
            loop_depth: Some(loop_depth),
            loop_stmts: Some(&body.stmts),
            loop_cond: Some(cond),
        });

        let mut last_end_state = entry_snap.clone();
        let mut last_cond_state = entry_snap.clone();
        for round in 0.. {
            if round == MAX_LOOP_ROUNDS {
                self.error(
                    "this loop passes borrows through too many variables to check",
                    body.span,
                );
                break;
            }
            self.restore_vars(iter_entry.clone());
            self.start_round();

            let open = self.temp_count;
            let mut cond_info = self.check_expr(cond, Some(&Type::Bool));
            self.needs_value(&mut cond_info, cond);
            self.close_temps(open);
            if !cond_info.ty.is_error() && !cond_info.ty.is_never() && cond_info.ty != Type::Bool {
                self.error(
                    format!("`while` condition must be `bool`, found `{}`", cond_info.ty),
                    cond.span,
                );
            }
            // Capture state right after condition evaluates (the loop can exit here when `cond` is false).
            let mut cond_end = self.snapshot_vars();
            cond_end.truncate(entry_len);
            last_cond_state = cond_end;

            let (_, body_div) = self.check_block(body, None, false);
            let mut frame = self.loop_frames.pop().unwrap();
            let mut body_end = self.snapshot_vars();
            body_end.truncate(entry_len);
            for b in &mut frame.break_states {
                b.truncate(entry_len);
            }
            all_break_states.extend(frame.break_states);

            // Compute next back-edge state by merging `iter_entry`, normal body end (if not diverging), and `continue` states.
            let mut next_entry = iter_entry.clone();
            if !body_div {
                merge_into_var_state(&mut next_entry, &body_end);
                last_end_state = body_end;
            }
            for cont in &frame.continue_states {
                let n = cont.len().min(entry_len);
                merge_into_var_state(&mut next_entry, &cont[..n]);
            }

            if var_states_equiv(&iter_entry, &next_entry) {
                iter_entry = next_entry;
                break;
            }
            iter_entry = next_entry;
        }
        self.settled_loops.insert(body.span.start, iter_entry.clone());

        self.remaining_scopes.pop();

        // Post-loop state merges initial entry (0 iterations), loop back-edge, post-cond exit, and all `break` states.
        let mut post = entry_snap;
        merge_into_var_state(&mut post, &iter_entry);
        merge_into_var_state(&mut post, &last_cond_state);
        merge_into_var_state(&mut post, &last_end_state);
        for brk in &all_break_states {
            merge_into_var_state(&mut post, brk);
        }
        self.restore_vars(post);
        false
    }

    pub(super) fn check_for_stmt(&mut self, binding: &Ident, iter: &'a Expr, body: &'a Block) -> bool {
        let mut iter_info = self.check_place_no_lock(iter);
        self.needs_value(&mut iter_info, iter);

        let loop_depth = self.block_depth + 1;
        let (elem_ty, elem_depth, elem_write_depth, loop_locks, elem_borrows) =
            self.resolve_for_iter(&iter_info, loop_depth, iter.span);

        self.push_scope();
        for lock in &loop_locks {
            self.scoped_locks.push(ScopedLock {
                depth: self.block_depth,
                entry: lock.clone(),
                in_call: false,
            });
        }
        self.define_var(
            binding.name.clone(),
            elem_ty,
            false,
            elem_depth,
            elem_write_depth,
            elem_borrows,
        );

        let entry_len = self.vars.len();
        let entry_snap = self.snapshot_vars();
        let scope_snap = self.scopes.last().unwrap().clone();
        let mut iter_entry = self.loop_entry(&entry_snap, body.span);
        let mut all_break_states: Vec<Vec<VarInfo>> = Vec::new();

        self.remaining_scopes.push(RemainingScope {
            block_depth: loop_depth,
            remaining: &[],
            loop_depth: Some(loop_depth),
            loop_stmts: Some(&body.stmts),
            loop_cond: None,
        });
        self.skip_spans.push(body.span);

        let mut last_end_state = entry_snap.clone();
        for round in 0.. {
            if round == MAX_LOOP_ROUNDS {
                self.error(
                    "this loop passes borrows through too many variables to check",
                    body.span,
                );
                break;
            }
            self.restore_vars(iter_entry.clone());
            *self.scopes.last_mut().unwrap() = scope_snap.clone();
            self.start_round();

            let mut body_div = false;
            for (i, s) in body.stmts.iter().enumerate() {
                self.remaining_scopes.push(RemainingScope {
                    block_depth: self.block_depth,
                    remaining: &body.stmts[i..],
                    loop_depth: None,
                    loop_stmts: None,
                    loop_cond: None,
                });
                if self.check_stmt(s) {
                    body_div = true;
                }
                self.remaining_scopes.pop();
            }
            if !body_div {
                let span = body.stmts.last().map_or(body.span, |s| s.span);
                self.leave(entry_len, &[], Way::End, span);
            }

            let mut frame = self.loop_frames.pop().unwrap();
            let mut body_end = self.snapshot_vars();
            body_end.truncate(entry_len);
            for b in &mut frame.break_states {
                b.truncate(entry_len);
            }
            all_break_states.extend(frame.break_states);

            let mut next_entry = iter_entry.clone();
            if !body_div {
                merge_into_var_state(&mut next_entry, &body_end);
                last_end_state = body_end;
            }
            for cont in &frame.continue_states {
                let n = cont.len().min(entry_len);
                merge_into_var_state(&mut next_entry, &cont[..n]);
            }

            if var_states_equiv(&iter_entry, &next_entry) {
                iter_entry = next_entry;
                break;
            }
            iter_entry = next_entry;
        }
        self.settled_loops.insert(body.span.start, iter_entry.clone());

        self.skip_spans.pop();
        self.remaining_scopes.pop();

        let mut post = entry_snap;
        merge_into_var_state(&mut post, &iter_entry);
        merge_into_var_state(&mut post, &last_end_state);
        for brk in &all_break_states {
            merge_into_var_state(&mut post, brk);
        }
        self.restore_vars(post);
        *self.scopes.last_mut().unwrap() = scope_snap;
        self.pop_scope();
        false
    }

    pub(super) fn resolve_for_iter(
        &mut self,
        iter: &ExprInfo,
        loop_depth: usize,
        span: Span,
    ) -> (Type, usize, usize, Vec<BorrowEntry>, Vec<BorrowEntry>) {
        match &iter.ty {
            Type::Error => (Type::Error, 0, usize::MAX, Vec::new(), Vec::new()),
            Type::Range(inner) => ((**inner).clone(), 0, usize::MAX, Vec::new(), Vec::new()),
            Type::Ref { mutable, inner } => match inner.as_ref() {
                Type::List(elem) | Type::Array(elem, _) => {
                    if *mutable
                        && iter
                            .place
                            .as_ref()
                            .is_some_and(|p| p.through_immutable_ref)
                    {
                        self.error(
                            "cannot mutably iterate through an immutable pointer",
                            span,
                        );
                    }
                    let elem_flat = !self.registry.contains_borrow(elem);
                    let mut locks = Vec::new();
                    if let Some(p) = &iter.place {
                        self.check_place_not_locked(p, *mutable, "iterate over", span);
                        if p.kind == PlaceKind::DirectVar && !p.through_ref {
                            // Iterating a ref variable `for x in r` (`r: &[T]` or `r: &mut [T]`):
                            if *mutable
                                && let Some(r) = p.root
                            {
                                push_borrow_unique(
                                    &mut locks,
                                    BorrowEntry {
                                        target: r,
                                        fields: Vec::new(),
                                        deep: true,
                                        flat: elem_flat,
                                        from_mut_reborrow: true,
                                        through: false,
                                        mutable: true,
                                        span,
                                    },
                                );
                            }
                            for b in &iter.borrowed_vars {
                                push_borrow_unique(
                                    &mut locks,
                                    b.sub(&[], true, elem_flat, *mutable, span),
                                );
                            }
                        } else {
                            // Ref stored in a field/index/deref (`p.r` or `*pp`):
                            let (_, deref_p) = self.auto_deref_place(iter, span);
                            if let Some(dp) = &deref_p {
                                for b in self.derive_place_borrows(dp, *mutable, elem_flat, true, span) {
                                    push_borrow_unique(&mut locks, b);
                                }
                            }
                        }
                    } else {
                        // Direct borrow expression (`for x in &c.items` / `for x in &mut c.items`):
                        for b in &iter.borrowed_vars {
                            push_borrow_unique(
                                &mut locks,
                                b.sub(&[], true, elem_flat, *mutable, span),
                            );
                        }
                    }
                    let item_is_copy = !*mutable && self.copies_item(elem, span);
                    let item_ty = if item_is_copy {
                        (**elem).clone()
                    } else {
                        Type::make_ref(*mutable, (**elem).clone())
                    };
                    let (elem_depth, elem_write_depth, elem_borrows) = if item_is_copy {
                        if !self.registry.contains_borrow(elem) {
                            (0, usize::MAX, Vec::new())
                        } else {
                            let (c_borrows, c_depth, c_wdepth) =
                                self.collect_content_borrows(&locks, None, false);
                            let d = if c_borrows.is_empty() && locks.is_empty() {
                                iter.value_depth
                            } else {
                                c_depth
                            };
                            (d, c_wdepth, c_borrows)
                        }
                    } else {
                        (iter.value_depth, iter.write_depth, locks.clone())
                    };
                    (item_ty, elem_depth, elem_write_depth, locks, elem_borrows)
                }
                _ => {
                    self.error(format!("cannot iterate over `{}`", iter.ty), span);
                    (Type::Error, 0, usize::MAX, Vec::new(), Vec::new())
                }
            },
            Type::List(elem) | Type::Array(elem, _) => {
                let item_is_copy = self.copies_item(elem, span);
                let elem_flat = !self.registry.contains_borrow(elem);
                let mut locks = Vec::new();
                let (depth, elem_borrows) = if let Some(p) = &iter.place {
                    self.check_place_not_locked(p, false, "iterate over", span);
                    locks = self.derive_place_borrows(p, false, elem_flat, true, span);
                    if item_is_copy {
                        if !self.registry.contains_borrow(elem) {
                            (0, Vec::new())
                        } else if p.through_ref {
                            let (cb, cd, _) =
                                self.collect_content_borrows(&p.ref_targets, Some(p), false);
                            (cd, cb)
                        } else {
                            (iter.value_depth, iter.borrowed_vars.clone())
                        }
                    } else {
                        let d = if elem_flat {
                            p.place_depth
                        } else {
                            p.place_depth.max(self.place_content_depth(p, iter))
                        };
                        (d, locks.clone())
                    }
                } else if item_is_copy {
                    // Temporary list/array of copyable items (e.g. `text.lines()` -> `[&str]`):
                    // elements carry their own depth (`text`'s depth), not the temporary list's drop depth.
                    if !self.registry.contains_borrow(elem) {
                        (0, Vec::new())
                    } else {
                        (iter.value_depth, iter.borrowed_vars.clone())
                    }
                } else {
                    // Temporary owned list/array of non-copy items (e.g. `make_users()`):
                    // dropped at the end of the `for` loop, so borrowed `&User` cannot escape the loop!
                    (iter.value_depth.max(loop_depth), iter.borrowed_vars.clone())
                };
                let item_ty = if item_is_copy {
                    (**elem).clone()
                } else {
                    Type::make_ref(false, (**elem).clone())
                };
                (item_ty, depth, usize::MAX, locks, elem_borrows)
            }
            other => {
                self.error(format!("cannot iterate over `{other}`"), span);
                (Type::Error, 0, usize::MAX, Vec::new(), Vec::new())
            }
        }
    }

    pub(super) fn check_compound_assign(
        &mut self,
        op: AssignOp,
        target_ty: &Type,
        value: &'a Expr,
        span: Span,
    ) -> ExprInfo {
        let mut val_info = self.check_expr(value, Some(target_ty));
        self.needs_value(&mut val_info, value);
        if target_ty.is_error() || val_info.ty.is_error() {
            return val_info;
        }
        let valid = match op {
            AssignOp::AddAssign | AssignOp::SubAssign | AssignOp::MulAssign | AssignOp::DivAssign => {
                target_ty.is_numeric() && *target_ty == val_info.ty
            }
            AssignOp::RemAssign
            | AssignOp::BitAndAssign
            | AssignOp::BitOrAssign
            | AssignOp::BitXorAssign
            | AssignOp::ShlAssign
            | AssignOp::ShrAssign => target_ty.is_int() && *target_ty == val_info.ty,
            AssignOp::Assign => true,
        };
        if !valid {
            self.error(
                format!(
                    "cannot apply `{}` to `{target_ty}` and `{}`",
                    op.as_str(),
                    val_info.ty
                ),
                span,
            );
        }
        val_info
    }

    // -------------------------------------------------------------------------
    // Type compatibility, coercions, and branch state merging
    // -------------------------------------------------------------------------

    pub(super) fn reject_unhandled_fallible(&mut self, ty: &Type, span: Span) {
        if let Type::Fallible { ok, err } = ty {
            self.error(
                format!(
                    "unhandled error on `{ok} fails {err}`: handle it with `else` or propagate with `try`"
                ),
                span,
            );
        }
    }

    /// Reports an expression that gives no value to use: its error wasn't handled, or it calls a
    /// function that returns nothing.
    pub(super) fn needs_value(&mut self, info: &mut ExprInfo, expr: &Expr) {
        self.reject_unhandled_fallible(&info.ty, expr.span);
        if info.ty != Type::Void {
            return;
        }
        let mut called = expr;
        while let ExprKind::Try(inner)
        | ExprKind::ElseValue { expr: inner, .. }
        | ExprKind::ElseBlock { expr: inner, .. }
        | ExprKind::Call { callee: inner, .. }
        | ExprKind::TypeArgs { object: inner, .. } = &called.kind
        {
            called = inner;
        }
        let name = match &called.kind {
            ExprKind::Ident(name) => Some(name),
            ExprKind::Field { field, .. } => Some(&field.name),
            _ => None,
        };
        let message = match name {
            Some(name) => format!("`{name}` returns nothing, so there is no value to use"),
            None => "this gives no value to use".to_string(),
        };
        self.error(message, expr.span);
        info.ty = Type::Error;
    }

    pub(super) fn finalize_inferred_type(&mut self, ty: &Type, span: Span) -> Type {
        match ty {
            Type::List(inner) if **inner == Type::Unknown => {
                self.error(
                    "cannot infer element type of empty list `[]`; add a type annotation",
                    span,
                );
                Type::Error
            }
            Type::Map(k, v) if **k == Type::Unknown || **v == Type::Unknown => {
                self.error(
                    "cannot infer key/value types of empty map `[:]`; add a type annotation",
                    span,
                );
                Type::Error
            }
            Type::Optional(inner) if **inner == Type::Unknown => {
                self.error(
                    "cannot infer type of `none`; add a type annotation like `let x: int? = none`",
                    span,
                );
                Type::Error
            }
            Type::Array(inner, len) => match self.finalize_inferred_type(inner, span) {
                Type::Error => Type::Error,
                fin => Type::Array(Box::new(fin), *len),
            },
            // One branch gives `none` and another one gives `[]`.
            Type::Optional(inner) => match self.finalize_inferred_type(inner, span) {
                Type::Error => Type::Error,
                fin => Type::Optional(Box::new(fin)),
            },
            other => other.clone(),
        }
    }

    /// Checks that `actual` can go where `expected` is wanted. After a mismatch, nothing more is said
    /// about the value: it isn't moved or borrowed either.
    pub(super) fn check_assignable_type(
        &mut self,
        expected: &Type,
        actual: &mut ExprInfo,
        span: Span,
    ) -> Type {
        if is_assignable(self.registry, expected, &actual.ty) {
            return expected.clone();
        }
        let found = ExprInfo {
            diverges: actual.diverges,
            ..ExprInfo::error()
        };
        let actual = std::mem::replace(actual, found);

        if let (
            Type::Ref {
                mutable: exp_mut,
                inner: exp_in,
            },
            Type::Ref {
                inner: act_in, ..
            },
        ) = (expected, &actual.ty)
            && let (Type::List(el), Type::Array(ae, len)) = (exp_in.as_ref(), act_in.as_ref())
            && el == ae
        {
            let prefix = if *exp_mut { "&mut " } else { "&" };
            self.error(
                format!(
                    "type mismatch: expected `{expected}`, found `{}` (`{expected}` points to a dynamic list, not a fixed array; use `{prefix}[{ae}; {len}]` as the parameter type)",
                    actual.ty
                ),
                span,
            );
            return Type::Error;
        }

        let hint = match (expected, &actual.ty) {
            (Type::Fn(a), Type::Fn(b)) if a.types().eq(b.types()) => " (it can borrow or store more than that)",
            _ => "",
        };
        self.error(
            format!("type mismatch: expected `{expected}`, found `{}`{hint}", actual.ty),
            span,
        );
        Type::Error
    }

    pub(super) fn merge_branch_expr_infos(&mut self, a: ExprInfo, b: ExprInfo, span: Span) -> ExprInfo {
        if a.diverges {
            return b;
        }
        if b.diverges {
            return a;
        }
        if a.ty.is_error() || b.ty.is_error() {
            return ExprInfo::error();
        }

        // `none` fits any optional type, whichever branch comes first.
        let is_none = |ty: &Type| matches!(ty, Type::Optional(inner) if **inner == Type::Unknown);
        let ty = if a.ty == b.ty || (is_none(&b.ty) && matches!(a.ty, Type::Optional(_))) {
            a.ty.clone()
        } else if is_none(&a.ty) && matches!(b.ty, Type::Optional(_)) {
            b.ty.clone()
        } else if let Type::Optional(inner) = &a.ty
            && (**inner == Type::Unknown || **inner == b.ty)
        {
            if **inner == Type::Unknown {
                Type::Optional(Box::new(b.ty.clone()))
            } else {
                a.ty.clone()
            }
        } else if let Type::Optional(inner) = &b.ty
            && (**inner == Type::Unknown || **inner == a.ty)
        {
            if **inner == Type::Unknown {
                Type::Optional(Box::new(a.ty.clone()))
            } else {
                b.ty.clone()
            }
        } else if matches!((&a.ty, &b.ty), (Type::Fn(_), Type::Fn(_))) && is_assignable(self.registry, &a.ty, &b.ty) {
            a.ty.clone()
        } else if matches!((&a.ty, &b.ty), (Type::Fn(_), Type::Fn(_))) && is_assignable(self.registry, &b.ty, &a.ty) {
            b.ty.clone()
        } else {
            self.error(
                format!("branch types do not match: `{}` vs `{}`", a.ty, b.ty),
                span,
            );
            return ExprInfo::error();
        };

        let mut borrows = a.borrowed_vars;
        borrows.extend(b.borrowed_vars);
        ExprInfo {
            ty,
            value_depth: a.value_depth.max(b.value_depth),
            write_depth: a.write_depth.min(b.write_depth),
            err_depth: a.err_depth.max(b.err_depth),
            err_borrows: [a.err_borrows, b.err_borrows].concat(),
            borrowed_vars: borrows,
            place: None,
            diverges: false,
            beyond_depth: None,
            temp: None,
        }
    }

    pub(super) fn snapshot_vars(&self) -> Vec<VarInfo> {
        self.vars.clone()
    }

    /// Restores variable state to `snap`, safely truncating dead inner-scope vars
    /// and stripping any invalid borrow entries that pointed past `snap.len()`.
    pub(super) fn restore_vars(&mut self, snap: Vec<VarInfo>) {
        let n = snap.len().min(self.vars.len());
        self.vars.truncate(n);
        for (dst, src) in self.vars.iter_mut().zip(snap) {
            *dst = src;
        }
        for v in &mut self.vars {
            v.holds_borrows.retain(|b| b.target < n);
            v.stored.retain(|s| s.entry.target < n);
        }
    }

    pub(super) fn merge_two_branches(
        &mut self,
        base_len: usize,
        mut after_then: Vec<VarInfo>,
        then_div: bool,
        mut after_else: Vec<VarInfo>,
        else_div: bool,
    ) {
        if then_div && !else_div {
            after_else.truncate(base_len);
            self.restore_vars(after_else);
            return;
        }
        if else_div && !then_div {
            after_then.truncate(base_len);
            self.restore_vars(after_then);
            return;
        }
        if then_div && else_div {
            return;
        }
        self.vars.truncate(base_len);
        let n = self.vars.len().min(after_then.len()).min(after_else.len());
        for i in 0..n {
            let t = &after_then[i];
            let e = &after_else[i];
            self.vars[i].move_state = merge_move_states(t.move_state, e.move_state);
            self.vars[i].value_depth = t.value_depth.max(e.value_depth);
            self.vars[i].write_depth = t.write_depth.min(e.write_depth);
            let mut borrows = t.holds_borrows.clone();
            borrows.extend(e.holds_borrows.iter().cloned());
            borrows.retain(|b| b.target < n);
            dedup_borrows(&mut borrows);
            self.vars[i].holds_borrows = borrows;
            let mut stored = t.stored.clone();
            e.stored.iter().for_each(|new| push_stored_unique(&mut stored, new));
            stored.retain(|s| s.entry.target < n);
            self.vars[i].stored = stored;
        }
    }

    pub(super) fn merge_many_branches(&mut self, snap: Vec<VarInfo>, states: Vec<(Vec<VarInfo>, bool)>) {
        let live: Vec<&Vec<VarInfo>> = states
            .iter()
            .filter(|(_, div)| !*div)
            .map(|(s, _)| s)
            .collect();
        if live.is_empty() {
            return;
        }
        let base_len = snap.len();
        self.restore_vars(snap);
        for i in 0..base_len {
            let mut state = live[0][i].move_state;
            let mut depth = live[0][i].value_depth;
            let mut wdepth = live[0][i].write_depth;
            let mut borrows = live[0][i].holds_borrows.clone();
            let mut stored = live[0][i].stored.clone();
            for other in &live[1..] {
                state = merge_move_states(state, other[i].move_state);
                depth = depth.max(other[i].value_depth);
                wdepth = wdepth.min(other[i].write_depth);
                borrows.extend(other[i].holds_borrows.iter().cloned());
                other[i].stored.iter().for_each(|new| push_stored_unique(&mut stored, new));
            }
            stored.retain(|s| s.entry.target < base_len);
            self.vars[i].stored = stored;
            borrows.retain(|b| b.target < base_len);
            dedup_borrows(&mut borrows);
            self.vars[i].move_state = state;
            self.vars[i].value_depth = depth;
            self.vars[i].write_depth = wdepth;
            self.vars[i].holds_borrows = borrows;
        }
    }
}

/// True if a value of type `actual` can go where `expected` is wanted.
pub(super) fn is_assignable(registry: &TypeRegistry, expected: &Type, actual: &Type) -> bool {
    if expected.is_error() || actual.is_error() || actual.is_never() || expected == actual {
        return true;
    }
    match (expected, actual) {
        (Type::List(_), Type::List(a)) if **a == Type::Unknown => true,
        (Type::Map(_, _), Type::Map(k, v)) if **k == Type::Unknown && **v == Type::Unknown => true,
        (Type::Optional(_), Type::Optional(a)) if **a == Type::Unknown => true,
        (Type::Optional(inner), act) if **inner == *act => true,
        (
            Type::Ref { mutable: false, inner },
            Type::Ref {
                mutable: true,
                inner: act,
            },
        ) => inner == act,
        (
            Type::Optional(inner),
            Type::Ref {
                mutable: true,
                inner: act,
            },
        ) => matches!(&**inner, Type::Ref { mutable: false, inner } if inner == act),
        (Type::StrView, Type::Ref { inner, .. }) => **inner == Type::Str,
        (Type::Fn(expected), Type::Fn(actual)) => registry.fn_fits(expected, actual),
        (Type::Optional(inner), Type::Fn(actual)) => {
            matches!(&**inner, Type::Fn(expected) if registry.fn_fits(expected, actual))
        }
        _ => false,
    }
}
