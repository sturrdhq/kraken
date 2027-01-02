use super::short_json::wants_json;
use super::*;
use crate::types::{CHANNEL, SENDER};

/// What one name of a `for` loop holds.
struct LoopItem {
    ty: Type,
    depth: usize,
    write_depth: usize,
    borrows: Vec<BorrowEntry>,
}

impl<'a> FnChecker<'a> {
    /// Checks the function body and verifies non-void functions return or fail along every path.
    pub(super) fn check_body(&mut self, body: &'a Block) {
        self.body = Some(body);
        for i in 0..self.vars.len() {
            let (ty, at) = (self.vars[i].ty.clone(), self.vars[i].decl_span);
            self.note_closing(&ty, at);
        }
        let (_, diverges) = self.check_block(body, None, false);
        if !diverges {
            self.leave(0, &[], Way::Out, body.span);
        }
        let kept = std::mem::take(&mut self.kept_values);
        if self.return_type != Type::Void && !self.return_type.is_error() && !diverges {
            let found = self.missing_return(body);
            self.report(found);
        } else {
            kept.into_iter().for_each(|found| self.report(found));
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
                is_closure: false,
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
                // After a line that leaves, nobody gets the value of the last line either.
                if diverges {
                    self.reject_unused_value(expr, &info, unused_lines::Line::at(&block.stmts, i, true));
                }
                self.reject_unhandled_fallible(&info.ty, expr);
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

            self.line = unused_lines::Line::at(&block.stmts, i, diverges);
            self.last_type = Type::Void;
            let stmt_div = self.check_stmt(stmt);
            if stmt_div {
                diverges = true;
            }
            self.remaining_scopes.pop();
        }

        // If the block produces a value, make sure no borrow created inside THIS block escapes it.
        if expect_value && !diverges && tail_info.value_depth >= self.block_depth {
            let source = self.short_lived_source(&tail_info.borrowed_vars, self.block_depth - 1);
            self.block_borrows_local(source, block.span);
        }
        if !diverges {
            let span = block.stmts.last().map_or(block.span, |s| s.span);
            self.leave(first_var, &tail_info.borrowed_vars, Way::End, span);
            if !expect_value && self.return_type != Type::Void {
                self.has_open_end(block.span);
            }
        }

        self.skip_spans.pop();
        self.pop_scope();
        debug_assert!(self.all_are_there(), "a variable or a lock names a variable that isn't there any more");
        if diverges {
            (ExprInfo::never(), true)
        } else {
            (tail_info.leave_block(first_var), false)
        }
    }

    /// Whether everything that the variables hold, that is locked, that waits for the rest of a call or that still has to be
    /// closed has its variable. Without that, another one could get the same id, and nobody would notice.
    fn all_are_there(&self) -> bool {
        let locks = self.scoped_locks.iter().map(|lock| &lock.entry);
        let values = self.waiting.iter().chain(self.open_temps.iter().map(|temp| &temp.value));
        all_are_there(&self.vars) && locks.chain(values.flat_map(|value| &value.borrows)).all(|b| is_there(&self.vars, b))
    }

    /// Reports that the value of a block leads to something that goes away with it, such as the variable `source`.
    pub(super) fn block_borrows_local(&mut self, source: Option<VarId>, span: Span) {
        let message = "block result borrows data that is dropped at the end of this block";
        let mut found = Diagnostic::error(message, span).with_code("block-borrows-local");
        if let Some(source) = source {
            found = found.with_label(self.vars[source].decl_span, "dropped at the end of this block");
        }
        self.report(found);
    }

    /// The error for returning `info`, the value of `expr`, which borrows something of this function.
    pub(super) fn returned_borrow(&self, expr: &Expr, info: &ExprInfo) -> Diagnostic {
        let name = self.this_function();
        if matches!(expr.kind, ExprKind::Format(_)) {
            return Diagnostic::error("cannot return formatted text as `&str`", expr.span)
                .with_code("return-formatted")
                .with_note(format!("formatted text creates a new owned `str` that is dropped when {name} returns"))
                .with_help("change the return type to `-> str`");
        }
        if let ExprKind::Unary { op: UnaryOp::Ref, expr: part } = &expr.kind
            && part.is_part()
            && matches!(&info.ty, Type::Ref { inner, .. } if **inner == Type::StrView)
        {
            return extra_ref(&Type::StrView, false, expr.span);
        }
        let copy = self.can_copy_out(&info.ty).then(|| "return an owned value with `.copy()`".to_string());
        let source = self.short_lived_source(&info.borrowed_vars, self.result_depth());
        if source.is_none() && self.registry.holds_closure(&info.ty) {
            let ty = info.ty.in_sum().as_closure().map_or("fn(int) -> int".to_string(), |(_, f)| f.to_string());
            return Diagnostic::error(format!("this closure is gone when {name} returns"), expr.span)
                .with_code("closure-place")
                .with_help(format!("give back a `{ty}` without the `&`, which can hold a function or a closure"));
        }
        let Some(id) = source else {
            return Diagnostic::error("cannot return a borrow of a local variable", expr.span)
                .with_code("return-local-borrow")
                .with_some_help(copy);
        };
        let VarInfo { name: local, ty, .. } = &*self.vars[id];
        let is_all_of_it = matches!(&expr.kind, ExprKind::Unary { op: UnaryOp::Ref | UnaryOp::RefMut, expr }
            if matches!(&expr.kind, ExprKind::Ident(name) if name == local));
        let is_pointer = matches!(self.return_type, Type::Ref { .. } | Type::StrView);
        let owned = is_all_of_it && is_pointer && !self.contains_borrow(ty);
        let found = Diagnostic::error(format!("cannot return a borrow of local variable `{local}`"), expr.span)
            .with_code("return-local-borrow")
            .with_label(self.vars[id].decl_span, format!("dropped when {name} returns"))
            .with_primary_label(format!("returns a borrow of `{local}`"));
        let result = self.sig.as_ref().map_or(Span::default(), |sig| sig.places.result);
        if !owned || !self.is_only_result(result) || !self.env.is_empty() {
            let help = format!("return an owned `{ty}` instead: change the return type to `-> {ty}` and write `return {local}`");
            return found.with_some_help(owned.then_some(help).or(copy));
        }
        found
            .with_help(format!("give back the `{ty}` itself, and not a pointer to it"))
            .with_change(result, ty.to_string())
            .with_change(expr.span, local.clone())
    }

    /// Returns `true` if this statement always diverges.
    pub(super) fn check_stmt(&mut self, stmt: &'a Stmt) -> bool {
        self.release_dead_borrows();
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
                let ty = ty.as_ref().filter(|ty| !(self.has_nothing && nothing::is_void(ty)));
                let annotated = ty.map(|t| self.resolve_value_type(t));
                let of_let = value.let_else_block().map(|block| (block.span, self.temp_count));
                let around = std::mem::replace(&mut self.let_else, of_let);
                let of_closure = matches!(value.kind, ExprKind::Closure(_)).then(|| name.name.clone());
                let around_closure = std::mem::replace(&mut self.named_closure, of_closure);
                let reported = self.diagnostics.len();
                let mut val_info = self.check_expr(value, annotated.as_ref());
                if annotated.is_none() && self.diagnostics.len() > reported {
                    self.could_be_json(name, value, reported);
                }
                self.named_closure = around_closure;
                self.let_else = around;
                if self.has_nothing && val_info.ty == Type::Void && annotated.is_none() {
                    self.findings.nothing.lets.insert(value.span);
                    // It stays in this round, so that the places with its name are found.
                    self.define_var(name, Type::Void, *mutable, 0, self.block_depth, Vec::new());
                    return false;
                }
                if val_info.ty == Type::Void
                    && name.name == "_"
                    && let Some(help) = self.parks_always(value, "let _ =")
                {
                    let found = self.gives_nothing(value).with_help(help);
                    self.report(found);
                    val_info.ty = Type::Error;
                }
                if val_info.ty == Type::Void {
                    self.report_made(|this| this.keeps_nothing(value, stmt.span));
                    val_info.ty = Type::Error;
                }
                self.needs_value(&mut val_info, value);

                let final_ty = if let Some(exp) = &annotated {
                    self.check_value_type(exp, &mut val_info, value)
                } else {
                    self.finalize_inferred_type(&val_info.ty, value.span)
                };

                self.consume_value(&val_info, value.span);

                // `let d = &mut dice()` has an error already, and so has `let d = if .. { &dice() } else { .. }`.
                let is_reported = |d: &Diagnostic| {
                    matches!(d.code, Some(CHANGED_TEMPORARY | "block-borrows-local"))
                        && value.span.start <= d.span.start
                        && d.span.end <= value.span.end
                };
                if val_info.value_depth > self.block_depth && !self.diagnostics.iter().any(is_reported) {
                    let found = if matches!(value.kind, ExprKind::Format(_)) {
                        Diagnostic::error("cannot bind formatted text to `&str`", value.span)
                            .with_code("text-in-view")
                            .with_note("formatted text creates a new owned `str`")
                            .with_help("remove the `&str` annotation so `let` owns the `str`")
                    } else if closures::is_in(value) {
                        closures::kept(value.span)
                    } else if self.registry.holds_closure(&final_ty) {
                        closures::kept_function(&final_ty, value.span)
                    } else if value.behind_ref().is_some_and(Expr::is_part) {
                        extra_ref(&Type::StrView, false, value.span)
                    } else {
                        self.borrowed_temporary(name, *mutable, value)
                    };
                    self.report(found);
                }

                let mut holds = self.pointers_in(val_info.clone());
                dedup_borrows(&mut holds);

                let var_write_depth = if !self.registry.mut_ref_inner_types(&final_ty).is_empty() {
                    val_info.write_depth.min(self.block_depth)
                } else {
                    self.block_depth
                };

                self.define_var(name, final_ty, *mutable, val_info.value_depth, var_write_depth, holds);
                self.first_values.insert(name.span, value);
                if let Some(ty) = ty {
                    self.with_type.insert(name.span, ty.span);
                }
                val_info.diverges
            }

