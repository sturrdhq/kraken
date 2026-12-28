//! Structs, enums, optionals and arrays as keys of maps.

mod common;

use common::{blocks_left, must_be_refused, must_run, programs, wrong_ones};

const RUN: &str = concat!(include_str!("programs/struct_keys_run.txt"), "\n", include_str!("programs/struct_keys_library_run.txt"));

#[test]
fn keys_made_of_others_are_found_again() {
    must_run(RUN, 17);
}

#[test]
fn the_error_says_which_field_is_no_key() {
    must_be_refused(include_str!("programs/struct_keys_refused.txt"), 16);
}

/// A map owns its keys, and the ones that it doesn't keep are closed as well.
#[test]
fn every_key_is_freed_once() {
    let wrong = wrong_ones(&programs(RUN), |_, code, want| {
        let (printed, blocks) = blocks_left(code);
        (blocks != 0 || printed.lines().ne(want.iter().copied()))
            .then(|| format!("{blocks} blocks stay, and it printed {printed}"))
    });
    assert!(wrong.is_empty(), "{wrong}");
}

/// From 60 functions on, a program is compiled in several parts, and the functions of a map are only in one of them.
#[test]
fn large_programs_find_their_keys_too() {
    let more: String = (0..70).map(|i| format!("fn more{i}(n: int) -> int {{ return n * {i} + 1 }}\n")).collect();
    let calls: String = (0..70).map(|i| format!("    sum += more{i}(sum % 7)\n")).collect();
    let more = format!("{more}\nfn all_of_them() -> int {{\n    let mut sum = 1\n{calls}    return sum\n}}\n\nfn main() {{\n");
    let large = RUN.replace("fn main() {\n", &format!("{more}    if all_of_them() == 0 {{ print(\"no\") }}\n"));
    must_run(&large, 17);
}
