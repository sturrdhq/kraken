//! `std/random` in whole programs. What the numbers are like is tested in `stdlib/test_random.kr`.

mod common;

use common::limit::InTime;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A folder that is removed when the test ends.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("kraken_random_{name}_{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Folder(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run(folder: &Path, way: &str, source: &str) -> Output {
    let file = folder.join("main.kr");
    std::fs::write(&file, source).unwrap();
    Command::new(env!("CARGO_BIN_EXE_kraken")).args(["run", way]).arg(file).output().unwrap()
}

/// So many functions that the program is compiled in parts. All of them use the numbers of the thread.
fn many_functions() -> String {
    let one = |i: usize| format!("fn number{i}(high: int) -> int {{\n    return random.int(0, high) + random.int({i}, {i})\n}}\n");
    let all: String = (0..80).map(one).collect();
    let calls: String = (0..80).map(|i| format!("    sum += number{i}(0)\n")).collect();
    format!("{all}\nfn sum_of_all() -> int {{\n    let mut sum = 0\n{calls}    return sum\n}}\n")
}

#[test]
fn programs_in_parts_have_random_numbers_with_and_without_tasks() {
    let folder = Folder::new("parts");
    let functions = many_functions();
    let alone = format!(
        "import \"std/random\"\n\n{functions}\nfn main() {{\n    print(sum_of_all(), random.shuffled([1, 1]), random.float() < 1.0)\n}}\n"
    );
    let with_tasks = format!(
        "import \"std/random\"\nimport \"std/sync\"\n\n{functions}\nfn main() {{\n    \
         let sum = sync.spawn(sum_of_all)\n    print(sum.wait(), random.shuffled([1, 1]), random.float() < 1.0)\n}}\n"
    );
    for source in [alone, with_tasks] {
        for way in ["--debug", "--release"] {
            let out = run(&folder.0, way, &source);
            assert!(out.status.success(), "{way}: {}", String::from_utf8_lossy(&out.stderr));
            assert_eq!(String::from_utf8_lossy(&out.stdout), "3160 [1, 1] true\n", "{way}");
        }
    }
}

/// 100 tasks that go on in another thread again and again, and how many of their numbers came twice. `float` is small
/// enough to be copied into the loop of a program in parts, and only there clang could keep the place of the state.
const NUMBERS_OF_TASKS: &str = "
fn draw() -> [u64] {
    let mut all: [u64] = []
    for _ in 0..1000 {
        all.push((random.float() * 9007199254740992.0) as u64)
        sync.yield_now()
        all.push((random.float() * 9007199254740992.0) as u64)
    }
    return all
}

fn main() {
    let mut tasks: [sync.Task[[u64]]] = []
    for _ in 0..100 { tasks.push(sync.spawn(draw)) }
    let mut all: [u64] = []
    for some in sync.wait_each(tasks) { for n in some { all.push(n) } }
    sort(&mut all)
    let mut twice = 0
    for i in 1..all.len() { if all[i] == all[i - 1] { twice += 1 } }
    print(twice)
}
";

/// The state remembers the thread it belongs to, and each number asks whether that is the thread that runs now. The
/// number is an input of the `asm`, so clang asks again for each one, and nothing else about the program changes.
const THREAD_OF_A_STATE: &str = r#"
#include <stdint.h>
#include <stdio.h>
#include <unistd.h>
__attribute__((unused)) static inline uint64_t kr_thread_of(uint64_t number) {
    uint64_t here;
#if defined(__APPLE__) && defined(__aarch64__)
    __asm__("mrs %0, tpidrro_el0" : "=r"(here) : "r"(number));
    here &= ~(uint64_t)7;
#elif defined(__APPLE__)
    __asm__("movq %%gs:0, %0" : "=r"(here) : "r"(number));
#elif defined(__x86_64__)
    __asm__("movq %%fs:0, %0" : "=r"(here) : "r"(number));
#else
    __asm__("mrs %0, tpidr_el0" : "=r"(here) : "r"(number));
#endif
    return here;
}
__attribute__((unused, noinline, cold, noreturn)) static void kr_wrong_thread(void) {
    fputs("the state of another thread\n", stderr);
    _exit(99);
}
__attribute__((unused)) static inline uint64_t kr_checked(uint64_t number, uint64_t owner) {
    if (owner != kr_thread_of(number)) kr_wrong_thread();
    return number;
}
"#;

