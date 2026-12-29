//! Loops that read or write several bytes as one number: one check before the loop instead of one for each number.
//!
//! 1. `while end - at >= 8 { data.read_u64_le(at) ...; at += 8 }`, also with `at + 8 <= end` or `8 + at <= end`. The condition says that 8
//!    bytes are there, so `0 <= at`, `at <= end` and `end <= data.len()` are enough.
//! 2. `for k in 0..n { data.read_u64_le(from + k * 8 + 4) ... }`. The last round reads the furthest.
//!
//! If a check fails, the ordinary loop runs, which checks each number and stops where it always did.

use super::*;
use crate::ast::{Node, in_block};

/// Larger steps, places and widths than this aren't worth a fast loop, and smaller ones can't overflow here.
const MOST: u128 = 1 << 31;

/// `base + it * step + offset`, in any order. `it` is the variable of the loop, and `base` another one.
#[derive(Default)]
struct Position<'a> {
    base: Option<&'a str>,
    step: u128,
    offset: u128,
}

/// `data.read_u64_le(position)`, or `data[position]` with one byte.
struct Access<'a> {
    data: &'a str,
    position: Position<'a>,
    bytes: u128,
}

/// What form 2 needs for `data`: in the round `k`, everything between `base + k * step` and `reach` bytes after it.
#[derive(Clone)]
pub(super) struct ScaledReq {
    data: LocalId,
    base: Option<LocalId>,
    step: u128,
    reach: u128,
}

/// A loop of form 1.
struct WindowLoop<'a> {
    at: LocalId,
    int: IntType,
    end: &'a Expr,
    /// So many bytes from `at` on are there in every round.
    window: u128,
    step: u128,
    data: Vec<LocalId>,
}

/// The numbers in `expr`, if it is a sum of them. `is_it` says if a name is the variable of the loop.
fn position_of<'a>(expr: &'a Expr, is_it: &dyn Fn(&str) -> bool) -> Option<Position<'a>> {
    fn add<'a>(expr: &'a Expr, is_it: &dyn Fn(&str) -> bool, to: &mut Position<'a>) -> bool {
        match &expr.kind {
            ExprKind::Literal(Literal::Int { value, .. }) => {
                to.offset = to.offset.saturating_add(*value);
                true
            }
            ExprKind::Ident(name) if is_it(name) => std::mem::replace(&mut to.step, 1) == 0,
            ExprKind::Ident(name) => to.base.replace(name).is_none(),
            ExprKind::Binary { op: BinaryOp::Add, left, right } => add(left, is_it, to) && add(right, is_it, to),
            ExprKind::Binary { op: BinaryOp::Mul, left, right } => match (&left.kind, &right.kind) {
                (ExprKind::Ident(name), ExprKind::Literal(Literal::Int { value, .. }))
                | (ExprKind::Literal(Literal::Int { value, .. }), ExprKind::Ident(name))
                    if is_it(name) =>
                {
                    std::mem::replace(&mut to.step, *value) == 0
                }
                _ => false,
            },
            _ => false,
        }
    }
    let mut found = Position::default();
    let is_sum = add(expr, is_it, &mut found);
    (is_sum && (1..MOST).contains(&found.step) && found.offset < MOST).then_some(found)
}

/// What `body` reads and writes at places that depend on the variable `name`. Empty if it is only single bytes: these
/// have their own checks before a loop.
fn accesses<'a>(body: &'a Block, name: &str) -> Vec<Access<'a>> {
    let mut found = Vec::new();
    in_block(body, &mut |node| {
        let Node::Expr(expr) = node else { return };
        let (object, place, bytes) = match &expr.kind {
            ExprKind::Index { object, index } => (object, &**index, 1),
            ExprKind::Call { callee, args } => {
                let ExprKind::Field { object, field } = &callee.kind else { return };
                let (Some(op), Some(place)) = (NumberOp::method(&field.name), args.first()) else { return };
                (object, &place.value, op.bytes() as u128)
            }
            _ => return,
        };
        if let Some(data) = unwrap_derefs_ident(object)
            && let Some(position) = position_of(place, &|n| n == name)
        {
            found.push(Access { data, position, bytes });
        }
    });
    if found.iter().all(|access| access.bytes == 1) {
        found.clear();
    }
    found
}

