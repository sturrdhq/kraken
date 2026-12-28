//! A loop looks up a list like `c[i]` once before it starts, if nothing in the loop can change which list that is. Each case
//! here is one where that could go wrong. What they print was made with Kraken 0.6.0, which looked it up in every round.

mod common;

use common::{Source, blocks_left, text};

const CASES: &str = include_str!("row_loops/cases.kr");
const CASES_PRINT: &str = include_str!("row_loops/cases.txt");
/// The crashes, each with its place.
const CASES_SAY: &str = include_str!("row_loops/cases.messages.txt");
const NAMES: &str = include_str!("row_loops/names.kr");
const NAMES_PRINT: &str = include_str!("row_loops/names.txt");

/// What a program prints, and its messages.
fn run(code: &str, how: &str) -> (String, String) {
    let out = Source::new("row_loops", code).kraken(&["run", how]);
    (text(&out.stdout), text(&out.stderr))
}

#[test]
fn a_loop_does_the_same_as_without_a_lookup_before_it() {
    for how in ["--debug", "--release"] {
        assert_eq!(run(CASES, how), (CASES_PRINT.to_string(), CASES_SAY.to_string()), "{how}");
    }
}

/// A method can have the name of a built-in one and still change its object. And a small number overflows in `m[y + 1]`.
#[test]
fn names_and_small_numbers() {
    // In a debug build, the overflow is a crash.
    assert_eq!(run(NAMES, "--release").0, NAMES_PRINT);
}

#[test]
fn nothing_outside_of_a_list_is_used() {
    assert_eq!(blocks_left(CASES), (CASES_PRINT.to_string(), 0));
    assert_eq!(blocks_left(NAMES), (NAMES_PRINT.to_string(), 0));
}
