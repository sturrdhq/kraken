//! Advice for a function that calls itself on every way through it, so that it never returns.

use super::{Lint, Severity};
use crate::analysis::Analysis;
use crate::ast::{
    BinaryOp, Block, ElseBranch, Expr, ExprKind, FnDecl, FormatPart, Literal, Program, Stmt, StmtKind,
};
use crate::span::Span;

pub fn advice(program: &Program, analysis: &Analysis) -> Vec<Lint> {
    program.items.iter().flat_map(|item| item.functions()).filter_map(|function| found(function, analysis)).collect()
}

fn found(function: &FnDecl, analysis: &Analysis) -> Option<Lint> {
    let name = &function.name;
    let itself = analysis.symbols.iter().position(|s| s.file == 0 && s.span == name.span)?;
    let calls: Vec<Span> = analysis.called.iter().filter(|(id, _)| *id == itself).map(|(_, at)| *at).collect();
    if calls.is_empty() {
        return None;
    }
    let ways = Ways { calls, exits: &analysis.exits };
    let Way::Calls(span) = ways.block(&function.body) else { return None };
    Some(Lint {
        rule: "calls-itself",
        severity: Severity::Warning,
        code: None,
        message: format!("`{}` calls itself each time it runs, so it never returns", name.name),
        span,
        labels: Vec::new(),
        notes: Vec::new(),
        help: Some(
            "it needs a case that returns without this call, such as an `if` with a `return` before it. \
             If another function with this name was meant, call that one"
                .to_string(),
        ),
        fix: None,
        more: Vec::new(),
        unused: false,
    })
}

/// What happens first when some code runs.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Way {
    /// It calls the function that it is in, each time.
    Calls(Span),
    /// It may leave the function, or end the program, before such a call.
    Leaves,
    /// Neither of the two for sure, so the code after it decides.
    GoesOn,
}

impl Way {
    /// This, and then `next`.
    fn then(self, next: impl FnOnce() -> Way) -> Way {
        if self == Way::GoesOn { next() } else { self }
    }

    /// Either this or `other`.
    fn or(self, other: Way) -> Way {
        match (self, other) {
            (Way::Leaves, _) | (_, Way::Leaves) => Way::Leaves,
            (Way::GoesOn, _) | (_, Way::GoesOn) => Way::GoesOn,
            (Way::Calls(_), Way::Calls(_)) => self,
        }
    }
}

struct Ways<'a> {
    /// The names in the calls that go to the function itself.
    calls: Vec<Span>,
    /// The calls that end the program.
    exits: &'a [Span],
}

