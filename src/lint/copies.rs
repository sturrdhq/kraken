//! Advice for a text that is copied for nothing: `greet(&name)` copies `name` if `greet` takes a `str`.

use std::collections::{HashMap, HashSet};

use super::lists::only_read;
use super::repair::{Node, in_block, in_expr};
use super::{Fix, Lint, Severity};
use crate::analysis::{Analysis, GivenText, Kind, METHODS, On, TextArg, Ty};
use crate::ast::{CallArg, Expr, ExprKind, FnDecl, Item, Program, StmtKind, UnaryOp};
use crate::span::Span;

pub fn advice(program: &Program, analysis: &Analysis) -> Vec<Lint> {
    if analysis.text_copies.is_empty() && analysis.text_args.iter().all(|arg| arg.given != GivenText::View) {
        return Vec::new();
    }
    let mut code = Code {
        analysis,
        copies: analysis.text_copies.iter().copied().collect(),
        read: HashSet::new(),
        borrows: HashMap::new(),
        calls: HashMap::new(),
        loops: Vec::new(),
    };
    for item in &program.items {
        if let Item::Test(test) = item {
            in_block(&test.body, &mut |node| code.look(node));
        }
        for function in item.functions() {
            in_block(&function.body, &mut |node| code.look(node));
        }
    }
    let mut lints = Vec::new();
    // The values that aren't copied any more once the function takes a `&str`.
    let mut better = HashSet::new();
    for item in &program.items {
        // A trait says what the functions of an `impl` take.
        let functions = if matches!(item, Item::Impl(_)) { &[] } else { item.functions() };
        for function in functions {
            lints.extend(code.of_function(function, &mut better));
        }
    }
    let copies = analysis.text_copies.iter().filter(|at| better.insert(**at));
    lints.extend(copies.filter_map(|&at| code.last_use(at)));
    lints
}

/// What the opened file does with its texts.
struct Code<'a> {
    analysis: &'a Analysis,
    /// Each `&name` that is copied.
    copies: HashSet<Span>,
    /// The values that something looks at without keeping a part of them.
    read: HashSet<Span>,
    /// Each `&name`, by where the name is.
    borrows: HashMap<Span, Span>,
    /// What is called and all its arguments, for each argument.
    calls: HashMap<Span, (&'a Expr, &'a [CallArg])>,
    /// Everything that can run more than once.
    loops: Vec<Span>,
}

impl<'a> Code<'a> {
    fn look(&mut self, node: Node<'a>) {
        let expr = match node {
            Node::Expr(expr) => expr,
            Node::Stmt(stmt) => {
                match &stmt.kind {
                    StmtKind::While { .. } => self.loops.push(stmt.span),
                    StmtKind::For { body, .. } => self.loops.push(body.span),
                    _ => {}
                }
                return;
            }
        };
        let mut read = Vec::new();
        only_read(expr, &mut read);
        self.read.extend(read);
        match &expr.kind {
            ExprKind::Unary { op: UnaryOp::Ref, expr: name } if matches!(name.kind, ExprKind::Ident(_)) => {
                self.borrows.insert(name.span, expr.span);
            }
            ExprKind::Call { callee, args } => {
                self.calls.extend(args.iter().map(|arg| (arg.value.span, (&**callee, &args[..]))));
            }
            _ => {}
        }
    }

    /// Advice for each parameter of a function that takes a `str` and only reads it, if a call copies a text for it.
    fn of_function(&self, function: &FnDecl, better: &mut HashSet<Span>) -> Vec<Lint> {
        let symbols = &self.analysis.symbols;
        let Some(id) = symbols.iter().position(|s| s.file == 0 && s.span == function.name.span) else {
            return Vec::new();
        };
        let mut calls: HashMap<usize, Vec<&TextArg>> = HashMap::new();
        for arg in self.analysis.text_args.iter().filter(|arg| arg.function == id) {
            calls.entry(arg.index).or_default().push(arg);
        }
        if function.is_c || !symbols[id].stands_for.is_empty() {
            return Vec::new();
        }
        let mut lints = Vec::new();
        for (i, param) in function.params.iter().enumerate() {
            let Some(args) = calls.get(&i).filter(|args| args.iter().any(|arg| arg.given == GivenText::View)) else {
                continue;
            };
            let Some(symbol) = symbols.iter().find(|s| s.file == 0 && s.span == param.name.span) else { continue };
            let Some(borrows) = symbol.uses.iter().map(|at| self.reads(*at, function)).collect::<Option<Vec<_>>>()
            else {
                continue;
            };
            better.extend(args.iter().map(|arg| arg.value));
            // The other calls aren't in this file if there are any, or the function is used as a value.
            let is_known = !function.is_pub && symbols[id].uses.len() == args.len();
            let changes: Option<Vec<_>> = args.iter().map(|arg| self.for_a_view(arg)).collect();
            let fix = changes.filter(|_| is_known).map(|changes| {
                let mut edits = vec![(param.ty.span, "&str".to_string())];
                edits.extend(borrows.into_iter().flatten().map(|at| (at, String::new())));
                edits.extend(changes.into_iter().flatten().map(|at| (Span::new(at, at), "&".to_string())));
                Fix { title: "Take a `&str`".to_string(), safe: true, edits }
            });
            let (function, name) = (&function.name.name, &param.name.name);
            lints.push(Lint {
                help: Some(format!("take a `&str` here: `{name}: &str`")),
                fix,
                ..lint(format!("`{function}` only reads `{name}`, and a call copies its text for it"), param.ty.span)
            });
        }
        lints
    }

