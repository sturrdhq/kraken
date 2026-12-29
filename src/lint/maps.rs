//! Advice for `m[key] = (m.get(key).copy() else 0) + 1`, which looks for the key twice.

use super::{Fix, Lint, Severity};
use crate::analysis::{Analysis, Ty};
use crate::ast::{AssignOp, BinaryOp, Expr, ExprKind, Item, Node, Program, StmtKind, UnaryOp, in_block};
use crate::span::Span;

pub fn advice(src: &str, program: &Program, analysis: &Analysis) -> Vec<Lint> {
    let mut lints = Vec::new();
    let mut look = |node: Node| {
        let Node::Stmt(stmt) = node else { return };
        let StmtKind::Assign { target, op: AssignOp::Assign, value } = &stmt.kind else { return };
        lints.extend(found(src, analysis, stmt.span, target, value));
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

fn found(src: &str, analysis: &Analysis, line: Span, target: &Expr, value: &Expr) -> Option<Lint> {
    let text = |expr: &Expr| &src[expr.span.start..expr.span.end];
    let ExprKind::Index { object: map, index: key } = &target.kind else { return None };
    let ExprKind::Binary { left, op, right } = &value.kind else { return None };
    let op = match op {
        BinaryOp::Add => "+=",
        BinaryOp::Sub => "-=",
        BinaryOp::Mul => "*=",
        _ => return None,
    };
    let ExprKind::ElseValue { expr: old, fallback } = &left.kind else { return None };
    let (get, looked_up) = method(method(old, "copy", 0).map_or(old, |(get, _)| get), "get", 1)?;
    let looked_up = match &looked_up?.kind {
        ExprKind::Unary { op: UnaryOp::Ref, expr } => expr,
        _ => looked_up?,
    };
    // With only names and numbers, nothing else happens in between, and each of them gives the same twice.
    let is_plain = [map, looked_up, right].into_iter().all(is_path) && matches!(fallback.kind, ExprKind::Literal(_));
    // `words[w.copy()]` and `words[str(w)]` have the same key as `words.get(w)` and `words.get(&w)`.
    let copied = method(key, "copy", 0).map(|(key, _)| key).or_else(|| made_by_str(key));
    let own_key = copied.unwrap_or(key);
    let is_same = text(map) == text(get) && text(own_key) == text(looked_up);
    let (span, ty) = analysis.value_around(map.span)?;
    let Ty::Map(key_type, _) = ty.target() else { return None };
    if !is_plain || !is_same || *span != map.span {
        return None;
    }
    // `get_or_insert` only makes the copy in `word.copy()` for a new key. The one in `str(word)` is always made.
    let given = match copied {
        Some(word) if **key_type == Ty::named("str") => format!("{}.copy()", text(word)),
        _ => text(key).to_string(),
    };
    let new = format!("*{}.get_or_insert({given}, {}) {op} {}", text(map), text(fallback), text(right));
    Some(Lint {
        rule: "two-lookups",
        severity: Severity::Warning,
        code: None,
        message: "this looks for the same key twice".to_string(),
        span: line,
        labels: Vec::new(),
        notes: Vec::new(),
        help: Some(format!("write `{new}`")),
        fix: Some(Fix { title: "Use `get_or_insert`".to_string(), safe: true, edits: vec![(line, new)] }),
        more: Vec::new(),
        unused: false,
    })
}

/// `x` and the first argument of `x.name(..)`.
fn method<'a>(expr: &'a Expr, name: &str, count: usize) -> Option<(&'a Expr, Option<&'a Expr>)> {
    let ExprKind::Call { callee, args } = &expr.kind else { return None };
    let ExprKind::Field { object, field } = &callee.kind else { return None };
    (field.name == name && args.len() == count).then(|| (&**object, args.first().map(|arg| &arg.value)))
}

/// `x` in `str(x)`.
fn made_by_str(expr: &Expr) -> Option<&Expr> {
    let ExprKind::Call { callee, args } = &expr.kind else { return None };
    match (&callee.kind, &args[..]) {
        (ExprKind::Ident(name), [arg]) if name == "str" => Some(&arg.value),
        _ => None,
    }
}

/// A name, a field of it, or something that is written out.
fn is_path(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Ident(_) | ExprKind::Literal(_) => true,
        ExprKind::Field { object, .. } => is_path(object),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use crate::analysis::Analysis;
    use crate::lint::{Lint, Severity, apply, check_project};
    use crate::modules::tests::project_in;

    const START: &str = "pub struct Counter { seen: [str: int], n: int }

pub struct Seat { row: int, name: str }

pub fn go(m: &mut [str: int], xs: &mut [int], c: &mut Counter, word: &str, n: int, taken: &mut [Seat: int], seat: &Seat) {
    let mut ages: [int: float] = [:]
    let mine = seat.copy()
    let own = str(word)
    ";
    const END: &str = "
    print(m, xs, c.n, word, n, ages, own, taken)
}
";

    fn lints(src: &str) -> Vec<Lint> {
        let project = project_in(&format!("--- main.kr\n{src}"));
        let analysis = Analysis::of_project(&project, &project.files[0].program, |f| f.module == 0);
        check_project(&project, &analysis)
    }

    /// The line after the fix. None if there is no advice.
    fn fixed(code: &str) -> Option<String> {
        let found = lints(&format!("{START}{code}{END}"));
        let errors = |lints: &[Lint]| lints.iter().any(|l| l.severity == Severity::Error);
        assert!(!errors(&found), "{code}: {found:?}");
        let fix = found.into_iter().find(|l| l.rule == "two-lookups")?.fix.expect("a fix");
        assert!(fix.safe, "{code}");
        let after = apply(&format!("{START}{code}{END}"), fix.edits);
        let found = lints(&after);
        assert!(!errors(&found) && found.iter().all(|l| l.rule != "two-lookups"), "{after}: {found:?}");
        Some(after.strip_prefix(START)?.strip_suffix(END)?.to_string())
    }

    #[test]
    fn counting_with_two_lookups() {
        for (code, want) in [
            ("m[word.copy()] = (m.get(word).copy() else 0) + 1", "*m.get_or_insert(word.copy(), 0) += 1"),
            ("m[str(word)] = (m.get(word).copy() else 5) * n", "*m.get_or_insert(word.copy(), 5) *= n"),
            ("ages[n] = (ages.get(n).copy() else 0.5) - 1.5", "*ages.get_or_insert(n, 0.5) -= 1.5"),
            ("m[own.copy()] = (m.get(&own).copy() else 0) + 1", "*m.get_or_insert(own.copy(), 0) += 1"),
            ("m[own.copy()] = (m.get(own).copy() else 0) + 1", "*m.get_or_insert(own.copy(), 0) += 1"),
            ("ages[c.n] = (ages.get(c.n).copy() else 0.0) + 1.0", "*ages.get_or_insert(c.n, 0.0) += 1.0"),
            ("c.seen[word.copy()] = (c.seen.get(word).copy() else 0) + c.n", "*c.seen.get_or_insert(word.copy(), 0) += c.n"),
            ("taken[seat.copy()] = (taken.get(seat).copy() else 0) + 1", "*taken.get_or_insert(seat.copy(), 0) += 1"),
            ("taken[mine.copy()] = (taken.get(&mine).copy() else 0) + 1", "*taken.get_or_insert(mine.copy(), 0) += 1"),
        ] {
            assert_eq!(fixed(code).as_deref(), Some(want), "{code}");
        }
    }

    #[test]
    fn other_lines_stay() {
        for code in [
            // A list, another key, another map, and lines in which more happens.
            "xs[n] = (xs.get(n).copy() else 0) + 1",
            "ages[n] = (ages.get(n + 1).copy() else 0.0) + 1.0",
            "ages[1] = (ages.get(n).copy() else 0.0) + 1.0",
            "m[word.copy()] = (c.seen.get(word).copy() else 0) + 1",
            "m[word.copy()] = (m.get(word).copy() else xs.len() as int) + 1",
            "m[word.copy()] = (m.get(word).copy() else 0) + (m.len() as int)",
            "m[word.copy()] = 1 + (m.get(word).copy() else 0)",
            "m[word.copy()] = (m.get(word).copy() else 0)",
            "*m.get_or_insert(word.copy(), 0) += 1",
        ] {
            assert_eq!(fixed(code), None, "{code}");
        }
    }
}
