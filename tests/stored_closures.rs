//! Closures that are kept: in a variable, a field, a list, a result or another task.

mod common;

use common::{blocks_left, must_be_refused, must_run, programs, wrong_ones};

const RUN: &str = include_str!("programs/stored_closures_run.txt");
/// The ones that need the library: tasks, locks, channels and traits of the language.
const RUN_SYNC: &str = include_str!("programs/stored_closures_sync_run.txt");

#[test]
fn a_closure_can_be_kept() {
    must_run(RUN, 41);
    must_run(RUN_SYNC, 8);
}

#[test]
fn wrong_closures_are_refused() {
    must_be_refused(include_str!("programs/stored_closures_refused.txt"), 31);
    must_be_refused(include_str!("programs/stored_closures_sync_refused.txt"), 1);
}

/// Each copy of a closure counts, so one copy too many stays in memory, and one too few is read after it is gone.
#[test]
fn a_kept_closure_is_closed_once() {
    let all = [programs(RUN), programs(RUN_SYNC)].concat();
    let wrong = wrong_ones(&all, |_, code, want| {
        let (printed, blocks) = blocks_left(code);
        (blocks != 0 || printed.lines().ne(want.iter().copied()))
            .then(|| format!("{blocks} blocks stay, and it printed {printed}"))
    });
    assert!(wrong.is_empty(), "{wrong}");
}
