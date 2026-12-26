//! A crash in a task closes everything that the task owns, and ends only that task.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

/// What every program here starts with. A `Note` says when it closes.
const START: &str = r#"import "std/os"
import "std/sync"

struct Note {
    name: str,

    pub auto fn close(self) {
        print("closed", self.name)
    }
}

struct Pair {
    left: Note,
    right: Note,
}

struct Box3 {
    pair: Pair,
    last: Note,
}

enum Thing {
    One(Note)
    Two(Note, Note)
    Empty
}

struct Tree {
    name: str,
    below: [Tree],

    pub fn equals(&self, other: &Tree) -> bool {
        return self.name == other.name && self.below == other.below
    }
}

fn note(name: &str) -> Note {
    return Note(name: str(name))
}

fn item(n: usize) -> int {
    let list = [1, 2, 3]
    return list[n]
}

fn late(n: usize) -> Note {
    return note(f"late {item(n)}")
}

fn eat(n: Note) {
    print("ate", n.name)
}

"#;

struct Crash {
    name: &'static str,
    /// The body of a function that gets `n: usize`, which is 9.
    body: &'static str,
    /// What closes, in this order.
    closed: &'static [&'static str],
}

const CRASHES: &[Crash] = &[
    Crash {
        name: "last_one_first",
        body: r#"let a = note("a")
    let b = note("b")
    print(item(n))
    let c = note("c")"#,
        closed: &["b", "a"],
    },
    Crash {
        name: "moved_away",
        body: r#"let a = note("a")
    let b = note("b")
    let keep = [a]
    print(item(n), keep.len())"#,
        closed: &["a", "b"],
    },
    Crash {
        name: "given_to_a_function",
        body: r#"let a = note("a")
    eat(a)
    print(item(n))"#,
        closed: &["a"],
    },
    Crash {
        name: "a_part_moved_away",
        body: r#"let all = Box3(pair: Pair(left: note("left"), right: note("right")), last: note("last"))
    let left = all.pair.left
    print(item(n))"#,
        closed: &["left", "right", "last"],
    },
    Crash {
        name: "field_after_field",
        body: r#"let p = Pair(left: note("left"), right: late(n))"#,
        closed: &["left"],
    },
    Crash {
        name: "item_after_item",
        body: r#"let list = [note("first"), note("second"), late(n)]"#,
        closed: &["second", "first"],
    },
    Crash {
        name: "argument_after_argument",
        body: r#"let t = Thing.Two(note("first"), late(n))"#,
        closed: &["first"],
    },
    Crash {
        name: "store_at_a_wrong_index",
        body: r#"let mut notes = [note("old")]
    notes[n] = note("new")"#,
        closed: &["new", "old"],
    },
    Crash {
        name: "insert_at_a_wrong_index",
        body: r#"let mut notes = [note("old")]
    notes.insert(n, note("new"))"#,
        closed: &["new", "old"],
    },
    Crash {
        name: "push_to_a_wrong_list",
        body: r#"let mut lists = [[note("old")]]
    lists[n].push(note("new"))"#,
        closed: &["new", "old"],
    },
    Crash {
        name: "set_in_a_wrong_map",
        body: r#"let mut maps = [[1: note("old")]]
    maps[n][2] = note("new")"#,
        closed: &["new", "old"],
    },
    Crash {
        name: "new_value_for_a_variable",
        body: r#"let mut a = note("old")
    a = late(n)"#,
        closed: &["old"],
    },
    Crash {
        name: "in_a_choice",
        body: r#"let t = Thing.Two(note("one"), note("two"))
    when t {
        One(a) { print(a.name) }
        Two(a, _) { print(a.name, item(n)) }
        Empty {}
    }"#,
        closed: &["two", "one"],
    },
    Crash {
        name: "in_a_loop",
        body: r#"for i in 0..n {
        let x = note(f"round {i}")
        if i == 1 {
            continue
        }
        print(item(i + 1))
    }"#,
        closed: &["round 0", "round 1", "round 2"],
    },
    Crash {
        name: "in_deep_calls",
        body: r#"let a = note(f"level {n}")
    if n > 6 {
        in_deep_calls(n - 1)
    }
    print(item(n))"#,
        closed: &["level 6", "level 7", "level 8", "level 9"],
    },
    Crash {
        name: "in_an_optional",
        body: r#"let x: Note? = if n > 2 { note("maybe") } else { none }
    print(item(n))
    let y = x else { return }
    print(y.name)"#,
        closed: &["maybe"],
    },
    Crash {
        name: "in_the_else_of_an_optional",
        body: r#"let a = note("a")
    let x: Note? = none
    let y = x else {
        print(item(n))
        return
    }
    print(y.name)"#,
        closed: &["a"],
    },
    Crash {
        name: "in_an_early_close",
        body: r#"let c = Careful(note: note("inner"), n: n)
    let a = note("a")
    c.close()"#,
        closed: &["inner", "a"],
    },
    Crash {
        name: "in_equals",
        body: r#"let a = note("a")
    let x = Strict(n: 1)
    print([x, Strict(n: n)] == [Strict(n: 1), Strict(n: 2)])"#,
        closed: &["a"],
    },
    Crash {
        name: "in_a_function_value",
        body: r#"let a = note("a")
    let make: fn(usize) -> Note = late
    print(make(n).name)"#,
        closed: &["a"],
    },
    Crash {
        name: "after_an_assert",
        body: r#"let a = note("a")
    assert(n == 1, f"{a.name} is not one")"#,
        closed: &["a"],
    },
];