/// `end - at >= 8`, `at + 8 <= end` or `8 + at <= end`: the name `at`, the `end`, and 8.
fn window_of(cond: &Expr) -> Option<(&str, &Expr, u128)> {
    let ExprKind::Binary { op, left, right } = &cond.kind else { return None };
    let (of, number, end) = match (op, &left.kind) {
        (BinaryOp::GtEq, ExprKind::Binary { op: BinaryOp::Sub, left: end, right: at }) => (at, right, end),
        (BinaryOp::LtEq, ExprKind::Binary { op: BinaryOp::Add, left: number, right: at })
            if matches!(number.kind, ExprKind::Literal(_)) =>
        {
            (at, number, right)
        }
        (BinaryOp::LtEq, ExprKind::Binary { op: BinaryOp::Add, left: at, right: number }) => (at, number, right),
        _ => return None,
    };
    match (&of.kind, &number.kind) {
        (ExprKind::Ident(at), ExprKind::Literal(Literal::Int { value, .. })) => Some((at, end, *value)),
        _ => None,
    }
}

/// The numbers that are large enough for every place in a list.
fn is_wide(int: IntType) -> bool {
    matches!(int, IntType::I64 | IntType::Isize | IntType::U64 | IntType::Usize)
}

impl<'a> FnLowerer<'a> {
    /// The local `name`, if it is a list or an array of `u8` that keeps its length in `body`.
    fn steady_bytes(&self, name: &str, body: &Block) -> Option<LocalId> {
        let (id, _) = self.lookup_var(name)?;
        let of = match &self.locals[id].ty {
            Type::Ref { inner, .. } => inner,
            ty => ty,
        };
        let (Type::List(item) | Type::Array(item, _)) = of else { return None };
        let is_steady = matches!(of, Type::Array(..)) || !block_may_mutate_var(body, name);
        (**item == Type::Int(IntType::U8) && is_steady && !block_shadows_var(body, name)).then_some(id)
    }

    /// The local `name` of the type `ty`, if nothing in `body` gives it another value.
    fn steady_number(&self, name: &str, ty: &Type, body: &Block) -> Option<LocalId> {
        let (id, _) = self.lookup_var(name)?;
        let is_steady = !block_shadows_var(body, name) && !self.may_change(&body.stmts, name);
        (self.locals[id].ty == *ty && is_steady).then_some(id)
    }

    /// True if a check before the loop says that `bytes` bytes at `place` are in `data`.
    pub(super) fn is_checked_before(&self, data: LocalId, place: &Expr, bytes: usize) -> bool {
        let is_safe = |rule: &SafeIndexRule| {
            let (base, step, reach) = match rule.kind {
                SafeIndexKind::Window { bytes } => (None, 1, bytes),
                SafeIndexKind::Scaled { base, step, reach } => (base, step, reach),
                _ => return false,
            };
            let is_it = |name: &str| self.lookup_var(name).is_some_and(|(id, _)| id == rule.idx_var);
            rule.list_local == data
                && position_of(place, &is_it).is_some_and(|found| {
                    let found_base = found.base.map(|name| self.lookup_var(name).map(|(id, _)| id));
                    found_base == base.map(Some) && found.step == step && found.offset + bytes as u128 <= reach
                })
        };
        self.scopes.iter().any(|scope| scope.safe_indices.iter().any(is_safe))
    }

    /// What has to be checked before this loop with this `body`.
    pub(super) fn scaled_reqs(&self, counted: &Counted, int: IntType, body: &Block) -> Vec<ScaledReq> {
        let name = &counted.binding.name;
        // In the body, this name is the item and not what it was before the loop.
        let is_item = |name: &str| counted.item.as_ref().is_some_and(|item| item.name.name == name);
        let mut reqs: Vec<ScaledReq> = Vec::new();
        if !is_wide(int) {
            return reqs;
        }
        for Access { data, position, bytes } in accesses(body, name) {
            if is_item(data) || position.base.is_some_and(is_item) {
                continue;
            }
            let Some(data) = self.steady_bytes(data, body) else { continue };
            let base = match position.base {
                None => None,
                Some(base) => match self.steady_number(base, &Type::Int(int), body) {
                    Some(base) => Some(base),
                    None => continue,
                },
            };
            let (step, reach) = (position.step, position.offset + bytes);
            let is_same = |req: &&mut ScaledReq| (req.data, req.base, req.step) == (data, base, step);
            if let Some(req) = reqs.iter_mut().find(is_same) {
                req.reach = req.reach.max(reach);
            } else if reqs.len() < 8 {
                reqs.push(ScaledReq { data, base, step, reach });
            }
        }
        reqs
    }

