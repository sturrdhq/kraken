//! An inner loop often becomes a C function of its own. A variable that only this loop uses still has to keep its value
//! until the loop starts again, in the next round of the loop around it. What the programs print was worked out in Python.

mod common;

use common::{Source, text};

const CASES: &str = include_str!("loop_values/cases.kr");
const PRINTS: &str = include_str!("loop_values/cases.txt");

#[test]
fn an_inner_loop_goes_on_with_the_values_of_the_last_round() {
    for how in ["--debug", "--release"] {
        let out = Source::new("loop_values", CASES).kraken(&["run", how]);
        assert_eq!((text(&out.stdout), text(&out.stderr)), (PRINTS.to_string(), String::new()), "{how}");
    }
}
