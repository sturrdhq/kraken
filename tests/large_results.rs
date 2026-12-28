//! Values that don't fit in registers, on their way from a function into a variable and into the next function.

mod common;

use common::{blocks_left, must_run, programs, wrong_ones};

const RUN: &str = include_str!("programs/large_results_run.txt");
const ARGUMENTS: &str = include_str!("programs/large_arguments_run.txt");

#[test]
fn a_large_result_is_right_wherever_it_goes() {
    must_run(RUN, 6);
}

#[test]
fn a_large_argument_belongs_to_the_function_that_gets_it() {
    must_run(ARGUMENTS, 6);
}

#[test]
fn a_large_value_is_freed_once() {
    let all: Vec<_> = [RUN, ARGUMENTS].into_iter().flat_map(programs).collect();
    let wrong = wrong_ones(&all, |_, code, want| {
        let (printed, blocks) = blocks_left(code);
        (blocks != 0 || printed.lines().ne(want.iter().copied()))
            .then(|| format!("{blocks} blocks stay, and it printed {printed}"))
    });
    assert!(wrong.is_empty(), "{wrong}");
}
