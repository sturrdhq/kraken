//! `kraken lint`: finds mistakes and untidy code, explains them, and fixes the simple ones.

use crate::analysis::Analysis;
use crate::ast::Program;
use crate::checker;
use crate::lexer;
use crate::parser;
use crate::span::{Diagnostic, SourceFile, Span};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    /// Breaks a rule of the language.
    Error,
    /// Allowed, but probably a mistake or harder to read.
    Warning,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Lint {
    /// The rule's name. Warnings can be switched off with `// lint: allow(name)`.
    pub rule: &'static str,
    pub severity: Severity,
    pub message: String,
    pub span: Span,
    pub help: Option<String>,
    pub fix: Option<Fix>,
    /// Editors fade code that isn't used.
    pub unused: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Fix {
    pub title: String,
    /// Safe fixes never change what the program does, so `--fix` applies them.
    pub safe: bool,
    pub edits: Vec<(Span, String)>,
}

/// Checks a parsed program. The type checker decides what is an error, and the analysis adds
/// warnings, advice and fixes.
pub fn check(src: &str, program: &Program, analysis: &Analysis) -> Vec<Lint> {
    let (mut advice, mut lints): (Vec<Lint>, Vec<Lint>) = analysis
        .lints
        .iter()
        .cloned()
        .partition(|l| l.severity == Severity::Error);
    remove_allowed(src, &mut lints);
    for diag in checker::check_with_recovery(program).1 {
        let (start, end) = (diag.span.start, diag.span.end);
        let closest = advice
            .iter()
            .enumerate()
            .filter(|(_, l)| l.span.start == start || l.span.end == end)
            .min_by_key(|(_, l)| l.span.start.abs_diff(start) + l.span.end.abs_diff(end))
            .map(|(i, _)| i);
        let found = closest.map(|i| advice.remove(i));
        lints.push(Lint {
            rule: found.as_ref().map_or("error", |l| l.rule),
            severity: Severity::Error,
            message: diag.message,
            span: diag.span,
            help: found.as_ref().and_then(|l| l.help.clone()).or(diag.note),
            fix: found.and_then(|l| l.fix),
            unused: false,
        });
    }
    lints.sort_by_key(|l| (l.span.start, l.span.end));
    lints
}

/// `// lint: allow(rule)` switches a warning off for its own line and the line below. Two rules are
/// written `allow(one, two)`.
fn remove_allowed(src: &str, lints: &mut Vec<Lint>) {
    if !src.contains("lint: allow(") {
        return;
    }
    let lines: Vec<&str> = src.lines().collect();
    let allows = |line: usize, rule: &str| {
        lines
            .get(line)
            .and_then(|l| l.split_once("// lint: allow("))
            .and_then(|(_, rest)| rest.split_once(')'))
            .is_some_and(|(rules, _)| rules.split(',').any(|r| r.trim() == rule))
    };
    lints.retain(|lint| {
        let line = src[..lint.span.start].matches('\n').count();
        let above = line > 0 && allows(line - 1, lint.rule);
        !above && !allows(line, lint.rule)
    });
}

/// Applies every safe fix, and repeats while that uncovers more. Returns the new text and the
/// number of fixes.
pub fn fix_all(src: &str) -> Result<(String, usize), Vec<Diagnostic>> {
    let mut text = src.to_string();
    let mut total = 0;
    for _ in 0..10 {
        let tokens = lexer::lex(&text)?;
        let program = parser::parse(&tokens)?;
        let mut edits: Vec<(Span, String)> = Vec::new();
        let mut applied = 0;
        let lints = check(&text, &program, &Analysis::new(&program));
        for fix in lints.into_iter().filter_map(|l| l.fix) {
            let overlaps = fix.edits.iter().any(|(new, _)| {
                edits
                    .iter()
                    .any(|(old, _)| new.start <= old.end && old.start <= new.end)
            });
            if fix.safe && !overlaps {
                edits.extend(fix.edits);
                applied += 1;
            }
        }
        if applied == 0 {
            break;
        }
        let next = apply(&text, edits);
        if lexer::lex(&next).and_then(|t| parser::parse(&t)).is_err() {
            break;
        }
        text = next;
        total += applied;
    }
    Ok((text, total))
}

pub fn apply(src: &str, mut edits: Vec<(Span, String)>) -> String {
    edits.sort_by_key(|(span, _)| (span.start, span.end));
    let mut out = String::with_capacity(src.len());
    let mut pos = 0;
    for (span, text) in edits {
        out.push_str(&src[pos..span.start]);
        out.push_str(&text);
        pos = span.end;
    }
    out.push_str(&src[pos..]);
    out
}

// -------------------------------------------------------------------------------------------------
// Printing in the terminal
// -------------------------------------------------------------------------------------------------

/// Terminal colours, or nothing when the output isn't a terminal.
pub struct Style {
    pub color: bool,
}

impl Style {
    fn paint(&self, code: &str, text: &str) -> String {
        if self.color && !text.is_empty() {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_string()
        }
    }

    pub fn error(&self, text: &str) -> String {
        self.paint("1;38;5;203", text)
    }

    pub fn warning(&self, text: &str) -> String {
        self.paint("1;38;5;221", text)
    }

    pub fn bold(&self, text: &str) -> String {
        self.paint("1", text)
    }

    pub fn quiet(&self, text: &str) -> String {
        self.paint("38;5;73", text)
    }
}

pub fn render(lint: &Lint, file: &SourceFile, style: &Style) -> String {
    let (line, col) = file.line_col(lint.span.start);
    let (end_line, end_col) = file.line_col(lint.span.end);
    let source = file.line_text(line);
    let number = line.to_string();
    let pad = " ".repeat(number.len());
    let width = if end_line == line && end_col > col {
        end_col - col
    } else {
        source
            .trim_end()
            .chars()
            .count()
            .saturating_sub(col - 1)
            .max(1)
    };
    // Tabs are kept, so the marks line up in any terminal.
    let before: String = source
        .chars()
        .take(col - 1)
        .map(|c| if c == '\t' { '\t' } else { ' ' })
        .collect();
    let (word, marks) = match lint.severity {
        Severity::Error => (style.error("error"), style.error(&"^".repeat(width))),
        Severity::Warning => (style.warning("warning"), style.warning(&"^".repeat(width))),
    };
    let bar = style.quiet("|");
    let mut out = format!(
        "{word}{}\n{pad}{} {}\n{pad} {bar}\n{} {bar} {source}\n{pad} {bar} {before}{marks}\n",
        style.bold(&format!(": {}", lint.message)),
        style.quiet("-->"),
        style.quiet(&format!("{}:{line}:{col}", file.name)),
        style.quiet(&number),
    );
    if let Some(help) = &lint.help {
        out.push_str(&format!(
            "{pad} {} {}: {help}\n",
            style.quiet("="),
            style.bold("help")
        ));
    }
    if lint.severity == Severity::Warning {
        out.push_str(&format!("{pad} {} rule: {}\n", style.quiet("="), lint.rule));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lints(src: &str) -> Vec<Lint> {
        let tokens = lexer::lex(src).expect("lexes");
        let program = parser::parse(&tokens).expect("parses");
        check(src, &program, &Analysis::new(&program))
    }

    /// The rules a file breaks, with the text each one points at.
    fn found(src: &str) -> Vec<(&'static str, String)> {
        lints(src)
            .into_iter()
            .map(|l| (l.rule, src[l.span.start..l.span.end].to_string()))
            .collect()
    }

    /// Lints statements inside a `main` that already has a few names to use.
    fn in_main(body: &str) -> Vec<(&'static str, String)> {
        found(&format!("{PRELUDE}fn main() {{\n{body}\n}}"))
    }

    const PRELUDE: &str = "\
struct User { name: str, age: int }
struct Node { value: int, next: &mut Node? }
enum Shape { Circle(r: f64), Rect(w: f64, h: f64), Dot }
fn _show(_u: &User) {}
fn _birthday(u: &mut User) { u.age += 1 }
fn _two(_a: &mut User, _b: &User) {}
fn _area(s: &Shape) -> f64 fails &str {
    when s {
        Circle(r) { return r }
        Rect(w, h) { return w * h }
        Dot { fail \"no area\" }
    }
}
fn _find(id: int) -> User? { return id == 1 ? User(name: str(\"a\"), age: id) : none }
";

    #[track_caller]
    fn expect(body: &str, want: &[(&str, &str)]) {
        let got = in_main(body);
        let got: Vec<(&str, &str)> = got.iter().map(|(r, t)| (*r, t.as_str())).collect();
        assert_eq!(got, want, "in:\n{body}");
    }

    #[test]
    fn good_programs_are_clean() {
        assert_eq!(found(include_str!("../examples/showcase.kr")), []);
        expect("", &[]);
    }

    #[test]
    fn examples_in_the_design_document_have_no_warnings() {
        let design = include_str!("../DESIGN.md");
        let mut checked = 0;
        for block in design.split("```kraken\n").skip(1) {
            let code = block.split("```").next().unwrap_or_default();
            // Many examples are only part of a file, so skip the ones that aren't a program.
            let Ok(program) = lexer::lex(code).and_then(|t| parser::parse(&t)) else {
                continue;
            };
            if checker::check(&program).is_err() {
                continue;
            }
            checked += 1;
            let lints: Vec<Lint> = check(code, &program, &Analysis::new(&program))
                .into_iter()
                .filter(|l| !l.rule.starts_with("unused-"))
                .collect();
            assert_eq!(lints, [], "in:\n{code}");
        }
        assert!(checked > 0);
    }

    #[test]
    fn when_has_to_cover_everything() {
        let src = "enum Shape { Circle(r: f64), Rect(w: f64, h: f64) }\nfn area(s: &Shape) -> f64 {\n    when s {\n        Circle(r) { return r }\n    }\n}";
        let all = lints(src);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].rule, "missing-arm");
        assert_eq!(
            all[0].help.as_deref(),
            Some("add a `Rect(w, h) { ... }` arm")
        );
        let fixed = apply(src, all[0].fix.clone().expect("fix").edits);
        assert!(fixed.contains("Circle(r) { return r }\nRect(w, h) {}"));
        expect(
            "let n = 3\nwhen n { 1 { print(1) } }\nwhen n > 2 { true {} }",
            &[
                ("missing-arm", "when n { 1 { print(1) } }"),
                ("missing-arm", "when n > 2 { true {} }"),
            ],
        );
        expect(
            "let s = Shape.Dot\nwhen &s { _ {} Dot {} }",
            &[("duplicate-arm", "Dot")],
        );
        expect(
            "let s = Shape.Dot\nwhen &s { Circle(_a, _b) {} Sqare {} _ {} }",
            &[
                ("wrong-arguments", "Circle(_a, _b)"),
                ("unknown-variant", "Sqare"),
            ],
        );
    }

    #[test]
    fn names_and_types() {
        expect(
            "let count = 1\nprint(cuont)",
            &[("unused-variable", "count"), ("unknown-name", "cuont")],
        );
        expect("let _a: Usre = none", &[("unknown-type", "Usre")]);
        expect("let _s = Dot", &[("unknown-name", "Dot")]);
        expect(
            "{ let x = 1; print(x) }\nprint(x)",
            &[("unknown-name", "x")],
        );
        expect(
            "let u = User(name: str(\"a\"), age: 1)\nprint(u.nam, u.zzz)\nu.birthday()",
            &[
                ("unknown-field", "nam"),
                ("unknown-field", "zzz"),
                ("unknown-method", "birthday"),
            ],
        );
        assert_eq!(
            found("struct a_b {}\nstruct A {}\nfn B() {}\nfn doIt(X: int) { print(X) }"),
            [
                ("naming", "a_b".to_string()),
                ("naming", "B".to_string()),
                ("naming", "doIt".to_string()),
                ("naming", "X".to_string()),
            ]
        );
    }

    #[test]
    fn changing_values() {
        expect("let a = 1\na = 2\nprint(a)", &[("not-mutable", "a")]);
        expect(
            "let u = User(name: str(\"a\"), age: 1)\nu.age = 2\n_birthday(&mut u)\nprint(u.age)",
            &[("not-mutable", "u.age"), ("not-mutable", "&mut u")],
        );
        expect(
            "let l = [1]\nl.push(2)\nfor x in &l { print(x) }",
            &[("not-mutable", "l")],
        );
        // Changing something through a `&mut` pointer doesn't change the variable itself.
        expect(
            "let mut us = [User(name: str(\"a\"), age: 1)]\nlet u: &mut User = &mut us[0]\nu.age += 1",
            &[],
        );
        assert_eq!(
            found("struct U { a: int }\nfn f(u: &U) { u.a = 1 }"),
            [("not-mutable", "u.a".to_string())]
        );
        expect("let mut a = 1\nprint(a)", &[("unused-mut", "a")]);
        expect("let mut a = 1\na += 1", &[("unused-variable", "a")]);
    }

    #[test]
    fn a_list_cannot_change_while_a_loop_reads_it() {
        let src = "fn main() {\n    let mut users = [1]\n    for user in &users {\n        users.push(user.copy())\n    }\n}";
        let all = lints(src);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].rule, "changed-in-loop");
        expect(
            "let mut us = [1]\nfor u in &us { print(u) }\nus.push(2)",
            &[],
        );
    }

    #[test]
    fn errors_and_none() {
        expect(
            "let s = Shape.Dot\nlet _a = _area(&s)",
            &[("unhandled-error", "_area(&s)")],
        );
        expect(
            "let u = _find(1)\nprint(u.name)",
            &[("unhandled-none", "name")],
        );
        expect(
            "let u = _find(1) else { print(1) }\n_show(&u)",
            &[("else-must-exit", "{ print(1) }")],
        );
        expect("let u = _find(1) else { return }\n_show(&u)", &[]);
        expect("fail \"x\"", &[("cannot-fail", "fail \"x\"")]);
        expect(
            "let s = Shape.Dot\nlet _a = try _area(&s)",
            &[("cannot-fail", "try _area(&s)")],
        );
    }

    #[test]
    fn borrows() {
        expect(
            "let mut u = User(name: str(\"a\"), age: 1)\n_two(&mut u, &u)",
            &[("borrowed-twice", "&u")],
        );
    }

    #[test]
    fn calls() {
        expect(
            "_show()\nlet _u = User(name: str(\"a\"))\nlet _v = User(name: str(\"a\"), age: 1, age: 2)\nlet _s = Shape.Rect(1.0)",
            &[
                ("wrong-arguments", "_show()"),
                ("wrong-arguments", "User(name: str(\"a\"))"),
                ("wrong-arguments", "age: 2"),
                ("wrong-arguments", "Shape.Rect(1.0)"),
            ],
        );
    }

    #[test]
    fn flow() {
        expect(
            "return\nprint(1)\nprint(2)",
            &[("unreachable-code", "print(1)\nprint(2)")],
        );
        expect("break", &[("error", "break")]);
        expect(
            "while true { print(1) }\nprint(2)",
            &[("unreachable-code", "print(2)")],
        );
        expect("while true { if 1 > 2 { break } }\nprint(2)", &[]);
        expect("return 1", &[("wrong-return", "1")]);
        assert_eq!(
            found("fn f(a: int) -> int {\n    if a > 1 { return 1 }\n}"),
            [(
                "missing-return",
                "{\n    if a > 1 { return 1 }\n}".to_string()
            )]
        );
        assert_eq!(
            found("fn f(a: int) -> int { if a > 1 { return 1 } else { return 2 } }"),
            []
        );
        assert_eq!(
            found("fn main() {}\nfn f(a: int) {}"),
            [
                ("unused-function", "f".to_string()),
                ("unused-parameter", "a".to_string())
            ]
        );
    }

    #[test]
    fn arrays() {
        assert_eq!(in_main("let mut a = [0; 4]\na[1] = 2\nprint(a[1])"), []);
        assert_eq!(
            in_main("let mut a = [0; 4]\nprint(a[1])"),
            [("unused-mut", "a".to_string())]
        );
        assert_eq!(
            in_main("let n = 1\nlet a = [n; 4]\nprint(a.len())"),
            []
        );
    }

    #[test]
    fn small_mistakes() {
        expect(
            "let mut a = 1\na = a\nprint(a == a, a / 0)",
            &[
                ("self-assign", "a = a"),
                ("self-compare", "a == a"),
                ("divide-by-zero", "0"),
            ],
        );
        expect("if true { print(1) }", &[("constant-condition", "true")]);
    }

    #[test]
    fn comments_switch_rules_off() {
        expect("let a = 1 // lint: allow(unused-variable)", &[]);
        expect("// lint: allow(naming, unused-variable)\nlet aB = 1", &[]);
        expect(
            "let a = 1 // lint: allow(naming)",
            &[("unused-variable", "a")],
        );
    }

    #[test]
    fn safe_fixes_are_applied() {
        let src = "fn main() {\n    let mut on = true\n    if on == true { print(on != true, false == on) }\n}\n";
        let (out, n) = fix_all(src).expect("parses");
        assert_eq!(n, 4);
        assert_eq!(
            out,
            "fn main() {\n    let on = true\n    if on { print(!on, !on) }\n}\n"
        );
    }

    #[test]
    fn printed_like_compiler_errors() {
        let src = "fn main() {\n    let a = 1\n}";
        let file = SourceFile::new("main.kr", src);
        let text = render(&lints(src)[0], &file, &Style { color: false });
        assert_eq!(
            text,
            "warning: `a` is never used\n --> main.kr:2:9\n  |\n2 |     let a = 1\n  |         ^\n  = help: remove it, or call it `_a` if that's on purpose\n  = rule: unused-variable\n"
        );
    }
}