impl Ways<'_> {
    fn block(&self, block: &Block) -> Way {
        block.stmts.iter().fold(Way::GoesOn, |way, stmt| way.then(|| self.stmt(stmt)))
    }

    fn stmt(&self, stmt: &Stmt) -> Way {
        match &stmt.kind {
            StmtKind::Let { value, .. } | StmtKind::Expr { expr: value, .. } => self.expr(value),
            StmtKind::Assign { target, value, .. } => self.all([target, value]),
            StmtKind::Return(value) => self.all(value).then(|| Way::Leaves),
            StmtKind::Fail(error) => self.expr(error).then(|| Way::Leaves),
            // Only a loop has these, and what a loop does for sure doesn't count.
            StmtKind::Break | StmtKind::Continue => Way::GoesOn,
            // Nobody knows how such a loop ends.
            StmtKind::While { cond, .. } if matches!(cond.kind, ExprKind::Literal(Literal::Bool(true))) => Way::Leaves,
            StmtKind::While { cond: head, body } | StmtKind::For { iter: head, body, .. } => {
                self.expr(head).then(|| self.block(body).or(Way::GoesOn))
            }
        }
    }

    /// One after the other.
    fn all<'a>(&self, exprs: impl IntoIterator<Item = &'a Expr>) -> Way {
        exprs.into_iter().fold(Way::GoesOn, |way, expr| way.then(|| self.expr(expr)))
    }

    fn expr(&self, expr: &Expr) -> Way {
        match &expr.kind {
            // The code of a closure runs later, or never.
            ExprKind::Literal(_) | ExprKind::Ident(_) | ExprKind::Closure(_) => Way::GoesOn,
            ExprKind::Unary { expr, .. }
            | ExprKind::Cast { expr, .. }
            | ExprKind::ArrayRepeat { value: expr, .. }
            | ExprKind::Field { object: expr, .. }
            | ExprKind::TypeArgs { object: expr, .. }
            | ExprKind::Let { value: expr, .. } => self.expr(expr),
            ExprKind::Try(expr) => self.expr(expr).then(|| Way::Leaves),
            ExprKind::Format(parts) => self.all(parts.iter().filter_map(|part| match part {
                FormatPart::Text(_) => None,
                FormatPart::Value { expr, .. } => Some(expr),
            })),
            ExprKind::List(items) => self.all(items),
            ExprKind::Map(entries) => self.all(entries.iter().flat_map(|(key, value)| [key, value])),
            ExprKind::Range { start, end, .. } => self.all(start.iter().chain(end).map(|end| &**end)),
            // The right side doesn't always run.
            ExprKind::Binary { left, op: BinaryOp::And | BinaryOp::Or, right }
            | ExprKind::ElseValue { expr: left, fallback: right } => {
                self.expr(left).then(|| self.expr(right).or(Way::GoesOn))
            }
            ExprKind::ElseBlock { expr, block, .. } => self.expr(expr).then(|| self.block(block).or(Way::GoesOn)),
            ExprKind::Binary { left, right, .. } | ExprKind::Index { object: left, index: right } => {
                self.all([&**left, &**right])
            }
            ExprKind::Ternary { cond, then_expr, else_expr } => {
                self.expr(cond).then(|| self.expr(then_expr).or(self.expr(else_expr)))
            }
            ExprKind::If { cond, then_branch, else_branch } => self.expr(cond).then(|| {
                let other = match else_branch.as_deref() {
                    Some(ElseBranch::If(other)) => self.expr(other),
                    Some(ElseBranch::Block(other)) => self.block(other),
                    None => Way::GoesOn,
                };
                self.block(then_branch).or(other)
            }),
            ExprKind::When { scrutinee, arms } => self.expr(scrutinee).then(|| {
                arms.iter().map(|arm| self.block(&arm.body)).reduce(Way::or).unwrap_or(Way::GoesOn)
            }),
            ExprKind::Block(block) => self.block(block),
            ExprKind::Call { callee, args } => {
                self.expr(callee).then(|| self.all(args.iter().map(|arg| &arg.value))).then(|| {
                    match self.name_of_itself(callee) {
                        Some(name) => Way::Calls(name),
                        None if self.exits.contains(&expr.span) => Way::Leaves,
                        None => Way::GoesOn,
                    }
                })
            }
        }
    }

    /// The name in `callee`, if that is the function itself.
    fn name_of_itself(&self, callee: &Expr) -> Option<Span> {
        let name = match &callee.kind {
            ExprKind::Field { field, .. } => field.span,
            // `parse[int](..)`
            ExprKind::TypeArgs { object, .. } | ExprKind::Index { object, .. } => return self.name_of_itself(object),
            _ => callee.span,
        };
        self.calls.contains(&name).then_some(name)
    }
}

#[cfg(test)]
mod tests {
    use crate::analysis::Analysis;
    use crate::lint::{Lint, Severity, check_project};
    use crate::modules::tests::project_in;

    /// The code has `@` before the call that the hint has to show, and none if there is nothing to say.
    fn check(code: &str) {
        let src = code.replacen('@', "", 1);
        let project = project_in(&format!("--- main.kr\n{src}"));
        let analysis = Analysis::of_project(&project, &project.files[0].program, |f| f.module == 0);
        let lints = check_project(&project, &analysis);
        assert!(lints.iter().all(|l| l.severity == Severity::Warning), "{code}: {lints:?}");
        let shown = |l: &&Lint| l.rule == "calls-itself";
        let shown: Vec<usize> = lints.iter().filter(shown).map(|l| l.span.start).collect();
        assert_eq!(shown, Vec::from_iter(code.find('@')), "{code}");
    }

