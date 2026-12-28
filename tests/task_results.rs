//! `sync.spawn` gives a task, and `wait` gives its result. What a task runs can be a closure.

mod common;

use common::{Source, blocks_left, must_be_refused, must_run, text};
use std::io::Read;
use std::process::{Command, Stdio};

#[test]
fn a_task_gives_its_result() {
    must_run(include_str!("programs/task_results_run.txt"), 13);
}

#[test]
fn a_closure_takes_what_it_uses_into_its_task() {
    must_run(include_str!("programs/task_closures_run.txt"), 23);
}

#[test]
fn catch_panic_takes_a_closure() {
    must_run(include_str!("programs/caught_closures_run.txt"), 6);
}

#[test]
fn list_functions_work_in_tasks_and_start_tasks() {
    must_run(include_str!("programs/task_lists_run.txt"), 15);
    must_be_refused(include_str!("programs/task_lists_refused.txt"), 9);
}

/// A forgotten `try` or `else` in a closure is one error, the same one as anywhere else. A closure has no `fails` that could
/// be added, also in a function that isn't `main`.
#[test]
fn an_unhandled_error_in_a_closure_has_one_message() {
    let uses = [
        "print(sync.spawn(|| check(1)).wait())",
        "sync.spawn(|| check(1))",
        "print(sync.spawn(|| { return check(1) }).wait())",
        "print(sync.spawn[bool](|| check(1)).wait())",
        "print(sync.spawn_os(|| check(1)).wait())",
        "print(sync.catch_panic(|| check(1)) else false)",
        "print(xs.map(|x| check(x)))",
        "for x in xs.map(|x| check(x)) { print(x) }",
        "print(xs.filter(|x| check(x)))",
        "print(xs.find(|x| check(x)) else 0)",
        "print(xs.count(|x| check(x)))",
        "xs.retain(|x| check(x))",
        "xs.sort_by(|a, b| check(a - b))",
        "print(sync.spawn(|| xs.filter(|x| check(x))).wait())",
    ];
    for one in uses {
        let code = format!(
            "import \"std/sync\"\n\nfn check(x: int) -> bool fails str {{\n    if x > 5 {{ fail str(\"too big\") }}\n    \
             return x > 1\n}}\n\nfn work() {{\n    let mut xs = [1, 2]\n    {one}\n    xs = []\n}}\n\nfn main() {{ work() }}\n"
        );
        let found = text(&Source::new("unhandled", &code).kraken(&["check"]).stderr);
        let said: Vec<&str> = found.lines().map(str::trim).filter(|l| l.starts_with("error: ") || l.starts_with("= ")).collect();
        assert_eq!(said, ["error: unhandled error from `check`", "= help: handle the error with `else err { ... }`"], "{one}: {found}");
    }
}

#[test]
fn wrong_uses_of_a_task_are_refused() {
    must_be_refused(include_str!("programs/task_results_refused.txt"), 38);
}

#[test]
fn wrong_closures_of_a_task_are_refused() {
    must_be_refused(include_str!("programs/task_closures_refused.txt"), 35);
}

/// A large program is built in parts. The function that runs a closure for the runtime is in another part than the closure.
#[test]
fn closures_of_tasks_work_in_a_large_program() {
    let mut code = String::from("import \"std/sync\"\n\nfn at(i: int) -> int {\n    let list = [1, 2]\n    return list[i]\n}\n");
    let mut calls = String::new();
    for i in 0..40 {
        code += &format!(
            "fn f{i}(k: int) -> int {{
    return sync.spawn(|| {{
        let inner = sync.catch_panic(|| sync.spawn(|| at(k)).wait() + {i}) else 0
        inner + (sync.catch_panic(|| at(k + 1)) else 100)
    }}).wait()
}}
"
        );
        calls += &format!("    sum += f{i}(0) + f{i}(1)\n");
    }
    code += &format!("fn main() {{\n    let mut sum = 0\n{calls}    print(sum)\n}}\n");
    let source = Source::new("large", &code);
    // For each of the 40: 1 + i + 2, and 2 + i + 100.
    let want = (0..40).map(|i| 105 + 2 * i).sum::<i64>();
    for way in [&["run"][..], &["run", "--release"]] {
        let out = source.kraken(way);
        assert_eq!(text(&out.stdout), format!("{want}\n"), "{way:?}: {}", text(&out.stderr));
    }
}

#[test]
fn wrong_closures_of_catch_panic_are_refused() {
    must_be_refused(include_str!("programs/caught_closures_refused.txt"), 31);
}

/// Tasks whose result somebody takes, or nobody, with long texts, lists and errors. How much memory they need at once depends
/// on how many of them run at the same time, and so on the computer. But it must not grow with the number of rounds, and no
/// block may be left at the end.
#[test]
fn no_result_stays_in_memory() {
    let code = r#"
import "std/fs"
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
    // Nobody takes these results.
    sync.spawn(long)
    let text = sync.spawn(long)
    let words = sync.spawn(list)
    let error = sync.spawn(wrong)
    let sum = one.wait().len() + len_of(two) + len_of(three)
    if k % 2 == 0 {
        text.close()
        words.close()
        error.close()
    }
    return sum
}

fn main() {
    let rounds = ROUNDS
    let mut sum: usize = 0
    for k in 0..rounds {
        sum += round(k)
        if k % 20 == 0 { sync.wait_all(5000) }
    }
    if !sync.wait_all(5000) { print("still busy") }
    print(sum / 8200)
    print(fs.read_file("/proc/self/status") else str(""))
}
"#;
    let rounds = |rounds: usize| code.replace("ROUNDS", &rounds.to_string());
    let blocks = |many: usize| {
        let (printed, blocks) = blocks_left(&rounds(many));
        assert!(printed.starts_with(&format!("{many}\n")), "{printed}");
        blocks
    };
    let (few, many) = (blocks(20), blocks(420));
    assert!(many < few + 40, "{few} blocks are left after 20 rounds, and {many} after 420");

    // This also sees memory that isn't in a block, such as the stacks. Losing one of the results takes 3 MB in 1,000 rounds.
    let most = |many: usize| {
        let source = Source::new("memory", &rounds(many));
        let built = source.kraken(&["build", "-o", "main"]);
        assert!(built.status.success(), "{}", text(&built.stderr));
        let (printed, most) = memory_of(Command::new(source.0.join("main")));
        assert!(printed.starts_with(&format!("{many}\n")), "{printed}");
        most
    };
    let (few, many) = (most(1000), most(10_000));
    assert!(many < few + (8 << 20), "the program had {few} bytes at once with 1,000 rounds, and {many} with 10,000");
}

/// Runs a program, and gives what it prints and the most memory that it had, in bytes. On Linux, the program has to print
/// `/proc/self/status`: what `wait4` says there also counts the memory of the process that started the program, here this
/// one with all its tests.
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
    if cfg!(target_os = "macos") {
        return (printed, usage[4]);
    }
    let line = printed.lines().find_map(|line| line.strip_prefix("VmHWM:"));
    let most: i64 = line.and_then(|line| line.trim().strip_suffix(" kB")?.parse().ok()).expect("the most memory");
    (printed, most << 10)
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