    pub(super) fn scaled_rules(idx_var: LocalId, reqs: &[ScaledReq]) -> impl Iterator<Item = SafeIndexRule> {
        reqs.iter().map(move |req| SafeIndexRule {
            idx_var,
            list_local: req.data,
            kind: SafeIndexKind::Scaled { base: req.base, step: req.step, reach: req.reach },
        })
    }

    /// Goes to `slow_bb` unless `base + (end - 1) * step + reach <= data.len()` for each of them. `end` is above 0.
    pub(super) fn check_scaled(&mut self, reqs: &[ScaledReq], int: IntType, end: LocalId, slow_bb: BlockId) {
        for req in reqs {
            // Every number here is at least 0, and what is left gets smaller, so nothing overflows.
            let len = self.length_of(req.data);
            let reach = self.size(req.reach);
            self.go_on_if(BinaryOp::LtEq, reach, len, slow_bb);
            let mut left = self.compute(BinaryOp::Sub, len, reach);
            if let Some(base) = req.base {
                let base = self.not_negative(base, int, slow_bb);
                self.go_on_if(BinaryOp::LtEq, base, left, slow_bb);
                left = self.compute(BinaryOp::Sub, left, base);
            }
            let step = self.size(req.step);
            let rounds = self.compute(BinaryOp::Div, left, step);
            let one = self.size(1);
            let last = self.compute(BinaryOp::Sub, end, one);
            self.go_on_if(BinaryOp::LtEq, last, rounds, slow_bb);
        }
    }

    fn window_loop<'b>(&self, cond: &'b Expr, body: &'b Block) -> Option<WindowLoop<'b>> {
        let (name, end, window) = window_of(cond)?;
        let (last, before) = body.stmts.split_last()?;
        let StmtKind::Assign { target, op: AssignOp::AddAssign, value } = &last.kind else { return None };
        let (ExprKind::Ident(moved), ExprKind::Literal(Literal::Int { value: step, .. })) = (&target.kind, &value.kind) else {
            return None;
        };
        let (at, _) = self.lookup_var(name)?;
        let Type::Int(int) = self.locals[at].ty else { return None };
        let fits = moved == name && is_wide(int) && (1..=window).contains(step) && window < MOST;
        let is_small = !block_has_loops(body) && block_stmt_count(body) <= 32;
        let only_moves_last = !self.may_change(before, name) && !block_shadows_var(body, name);
        if !fits || !is_small || !only_moves_last || !self.is_steady_end(end, name, body) {
            return None;
        }
        // It would jump over `at += 8`.
        let mut has_continue = false;
        in_block(body, &mut |node| has_continue |= matches!(node, Node::Stmt(Stmt { kind: StmtKind::Continue, .. })));
        if has_continue {
            return None;
        }
        let mut data = Vec::new();
        for access in accesses(body, name) {
            let is_inside = access.position.base.is_none() && access.position.step == 1;
            if is_inside
                && access.position.offset + access.bytes <= window
                && data.len() < 8
                && let Some(id) = self.steady_bytes(access.data, body)
                && !data.contains(&id)
            {
                data.push(id);
            }
        }
        (!data.is_empty()).then_some(WindowLoop { at, int, end, window, step: *step, data })
    }

