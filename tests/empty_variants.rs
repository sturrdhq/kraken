//! Methods with `&mut self` on a variant without fields that is in no variable, such as `Light.Red.turn()`.

mod common;

use common::{blocks_left, must_run, programs, wrong_ones};

const RUN: &str = include_str!("programs/empty_variants_run.txt");

#[test]
fn a_variant_without_fields_can_be_changed_by_its_method() {
    must_run(RUN, 3);
}

#[test]
fn what_a_method_puts_into_it_is_freed_once() {
    let wrong = wrong_ones(&programs(RUN), |_, code, want| {
        let (printed, blocks) = blocks_left(code);
        (blocks != 0 || printed.lines().ne(want.iter().copied()))
            .then(|| format!("{blocks} blocks stay, and it printed {printed}"))
    });
    assert!(wrong.is_empty(), "{wrong}");
}
