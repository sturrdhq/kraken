//! Closures for `update`, `update_with`, `with_lock` and `with_lock_with` of a `Mutex`.

mod common;

use common::{blocks_left, must_be_refused, must_run, programs, wrong_ones};

const RUN: &str = include_str!("programs/lock_closures_run.txt");

#[test]
fn a_closure_can_use_what_is_outside_of_the_lock() {
    must_run(RUN, 28);
}

/// Another task can change the value as soon as the lock is free, so no pointer into it may get out.
#[test]
fn nothing_gets_out_of_the_lock() {
    must_be_refused(include_str!("programs/lock_closures_refused.txt"), 51);
}

/// What a closure gives away is closed by whoever has it then, and what it doesn't give away by the closure.
#[test]
fn what_a_closure_gives_away_is_closed_once() {
    let wrong = wrong_ones(&programs(RUN), |_, code, want| {
        let (printed, blocks) = blocks_left(code);
        (blocks != 0 || printed.lines().ne(want.iter().copied()))
            .then(|| format!("{blocks} blocks stay, and it printed {printed}"))
    });
    assert!(wrong.is_empty(), "{wrong}");
}
