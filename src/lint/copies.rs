//! Advice for a text that is copied for nothing: `greet(name.copy())`, if `greet` only reads it.

use std::collections::{HashMap, HashSet};

use super::lists::only_read;
use super::repair::root_of;
use super::{Fix, Lint, Severity};
use crate::analysis::{Analysis, GivenText, Kind, METHODS, On, Symbol, TextArg, Ty};
use crate::checker::copied_by;
use crate::ast::{CallArg, Expr, ExprKind, FnDecl, Item, Node, Program, StmtKind, UnaryOp, in_block, in_expr};
use crate::span::Span;

pub fn advice(program: &Program, analysis: &Analysis) -> Vec<Lint> {
    if analysis.text_copies.is_empty() && !analysis.text_args.iter().any(is_copied) {
        return Vec::new();
    }
    let mut args: HashMap<Span, Vec<&TextArg>> = HashMap::new();
    for arg in &analysis.text_args {
        let function = &analysis.symbols[arg.function];
        if function.file == 0 {
            args.entry(function.span).or_default().push(arg);
        }
    }
    let own = analysis.symbols.iter().filter(|s| s.file == 0 && s.kind.is_local() && s.ty == Ty::named("str"));
    let mut code = Code {
        analysis,
        args,
        texts: own.flat_map(|symbol| uses_in(symbol).map(move |at| (at, symbol))).collect(),
        copies: analysis.text_copies.iter().copied().collect(),
        looked_up: analysis.text_reads.iter().copied().collect(),
        copied: Vec::new(),
        read: HashSet::new(),
        needed_by: HashMap::new(),
        borrows: HashMap::new(),
        calls: HashMap::new(),
        loops: Vec::new(),
        closures: Vec::new(),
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
    let copies = code.copied.iter().filter(|(at, _)| better.insert(*at));
    lints.extend(copies.filter_map(|(at, used)| code.last_use(*at, *used)));
    lints
}

/// What the opened file does with its texts.
struct Code<'a> {
    analysis: &'a Analysis,
    /// What the calls give to the functions of this file, by where the name of the function is written.
    args: HashMap<Span, Vec<&'a TextArg>>,
    /// Each use of a variable with a `str`.
    texts: HashMap<Span, &'a Symbol>,
    /// Each `name.copy()` where a `str` is needed.
    copies: HashSet<Span>,
    /// Each `&name` that a list or a map only compares with what it has.
    looked_up: HashSet<Span>,
    /// The copies, with the place of the name.
    copied: Vec<(Span, Span)>,
    /// The values that something looks at without keeping a part of them.
    read: HashSet<Span>,
    /// What needs a value, and can still need it until its own end: the call for an argument.
    needed_by: HashMap<Span, Span>,
    /// Each `&name`, and each `name.copy()` where a `str` is needed, by where the name is.
    borrows: HashMap<Span, Span>,
    /// What is called and all its arguments, for each argument.
    calls: HashMap<Span, (&'a Expr, &'a [CallArg])>,
    /// Everything that can run more than once.
    loops: Vec<Span>,
    closures: Vec<Span>,
}

impl<'a> Code<'a> {
    fn look(&mut self, node: Node<'a>) {
        let expr = match node {
            Node::Expr(expr) => expr,
            Node::Stmt(stmt) => {
                match &stmt.kind {
                    StmtKind::While { .. } => self.loops.push(stmt.span),
                    StmtKind::For { body, .. } => self.loops.push(body.span),
                    // In `ages[&name] += years(&name)`, the key comes first and is needed last.
                    StmtKind::Assign { target, .. } => in_expr(target, &mut |node| {
                        if let Node::Expr(part) = node {
                            self.needed_by.insert(part.span, stmt.span);
                        }
                    }),
                    _ => {}
                }
                return;
            }
        };
        let mut read = Vec::new();
        only_read(expr, &mut read);
        let parts: Vec<Span> = match &expr.kind {
            ExprKind::Call { args, .. } => args.iter().map(|arg| arg.value.span).collect(),
            ExprKind::Index { index, .. } => vec![index.span],
            ExprKind::List(items) => items.iter().map(|item| item.span).collect(),
            ExprKind::Map(entries) => entries.iter().flat_map(|(key, value)| [key.span, value.span]).collect(),
            _ => Vec::new(),
        };
        for part in parts.iter().chain(&read) {
            self.needed_by.entry(*part).or_insert(expr.span);
        }
        self.read.extend(read);
        match &expr.kind {
            ExprKind::Unary { op: UnaryOp::Ref, expr: name } if matches!(name.kind, ExprKind::Ident(_)) => {
                self.borrows.insert(name.span, expr.span);
            }
            ExprKind::Call { callee, args } => {
                if let Some(name) = copied_by(expr).filter(|_| self.copies.contains(&expr.span)) {
                    self.borrows.insert(name.span, expr.span);
                    self.copied.push((expr.span, name.span));
                }
                self.calls.extend(args.iter().map(|arg| (arg.value.span, (&**callee, &args[..]))));
            }
            // Whoever gets it can call it more than once.
            ExprKind::Closure(_) => {
                self.loops.push(expr.span);
                self.closures.push(expr.span);
            }
            _ => {}
        }
    }