    /// Whether this use of a parameter only reads it, also as a `&str`. If so, there can be a `&` in front of it
    /// that has to go then.
    fn reads(&self, at: Span, function: &FnDecl) -> Option<Option<Span>> {
        if let Some(borrow) = self.borrows.get(&at) {
            // `names.push(&name)` copies the text anyway, so the function can need its own one.
            return (!self.copies.contains(borrow)).then_some(Some(Span::new(borrow.start, at.start)));
        }
        if self.read.contains(&at) {
            return Some(None);
        }
        let mut found = false;
        in_block(&function.body, &mut |node| {
            let Node::Expr(expr) = node else { return };
            found |= match &expr.kind {
                ExprKind::Index { object, .. } => object.span == at,
                ExprKind::Call { callee, .. } => match &callee.kind {
                    ExprKind::Field { object, field } => object.span == at && reads_text(&field.name),
                    _ => false,
                },
                _ => false,
            };
        });
        found.then_some(None)
    }

    /// Where a call needs a `&` once the function takes a `&str`. None if it isn't clear that it still compiles.
    fn for_a_view(&self, arg: &TextArg) -> Option<Option<u32>> {
        let (callee, args) = self.calls.get(&arg.value)?;
        let value = &args.iter().find(|other| other.value.span == arg.value)?.value;
        match arg.given {
            GivenText::Quoted => Some(None),
            GivenText::Unknown => None,
            GivenText::Own => {
                use ExprKind::{Call, Field, Format, Ident, Index};
                let is_short = matches!(value.kind, Ident(_) | Field { .. } | Index { .. } | Call { .. } | Format(_));
                is_short.then_some(Some(value.span.start))
            }
            GivenText::View => {
                // The text isn't copied before the call any more, so nothing in the call can change it or give it away.
                let names = names_in(value);
                let others = args.iter().map(|other| &other.value).filter(|other| other.span != arg.value);
                let mut others = others.chain([*callee]).flat_map(names_in);
                (!others.any(|name| names.contains(name))).then_some(None)
            }
        }
    }

    /// Advice for a `&name` that is copied, although nothing uses `name` afterwards.
    fn last_use(&self, at: Span) -> Option<Lint> {
        let mut symbols = self.analysis.symbols.iter().filter(|s| s.file == 0 && s.ty == Ty::named("str"));
        let is_name = |used: &Span| self.borrows.get(used) == Some(&at);
        let symbol = symbols.find(|s| s.uses.iter().any(is_name))?;
        if !matches!(symbol.kind, Kind::Param | Kind::Let { .. }) {
            return None;
        }
        // It can run again without a new variable.
        let runs_again = |body: &Span| has(*body, at) && !has(*body, symbol.span);
        // Nothing can still point into the text.
        let is_done = |used: &Span| {
            let is_copied = self.borrows.get(used).is_some_and(|borrow| self.copies.contains(borrow));
            used.start < at.end && (is_copied || self.read.contains(used))
        };
        if self.loops.iter().any(runs_again) || !symbol.uses.iter().all(is_done) {
            return None;
        }
        let name = &symbol.name;
        let used = symbol.uses.iter().find(|used| is_name(used))?;
        Some(Lint {
            help: Some(format!("give the text away: `{name}`")),
            fix: Some(Fix {
                title: "Leave out the `&`".to_string(),
                safe: true,
                edits: vec![(Span::new(at.start, used.start), String::new())],
            }),
            ..lint(format!("this copies `{name}`, and nothing uses `{name}` afterwards"), at)
        })
    }
}

fn lint(message: String, span: Span) -> Lint {
    Lint {
        rule: "needless-copy",
        severity: Severity::Warning,
        code: None,
        message,
        span,
        labels: Vec::new(),
        notes: Vec::new(),
        help: None,
        fix: None,
        more: Vec::new(),
        unused: false,
    }
}

fn has(outer: Span, inner: Span) -> bool {
    outer.start <= inner.start && inner.end <= outer.end
}

/// Whether the method `name` of a text only looks at it.
fn reads_text(name: &str) -> bool {
    let of_text = |on: On| matches!(on, On::Text | On::Any);
    let mut known = METHODS.iter().filter(|m| of_text(m.on) && m.name == name).peekable();
    known.peek().is_some() && known.all(|m| !m.changes)
}

fn names_in(expr: &Expr) -> Vec<&str> {
    let mut names = Vec::new();
    in_expr(expr, &mut |node| {
        if let Node::Expr(Expr { kind: ExprKind::Ident(name), .. }) = node {
            names.push(&name[..]);
        }
    });
    names
}
