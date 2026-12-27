//! Closures that are kept: in a variable, a field, a list, a result or another task.

mod common;

use common::{blocks_left, must_be_refused, must_run};

const RUN: &str = include_str!("programs/stored_closures_run.txt");

#[test]
fn a_closure_can_be_kept() {
    must_run(RUN, 18);
}

#[test]
fn wrong_closures_are_refused() {
    must_be_refused(include_str!("programs/stored_closures_refused.txt"), 22);
}

/// Each copy of a closure counts, so one copy too many stays in memory, and one too few is read after it is gone.
#[test]
fn no_closure_stays_in_memory() {
    for (name, code, want) in common::programs(RUN) {
        // The threads of the tasks have memory of their own.
        if code.contains("std/sync") {
            continue;
        }
        let (printed, blocks) = blocks_left(&code);
        assert!(printed.lines().eq(want.iter().copied()), "{name}: {printed}");
        assert_eq!(blocks, 0, "{name}");
    }
}
