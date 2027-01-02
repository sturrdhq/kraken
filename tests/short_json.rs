//! `let answer: Json = ["ok": true, "sizes": [1, 2], "note": none]`: what stands where a `Json` is needed becomes one.

mod common;

use common::{blocks_left, must_run, programs, text, wrong_ones, Source};

const RUN: &str = include_str!("programs/short_json_run.txt");

#[test]
fn a_value_becomes_the_same_json_that_stringify_writes() {
    must_run(RUN, 20);
}

/// A text, a list or an object that is given to a `Json` closes with it, and only once.
#[test]
fn nothing_is_left_and_nothing_closes_twice() {
    let all = programs(RUN);
    let wrong = wrong_ones(&all, |_, code, want| {
        let (printed, left) = blocks_left(code);
        (left != 0 || printed.lines().ne(want.iter().copied())).then(|| format!("{left} blocks left, printed {printed}"))
    });
    assert!(wrong.is_empty(), "{wrong}");
}

/// Each mistake is there once, with all of these lines, and no message names what only the compiler writes.
#[test]
fn a_mistake_is_marked_at_its_value() {
    let all = programs(include_str!("programs/short_json_refused.txt"));
    assert!(all.len() > 30);
    let wrong = wrong_ones(&all, |name, code, want| {
        let out = Source::new(name, code).kraken(&["check"]);
        let found = text(&out.stderr);
        let is_once = found.lines().filter(|line| line.starts_with("error")).count() == 1;
        let has_all = want.iter().all(|line| found.contains(line));
        let hidden = ["json/short.kr", "_of(", "_of`", "_part", "_values", "_list", "#found", "#all"].iter().any(|part| found.contains(part));
        (out.status.success() || !is_once || !has_all || hidden).then_some(found)
    });
    assert!(wrong.is_empty(), "{wrong}");
}

/// A function is nothing in JSON, so a `: Json` is no help for a map with one in it.
#[test]
fn a_map_that_is_no_json_gets_no_help_for_it() {
    let code = "import { Json } from \"std/json\"\n\nstruct Job { run: fn() -> int }\n\nfn one() -> int { return 1 }\n\n\
                fn main() {\n    let data = [\"a\": 1, \"b\": Job(run: one)]\n    print(data.len())\n}\n";
    let found = text(&Source::new("no_json", code).kraken(&["check"]).stderr);
    assert!(found.contains("expected `int`, found `Job`") && !found.contains("`Json`"), "{found}");
}
