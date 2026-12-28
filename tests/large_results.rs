//! Values that don't fit in registers, on their way from a function into a variable and into the next function.

mod common;

use common::{blocks_left, must_run, programs, wrong_ones};

const RUN: &str = include_str!("programs/large_results_run.txt");
const ARGUMENTS: &str = include_str!("programs/large_arguments_run.txt");
const PLACES: &str = include_str!("programs/large_places_run.txt");

#[test]
fn a_large_result_is_right_wherever_it_goes() {
    must_run(RUN, 6);
}

#[test]
fn a_large_argument_belongs_to_the_function_that_gets_it() {
    must_run(ARGUMENTS, 6);
}

#[test]
fn a_large_value_that_was_inside_of_another_one_is_right() {
    must_run(PLACES, 7);
}

#[test]
fn a_large_value_is_freed_once() {
    let all: Vec<_> = [RUN, ARGUMENTS, PLACES].into_iter().flat_map(programs).collect();
    let wrong = wrong_ones(&all, |_, code, want| {
        let (printed, blocks) = blocks_left(code);
        (blocks != 0 || printed.lines().ne(want.iter().copied()))
            .then(|| format!("{blocks} blocks stay, and it printed {printed}"))
    });
    assert!(wrong.is_empty(), "{wrong}");
}

/// If a function gives its large argument on and does nothing after that, the call can become a jump and take no stack, as
/// with a small argument. On ARM, clang makes a copy for each call.
#[test]
#[cfg(target_arch = "x86_64")]
fn a_large_argument_that_goes_on_takes_no_stack() {
    let code = "struct Big { a: int, b: int, c: int, d: int }

fn end(big: Big, n: int) -> int { return big.a * 3 + big.d + n }

fn down(big: Big, n: int) -> int {
    if n == 0 { return end(big, 4) }
    return down(big, n - 1)
}

fn even(big: Big, n: int) -> int { return n == 0 ? big.a : odd(big, n - 1) }

fn odd(big: Big, n: int) -> int { return n == 0 ? big.b : even(big, n - 1) }

fn main() {
    print(down(Big(a: 1, b: 2, c: 3, d: 4), 5000000), even(Big(a: 1, b: 2, c: 3, d: 4), 5000001))
}
";
    let out = common::Source::new("goes_on", code).kraken(&["run", "--release"]);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "11 2\n", "{}", String::from_utf8_lossy(&out.stderr));
}