    /// True if `end` is a variable, a number or the length of a list, and nothing in `body` changes it.
    fn is_steady_end(&self, end: &Expr, at: &str, body: &Block) -> bool {
        match &end.kind {
            ExprKind::Literal(_) => true,
            ExprKind::Ident(name) => name != at && !block_shadows_var(body, name) && !self.may_change(&body.stmts, name),
            ExprKind::Cast { expr, .. } => self.is_steady_end(expr, at, body),
            ExprKind::Call { callee, args } => {
                let ExprKind::Field { object, field } = &callee.kind else { return false };
                let is_len = field.name == "len" && args.is_empty();
                is_len && unwrap_derefs_ident(object).is_some_and(|name| self.steady_bytes(name, body).is_some())
            }
            _ => false,
        }
    }

    /// Form 1. False if this is another loop.
    pub(super) fn lower_window_loop(&mut self, cond: &Expr, body: &Block) -> bool {
        let Some(WindowLoop { at, int, end, window, step, data }) = self.window_loop(cond, body) else {
            return false;
        };
        let Some(end) = self.lower_expr(end, Some(&Type::Int(int))) else { return false };
        if self.locals[end].ty != Type::Int(int) {
            return false;
        }
        let (slow_bb, exit_bb) = (self.new_block(), self.new_block());
        let from = self.not_negative(at, int, slow_bb);
        self.go_on_if(BinaryOp::LtEq, at, end, slow_bb);
        let end = self.as_size(end, int);
        for &id in &data {
            let len = self.length_of(id);
            self.go_on_if(BinaryOp::LtEq, end, len, slow_bb);
        }
        // Without a first round, there is nothing to do. Only now is that sure: next to the largest number, `at + 8` can
        // be below `end` because it overflows.
        let bytes = self.compute(BinaryOp::Sub, end, from);
        let window_size = self.size(window);
        self.go_on_if(BinaryOp::GtEq, bytes, window_size, exit_bb);
        // clang only works on several rounds at once if their number is known before the loop.
        let more = self.compute(BinaryOp::Sub, bytes, window_size);
        let step = self.size(step);
        let more = self.compute(BinaryOp::Div, more, step);
        let one = self.size(1);
        let rounds = self.compute(BinaryOp::Add, more, one);
        let round = self.zero("_round");

        let preheader = self.new_block();
        self.terminate(IrTerm::Jump(preheader));
        let first_block = self.blocks.len();
        let (body_bb, step_bb) = (self.new_block(), self.new_block());
        self.switch_to(preheader);
        self.terminate(IrTerm::Jump(body_bb));

        self.switch_to(body_bb);
        let scope_idx = self.scopes.len();
        self.push_scope();
        let rules = data.iter().map(|&list_local| {
            SafeIndexRule { idx_var: at, list_local, kind: SafeIndexKind::Window { bytes: window } }
        });
        self.scopes.last_mut().unwrap().safe_indices.extend(rules);
        self.loops.push(LoopTargets { continue_bb: step_bb, break_bb: exit_bb, scope_idx, is_left: false });
        self.lower_stmts(&body.stmts);
        self.loops.pop();
        self.pop_scope();
        if !self.terminated {
            self.terminate(IrTerm::Jump(step_bb));
        }

        self.switch_to(step_bb);
        self.emit_range_loop_post_step((round, rounds, false), &Type::Int(IntType::Usize), IntType::Usize, body_bb, exit_bb);
        self.loop_regions.push(IrLoopRegion {
            preheader,
            body_blocks: (first_block..self.blocks.len()).collect(),
            body_entry: body_bb,
            step_bb,
            exit_bb,
            idx_local: round,
        });

        self.switch_to(slow_bb);
        self.lower_plain_while(cond, body, Some(exit_bb));
        self.switch_to(exit_bb);
        true
    }

    pub(super) fn size(&mut self, value: u128) -> LocalId {
        let dst = self.new_local("_size", Type::Int(IntType::Usize));
        self.emit(IrInst::Const { dst, value: IrConst::Int(value, false, IntType::Usize) });
        dst
    }

    /// A calculation with sizes that can't overflow.
    pub(super) fn compute(&mut self, op: BinaryOp, left: LocalId, right: LocalId) -> LocalId {
        let dst = self.new_local("_size", Type::Int(IntType::Usize));
        self.emit(IrInst::Binary { dst, op, left, right, at: Span::default() });
        dst
    }

