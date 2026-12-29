//! Freeing a value of a type that contains itself. One that holds no other of its kind is freed at once: see `scc_leaf_exit` in
//! src/codegen_c.rs.

mod common;

use common::{Source, blocks_left, must_run, programs, text, wrong_ones};

const PROGRAMS: &str = include_str!("programs/empty_drop_run.txt");
/// An array of lists with more places than `LEAF_PARTS`, and a struct with one.
const TOO_LONG: [&str; 2] = ["S_Wide(", "A9_L_S_Wide("];

#[test]
fn everything_closes_in_its_order() {
    must_run(PROGRAMS, 12);
}

/// With the address checker, and nothing is left at the end.
#[test]
fn everything_is_freed_once() {
    let wrong = wrong_ones(&programs(PROGRAMS), |_, code, want| {
        let (printed, left) = blocks_left(code);
        (left != 0 || printed.lines().ne(want.iter().copied())).then(|| format!("{left} blocks are left, printed {printed}"))
    });
    assert!(wrong.is_empty(), "{wrong}");
}

/// Every function that prepares a list for values in values looks first if there are any.
#[test]
fn an_empty_value_needs_no_list() {
    let wrong = wrong_ones(&programs(PROGRAMS), |_, code, _| {
        let made = Source::new("empty_drop", code).kraken(&["emit-c"]);
        let c = text(&made.stdout);
        // The list is the variable `_stk`.
        let start = |part: &str| part.find("\n    KrDStk_scc").filter(|_| part.contains("void kr_drop_"));
        let mut functions = c.split("\n}\n").filter_map(|part| Some(&part[..start(part)?])).peekable();
        assert!(functions.peek().is_some(), "{}", text(&made.stderr));
        let has_no_check = |before: &&str| {
            let head = before.rsplit("void kr_drop_").next().unwrap_or_default();
            !head.contains("return;") && !TOO_LONG.iter().any(|name| head.starts_with(name))
        };
        let without: Vec<&str> = functions.filter(has_no_check).collect();
        (!without.is_empty()).then(|| without.join("\n}\n"))
    });
    assert!(wrong.is_empty(), "{wrong}");
}
