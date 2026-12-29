//! Lists that are written with fixed values: which ones stay in the program, and that nobody can see a difference.

mod common;

use common::{Source, blocks_left, must_be_refused, must_run, programs, text, wrong_ones};

const RUN: &str = include_str!("programs/fixed_tables_run.txt");
/// Each function gives C a list in another way, and C changes it.
const C_WRITES: &str = include_str!("programs/fixed_tables_in_c.kr");

/// The C code of a program.
fn c_code(code: &str) -> String {
    let out = Source::new("tables", code).kraken(&["emit-c"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    text(&out.stdout)
}

#[test]
fn a_list_is_the_same_at_every_call() {
    must_run(RUN, 12);
}

#[test]
fn a_list_is_the_same_at_every_call_in_a_release_build() {
    let wrong = wrong_ones(&programs(RUN), |name, code, want| {
        let out = Source::new(name, code).kraken(&["run", "--release"]);
        let printed = text(&out.stdout);
        (printed.lines().ne(want.iter().copied())).then(|| format!("printed {printed}{}", text(&out.stderr)))
    });
    assert!(wrong.is_empty(), "{wrong}");
}

#[test]
fn no_list_leaves_memory() {
    let wrong = wrong_ones(&programs(RUN), |_, code, _| {
        let (_, blocks) = blocks_left(code);
        (blocks != 0).then(|| format!("{blocks} blocks stay"))
    });
    assert!(wrong.is_empty(), "{wrong}");
}

/// Whatever changes a list, takes it over or closes something in it gets a new one at each call.
#[test]
fn only_a_list_that_is_read_stays_in_the_program() {
    let wrong = wrong_ones(&programs(RUN), |name, code, _| {
        let has_table = c_code(code).contains(" _kr_table_");
        (has_table != name.starts_with("kept")).then(|| format!("has a table: {has_table}"))
    });
    assert!(wrong.is_empty(), "{wrong}");
}

#[test]
fn a_kept_list_takes_no_memory() {
    let code = "fn sum(f: &fn(int) -> int) -> int {
    let mut n = 0
    for row in [[1, 2], [3, 4]] { for x in row { n += f(x) } }
    return n
}

fn main() { print(sum(|x| x + 1), sum(|x| x * 2)) }
";
    let c = c_code(code);
    let functions = &c[c.find("/* Forward function declarations */").expect("the functions of the program")..];
    assert!(functions.contains(" _kr_table_") && !functions.contains("malloc("), "{functions}");
}

#[test]
fn an_address_in_a_kept_list_ends_with_it() {
    must_be_refused(include_str!("programs/fixed_tables_refused.txt"), 2);
}

/// Kraken gives C a `const` pointer, but C can still write there: `memchr` turns it into another one.
#[test]
fn c_gets_a_list_of_its_own() {
    let out = Source::new("in_c", C_WRITES).kraken(&["run"]);
    let line = "2 9 2 9 2 9 2 9 2 9 2 9 2 9 2 9 2 9 4 6\n";
    assert_eq!(text(&out.stdout), line.repeat(2), "{}", text(&out.stderr));
    let c = c_code(C_WRITES);
    let tables: Vec<&str> = c.lines().filter(|line| line.contains(" _kr_table_") && line.contains("static const")).collect();
    // Only `only_read` has one, with two lists in it.
    assert_eq!(tables.len(), 3, "{tables:?}");
}
