use super::*;

/// Which statements of a function mention a name, so that nobody has to look through all of them. That is
/// asked after each statement, for every variable that holds a pointer.
#[derive(Default)]
pub(super) struct Uses<'a> {
    /// Every statement, in the order of the text. One inside another comes after it.
    stmts: Vec<StmtAt>,
    blocks: Vec<BlockAt>,
    /// The numbers of the statements of the first block, then those of the second one, and so on.
    numbers: Vec<u32>,
    /// Where the statements of each block are in memory, in order, and the number of the block.
    addresses: Vec<(usize, u32)>,
    /// The numbers of the innermost statements around each use of a name, in order.
    names: HashMap<&'a str, Vec<u32>>,
}

struct StmtAt {
    /// The number of the block that it is in.
    block: u32,
    /// Which statement of that block it is.
    index: u32,
}

/// A block that isn't empty.
struct BlockAt {
    /// Where its statements begin in `numbers`.
    first: u32,
    len: u32,
    /// Which of its statements never gets to the next one.
    end: Option<u32>,
    /// The number of the statement around it.
    around: Option<u32>,
}

impl<'a> Uses<'a> {
    pub(super) fn of(body: &'a Block) -> Self {
        let mut uses = Uses::default();
        uses.add_block(body, None);
        // After the block of an `if`, its `else if` can go on with the statement around it.
        for numbers in uses.names.values_mut() {
            numbers.sort_unstable();
            numbers.dedup();
        }
        uses.addresses.sort_unstable();
        uses
    }

    /// The block that the statements are in, and which one of that block comes first.
    /// There is none if it isn't a part of the function that this is for.
    fn place(&self, stmts: &[Stmt]) -> Option<StmtAt> {
        let address = address(stmts.first()?);
        let after = self.addresses.partition_point(|(start, _)| *start <= address);
        let (start, block) = self.addresses[after.checked_sub(1)?];
        let index = (address - start) / size_of::<Stmt>();
        (index < self.blocks[block as usize].len as usize).then_some(StmtAt { block, index: index as u32 })
    }

    /// The first of `stmts` from `from` on that mentions `name`.
    fn next(&self, stmts: &[Stmt], from: usize, name: &str) -> Option<usize> {
        let rest = stmts.get(from..).filter(|rest| !rest.is_empty())?;
        let Some(StmtAt { block, index }) = self.place(rest) else {
            return Some(from);
        };
        let first = self.numbers[(self.blocks[block as usize].first + index) as usize];
        let numbers = self.names.get(name)?;
        let use_at = *numbers.get(numbers.partition_point(|number| *number < first))?;
        // The use can be deep inside one of the statements, or behind the block.
        let mut at = &self.stmts[use_at as usize];
        while at.block != block {
            at = &self.stmts[self.blocks[at.block as usize].around? as usize];
        }
        let found = from + (at.index - index) as usize;
        (found < stmts.len()).then_some(found)
    }

    /// The first of `stmts` that never gets to the next one, like a `return`.
    pub(super) fn end(&self, stmts: &[Stmt]) -> Option<usize> {
        let Some(StmtAt { block, index }) = self.place(stmts) else {
            return end_of(stmts);
        };
        let end = self.blocks[block as usize].end?.checked_sub(index)? as usize;
        (end < stmts.len()).then_some(end)
    }

    fn add_block(&mut self, block: &'a Block, around: Option<u32>) {
        let Some(start) = block.stmts.first() else {
            return;
        };
        let (first, len, number_of_block) = (self.numbers.len(), block.stmts.len(), self.blocks.len() as u32);
        let end = end_of(&block.stmts).map(|end| end as u32);
        self.blocks.push(BlockAt { first: first as u32, len: len as u32, end, around });
        self.addresses.push((address(start), number_of_block));
        self.numbers.resize(first + len, 0);
        for (index, stmt) in block.stmts.iter().enumerate() {
            let number = self.stmts.len() as u32;
            self.stmts.push(StmtAt { block: number_of_block, index: index as u32 });
            self.numbers[first + index] = number;
            match &stmt.kind {
                StmtKind::Let { name, value, .. } => {
                    self.add_name(&name.name, number);
                    self.add_expr(value, number);
                }
                StmtKind::Assign { target, value, .. } => {
                    self.add_expr(target, number);
                    self.add_expr(value, number);
                }
                StmtKind::Return(None) => {}
                StmtKind::Return(Some(e)) | StmtKind::Fail(e) | StmtKind::Expr { expr: e, .. } => self.add_expr(e, number),
                StmtKind::Break => self.add_name(BREAK, number),
                StmtKind::Continue => self.add_name(CONTINUE, number),
                StmtKind::While { cond: e, body } | StmtKind::For { iter: e, body, .. } => {
                    self.add_expr(e, number);
                    self.add_block(body, Some(number));
                }
            }
        }
    }