    #[test]
    fn a_function_that_always_calls_itself_is_shown() {
        for body in [
            "return @deep(n + 1) + 1",
            "let next = @deep(n - 1); if next == 0 { return 0 }; return next",
            "print(n); return @deep(n)",
            "if n == 0 { return @deep(1) } else { return deep(2) }",
            "if n == 0 { return deep(1) } else if n == 1 { return deep(3) }; return @deep(2)",
            "when n { 0 { return @deep(1) } _ { return deep(2) } }",
            "return n == 0 ? @deep(1) : deep(2)",
            "for i in 0..n { print(i) }; return @deep(n)",
            "for i in 0..@deep(n) { return i }; return 0",
            "let xs = [n, @deep(n)]; return xs[0]",
            "print(f\"{@deep(n)}\"); return 0",
            "return @deep(n) else 0",
        ] {
            let result = if body.ends_with("else 0") { "int?" } else { "int" };
            check(&format!("fn deep(n: int) -> {result} {{ {body} }}\nfn main() {{ print(deep(1)) }}\n"));
        }
    }

    #[test]
    fn a_function_that_can_return_is_fine() {
        for body in [
            "if n == 0 { return 0 }; return deep(n - 1)",
            "return n == 0 ? 0 : deep(n - 1)",
            "when n { 0 { return 0 } _ { return deep(n - 1) } }",
            "for i in 0..n { return i }; return deep(n)",
            "for i in 0..n { print(deep(i)) }; return n",
            "while n > 3 { print(deep(n)) }; return n",
            "while true { if n > 3 { break }; print(deep(n)) }; return n",
            "if n > 0 && deep(n - 1) > 3 { return 1 }; return 0",
            "let later = || deep(n); if n > 0 { return later() }; return 0",
            "if n == 0 { os.exit(0) }; return deep(n - 1)",
            "let x = other(n) else { return 0 }; return deep(x)",
        ] {
            check(&format!(
                "import \"std/os\"\nfn other(n: int) -> int? {{ return n > 3 ? n : none }}\nfn deep(n: int) -> int {{ {body} }}\n\
                 fn main() {{ print(deep(1)) }}\n"
            ));
        }
        check("fn load(n: int) -> int fails str { if n > 3 { fail \"no\" }; return n }\nfn deep(n: int) -> int fails str { return try deep(try load(n)) }\nfn main() { print(deep(1) else 0) }\n");
    }

    /// The most common way to get there: a method that should pass a call on, but calls itself.
    #[test]
    fn a_method_can_call_itself_by_mistake() {
        check("struct Bag { items: [int]\n fn len(&self) -> usize { return self.@len() } }\nfn main() { print(Bag(items: [1]).len()) }\n");
        check("struct Bag { items: [int]\n fn len(&self) -> usize { return self.items.len() } }\nfn main() { print(Bag(items: [1]).len()) }\n");
        // The `len` of another type.
        check("struct Bag { items: [int]\n fn len(&self) -> usize { return self.items.len() } }\nstruct Shelf { bag: Bag\n fn len(&self) -> usize { return self.bag.len() } }\n\
               fn main() { print(Shelf(bag: Bag(items: [1])).len()) }\n");
        check("trait Show { fn show(&self) -> int }\nstruct A { n: int }\nimpl Show for A { fn show(&self) -> int { return self.@show() } }\nfn main() { print(A(n: 1).show()) }\n");
        // The checker already refuses `self == other` here.
        check("struct Card { n: int\n fn equals(&self, other: &Card) -> bool { return self.@equals(other) } }\nfn main() { print(Card(n: 1) == Card(n: 2)) }\n");
        // This goes to the method of another type, as soon as there is one.
        check("trait Show { fn show(&self) -> int\n fn twice(&self) -> int { return self.show() + self.show() } }\nstruct A { n: int }\n\
               impl Show for A { fn show(&self) -> int { return self.n } }\nfn main() { print(A(n: 1).twice()) }\n");
    }
}
