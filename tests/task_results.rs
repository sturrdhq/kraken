//! `sync.spawn` gives a task, and `wait` gives its result. What a task runs can be a closure.

mod common;

use common::{Source, blocks_left, must_be_refused, must_run, text};
use std::io::Read;
use std::process::{Command, Stdio};

#[test]
fn a_task_gives_its_result() {
    must_run(include_str!("programs/task_results_run.txt"), 5);
}

#[test]
fn a_closure_takes_what_it_uses_into_its_task() {
    must_run(include_str!("programs/task_closures_run.txt"), 15);
}

#[test]
fn wrong_uses_of_a_task_are_refused() {
    must_be_refused(include_str!("programs/task_results_refused.txt"), 18);
}

#[test]
fn wrong_closures_of_a_task_are_refused() {
    must_be_refused(include_str!("programs/task_closures_refused.txt"), 35);
}

/// Tasks whose result somebody takes, or nobody, with long texts, lists and errors. Losing any kind of them in every
/// round would take at least 12 MB.
#[test]
fn no_result_stays_in_memory() {
    let code = r#"
import "std/sync"

fn long() -> str {
    let mut out = str("")
    for i in 0..1000 { out.push_str("abcd") }
    return out
}

fn list() -> [str] fails str {
    let mut out: [str] = []
    for i in 0..200 { out.push(f"number {i} of a list with a long text") }
    return out
}

fn wrong() -> [str] fails str { fail long() }

fn len_of(task: sync.Task[[str] fails str]) -> usize {
    let words = task.wait() else err { return err.len() }
    return words.len()
}

fn round(k: int) -> usize {
    let one = sync.spawn(long)
    let two = sync.spawn(list)
    let three = sync.spawn(wrong)
    let nobody = sync.spawn(long)
    let nobody_again = sync.spawn(wrong)
    if k % 3 == 0 { nobody.close() }
    if k % 5 == 0 { nobody_again.close() }
    sync.spawn(long)
    return one.wait().len() + len_of(two) + len_of(three)
}

fn main() {
    let mut sum: usize = 0
    for k in 0..3000 { sum += round(k) }
    print(sum)
}
"#;
    let source = Source::new("memory", code);
    let built = source.kraken(&["build", "-o", "main"]);
    assert!(built.status.success(), "{}", text(&built.stderr));
    let (printed, most) = memory_of(Command::new(source.0.join("main")));
    assert_eq!(printed.trim(), "24600000");
    assert!(most < 9 << 20, "the program had {most} bytes at once");
}

/// Runs a program, and gives what it prints and the most memory that it had, in bytes.
fn memory_of(mut command: Command) -> (String, i64) {
    unsafe extern "C" {
        fn wait4(pid: i32, status: *mut i32, options: i32, usage: *mut [i64; 18]) -> i32;
    }
    let mut child = command.stdout(Stdio::piped()).spawn().expect("the program");
    let mut printed = String::new();
    child.stdout.take().unwrap().read_to_string(&mut printed).expect("what it prints");
    let (mut status, mut usage) = (0, [0; 18]);
    // SAFETY: the array is as large as a `struct rusage`, and nobody else waits for this child.
    assert_eq!(unsafe { wait4(child.id() as i32, &mut status, 0, &mut usage) }, child.id() as i32);
    // That finds nothing more to wait for.
    let _ = child.wait();
    assert_eq!(status, 0, "{printed}");
    let most = usage[4];
    (printed, if cfg!(target_os = "macos") { most } else { most << 10 })
}

/// Counts the blocks that a program still has when it ends. Many rounds of tasks may not leave more than a few rounds.
#[test]
fn no_block_stays_after_a_task_with_a_closure() {
    let code = r#"
import "std/sync"

struct File {
    name: str
    auto fn close(self) {}
}

fn names(k: int) -> [str] { return [f"number {k} with a long enough text", str("another text, long enough for a block")] }

fn round(k: int) -> int {
    let list = names(k)
    let file = File(name: f"file {k} with a long enough name")
    let kept = names(k)
    let text = f"text {k} with some more letters in it"
    // Nobody gets these results.
    sync.spawn(|| names(k))
    sync.spawn(|| { return list })
    sync.spawn(|| { file })
    sync.spawn_os(|| f"a long enough text without a reader {k}")
    let nobody = sync.spawn(|| names(k + 1))
    // Taken and left where it is, given back, and an error.
    let one = sync.spawn(|| { if k < 0 { print(kept[0]) }; return k })
    let two = sync.spawn(|| text)
    let three = sync.spawn(|| { if k >= 0 { fail names(k) }; return names(k) })
    let failed = three.wait() else err { return one.wait() + two.wait().len() as int + err.len() as int }
    return failed.len() as int
}

fn main() {
    let rounds = ROUNDS
    let mut sum = 0
    for k in 0..rounds {
        sum += round(k)
        if k % 20 == 0 { sync.wait_all(5000) }
    }
    if !sync.wait_all(5000) { print("still busy") }
    print(sum > 0)
}
"#;
    let blocks = |rounds: usize| {
        let (printed, blocks) = blocks_left(&code.replace("ROUNDS", &rounds.to_string()));
        assert_eq!(printed, "true\n");
        blocks
    };
    let (few, many) = (blocks(20), blocks(420));
    assert!(many < few + 200, "{few} blocks are left after 20 rounds, and {many} after 420");
}