/// A folder with a `clang` that adds `THREAD_OF_A_STATE` to the runtime. `moved` is what the runtime asks for the place of
/// the state with: `kr_random_moved`, or something else that breaks it. If a line of `random.h` that this changes isn't
/// there any more, the build fails and names it.
fn clang_with_threads(folder: &Path, name: &str, moved: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = std::env::var("PATH").unwrap();
    let clang = path.split(':').map(|part| Path::new(part).join("clang")).find(|file| file.is_file()).expect("clang");
    let folder = folder.join(name);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("thread.h"), THREAD_OF_A_STATE).unwrap();
    let script = format!(
        r#"#!/bin/sh
for a in "$@"; do case $a in *.c|*.h) for f in "$a" "$(dirname "$a")/kr_shared.h"; do
if grep -q 'kr_random_place(kr_random_moved)' "$f" 2>/dev/null && ! grep -q kr_thread_of "$f"; then
sed -e '/^#define KRAKEN_RANDOM_H$/a\
#include "{folder}/thread.h"
' -e 's/^    KrRandomState state;$/& uint64_t owner;/' \
-e 's/^        kr_random.is_started = true;$/& kr_random.owner = kr_thread_of((uint64_t)kr_random.state);/' \
-e 's/^    return \((uint64_t)(\*state += .*)\);$/    return kr_checked(\1, ((KrRandom*)state)->owner);/' \
-e 's/kr_random_place(kr_random_moved)/kr_random_place({moved})/' "$f" > "$f.$$"
for part in '/thread.h"' 'uint64_t owner;' 'kr_random.owner = ' 'return kr_checked(' 'kr_random_place({moved})'; do
grep -qF "$part" "$f.$$" || {{ echo "error: random.h has changed, and tests/random.rs didn't add: $part" >&2; exit 1; }}
done
mv "$f.$$" "$f"
fi; done;; esac; done
exec '{clang}' "$@"
"#,
        folder = folder.display(),
        clang = clang.display()
    );
    std::fs::write(folder.join("clang"), script).unwrap();
    std::fs::set_permissions(folder.join("clang"), std::fs::Permissions::from_mode(0o755)).unwrap();
    folder
}

/// A program that only has a `Random` of its own doesn't need the numbers of the thread, and has no runtime for them.
#[test]
fn numbers_with_a_seed_need_no_runtime() {
    let folder = Folder::new("seed");
    let source = r#"import { Random } from "std/random"

fn main() {
    let mut dice = Random.with_seed(1)
    let mut same = Random.with_seed(1)
    let mut is_right = true
    for count in 1..2000 {
        let n = dice.int(1, count)
        if n < 1 || n > count || n != same.int(1, count) { is_right = false }
    }
    print(is_right, dice.shuffled([1]), dice.pick(&[7]))
}
"#;
    for way in ["--debug", "--release"] {
        let out = run(&folder.0, way, source);
        assert_eq!(String::from_utf8_lossy(&out.stdout), "true [1] 7\n", "{way}: {}", String::from_utf8_lossy(&out.stderr));
    }
}

/// Each task has to use the state of the thread that it is on, see `kr_random_moved`. The second build has a runtime
/// where clang may keep the old one. That has to show, or this test would find nothing. One number after a task has
/// changed its thread is enough. If no task does that in one run, the program runs again.
#[test]
fn tasks_never_share_a_state() {
    if std::thread::available_parallelism().map_or(1, |n| n.get()) == 1 {
        return;
    }
    let folder = Folder::new("tasks");
    let right = clang_with_threads(&folder.0, "right", "kr_random_moved");
    let wrong = clang_with_threads(&folder.0, "wrong", "0");
    let start = "import sort from \"std/collections\"\nimport \"std/random\"\nimport \"std/sync\"\n";
    let small = format!("{start}{NUMBERS_OF_TASKS}");
    let in_parts = small.replace("    print(twice)\n", "    print(twice + sum_of_all() - 3160)\n") + &many_functions();
    for (name, source) in [("small", small), ("in parts", in_parts)] {
        let file = folder.0.join("main.kr");
        std::fs::write(&file, source).unwrap();
        let build = |clang: &Path| {
            let program = clang.join("program");
            let out = Command::new(env!("CARGO_BIN_EXE_kraken"))
                .args(["build", "--release"])
                .arg(&file)
                .arg("-o")
                .arg(&program)
                .env("PATH", format!("{}:{}", clang.display(), std::env::var("PATH").unwrap()))
                .env("XDG_CACHE_HOME", clang.join("cache"))
                .output()
                .unwrap();
            assert!(out.status.success(), "{name}: {}", String::from_utf8_lossy(&out.stderr));
            program
        };
        let out = Command::new(build(&right)).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "0\n", "{name}: {}", String::from_utf8_lossy(&out.stderr));
        let program = build(&wrong);
        let is_found = |_| Command::new(&program).output().unwrap().status.code() == Some(99);
        assert!((0..50).any(is_found), "{name}: the wrong runtime isn't found");
    }
}

