//! A pointer to a number where a number is needed: `r + 1` for `*r + 1`.

mod common;

use common::{must_be_refused, must_be_the_same, must_run};

/// Where a line needs a `*` without the rule, the line with it is in a comment `//~` below.
const RUN: &str = include_str!("programs/numbers_read_run.txt");

/// The library takes numbers in the same way.
const LIBRARY: &str = r#"=== library
import { BTreeMap, Set } from "std/collections"
import "std/json"

struct Page { number: int }

fn all(r: &int, on: &bool) {
    let mut seen = Set.of(&[1])
    print(seen.insert(r), seen.insert(r), seen.contains(r))
    let mut names = BTreeMap[int, str].new()
    let _ = names.insert(r, "four")
    print(names.get(r) else "none")
    print(json.stringify(&Page(number: r)), json.stringify(r), json.stringify(on))
}

fn main() { all(&4, &true) }
//> true false true
//> four
//> {"number":4} 4 true
"#;

#[test]
fn a_pointer_to_a_number_is_read_where_a_number_is_needed() {
    must_run(RUN, 10);
    must_run(LIBRARY, 0);
}

#[test]
fn the_program_is_the_same_as_with_the_signs() {
    must_be_the_same(RUN, 8);
}

#[test]
fn where_a_number_is_not_enough_the_error_says_what_to_write() {
    must_be_refused(include_str!("programs/numbers_read_refused.txt"), 16);
}
