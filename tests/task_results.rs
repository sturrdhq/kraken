//! `sync.spawn` gives a task, and `wait` gives its result. What a task runs can be a closure.

mod common;

use common::{Source, blocks_left, must_be_refused, must_run, text};
use std::io::Read;
use std::process::{Command, Stdio};

#[test]
fn a_task_gives_its_result() {
    must_run(include_str!("programs/task_results_run.txt"), 14);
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
        assert_eq!(said, ["error: unhandled error from `check`", "= help: say what happens if it fails:"], "{one}: {found}");
        // The line below the help is the whole line to copy, and the program compiles with it.
        let line = found.lines().skip_while(|l| !l.contains("= help")).nth(1).unwrap_or_default().trim();
        let repaired = Source::new("handled", &code.replace(one, line)).kraken(&["check"]);
        assert!(line.contains(" else false") && repaired.status.success(), "{one}: {line}\n{}", text(&repaired.stderr));
    }
}

#[test]
fn wrong_uses_of_a_task_are_refused() {
    must_be_refused(include_str!("programs/task_results_refused.txt"), 44);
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
        return inner + (sync.catch_panic(|| at(k + 1)) else 100)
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

/// Tasks that start others and wait for them, so that all places are taken.
const CHAINS: &str = r#"import "std/sync"
import "std/exec"
import { TcpListener } from "std/net"

fn waits(how: int, gate: &sync.Shared[sync.Mutex[int]], values: sync.Receiver[int]) {
    when how {
        0 { sync.sleep_ms(150) }
        1 { gate.get().with_lock(|n| { return *n }) }
        2 { for _ in 0..20000 { sync.yield_now() } }
        3 { values.recv() else 0 }
        4 { sync.spawn_os(|| { sync.sleep_ms(150) }).wait() }
        5 { exec.run("sleep", &["0.15"], 5000) else { return } }
        6 {
            let listener = TcpListener.bind("127.0.0.1", 0) else { return }
            let nobody = listener.accept(150) else { return }
        }
        _ {}
    }
}

/// The last one of these waits for something, but not for another task. So it can go on.
fn goes_on(left: int, how: int, gate: sync.Shared[sync.Mutex[int]], values: sync.Receiver[int]) -> int {
    if left == 0 {
        waits(how, &gate, values)
        return 0
    }
    return sync.spawn(|| goes_on(left - 1, how, gate, values)).wait() + 1
}

/// The last one of these starts one more.
fn starts(left: int) -> int {
    if left == 0 {
        sync.sleep_ms(30)
        return sync.spawn(|| 0).wait()
    }
    return sync.spawn(|| starts(left - 1)).wait() + 1
}

fn deep(left: int) -> int {
    if left == 0 { return 0 }
    return sync.spawn(|| deep(left - 1)).wait() + 1
}

fn waits_later(left: int) -> int {
    let task = sync.spawn(|| deep(left))
    sync.sleep_ms(100)
    return task.wait() + 1
}
"#;

/// A program with more than 65,536 tasks that wait for each other did not end, and said nothing.
#[test]
fn tasks_that_all_wait_for_each_other_are_reported() {
    let main = "
fn main() {
    sync.set_task_limit(8)
    for tasks in [7, 8, 13, 6] {
        let first = sync.spawn(|| sync.catch_panic(|| deep(tasks)))
        print(tasks, first.wait() else -1, sync.wait_all(20000))
    }
    // Here the last one to wait does not want a place.
    let first = sync.spawn(|| sync.catch_panic(|| waits_later(13)))
    print(first.wait() else -1, sync.wait_all(20000))
    let one = sync.spawn(|| starts(3))
    let two = sync.spawn(|| starts(3))
    print(one.wait() + two.wait())
}
";
    let ran = Source::new("all_wait", &format!("{CHAINS}{main}")).kraken(&["run"]);
    let (printed, wrong) = (text(&ran.stdout), text(&ran.stderr));
    // `catch_panic` is a task that has a place as well.
    assert_eq!(printed, "7 7 true\n8 -1 true\n13 -1 true\n6 6 true\n-1 true\n", "{wrong}");
    assert!(!ran.status.success());
    let messages: Vec<&str> = wrong.lines().filter(|line| line.contains("too many tasks")).collect();
    let wanted = "kraken panic: too many tasks: 8 are open, and each of them waits for another one to end. Start fewer at the \
                  same time, or allow more with `sync.set_task_limit`";
    assert!(messages.len() >= 4 && messages.iter().all(|line| *line == wanted), "{wrong}");
    assert!(wrong.contains("main.kr") && wrong.contains("in deep") && wrong.contains("in starts"), "{wrong}");
}

/// As long as one task waits for something else, all of them can still end.
#[test]
fn a_task_that_waits_for_something_else_can_go_on() {
    let main = "
fn round(how: int, limit: int) -> int {
    sync.set_task_limit(limit as usize)
    let gate = sync.shared(sync.mutex(0))
    let mine = gate.share()
    let ends = sync.channel[int](1)
    let half = limit / 2
    let one = sync.spawn(|| goes_on(half - 1, how, mine, ends.receiver))
    let two = sync.spawn(|| starts(limit - half - 1))
    if how == 1 {
        gate.get().with_lock(|n| {
            sync.sleep_ms(150)
            return *n
        })
    }
    if how == 3 {
        sync.sleep_ms(150)
        ends.sender.send(1)
    }
    return one.wait() + two.wait() + 2
}

fn main() {
    for how in 0..8 { print(how, round(how, 6), round(how, 300)) }
}
";
    let ran = Source::new("one_goes_on", &format!("{CHAINS}{main}")).kraken(&["run"]);
    let wanted: String = (0..8).map(|how| format!("{how} 6 300\n")).collect();
    assert_eq!((text(&ran.stdout), text(&ran.stderr)), (wanted, String::new()));
}

/// What was meant for a task that could not start is closed. Otherwise the receiver would wait forever for a sender that
/// nobody has any more, and blocks of memory would stay.
#[test]
fn a_task_that_cannot_start_leaves_nothing_behind() {
    let code = r#"import "std/sync"

fn send_end(left: int, to: sync.Sender[int], name: str) -> int {
    if left == 0 {
        to.send(name.len() as int)
        return 0
    }
    return sync.spawn(|| send_end(left - 1, to, f"{name}, and some more letters")).wait() + 1
}

/// The same with function values, and without a result.
fn hand_on(left: int, to: sync.Sender[int], name: str) {
    let next = || hand_on(left - 1, to.share(), f"{name}, and some more letters")
    if left % 2 == 0 { sync.spawn(next).wait() } else { sync.spawn(|| next()).wait() }
}

fn starts_only(left: int, to: sync.Sender[int], name: str) -> int {
    if left == 0 {
        // All places are taken, and the others wait for this one.
        sync.spawn(|| { to.send(name.len() as int) })
        return 0
    }
    return sync.spawn(|| starts_only(left - 1, to, name)).wait() + 1
}

fn main() {
    sync.set_task_limit(4)
    for round in 0..ROUNDS {
        for how in 0..3 {
            let ends = sync.channel[int](1)
            let to = ends.sender
            let name = f"round {round}, a text that needs a block"
            let ok = when how {
                0 { sync.catch_panic(|| sync.spawn(|| send_end(10, to, name)).wait() == 0) else false }
                1 { sync.catch_panic(|| { sync.spawn(|| hand_on(10, to, name)).wait(); return true }) else false }
                _ { sync.catch_panic(|| sync.spawn(|| starts_only(3, to, name)).wait() == 0) else false }
            }
            let got = ends.receiver.recv() else -2
            if round == 0 { print(how, ok, got) }
            if ok || got != -2 { print("wrong", round, how) }
        }
    }
    print(sync.wait_all(5000))
}
"#;
    let blocks = |rounds: usize| {
        let (printed, blocks) = blocks_left(&code.replace("ROUNDS", &rounds.to_string()));
        assert_eq!(printed, "0 false -2\n1 false -2\n2 false -2\ntrue\n");
        blocks
    };
    let (few, many) = (blocks(10), blocks(110));
    assert!(many < few + 50, "{few} blocks are left after 10 rounds, and {many} after 110");
}

/// One chain has 4 tasks, the other one 5, and there are 8 places. So two of them often want the last place, but the end of
/// one of the chains can always go on.
#[test]
fn two_chains_at_the_edge_of_the_limit_always_end() {
    let program = r#"import "std/sync"

fn chain(left: int) -> int {
    if left == 0 { return 1 }
    return sync.spawn(|| chain(left - 1)).wait() + 1
}

fn rounds(tasks: int) -> int {
    let mut sum = 0
    for _ in 0..5000 { sum += sync.spawn(|| chain(tasks - 1)).wait() }
    return sum
}

fn main() {
    sync.set_task_limit(8)
    // These two are threads, so they take no place.
    let four = sync.spawn_os(|| rounds(4))
    let five = sync.spawn_os(|| rounds(5))
    print(four.wait(), five.wait())
}
"#;
    let ran = Source::new("edge", program).kraken(&["run"]);
    assert_eq!((text(&ran.stdout), text(&ran.stderr)), ("20000 25000\n".to_string(), String::new()));
}

/// The messages if the last task crashes, and so many others after it because each one waits for the next.
fn messages_of_chains(chains: &[usize]) -> Vec<&'static str> {
    let mut messages = Vec::new();
    for crashes in chains {
        messages.push("kraken panic: list index out of bounds: index 7, len 2");
        messages.extend(vec!["kraken panic: the task that this waits for has crashed"; *crashes.min(&7)]);
        if *crashes > 7 {
            messages.push(
                "kraken panic: the task that this waits for has crashed. If others wait for this one, they crash as \
                 well, without a message",
            );
        }
    }
    messages
}

