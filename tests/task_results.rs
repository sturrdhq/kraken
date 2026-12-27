//! `sync.spawn` gives a task, and `wait` gives its result. What a task runs can be a closure.

use std::env;
use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

/// A program in a file of its own.
struct Source(PathBuf);

impl Source {
    fn new(name: &str, code: &str) -> Self {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!("kraken_task_results_{name}_{}_{count}", std::process::id()));
        fs::create_dir_all(&dir).expect("a folder for the program");
        fs::write(dir.join("main.kr"), code).expect("the program");
        Self(dir)
    }

    fn kraken(&self, args: &[&str]) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_kraken"));
        command.current_dir(&self.0).args(args).arg("main.kr").output().expect("run kraken")
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The programs in a file under `tests/programs`: name, source, and the lines after `//>`.
fn programs(file: &str) -> Vec<(&str, String, Vec<&str>)> {
    let program = |text| {
        let (name, body): (&str, &str) = str::split_once(text, '\n').expect("a name");
        let (want, code): (Vec<&str>, Vec<&str>) = body.trim_end().lines().partition(|line| line.starts_with("//>"));
        (name, code.join("\n"), want.iter().map(|line| line[3..].trim_start()).collect())
    };
    file.split("=== ").skip(1).map(program).collect()
}

/// Does `check` with every program, a few at a time, and gives what it says about the wrong ones.
fn wrong_ones(all: &[(&str, String, Vec<&str>)], check: impl Fn(&str, &str, &[&str]) -> Option<String> + Sync) -> String {
    let next = AtomicUsize::new(0);
    let work = || {
        let mut wrong = String::new();
        while let Some((name, code, want)) = all.get(next.fetch_add(1, Ordering::Relaxed)) {
            wrong += &check(name, code, want).map(|found| format!("{name}: {found}\n")).unwrap_or_default();
        }
        wrong
    };
    thread::scope(|scope| {
        let threads: Vec<_> = (0..3).map(|_| scope.spawn(work)).collect();
        threads.into_iter().map(|thread| thread.join().expect("the check of a program")).collect()
    })
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn a_task_gives_its_result() {
    must_run(include_str!("programs/task_results_run.txt"), 5);
}

#[test]
fn a_closure_takes_what_it_uses_into_its_task() {
    must_run(include_str!("programs/task_closures_run.txt"), 12);
}

#[test]
fn catch_panic_takes_a_closure() {
    must_run(include_str!("programs/caught_closures_run.txt"), 2);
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

fn must_run(file: &str, at_least: usize) {
    let all = programs(file);
    assert!(all.len() > at_least);
    let wrong = wrong_ones(&all, |name, code, want| {
        let out = Source::new(name, code).kraken(&["run"]);
        let printed = text(&out.stdout);
        (printed.lines().ne(want.iter().copied())).then(|| format!("printed {printed}{}", text(&out.stderr)))
    });
    assert!(wrong.is_empty(), "{wrong}");
}

#[test]
fn wrong_uses_of_a_task_are_refused() {
    must_be_refused(include_str!("programs/task_results_refused.txt"), 18);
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
    must_be_refused(include_str!("programs/caught_closures_refused.txt"), 20);
}

fn must_be_refused(file: &str, at_least: usize) {
    let all = programs(file);
    assert!(all.len() > at_least);
    let wrong = wrong_ones(&all, |name, code, want| {
        let out = Source::new(name, code).kraken(&["check"]);
        let found = text(&out.stderr);
        let mut lines = found.lines();
        let error = lines.next().and_then(|line| line.strip_prefix("error: "));
        let help = |help: &&str| found.lines().any(|line| line.trim() == format!("= help: {help}"));
        let is_right = !out.status.success() && error == want.first().copied() && want.get(1).is_none_or(help);
        (!is_right).then_some(found)
    });
    assert!(wrong.is_empty(), "{wrong}");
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
    let blocks = |rounds: usize| -> i64 {
        let source = Source::new("blocks", &code.replace("ROUNDS", &rounds.to_string()));
        let made = source.kraken(&["emit-c"]);
        assert!(made.status.success(), "{}", text(&made.stderr));
        let at = |file: &str| source.0.join(file);
        fs::write(at("main.c"), &made.stdout).expect("the C code");
        fs::write(at("count.h"), COUNT_BLOCKS).expect("the counter");
        let mut clang = Command::new("clang");
        clang.args(["-std=c11", "-fwrapv", "-w", "-O1", "-fexceptions", "-DKR_PLAIN_MALLOC", "-include"]).arg(at("count.h")).arg(at("main.c"));
        let built = clang.arg("-o").arg(at("main")).args(["-lm", "-pthread"]).output().expect("clang");
        assert!(built.status.success(), "{}", text(&built.stderr));
        let ran = Command::new(at("main")).output().expect("the program");
        assert_eq!(text(&ran.stdout), "true\n", "{}", text(&ran.stderr));
        text(&ran.stderr).trim().parse().expect("the number of blocks")
    };
    let (few, many) = (blocks(20), blocks(420));
    assert!(many < few + 200, "{few} blocks are left after 20 rounds, and {many} after 420");
}

/// Goes in front of a program, which then prints at its end how many blocks it didn't free.
const COUNT_BLOCKS: &str = r#"#define _GNU_SOURCE 1
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
static _Atomic long blocks;
static void print_blocks(void) { fprintf(stderr, "%ld\n", blocks); }
__attribute__((constructor)) static void count_blocks(void) { atexit(print_blocks); }
static inline void* counted(void* p) { if (p) blocks++; return p; }
static inline void* count_malloc(size_t n) { return counted(malloc(n)); }
static inline void* count_calloc(size_t n, size_t size) { return counted(calloc(n, size)); }
static inline void* count_realloc(void* old, size_t n) { return old ? realloc(old, n) : counted(malloc(n)); }
static inline void count_free(void* p) { if (p) blocks--; free(p); }
#define malloc count_malloc
#define calloc count_calloc
#define realloc count_realloc
#define free count_free
"#;
