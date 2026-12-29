//! Advice for `for x in c.receiver` in a function that still has a sender of the same channel. The loop ends when all
//! senders are closed, so this one waits forever after the last value.
//!
//! It only says so if it is certain: a sender that could be gone, or that something in the loop uses, is not one.

use std::collections::HashMap;

use super::{Fix, Lint, Severity};
use crate::analysis::{Analysis, Kind, Symbol, SymbolId, Ty};
use crate::ast::{Expr, ExprKind, Item, Node, Program, Stmt, StmtKind, UnaryOp, in_block};
use crate::span::{Label, LabelStyle, Span};

pub fn advice(program: &Program, analysis: &Analysis) -> Vec<Lint> {
    let origins = analysis.symbols.iter().filter(|s| s.file == 0).filter_map(|s| s.origin.as_ref());
    let Some(sync) = origins.filter(|o| o.path == "std/sync").find_map(|o| o.module) else { return Vec::new() };
    let locals = || analysis.symbols.iter().enumerate().filter(|(_, s)| s.file == 0 && s.kind.is_local());
    let names = locals().flat_map(|(id, s)| s.uses.iter().chain([&s.span]).map(move |at| (*at, id))).collect();
    let mut code = Code {
        analysis,
        sync,
        names,
        uses: HashMap::new(),
        lets: HashMap::new(),
        loops: Vec::new(),
        closures: Vec::new(),
        breaks: Vec::new(),
        returns: Vec::new(),
        exits: Vec::new(),
        over: Vec::new(),
    };
    let functions = || program.items.iter().flat_map(Item::functions);
    for item in &program.items {
        if let Item::Test(test) = item {
            in_block(&test.body, &mut |node| code.look(node));
        }
    }
    functions().for_each(|function| in_block(&function.body, &mut |node| code.look(node)));
    code.exits = exits(analysis, functions().map(|function| (function.name.span, function.body.span)).collect());
    code.over.iter().filter_map(|(stmt, iter)| code.waits_forever(stmt, iter)).collect()
}

/// Where something ends the program: calls of `os.exit`, and of functions in this file that could do that. `functions`
/// has where the name and the body of each one are.
fn exits(analysis: &Analysis, mut functions: Vec<(Span, Span)>) -> Vec<Span> {
    let origins = analysis.symbols.iter().filter_map(|s| s.origin.as_ref());
    let Some(os) = origins.filter(|o| o.path == "std/os").find_map(|o| o.module) else { return Vec::new() };
    let is_exit = |id: SymbolId| analysis.symbols[id].module == os && analysis.symbols[id].name == "exit";
    let mut exits: Vec<Span> = analysis.called.iter().filter(|(id, _)| is_exit(*id)).map(|(_, at)| *at).collect();
    // Each round finds the functions that call one of the last round.
    while let Some(i) = functions.iter().position(|(_, body)| exits.iter().any(|at| has(*body, *at))) {
        let (name, _) = functions.swap_remove(i);
        let is_it = |id: SymbolId| analysis.symbols[id].file == 0 && analysis.symbols[id].span == name;
        exits.extend(analysis.called.iter().filter(|(id, _)| is_it(*id)).map(|(_, at)| *at));
    }
    exits
}

/// What a line does with a variable that has a sender.
#[derive(Clone, Copy, PartialEq)]
enum Use {
    /// It is about the other end: `c.receiver`.
    Receiver,
    /// The sender stays open and stays where it is: `c.sender.send(1)`, `c.sender.share()`.
    Keeps,
    /// `c.sender.close()`
    Closes,
}

/// What the opened file does with its channels.
struct Code<'a> {
    analysis: &'a Analysis,
    /// The place of `std/sync` in the list of modules.
    sync: usize,
    /// Each local variable, by where its name is written.
    names: HashMap<Span, SymbolId>,
    /// By where the name of the variable is written. What isn't here can do anything with it.
    uses: HashMap<Span, Use>,
    /// What each `let` gives to its variable.
    lets: HashMap<SymbolId, &'a Expr>,
    /// The whole statement of each loop.
    loops: Vec<Span>,
    closures: Vec<Span>,
    breaks: Vec<Span>,
    /// Each `return` and `fail`.
    returns: Vec<Span>,
    /// See `exits`.
    exits: Vec<Span>,
    /// Each `for`, and what it goes over.
    over: Vec<(&'a Stmt, &'a Expr)>,
}

