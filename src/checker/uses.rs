use super::*;

/// Which statements of a function mention a name, so that nobody has to look through all of them. That is
/// asked after each statement, for every variable that holds a pointer.
#[derive(Default)]
pub(super) struct Uses<'a> {
    /// Every statement, in the order of the text. One inside another comes after it.
    stmts: Vec<StmtAt>,
    /// The number of each statement in `stmts`, by its address.
    numbers: HashMap<usize, usize>,
    /// The numbers of the innermost statements around each use of a name, in order.
    names: HashMap<&'a str, Vec<usize>>,
}

struct StmtAt {
    /// The number of the first statement in the same block. No other block has the same one.
    block: usize,
    /// Which statement of that block it is.
    index: usize,
    /// The statement around that block.
    around: Option<usize>,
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
        uses
    }

    /// The first of `stmts` from `from` on that mentions `name`.
    fn next(&self, stmts: &[Stmt], from: usize, name: &str) -> Option<usize> {
        let stmt = stmts.get(from)?;
        let Some(&first) = self.numbers.get(&address(stmt)) else {
            // Not a part of the function that this is for.
            return Some(from);
        };
        let numbers = self.names.get(name)?;
        let mut at = *numbers.get(numbers.partition_point(|number| *number < first))?;
        // The use can be deep inside one of the statements, or behind the block.
        while self.stmts[at].block != self.stmts[first].block {
            at = self.stmts[at].around?;
        }
        let found = from + self.stmts[at].index - self.stmts[first].index;
        (found < stmts.len()).then_some(found)
    }

    fn add_block(&mut self, block: &'a Block, around: Option<usize>) {
        let first = self.stmts.len();
        for (index, stmt) in block.stmts.iter().enumerate() {
            let number = self.stmts.len();
            self.stmts.push(StmtAt { block: first, index, around });
            self.numbers.insert(address(stmt), number);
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
                StmtKind::Break | StmtKind::Continue => self.add_name(JUMP, number),
                StmtKind::While { cond: e, body } | StmtKind::For { iter: e, body, .. } => {
                    self.add_expr(e, number);
                    self.add_block(body, Some(number));
                }
            }
        }
    }

    fn add_name(&mut self, name: &'a str, number: usize) {
        self.names.entry(name).or_default().push(number);
    }

    /// Adds the names in an expression of the statement `number`.
    fn add_expr(&mut self, expr: &'a Expr, number: usize) {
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
            ExprKind::Range { start, end } => start.iter().chain(end).for_each(|e| self.add_expr(e, number)),
            ExprKind::Binary { left, right, .. }
            | ExprKind::Index { object: left, index: right }
            | ExprKind::ElseValue { expr: left, fallback: right } => {
                self.add_expr(left, number);
                self.add_expr(right, number);
            }
            ExprKind::Ternary { cond, then_expr, else_expr } => {
                [cond, then_expr, else_expr].into_iter().for_each(|e| self.add_expr(e, number));
            }
            ExprKind::If { cond, then_branch, else_branch } => {
                self.add_expr(cond, number);
                self.add_block(then_branch, Some(number));
                match else_branch.as_deref() {
                    None => {}
                    Some(ElseBranch::Block(block)) => self.add_block(block, Some(number)),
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
        }
    }
}

fn address(stmt: &Stmt) -> usize {
    std::ptr::from_ref(stmt) as usize
}

/// What happens next to a variable's value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NextUse {
    /// Something reads it here.
    Read(Span),
    /// The variable gets a new value first, so nothing can read the old one.
    Overwritten,
    None,
}

/// Looked up as a name, this finds any `break` or `continue` that leaves the statements.
const JUMP: &str = "break";

/// Looks for the next use of the variable `name`.
pub(super) struct Search<'s> {
    pub(super) uses: &'s Uses<'s>,
    pub(super) name: &'s str,
    /// The parts that are over already, or on another branch.
    pub(super) skip: &'s [Span],
}

impl Search<'_> {
    /// What the statements do first with the value that the variable has now.
    pub(super) fn next_use(&self, stmts: &[Stmt]) -> NextUse {
        let name = self.name;
        let mut next = 0;
        while let Some(i) = self.uses.next(stmts, next, name) {
            let stmt = &stmts[i];
            next = i + 1;
            let found = match &stmt.kind {
                StmtKind::Let { name: binding, value, .. } => {
                    let found = self.in_expr(value);
                    if found.is_none() && binding.name == name {
                        return NextUse::None;
                    }
                    found
                }
                StmtKind::Assign { op, target, value } => {
                    let whole = matches!(&target.kind, ExprKind::Ident(n) if n == name);
                    if whole && *op == AssignOp::Assign && self.in_expr(value).is_none() {
                        // A `break` on the way there would skip the new value.
                        let jump = Search { uses: self.uses, name: JUMP, skip: &[] };
                        if jump.in_stmts(&stmts[..=i]).is_none() {
                            return NextUse::Overwritten;
                        }
                        None
                    } else {
                        self.in_expr(target).or_else(|| self.in_expr(value))
                    }
                }
                StmtKind::Return(Some(e)) | StmtKind::Fail(e) | StmtKind::Expr { expr: e, .. } => self.in_expr(e),
                StmtKind::Return(None) => None,
                StmtKind::Break | StmtKind::Continue => (name == JUMP).then_some(stmt.span),
                // A `break` inside a loop only leaves that loop.
                StmtKind::While { cond, body } => {
                    self.in_expr(cond).or_else(|| self.in_block(body).filter(|_| name != JUMP))
                }
                StmtKind::For { binding, value, iter, body } => {
                    let hidden = binding.name == name || value.as_ref().is_some_and(|v| v.name == name);
                    self.in_expr(iter).or_else(|| self.in_block(body).filter(|_| name != JUMP && !hidden))
                }
            };
            if let Some(span) = found {
                return NextUse::Read(span);
            }
        }
        NextUse::None
    }

    pub(super) fn in_stmts(&self, stmts: &[Stmt]) -> Option<Span> {
        match self.next_use(stmts) {
            NextUse::Read(span) => Some(span),
            NextUse::Overwritten | NextUse::None => None,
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
                    Some(ElseBranch::Block(other)) => vec![then_branch, other],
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
            include_str!("../../tests/programs/loops_run.txt"),
            include_str!("../../tests/programs/methods_run.txt"),
        ];
        let (mut read, mut overwritten) = (0, 0);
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
                names.extend([JUMP, "nothing"]);
                let mut blocks = vec![&f.body];
                while let Some(block) = blocks.pop() {
                    blocks.extend(block.stmts.iter().flat_map(inside));
                    let skip: Vec<Span> = blocks.last().map(|block| block.span).into_iter().collect();
                    for from in 0..=block.stmts.len() {
                        for name_used in &names {
                            let look = |uses| Search { uses, name: name_used, skip: &skip }.next_use(&block.stmts[from..]);
                            let found = look(&uses);
                            assert_eq!(found, look(&Uses::default()), "{name}: `{name_used}` in `{}`", f.key());
                            read += usize::from(matches!(found, NextUse::Read(_)));
                            overwritten += usize::from(found == NextUse::Overwritten);
                        }
                    }
                }
            }
        }
        assert!(read > 10_000 && overwritten > 200, "{read} {overwritten}");
    }
}
