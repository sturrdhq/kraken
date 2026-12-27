//! Closures that are kept: in a variable, a field, a list, a result or another task.

mod common;

use common::{Source, blocks_left, must_be_refused, must_run, programs, text, wrong_ones};

const RUN: &str = include_str!("programs/stored_closures_run.txt");
/// The ones that need the library: tasks, locks, channels and traits of the language.
const RUN_SYNC: &str = include_str!("programs/stored_closures_sync_run.txt");

#[test]
fn a_closure_can_be_kept() {
    must_run(RUN, 48);
    must_run(RUN_SYNC, 10);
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

/// `older` always gives the same closure, so the C compiler can see where a call of it goes.
#[test]
fn a_closure_from_a_function_is_called_directly() {
    let code = "fn older(than: int) -> (fn(int) -> bool) { return |x| x > than }\n\n\
                fn main() {\n    let f = older(17)\n    print(f(18), [1, 20].filter(f))\n}\n";
    let out = Source::new("direct", code).kraken(&["emit-c"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout).matches("closure->code(closure").count(), 0);
}
