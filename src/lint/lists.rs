//! Advice for a loop that makes a list only to go over it once.

use super::repair::{Node, in_block, root_of};
use super::{Fix, Lint, Severity};
use crate::analysis::{Analysis, Kind, METHODS, On, SymbolId, Ty};
use crate::ast::{BinaryOp, Block, Expr, ExprKind, FormatPart, Ident, Item, Program, StmtKind, UnaryOp};
use crate::span::Span;

/// A loop over `regex.find_all(text)` or `regex.split(text)`, and what gives the same items one by one.
struct Loop<'a> {
    binding: &'a Ident,
    body: &'a Block,
    /// The `&` before the list, if there is one.
    borrow: Option<Span>,
    /// The variable with the pattern, and the name of the function.
    regex: Span,
    /// Whether that variable is the pattern itself, and not a value that has it in a field.
    is_whole: bool,
    called: Span,
    other: &'static str,
}

pub fn advice(program: &Program, analysis: &Analysis) -> Vec<Lint> {
    if analysis.lists.is_empty() {
        return Vec::new();
    }
    let mut lints = Vec::new();
    let mut look = |node: Node| {
        let Node::Stmt(stmt) = node else { return };
        let StmtKind::For { binding, value, iter, body } = &stmt.kind else { return };
        let (borrow, list) = match &iter.kind {
            ExprKind::Unary { op: UnaryOp::Ref, expr } => (Some(Span::new(iter.span.start, expr.span.start)), &**expr),
            _ => (None, iter),
        };
        let ExprKind::Call { callee, args } = &list.kind else { return };
        let ExprKind::Field { object, field } = &callee.kind else { return };
        let Some((_, other)) = analysis.lists.iter().find(|(span, _)| *span == field.span) else { return };
        // The list keeps a new pattern or a new text until the loop ends. Another function can't, and needs a
        // variable for it.
        let is_kept = |arg: &Expr| match &arg.kind {
            ExprKind::Literal(_) => true,
            ExprKind::Unary { op: UnaryOp::Ref, expr } => root_of(expr).is_some(),
            _ => root_of(arg).is_some(),
        };
        let Some((regex, _)) = root_of(object).filter(|_| args.iter().all(|arg| is_kept(&arg.value))) else { return };
        let is_whole = object.span == regex;
        // The first of two names is the number of the item.
        let binding = value.as_ref().unwrap_or(binding);
        let found = Loop { binding, body, borrow, regex, is_whole, called: field.span, other };
        lints.extend(found.lint(analysis));
    };
    for item in &program.items {
        if let Item::Test(test) = item {
            in_block(&test.body, &mut look);
        }
        for function in item.functions() {
            in_block(&function.body, &mut look);
        }
    }
    lints
}