            StmtKind::Assign { target, op, value } => self.check_assign_stmt(target, *op, value, stmt.span),

            StmtKind::Return(value) => {
                self.check_return(value.as_ref(), stmt.span, false);
                true
            }

            // After a line that leaves, the last line of a closure is no value of it, but a line that nobody uses.
            StmtKind::Expr { expr, has_semi: false } if self.is_result_of_closure(stmt) && !self.line.has_left() => {
                if self.check_return(Some(expr), stmt.span, true) {
                    self.check_is_returned(expr, stmt.span);
                }
                true
            }

            StmtKind::Fail(expr) => {
                let Some(err_ty) = self.error_type.clone() else {
                    let (err, _) = self.type_of(expr);
                    let found = self.cannot_fail_here("fail", &err, stmt.span);
                    self.report(found.with_code(self.code_here("wrong-fail")));
                    let _ = self.check_expr(expr, None);
                    return true;
                };
                let mut info = self.check_expr(expr, Some(&err_ty));
                self.needs_value(&mut info, expr);
                self.closure_fails(&info.ty);
                if err_ty == Type::Unknown && !info.ty.is_error() && !generics::is_known(&info.ty) {
                    self.open_error(expr.span);
                    return true;
                }
                self.check_type_for(&err_ty, &mut info, expr, Wanted::Here);
                self.consume_value(&info, expr.span);
                if info.value_depth > self.result_depth() {
                    let source = self.short_lived_source(&info.borrowed_vars, self.result_depth());
                    let what = match source {
                        Some(id) => format!("local variable `{}`", self.vars[id].name),
                        None => "a local variable".to_string(),
                    };
                    let mut found = Diagnostic::error(format!("cannot `fail` with a borrow of {what}"), expr.span)
                        .with_code("fail-borrows-local");
                    if let Some(id) = source {
                        let label = format!("dropped when {} fails", self.this_function());
                        found = found.with_label(self.vars[id].decl_span, label);
                    }
                    self.report(found);
                }
                self.check_result_sources(true, &info.borrowed_vars, expr.span);
                self.note_given(info.value_depth, info.write_depth, &info.borrowed_vars);
                self.leave_with(&info.borrowed_vars, expr.span);
                true
            }

            StmtKind::Break | StmtKind::Continue if self.condition_at == Some(self.loop_frames.len()) => {
                let jump = if matches!(stmt.kind, StmtKind::Break) { "break" } else { "continue" };
                let form = "while true { let x = f(n) else { break }; if !(x > 3) { break }; .. }";
                let found = Diagnostic::error(format!("`{jump}` in the condition of a `while`"), stmt.span)
                    .with_code("outside-loop")
                    .with_help(format!("move it into the loop: `{form}`"));
                self.report(found);
                true
            }

            StmtKind::Break | StmtKind::Continue if self.leaves_closure() => {
                let jump = if matches!(stmt.kind, StmtKind::Break) { "break" } else { "continue" };
                let found = Diagnostic::error(format!("`{jump}` can't leave a closure"), stmt.span)
                    .with_code("outside-loop")
                    .with_help("`return` ends one call of the closure");
                self.report(found);
                true
            }

            StmtKind::Break => {
                self.leave_round(false, &[], stmt.span);
                if let Some(frame) = self.loop_frames.last_mut() {
                    frame.break_states.push(self.vars.clone());
                } else {
                    self.report(Diagnostic::error("`break` can only be used inside a loop", stmt.span).with_code("outside-loop"));
                }
                true
            }

            StmtKind::Continue => {
                self.leave_round(true, &[], stmt.span);
                if let Some(frame) = self.loop_frames.last_mut() {
                    frame.continue_states.push(self.vars.clone());
                } else {
                    self.report(Diagnostic::error("`continue` can only be used inside a loop", stmt.span).with_code("outside-loop"));
                }
                true
            }

            StmtKind::While { cond, body } => self.check_while_stmt(cond, body),

            StmtKind::For {
                binding,
                value,
                iter,
                body,
            } => {
                let names: Vec<&'a Ident> = std::iter::once(binding).chain(value).collect();
                self.check_for_stmt(&names, iter, body)
            }