/// More types that only one of the tests needs.
const TYPES: &str = r#"struct Careful {
    note: Note,
    n: usize,

    pub auto fn close(self) {
        print(item(self.n))
    }
}

struct Strict {
    n: usize,

    pub fn equals(&self, other: &Strict) -> bool {
        return item(self.n) == item(other.n)
    }
}

"#;

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!("kraken_task_crash_{name}_{}_{count}", std::process::id()));
        fs::create_dir_all(&dir).expect("a new folder");
        Self(dir)
    }

    /// Builds `src` and runs it. Gives the exit code, if it wasn't stopped, and what it wrote.
    fn run(&self, src: &str, mode: &str) -> (Option<i32>, String, String) {
        fs::write(self.0.join("main.kr"), src).expect("a new file");
        let kraken = Command::new(env!("CARGO_BIN_EXE_kraken"))
            .args(["build", mode, "main.kr", "-o", "program"])
            .current_dir(&self.0)
            .env("XDG_CACHE_HOME", self.0.join("cache"))
            .output()
            .expect("kraken runs");
        assert!(kraken.status.success(), "{mode}: {}", String::from_utf8_lossy(&kraken.stderr));
        let out = Command::new(self.0.join("program")).output().expect("the program runs");
        let text = |bytes| String::from_utf8(bytes).expect("UTF-8");
        (out.status.code(), text(out.stdout), text(out.stderr))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Runs each crash in a task of its own, one after the other.
fn check_all(mode: &str, start: &str, more_functions: usize) {
    let mut src = format!("{START}{TYPES}");
    for crash in CRASHES {
        src += &format!("fn {}(n: usize) {{\n    {}\n}}\n\n", crash.name, crash.body);
    }
    for i in 0..more_functions {
        src += &format!("fn more_{i}(n: int) -> int {{ return n * {i} + 1 }}\n\n");
    }
    src += "fn main() {\n";
    for i in 0..more_functions {
        src += &format!("    if os.args().len() == {} {{ print(more_{i}(2)) }}\n", i + 2);
    }
    for crash in CRASHES {
        src += &format!("    {start}({}, 9)\n    assert(sync.wait_all(60000))\n    print(\"--\")\n", crash.name);
    }
    src += "}\n";
    let (code, out, err) = TempDir::new("all").run(&src, mode);
    assert_eq!(code, Some(1), "{mode}\n{out}{err}");
    assert_eq!(err.matches("kraken panic: ").count(), CRASHES.len(), "{mode}\n{err}");
    let parts: Vec<&str> = out.split_terminator("--\n").collect();
    assert_eq!(parts.len(), CRASHES.len(), "{mode}\n{out}");
    let mut wrong = String::new();
    for (crash, part) in CRASHES.iter().zip(parts) {
        let closed: Vec<&str> = part.lines().filter_map(|line| line.strip_prefix("closed ")).collect();
        if closed != crash.closed {
            wrong += &format!("{}: closed {closed:?}, not {:?}\n", crash.name, crash.closed);
        }
    }
    assert!(wrong.is_empty(), "{mode}, {start}, {more_functions} more functions:\n{wrong}");
}

#[test]
fn a_crash_closes_what_the_task_owns_in_debug() {
    check_all("--debug", "sync.spawn1", 0);
}

#[test]
fn a_crash_closes_what_the_task_owns_in_release() {
    check_all("--release", "sync.spawn1", 0);
}

/// A program with this many functions is compiled in several pieces.
#[test]
fn a_crash_closes_what_the_task_owns_in_a_large_program() {
    check_all("--debug", "sync.spawn1", 60);
    check_all("--release", "sync.spawn1", 60);
}

#[test]
fn a_crash_closes_what_a_thread_owns() {
    check_all("--release", "sync.spawn_os1", 0);
}

/// Runs a program that is stopped by its crash, and gives what it printed.
fn stopped(main: &str) -> String {
    let dir = TempDir::new("stopped");
    let mut printed = String::new();
    for mode in ["--debug", "--release"] {
        let (code, out, err) = dir.run(&format!("{START}{main}"), mode);
        assert_eq!(code, None, "{mode}\n{out}{err}");
        assert_eq!(err.matches("kraken panic: ").count(), 1, "{mode}\n{err}");
        assert!(printed.is_empty() || printed == out, "{mode}\n{printed}{out}");
        printed = out;
    }
    printed
}

#[test]
fn a_crash_in_main_ends_the_program() {
    let out = stopped(
        r#"fn main() {
    sync.spawn1(eat, note("a"))
    assert(sync.wait_all(60000))
    let b = note("b")
    print(item(9))
}
"#,
    );
    assert_eq!(out, "ate a\nclosed a\n");
}