    /// Advice for each parameter of a function that takes a `str` and only reads it, if a call copies a text for it.
    fn of_function(&self, function: &FnDecl, better: &mut HashSet<Span>) -> Vec<Lint> {
        let Some(all) = self.args.get(&function.name.span) else { return Vec::new() };
        let symbols = &self.analysis.symbols;
        let called = &symbols[all[0].function];
        if function.is_c || !called.stands_for.is_empty() {
            return Vec::new();
        }
        let mut lints = Vec::new();
        let params = function.params.iter().skip(usize::from(function.has_self));
        for (i, param) in params.enumerate() {
            let args: Vec<_> = all.iter().filter(|arg| arg.index == i).collect();
            if !args.iter().any(|arg| is_copied(arg)) {
                continue;
            }
            // Otherwise another file calls it, or it is used as a value. A new thread needs its own text, for example.
            if called.uses.len() != args.len() || args.iter().any(|arg| self.needs_its_copy(arg)) {
                continue;
            }
            let Some(symbol) = symbols.iter().find(|s| s.file == 0 && s.span == param.name.span) else { continue };
            let uses = uses_in(symbol).map(|at| self.reads(at, function));
            let Some(borrows) = uses.collect::<Option<Vec<_>>>() else { continue };
            better.extend(args.iter().map(|arg| arg.value));
            let changes: Option<Vec<_>> = args.iter().map(|arg| self.for_a_view(arg)).collect();
            // Other programs can call a `pub` one.
            let fix = changes.filter(|_| !function.is_pub).map(|changes| {
                let mut edits = vec![(param.ty.span, "&str".to_string())];
                edits.extend(borrows.into_iter().flatten().map(|at| (at, String::new())));
                edits.extend(changes.into_iter().flatten());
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
        // A closure that can be kept owns what it uses, like the one of a task, so it can't have a `&str` from outside.
        let lent = &self.analysis.lent_closures;
        if self.closures.iter().any(|closure| has(*closure, at) && !lent.contains(closure)) {
            return None;
        }
        if let Some(borrow) = self.borrows.get(&at) {
            // `names.push(name.copy())` copies the text anyway, so the function can need its own one.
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

    /// What changes in a call once the function takes a `&str`. None if it isn't clear that it still compiles.
    fn for_a_view(&self, arg: &TextArg) -> Option<Vec<(Span, String)>> {
        let (_, args) = self.calls.get(&arg.value)?;
        let value = &args.iter().find(|other| other.value.span == arg.value)?.value;
        let with_sign = |value: &Expr| {
            use ExprKind::{Call, Field, Format, Ident, Index};
            let is_short = matches!(value.kind, Ident(_) | Field { .. } | Index { .. } | Call { .. } | Format(_));
            is_short.then(|| (Span::new(value.span.start, value.span.start), "&".to_string()))
        };
        match arg.given {
            GivenText::Quoted => Some(Vec::new()),
            GivenText::CopyOfPointer | GivenText::Unknown => None,
            GivenText::Own => Some(vec![with_sign(value)?]),
            GivenText::Copy => Some(vec![with_sign(copied_by(value)?)?, without_copy(value)?]),
            GivenText::CopyOfView => Some(vec![without_copy(value)?]),
        }
    }

    /// Whether the call changes the text while the function runs, or gives it away, so only a copy can stay as it is:
    /// `log.put(log.lines[0].copy())` with a `&mut self`.
    fn needs_its_copy(&self, arg: &TextArg) -> bool {
        let Some((callee, args)) = self.calls.get(&arg.value).filter(|_| is_copied(arg)) else { return false };
        let is_text = |other: &&Expr| other.span == arg.value;
        let is_borrowed = |other: &&Expr| match &other.kind {
            ExprKind::Unary { op: UnaryOp::Ref, expr } => root_of(expr).is_some(),
            _ => copied_by(other).is_some_and(|text| root_of(text).is_some()),
        };
        let names: Vec<&str> = args.iter().map(|other| &other.value).filter(is_text).flat_map(names_in).collect();
        let is_read = self.analysis.symbols[arg.function].receiver == Some("&self") && root_of(callee).is_some();
        let others = args.iter().map(|other| &other.value).chain((!is_read).then_some(*callee));
        let mut others = others.filter(|other| !is_text(other) && !is_borrowed(other)).flat_map(names_in);
        others.any(|name| names.contains(&name))
    }

    /// Advice for a `name.copy()`, although nothing uses `name` afterwards.
    fn last_use(&self, at: Span, used: Span) -> Option<Lint> {
        let symbol = self.texts.get(&used)?;
        if !matches!(symbol.kind, Kind::Param | Kind::Let { .. }) {
            return None;
        }
        // It can run again without a new variable.
        let runs_again = |body: &Span| has(*body, at) && !has(*body, symbol.span);
        // In `each(|n| print(n, name), keep(name.copy()))`, the closure points at `name` until `each` has ended.
        let is_held = |used: Span| {
            let mut around = self.closures.iter().filter(|closure| has(**closure, used) && !has(**closure, at));
            around.any(|closure| self.needed_by.iter().any(|(part, by)| has(*part, *closure) && has(*by, at)))
        };
        // Nothing can still point into the text.
        let is_done = |used: Span| {
            // `print(name, keep(name.copy()))` reads `name` after the call in it.
            let is_over = |value| self.needed_by.get(value).is_none_or(|by| !has(*by, at) || *value == at);
            let is_gone = |borrow| (self.copies.contains(borrow) || self.looked_up.contains(borrow)) && is_over(borrow);
            let is_read = self.read.contains(&used) && is_over(&used);
            used.start < at.end && !is_held(used) && (is_read || self.borrows.get(&used).is_some_and(is_gone))
        };
        if self.loops.iter().any(runs_again) || !uses_in(symbol).all(is_done) {
            return None;
        }
        let name = &symbol.name;
        Some(Lint {
            help: Some(format!("give the text away: `{name}`")),
            fix: Some(Fix {
                title: "Leave out the `.copy()`".to_string(),
                safe: true,
                edits: vec![leave_out(at, used)?],
            }),
            ..lint(format!("this copies `{name}`, and nothing uses `{name}` afterwards"), at)
        })
    }
}

/// Where a function uses its own variable. A call can name a parameter too: `greet(name: "Ada")`.
fn uses_in(variable: &Symbol) -> impl Iterator<Item = Span> {
    variable.uses.iter().copied().filter(|at| has(variable.visible, *at))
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

fn is_copied(arg: &TextArg) -> bool {
    matches!(arg.given, GivenText::Copy | GivenText::CopyOfView | GivenText::CopyOfPointer)
}

/// Takes the `.copy()` away from `name.copy()`.
fn without_copy(expr: &Expr) -> Option<(Span, String)> {
    leave_out(expr.span, copied_by(expr)?.span)
}

/// Takes away what is behind `text` in `copy`. None if something else is there too, such as a bracket or a comment.
fn leave_out(copy: Span, text: Span) -> Option<(Span, String)> {
    let is_plain = copy.start == text.start && copy.end - text.end == ".copy()".len();
    is_plain.then(|| (Span::new(text.end, copy.end), String::new()))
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

#[cfg(test)]
mod tests {
    use crate::analysis::Analysis;
    use crate::lint::{Lint, Severity, apply, check_project};
    use crate::modules::tests::project_in;

    fn lints(src: &str) -> Vec<Lint> {
        let project = project_in(&format!("--- main.kr\n{src}"));
        let analysis = Analysis::of_project(&project, &project.files[0].program, |f| f.module == 0);
        let lints = check_project(&project, &analysis);
        assert!(lints.iter().all(|l| l.severity != Severity::Error), "{src}: {lints:?}");
        lints
    }

    /// The program after every fix of this rule, and the messages without one.
    fn fixed(src: &str) -> (String, Vec<String>) {
        let found = lints(src).into_iter().filter(|l| l.rule == "needless-copy");
        let (fixes, others): (Vec<Lint>, Vec<Lint>) = found.partition(|l| l.fix.is_some());
        let mut edits = Vec::new();
        for fix in fixes.into_iter().filter_map(|l| l.fix) {
            assert!(fix.safe, "{}", fix.title);
            edits.extend(fix.edits);
        }
        let after = apply(src, edits);
        let left = lints(&after).into_iter().filter(|l| l.rule == "needless-copy" && l.fix.is_some());
        assert_eq!(left.count(), 0, "{after}");
        (after, others.into_iter().map(|l| l.message).collect())
    }

    /// Checks what becomes of these functions and of the code in `main`, which has a `name` and a `user`.
    fn check(functions: &str, code: &str, want: (&str, &str)) {
        let program = |functions: &str, code: &str| {
            format!(
                "import \"std/sync\"\nimport {{ spawn as start }} from \"std/sync\"\n\n\
                 pub struct User {{\n    name: str\n\n    fn rename(&mut self, to: str) {{ self.name = to }}\n}}\n\n{functions}\n\n\
                 fn main() {{\n    let name = str(\"Ada\")\n    let mut user = User(name: \"Bo\")\n    {code}\n    \
                 user.rename(\"Cy\")\n    print(user.name)\n}}\n"
            )
        };
        let (after, others) = fixed(&program(functions, code));
        assert_eq!(after, program(want.0, want.1));
        assert_eq!(others, Vec::<String>::new(), "{functions}");
    }

    fn unchanged(functions: &str, code: &str) {
        check(functions, code, (functions, code));
    }

    #[test]
    fn a_function_that_only_reads_its_text() {
        let calls = "greet(name.copy()); greet(\"x\"); greet(user.name.copy()); greet(f\"{name}!\"); greet(user.name)";
        let after = "greet(&name); greet(\"x\"); greet(&user.name); greet(&f\"{name}!\"); greet(&user.name)";
        let bodies = [
            "print(text)",
            "print(f\"{text}!\", text.len(), text == \"x\", text[1..], text.trim())",
            "for c in &text { print(c) }",
        ];
        for body in bodies {
            let calls = calls.replace("; greet(user.name)", "");
            let after = after.trim_end_matches("; greet(&user.name)");
            let function = |ty: &str, body: &str| format!("fn greet(text: {ty}) {{ {body} }}");
            check(&function("str", body), &calls, (&function("&str", &body.replace("&text", "text")), &after));
        }
        // Also if only a closure reads it.
        check(
            "fn greet(text: str) { each(|n| print(n, text)) }\n\nfn each(f: &fn(int)) { f(1); f(2) }",
            "greet(name.copy()); each(|_| greet(name.copy()))",
            (
                "fn greet(text: &str) { each(|n| print(n, text)) }\n\nfn each(f: &fn(int)) { f(1); f(2) }",
                "greet(&name); each(|_| greet(&name))",
            ),
        );
        // A list function and `catch_panic` run a closure right away.
        let functions = |ty: &str| {
            let texts = format!("fn count(xs: &[str], text: {ty}) -> usize {{ return xs.filter(|x| x != text).len() }}");
            format!("{texts}\n\nfn greet(text: {ty}) -> bool {{ return sync.catch_panic(|| print(text)) }}")
        };
        let calls = |text: &str| format!("print(count(&[\"x\"], {text}), greet({text}), name)");
        check(&functions("str"), &calls("name.copy()"), (&functions("&str"), &calls("&name")));
        // Two of them in one function, and a name in front of the value.
        check(
            "fn both(a: str, b: str) -> bool { return a.contains(&b) }",
            "print(both(name.copy(), b: name.copy()), name.len())",
            ("fn both(a: &str, b: &str) -> bool { return a.contains(b) }", "print(both(&name, b: &name), name.len())"),
        );
    }

    #[test]
    fn a_function_that_needs_its_text() {
        let functions = [
            "fn greet(text: str) -> str { return text }",
            "fn greet(text: str) -> User { return User(name: text) }",
            "fn greet(text: str) { let mut all: [str] = []; all.push(text.copy()); print(all, text) }",
            "fn greet(text: str) { let own = text; print(own) }",
            "fn greet(text: &str) { print(text) }",
            "fn greet(text: str) { print(text) }\n\nfn call(f: fn(str)) { f(\"x\") }\n\nfn all() { call(greet) }",
            // A task owns what its closure uses.
            "fn greet(text: str) { let _task = sync.spawn(|| print(text)) }",
            "fn greet(text: str) -> usize { return sync.spawn_os[usize](|| text.len()).wait() }",
            "fn greet(text: str) -> usize { return start(|| [\"x\"].map(|x| x.len() + text.len()).len()).wait() }",
            // So does every closure that can be kept.
            "fn greet(text: str) -> (fn() -> usize) { return || text.len() }",
            "fn greet(text: str) -> (fn() -> usize) {\n    let kept = || text.len()\n    return kept\n}",
            "fn greet(text: str) -> (fn() -> bool)? { return text.is_empty() ? none : || text.contains(\"x\") }",
            "struct Run { go: fn() -> usize }\n\nfn greet(text: str) -> Run { return Run(go: || text.len()) }",
            "fn greet(text: str) { let mut all: [fn() -> usize] = []; all.push(|| text.len()); print(all.len()) }",
        ];
        functions.iter().for_each(|f| {
            let is_view = f.contains("(text: &str)");
            unchanged(f, if is_view { "greet(&name); print(name)" } else { "greet(name.copy()); print(name)" })
        });
    }

    #[test]
    fn a_text_that_nothing_uses_afterwards() {
        let function = "fn keep(text: str) -> User { return User(name: text) }\n\n\
                        fn each(f: &fn(str)) { for i in 0..2 { f(f\"{i}\") } }\n\n\
                        fn with(f: &fn(int), user: User) { f(1); print(user.name) }";
        let better = [
            "print(keep(name.copy()).name)",
            "print(name); print(keep(name.copy()).name)",
            "print(name.len(), name == \"x\", keep(name.copy()).name)",
            "print(keep(name.copy()).name, keep(name.copy()).name)",
            "for _ in 0..2 { let own = str(\"x\"); print(keep(own.copy()).name) }",
            "user.rename(name.copy())",
            "user = User(name: name.copy())",
            "let mut ages: [str: int] = [:]; print(ages.contains(&name)); ages[name.copy()] = 1",
            "let mut ages: [str: int] = [:]; *ages.get_or_insert(\"x\", 0) += 1; ages[name.copy()] = 1",
            "let ages: [str: int] = [\"x\": 1]; let found = ages.get(&name); print(ages[&name], keep(name.copy()).name, found)",
            "let all: [str] = [\"x\"]; print(all.index_of(&name), name == &user.name, keep(name.copy()).name)",
            "let mut all: [str] = [\"x\"]; all[0] = name.copy()",
            "let mut ages: [str: int] = [:]; print(ages.get_or_insert(name.copy(), 0))",
            "let mut ages: [str: usize] = [:]; print(ages.get_or_insert(name.copy(), keep(name.copy()).name.len()))",
            "let mut all: [str] = []; all.push(name.copy())",
            "each(|x| print(x == name)); print(keep(name.copy()).name)",
            "let all = [str(\"x\")]; let some = all.filter(|x| x == name); print(keep(name.copy()).name, some.len())",
            "print(sync.catch_panic(|| print(name))); print(keep(name.copy()).name)",
            "let kept = keep(name.copy()); let _task = sync.spawn(|| print(kept.name))",
            "with(|x| print(x, name == \"x\"), keep(\"x\")); with(|x| print(x), keep(name.copy()))",
            "each(|x| { let own = str(\"y\"); print(x, keep(own.copy()).name) })",
            "each(|x: str| { print(x); print(keep(x.copy()).name) })",
        ];
        for code in better {
            let (before, after) = code.rsplit_once(".copy()").expect("a copy");
            check(function, code, (function, &format!("{before}{after}")));
        }
        let needed = [
            "print(keep(name.copy()).name); print(name)",
            "for _ in 0..2 { print(keep(name.copy()).name) }",
            "print(keep(name.copy()).name); let _task = sync.spawn(|| print(name))",
            "print([\"x\"].map(|x| x.len() + name.len()), keep(name.copy()).name)",
            "let mut all = [str(\"x\")]; all.retain(|x| x != keep(name.copy()).name); print(all)",
            "while keep(name.copy()).name == \"x\" {}",
            "let part = name.trim(); print(keep(name.copy()).name, part)",
            "if user.name == \"x\" { print(keep(name.copy()).name) } else { print(name) }",
            "print(name == &user.name, keep(user.name.copy()).name)",
            // Something around the call still reads the text.
            "print(name, keep(name.copy()).name)",
            "print(f\"{name} {keep(name.copy()).name}\")",
            "print(name == keep(name.copy()).name)",
            "print(name.contains(keep(name.copy()).name[..1]))",
            "let mut ages: [str: usize] = [name.copy(): 1]; ages[&name] += keep(name.copy()).name.len()",
            // A closure can run more than once, and a closure can't give away what is outside of it.
            "each(|x| print(keep(name.copy()).name, x))",
            // The closure points at the text until the call around it has ended.
            "with(|x| print(x, name), keep(name.copy()))",
            "with(|x| each(|y| print(x, y, name)), keep(name.copy()))",
            "with(|x| print(x, keep(name.copy()).name), keep(name.copy()))",
            "each(|x| { if x == \"0\" { print(keep(name.copy()).name) } })",
            // Here the text is only looked up.
            "let ages: [str: int] = [\"x\": 1]; print(ages.contains(&name), ages.get(&name))",
            "let mut ages: [str: int] = [name.copy(): 1]; ages[&name] += 1; print(ages[&name])",
            "let mut ages = [name.copy(): 1]; print(ages.remove(&name))",
            "let mut all = [name.copy(): [1]]; all[&name].push(2)",
            "let all = [name.copy()]; print(all.contains(&name), all.index_of(&name))",
            "let ages: [str: int] = [\"x\": 1]; print(ages.contains(user.name == \"x\" ? &name : \"y\"))",
        ];
        needed.iter().for_each(|code| unchanged(function, code));
    }

    #[test]
    fn a_fix_only_where_the_program_still_compiles() {
        let main = "fn main() {\n    let mut user = User(name: \"Bo\")\n    user.show(user.name.copy())\n    print(user.name)\n}\n";
        let programs = [
            // The text belongs to what the function changes, so it needs the copy.
            "struct User {\n    name: str\n\n    fn show(&mut self, text: str) { self.name = \"\"; print(text) }\n}\n",
            // Another file can call it.
            "pub struct User {\n    name: str\n\n    pub fn show(&self, text: str) { print(text) }\n}\n",
            // A trait asks for a `str`.
            "trait Show {\n    fn show(&self, text: str)\n}\n\nstruct User {\n    name: str\n}\n\nimpl Show for User {\n    fn show(&self, text: str) { print(text) }\n}\n",
        ];
        // A `&&str` doesn't fit a `&str`.
        let pointer = "fn show(text: str) { print(text) }\n\nfn main() {\n    let word = \"a\"\n    let name = &word\n    show(name.copy())\n}\n";
        let (after, others) = fixed(pointer);
        assert_eq!((&after[..], others.len()), (pointer, 1), "{others:?}");
        for (i, program) in programs.iter().enumerate() {
            let program = format!("{program}\n{main}");
            let (after, others) = fixed(&program);
            assert_eq!((after, others.len()), (program, usize::from(i == 1)), "{others:?}");
        }
        let changed = "fn grow(text: &mut str) -> int {\n    text.push('!')\n    return 1\n}\n\nfn show(text: str, _n: int) { print(text) }\n\nfn main() {\n    let mut name = str(\"a\")\n    show(name.copy(), grow(&mut name))\n    print(name)\n}\n";
        assert_eq!(fixed(changed), (changed.to_string(), Vec::new()));
        let after = "struct User {\n    name: str\n\n    fn show(&self, text: &str) { print(text) }\n}\n";
        let program = format!("{}\n{main}", after.replace("&str", "str"));
        let main = main.replace("user.name.copy()", "&user.name");
        assert_eq!(fixed(&program), (format!("{after}\n{main}"), Vec::new()));
    }
}
