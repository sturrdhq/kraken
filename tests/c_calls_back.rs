//! C calls functions of Kraken: a function with a name, or a closure that uses nothing from outside.

mod common;

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};
use std::{env, fs, process, thread};

use common::{must_be_refused, text};

const HEADER: &str = include_str!("c_calls_back/calls.h");
const LIBRARY: &str = include_str!("c_calls_back/calls.c");
const PROGRAM: &str = include_str!("c_calls_back/src/main.kr");
const OTHER: &str = include_str!("c_calls_back/src/other.kr");
const PROGRAM_OUT: &str = include_str!("c_calls_back/main.txt");
const WRONG: &str = include_str!("c_calls_back/src/wrong.kr");
const WRONG_OUT: &str = include_str!("c_calls_back/wrong.txt");

const MANIFEST: &str = "[package]
name = \"calls\"
version = \"0.1.0\"

[c]
sources = [\"c/calls.c\"]
include = [\"c\"]
";

/// What the C library has, for the short programs in here.
const DECLARED: &str = r#"import "std/sync"

extern "C" from "calls.h" {
    fn call_now(f: &fn())
    fn call_often(f: fn(), times: i32)
    fn changes(f: &fn(&mut i32)) -> i32
    fn two(f: &fn(&mut i32, &i32), same: bool) -> i32
    fn nothing(f: &fn(&i32) -> i32) -> i32
    fn stays_on_thread(f: fn()) -> bool
    fn on_threads(f: fn(), count: i32)
}
"#;

/// A project with the C library, which is removed at the end.
struct Project(PathBuf);

impl Project {
    fn new(program: &str) -> Self {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let project = Self(env::temp_dir().join(format!("kraken_c_calls_back_{}_{count}", process::id())));
        for folder in ["c", "src"] {
            fs::create_dir_all(project.0.join(folder)).expect("a new folder");
        }
        let files = [
            ("kraken.toml", MANIFEST),
            ("c/calls.h", HEADER),
            ("c/calls.c", LIBRARY),
            ("src/main.kr", program),
            ("src/other.kr", OTHER),
        ];
        files.iter().for_each(|(path, text)| fs::write(project.0.join(path), text).expect("a new file"));
        project
    }

    /// The exit code, what it printed, and what it wrote about mistakes.
    fn kraken(&self, args: &[&str]) -> (Option<i32>, String, String) {
        let kraken = Command::new(env!("CARGO_BIN_EXE_kraken")).args(args).current_dir(&self.0).output();
        let out = kraken.expect("kraken runs");
        (out.status.code(), text(&out.stdout), text(&out.stderr))
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Runs `main` after the declarations in debug and in release, and wants the same from both.
fn run(main: &str) -> (Option<i32>, String, String) {
    let project = Project::new(&format!("{DECLARED}{main}"));
    let debug = project.kraken(&["run", "--debug"]);
    assert_eq!(debug, project.kraken(&["run", "--release"]));
    debug
}

fn must_print(main: &str, wanted: &str) {
    let (code, printed, wrong) = run(main);
    assert_eq!((code, &printed[..], &wrong[..]), (Some(0), wanted, ""));
}

#[test]
fn c_can_call_every_kind_of_function() {
    let project = Project::new(PROGRAM);
    for mode in ["--debug", "--release"] {
        assert_eq!(project.kraken(&["run", mode]), (Some(0), PROGRAM_OUT.to_string(), String::new()), "{mode}");
    }
}

#[test]
fn the_header_says_what_a_function_gets() {
    let project = Project::new(WRONG);
    assert_eq!(project.kraken(&["build"]).2, WRONG_OUT);
    assert_eq!(project.kraken(&["check"]).0, Some(0), "that needs no header");
}

/// The compiler remembers which declarations fit. It has to know the old one from the new one, also if only the type of a
/// function in it is different.
#[test]
fn a_declaration_is_compared_again_after_each_change() {
    let project = Project::new("");
    // The compiler doesn't remember anything about a header that has changed only just before.
    let header = fs::File::open(project.0.join("c/calls.h")).expect("the header");
    header.set_modified(SystemTime::now() - Duration::from_secs(3600)).expect("another time");
    let built = |own: &str| {
        let main = format!(
            "extern \"C\" from \"calls.h\" {{\n    fn moods({own}) -> i32\n}}\n\nfn main() {{ print(moods(|_, _| 7)) }}\n"
        );
        fs::write(project.0.join("src/main.kr"), main).expect("the program");
        let (code, _, wrong) = project.kraken(&["build"]);
        (code == Some(0), wrong.lines().next().unwrap_or_default().to_string())
    };
    let right = (true, String::new());
    let wrong = (false, "error: `moods` is different in \"calls.h\"".to_string());
    for _ in 0..2 {
        assert_eq!(built("f: &fn(i32, u32) -> i32"), right);
        assert_eq!(built("f: &fn(i32, u64) -> i32"), wrong);
        assert_eq!(built("f: &fn(i32, u32) -> i64"), wrong);
        assert_eq!(built("f: &fn(u32, u32) -> i32"), right);
        assert_eq!(
            built("f: &fn(i32, u32, i32) -> i32"),
            (false, "error: this closure has 2 parameters, but it gets 3".to_string())
        );
    }
}

#[test]
fn wrong_functions_for_c_are_refused() {
    must_be_refused(include_str!("programs/c_calls_back_refused.txt"), 13);
}

/// C could hold a lock, or be in the middle of a list. So nothing after the call of C runs any more.
#[test]
fn a_panic_never_goes_through_c() {
    let broken = "
struct Mine {
    name: str

    auto fn close(self) { print(\"closed\", self.name) }
}

fn broken() {
    let mine = Mine(name: str(\"in the function\"))
    let xs = [1, 2]
    print(xs[mine.name.len()])
}

fn calls() {
    let mine = Mine(name: str(\"before C\"))
    call_now(broken)
    print(\"never here\", mine.name)
}
";
    let ways = [
        ("main", "calls()", "called by calls at src/main.kr:27:5\n     called by main"),
        (
            "a catch",
            "print(sync.catch_panic(|| calls()))",
            "called by calls at src/main.kr:27:5\n     called by closure 1 in main",
        ),
        (
            "a task",
            "sync.spawn(|| calls()).wait()",
            "called by calls at src/main.kr:27:5\n     called by task 1 in main",
        ),
        (
            "a thread",
            "sync.spawn_os(|| calls()).wait()",
            "called by calls at src/main.kr:27:5\n     called by task 1 in main",
        ),
        ("a thread of C", "on_threads(broken, 1)", "called by C code\n"),
    ];
    thread::scope(|scope| {
        for (name, call, callers) in ways {
            scope.spawn(move || {
                let (code, printed, wrong) = run(&format!("{broken}\nfn main() {{\n    {call}\n    print(\"never here\")\n}}\n"));
                assert_ne!(code, Some(0), "{name}");
                assert!(!printed.contains("never here") && !printed.contains("before C"), "{name}: {printed}");
                let start = "kraken panic: list index out of bounds: index 15, len 2\n  --> src/main.kr:22:14\n     in broken\n     called by C code\n";
                assert!(wrong.starts_with(start) && wrong.contains(callers), "{name}: {wrong}");
                // Without tasks and `catch_panic`, a panic ends the program anyway.
                let has_reason = wrong.ends_with("C called this function, so the whole program ends\n");
                assert_eq!(has_reason, call.contains("sync."), "{name}: {wrong}");
            });
        }
    });
}

/// While C calls a function that can wait, `kr_crash` doesn't see that this is a task. The reason has to be there anyway.
#[test]
fn a_panic_after_a_wait_says_why_the_whole_program_ends() {
    let start = "
fn broken() {
    sync.sleep_ms(1)
    let xs = [1, 2]
    print(xs[xs.len()])
}

fn main() {
    let lock = sync.Mutex.new(1)
";
    let reason = "C called this function, so the whole program ends\n";
    let ways = [
        ("call_now(broken)", true),
        ("call_often(broken, 1)", true),
        ("print(sync.catch_panic(|| call_often(broken, 1)))", true),
        // Here, the lock is the reason. Without C, the program would end as well.
        ("lock.update(|n| { call_often(broken, 1); *n += 1 })", false),
    ];
    thread::scope(|scope| {
        for (call, has_reason) in ways {
            scope.spawn(move || {
                let (code, printed, wrong) =
                    run(&format!("{start}    sync.spawn(|| {{ {call} }}).wait()\n    print(\"never here\")\n}}\n"));
                assert!(code != Some(0) && printed.is_empty(), "{call}: {printed}");
                assert!(wrong.contains("     called by C code\n"), "{call}: {wrong}");
                assert_eq!(wrong.matches(reason).count(), usize::from(has_reason), "{call}: {wrong}");
            });
        }
    });
}

#[test]
fn a_panic_can_be_caught_inside_of_the_function() {
    let main = "
fn broken() {
    let xs = [1, 2]
    for i in 0..3 {
        if xs[i] == 5 { return }
    }
}

fn careful() {
    if !sync.catch_panic(|| call_now(|| { sync.catch_panic(|| broken()) })) { print(\"never here\") }
}

fn main() {
    call_often(careful, 3)
    print(\"done\")
}
";
    let (code, printed, wrong) = run(main);
    assert_eq!(printed, "done\n");
    assert_eq!(wrong.matches("list index out of bounds").count(), 3, "{wrong}");
    assert_ne!(code, Some(0), "there was a panic");
}

/// The types promise that there is always a value, and that nothing else leads to what a `&mut` can change.
#[test]
fn what_c_gives_is_checked() {
    let (code, _, wrong) = run("\nfn main() { print(nothing(|place| *place)) }\n");
    assert!(
        code != Some(0)
            && wrong
                .starts_with("kraken panic: C gave null for `place` in closure 1 in main, but its type has no `?`\n"),
        "{wrong}"
    );

    let add = "|a, b| { *a += *b }";
    let (code, _, wrong) = run(&format!("\nfn main() {{ print(two({add}, true)) }}\n"));
    let start =
        "kraken panic: C gave the same value for `a` and `b` in closure 1 in main, and one of them can change it\n";
    assert!(code != Some(0) && wrong.starts_with(start), "{wrong}");
}

/// The locks and the `errno` of C belong to a thread, so C has to go on in the same one.
#[test]
fn a_task_stays_on_its_thread_while_c_calls_it() {
    let main = "
fn waits() {
    let numbers = sync.channel[int](1)
    let sender = numbers.sender
    sync.spawn(|| { sender.send(7) })
    let got = numbers.receiver.recv() else 0
    let total = sync.mutex(got)
    total.update(|n| { *n += 1 })
    sync.sleep_ms(1)
    if total.with_lock(|n| *n) != 8 { print(\"never here\") }
}

fn main() {
    let mut tasks: [sync.Task[bool]] = []
    for _ in 0..40 { tasks.push(sync.spawn(|| stays_on_thread(waits))) }
    let mut stayed = 0
    for good in sync.wait_each(tasks) {
        if good { stayed += 1 }
    }
    print(stayed)
    call_now(waits)
    sync.spawn(|| {
        call_now(waits)
        // Afterwards, it is a task like any other again.
        sync.yield_now()
        print(\"a task\")
    }).wait()
    on_threads(waits, 8)
    print(\"threads of C\")
}
";
    must_print(main, "40\na task\nthreads of C\n");
}

#[test]
fn a_task_cannot_wait_for_itself_through_c() {
    let main = "
fn waits() { print(sync.wait_all(5000)) }

fn main() { sync.spawn(|| call_now(waits)).wait() }
";
    let (code, printed, wrong) = run(main);
    assert!(code != Some(0) && printed.is_empty(), "{printed}");
    assert!(wrong.starts_with("kraken panic: a task cannot wait until every task has ended\n"), "{wrong}");
}

/// They count as waiting tasks, also in a function that C has called.
#[test]
fn tasks_that_all_wait_to_start_one_more_are_reported() {
    let main = "
fn starts() {
    sync.sleep_ms(100)
    sync.spawn(|| print(\"never here\"))
}

fn main() {
    sync.set_task_limit(2)
    for _ in 0..2 { sync.spawn(|| call_now(starts)) }
    print(sync.wait_all(5000))
}
";
    let (code, printed, wrong) = run(main);
    assert!(code != Some(0) && printed.is_empty(), "{printed}");
    assert!(wrong.starts_with("kraken panic: too many tasks: all of them wait to start another one\n"), "{wrong}");

    // As soon as one of them ends, the others get its place.
    let main = "
fn starts() {
    sync.sleep_ms(20)
    sync.spawn(|| sync.sleep_ms(1))
}

fn main() {
    sync.set_task_limit(3)
    for _ in 0..2 { sync.spawn(|| call_now(starts)) }
    for _ in 0..20 { sync.spawn(|| sync.sleep_ms(1)) }
    print(sync.wait_all(5000))
}
";
    must_print(main, "true\n");
}

/// Each of them keeps a thread, and a program can only have so many.
#[test]
fn too_many_waiting_functions_are_reported() {
    let main = "
fn asks() {
    let numbers = sync.channel[int](1)
    let sender = numbers.sender
    sync.spawn(|| { sender.send(7) })
    print(numbers.receiver.recv() else 0)
}

fn main() {
    for _ in 0..600 { sync.spawn(|| call_now(asks)) }
    print(sync.wait_all(3000))
}
";
    let (_, printed, wrong) = run(main);
    assert_eq!(printed, "false\n");
    assert!(wrong.starts_with("kraken: 256 tasks wait in functions that C has called."), "{wrong}");
}

/// Everything that a program needs is still there after `main`.
#[test]
fn a_function_can_run_after_main() {
    let main = "
extern \"C\" from \"stdlib.h\" {
    fn atexit(f: fn()) -> i32
}

fn bye() {
    let mut xs: [str] = []
    for i in 0..1000 { xs.push(f\"value {i} is long enough for a block of memory\") }
    print(xs.len(), xs[999])
    let count = sync.mutex(1)
    count.update(|n| { *n += 1 })
    print(count.with_lock(|n| *n), sync.spawn(|| 5).wait())
}

fn main() {
    atexit(bye)
    for _ in 0..4 {
        sync.spawn(|| {
            while true { sync.sleep_ms(1) }
        })
    }
    sync.sleep_ms(5)
    print(\"main ends\")
}
";
    must_print(main, "main ends\n1000 value 999 is long enough for a block of memory\n2 5\n");
}

/// Builds the C code of a program and the library with one of clang's checkers, and runs it. `kraken build` makes the small
/// C functions between both, so they are written by hand here.
fn check_with(checker: &str, main: &str) {
    let project = Project::new(&format!("{DECLARED}{main}"));
    let (code, made, wrong) = project.kraken(&["emit-c", "src/main.kr"]);
    assert_eq!(code, Some(0), "{wrong}");
    let small = "
#include \"calls.h\"
void kr_g_____c0_K_Kcall__now(void* f) { call_now((plain)f); }
void kr_g_____c0_K_Kcall__often(void* f, int32_t n) { call_often((plain)f, n); }
void kr_g_____c0_K_Kon__threads(void* f, int32_t n) { on_threads((plain)f, n); }
";
    let at = |file: &str| project.0.join(file);
    fs::write(at("main.c"), made + small).expect("the C code");
    let mut clang = Command::new("clang");
    clang.args(["-std=c11", "-fwrapv", "-w", "-O1", "-g", "-fexceptions", "-fno-sanitize-recover=all"]);
    clang.arg(format!("-fsanitize={checker}")).arg("-I").arg(at("c")).arg(at("main.c")).arg(at("c/calls.c"));
    let built = clang.arg("-o").arg(at("main")).args(["-lm", "-pthread"]).output().expect("clang");
    assert!(built.status.success(), "{}", text(&built.stderr));
    let ran = Command::new(at("main")).env("ASAN_OPTIONS", "detect_leaks=0").output().expect("the program");
    let wrong = text(&ran.stderr);
    assert!(ran.status.success() && wrong.is_empty() && text(&ran.stdout) == "done\n", "{checker}: {wrong}");
}

/// The threads that C starts use the same memory, locks and tasks as the rest of the program.
#[test]
fn threads_of_c_and_tasks_work_together() {
    let main = "
fn works() {
    let mut all: [str] = []
    for i in 0..200 { all.push(f\"text {i} is long enough for a block\") }
    let numbers = sync.channel[usize](1)
    let sender = numbers.sender
    let task = sync.spawn(|| {
        sender.send(all.len())
        return all
    })
    let count = sync.mutex(numbers.receiver.recv() else 0)
    count.update(|n| { *n += task.wait().len() })
    if count.with_lock(|n| *n) != 400 { print(\"never here\") }
}

fn main() {
    call_often(works, 3)
    let mut tasks: [sync.Task[int]] = []
    for _ in 0..20 {
        tasks.push(sync.spawn(|| {
            call_now(works)
            call_often(works, 2)
            on_threads(works, 2)
            return 1
        }))
    }
    on_threads(works, 8)
    if sync.wait_each(tasks).len() == 20 { print(\"done\") }
}
";
    thread::scope(|scope| {
        for checker in ["address,undefined", "thread"] {
            scope.spawn(move || check_with(checker, main));
        }
    });
}