    fn add_name(&mut self, name: &'a str, number: u32) {
        self.names.entry(name).or_default().push(number);
    }

    /// Adds the names in an expression of the statement `number`.
    fn add_expr(&mut self, expr: &'a Expr, number: u32) {
        match &expr.kind {
            ExprKind::Ident(name) => self.add_name(name, number),
            ExprKind::Literal(_) => {}
            ExprKind::Format(parts) => parts.iter().for_each(|part| match part {
                FormatPart::Text(_) => {}
                FormatPart::Value { expr, .. } => self.add_expr(expr, number),
            }),
            ExprKind::List(xs) => xs.iter().for_each(|x| self.add_expr(x, number)),
            ExprKind::Map(entries) => entries.iter().for_each(|(k, v)| {
                self.add_expr(k, number);
                self.add_expr(v, number);
            }),
            ExprKind::ArrayRepeat { value: e, .. }
            | ExprKind::Unary { expr: e, .. }
            | ExprKind::Cast { expr: e, .. }
            | ExprKind::Field { object: e, .. }
            | ExprKind::TypeArgs { object: e, .. }
            | ExprKind::Try(e) => self.add_expr(e, number),
            ExprKind::Range { start, end, .. } => start.iter().chain(end).for_each(|e| self.add_expr(e, number)),
            ExprKind::Binary { left, right, .. }
            | ExprKind::Index { object: left, index: right }
            | ExprKind::ElseValue { expr: left, fallback: right } => {
                self.add_expr(left, number);
                self.add_expr(right, number);
            }
            ExprKind::Ternary { cond, then_expr, else_expr } => {
                [cond, then_expr, else_expr].into_iter().for_each(|e| self.add_expr(e, number));
            }
            ExprKind::Let { value, .. } => self.add_expr(value, number),
            ExprKind::If { cond, then_branch, else_branch } => {
                self.add_expr(cond, number);
                self.add_block(then_branch, Some(number));
                match else_branch.as_deref() {
                    None => {}
                    Some(ElseBranch::Block(block) | ElseBranch::Named(_, block)) => self.add_block(block, Some(number)),
                    Some(ElseBranch::If(e)) => self.add_expr(e, number),
                }
            }
            ExprKind::When { scrutinee, arms } => {
                self.add_expr(scrutinee, number);
                arms.iter().for_each(|arm| self.add_block(&arm.body, Some(number)));
            }
            ExprKind::Call { callee, args } => {
                self.add_expr(callee, number);
                args.iter().for_each(|arg| self.add_expr(&arg.value, number));
            }
            ExprKind::ElseBlock { expr, block, .. } => {
                self.add_expr(expr, number);
                self.add_block(block, Some(number));
            }
            ExprKind::Block(block) => self.add_block(block, Some(number)),
            ExprKind::Closure(closure) => self.add_block(&closure.body, Some(number)),
        }
    }
}

/// True if `expr` reads the variable `name`.
pub fn reads(expr: &Expr, name: &str) -> bool {
    Search::new(&Uses::default(), name, &[]).in_expr(expr).is_some()
}

/// The same for the statements of a block.
pub fn block_reads(block: &Block, name: &str) -> bool {
    stmts_read(&block.stmts, name)
}

pub fn stmts_read(stmts: &[Stmt], name: &str) -> bool {
    Search::new(&Uses::default(), name, &[]).in_stmts(stmts).is_some()
}

fn address(stmt: &Stmt) -> usize {
    std::ptr::from_ref(stmt) as usize
}

/// `Uses::end`, for any statements.
fn end_of(stmts: &[Stmt]) -> Option<usize> {
    stmts.iter().position(|stmt| match &stmt.kind {
        StmtKind::Return(_) | StmtKind::Fail(_) | StmtKind::Break | StmtKind::Continue => true,
        StmtKind::Expr { expr, .. } => has_no_end(expr),
        _ => false,
    })
}

