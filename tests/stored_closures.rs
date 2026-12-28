//! Closures that are kept: in a variable, a field, a list, a result or another task.

mod common;

use common::{Source, blocks_left, must_be_refused, must_run, programs, text, wrong_ones};

const RUN: &str = include_str!("programs/stored_closures_run.txt");
/// The ones that need the library: tasks, locks, channels and traits of the language.
const RUN_SYNC: &str = include_str!("programs/stored_closures_sync_run.txt");

#[test]
fn a_closure_can_be_kept() {
    must_run(RUN, 50);
    must_run(RUN_SYNC, 10);
}

#[test]
fn wrong_closures_are_refused() {
    must_be_refused(include_str!("programs/stored_closures_refused.txt"), 33);
    must_be_refused(include_str!("programs/stored_closures_sync_refused.txt"), 1);
    must_be_refused(include_str!("programs/closure_refs_refused.txt"), 5);
}

/// `kraken lint --fix` writes `call(|x| x + 1)` for `call(&|x| x + 1)`, and the comments stay.
#[test]
fn a_borrow_of_a_closure_can_be_repaired() {
    let mut all: Vec<(String, String)> = programs(include_str!("programs/closure_refs_refused.txt"))
        .into_iter()
        .map(|(_, code, _)| (code.clone(), code.replace("&mut |", "|").replace("&|", "|")))
        .collect();
    let program =
        |f: &str| format!("fn call(f: &fn(int) -> int) -> int {{ return f(1) }}\n\nfn main() {{ print(call({f})) }}\n");
    all.push((program("(&|x| x + 1)"), program("(|x| x + 1)")));
    all.push((program("&/* a */ |x| x + 1"), program("/* a */ |x| x + 1")));
    for (before, after) in all {
        let source = Source::new("closure_ref", &before);
        let said = source.kraken(&["lint", "--fix"]);
        assert!(text(&said.stdout).starts_with("fixed 1 problem\n"), "{before}\n{said:?}");
        let now = std::fs::read_to_string(source.0.join("main.kr")).expect("the program");
        assert_eq!(now, after);
    }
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

/// A closure that is only called, or passed to something that calls it, needs no memory of its own. Any other one does.
#[test]
fn a_closure_that_stays_in_its_function_has_no_block() {
    let uses = [
        ("print(f(1))", 0),
        ("print(xs.filter(f), xs.count(f), xs.map(f))", 0),
        ("print(call(f))", 0),
        ("print(call(|x| f(x) && x > 1))", 0),
        ("for x in xs { if f(x) { print(x) } }", 0),
        ("let g = f\n    print(g(1))", 0),
        ("print([f][0](1))", 1),
        ("let g = |x: int| !f(x)\n    print(g(1))", 0),
        ("let gs = [|x: int| !f(x)]\n    print(gs[0](1))", 2),
        ("let g = { f }\n    print(g(1))", 0),
        ("print(keep(f)(1))", 1),
        ("let mut g = f\n    g = |x| x > 1\n    print(g(1))", 1),
        ("let task = sync.spawn(|| f(1))\n    print(task.wait())", 1),
    ];
    for (one, blocks) in uses {
        let code = format!(
            "import \"std/sync\"\n\nfn call(f: &fn(int) -> bool) -> bool {{ return f(2) }}\n\
             fn keep(f: fn(int) -> bool) -> (fn(int) -> bool) {{ return f }}\n\nfn main() {{\n    let xs = [1, 2, 3]\n    \
             let least = f\"{{xs.len()}}\"\n    let f = |x: int| x > least.len() as int\n    {one}\n    print(xs.len())\n}}\n"
        );
        let out = Source::new("blocks", &code).kraken(&["emit-c"]);
        assert!(out.status.success(), "{one}: {}", text(&out.stderr));
        assert_eq!(text(&out.stdout).matches("kept = kr_closure_new(sizeof").count(), blocks, "{one}");
    }
}

/// Where only one closure is possible, the C compiler can see where a call of it goes.
#[test]
fn a_closure_that_is_known_is_called_directly() {
    let uses = [
        ("let f = older(17)", 0),
        // A closure that owns two others has a block, but its own calls are direct.
        ("let one = older(17)\n    let two = |x: int| x < n\n    let f = |x: int| one(x) && two(x)", 0),
        ("let one = older(n)\n    let inner = |x: int| one(x)\n    let f = |x: int| inner(x) && one(x + 1)", 0),
        ("let one = n > 2 ? older(17) : other(3)\n    let f = |x: int| one(x)", 1),
    ];
    for (made, through_pointers) in uses {
        let code = format!(
            "fn older(than: int) -> (fn(int) -> bool) {{ return |x| x > than }}\n\
             fn other(than: int) -> (fn(int) -> bool) {{ return |x| x < than }}\n\n\
             fn main() {{\n    let xs = [1, 20]\n    let n = xs.len() as int\n    {made}\n    print(f(18), xs.filter(f))\n}}\n"
        );
        let out = Source::new("direct", &code).kraken(&["emit-c"]);
        assert!(out.status.success(), "{made}: {}", text(&out.stderr));
        assert_eq!(text(&out.stdout).matches("closure->code(closure").count(), through_pointers, "{made}");
    }
}