/// The value in the `Mutex` can be half changed.
#[test]
fn a_crash_while_a_mutex_is_locked_ends_the_program() {
    let out = stopped(
        r#"fn change(list: &mut [int]) -> int {
    list.push(1)
    return item(9)
}

fn work(m: sync.Mutex[[int]]) {
    let a = note("a")
    print(m.with_lock(change))
}

fn main() {
    let m = sync.Mutex.new([0])
    sync.spawn1(work, m)
    sync.wait_all(60000)
    print("went on")
}
"#,
    );
    assert_eq!(out, "");
}

/// The list is half closed then, and closing it again would close some notes twice.
#[test]
fn a_crash_in_a_close_that_runs_by_itself_ends_the_program() {
    let out = stopped(
        r#"struct Bad {
    n: usize,

    auto fn close(self) {
        print("closing", self.n)
        print(item(self.n))
    }
}

fn work() {
    let a = note("a")
    let list = [Bad(n: 1), Bad(n: 9), Bad(n: 2)]
}

fn main() {
    sync.spawn(work)
    sync.wait_all(60000)
    print("went on")
}
"#,
    );
    assert_eq!(out, "closing 1\n2\nclosing 9\n");
}

/// Without `spawn`, nothing in the C code is there for crashes.
#[test]
fn a_program_without_tasks_has_no_code_for_it() {
    let dir = TempDir::new("plain");
    let src = format!("{START}fn main() {{\n    let a = note(\"a\")\n    print(item(1))\n}}\n");
    for (src, has) in [(src.clone(), false), (src.replace("print(item(1))", "sync.spawn1(eat, a)"), true)] {
        fs::write(dir.0.join("main.kr"), src).expect("a new file");
        let out = Command::new(env!("CARGO_BIN_EXE_kraken"))
            .args(["emit-c", "main.kr"])
            .current_dir(&dir.0)
            .output()
            .expect("kraken runs");
        let c = String::from_utf8(out.stdout).expect("UTF-8");
        assert_eq!(c.contains("cleanup(kr_guard_"), has);
        assert_eq!(c.contains("#define KR_CLEANS_UP 1\n"), has);
    }
}