/// True if every branch of `expr` leaves the block around it.
fn has_no_end(expr: &Expr) -> bool {
    let leaves = |block: &Block| end_of(&block.stmts).is_some();
    match &expr.kind {
        ExprKind::If { then_branch, else_branch, .. } => {
            leaves(then_branch)
                && match else_branch.as_deref() {
                    None => false,
                    Some(ElseBranch::Block(block) | ElseBranch::Named(_, block)) => leaves(block),
                    Some(ElseBranch::If(expr)) => has_no_end(expr),
                }
        }
        ExprKind::When { arms, .. } => !arms.is_empty() && arms.iter().all(|arm| leaves(&arm.body)),
        ExprKind::Block(block) => leaves(block),
        _ => false,
    }
}

/// What happens next to a variable's value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NextUse {
    /// Something reads it here.
    Read(Span),
    /// The value never gets past this statement: the variable gets a new one, or the block is left.
    Gone(usize),
    /// From this `let` on, the name means another variable.
    Hidden(usize),
    None,
}

/// Where a value can still go that never gets to the end of a block. What can run after one of these can
/// also run after the next one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Jump {
    /// Nowhere.
    Return,
    Break,
    Continue,
}

/// Looked up as names, these find any `break` or `continue` that leaves the statements.
const BREAK: &str = "break";
const CONTINUE: &str = "continue";

/// Looks for the next use of the variable `name`.
#[derive(Clone, Copy)]
pub(super) struct Search<'s> {
    pub(super) uses: &'s Uses<'s>,
    pub(super) name: &'s str,
    /// The parts that are over already, or on another branch.
    pub(super) skip: &'s [Span],
    /// Leaves out what comes after the value of this variable is gone.
    pub(super) until: Option<&'s str>,
}

impl<'s> Search<'s> {
    pub(super) fn new(uses: &'s Uses<'s>, name: &'s str, skip: &'s [Span]) -> Self {
        Search { uses, name, skip, until: None }
    }

    /// What the statements do first with the value that the variable has now.
    pub(super) fn next_use(&self, stmts: &[Stmt]) -> NextUse {
        let name = self.name;
        let gone = self.until.map(|until| Search::new(self.uses, until, self.skip).next_use(stmts));
        let (stmts, hidden) = match gone {
            Some(NextUse::Gone(at)) => (&stmts[..=at], None),
            Some(NextUse::Hidden(at)) => (stmts, Some(at)),
            // It is read before, but what comes after can still hide it.
            Some(NextUse::Read(_)) => (stmts, self.until.and_then(|until| hides(stmts, until))),
            _ => (stmts, None),
        };
        let end = self.uses.end(stmts);
        let can_run = end.map_or(stmts, |end| &stmts[..=end]);
        let mut next = 0;
        while let Some(i) = self.uses.next(can_run, next, name) {
            let stmt = &stmts[i];
            next = i + 1;
            let search = match hidden.is_some_and(|at| at < i) {
                true => Search { until: None, ..*self },
                false => *self,
            };
            let found = match &stmt.kind {
                StmtKind::Let { name: binding, value, .. } => {
                    let found = search.in_expr(value);
                    if found.is_none() && binding.name == name {
                        return NextUse::Hidden(i);
                    }
                    found
                }
                StmtKind::Assign { op, target, value } => {
                    let whole = matches!(&target.kind, ExprKind::Ident(n) if n == name);
                    if whole && *op == AssignOp::Assign && search.in_expr(value).is_none() {
                        return NextUse::Gone(i);
                    }
                    search.in_expr(target).or_else(|| search.in_expr(value))
                }
                StmtKind::Expr { expr, .. } => match search.in_expr(expr) {
                    None if search.is_gone_after(expr) => return NextUse::Gone(i),
                    found => found,
                },
                StmtKind::Return(Some(e)) | StmtKind::Fail(e) => search.in_expr(e),
                StmtKind::Return(None) => None,
                StmtKind::Break => (name == BREAK).then_some(stmt.span),
                StmtKind::Continue => (name == CONTINUE).then_some(stmt.span),
                // A `break` inside a loop only leaves that loop.
                StmtKind::While { cond, body } => {
                    search.in_expr(cond).or_else(|| search.in_block(body).filter(|_| !self.is_for_jump()))
                }
                StmtKind::For { binding, value, iter, body } => {
                    let binds = |name: &str| binding.name == name || value.as_ref().is_some_and(|v| v.name == name);
                    search.in_expr(iter).or_else(|| search.in_block(body).filter(|_| !binds(name) && !self.is_for_jump()))
                }
            };
            if let Some(span) = found {
                return NextUse::Read(span);
            }
        }
        end.map_or(NextUse::None, NextUse::Gone)
    }

