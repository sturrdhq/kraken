//! A pointer to a number where a number is needed: `r + 1` for `*r + 1`.

mod common;

use common::{Source, must_be_refused, must_be_the_same, must_run, text};

/// Where a line needs a `*` without the rule, the line with it is in a comment `//~` below.
const RUN: &str = include_str!("programs/numbers_read_run.txt");

/// The library takes numbers in the same way.
const LIBRARY: &str = r#"=== library
import { BTreeMap, Set } from "std/collections"
import "std/json"

struct Page { number: int }

fn all(r: &int, on: &bool) {
    let mut seen = Set.of(&[1])
    print(seen.insert(r), seen.insert(r), seen.contains(r))
    let mut names = BTreeMap[int, str].new()
    let _ = names.insert(r, "four")
    print(names.get(r) else "none")
    print(json.stringify(&Page(number: r)), json.stringify(r), json.stringify(on))
}

fn main() { all(&4, &true) }
//> true false true
//> four
//> {"number":4} 4 true
"#;

#[test]
fn a_pointer_to_a_number_is_read_where_a_number_is_needed() {
    must_run(RUN, 11);
    must_run(LIBRARY, 0);
}

#[test]
fn the_program_is_the_same_as_with_the_signs() {
    must_be_the_same(RUN, 8);
}

#[test]
fn where_a_number_is_not_enough_the_error_says_what_to_write() {
    must_be_refused(include_str!("programs/numbers_read_refused.txt"), 24);
}

/// Each line that a help shows is right: with it in the place of the wrong one, the program runs.
#[test]
fn the_line_in_the_help_is_right() {
    let lines = [
        ("let a = 1", "let r = &a", "print(half(&r))", "print(half(r))", "0\n"),
        ("let a = 5", "let r = &a", "let b: float = &r; print(b)", "let b: float = r as float; print(b)", "5\n"),
        ("let a = 5", "let b: float = &a; print(b)", "", "let b: float = a as float; print(b)", "5\n"),
        ("let mut a = 1", "let n = &mut a", "print([n, 0])", "print([*n, 0])", "[1, 0]\n"),
        ("let mut a = 1", "let n = &mut a", "print([\"a\": n, \"a\": 2])", "print([\"a\": *n, \"a\": 2])", "{\"a\": 2}\n"),
        ("let mut a = 1", "let n = &mut a", "print(if a_is_on() { n } else { 0 })", "print(if a_is_on() { *n } else { 0 })", "1\n"),
        ("let mut a = 1", "let n = &mut a", "print(a_is_on() ? n : 0)", "print(a_is_on() ? *n : 0)", "1\n"),
        ("let xs = [3]", "let mut best = &xs[0]", "best += 1; print(best)", "let mut best: int = xs[0]", "4\n"),
        ("let xs = [3]", "let mut best: &int = &xs[0]", "best = 7; print(best)", "let mut best: int = xs[0]", "7\n"),
        ("let xs = [3]", "let mut best = xs.get(0) else { return }", "best += 1; print(best)", "let mut best: int = xs.get(0) else { return }", "4\n"),
        ("let xs = [3]", "if let mut best = xs.get(0) {", "best += 1; print(best) }", "if let mut best: int = xs.get(0) {", "4\n"),
        ("let xs = [3]", "if let best: float = xs.get(0) {", "print(best as float) }", "if let best = xs.get(0) {", "3\n"),
        ("let xs = [\"3\"]", "if let best: i32 = xs[0].parse_int() {", "print(best as i32) }", "if let best = xs[0].parse_int() {", "3\n"),
        ("let mut a = 1", "let n = &mut a", "print(if a_is_on() { n } else if a_is_on() { 4 } else { 0 })", "print(if a_is_on() { *n } else if a_is_on() { 4 } else { 0 })", "1\n"),
        ("let xs = [3]", "let mut best = a_is_on() ? &xs[0] : &xs[1]", "best += 1; print(best)", "let mut best: int = a_is_on() ? xs[0] : xs[1]", "4\n"),
        ("let xs = [3]", "let mut best = first(&xs, |x| x > 1)", "best += 1; print(best)", "let mut best: int = first(&xs, |x| x > 1)", "4\n"),
    ];
    let wrong: Vec<String> = lines.iter().filter_map(|(first, second, third, right, output)| {
        let functions = "fn half(x: int) -> int { return x / 2 }\n\nfn a_is_on() -> bool { return true }\n\nfn first(xs: &[int], f: fn(int) -> bool) -> &int { return f(xs[0]) ? &xs[0] : &xs[1] }\n\n";
        let program = |lines: [&str; 3]| format!("{functions}fn main() {{\n    {}\n}}\n", lines.join("\n    "));
        let refused = Source::new("help", &program([first, second, third])).kraken(&["check"]);
        let said = text(&refused.stderr);
        if refused.status.success() || !said.lines().any(|line| line.trim() == *right) {
            return Some(format!("not the line `{right}`: {said}"));
        }
        // The help is for the last line, or for the one where the variable is made.
        let of_second = right.contains("best") || third.is_empty();
        let repaired = if of_second { [*first, *right, *third] } else { [*first, *second, *right] };
        let ran = Source::new("help", &program(repaired)).kraken(&["run"]);
        (text(&ran.stdout) != *output).then(|| format!("`{right}`: {}{}", text(&ran.stdout), text(&ran.stderr)))
    }).collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The message shows the condition as it is written, without the `*` that the checker puts in.
#[test]
fn a_failed_assert_shows_the_pointer_as_it_is_written() {
    for (condition, message) in [("on", "assertion failed: on\n"), ("*on", "assertion failed: *on\n"), ("!on == on", "assertion failed: !on == on\n")] {
        let code = format!("fn check(on: &bool) {{ assert({condition}) }}\n\nfn main() {{ check(&false) }}\n");
        let out = Source::new("a_failed_assert", &code).kraken(&["run"]);
        assert!(!out.status.success() && text(&out.stderr).contains(message), "{message}{}", text(&out.stderr));
    }
}