impl Loop<'_> {
    fn lint(&self, analysis: &Analysis) -> Option<Lint> {
        let mut edits = vec![(self.called, self.other.to_string())];
        edits.extend(self.borrow.map(|span| (span, String::new())));
        let (looks, safe) = self.uses(analysis)?;
        // A match was a pointer into the list before, and now the loop has the match itself.
        edits.extend(looks.iter().map(|at| (Span::new(at.start, at.start), "&".to_string())));
        Some(Lint {
            rule: "needless-list",
            severity: Severity::Warning,
            code: None,
            message: "this makes a list, and the loop only needs one item after the other".to_string(),
            span: self.called,
            labels: Vec::new(),
            notes: Vec::new(),
            help: Some(format!("use `{}`, which gives the same without a list", self.other)),
            fix: Some(Fix { title: format!("Use `{}`", self.other), safe, edits }),
            more: Vec::new(),
            unused: false,
        })
    }

    /// The places that need a `&` afterwards, and whether the program certainly still compiles. None if the
    /// loop can need its list.
    fn uses(&self, analysis: &Analysis) -> Option<(Vec<Span>, bool)> {
        let symbols = &analysis.symbols;
        let is_item = |id: &SymbolId| symbols[*id].file == 0 && symbols[*id].span == self.binding.span;
        let item = (0..symbols.len()).find(is_item)?;
        let mut fitting = Vec::new();
        let is_match = self.other == "matches";
        in_block(self.body, &mut |node| {
            let Node::Expr(expr) = node else { return };
            match (&expr.kind, is_match) {
                (ExprKind::Field { object, .. }, true) => fitting.push(object.span),
                (_, true) => {}
                (_, false) => only_read(expr, &mut fitting),
            }
        });
        let mut others = symbols[item].uses.iter().filter(|at| !fitting.contains(at)).copied().peekable();
        if is_match {
            let safe = others.peek().is_none();
            return Some((others.collect(), safe));
        }
        // The parts from `split` have nothing to do with the regex, so they can stay when it is gone, and it can
        // change. The ones from `parts` borrow it.
        let regex = symbols.iter().find(|s| s.file == 0 && s.kind.is_local() && s.uses.contains(&self.regex))?;
        let is_inside = |at: &Span| self.body.span.start <= at.start && at.end <= self.body.span.end;
        let can_change = matches!(regex.kind, Kind::Let { mutable: true }) || regex.uses.iter().any(is_inside);
        // `r` in `let r = &re` is a pointer, and then the loop can still change `re`. That isn't looked up here.
        let is_owner = self.is_whole && matches!(regex.ty, Ty::Named(_));
        let safe = regex.kind == Kind::Param || is_owner;
        (others.peek().is_none() && !can_change).then(|| (Vec::new(), safe))
    }
}

