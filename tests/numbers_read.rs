//! A pointer to a number where a number is needed: `r + 1` for `*r + 1`.

mod common;

use common::{Source, must_be_refused, must_run, programs, text, wrong_ones};

/// Where a line needs a `*` without the rule, the line with it is in a comment `//~` below.
const RUN: &str = include_str!("programs/numbers_read_run.txt");

#[test]
fn a_pointer_to_a_number_is_read_where_a_number_is_needed() {
    must_run(RUN, 10);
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
    must_be_refused(include_str!("programs/numbers_read_refused.txt"), 15);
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
    let mut parts = code.split("main.kr:");
    let mut out = parts.next().unwrap_or_default().to_string();
    for part in parts {
        let line = part.len() - part.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let rest = part[line..].strip_prefix(':').unwrap_or(&part[line..]);
        out += &format!("main.kr:{}{}", &part[..line], rest.trim_start_matches(|c: char| c.is_ascii_digit()));
    }
    out
}