/// If each task waits for the next one, all of them crash after the last one. The first message says why, so it must not
/// be lost among thousands of others.
#[test]
fn a_long_chain_of_crashes_says_so_only_a_few_times() {
    let program = r#"import "std/sync"

fn chain(left: int) -> int {
    let xs = [1, 2]
    if left == 0 { return xs[xs.len() + 5] }
    return sync.spawn(|| chain(left - 1)).wait() + 1
}

fn main() {
    for left in [7, 9, 3000, 1] { print(left, sync.catch_panic(|| chain(left)) else -1) }
    print("the end")
    print(chain(20))
}
"#;
    let wanted = messages_of_chains(&[7, 9, 3000, 1, 20]);
    // A large program is built in parts, and then the function that crashes without a message is in another one.
    let mut large = program.replace("print(\"the end\")", "print(\"the end\")\n    fine()");
    let mut calls = String::new();
    for i in 0..60 {
        large += &format!("fn fine{i}(k: int) -> int {{\n    let xs = [k, k + {i}]\n    return sync.spawn(|| xs[1] + xs[0]).wait()\n}}\n");
        calls += &format!("    assert(fine{i}(2) == {})\n", i + 4);
    }
    large += &format!("fn fine() {{\n{calls}}}\n");
    for program in [program, &large] {
        let ran = Source::new("long_chain", program).kraken(&["run"]);
        assert_eq!(text(&ran.stdout), "7 -1\n9 -1\n3000 -1\n1 -1\nthe end\n");
        assert!(!ran.status.success());
        let wrong = text(&ran.stderr);
        let messages: Vec<&str> = wrong.lines().filter(|line| line.starts_with("kraken panic: ")).collect();
        assert_eq!(messages, wanted, "{wrong}");
    }
}

