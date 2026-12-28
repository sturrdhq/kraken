//! Values that don't fit in registers, on their way from a function into a variable.

mod common;

use common::{blocks_left, must_run, programs, wrong_ones};

const RUN: &str = include_str!("programs/large_results_run.txt");

#[test]
fn a_large_result_is_right_wherever_it_goes() {
    must_run(RUN, 6);
}

#[test]
fn a_large_result_is_freed_once() {
    let wrong = wrong_ones(&programs(RUN), |_, code, want| {
        let (printed, blocks) = blocks_left(code);
        (blocks != 0 || printed.lines().ne(want.iter().copied()))
            .then(|| format!("{blocks} blocks stay, and it printed {printed}"))
    });
    assert!(wrong.is_empty(), "{wrong}");
}