            StmtKind::Expr { expr, .. } => {
                let line = std::mem::take(&mut self.line);
                self.note_unused_call(expr);
                let around = self.statement.replace(expr.span);
                let start = self.line_operator(expr, line);
                let start = std::mem::replace(&mut self.line_start, start);
                let info = self.check_expr_with_mode(expr, None, false);
                self.statement = around;
                self.line_start = start;
                if self.reject_unused_value(expr, &info, line) {
                    return info.diverges;
                }
                self.reject_unhandled_fallible(&info.ty, expr);
                self.reject_lost_task(&info.ty, expr.span);
                let gives_optional = match &self.return_type {
                    Type::Fallible { ok, .. } => matches!(**ok, Type::Optional(_)),
                    ty => matches!(ty, Type::Optional(_)),
                };
                let help = match gives_optional {
                    true => "to give it back, write `return none`",
                    false => "nothing uses this value, so leave it out",
                };
                self.reject_open_none(&info.ty, expr.span, help);
                self.last_type = info.ty;
                info.diverges
            }
        }
    }

    /// Checks a `return`, or the value at the end of a closure. True if there is a value, and it gets there.
    fn check_return(&mut self, value: Option<&'a Expr>, span: Span, is_last_line: bool) -> bool {
        let expected = self.return_type.clone();
        let Some(expr) = value else {
            if self.gives_nothing_yet() {
                self.closures.last_mut().unwrap().gives.get_or_insert(Type::Void);
            } else if expected != Type::Void && !expected.is_error() {
                let result = self.sig.as_ref().map_or(Span::default(), |sig| sig.places.result);
                let found = Diagnostic::error(format!("missing return value: expected `{expected}`"), span)
                    .with_code("missing-return-value")
                    .with_label(result, format!("expected `{expected}` here"));
                self.report(found);
            }
            self.leave_with(&[], span);
            return false;
        };
        let mut info = self.check_expr(expr, Some(&expected));
        if info.diverges {
            return false;
        }
        // An error that a closure doesn't handle is one mistake. After that, it goes on with the value.
        if self.in_closure()
            && let Type::Fallible { ok, .. } = &info.ty
        {
            self.reject_unhandled_fallible(&info.ty, expr);
            info.ty = (**ok).clone();
        }
        if self.has_nothing && info.ty == Type::Void && expected == Type::Void {
            self.findings.nothing.returns.insert(span);
            return false;
        }
        // In the last line, a `return` without a value says that the closure gives nothing.
        let is_statement = self.closures.last().is_some_and(|c| c.result == Some(span) && c.gives == Some(Type::Void));
        if self.gives_nothing_yet() && (info.ty == Type::Void || is_statement) {
            self.closures.last_mut().unwrap().gives.get_or_insert(Type::Void);
            self.leave_with(&[], span);
            return false;
        }
        if expected == Type::Void {
            self.reject_unhandled_fallible(&info.ty, expr);
            let found = self.returns_nothing(expr.span);
            self.report(found);
            self.leave_with(&[], span);
            return false;
        }
        // Without a `return`, this line doesn't have to give anything: the value of the closure is missing after it.
        if is_last_line && info.ty == Type::Void && self.closures.last().is_some_and(|c| c.block.is_some_and(|b| !b.is_hidden())) {
            let found = closure_return::has_to_give(&expected, expr.span);
            self.report(found);
            return false;
        }
        self.needs_value(&mut info, expr);
        // For a closure that owns what it uses, `with_results` says that.
        let owns = self.closures.last().is_some_and(|c| c.owns.is_some());
        if expected == Type::Unknown && !owns && !info.ty.is_error() && !generics::is_known(&info.ty) {
            self.closure_gives(&info.ty);
            let found = Diagnostic::error("nothing says what type this closure gives", expr.span)
                .with_code("closure-gives")
                .with_help("give the value a name with a type first, such as `let y: int? = none`");
            self.report(found);
            return false;
        }
        self.closure_gives(&info.ty);
        let result = self.sig.as_ref().map_or(Span::default(), |sig| sig.places.result);
        self.check_type_for(&expected, &mut info, expr, Wanted::Return(result));
        self.consume_value(&info, expr.span);
        if info.value_depth > self.result_depth() {
            let found = self.returned_borrow(expr, &info);
            self.report(found);
        }
        self.check_result_sources(false, &info.borrowed_vars, expr.span);
        self.note_given(info.value_depth, info.write_depth, &info.borrowed_vars);
        self.leave_with(&info.borrowed_vars, expr.span);
        !info.ty.is_error()
    }

    /// The error for an assignment to `target`, a part of a new value.
    fn cannot_assign_to_new(&mut self, target: &'a Expr, place: Option<&PlaceInfo>) {
        let found = self.cannot_change(Change::Assign, place, target.span);
        let help = self.name_it_first(target, false, |name| format!("assign to `{name}`"));
        self.report(found.with_some_help(help));
    }

    /// Notes what the last statement gives in the block at `span`, where the function goes on.
    #[inline(never)]
    fn has_open_end(&mut self, span: Span) {
        let last = std::mem::replace(&mut self.last_type, Type::Void);
        self.open_ends.insert(span, last);
    }

    /// Reports that `target` can't change, and says whether the help shows where its pointer comes from.
    #[cold]
    #[inline(never)]
    fn cannot_assign(&mut self, target: &Expr, ty: &Type, place: &PlaceInfo) -> bool {
        let mut found = self.cannot_change(Change::Assign, Some(place), target.span);
        let mut has_help = false;
        if matches!(target.kind, ExprKind::Ident(_))
            && !matches!(ty, Type::Ref { mutable: true, .. })
            && let Some((help, change)) = place.root.and_then(|id| self.needs_source(id, Some(target), true))
        {
            (found.help, found.change, has_help) = (Some(help), change, true);
        }
        self.report(found);
        has_help
    }

    /// Explains an assignment to `target`, a pointer of the type `ty`, that is meant for what it points at. If this is true,
    /// the type of the `value` needs no error of its own.
    #[inline(never)]
    fn is_explained(
        &mut self,
        target: &Expr,
        ty: &Type,
        place: &PlaceInfo,
        (value, given): (&Expr, &Type),
        has_help: bool,
    ) -> bool {
        if !matches!(ty, Type::Ref { .. } | Type::Optional(_)) {
            return false;
        }
        let mut is_explained = false;
        if let Some(help) = self.two_pointers(target, ty, given, value).filter(|_| !place.mutable) {
            let first = self.diagnostics.iter_mut().rfind(|d| d.span == target.span && d.code == Some("not-mutable"));
            if let Some(first) = first {
                (first.help, first.change) = (Some(help), Vec::new());
            }
            // A number for a `&mut int?` is the same mistake once more.
            is_explained = self.kind != BodyKind::Alone && given != ty;
        }
        let given = if is_explained { &Type::Error } else { given };
        if self.is_meant_behind(ty, given, value) {
            // That the pointer itself can't change is the same mistake. If nothing behind it can, that is the only one.
            self.take_back(target.span, &["not-mutable"]);
            if place.mutable || !place.through_immutable_ref {
                let found = self.changes_behind(target, ty, given, value);
                self.report(found);
            }
            return true;
        }
        if let Some((help, change)) = self.own_number(target, value, given) {
            self.take_back(target.span, &["not-mutable"]);
            let types = format!("expected `{ty}`, found `{given}`");
            let found = Diagnostic::error(format!("type mismatch: {types}"), value.span).with_code("type-mismatch");
            self.report(Diagnostic { change, ..found.with_help(help) });
            return true;
        }
        is_explained || has_help && matches!(ty, Type::Ref { inner, .. } if **inner == *given)
    }

    /// Reports a `fail` with a value that can be of several types, in a closure.
    #[cold]
    #[inline(never)]
    fn open_error(&mut self, span: Span) {
        let found = Diagnostic::error("nothing says what type this error has", span)
            .with_code("closure-gives")
            .with_help("give the value a name with a type first, such as `let y: int? = none`");
        self.report(found);
    }

    pub(super) fn check_assign_stmt(
        &mut self,
        target: &'a Expr,
        op: AssignOp,
        value: &'a Expr,
        span: Span,
    ) -> bool {
        if self.has_nothing
            && op == AssignOp::Assign
            && matches!(&target.kind, ExprKind::Ident(name) if self.lookup_var(name).is_some_and(|id| self.vars[id].ty == Type::Void))
        {
            let info = self.check_expr(value, None);
            self.reject_unhandled_fallible(&info.ty, value);
            self.findings.nothing.lets.insert(value.span);
            return info.diverges;
        }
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
                    self.cannot_assign_to_new(target, None);
                    return false;
                };
                if place.is_temporary() {
                    self.cannot_assign_to_new(target, Some(&place));
                } else if !place.mutable {
                    let found = self.cannot_change(Change::Mutate, Some(&place), target.span);
                    let is_variable = place.root.is_some() && !place.through_immutable_ref;
                    self.report(found.with_code(if is_variable { "not-mutable" } else { "read-only-borrow" }));
                }
                self.check_place_not_locked(&place, true, "mutate", target.span);
                let lock_start = self.push_two_phase_read_locks(&place, span);
                let mut k_info = self.check_expr(index, Some(&k_ty));
                self.needs_value(&mut k_info, index);
                self.check_value_type(&k_ty, &mut k_info, index);
                self.check_key(&k_ty, index.span);
                self.consume_value(&k_info, index.span);

                // Keep key borrows locked while evaluating value.
                let k_lock_start = self.held();
                for b in &k_info.borrowed_vars {
                    self.lock(b.clone(), false);
                }

                let mut v_info = self.check_expr(value, Some(&v_ty));
                self.needs_value(&mut v_info, value);
                if self.is_meant_behind(&v_ty, &v_info.ty, value) {
                    self.report_made(|this| this.points_or_changes(target, &v_ty, &v_info.ty, value));
                    v_info.become_error();
                }
                self.check_value_type(&v_ty, &mut v_info, value);
                // Consume value while target/key locks are still active so `m[k] = m` is rejected.
                self.consume_value(&v_info, value.span);
                self.unlock_to(k_lock_start);
                self.unlock_to(lock_start);
                let moving = [&k_info.borrowed_vars[..], &v_info.borrowed_vars];
                self.check_still_free(&place, &moving, false, index.span.merge(value.span));
                self.close_replaced(&ExprInfo { place: Some(place.clone()), ..obj }, &v_ty);

                self.record_place_write(&place, &k_ty, &k_info, index.span, "assign");
                self.record_place_write(&place, &v_ty, &v_info, value.span, "assign");
                return v_info.diverges;
            }
            // Fall through for list/array index assignment — re-check via standard path below.
        }

        // Plain reassignment `x = expr` on a direct variable may re-initialize a moved `let mut`.
        let target_info = if op == AssignOp::Assign
            && let ExprKind::Ident(name) = &target.kind
        {
            if let Some(id) = self.lookup_var(name) {
                self.note_name(id, target.span);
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
                        behind: None,
                        through_ref: false,
                        deref_of_mut_var: false,
                        deref_of_imm_var: false,
                        ref_targets: Vec::new(),
                        passed: Vec::new(),
                        mutable: var.is_mut,
                        is_const: false,
                        through_immutable_ref: false,
                        place_depth: var.declared_depth,
                        write_depth: var.declared_depth,
                        key_borrows: Vec::new(),
                        closer: None,
                        unions: None,
                    }),
                    ..ExprInfo::error()
                }
            } else {
                let found = if self.registry.consts.contains_key(name) {
                    Diagnostic::error(format!("cannot assign to constant `{name}`"), target.span)
                        .with_code("changed-constant")
                } else if self.registry.functions.contains_key(name)
                    || self.templates.functions.contains_key(name)
                {
                    let message = format!("`{name}` is a function, so nothing can be assigned to it");
                    Diagnostic::error(message, target.span).with_code("assign-to-function")
                } else {
                    self.unknown_variable(name, target.span, true)
                };
                self.report(found);
                ExprInfo::error()
            }
        } else {
            // `p.a = x` can bring back a field that was moved away.
            self.path_goes_on = op == AssignOp::Assign && matches!(target.kind, ExprKind::Field { .. });
            self.check_place_no_lock(target)
        };

        if target_info.ty.is_error() {
            self.check_alone(value);
            return false;
        }

        let Some(place) = target_info.place.clone() else {
            self.cannot_assign_to_new(target, None);
            let _ = self.check_expr(value, Some(&target_info.ty));
            return false;
        };

        // Check mutability of target.
        let mut has_help = false;
        if place.is_temporary() {
            self.cannot_assign_to_new(target, Some(&place));
        } else if !place.mutable {
            has_help = self.cannot_assign(target, &target_info.ty, &place);
        }

        // A closure has a pointer to it, so it has to be there when the closure is made.
        if let Some(root) = place.root
            && self.is_outside(root)
        {
            self.check_still_there(root, &place.fields, target.span);
        }

        // Check target isn't currently borrowed.
        // Rule 7: reassigning a `&mut` variable (`cur = next`) ignores `from_mut_reborrow` locks,
        // because pointers made from `cur`'s old value already hold the underlying target locks directly.
        let is_mut_ref_reassign = op == AssignOp::Assign
            && place.kind == PlaceKind::DirectVar
            && matches!(target_info.ty, Type::Ref { mutable: true, .. });

        if op == AssignOp::Assign && place.kind == PlaceKind::DirectVar {
            if let Some(root) = place.root {
                self.note_place(&place, true, target.span);
                self.check_not_pinned(root, target.span);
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

        // For indirect assignments (`xs[i] = rhs`, `*p = rhs`), lock target read-only during RHS so
        // `xs[0] = grow(&mut xs)` is rejected while `xs[0] = xs[1]` stays valid. A field of a variable is always
        // at the same place, so `p.a = change(p.a)` is as good as `x = change(x)`.
        let is_field = op == AssignOp::Assign && place.kind == PlaceKind::ThroughField;
        // If the variable itself was moved, that is reported already.
        let there = |me: &Self, root: &VarId| me.vars[*root].move_state == MoveState::Available;
        let field_of = place.root.filter(|root| is_field && there(self, root));
        let field_of = field_of.filter(|root| self.check_place_is_there(*root, &place.fields, target.span));
        let lock_start = self.held();
        // The same goes for a field behind a `&mut` variable, as in `self.last = self.next()`, as long as
        // the variable keeps its pointer.
        let behind = place.root.filter(|_| op == AssignOp::Assign && place.is_field_behind_mut());
        let behind = behind.filter(|root| there(self, root));
        if let Some(root) = behind {
            self.pinned.push(root);
        } else if place.kind != PlaceKind::DirectVar && !is_field {
            self.push_two_phase_read_locks(&place, span);
        }

        let mut val_info = if op == AssignOp::Assign {
            self.check_expr(value, Some(&target_info.ty))
        } else {
            self.check_compound_assign(op, target, &target_info.ty, value, span)
        };
        self.needs_value(&mut val_info, value);

        if op == AssignOp::Assign {
            if self.is_explained(target, &target_info.ty, &place, (value, &val_info.ty), has_help) {
                val_info.become_error();
            }
            self.check_value_type(&target_info.ty, &mut val_info, value);
            // Consume RHS while target locks are still active so `n.next = n` is rejected.
            self.consume_value(&val_info, value.span);
            self.unlock_to(lock_start);
            self.check_still_free(&place, &[&val_info.borrowed_vars], is_mut_ref_reassign, value.span);
            if let Some(root) = behind {
                self.check_var_available(root, target.span);
            }
            self.close_replaced(&target_info, &target_info.ty);
            if let Some(root) = field_of
                && self.check_place_is_there(root, &place.fields, target.span)
            {
                self.bring_back(root, &place.fields);
            }

            if place.kind == PlaceKind::DirectVar {
                if let Some(root) = place.root {
                    let target_max_depth = self.vars[root].declared_depth;
                    if val_info.value_depth > target_max_depth {
                        let message = format!("cannot assign a shorter-lived borrow into `{}`", self.vars[root].name);
                        let found = Diagnostic::error(message, value.span).with_code("short-lived-store");
                        let found = self.explain_short_life(found, Some(root), target_max_depth, &val_info);
                        self.report(found);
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
                        self.end_locks_through(root);
                    }
                    let mut new_borrows = self.pointers_in(val_info.clone());
                    dedup_borrows(&mut new_borrows);
                    self.check_replaced(root, &new_borrows, value.span);
                    self.bring_back(root, &[]);
                    // After a shorter-lived borrow, `root` lives as long as it is declared: the error above says enough,
                    // and a later `&root` is not a temporary value.
                    self.vars[root].value_depth = val_info.value_depth.min(target_max_depth);
                    if !self.registry.mut_ref_inner_types(&target_info.ty).is_empty() {
                        self.vars[root].write_depth = val_info.write_depth.min(target_max_depth);
                    }
                    self.vars[root].holds_borrows = new_borrows;
                }
            } else {
                self.record_place_write(&place, &target_info.ty, &val_info, value.span, "assign");
            }
        } else {
            self.unlock_to(lock_start);
            self.check_still_free(&place, &[], false, value.span);
        }
        val_info.diverges
    }

    /// Locks `place` so that it can be read, but not changed. Returns what was held before.
    pub(super) fn push_two_phase_read_locks(&mut self, place: &PlaceInfo, span: Span) -> Held {
        let before = self.held();
        if place.through_ref
            && let Some(root) = place.root
            && matches!(self.vars[root].ty, Type::Ref { .. })
        {
            self.pinned.push(root);
        }
        let entries = self.derive_place_borrows(place, false, true, false, span);
        for entry in entries {
            self.lock(entry, false);
        }
        for b in &place.key_borrows {
            let mut kb = b.clone();
            kb.mutable = false;
            self.lock(kb, false);
        }
        before
    }

    /// While an index or the arguments of a method are worked out, they can read the object, but
    /// not change it. For `view(&a)[i]`, the object is a value that no variable holds, so `a` is
    /// what has to stay as it is.
    pub(super) fn lock_object(&mut self, object: &ExprInfo, place: Option<&PlaceInfo>, span: Span) -> Held {
        let before = self.held();
        if let Some(place) = place {
            self.push_two_phase_read_locks(place, span);
            if place.root.is_some() {
                return before;
            }
        }
        let mut held = object.clone();
        self.materialize_place_value(&mut held);
        for entry in &held.borrowed_vars {
            let entry = BorrowEntry { mutable: false, ..entry.clone() };
            self.lock(entry, false);
        }
        before
    }

    /// The state to start checking a loop body with. A loop inside another loop is checked once for
    /// every round of the outer one. Each round only adds to what is known, so the state this loop
    /// settled on last time still holds, and starting from it saves most of the work.
    pub(super) fn loop_entry(&self, entry: &[SharedVar], body: Span) -> Vec<SharedVar> {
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
        let mut all_break_states: Vec<Vec<SharedVar>> = Vec::new();

        self.remaining_scopes.push(RemainingScope {
            block_depth: loop_depth,
            remaining: &[],
            loop_depth: Some(loop_depth),
            loop_stmts: Some(&body.stmts),
            loop_cond: Some(cond),
            is_closure: false,
        });

        let mut last_end_state = entry_snap.clone();
        let mut last_cond_state = entry_snap.clone();
        for round in 0.. {
            if round == MAX_LOOP_ROUNDS {
                self.report(Diagnostic::error(
                    "this loop passes borrows through too many variables to check",
                    body.span,
                ).with_code("loop-too-complex"));
                break;
            }
            self.restore_vars(iter_entry.clone());

            let open = self.temp_count;
            let around = self.condition_at.replace(self.loop_frames.len());
            let mut cond_info = self.check_expr(cond, Some(&Type::Bool));
            self.condition_at = around;
            self.needs_value(&mut cond_info, cond);
            self.close_temps(open);
            if !cond_info.ty.is_error() && !cond_info.ty.is_never() && cond_info.ty != Type::Bool {
                self.wrong_condition("`while` condition", &cond_info.ty, cond);
            }
            // Capture state right after condition evaluates (the loop can exit here when `cond` is false).
            let mut cond_end = self.snapshot_vars();
            cut_vars(&mut cond_end, entry_len);
            last_cond_state = cond_end;

            self.start_round();
            // Only the next round uses the condition again, and that is looked at separately. `true` uses nothing, and in a
            // loop over an iterator, which `OwnLoops` writes out, the `break` of its `else` has the same place as `true`.
            let skipped = self.skip_spans.len();
            self.skip_spans.extend((!cond.is_true()).then_some(cond.span));
            let (_, body_div) = self.check_block(body, None, false);
            self.skip_spans.truncate(skipped);
            let mut frame = self.loop_frames.pop().unwrap();
            let mut body_end = self.snapshot_vars();
            cut_vars(&mut body_end, entry_len);
            for state in frame.break_states.iter_mut().chain(&mut frame.continue_states) {
                cut_vars(state, entry_len);
            }
            all_break_states.extend(frame.break_states);

            // Compute next back-edge state by merging `iter_entry`, normal body end (if not diverging), and `continue` states.
            let mut next_entry = iter_entry.clone();
            if !body_div {
                merge_into_var_state(&mut next_entry, &body_end);
                last_end_state = body_end;
            }
            for cont in &frame.continue_states {
                merge_into_var_state(&mut next_entry, cont);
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
        cond.is_true() && all_break_states.is_empty()
    }

    pub(super) fn check_for_stmt(&mut self, names: &[&'a Ident], iter: &'a Expr, body: &'a Block) -> bool {
        let mut iter_info = match &iter.kind {
            ExprKind::Range { start: Some(start), end: Some(end), with_last } => {
                self.check_counted(start, end, *with_last, iter.span)
            }
            _ => self.check_place_no_lock(iter),
        };
        self.needs_value(&mut iter_info, iter);

        let loop_depth = self.block_depth + 1;
        if self.has_own_loop(&iter_info, names, iter.span) {
            return false;
        }
        if names.len() == 1 {
            self.goes_over_chain(iter.span);
        }
        self.has_name_twice(names);
        if let Some(found) = self.loop_over_wrong_end(&iter_info, iter) {
            self.report(found);
            iter_info.ty = Type::Error;
        }
        let (items, loop_locks) = self.resolve_for_iter(names, &iter_info, loop_depth, iter.span);
        if let Some(item) = names.last()
            && matches!(iter_info.ty.behind_pointers(), Type::List(_) | Type::Array(..) | Type::Map(..))
        {
            let first = names.first().copied().filter(|_| names.len() == 2);
            self.taken_from.insert(item.span, TakenFrom { value: iter, body, origin: Origin::Loop(first) });
        }

        self.push_scope();
        for lock in &loop_locks {
            self.lock_for_loop(lock.clone());
        }
        for (name, item) in names.iter().zip(items) {
            self.define_var(name, item.ty, false, item.depth, item.write_depth, item.borrows);
        }

        let entry_len = self.vars.len();
        let entry_snap = self.snapshot_vars();
        let scope_snap = self.scopes.last().unwrap().clone();
        let mut iter_entry = self.loop_entry(&entry_snap, body.span);
        let mut all_break_states: Vec<Vec<SharedVar>> = Vec::new();

        self.remaining_scopes.push(RemainingScope {
            block_depth: loop_depth,
            remaining: &[],
            loop_depth: Some(loop_depth),
            loop_stmts: Some(&body.stmts),
            loop_cond: None,
            is_closure: false,
        });
        self.skip_spans.extend([iter.span, body.span]);

        let mut last_end_state = entry_snap.clone();
        for round in 0.. {
            if round == MAX_LOOP_ROUNDS {
                self.report(Diagnostic::error(
                    "this loop passes borrows through too many variables to check",
                    body.span,
                ).with_code("loop-too-complex"));
                break;
            }
            self.restore_vars(iter_entry.clone());
            // Every round has another item, so nothing that happened to the last one matters.
            let items = entry_len - names.len()..entry_len;
            self.vars[items.clone()].clone_from_slice(&entry_snap[items]);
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
                    is_closure: false,
                });
                self.line = unused_lines::Line::at(&body.stmts, i, body_div);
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
            cut_vars(&mut body_end, entry_len);
            for state in frame.break_states.iter_mut().chain(&mut frame.continue_states) {
                cut_vars(state, entry_len);
            }
            // The names stand for other items in the next round.
            let items = entry_len - names.len()..entry_len;
            let ends = std::iter::once(&mut body_end).chain(&mut frame.break_states);
            for state in ends.chain(&mut frame.continue_states) {
                self.leave_items(state, items.clone());
            }
            all_break_states.extend(frame.break_states);

            let mut next_entry = iter_entry.clone();
            if !body_div {
                merge_into_var_state(&mut next_entry, &body_end);
                last_end_state = body_end;
            }
            for cont in &frame.continue_states {
                merge_into_var_state(&mut next_entry, cont);
            }

            if var_states_equiv(&iter_entry, &next_entry) {
                iter_entry = next_entry;
                break;
            }
            iter_entry = next_entry;
        }
        self.settled_loops.insert(body.span.start, iter_entry.clone());

        self.skip_spans.truncate(self.skip_spans.len() - 2);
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

    /// Makes every pointer into the `items` of a loop a pointer into what the loop goes over. That stays
    /// locked, but the next items are other data than the last ones, so their names are free again.
    fn leave_items(&self, state: &mut [SharedVar], items: std::ops::Range<VarId>) {
        debug_assert!(all_are_there(state), "a copy of the variables names one that isn't there any more");
        let (outside, inside) = state.split_at_mut(items.start);
        let is_in_item = |b: &BorrowEntry| items.contains(&b.target) && !b.points_at_target();
        // What the item points at, reached the same way as `b`.
        let behind = |b: &BorrowEntry, item: &BorrowEntry| BorrowEntry {
            from_mut_reborrow: b.from_mut_reborrow || item.from_mut_reborrow,
            through: b.through || item.through,
            ..self.sub_borrow(item, &b.fields, b.deep, b.flat, b.mutable, b.span)
        };
        let all_behind = |b: &BorrowEntry| {
            let item = &inside[b.target - items.start];
            item.holds_borrows.iter().map(|i| behind(b, i)).collect::<Vec<_>>()
        };
        for var in outside.iter_mut().filter(|var| !var.holds_borrows.is_empty() || !var.stored.places.is_empty()) {
            let var: &mut VarInfo = var;
            let (in_item, others) = std::mem::take(&mut var.holds_borrows).into_iter().partition(is_in_item);
            var.holds_borrows = others;
            let in_item: Vec<BorrowEntry> = in_item;
            for b in in_item.iter().flat_map(all_behind) {
                push_borrow_unique(&mut var.holds_borrows, b);
            }
            self.add_views(&var.ty, &mut var.holds_borrows);
            for (_, entries) in &mut var.stored.places {
                let (in_item, others) = std::mem::take(entries).into_iter().partition(is_in_item);
                *entries = others;
                let in_item: Vec<BorrowEntry> = in_item;
                in_item.iter().flat_map(all_behind).for_each(|b| push_borrow_unique(entries, b));
            }
            var.stored.places.retain(|(_, entries)| !entries.is_empty());
        }
    }

    /// The mistake in a loop over a whole channel, or over the end that values go into.
    fn loop_over_wrong_end(&self, info: &ExprInfo, iter: &Expr) -> Option<Diagnostic> {
        let (Type::Struct(owner) | Type::Enum(owner)) = info.ty.behind_pointers() else { return None };
        let text = iter.behind_ref().unwrap_or(iter).text_before_dot();
        let (note, of) = match self.registry.instances.get(owner)?.0.as_str() {
            CHANNEL => ("a channel has two ends, and values come out of its `receiver`", text),
            SENDER => {
                let of = text.as_deref().and_then(|text| text.strip_suffix(".sender")).map(str::to_string);
                ("values go into a `sender`, and come out of the `receiver` of the same channel", of)
            }
            _ => return None,
        };
        let found = Diagnostic::error(format!("cannot iterate over `{}`", info.ty), iter.span)
            .with_code("no-next")
            .with_note(note);
        Some(match of {
            Some(of) => found.with_help(format!("write `{of}.receiver`")),
            None => found,
        })
    }

    /// Reports `for a, a in`. True if it is one.
    pub(super) fn has_name_twice(&mut self, names: &[&Ident]) -> bool {
        let [a, b] = names else { return false };
        let is_twice = a.name == b.name && a.name != "_";
        if is_twice {
            let found = Diagnostic::error(format!("both variables of this `for` are called `{}`", a.name), b.span)
                .with_code("loop-names")
                .with_label(a.span, "first defined here");
            self.report(found);
        }
        is_twice
    }

    /// Works out what each name of a `for` loop holds, and what stays locked while the loop runs.
    fn resolve_for_iter(
        &mut self,
        names: &[&Ident],
        iter: &ExprInfo,
        loop_depth: usize,
        span: Span,
    ) -> (Vec<LoopItem>, Vec<BorrowEntry>) {
        let plain = |ty: Type| LoopItem {
            ty,
            depth: 0,
            write_depth: usize::MAX,
            borrows: Vec::new(),
        };
        let failed = || (names.iter().map(|_| plain(Type::Error)).collect(), Vec::new());
        let (mutable, inside, is_pointer) = match &iter.ty {
            Type::Error => return failed(),
            Type::StrView => (false, &Type::Str, true),
            Type::Ref { mutable, inner } => (*mutable, &**inner, true),
            ty => (false, ty, false),
        };
        // The types of the items, and whether a loop over a `&mut` can change them.
        let parts = match inside {
            Type::Range(item) if !is_pointer => vec![(&**item, false)],
            Type::List(item) | Type::Array(item, _) => vec![(&**item, true)],
            Type::Map(key, value) => vec![(&**key, false), (&**value, true)],
            Type::Str => vec![(&Type::Char, false)],
            _ => {
                let is_own = matches!(inside, Type::Struct(_) | Type::Enum(_));
                let code = match inside {
                    Type::Ref { .. } => "iterate-over-pointer",
                    _ if is_own => "no-next",
                    _ => "cannot-iterate",
                };
                let mut found = Diagnostic::error(format!("cannot iterate over `{}`", iter.ty), span).with_code(code);
                if let Type::Struct(owner) | Type::Enum(owner) = inside {
                    found = match self.trait_with_next(owner) {
                        Some(of_trait) => {
                            let call = "call it yourself: `while true { let x = value.next() else { break } .. }`";
                            let help = match self.registry.stand_ins.contains(owner) {
                                true => call.to_string(),
                                false => {
                                    let name = self.registry.declared_name(owner);
                                    format!("write it in `{name}` instead of the `impl`, or {call}")
                                }
                            };
                            let from = format!("this one is from the trait `{of_trait}`");
                            found
                                .with_note(format!("a loop only uses a `next` that is written in the type, and {from}"))
                                .with_help(help)
                        }
                        None => found.with_note("custom iterators need `fn next(&mut self) -> T?`"),
                    };
                }
                self.report(found);
                return failed();
            }
        };
        let problem = match (inside, names.len()) {
            (Type::Str, _) if mutable => {
                Some(("the characters of a `&mut str` cannot be changed one by one, because they take up different amounts of space: loop over a `&str`".to_string(), "loop-item-change"))
            }
            (Type::Map(..), 1) if mutable => {
                Some(("the keys of a map cannot be changed: write `for key, value in` to change the values, or loop over a `&`".to_string(), "loop-item-change"))
            }
            (Type::Map(..) | Type::List(_) | Type::Array(..), _) | (_, 1) => None,
            (Type::Str, _) => {
                let counted = "it could be the number of the character or its place in bytes";
                Some((format!("a loop over text can't count, because {counted}: count with a variable of your own"), "loop-names"))
            }
            _ => Some(("a range only gives one number in each round, so its loop has one variable".to_string(), "loop-names")),
        };
        if let Some((problem, code)) = problem {
            self.report(Diagnostic::error(problem, span).with_code(code));
            return failed();
        }
        if let Type::Range(item) = inside {
            return (vec![plain((**item).clone())], Vec::new());
        }
        let sites = match inside {
            Type::Map(..) => names.iter().map(|name| name.span).collect(),
            _ => vec![span],
        };

        let flat = !self.contains_borrow(inside);
        let locks = self.loop_locks(iter, mutable, is_pointer, flat, span);
        let mut items = Vec::new();
        if names.len() > 1 && !matches!(inside, Type::Map(..)) {
            // The number of the item, with the type that `for i in 0..list.len()` gives.
            items.push(plain(Type::Int(IntType::Usize)));
        }
        for ((part, can_change), site) in parts.into_iter().zip(sites) {
            let mutable = mutable && can_change;
            let is_copy = !mutable && self.copies_item(part, site);
            let holds_borrows = self.contains_borrow(part);
            if is_copy && !holds_borrows {
                items.push(plain(part.clone()));
                continue;
            }
            let (depth, write_depth, borrows) = if is_copy {
                // The item is copied out, with the pointers that it has inside.
                match &iter.place {
                    _ if is_pointer => {
                        let (borrows, depth, write_depth) = self.collect_content_borrows(&locks, None, iter.value_depth, false);
                        let is_free = borrows.is_empty() && locks.is_empty();
                        let free_depth = iter.beyond_depth.unwrap_or(iter.value_depth);
                        (if is_free { free_depth } else { depth }, write_depth, borrows)
                    }
                    Some(p) if p.through_ref => {
                        let (borrows, depth, _) = self.collect_content_borrows(&p.ref_targets, Some(p), p.place_depth, false);
                        (depth, usize::MAX, borrows)
                    }
                    // The items of a temporary list (`text.lines()`) can live longer than the list.
                    _ => (iter.value_depth, usize::MAX, iter.borrowed_vars.clone()),
                }
            } else {
                let point = |lock: &BorrowEntry| BorrowEntry {
                    mutable: lock.mutable && mutable,
                    flat: lock.flat || !holds_borrows,
                    ..lock.clone()
                };
                match &iter.place {
                    _ if is_pointer => (iter.value_depth, iter.write_depth, locks.iter().map(point).collect()),
                    Some(p) if !p.is_temporary() => {
                        let mut depth = p.place_depth;
                        if holds_borrows {
                            depth = depth.max(self.place_content_depth(p, iter));
                        }
                        (depth, usize::MAX, locks.iter().map(point).collect())
                    }
                    // A temporary goes away after the loop, so a pointer to its items can't leave it.
                    _ => {
                        (iter.value_depth.max(loop_depth), usize::MAX, self.to_new_value(iter, mutable, span))
                    }
                }
            };
            let ty = match is_copy {
                true => part.clone(),
                false => Type::make_ref(mutable, part.clone()),
            };
            items.push(LoopItem {
                ty,
                depth,
                write_depth,
                borrows,
            });
        }
        items.truncate(names.len());
        (items, locks)
    }

    /// The borrows that a `for` loop over `iter` holds until it ends.
    fn loop_locks(
        &mut self,
        iter: &ExprInfo,
        mutable: bool,
        is_pointer: bool,
        flat: bool,
        span: Span,
    ) -> Vec<BorrowEntry> {
        let mut locks = Vec::new();
        if iter.ty == Type::StrView {
            // Only the text itself has to stay the same, not the variable that points at it.
            if let Some(p) = &iter.place {
                self.check_place_not_locked(p, false, "iterate over", span);
            }
            locks = self.receiver_borrow_info(iter, &None, true, span).1;
        } else if !is_pointer {
            if let Some(p) = &iter.place {
                self.check_place_not_locked(p, false, "iterate over", span);
                locks = self.derive_place_borrows(p, false, flat, true, span);
            }
            if iter.place.as_ref().is_none_or(PlaceInfo::is_temporary) {
                // Nobody can change a new value such as `text.lines()`, but the next items still point at what it borrows.
                for b in &iter.borrowed_vars {
                    push_borrow_unique(&mut locks, b.clone());
                }
            }
        } else if let Some(p) = &iter.place {
            if mutable && p.through_immutable_ref {
                let message = "cannot change the items in this loop, because they are behind a `&`";
                self.report(Diagnostic::error(message, span).with_code("read-only-borrow"));
            }
            self.check_place_not_locked(p, mutable, "iterate over", span);
            if p.kind == PlaceKind::DirectVar && !p.through_ref {
                // `for x in r`, where `r` is a `&[T]` or a `&mut [T]`.
                if mutable && let Some(r) = p.root {
                    push_borrow_unique(
                        &mut locks,
                        BorrowEntry {
                            target: r,
                            fields: Vec::new(),
                            deep: true,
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
                            mutable: true,
                            span,
                        },
                    );
                }
                for b in &iter.borrowed_vars {
                    push_borrow_unique(&mut locks, b.sub(&[], true, flat, mutable, span));
                }
            } else if let (_, Some(behind)) = self.auto_deref_place(iter, span) {
                // The pointer is in a field, in a list or behind another pointer.
                for b in self.derive_place_borrows(&behind, mutable, flat, true, span) {
                    push_borrow_unique(&mut locks, b);
                }
            }
        } else {
            // `for x in &c.items` or `for x in &mut c.items`.
            for b in &iter.borrowed_vars {
                push_borrow_unique(&mut locks, b.sub(&[], true, flat, mutable, span));
            }
        }
        locks
    }

    pub(super) fn check_compound_assign(
        &mut self,
        op: AssignOp,
        target: &Expr,
        target_ty: &Type,
        value: &'a Expr,
        span: Span,
    ) -> ExprInfo {
        // `name += "!"` isn't allowed, and the message says `&str` for the text.
        let mut val_info = self.check_operand(value, Some(target_ty), true);
        self.needs_value(&mut val_info, value);
        if target_ty.is_error() || val_info.ty.is_error() {
            return val_info;
        }
        let valid = match op {
            AssignOp::AddAssign
            | AssignOp::SubAssign
            | AssignOp::MulAssign
            | AssignOp::DivAssign
            | AssignOp::RemAssign => target_ty.is_numeric() && *target_ty == val_info.ty,
            AssignOp::BitAndAssign
            | AssignOp::BitOrAssign
            | AssignOp::BitXorAssign
            | AssignOp::ShlAssign
            | AssignOp::ShrAssign => target_ty.is_int() && *target_ty == val_info.ty,
            AssignOp::Assign => true,
        };
        if !valid {
            let message = format!("cannot apply `{}` to `{target_ty}` and `{}`", op.as_str(), val_info.ty);
            let found = Diagnostic::error(message, span).with_code("cannot-apply");
            if let Some((help, change)) = self.own_number(target, value, &val_info.ty) {
                self.take_back(target.span, &["not-mutable"]);
                self.report(Diagnostic { change, ..found.with_help(help) });
                return val_info;
            }
            if matches!(target_ty, Type::Ref { inner, .. } if inner.is_numeric()) && self.is_meant_behind(target_ty, &val_info.ty, value) {
                self.take_back(target.span, &["not-mutable"]);
                self.report(self.with_star(found, target, target_ty, &val_info.ty, value));
                return val_info;
            }
            // The variable keeps its type, so the value has to change.
            let fit = match op == AssignOp::AddAssign && *target_ty == Type::Str {
                true => self.add_to_text(target, &val_info.ty, value),
                false => self.to_fit(target_ty, &val_info.ty, value, Wanted::Here).filter(|_| target_ty.is_numeric()),
            };
            self.report(match fit {
                Some(fit) => fit.on(found),
                None => found.with_some_help(how_to_fit(target_ty, &val_info.ty)),
            });
        }
        val_info
    }

    // -------------------------------------------------------------------------
    // Type compatibility, coercions, and branch state merging
    // -------------------------------------------------------------------------

    pub(super) fn reject_unhandled_fallible(&mut self, ty: &Type, expr: &Expr) {
        if let Type::Fallible { .. } = ty {
            let found = self.unhandled_error(ty, expr);
            self.report(found);
            let after = self.remaining_scopes.last().and_then(|scope| if_let(scope.remaining));
            self.failed_condition = after.map(|(_, nested)| nested.span);
        }
    }

    /// Reports a value that is thrown away, if it is or has a task that can fail. Nobody could ever see its error.
    fn reject_lost_task(&mut self, ty: &Type, span: Span) {
        if let Some(err) = self.registry.error_of_task_in(ty) {
            self.report(taken::lost_error(err, span));
        }
    }

    /// Reports an expression that gives no value to use: its error wasn't handled, or it calls a
    /// function that returns nothing.
    pub(super) fn needs_value(&mut self, info: &mut ExprInfo, expr: &Expr) {
        self.reject_unhandled_fallible(&info.ty, expr);
        // One mistake is enough: what follows gets the value.
        if let Type::Fallible { ok, err } = &info.ty {
            // What follows a `try_recv` can still expect a `T?`.
            let has_none = **ok == Type::Void || self.is_not_received(err);
            info.ty = if has_none { Type::Error } else { (**ok).clone() };
        }
        if info.ty != Type::Void {
            return;
        }
        let found = self.gives_nothing(expr);
        self.report(found);
        info.ty = Type::Error;
    }

    /// Reports a value that can be `none`, where nothing says what else it could be.
    pub(super) fn reject_open_none(&mut self, ty: &Type, span: Span, help: &str) {
        if matches!(ty.behind_pointers(), Type::Optional(inner) if has_unknown_ty(inner)) {
            let found = Diagnostic::error(OPEN_NONE, span).with_code("cannot-infer");
            self.report(found.with_help(help));
        }
    }

    pub(super) fn finalize_inferred_type(&mut self, ty: &Type, span: Span) -> Type {
        match ty {
            Type::List(inner) if **inner == Type::Unknown => {
                self.report(self.open_type("nothing says what this `[]` will hold", "[int]", "[]", span));
                Type::Error
            }
            Type::Map(k, v) if **k == Type::Unknown || **v == Type::Unknown => {
                self.report(self.open_type("nothing says what this `[:]` will hold", "[str: int]", "[:]", span));
                Type::Error
            }
            Type::Optional(inner) if **inner == Type::Unknown => {
                self.report(self.open_type(OPEN_NONE, "int?", "none", span));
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
    pub(super) fn check_assignable_type(&mut self, expected: &Type, actual: &mut ExprInfo, span: Span) -> Type {
        self.check_type(expected, actual, None, span, Wanted::Here)
    }

    /// The same for a `value` that is written there.
    pub(super) fn check_value_type(&mut self, expected: &Type, actual: &mut ExprInfo, value: &'a Expr) -> Type {
        self.check_type(expected, actual, Some(value), value.span, Wanted::Here)
    }

    /// The same for a `value` that has to have the type of a parameter or of the result.
    pub(super) fn check_type_for(&mut self, expected: &Type, actual: &mut ExprInfo, value: &'a Expr, wanted: Wanted) -> Type {
        self.check_type(expected, actual, Some(value), value.span, wanted)
    }

    fn check_type(
        &mut self,
        expected: &Type,
        actual: &mut ExprInfo,
        value: Option<&'a Expr>,
        span: Span,
        wanted: Wanted,
    ) -> Type {
        if is_assignable(self.registry, expected, &actual.ty) {
            self.becomes_closure(expected, actual, span);
            // A `&mut` can become a `&` here.
            if *expected != actual.ty {
                self.add_new_views(expected, &mut actual.borrowed_vars);
            }
            return expected.clone();
        }
        if wants_json(expected) && value.is_some_and(|value| self.becomes_json(expected, actual, value)) {
            return expected.clone();
        }
        let after = ExprInfo {
            diverges: actual.diverges,
            ..ExprInfo::error()
        };
        let actual = std::mem::replace(actual, after);
        // `&mut make()` where the value itself is needed is one mistake, and not also a `&mut` that can't be there.
        if matches!(&actual.ty, Type::Ref { inner, mutable: true } if **inner == *expected)
            && value.is_some_and(|value| matches!(value.kind, ExprKind::Unary { op: UnaryOp::RefMut, .. }))
        {
            self.take_back(span, &[CHANGED_TEMPORARY, "not-mutable", "read-only-borrow"]);
        }
        // `&mut user` for the `user` of a loop, which is a `&User`: that it can't change is the whole mistake.
        if self.kind != BodyKind::Alone
            && let (Type::Ref { mutable: true, inner: wanted }, Type::Ref { mutable: true, inner: given }) = (expected, &actual.ty)
            && matches!(&**given, Type::Ref { mutable: false, inner } if inner == wanted)
            && self.diagnostics.iter().any(|d| d.span == span && d.code == Some("not-mutable"))
        {
            return Type::Error;
        }
        let found = self.wrong_type(expected, &actual, value, span, wanted);
        self.report(found);
        Type::Error
    }

    /// The value of an `if`, a `when` or a `?` with the branches `a` and `b`. `expected` is the type that is
    /// wanted there, if that is known.
    pub(super) fn merge_branch_expr_infos(
        &mut self,
        mut a: ExprInfo,
        mut b: ExprInfo,
        expected: Option<&Type>,
        span: Span,
    ) -> ExprInfo {
        if a.diverges {
            return b;
        }
        if b.diverges {
            return a;
        }
        if a.ty.is_error() || b.ty.is_error() {
            return ExprInfo::error();
        }
        // At the end of a closure, this is a statement if a branch has no value. Then the closure gives nothing.
        if self.gives_nothing_yet() && (a.ty == Type::Void) != (b.ty == Type::Void) {
            return if a.ty == Type::Void { a } else { b };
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
        } else if let Some(ty) = self.pointer_for_both(&a.ty, &b.ty, expected) {
            ty.clone()
        } else {
            let is_last = self.is_at_the_end(span);
            let found = Diagnostic::error(format!("branch types do not match: `{}` vs `{}`", a.ty, b.ty), span)
                .with_code("branch-types")
                .with_some_help(is_last.then_some("if the closure gives nothing, write `return` after this"));
            self.report(found);
            return ExprInfo::error();
        };

        for branch in [&mut a, &mut b] {
            self.becomes_closure(&ty, branch, span);
        }
        for branch in [&mut a, &mut b] {
            if branch.ty != ty {
                self.add_new_views(&ty, &mut branch.borrowed_vars);
            }
        }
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
            gives: None,
            temp: None,
        }
    }

    /// A type of a pointer or a function that both `a` and `b` can be used as, like `&[int]` for a `&[int; 2]`
    /// and a `&mut [int]`.
    fn pointer_for_both<'t>(&self, a: &'t Type, b: &'t Type, expected: Option<&'t Type>) -> Option<&'t Type> {
        let can_be_shared = |ty: &Type| {
            let pointer = match ty {
                Type::Optional(inner) => inner,
                _ => ty,
            };
            matches!(pointer, Type::StrView | Type::Ref { mutable: false, .. } | Type::Fn(_))
        };
        let fits = |ty: &&Type| [a, b].iter().all(|branch| is_assignable(self.registry, ty, branch));
        expected.into_iter().chain([a, b]).filter(|ty| can_be_shared(ty)).find(fits)
    }

    pub(super) fn snapshot_vars(&self) -> Vec<SharedVar> {
        self.vars.clone()
    }

    /// Makes the variables what they are in `snap`. The ones that came later are gone.
    pub(super) fn restore_vars(&mut self, snap: Vec<SharedVar>) {
        let n = snap.len().min(self.vars.len());
        self.vars.truncate(n);
        for (dst, src) in self.vars.iter_mut().zip(snap) {
            *dst = src;
        }
        cut_vars(&mut self.vars, n);
        debug_assert!(self.all_are_there(), "a lock names a variable that isn't there any more");
    }

    pub(super) fn merge_two_branches(
        &mut self,
        base_len: usize,
        mut after_then: Vec<SharedVar>,
        then_div: bool,
        mut after_else: Vec<SharedVar>,
        else_div: bool,
    ) {
        cut_vars(&mut after_then, base_len);
        cut_vars(&mut after_else, base_len);
        if then_div && !else_div {
            self.restore_vars(after_else);
            return;
        }
        if else_div && !then_div {
            self.restore_vars(after_then);
            return;
        }
        if then_div && else_div {
            return;
        }
        cut_vars(&mut self.vars, base_len);
        let n = self.vars.len().min(after_then.len()).min(after_else.len());
        for i in 0..n {
            let t = &after_then[i];
            let e = &after_else[i];
            if self.vars[i].is_same(t) && t.stays_as(e) {
                continue;
            }
            self.vars[i].start_moves_as(t);
            merge_moves(&mut self.vars[i], e);
            self.vars[i].value_depth = t.value_depth.max(e.value_depth);
            self.vars[i].write_depth = t.write_depth.min(e.write_depth);
            let mut borrows = t.holds_borrows.clone();
            borrows.extend(e.holds_borrows.iter().cloned());
            dedup_borrows(&mut borrows);
            self.vars[i].holds_borrows = borrows;
            let mut stored = t.stored.clone();
            stored.add_all(&e.stored, n);
            self.vars[i].stored = stored;
        }
    }

    pub(super) fn merge_many_branches(&mut self, snap: Vec<SharedVar>, mut states: Vec<(Vec<SharedVar>, bool)>) {
        states.iter_mut().for_each(|(state, _)| cut_vars(state, snap.len()));
        let live: Vec<&Vec<SharedVar>> = states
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
            if live.iter().all(|state| self.vars[i].stays_as(&state[i])) {
                continue;
            }
            self.vars[i].start_moves_as(&live[0][i]);
            let mut depth = live[0][i].value_depth;
            let mut wdepth = live[0][i].write_depth;
            let mut borrows = live[0][i].holds_borrows.clone();
            let mut stored = live[0][i].stored.clone();
            for other in &live[1..] {
                merge_moves(&mut self.vars[i], &other[i]);
                depth = depth.max(other[i].value_depth);
                wdepth = wdepth.min(other[i].write_depth);
                borrows.extend(other[i].holds_borrows.iter().cloned());
                stored.add_all(&other[i].stored, base_len);
            }
            self.vars[i].stored = stored;
            dedup_borrows(&mut borrows);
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
        (Type::CPtr { mutable: false, inner }, Type::CPtr { inner: actual, .. }) => inner == actual,
        (Type::Optional(inner), Type::CPtr { .. }) => is_assignable(registry, inner, actual),
        (Type::Optional(inner), act) if **inner == *act => true,
        (Type::Ref { mutable: false, inner }, Type::Ref { inner: actual, .. }) if inner.as_fn().is_none() => match (&**inner, &**actual) {
            // All of a fixed array, as a `&[T]`.
            (Type::List(item), Type::Array(of, _)) => item == of,
            _ => inner == actual,
        },
        (Type::Optional(inner), Type::Ref { .. }) if matches!(**inner, Type::Ref { mutable: false, .. }) => {
            is_assignable(registry, inner, actual)
        }
        (Type::Optional(inner), Type::Ref { .. } | Type::Fn(_)) if inner.as_closure().is_some() => {
            is_assignable(registry, inner, actual)
        }
        (Type::StrView, Type::Ref { inner, .. }) => **inner == Type::Str,
        (Type::Ref { mutable, inner }, Type::Ref { mutable: from, inner: actual }) => match (&**inner, &**actual) {
            // A closure that changes something can't be copied, so it is no `&fn`. Behind any other pointer, there is a
            // variable with a function.
            (Type::Fn(expected), Type::Fn(actual)) if expected.is_closure => {
                (*mutable || !*from || !actual.is_closure) && registry.fn_fits(expected, actual)
            }
            _ => !*mutable && inner == actual,
        },
        (Type::Ref { inner, .. }, Type::Fn(actual)) => {
            matches!(&**inner, Type::Fn(expected) if expected.is_closure && registry.fn_fits(expected, actual))
        }
        (Type::Fn(expected), Type::Fn(actual)) => registry.fn_fits(expected, actual),
        (Type::Optional(inner), Type::Fn(actual)) => {
            matches!(&**inner, Type::Fn(expected) if registry.fn_fits(expected, actual))
        }
        _ => false,
    }
}