impl<'a> Code<'a> {
    fn look(&mut self, node: Node<'a>) {
        let expr = match node {
            Node::Expr(expr) => expr,
            Node::Stmt(stmt) => return self.look_at_line(stmt),
        };
        match &expr.kind {
            ExprKind::Closure(_) => self.closures.push(expr.span),
            ExprKind::Field { object, field } if field.name == "receiver" => {
                self.uses.entry(object.span).or_insert(Use::Receiver);
            }
            ExprKind::Call { callee, args } => match &callee.kind {
                ExprKind::Field { object, field } => {
                    let does = match field.name.as_str() {
                        "send" | "try_send" | "send_timeout" => Use::Keeps,
                        "share" if args.is_empty() => Use::Keeps,
                        "close" if args.is_empty() => Use::Closes,
                        _ => return,
                    };
                    self.uses.entry(holder(object).span).or_insert(does);
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn look_at_line(&mut self, stmt: &'a Stmt) {
        match &stmt.kind {
            StmtKind::Let { name, value, .. } => {
                if let Some(id) = self.names.get(&name.span) {
                    self.lets.insert(*id, value);
                }
            }
            StmtKind::While { .. } => self.loops.push(stmt.span),
            StmtKind::For { iter, .. } => {
                self.loops.push(stmt.span);
                self.over.push((stmt, iter));
            }
            StmtKind::Break => self.breaks.push(stmt.span),
            StmtKind::Return(_) | StmtKind::Fail(_) => self.returns.push(stmt.span),
            // The result of `fill(&c.sender)` is gone after this line. With a `&mut`, the sender could be in there.
            StmtKind::Expr { expr: Expr { kind: ExprKind::Call { args, .. }, .. }, .. } => {
                let lent = |arg: &'a Expr, with: UnaryOp| match &arg.kind {
                    ExprKind::Unary { op, expr } if *op == with => Some(&**expr),
                    _ => None,
                };
                if args.iter().all(|arg| lent(&arg.value, UnaryOp::RefMut).is_none()) {
                    for sender in args.iter().filter_map(|arg| lent(&arg.value, UnaryOp::Ref)) {
                        self.uses.entry(holder(sender).span).or_insert(Use::Keeps);
                    }
                }
            }
            _ => {}
        }
    }

    fn waits_forever(&self, stmt: &Stmt, iter: &Expr) -> Option<Lint> {
        let channel = self.channel(iter, "receiver")?;
        if self.ends_early(stmt.span) {
            return None;
        }
        let symbols = &self.analysis.symbols;
        let is_share = |id: &SymbolId| {
            let is_first = |of: &Expr| self.channel(of, "sender") == Some(channel);
            self.is_a(*id, "Sender") && self.lets.get(id).copied().is_some_and(is_first)
        };
        let shares = self.lets.keys().copied().filter(is_share);
        let mut open: Vec<SymbolId> =
            [channel].into_iter().chain(shares).filter(|id| self.is_open(*id, stmt.span)).collect();
        open.sort_unstable();
        if open.is_empty() {
            return None;
        }
        let text = |id: &SymbolId| match *id == channel {
            true => format!("{}.sender", symbols[*id].name),
            false => symbols[*id].name.clone(),
        };
        let quoted: Vec<String> = open.iter().map(|id| format!("`{}`", text(id))).collect();
        let is_or_are = if open.len() == 1 { "is" } else { "are" };
        let closing: Vec<String> = open.iter().map(|id| format!("{}.close()", text(id))).collect();
        let shown: Vec<String> = closing.iter().map(|line| format!("`{line}`")).collect();
        let is_repeated = open.iter().any(|id| self.end_of_rounds(*id, stmt.span).is_some());
        let later: Vec<Option<Use>> = open
            .iter()
            .flat_map(|id| symbols[*id].uses.iter().filter(|at| at.start >= stmt.span.end))
            .map(|at| self.uses.get(at).copied())
            .filter(|does| *does != Some(Use::Receiver))
            .collect();
        let (help, fix) = if is_repeated || later.iter().any(|does| *does != Some(Use::Closes)) {
            let of = quoted.join(" and ");
            (format!("use {of} for the last time before the loop, and then write {}", shown.join(" and ")), None)
        } else if later.is_empty() {
            let at = Span::new(stmt.span.start, stmt.span.start);
            let lines = closing.iter().map(|line| format!("{line}\n")).collect();
            let title = format!("Add {} before the loop", shown.join(" and "));
            let fix = Fix { title, safe: false, edits: vec![(at, lines)] };
            (format!("write {} before the loop", shown.join(" and ")), Some(fix))
        } else {
            (format!("move {} in front of the loop", shown.join(" and ")), None)
        };
        let label = |id: &SymbolId| {
            let what = if *id == channel { "has both ends of the channel" } else { "is a sender of the same channel" };
            Label { span: symbols[*id].span, message: what.to_string(), style: LabelStyle::Secondary }
        };
        Some(Lint {
            rule: "waits-forever",
            severity: Severity::Warning,
            code: None,
            message: format!(
                "this loop waits forever after the last value, because {} {is_or_are} still open",
                quoted.join(" and ")
            ),
            span: iter.span,
            labels: open.iter().map(label).collect(),
            notes: vec!["a loop over a receiver ends when all senders are closed".to_string()],
            help: Some(help),
            fix,
            more: Vec::new(),
            unused: false,
        })
    }

    /// The channel whose `end` this is: `c` for `c.sender` and `&c.sender.share()`, and for `s` after
    /// `let s = c.sender`.
    fn channel(&self, of: &Expr, end: &str) -> Option<SymbolId> {
        let of_end = if end == "sender" { "Sender" } else { "Receiver" };
        let mut expr = of;
        loop {
            expr = match &expr.kind {
                ExprKind::Unary { op: UnaryOp::Ref | UnaryOp::RefMut, expr } => expr,
                ExprKind::Call { callee, args } if args.is_empty() => match &callee.kind {
                    ExprKind::Field { object, field } if field.name == "share" => object,
                    _ => return None,
                },
                ExprKind::Field { object, field } if field.name == end => {
                    let id = *self.names.get(&object.span)?;
                    return self.is_a(id, "Channel").then_some(id);
                }
                ExprKind::Ident(_) => {
                    let id = *self.names.get(&expr.span)?;
                    let symbol = &self.analysis.symbols[id];
                    // With `let mut`, it can be the end of another channel by now.
                    let is_fixed = symbol.kind == Kind::Let { mutable: false };
                    self.lets.get(&id).copied().filter(|_| is_fixed && self.is_a(id, of_end))?
                }
                _ => return None,
            };
        }
    }

    /// Whether a variable has the type `name` of `std/sync` itself, and not a pointer to it.
    fn is_a(&self, id: SymbolId, name: &str) -> bool {
        let (Ty::Generic(shown, _) | Ty::Named(shown)) = &self.analysis.symbols[id].ty else { return false };
        let ty = self.analysis.type_called(shown).map(|ty| &self.analysis.symbols[self.analysis.target(ty)]);
        ty.is_some_and(|ty| ty.name == name && ty.module == self.sync)
    }

    /// Whether the loop can end although a sender is still open. A `try` in it is no plan for that, and neither
    /// is a crash.
    fn ends_early(&self, of: Span) -> bool {
        self.breaks.iter().any(|at| smallest(&self.loops, *at) == Some(of))
            || self.returns.iter().any(|at| has(of, *at) && self.closure(*at) == self.closure(of))
            || self.exits.iter().any(|at| has(of, *at))
    }

    /// Whether this variable surely has its sender when the loop starts, and nothing in the loop uses it.
    fn is_open(&self, id: SymbolId, of: Span) -> bool {
        let symbol = &self.analysis.symbols[id];
        let level = self.closure(symbol.span);
        if !has(symbol.visible, of) || level != self.closure(of) || symbol.name == "_" {
            return false;
        }
        // The line that closes it would be about the other one.
        let is_hidden = |other: &Symbol| {
            other.file == 0
                && other.kind.is_local()
                && other.name == symbol.name
                && other.span.start > symbol.span.start
                && other.visible.start <= of.start
                && of.start < other.visible.end
        };
        if self.analysis.symbols.iter().any(is_hidden) {
            return false;
        }
        let end = self.end_of_rounds(id, of).unwrap_or(of.end);
        symbol.uses.iter().all(|at| match self.uses.get(at) {
            // A closure can take along what it uses.
            _ if self.closure(*at) != level => false,
            Some(Use::Receiver) => true,
            Some(Use::Keeps) => !has(of, *at),
            Some(Use::Closes) | None => at.start >= end,
        })
    }

    /// The end of the outermost loop that repeats this one with the same variable. An earlier round can have done what
    /// is written further down.
    fn end_of_rounds(&self, id: SymbolId, of: Span) -> Option<usize> {
        let declared = self.analysis.symbols[id].span;
        self.loops.iter().filter(|l| **l != of && has(**l, of) && !has(**l, declared)).map(|l| l.end).max()
    }

    fn closure(&self, at: Span) -> Option<Span> {
        smallest(&self.closures, at)
    }
}

/// `c` in `c.sender`. Everything else is what has the sender itself.
fn holder(expr: &Expr) -> &Expr {
    match &expr.kind {
        ExprKind::Field { object, field } if field.name == "sender" => object,
        _ => expr,
    }
}

fn smallest(all: &[Span], around: Span) -> Option<Span> {
    all.iter().copied().filter(|span| has(*span, around)).min_by_key(|span| span.end - span.start)
}

fn has(outer: Span, inner: Span) -> bool {
    outer.start <= inner.start && inner.end <= outer.end
}

#[cfg(test)]
mod tests {
    use crate::analysis::Analysis;
    use crate::lint::{Lint, Severity, apply, check_project};
    use crate::modules::tests::project_in;

    const START: &str = "import \"std/os\"
import \"std/sync\"
import { exit as quit } from \"std/os\"
import { Channel, Receiver, Sender } from \"std/sync\"

fn _send(out: Sender[int]) { out.send(1) }

fn _fill(out: &Sender[int]) { out.send(1) }

fn _keep(out: &Sender[int], all: &mut [Sender[int]]) { all.push(out.share()) }

fn _write(x: int) fails str { if x > 9 { fail str(\"too large\") } }

fn _stop() { os.exit(0) }

fn _maybe_stop(x: int) { if x > 9 { _stop() } }

fn _all(c: Channel[int], more: bool) -> int fails str {
    let mut _senders: [Sender[int]] = []
";
    const END: &str = "
    return 0
}
";

    /// The advice about loops that wait forever, for lines in a function that has the channel `c`.
    fn found(lines: &str) -> Vec<Lint> {
        let src = format!("{START}{lines}{END}");
        let project = project_in(&format!("--- main.kr\n{src}"));
        let analysis = Analysis::of_project(&project, &project.files[0].program, |f| f.module == 0);
        let all = check_project(&project, &analysis);
        let errors: Vec<&Lint> = all.iter().filter(|l| l.severity == Severity::Error).collect();
        assert!(errors.is_empty(), "{lines}: {errors:?}");
        all.into_iter().filter(|l| l.rule == "waits-forever").collect()
    }

    #[test]
    fn a_loop_that_waits_for_its_own_function() {
        let close = "write `c.sender.close()` before the loop";
        let last = "use `c.sender` for the last time before the loop, and then write `c.sender.close()`";
        for (lines, open, help) in [
            ("for x in c.receiver { print(x) }", "`c.sender` is", close),
            ("c.sender.send(1)\nfor x in &c.receiver { print(x) }", "`c.sender` is", close),
            ("sync.spawn1(_send, c.sender.share())\nfor x in c.receiver { print(x) }", "`c.sender` is", close),
            ("_fill(&c.sender)\nfor x in c.receiver.share() { print(x) }", "`c.sender` is", close),
            ("for i, x in c.receiver { print(i, x) }", "`c.sender` is", close),
            ("let from = c.receiver\nfor x in from { print(x) }", "`c.sender` is", close),
            // An error of something else or the end of another loop is no way out that anybody plans.
            ("for x in c.receiver { try _write(x) }", "`c.sender` is", close),
            ("for x in c.receiver { for i in 0..x { if i == 3 { break } } }", "`c.sender` is", close),
            ("for x in c.receiver { print([x].map(|y| { return y + 1 })) }", "`c.sender` is", close),
            // What still has a sender is a share.
            (
                "let own = c.sender.share()\nc.sender.close()\nfor x in c.receiver { print(x) }",
                "`own` is",
                "write `own.close()` before the loop",
            ),
            (
                "let own = c.sender\nown.send(1)\nfor x in c.receiver { print(x) }",
                "`own` is",
                "write `own.close()` before the loop",
            ),
            (
                "let own = c.sender.share()\nfor x in c.receiver { print(x) }",
                "`c.sender` and `own` are",
                "write `c.sender.close()` and `own.close()` before the loop",
            ),
            // The line is there, but too late.
            (
                "for x in c.receiver { print(x) }\nc.sender.close()",
                "`c.sender` is",
                "move `c.sender.close()` in front of the loop",
            ),
            ("for x in c.receiver { print(x) }\nc.sender.send(1)", "`c.sender` is", last),
            ("for i in 0..2 {\nc.sender.send(i)\nfor x in c.receiver { print(x) }\n}", "`c.sender` is", last),
        ] {
            let all = found(lines);
            let said: Vec<_> = all.iter().map(|l| (l.message.as_str(), l.help.as_deref())).collect();
            let message = format!("this loop waits forever after the last value, because {open} still open");
            assert_eq!(said, [(message.as_str(), Some(help))], "{lines}");
            assert_eq!(all[0].fix.is_some(), help.starts_with("write"), "{lines}");
            if let Some(fix) = &all[0].fix {
                assert!(!fix.safe, "{lines}");
                let after = apply(&format!("{START}{lines}{END}"), fix.edits.clone());
                let after = after.strip_prefix(START).and_then(|s| s.strip_suffix(END)).expect("only the lines change");
                assert!(found(after).is_empty(), "{after}");
            }
        }
    }

    #[test]
    fn a_loop_that_can_end_has_no_advice() {
        for lines in [
            // The sender is gone, or it could be.
            "c.sender.close()\nfor x in c.receiver { print(x) }",
            "sync.spawn1(_send, c.sender)\nfor x in c.receiver { print(x) }",
            "sync.spawn(|| _send(c.sender))\nfor x in c.receiver { print(x) }",
            "sync.spawn(|| { c.sender.send(1) })\nfor x in c.receiver { print(x) }",
            "if more { c.sender.close() }\nfor x in c.receiver { print(x) }",
            "_senders.push(c.sender)\nfor x in c.receiver { print(x) }",
            "{\nlet own = c.sender\nown.send(1)\n}\nfor x in c.receiver { print(x) }",
            // Something could send in the loop, or close the sender there.
            "for x in c.receiver { if x > 0 { c.sender.send(x - 1) } }",
            "for x in c.receiver { sync.spawn1(_send, c.sender.share()) }",
            "_keep(&c.sender, &mut _senders)\nfor x in c.receiver { print(x) }",
            "let own = &c.sender\nfor x in c.receiver { own.send(x) }",
            // The loop ends in another way.
            "for x in c.receiver { if x == 3 { break } }",
            "for x in c.receiver { if x == 3 { return x } }",
            "for x in c.receiver { if x == 3 { fail str(\"three\") } }",
            "for x in c.receiver { if x == 3 { os.exit(0) } }",
            "for x in c.receiver { if x == 3 { quit(0) } }",
            "for x in c.receiver { if x == 3 { _stop() } }",
            "for x in c.receiver { _maybe_stop(x) }",
            // Another task has this loop, and the sender can close when this function ends.
            "let from = c.receiver\nsync.spawn(|| { for x in from { print(x) } })",
            // The end of another channel.
            "let other = sync.channel[int](1)\nother.sender.close()\nfor x in other.receiver { print(x) }",
            "let mut from = c.receiver\nfrom = sync.channel[int](1).receiver\nfor x in from { print(x) }",
            // No loop over a channel.
            "for x in [1, 2] { c.sender.send(x) }",
            "print(c.receiver.recv() else 0)",
        ] {
            let all = found(lines);
            assert!(all.is_empty(), "{lines}: {all:?}");
        }
    }
}
