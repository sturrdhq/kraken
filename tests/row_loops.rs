//! A loop looks up a list like `c[i]` once before it starts, if nothing in the loop can change which list that is. Each case
//! here is one where that could go wrong. What they print was made with Kraken 0.6.0, which looked it up in every round.

mod common;

use std::collections::BTreeMap;

use common::{Source, blocks_left, text};

macro_rules! file {
    ($name:literal) => {
        include_str!(concat!("row_loops/", $name))
    };
}

/// Each has its crashes in `messages.txt`, as they are printed.
const CASES: [&str; 3] = [file!("cases.kr"), file!("cases.txt"), file!("cases.messages.txt")];
const LONG: [&str; 3] = [file!("long.kr"), file!("long.txt"), file!("long.messages.txt")];
/// These have hundreds of crashes, so `crashes.txt` only says how often each one happens.
const HARD: [&str; 3] = [file!("hard.kr"), file!("hard.txt"), file!("hard.crashes.txt")];
const HARD_2: [&str; 3] = [file!("hard2.kr"), file!("hard2.txt"), file!("hard2.crashes.txt")];
const HARD_3: [&str; 3] = [file!("hard3.kr"), file!("hard3.txt"), file!("hard3.crashes.txt")];
const HARD_4: [&str; 3] = [file!("hard4.kr"), file!("hard4.txt"), file!("hard4.crashes.txt")];
const NAMES: [&str; 2] = [file!("names.kr"), file!("names.txt")];

/// What a program prints, and its messages.
fn run(code: &str, how: &str) -> (String, String) {
    let out = Source::new("row_loops", code).kraken(&["run", how]);
    (text(&out.stdout), text(&out.stderr))
}

/// How often each crash is in the messages, by its place.
fn crashes(messages: &str) -> String {
    let mut count: BTreeMap<String, usize> = BTreeMap::new();
    let lines: Vec<&str> = messages.lines().collect();
    for pair in lines.windows(2) {
        if let Some(what) = pair[0].strip_prefix("kraken panic: ") {
            let place = pair[1].trim().trim_start_matches("--> ");
            *count.entry(format!("{place} {what}")).or_default() += 1;
        }
    }
    count.iter().map(|(crash, times)| format!("{crash} x {times}\n")).collect()
}

#[test]
fn a_loop_does_the_same_as_without_a_lookup_before_it() {
    for [code, prints, says] in [CASES, LONG] {
        for how in ["--debug", "--release"] {
            assert_eq!(run(code, how), (prints.to_string(), says.to_string()), "{how}");
        }
    }
    // In a debug build, a few of these crash because a number overflows.
    for [code, prints, crash] in [HARD, HARD_2, HARD_3, HARD_4] {
        let (printed, said) = run(code, "--release");
        assert_eq!((printed, crashes(&said)), (prints.to_string(), crash.to_string()));
    }
}

/// A method can have the name of a built-in one and still change its object. And a small number overflows in `m[y + 1]`.
#[test]
fn names_and_small_numbers() {
    // In a debug build, the overflow is a crash.
    assert_eq!(run(NAMES[0], "--release").0, NAMES[1]);
    let long = "fn above(m: &[[int]], y: u8) -> int { let mut sum = 0; for j in 0..70 { sum += m[y + 1][j] }; return sum }\n\
        fn main() {\n    let mut m: [[int]] = []\n    for i in 0..300 { let mut row: [int] = []; for _ in 0..70 { row.push(i) }; m.push(row) }\n    \
        print(above(&m, 5), above(&m, 254), above(&m, 255))\n}\n";
    assert_eq!(run(long, "--release").0, "420 17850 0\n");
    let (printed, said) = run(long, "--debug");
    assert!(printed.is_empty() && said.contains("overflow"), "{printed}{said}");
}

#[test]
fn nothing_outside_of_a_list_is_used() {
    for [code, prints, _] in [CASES, LONG, HARD, HARD_2, HARD_3, HARD_4] {
        assert_eq!(blocks_left(code), (prints.to_string(), 0));
    }
    assert_eq!(blocks_left(NAMES[0]), (NAMES[1].to_string(), 0));
}
