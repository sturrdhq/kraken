//! A pointer to a number where a number is needed: `r + 1` for `*r + 1`.

mod common;

use common::{Source, must_be_refused, must_run, programs, text, wrong_ones};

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
    must_run(RUN, 10);
    must_run(LIBRARY, 0);
}

#[test]
fn the_program_is_the_same_as_with_the_signs() {
    let all: Vec<_> = programs(RUN).into_iter().filter(|(_, code, _)| code.contains("//~ ")).collect();
    assert!(all.len() > 8);
    let wrong = wrong_ones(&all, |name, code, _| {
        let [short, long] = [code, &with_signs(code)].map(|code| {
            let made = Source::new(name, code).kraken(&["emit-c"]);
            assert!(made.status.success(), "{name}: {}", text(&made.stderr));
            without_columns(&text(&made.stdout))
        });
        let lines = short.lines().zip(long.lines());
        let first = lines.clone().find(|(short, long)| short != long);
        (short != long).then(|| format!("not the same C code: {first:?}"))
    });
    assert!(wrong.is_empty(), "{wrong}");
}

#[test]
fn where_a_number_is_not_enough_the_error_says_what_to_write() {
    must_be_refused(include_str!("programs/numbers_read_refused.txt"), 16);
}

/// The program with the lines from the comments.
fn with_signs(code: &str) -> String {
    let mut lines: Vec<String> = code.lines().map(str::to_string).collect();
    for at in 1..lines.len() {
        if let Some(line) = lines[at].trim_start().strip_prefix("//~ ") {
            lines[at - 1] = line.to_string();
        }
    }
    lines.join("\n")
}

/// The same C code, where a place in the program such as `main.kr:4:12` has only its line: a `*` moves what comes after it.
fn without_columns(code: &str) -> String {
    // The list of all places has them as `{"main.kr", 4, 12},`.
    let place = |line: &str| Some(format!("line {}", line.trim_start().strip_prefix("{\"main.kr\", ")?.split_once(", ")?.0));
    let code: Vec<_> = code.lines().map(|line| place(line).unwrap_or_else(|| line.to_string())).collect();
    let code = code.join("\n");
    let mut parts = code.split("main.kr:");
    let mut out = parts.next().unwrap_or_default().to_string();
    for part in parts {
        let line = part.len() - part.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let rest = part[line..].strip_prefix(':').unwrap_or(&part[line..]);
        out += &format!("main.kr:{}{}", &part[..line], rest.trim_start_matches(|c: char| c.is_ascii_digit()));
    }
    out
}
