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
const CLOSURES: &str = include_str!("c_calls_back/src/data.kr");
const KEPT: &str = include_str!("c_calls_back/src/kept.kr");
const KEPT_OUT: &str = include_str!("c_calls_back/kept.txt");
const CLOSURES_OUT: &str = include_str!("c_calls_back/data.txt");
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
    fn again(f: &mut fn(i32, f.data) -> i32, f.data) -> i32
    fn once_more(depth: i32) -> i32
    fn repeats(f.data, times: i32, f: &mut fn(i32, f.data) -> i32) -> i32
    fn stays_with(f: &mut fn(f.data), f.data) -> bool
    fn stays_until_freed(f: fn(f.data), f.data, f.free) -> bool
    fn on_event(f: (fn(f.data, i32) -> i32)?, f.data, f.free)
    fn is_event(f: fn(f.data, i32) -> i32, f.data) -> bool
    fn event(n: i32) -> i32
    fn no_event()
    fn a_thread_frees()
    fn tell()
    fn is_freed() -> i32
    fn a_thread_feeds()
    fn search(f: fn(f.data, &mut i32), f.data, f.free)
    fn threads_keep(f.free, count: i32, f: fn(f.data), f.data)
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

/// A closure that uses something goes to C as a function and a `void *`.
#[test]
fn c_can_call_closures_that_use_something() {
    let project = Project::new(CLOSURES);
    for mode in ["--debug", "--release"] {
        assert_eq!(project.kraken(&["run", mode]), (Some(0), CLOSURES_OUT.to_string(), String::new()), "{mode}");
    }
}

/// C owns what it keeps, until it calls the function that frees it.
#[test]
fn c_can_keep_closures_and_free_them() {
    let project = Project::new(KEPT);
    for mode in ["--debug", "--release"] {
        assert_eq!(project.kraken(&["run", mode]), (Some(0), KEPT_OUT.to_string(), String::new()), "{mode}");
    }
}

/// C gives a pointer to its own struct, and Kraken uses that without a copy.
#[test]
fn c_can_give_its_structs() {
    let project = Project::new(include_str!("c_calls_back/src/structs.kr"));
    let wanted = include_str!("c_calls_back/structs.txt");
    for mode in ["--debug", "--release"] {
        assert_eq!(project.kraken(&["run", mode]), (Some(0), wanted.to_string(), String::new()), "{mode}");
    }
    // The second pointer leads into the struct.
    let main = r#"extern "C" from "calls.h" {
    struct spot { x: f32, y: f32 }
    struct input { kind: i32, at: spot, .. }
    fn same_input(f: &fn(&mut input, &mut f32)) -> i32
}

fn main() {
    print(same_input(|one, y| {
        one.at.y = 1.0
        *y = 2.0
    }))
}
"#;
    let (code, printed, wrong) = Project::new(main).kraken(&["run"]);
    assert!(code != Some(0) && printed.is_empty(), "{printed}");
    let start =
        "kraken panic: C gave the same memory for `one` and `y` in closure 1 in main, and one of them can change it\n";
    assert!(wrong.starts_with(start), "{wrong}");
}

/// Another thread frees the closure as soon as it knows that it may. The closure is only gone when it is done.
#[test]
fn a_closure_stays_until_it_is_done() {
    let ways = [
        // Another task, which learns it from a lock.
        "let step = sync.mutex(0)
    let seen = step.share()
    on_event(|n| {
        seen.update(|at| { *at = 1 })
        while seen.with_lock(|at| *at) != 2 { sync.yield_now() }
        return n + name.len() as i32
    })
    let other = sync.spawn(|| {
        while step.with_lock(|at| *at) != 1 { sync.yield_now() }
        no_event()
        step.update(|at| { *at = 2 })
    })
    let got = event(5)
    other.wait()",
        // A task that it starts itself.
        "on_event(|n| {
        sync.spawn(|| no_event()).wait()
        return n + name.len() as i32
    })
    let got = event(5)",
        // A thread of C, in a program without tasks.
        "on_event(|n| {
        tell()
        while is_freed() == 0 {}
        return n + name.len() as i32
    })
    a_thread_frees()
    let got = event(5)",
        // The same, and it learns it because the closure opens a file.
        "on_event(|n| {
        let text = read_file(\"pipe\") else str(\"\")
        return n + text.len() as i32 + goes_on(&numbers)
    })
    a_thread_feeds()
    let got = event(5)",
        // The same, and it learns it from a variable of C that the closure sets.
        "search(|stop| {
        *stop = 1
        *stop = goes_on(&numbers)
    })
    let got = name.len() as i32 + 5",
    ];
    thread::scope(|scope| {
        for way in ways {
            let end = "print(got == 43 ? \"done\" : \"wrong\")";
            let main = format!(
                "
fn goes_on(numbers: &[int]) -> i32 {{
    let mut at = 0
    for i in 0..20000000 {{ at = (at + numbers[(at + i) % 8]) % 1000003 }}
    return at < 0 ? 0 : 38
}}

fn main() {{
    let name = f\"{{5}} is long enough for a block of memory\"
    let mut numbers: [int] = []
    for i in 0..8 {{ numbers.push(i * 3 % 7) }}
    {way}
    {end}
}}
"
            );
            scope.spawn(move || check_with("address", &main));
        }
    });
}