/// Many tasks that take a number, let others run, and take one again.
const NUMBERS_IN_TURNS: &str = r#"import "std/random"
import "std/sync"

fn take(id: int) -> int {
    let mut wrong = 0
    for i in 0..40 {
        let first = random.int(1, 6)
        if (i + id) % 4 == 0 { sync.sleep_ms(1) } else { sync.yield_now() }
        let second = random.int(1, 6)
        if first < 1 || first > 6 || second < 1 || second > 6 { wrong += 1 }
    }
    return wrong
}

fn main() {
    let mut tasks: [sync.Task[int]] = []
    for id in 0..60 { tasks.push(sync.spawn(|| take(id))) }
    let mut wrong = 0
    for count in sync.wait_each(tasks) { wrong += count }
    print(wrong)
}
"#;

/// For ThreadSanitizer each task is a thread, so it must not look at the state that all tasks of a thread use, see
/// `kr_random_here`. The second program has a runtime where it does look. It has to report that, or this test would find
/// nothing.
#[test]
fn the_thread_checker_reports_nothing_when_tasks_take_numbers() {
    let folder = Folder::new("checker");
    let build = |name: &str, source: &str| {
        let (file, program) = (folder.0.join(format!("{name}.c")), folder.0.join(name));
        std::fs::write(&file, source).unwrap();
        let mut clang = Command::new("clang");
        clang.args(["-std=gnu11", "-fwrapv", "-fexceptions", "-w", "-O1", "-g", "-fsanitize=thread", "-o"]);
        let out = clang.arg(&program).arg(&file).args(["-lpthread", "-lm"]).output_in_time().unwrap();
        assert!(out.status.success(), "{name}: {}", String::from_utf8_lossy(&out.stderr));
        program
    };
    // It can't start under some emulators. Then not even an empty program runs.
    if !Command::new(build("empty", "int main(void) { return 0; }\n")).output_in_time().unwrap().status.success() {
        return;
    }
    let file = folder.0.join("main.kr");
    std::fs::write(&file, NUMBERS_IN_TURNS).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_kraken")).arg("emit-c").arg(&file).output_in_time().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let source = String::from_utf8(out.stdout).unwrap();

    // All tasks have ended before the program does, so it needn't wait a second for late reports.
    let start = |program: &Path| {
        Command::new(program).env("TSAN_OPTIONS", "atexit_sleep_ms=0").output_in_time().unwrap()
    };
    let right = build("right", &source);
    for _ in 0..3 {
        let out = start(&right);
        let said = String::from_utf8_lossy(&out.stderr);
        assert_eq!((String::from_utf8_lossy(&out.stdout).as_ref(), said.as_ref()), ("0\n", ""));
    }

    let mut looks = source;
    for function in ["KrRandomState* kr_random_here(void) {", "uint64_t kr_random_step(void) {"] {
        let marked = format!("__attribute__((no_sanitize(\"thread\"))) static inline {function}");
        assert!(looks.contains(&marked), "random.h has changed, and this test doesn't find: {marked}");
        looks = looks.replace(&marked, &format!("static inline {function}"));
    }
    let looks = build("looks", &looks);
    let is_reported = |_| {
        let out = start(&looks);
        !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("data race")
    };
    assert!((0..20).any(is_reported), "the runtime without the mark isn't found");
}

#[test]
fn a_wrong_range_shows_the_line_of_the_program() {
    let folder = Folder::new("range");
    let calls = [
        ("random.int(6, 1)", "`low` is above `high` in `int(low, high)`"),
        ("random.Random.with_seed(1).int(6, 1)", "`low` is above `high` in `int(low, high)`"),
    ];
    for (call, panic) in calls {
        for way in ["--debug", "--release"] {
            let out = run(&folder.0, way, &format!("import \"std/random\"\n\nfn main() {{\n    print({call})\n}}\n"));
            let err = String::from_utf8_lossy(&out.stderr);
            assert!(!out.status.success() && err.contains(panic) && err.contains("main.kr:4:"), "{call} {way}: {err}");
        }
    }
}