/// Collects the values that this expression looks at, but which are in no way a part of what it gives.
pub(super) fn only_read(expr: &Expr, found: &mut Vec<Span>) {
    match &expr.kind {
        ExprKind::Format(parts) => {
            for part in parts {
                if let FormatPart::Value { expr, .. } = part {
                    found.push(expr.span);
                }
            }
        }
        ExprKind::Binary { left, op, right } if !matches!(op, BinaryOp::And | BinaryOp::Or) => {
            found.extend([left.span, right.span]);
        }
        ExprKind::Call { callee, args } => match &callee.kind {
            ExprKind::Ident(name) if name == "print" => found.extend(args.iter().map(|arg| arg.value.span)),
            ExprKind::Field { object, field } => {
                let of_text = |on: On| matches!(on, On::Text | On::TextList | On::Any);
                let mut known = METHODS.iter().filter(|m| of_text(m.on) && m.name == field.name).peekable();
                let is_new = |signature: &str| signature.split_once("->").is_some_and(|(_, result)| !result.contains(['&', '[']));
                if known.peek().is_some() && known.all(|m| is_new(m.signature)) {
                    found.push(object.span);
                }
            }
            _ => {}
        },
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use crate::analysis::Analysis;
    use crate::lint::{Lint, Severity, apply, check_project};
    use crate::modules::tests::project_in;

    const START: &str = "import { Match, Regex } from \"std/regex\"

pub fn show(m: &Match) { print(m.text()) }

pub fn make() -> Regex { return Regex.new(\"a\") else _ { return make() } }

struct Own {
    n: int

    fn split(&self, _: &str) -> [int] { return [self.n] }
}

struct Two { re: &Regex, n: int }

pub fn go(text: &str, re: &Regex, last: Regex) {
    let mut out: [&str] = []
    let mut new = Regex.new(\"a\") else _ { return }
    let old = Regex.new(\"b\") else _ { return }
    let own = Own(n: 1)
    ";
    const END: &str = "
    print(out, old.is_match(text), own.n)
    new = last
    print(new.is_match(text))
}
";

    fn lints(src: &str) -> Vec<Lint> {
        let project = project_in(&format!("--- main.kr\n{src}"));
        let analysis = Analysis::of_project(&project, &project.files[0].program, |f| f.module == 0);
        check_project(&project, &analysis)
    }

    /// The loop after the fix, and whether the fix is safe. None if there is no advice.
    fn fixed(code: &str) -> Option<(String, bool)> {
        let lints_before = lints(&format!("{START}{code}{END}"));
        let errors = |lints: &[Lint]| lints.iter().any(|l| l.severity == Severity::Error);
        assert!(!errors(&lints_before), "{code}: {lints_before:?}");
        let lint = lints_before.into_iter().find(|l| l.rule == "needless-list")?;
        let fix = lint.fix.expect("a fix");
        let after = apply(&format!("{START}{code}{END}"), fix.edits);
        let lints_after = lints(&after);
        assert!(!errors(&lints_after), "{after}: {lints_after:?}");
        assert!(lints_after.iter().all(|l| l.rule != "needless-list"), "{after}");
        let code = after.strip_prefix(START)?.strip_suffix(END)?;
        Some((code.to_string(), fix.safe))
    }

    fn check(code: &str, want: Option<(&str, bool)>) {
        let found = fixed(code);
        let found = found.as_ref().map(|(code, safe)| (&code[..], *safe));
        assert_eq!(found, want, "{code}");
    }

    #[test]
    fn a_loop_over_all_matches() {
        let safe = [
            "for m in re.find_all(text) { print(m.start, m.group(1) else \"\") }",
            "for m in old.find_all(text) { out.push(m.text()) }",
            "for _ in re.find_all(text) { print(1) }",
            "for m in new.find_all(\"abc\") { if m.end == 1 { break } }",
        ];
        for code in safe {
            check(code, Some((&code.replace("find_all", "matches"), true)));
        }
        check(
            "for i, m in re.find_all(text) { print(i, m.end) }",
            Some(("for i, m in re.matches(text) { print(i, m.end) }", true)),
        );
        check("for m in &re.find_all(text) { print(m.end) }", Some(("for m in re.matches(text) { print(m.end) }", true)));
        // Here `m` was a pointer into the list, so somebody has to look at it.
        check(
            "for m in re.find_all(text) { show(m); print(m.end) }",
            Some(("for m in re.matches(text) { show(&m); print(m.end) }", false)),
        );
    }

    #[test]
    fn a_loop_over_the_parts() {
        let safe = [
            "for p in re.split(text) { print(p) }",
            "for p in old.split(text) { print(f\"{p}!\", p.len(), p == \"x\") }",
            "for _ in re.split(text) {}",
        ];
        for code in safe {
            check(code, Some((&code.replace("split", "parts"), true)));
        }
        // The pattern can have an owner that the loop changes, so somebody has to look at these.
        let maybe = [
            "let r = &new\n    for p in r.split(text) { print(p) }",
            "let two = Two(re: &new, n: 1)\n    for p in two.re.split(text) { print(p) }",
            "let o: &Regex? = &new\n    if let r = o { for p in r.split(text) { print(p) } }",
            "for r in [&new, re] { for p in r.split(text) { print(p) } }",
        ];
        for code in maybe {
            check(code, Some((&code.replace("split", "parts"), false)));
        }
        // These can need the list: a part stays longer than the pattern can, or the pattern changes.
        let needed = [
            "for p in re.split(text) { out.push(p) }",
            "for p in re.split(text) { out.push(p.trim()) }",
            "for p in new.split(text) { print(p); new = Regex.new(p) else _ { return } }",
        ];
        needed.iter().for_each(|code| check(code, None));
    }

    #[test]
    fn a_list_that_is_needed() {
        for code in [
            "let all = re.find_all(text)\n    for m in &all { print(m.end) }\n    print(all.len())",
            "let all = re.find_all(text)\n    for m in all { print(m.end) }",
            "print(re.find_all(text).len())",
            "for i in 0..re.find_all(text).len() { print(i) }",
            "for p in text.split(\"a\") { print(p) }",
            "for n in own.split(text) { print(n) }",
            "for m in re.matches(text) { print(m.end) }",
            "for m in make().find_all(text) { print(m.end) }",
            "for m in re.find_all(&f\"{text}!\") { print(m.end) }",
            "for p in make().split(text) { print(p) }",
        ] {
            check(code, None);
        }
    }
}