/// For that, it has one more owner from the start. A closure that only computes doesn't need it: nobody can see how far it is.
#[test]
fn only_a_closure_that_others_can_see_has_one_more_owner() {
    let start = "import \"std/exec\"\nimport \"std/fs\"\nimport \"std/os\"\n";
    let calls = [
        ("print(n)", true),
        ("let mut all = [n]; all.push(3)", false),
        ("let twice = double(n)", false),
        ("says(&name)", true),
        ("os.eprint(&name)", true),
        ("total.update(|x| { *x += 1 })", true),
        ("sender.send(1)", true),
        ("sync.yield_now()", true),
        ("sync.sleep_ms(1)", true),
        ("sync.spawn(|| 1).wait()", true),
        ("fs.exists(&name)", true),
        ("exec.run(&name, &[str(\"x\")], 100) else { return 1 }", true),
        ("event(1)", true),
        ("call_now(nothing_at_all)", true),
        ("read_file(&name) else { return 1 }", true),
    ];
    thread::scope(|scope| {
        for (call, has_owner) in calls {
            scope.spawn(move || {
                let main = format!(
                    "{start}{DECLARED}
fn double(n: i32) -> i32 {{ return n * 2 }}

fn nothing_at_all() {{}}

fn says(text: &str) {{ print(text) }}

fn main() {{
    let name = str(\"name\")
    let total = sync.mutex(0)
    let messages = sync.channel[int](9)
    let sender = messages.sender
    on_event(|n| {{
        {call}
        return n + name.len() as i32
    }})
}}
"
                );
                let (code, made, wrong) = Project::new(&main).kraken(&["emit-c", "src/main.kr"]);
                assert_eq!(code, Some(0), "{call}: {wrong}");
                assert_eq!(made.contains("    kr_closure_copy((uintptr_t)v"), has_owner, "{call}");
            });
        }
    });
    // What it writes there can be seen in C.
    let main = "fn main() {\n    let n = str(\"n\").len() as i32\n    let all = [n]\n    search(|stop| { *stop = all[0] })\n}\n";
    let (code, made, wrong) = Project::new(&format!("{DECLARED}{main}")).kraken(&["emit-c", "src/main.kr"]);
    assert!(code == Some(0) && made.contains("    kr_closure_copy((uintptr_t)v"), "{wrong}");
}

/// C finds a function again by both of its addresses, also if only one of the declarations has a `.free`. C owns the closure
/// once more each time that it gets it.
#[test]
fn c_finds_a_closure_again() {
    let main = "
struct Mine {
    name: str

    auto fn close(self) { print(\"closed\", self.name) }
}

fn naming(name: &str) -> fn(i32) -> i32 {
    let mine = Mine(name: str(name))
    return |n| n + mine.name.len() as i32
}

fn main() {
    let first = naming(\"first\")
    on_event(first)
    print(is_event(first), is_event(naming(\"other\")), event(1))
    on_event(naming(\"second\"))
    print(is_event(first), event(1))
    no_event()
}
";
    must_print(main, "true false 6\nfalse 7\nclosed second\n");
}

/// While it runs, nothing else can change what it changes. So C can't call it a second time.
#[test]
fn a_closure_that_changes_something_runs_once_at_a_time() {
    let main = "
fn main() {
    let mut all = [1, 2, 3]
    print(again(|depth| {
        let first = &mut all[0]
        let got = if depth == 5 { once_more(depth) } else { depth }
        *first += 1
        return got
    }))
    print(all)
    print(again(|depth| {
        for x in &mut all { *x += once_more(depth) as int }
        all.clear()
        return depth
    }))
}
";
    let (code, printed, wrong) = run(main);
    assert_eq!(printed, "0\n[2, 2, 3]\n");
    assert!(code != Some(0), "{wrong}");
    assert!(wrong.starts_with("kraken panic: C called closure 2 in main again while it still runs\n"), "{wrong}");
}

/// While it waits, another task can call C, and C could call the closure from there.
#[test]
fn a_closure_that_waits_runs_once_at_a_time() {
    let main = "
fn main() {
    let messages = sync.channel[int](1)
    let sender = messages.sender
    let mut all = [1]
    sync.spawn(|| {
        sync.sleep_ms(20)
        once_more(0)
        sender.send(1)
    })
    again(|depth| {
        let first = &all[0]
        let got = if depth == 0 { messages.receiver.recv() else 0 } else { 0 }
        print(got, *first)
        all.clear()
        return depth
    })
}
";
    let (code, printed, wrong) = run(main);
    assert!(code != Some(0) && printed.is_empty(), "{printed}");
    assert!(wrong.starts_with("kraken panic: C called closure 1 in main again while it still runs\n"), "{wrong}");
}

/// What only reads can run again, also if a lock lets it change something.
#[test]
fn a_closure_that_only_reads_runs_again() {
    let main = r#"
fn deeper(depth: i32) -> i32 { return once_more(depth) }

fn pass_on(f: &fn(i32) -> i32) -> i32 { return again(f) }

fn lengths[T](xs: &[T]) -> i32 { return again(|depth| once_more(depth) + xs.len() as i32) }

fn main() {
    let name = str("a name")
    let seen = sync.mutex(0)
    print(again(|depth| {
        seen.update(|n| *n += name.len() as int)
        return once_more(depth)
    }))
    seen.update(|n| print(*n))
    print(again(deeper), again(|depth| once_more(depth)))
    print(pass_on(|depth| once_more(depth) + name.len() as i32))
    print(lengths(&[1, 2]), lengths(&["a"]))
    let kept: fn(i32) -> i32 = |depth| once_more(depth) + name.len() as i32
    print(again(&kept))
}
"#;
    let (code, printed, wrong) = run(main);
    assert_eq!((code, &printed[..], &wrong[..]), (Some(0), "3\n24\n3 3\n27\n11 7\n27\n", ""));
}

/// Whatever is between C and the closure, it can't change something twice at a time.
#[test]
fn no_way_leads_around_the_check() {
    let passed_on = r#"
fn pass_on(f: &mut fn(i32) -> i32) -> i32 { return again(|depth| f(depth)) }

fn main() {
    let mut xs = [1, 2, 3]
    pass_on(|depth| {
        for x in &mut xs { *x += once_more(depth) as int }
        xs.clear()
        return depth
    })
    print(xs)
}
"#;
    let in_a_field = r#"
struct Window {
    xs: [int]

    fn run(&mut self) {
        again(|depth| {
            for x in &mut self.xs { *x += once_more(depth) as int }
            self.xs.clear()
            return depth
        })
    }
}

fn main() {
    let mut window = Window(xs: [1, 2])
    window.run()
}
"#;
    let closes = r#"
struct Calls {
    n: i32

    auto fn close(self) { once_more(self.n) }
}

fn main() {
    let mut xs = [1, 2, 3]
    again(|depth| {
        for x in &mut xs {
            let calls = Calls(n: depth)
            *x += 1
        }
        xs.clear()
        return depth
    })
    print(xs)
}
"#;
    thread::scope(|scope| {
        for main in [passed_on, in_a_field, closes] {
            scope.spawn(move || {
                let (code, printed, wrong) = run(main);
                assert!(code != Some(0) && printed.is_empty(), "{main}{printed}");
                assert!(wrong.contains(" again while it still runs\n"), "{wrong}");
            });
        }
    });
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
    must_be_refused(include_str!("programs/c_calls_back_refused.txt"), 30);
    must_be_refused(include_str!("programs/c_calls_closures_refused.txt"), 16);
    must_be_refused(include_str!("programs/c_calls_kept_refused.txt"), 16);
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
    let line = |text: &str| 1 + format!("{DECLARED}{broken}").lines().position(|line| line.contains(text)).unwrap();
    let start = format!(
        "kraken panic: list index out of bounds: index 15, len 2\n  --> src/main.kr:{}:14\n     in broken\n     called by C code\n",
        line("print(xs[")
    );
    let calls = format!("     called by calls at src/main.kr:{}:5\n", line("call_now(broken)"));
    let ways = [
        ("main", "calls()", "called by main"),
        ("a catch", "print(sync.catch_panic(|| calls()))", "called by closure 1 in main"),
        ("a task", "sync.spawn(|| calls()).wait()", "called by task 1 in main"),
        ("a thread", "sync.spawn_os(|| calls()).wait()", "called by task 1 in main"),
        ("a thread of C", "on_threads(broken, 1)", "called by C code\n"),
    ];
    let (start, calls) = (start.as_str(), calls.as_str());
    thread::scope(|scope| {
        for (name, call, callers) in ways {
            scope.spawn(move || {
                let (code, printed, wrong) = run(&format!("{broken}\nfn main() {{\n    {call}\n    print(\"never here\")\n}}\n"));
                assert_ne!(code, Some(0), "{name}");
                assert!(!printed.contains("never here") && !printed.contains("before C"), "{name}: {printed}");
                assert!(wrong.starts_with(start) && wrong.contains(callers), "{name}: {wrong}");
                assert_eq!(wrong.contains(calls), name != "a thread of C", "{name}: {wrong}");
                // Without tasks and `catch_panic`, a panic ends the program anyway.
                let has_reason = wrong.ends_with("C called this function, so the whole program ends\n");
                assert_eq!(has_reason, call.contains("sync."), "{name}: {wrong}");
            });
        }
    });
}

/// A program without tasks closes nothing after a panic. Its functions for C still have a line of their own in the list.
#[test]
fn a_lock_is_not_taken_again_through_c() {
    let main = "
fn main() {
    let total = sync.mutex(1)
    total.update(|n| {
        *n += 1
        print(again(|depth| {
            total.update(|m| { *m += 1 })
            return depth
        }))
    })
    print(\"never here\")
}
";
    let (code, printed, wrong) = run(main);
    assert_ne!(code, Some(0));
    assert_eq!(printed, "");
    assert!(wrong.starts_with("kraken panic: this task waits for a lock that it holds itself\n"), "{wrong}");
    let mut callers = wrong.lines().skip_while(|line| !line.contains("called by closure 1 in closure 1 in main at"));
    assert_eq!(callers.nth(1), Some("     called by C code"), "{wrong}");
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
        "kraken panic: C gave the same memory for `a` and `b` in closure 1 in main, and one of them can change it\n";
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

/// The same for a function that C gets out of a variable that may be `none`.
#[test]
fn a_task_stays_on_its_thread_with_an_optional_function() {
    let main = r#"import "std/sync"

extern "C" from "calls.h" {
    fn stays_with(f: (&mut fn(f.data))?, f.data) -> bool
}

fn pass_on(f: (&mut fn())?) -> bool { return stays_with(f) }

fn main() {
    let mut tasks: [sync.Task[bool]] = []
    for _ in 0..40 { tasks.push(sync.spawn(|| pass_on(|| sync.sleep_ms(1)))) }
    let mut stayed = 0
    for good in sync.wait_each(tasks) {
        if good { stayed += 1 }
    }
    print(stayed)
}
"#;
    let project = Project::new(main);
    for mode in ["--debug", "--release"] {
        assert_eq!(project.kraken(&["run", mode]), (Some(0), "40\n".to_string(), String::new()), "{mode}");
    }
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
    assert!(wrong.starts_with("kraken panic: too many tasks: 2 are open, and each of them waits for another one to end"), "{wrong}");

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
    let sleeps = "
fn sleeps() { sync.sleep_ms(60000) }

fn main() {
    for _ in 0..300 { sync.spawn(|| call_now(sleeps)) }
    print(sync.wait_all(3000))
}
";
    for main in [main, sleeps] {
        let (_, printed, wrong) = run(main);
        assert_eq!(printed, "false\n");
        assert!(wrong.starts_with("kraken: 256 tasks wait in functions that C has called."), "{wrong}");
    }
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
    // On Linux, this would report it if C has a `const int *` where Kraken has a `void *`. They look the same.
    let checks = [&format!("-fsanitize={checker}"), "-fno-sanitize=function"];
    must_be_done(&["-O1", "-g", "-fno-sanitize-recover=all", checks[0], checks[1]], main, &[]);
}

/// Builds the C code of a program and the library with `flags`, after `changes` in the code, and runs it.
fn must_be_done(flags: &[&str], main: &str, changes: &[(&str, &str)]) {
    let project = Project::new(&format!("{DECLARED}{main}"));
    let (code, mut made, wrong) = project.kraken(&["emit-c", "src/main.kr"]);
    assert_eq!(code, Some(0), "{wrong}");
    for (from, to) in changes {
        assert_eq!(made.matches(from).count(), 1, "{from}");
        made = made.replace(from, to);
    }
    let small = "
#include \"calls.h\"
void kr_g_____c0_K_Kcall__now(void* f) { call_now((plain)f); }
void kr_g_____c0_K_Kcall__often(void* f, int32_t n) { call_often((plain)f, n); }
void kr_g_____c0_K_Kon__threads(void* f, int32_t n) { on_threads((plain)f, n); }
uint8_t kr_g_____c0_K_Kstays__on__thread(void* f) { return stays_on_thread((plain)f); }
int32_t kr_g_____c0_K_Krepeats(void* data, int32_t n, void* f) { return repeats(data, n, (int (*)(int, const void*))f); }
typedef void with_data(void*);
void kr_g_____c0_K_Kon__event(void* f, void* data, void* done) { on_event((int (*)(void*, int))f, data, (with_data*)done); }
int32_t kr_g_____c0_K_Kevent(int32_t n) { return event(n); }
void kr_g_____c0_K_Kno__event(void) { no_event(); }
void kr_g_____c0_K_Ka__thread__frees(void) { a_thread_frees(); }
void kr_g_____c0_K_Ktell(void) { tell(); }
int32_t kr_g_____c0_K_Kis__freed(void) { return is_freed(); }
void kr_g_____c0_K_Ka__thread__feeds(void) { a_thread_feeds(); }
void kr_g_____c0_K_Ksearch(void* f, void* data, void* done) {
    search((void (*)(void*, int*))f, data, (with_data*)done);
}
void kr_g_____c0_K_Kthreads__keep(void* done, int32_t n, void* f, void* data) {
    threads_keep((with_data*)done, n, (with_data*)f, data);
}
";
    let at = |file: &str| project.0.join(file);
    fs::write(at("main.c"), made + small).expect("the C code");
    let mut clang = Command::new("clang");
    clang.args(["-std=c11", "-fwrapv", "-w", "-fexceptions"]).args(flags);
    clang.arg("-I").arg(at("c")).arg(at("main.c")).arg(at("c/calls.c"));
    let built = clang.arg("-o").arg(at("main")).args(["-lm", "-pthread"]).output().expect("clang");
    assert!(built.status.success(), "{}", text(&built.stderr));
    let mut program = Command::new(at("main"));
    let ran = program.env("ASAN_OPTIONS", "detect_leaks=0").current_dir(&project.0).output().expect("the program");
    let wrong = text(&ran.stderr);
    assert!(ran.status.success() && wrong.is_empty() && text(&ran.stdout) == "done\n", "{flags:?}: {wrong}");
}

/// Closing a value can wait as well. A type doesn't say what a kept closure owns, or what is behind a pointer.
#[test]
fn a_task_stays_on_its_thread_while_something_closes() {
    let main = r#"
struct Waits {
    n: int

    fn get(&self) -> int { return self.n }

    auto fn close(self) { sync.sleep_ms(1) }
}

fn keep(n: int) -> fn(int) -> int {
    let waits = Waits(n: n)
    return |x| x + waits.get()
}

fn kept(all: &mut [fn(int) -> int]) -> bool { return stays_with(|| { all.pop() }) }

fn behind_a_pointer(all: &mut [Waits]) -> bool { return stays_with(|| all.clear()) }

fn main() {
    let mut tasks: [sync.Task[bool]] = []
    for i in 0..300 {
        tasks.push(sync.spawn(|| {
            let mut all = [keep(i)]
            return kept(&mut all)
        }))
        tasks.push(sync.spawn(|| {
            let mut all = [Waits(n: i)]
            return behind_a_pointer(&mut all)
        }))
        tasks.push(sync.spawn(|| {
            let waits = Waits(n: i)
            return stays_until_freed(|| { if waits.get() != i { print("never here") } })
        }))
    }
    let mut moved = [0, 0, 0]
    for i, stayed in sync.wait_each(tasks) {
        if !stayed { moved[i % 3] += 1 }
    }
    print(moved)
}
"#;
    must_print(main, "[0, 0, 0]\n");
}

/// A task that waits in a function which C called keeps its thread. So it starts another worker for the others. Here, there is
/// one processor, and the watcher that would do it later only looks every 100 seconds.
#[test]
fn a_task_that_keeps_its_thread_starts_another_worker() {
    let main = "
fn asks() {
    let numbers = sync.channel[int](1)
    let sender = numbers.sender
    sync.spawn(|| { sender.send(7) })
    let got = numbers.receiver.recv() else 0
    if got != 7 { print(\"never here\") }
}

fn sleeps() {
    let count = sync.mutex(0)
    sync.sleep_ms(20)
    count.update(|n| { *n += 1 })
}

fn main() {
    let mut tasks: [sync.Task[bool]] = []
    for i in 0..60 {
        tasks.push(sync.spawn(|| stays_on_thread(asks) && (i % 10 > 0 || stays_on_thread(sleeps))))
    }
    for stayed in sync.wait_each(tasks) {
        if !stayed { print(\"another thread\") }
    }
    print(\"done\")
}
";
    let changes = [
        ("#define KR_TASKS_LOOK_MS 10\n", "#define KR_TASKS_LOOK_MS 100000\n"),
        (
            "#ifndef KR_PROCESSORS",
            "#define KR_PROCESSORS\nstatic size_t kr_processors(void) { return 1; }\n#ifndef KR_PROCESSORS",
        ),
    ];
    let start = std::time::Instant::now();
    must_be_done(&["-O2"], main, &changes);
    assert!(start.elapsed().as_secs() < 90, "the watcher did it");
}

/// The threads that C starts use the same memory, locks and tasks as the rest of the program.
#[test]
fn threads_of_c_and_tasks_work_together() {
    let main = "
/// C frees each closure after its last call, on any thread, or while it runs.
fn keeps() -> int {
    let names = [str(\"a text that is long enough for a block of memory\"), str(\"b\")]
    let count = sync.mutex(0)
    let counts = count.share()
    threads_keep(4, || {
        let long = f\"{names[0]} and {names[1]}\"
        counts.update(|n| { *n += long.len() as int })
    })
    return count.with_lock(|n| *n)
}

fn frees_itself() -> i32 {
    let name = str(\"another text that is long enough for a block\")
    on_event(|n| {
        no_event()
        return n + name.len() as i32
    })
    return event(1) + event(1)
}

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

fn adds(texts: &[str]) -> int {
    let mut all: [str] = []
    repeats(3, |depth| {
        for text in texts { all.push(f\"{text} {depth}, which is long enough for a block\") }
        let last = all.pop() else { return 0 }
        sync.yield_now()
        all.push(last)
        return 1
    })
    return all.len() as int
}

fn main() {
    call_often(works, 3)
    if frees_itself() != 44 || keeps() != 4 * 50 * 54 { print(frees_itself(), keeps()) }
    let mut tasks: [sync.Task[int]] = []
    for _ in 0..20 {
        tasks.push(sync.spawn(|| {
            keeps()
            call_now(works)
            call_often(works, 2)
            on_threads(works, 2)
            return adds(&[str(\"a\"), str(\"b\")])
        }))
    }
    on_threads(works, 8)
    if sync.wait_each(tasks).len() == 20 { print(\"done\") }
}
";
    thread::scope(|scope| {
        for checker in ["address,undefined", "thread"] {
            if checker != "thread" || !common::is_emulated() {
                scope.spawn(move || check_with(checker, main));
            }
        }
    });
}