/// The same if a task begins to wait only when the next one has crashed already, as on a busy computer.
#[test]
fn a_late_wait_in_a_chain_of_crashes_does_not_count_from_the_start() {
    let program = r#"import "std/clock"
import "std/sync"

fn chain(left: int, late: int) -> int {
    let xs = [1, 2]
    if left == 0 { return xs[xs.len() + 5] }
    let next = sync.spawn(|| chain(left - 1, late))
    if left == late { clock.sleep_ms(30) }
    return next.wait() + 1
}

fn show(left: int, late: int) { print(left, late, sync.catch_panic(|| chain(left, late)) else -1) }

fn main() {
    show(7, 2)
    show(9, 2)
    for late in [1, 7, 8, 9, 10, 40] { show(50, late) }
}
"#;
    let ran = Source::new("late_wait", program).kraken(&["run"]);
    let late = "50 1 -1\n50 7 -1\n50 8 -1\n50 9 -1\n50 10 -1\n50 40 -1\n";
    assert_eq!(text(&ran.stdout), format!("7 2 -1\n9 2 -1\n{late}"));
    let wrong = text(&ran.stderr);
    let messages: Vec<&str> = wrong.lines().filter(|line| line.starts_with("kraken panic: ")).collect();
    assert_eq!(messages, messages_of_chains(&[7, 9, 50, 50, 50, 50, 50, 50]), "{wrong}");
}