    pub(super) fn go_on_if(&mut self, op: BinaryOp, left: LocalId, right: LocalId, other_bb: BlockId) {
        let cond = self.new_local("_gok", Type::Bool);
        self.emit(IrInst::Binary { dst: cond, op, left, right, at: Span::default() });
        self.emit_guard_check(cond, other_bb);
    }

    pub(super) fn as_size(&mut self, value: LocalId, int: IntType) -> LocalId {
        if int == IntType::Usize {
            return value;
        }
        let dst = self.new_local("_size", Type::Int(IntType::Usize));
        self.emit(IrInst::Cast { dst, val: value, to: Type::Int(IntType::Usize) });
        dst
    }

    /// `value` as a size. Goes to `slow_bb` if it is below 0.
    pub(super) fn not_negative(&mut self, value: LocalId, int: IntType, slow_bb: BlockId) -> LocalId {
        if int.is_signed() {
            let zero = self.new_local("_zero", Type::Int(int));
            self.emit(IrInst::Const { dst: zero, value: IrConst::Int(0, false, int) });
            self.go_on_if(BinaryOp::GtEq, value, zero, slow_bb);
        }
        self.as_size(value, int)
    }

    pub(super) fn length_of(&mut self, bytes: LocalId) -> LocalId {
        let (of, is_ref) = match &self.locals[bytes].ty {
            Type::Ref { inner, .. } => (&**inner, true),
            ty => (ty, false),
        };
        let elem_ty = match of {
            Type::Array(_, len) => return self.size(*len as u128),
            Type::List(item) => (**item).clone(),
            _ => unreachable!("only lists and arrays have a length here"),
        };
        let dst = self.new_local("_glen", Type::Int(IntType::Usize));
        self.emit(IrInst::ListLen { dst, list: bytes, elem_ty, is_ref });
        dst
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::lower_src;

    /// How many numbers and bytes in `body` are read or written without a check of their own, once in the fast loop, and how
    /// many have one there or in the ordinary loop.
    fn unchecked_and_checked(body: &str) -> (usize, usize) {
        let src = format!(
            "fn f(data: &mut [u8], other: &[u8], from: int, end: int) -> u64 {{\n    let mut sum = 0u64\n    let mut at = from\n    \
             {body}\n    return sum ^ at as u64\n}}\n\nfn g(n: u64) -> u64 {{ return n }}\n\nfn move_on(n: &mut int) {{ *n += 1 }}\n\n\
             trait Step {{\n    fn step(&mut self)\n    fn look(&self) -> int\n}}\n\nimpl Step for int {{\n    fn step(&mut self) {{ *self += 1 }}\n    \
             fn look(&self) -> int {{ return *self }}\n}}\n\n\
             fn main() {{\n    let mut data = [1u8, 2, 3]\n    print(f(&mut data, &[1u8, 2], 0, 0), g(1))\n    let mut n = 0\n    move_on(&mut n)\n}}\n"
        );
        let ir = lower_src(&src).format_ir();
        let f = &ir[ir.find("fn f(").expect("f")..ir.find("fn g(").expect("g")];
        let all = f.matches("read_u").count() + f.matches("write_u").count();
        let unchecked = f.lines().filter(|l| l.contains("/*unchecked*/") && (l.contains("read_u") || l.contains("write_u"))).count();
        (unchecked, all - unchecked)
    }

    #[test]
    fn loops_with_one_check() {
        for body in [
            "while end - at >= 8 { sum ^= data.read_u64_le(at); at += 8 }",
            "while at + 8 <= end { sum ^= data.read_u64_le(at); at += 8 }",
            "while 8 + at <= end { sum ^= data.read_u64_le(at); at += 8 }",
            "while at + 8 <= data.len() as int { data.write_u64_le(at, sum); at += 8 }",
            "while end - at >= 8 { sum ^= data.read_u32_le(at + 4) as u64; at += 8 }",
            "while end - at >= 8 { sum ^= data.read_u64_le(at); at += 1 }",
            "while end - at >= 8 { if sum == 3 { break }; sum ^= data.read_u64_le(at); at += 8 }",
            "while end - at >= 8 { if sum == 3 { return 1 }; sum ^= g(data.read_u64_le(at)); at += 8 }",
            "for k in 0..end { sum ^= data.read_u64_le(k * 8) }",
            "for k in 0..end { sum ^= data.read_u64_le(from + k * 8) }",
            "for k in from..end { sum ^= data.read_u16_le(2 * k + from + 3) as u64 }",
            // Methods that only read a number.
            "while end - at >= 8 { sum ^= data.read_u64_le(at) + at.abs() as u64 + end.look() as u64; at += 8 }",
            "for k in 0..end { sum ^= data.read_u64_le(from + k * 8) + from.look() as u64 + from.min(k) as u64 }",
        ] {
            assert_eq!(unchecked_and_checked(body), (1, 1), "{body}");
        }
        let two = "while end - at >= 4 { data.write_u32_le(at, other.read_u32_le(at)); at += 4 }";
        assert_eq!(unchecked_and_checked(two), (2, 2));
    }

    #[test]
    fn loops_with_a_check_for_each_number() {
        for (body, checked) in [
            // More bytes than the condition promises, or than are left after a step.
            ("while end - at >= 4 { sum ^= data.read_u64_le(at); at += 4 }", 1),
            ("while end - at >= 8 { sum ^= data.read_u64_le(at + 1); at += 8 }", 1),
            ("while end - at >= 4 { sum ^= data.read_u32_le(at) as u64; at += 8 }", 1),
            // `at` or `end` changes somewhere else.
            ("while end - at >= 8 { if sum == 3 { at += 1 }; sum ^= data.read_u64_le(at); at += 8 }", 1),
            ("while end - at >= 8 { at += 8; sum ^= data.read_u64_le(at) }", 1),
            ("let mut to = end; while to - at >= 8 { sum ^= data.read_u64_le(at); to -= 1; at += 8 }", 1),
            ("while end - at >= 8 { if sum == 3 { continue }; sum ^= data.read_u64_le(at); at += 8 }", 1),
            ("let mut step = 8; while end - at >= 8 { sum ^= data.read_u64_le(at); at += step; step += 0 }", 1),
            ("while end - at >= 8 { sum ^= data.read_u64_le(at); at -= 8 }", 1),
            ("while end - at >= 8 { move_on(&mut at); sum ^= data.read_u64_le(at); at += 8 }", 1),
            ("let mut to = end; while to - at >= 8 { move_on(&mut to); sum ^= data.read_u64_le(at); at += 8 }", 1),
            ("for k in 0..end { move_on(&mut at); sum ^= data.read_u64_le(at + k * 8) }", 1),
            ("while end - at >= 8 { at.step(); sum ^= data.read_u64_le(at); at += 8 }", 1),
            ("let mut to = end; while to - at >= 8 { sum ^= data.read_u64_le(at); to.step(); at += 8 }", 1),
            ("for k in 0..end { sum ^= data.read_u64_le(at + k * 8); at.step() }", 1),
            // The list gets another length, or the name is another list.
            ("while end - at >= 8 { data.push(1); sum ^= data.read_u64_le(at); at += 8 }", 1),
            ("while end - at >= 8 { let data = [1u8, 2]; sum ^= data.read_u64_le(at); at += 8 }", 1),
            ("while end - at >= 8 { let at = 5; sum ^= data.read_u64_le(at) }", 1),
            // Not one of the forms.
            ("while end - at > 8 { sum ^= data.read_u64_le(at); at += 8 }", 1),
            ("while at < end { sum ^= data.read_u64_le(at); at += 8 }", 1),
            ("while end - at >= 8 { for i in 0..2 { sum ^= data.read_u64_le(at) + i as u64 }; at += 8 }", 1),
            ("for k in 0..end { sum ^= data.read_u64_le(from - k * 8) }", 1),
            ("for k in 0..end { sum ^= data.read_u64_le(k * from) }", 1),
            ("for k in 0..end { at += 1; sum ^= data.read_u64_le(at + k * 8) }", 1),
            ("for k in 0..end { sum ^= data.read_u64_le(k * 0) }", 1),
        ] {
            assert_eq!(unchecked_and_checked(body), (0, checked), "{body}");
        }
    }
}