    /// Where a `break` or a `continue` in the statements can take the value.
    /// `is_same` is false if the name means another variable in them.
    pub(super) fn jump(&self, stmts: &[Stmt], is_same: bool) -> Jump {
        let until = is_same.then_some(self.name);
        let has = |name| Search { name, until, ..*self }.in_stmts(stmts).is_some();
        match () {
            () if has(CONTINUE) => Jump::Continue,
            () if has(BREAK) => Jump::Break,
            () => Jump::Return,
        }
    }

    fn is_for_jump(&self) -> bool {
        [BREAK, CONTINUE].contains(&self.name)
    }

    /// True if no branch of `expr` lets the value get to what comes after it. None of them reads it.
    fn is_gone_after(&self, expr: &Expr) -> bool {
        let gone = |block: &Block| {
            !self.skip.contains(&block.span) && matches!(self.next_use(&block.stmts), NextUse::Gone(_))
        };
        match &expr.kind {
            ExprKind::If { cond, then_branch, else_branch } => {
                !names(cond, self.name)
                    && gone(then_branch)
                    && match else_branch.as_deref() {
                        None => false,
                        Some(ElseBranch::Block(block)) => gone(block),
                        Some(ElseBranch::Named(name, block)) => name.name != self.name && gone(block),
                        Some(ElseBranch::If(expr)) => self.is_gone_after(expr),
                    }
            }
            ExprKind::When { arms, .. } => !arms.is_empty() && arms.iter().all(|arm| !binds(arm, self.name) && gone(&arm.body)),
            ExprKind::Block(block) => gone(block),
            _ => false,
        }
    }

    pub(super) fn in_stmts(&self, stmts: &[Stmt]) -> Option<Span> {
        match self.next_use(stmts) {
            NextUse::Read(span) => Some(span),
            NextUse::Gone(_) | NextUse::Hidden(_) | NextUse::None => None,
        }
    }

    fn in_block(&self, block: &Block) -> Option<Span> {
        match self.skip.contains(&block.span) {
            true => None,
            false => self.in_stmts(&block.stmts),
        }
    }

    /// The first place in `expr` that reads the variable.
    pub(super) fn in_expr(&self, expr: &Expr) -> Option<Span> {
        if self.skip.contains(&expr.span) {
            return None;
        }
        let name = self.name;
        let read = |expr| self.in_expr(expr);
        let block_reads = |block| self.in_block(block);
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
            ExprKind::Range { start, end, .. } => start.iter().chain(end).find_map(|e| read(e)),
            ExprKind::Binary { left, right, .. }
            | ExprKind::Index { object: left, index: right }
            | ExprKind::ElseValue { expr: left, fallback: right } => read(left).or_else(|| read(right)),
            ExprKind::Ternary { cond, then_expr, else_expr } => {
                read(cond).or_else(|| read(then_expr)).or_else(|| read(else_expr))
            }
            ExprKind::Let { value, .. } => read(value),
            ExprKind::If { cond, then_branch, else_branch } => {
                let in_then = || {
                    let until = self.until.filter(|until| !names(cond, until));
                    let found = Search { until, ..*self }.in_block(then_branch);
                    found.filter(|_| !names(cond, name))
                };
                read(cond).or_else(in_then).or_else(|| match else_branch.as_deref()? {
                    ElseBranch::Block(b) => block_reads(b),
                    ElseBranch::Named(b, block) => {
                        let until = self.until.filter(|until| *until != b.name);
                        Search { until, ..*self }.in_block(block).filter(|_| b.name != name)
                    }
                    ElseBranch::If(e) => read(e),
                })
            }
            ExprKind::When { scrutinee, arms } => read(scrutinee).or_else(|| {
                arms.iter().find_map(|arm| {
                    let until = self.until.filter(|until| !binds(arm, until));
                    let found = Search { until, ..*self }.in_block(&arm.body);
                    found.filter(|_| !binds(arm, name))
                })
            }),
            ExprKind::Call { callee, args } => read(callee).or_else(|| args.iter().find_map(|a| read(&a.value))),
            ExprKind::ElseBlock { expr, binding, block } => {
                let binds = |name: &str| binding.as_ref().is_some_and(|b| b.name == name);
                let until = self.until.filter(|until| !binds(until));
                read(expr).or_else(|| Search { until, ..*self }.in_block(block).filter(|_| !binds(name)))
            }
            ExprKind::Block(b) => block_reads(b),
            // A `return` in it only leaves the closure, so nothing after it is left out.
            ExprKind::Closure(closure) => {
                let hides = closure.params.iter().any(|p| p.name.name == self.name);
                if hides { None } else { block_reads(&closure.body) }
            }
        }
    }
}

