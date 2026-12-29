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

/// An enum with so many levels, each with several ways to the next one. The last one has a list of the first.
fn enums_in_enums(levels: usize, ways: usize) -> Source {
    let level = |i: usize| {
        let ways: String = (0..ways).map(|way| format!("    V{way}(E{})\n", i + 1)).collect();
        format!("enum E{i} {{\n    None{i}\n{ways}}}\n\n")
    };
    let all: String = (0..levels).map(level).collect();
    let main = "fn gone[T](_: T) {}\n\nfn main() {\n    gone(E0.None0)\n    let all: [E0] = []\n    gone(all)\n    print(\"end\")\n}\n";
    Source::new("enums_in_enums", &format!("{all}enum E{levels} {{\n    End\n    List([E0])\n}}\n\n{main}"))
}

/// Each enum is only looked at once, however many ways lead to it. With 24 levels, two ways each took 45 seconds.
/// This only writes the C code: the clang of Apple goes all ways through the fields itself, and would need days for 40 levels.
#[test]
fn enums_in_enums_take_no_time() {
    for (levels, ways) in [(40, 2), (12, 10)] {
        let made = enums_in_enums(levels, ways).kraken(&["emit-c"]);
        assert!(made.status.success(), "{levels} levels: {}", text(&made.stderr));
    }
}

#[test]
fn enums_in_enums_run() {
    let out = enums_in_enums(8, 2).kraken(&["run"]);
    assert_eq!(text(&out.stdout), "end\n", "{}", text(&out.stderr));
}
