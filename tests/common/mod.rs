//! For tests that run whole programs: the files under `tests/programs`, and what a program leaves in memory.

// Not every test needs all of it.
#![allow(dead_code)]

pub mod limit;

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use limit::InTime;

/// Whether the tests run in an emulator, where ThreadSanitizer can't start. See `is_emulated` in src/runtime.rs.
pub fn is_emulated() -> bool {
    env::var_os("KRAKEN_EMULATED").is_some_and(|value| !value.is_empty())
}

/// A program in a file of its own.
pub struct Source(pub PathBuf);

impl Source {
    pub fn new(name: &str, code: &str) -> Self {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!("kraken_task_results_{name}_{}_{count}", std::process::id()));
        fs::create_dir_all(&dir).expect("a folder for the program");
        fs::write(dir.join("main.kr"), code).expect("the program");
        Self(dir)
    }

    pub fn kraken(&self, args: &[&str]) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_kraken"));
        command.current_dir(&self.0).args(args).arg("main.kr").output_in_time().expect("run kraken")
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The programs in a file under `tests/programs`: name, source, and the lines after `//>`.
pub fn programs(file: &str) -> Vec<(&str, String, Vec<&str>)> {
    let program = |text| {
        let (name, body): (&str, &str) = str::split_once(text, '\n').expect("a name");
        let (want, code): (Vec<&str>, Vec<&str>) = body.trim_end().lines().partition(|line| line.starts_with("//>"));
        (name, code.join("\n"), want.iter().map(|line| line[3..].trim_start()).collect())
    };
    file.split("=== ").skip(1).map(program).collect()
}

/// Does `check` with every program, a few at a time, and gives what it says about the wrong ones.
pub fn wrong_ones(
    all: &[(&str, String, Vec<&str>)],
    check: impl Fn(&str, &str, &[&str]) -> Option<String> + Sync,
) -> String {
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

pub fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Every program in `file` has to print its lines.
pub fn must_run(file: &str, at_least: usize) {
    let all = programs(file);
    assert!(all.len() > at_least);
    let wrong = wrong_ones(&all, |name, code, want| {
        let out = Source::new(name, code).kraken(&["run"]);
        let printed = text(&out.stdout);
        (printed.lines().ne(want.iter().copied())).then(|| format!("printed {printed}{}", text(&out.stderr)))
    });
    assert!(wrong.is_empty(), "{wrong}");
}

/// `kraken check` has to refuse every program in `file` with this first error, and this help if there is one.
pub fn must_be_refused(file: &str, at_least: usize) {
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

/// Runs a program with the address checker, and gives what it prints and how many blocks of memory it still has when it ends.
/// The checker can't see everything in optimized code: clang leaves out what uses a freed block.
pub fn blocks_left(code: &str) -> (String, i64) {
    let source = Source::new("blocks", code);
    let made = source.kraken(&["emit-c"]);
    assert!(made.status.success(), "{}", text(&made.stderr));
    let at = |file: &str| source.0.join(file);
    fs::write(at("main.c"), &made.stdout).expect("the C code");
    fs::write(at("count.h"), COUNT_BLOCKS).expect("the counter");
    let mut clang = Command::new("clang");
    clang.args([
        "-std=c11",
        "-fwrapv",
        "-w",
        "-O0",
        "-g",
        "-fexceptions",
        "-fsanitize=address,undefined",
        "-fno-sanitize-recover=all",
    ]);
    clang.args(["-DKR_PLAIN_MALLOC", "-include"]).arg(at("count.h")).arg(at("main.c"));
    let built = clang.arg("-o").arg(at("main")).args(["-lm", "-pthread"]).output_in_time().expect("clang");
    assert!(built.status.success(), "{}", text(&built.stderr));
    let ran = Command::new(at("main")).env("ASAN_OPTIONS", "detect_leaks=0").output_in_time().expect("the program");
    let said = text(&ran.stderr);
    let blocks = said.lines().last().and_then(|line| line.parse().ok());
    (text(&ran.stdout), blocks.unwrap_or_else(|| panic!("no number of blocks:\n{said}")))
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

/// Some lines have the long form in a comment `//~` below. The program with those lines has to give the same C code.
pub fn must_be_the_same(file: &str, at_least: usize) {
    let all: Vec<_> = programs(file).into_iter().filter(|(_, code, _)| code.contains("//~ ")).collect();
    assert!(all.len() > at_least);
    let wrong = wrong_ones(&all, |name, code, _| {
        let [short, long] = [code, &written_out(code)].map(|code| {
            let made = Source::new(name, code).kraken(&["emit-c"]);
            assert!(made.status.success(), "{name}: {}", text(&made.stderr));
            without_columns(&text(&made.stdout))
        });
        let lines = short.lines().zip(long.lines());
        let first = lines.clone().find(|(short, long)| short != long);
        (short != long).then(|| format!("not the same C code: {first:?}"))
    });
    assert!(wrong.is_empty(), "{wrong}");
}

/// The program with the lines from the comments.
fn written_out(code: &str) -> String {
    let mut lines: Vec<String> = code.lines().map(str::to_string).collect();
    for at in 1..lines.len() {
        if let Some(line) = lines[at].trim_start().strip_prefix("//~ ") {
            lines[at - 1] = line.to_string();
        }
    }
    lines.join("\n")
}

/// The same C code, where a place in the program such as `main.kr:4:12` has only its line: the long form moves what comes after it.
/// The message of an `assert` has the condition as it is written, so that is left out.
fn without_columns(code: &str) -> String {
    let without_condition = |line: &str| {
        let (before, rest) = line.split_once("\"assertion failed: ")?;
        Some(format!("{before}\"assertion failed\", {}", rest.rsplit_once("\", ")?.1))
    };
    // The list of all places has them as `{"main.kr", 4, 12},`.
    let place = |line: &str| Some(format!("line {}", line.trim_start().strip_prefix("{\"main.kr\", ")?.split_once(", ")?.0));
    let code: Vec<_> = code.lines().map(|line| place(line).or_else(|| without_condition(line)).unwrap_or_else(|| line.to_string())).collect();
    let code = code.join("\n");
    let mut parts = code.split("main.kr:");
    let mut out = parts.next().unwrap_or_default().to_string();
    for part in parts {
        let line = part.len() - part.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let rest = part[line..].strip_prefix(':').unwrap_or(&part[line..]);
        out += &format!("main.kr:{}{}", &part[..line], rest.trim_start_matches(|c: char| c.is_ascii_digit()));
    }
    out
}