/// The first `let` in the statements that makes another variable with this name.
fn hides(stmts: &[Stmt], name: &str) -> Option<usize> {
    stmts.iter().position(|stmt| matches!(&stmt.kind, StmtKind::Let { name: binding, .. } if binding.name == name))
}

/// True if this is the condition of an `if let x = value { .. }` that makes a variable with this name.
fn names(cond: &Expr, name: &str) -> bool {
    matches!(&cond.kind, ExprKind::Let { name: binding, .. } if binding.name == name)
}

/// True if a pattern of the arm makes a variable with this name.
fn binds(arm: &WhenArm, name: &str) -> bool {
    let named = |p: &Pattern| matches!(p, Pattern::Variant { bindings, .. } if bindings.iter().any(|b| b.name == name));
    arm.patterns().any(named)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checker::tests::programs;
    use crate::{lexer, parser};

    /// The blocks directly inside a statement. The ones deeper in an expression are left out.
    fn inside(stmt: &Stmt) -> Vec<&Block> {
        match &stmt.kind {
            StmtKind::While { body, .. } | StmtKind::For { body, .. } => vec![body],
            StmtKind::Expr { expr, .. } | StmtKind::Let { value: expr, .. } => match &expr.kind {
                ExprKind::If { then_branch, else_branch, .. } => match else_branch.as_deref() {
                    Some(ElseBranch::Block(other) | ElseBranch::Named(_, other)) => vec![then_branch, other],
                    _ => vec![then_branch],
                },
                ExprKind::When { arms, .. } => arms.iter().map(|arm| &arm.body).collect(),
                ExprKind::ElseBlock { block, .. } | ExprKind::Block(block) => vec![block],
                _ => Vec::new(),
            },
            _ => Vec::new(),
        }
    }

    /// The first use after every statement is the same as when all statements are looked at.
    #[test]
    fn the_next_use_is_found() {
        let files = [
            include_str!("../../tests/programs/borrows_refused.txt"),
            include_str!("../../tests/programs/closing_run.txt"),
            include_str!("../../tests/programs/generics_run.txt"),
            include_str!("../../tests/programs/lengths_run.txt"),
            include_str!("../../tests/programs/loops_run.txt"),
            include_str!("../../tests/programs/struct_keys_run.txt"),
            include_str!("../../tests/programs/hashable_run.txt"),
            include_str!("../../tests/programs/equatable_run.txt"),
            include_str!("../../tests/programs/pointer_equality_run.txt"),
            include_str!("../../tests/programs/numbers_read_run.txt"),
            include_str!("../../tests/programs/defaults_run.txt"),
            include_str!("../../tests/programs/methods_run.txt"),
        ];
        let (mut read, mut gone) = (0, 0);
        for (name, src, _) in files.into_iter().flat_map(programs) {
            let Ok(program) = parser::parse(&lexer::lex(&src).expect("tokens")) else {
                continue;
            };
            let functions = program.items.iter().flat_map(|item| match item {
                Item::Fn(f) => std::slice::from_ref(f),
                Item::Struct(s) => &s.methods,
                Item::Enum(e) => &e.methods,
                _ => &[],
            });
            for f in functions {
                let uses = Uses::of(&f.body);
                let mut names: Vec<&str> = uses.names.keys().copied().collect();
                names.extend([BREAK, CONTINUE, "nothing"]);
                let mut blocks = vec![&f.body];
                while let Some(block) = blocks.pop() {
                    blocks.extend(block.stmts.iter().flat_map(inside));
                    let skip: Vec<Span> = blocks.last().map(|block| block.span).into_iter().collect();
                    for from in 0..=block.stmts.len() {
                        for name_used in &names {
                            let look = |uses| Search::new(uses, name_used, &skip).next_use(&block.stmts[from..]);
                            let found = look(&uses);
                            assert_eq!(found, look(&Uses::default()), "{name}: `{name_used}` in `{}`", f.key());
                            read += usize::from(matches!(found, NextUse::Read(_)));
                            gone += usize::from(matches!(found, NextUse::Gone(_)));
                        }
                    }
                }
            }
        }
        assert!(read > 10_000 && gone > 1_000, "{read} {gone}");
    }
}
