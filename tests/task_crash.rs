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

fn renamed(n: usize) -> Note {
    let mut x = note("old name")
    x.name = "new name"
    print(item(n))
    return x
}

fn longer(old: &Note) -> Note {
    return note(f"{old.name}{old.name}")
}

fn keeps(x: Note, n: usize) {
    print(item(n), x.name)
}

fn passes_on(x: Note, n: usize) {
    keeps(x, n)
}

fn changes(x: Note, n: usize) {
    let mut own = x
    own.name = "changed"
    print(item(n), own.name)
}

fn takes_a_part(pair: Pair, n: usize) {
    let left = pair.left
    print(item(n), left.name, pair.right.name)
}

fn first_of(a: Note, b: Note, n: usize) -> Note {
    eat(b)
    print(item(n))
    return a
}

fn maybe(name: &str) -> Pair? {
    if name == "no" { return none }
    return two(name)
}

enum Held {
    One(Note)
    Two(Note, Pair)
    Nothing
}

fn held(n: int) -> Held {
    if n == 0 { return Held.One(note("one")) }
    if n == 1 { return Held.Two(note("first"), two("second")) }
    return Held.Nothing
}

fn two(name: &str) -> Pair {
    return Pair(left: note(f"{name} left"), right: note(f"{name} right"))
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
        name: "borrowed_and_moved_in_a_round",
        body: r#"let mut kept = [note("start")]
    for i in 0..3 {
        let x = note(f"round {i}")
        let seen = &x
        print(seen.name)
        kept.push(x)
        if i == 1 {
            print(item(n))
        }
    }"#,
        closed: &["start", "round 0", "round 1"],
    },
    Crash {
        name: "changed_before_it_is_given_back",
        body: r#"let a = renamed(n)
    print(a.name)"#,
        closed: &["new name"],
    },
    Crash {
        name: "one_of_two_results",
        body: r#"let a = n > 5 ? note("yes") : note("no")
    let seen = &a
    print(item(n), seen.name)"#,
        closed: &["yes"],
    },
    Crash {
        name: "replaced_by_a_result_that_read_it",
        body: r#"let mut a = note("a")
    a = longer(&a)
    a = longer(&a)
    print(item(n), a.name)"#,
        closed: &["a", "aa", "aaaa"],
    },
    Crash {
        name: "a_part_of_a_result_moved_away",
        body: r#"for i in 0..2 {
        let p = two(f"{i}")
        let left = p.left
        print(p.right.name, item(n * (i as usize)))
    }"#,
        closed: &["0 left", "0 right", "1 left", "1 right"],
    },
    Crash {
        name: "moved_from_name_to_name",
        body: r#"let a = note("a")
    let b = a
    let c = b
    print(item(n), c.name)"#,
        closed: &["a"],
    },
    Crash {
        name: "taken_out_of_an_optional",
        body: r#"let before = note("before")
    let p = maybe("p") else { return }
    let after = note("after")
    print(item(n), p.left.name, before.name, after.name)"#,
        closed: &["after", "p left", "p right", "before"],
    },
    Crash {
        name: "taken_out_of_an_enum_in_a_round",
        body: r#"for i in 0..2 {
        when held(i) {
            One(a) { print(a.name) }
            Two(a, pair) {
                let left = pair.left
                print(item(n), a.name, left.name, pair.right.name)
            }
            Nothing {}
        }
    }"#,
        closed: &["one", "second left", "second right", "first"],
    },
    Crash {
        name: "put_back_into_the_same_enum",
        body: r#"let mut now = held(0)
    for i in 0..3 {
        when now {
            One(a) { now = Held.Two(a, two(f"{i}")) }
            Two(a, pair) {
                print(a.name, pair.left.name)
                now = Held.One(pair.right)
                if i == 1 { print(item(n)) }
            }
            Nothing { return }
        }
    }"#,
        closed: &["0 left", "one", "0 right"],
    },
    Crash {
        name: "moved_on_one_way_only",
        body: r#"let a = note("a")
    if n == 1 {
        let b = a
        print(b.name)
    } else {
        print(item(n), a.name)
    }"#,
        closed: &["a"],
    },
    Crash {
        name: "in_the_function_that_got_it",
        body: r#"let a = note("a")
    let b = note("b")
    passes_on(b, n)
    print(a.name)"#,
        closed: &["b", "a"],
    },
    Crash {
        name: "changed_by_the_function_that_got_it",
        body: r#"for i in 0..2 { changes(note(f"round {i}"), n * (i as usize)) }"#,
        closed: &["changed", "changed"],
    },
    Crash {
        name: "a_part_moved_by_the_function_that_got_it",
        body: r#"takes_a_part(two("a"), n)"#,
        closed: &["a left", "a right"],
    },
    Crash {
        name: "replaced_by_what_the_function_makes_of_it",
        body: r#"let mut a = note("a")
    for i in 0..3 {
        let b = note(f"b{i}")
        a = first_of(a, b, i == 1 ? n : 0)
    }
    print(a.name)"#,
        closed: &["b0", "b1", "a"],
    },
    Crash {
        name: "the_next_argument_crashes",
        body: r#"let a = note("a")
    let b = first_of(a, late(n), 0)
    print(b.name)"#,
        closed: &["a"],
    },
    Crash {
        name: "in_a_function_value_that_got_it",
        body: r#"let ways = [passes_on, changes]
    let limit = n
    let last = |x: Note| print(item(limit), x.name)
    ways[0](note("a"), 0)
    last(note("b"))"#,
        closed: &["a", "b"],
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

/// Whoever builds the C code without `kraken build` hears about the flag.
#[test]
fn the_c_code_of_a_program_with_tasks_needs_its_flag() {
    let dir = TempDir::new("flag");
    fs::write(dir.0.join("main.kr"), "import \"std/sync\"\nfn work() {}\nfn main() { sync.spawn(work) }\n").expect("a new file");
    let kraken = Command::new(env!("CARGO_BIN_EXE_kraken"))
        .args(["emit-c", "main.kr"])
        .current_dir(&dir.0)
        .output()
        .expect("kraken runs");
    assert!(kraken.status.success());
    fs::write(dir.0.join("main.c"), kraken.stdout).expect("a new file");
    let build = |flags: &[&str]| {
        let clang = Command::new("clang")
            .args(["-std=c11", "-fwrapv", "main.c", "-o", "program", "-lm"])
            .args(flags)
            .current_dir(&dir.0)
            .output()
            .expect("clang runs");
        (clang.status.success(), String::from_utf8_lossy(&clang.stderr).into_owned())
    };
    let (built, errors) = build(&[]);
    assert!(!built && errors.contains("this program needs the flag -fexceptions"), "{errors}");
    let (built, errors) = build(&["-fexceptions"]);
    assert!(built, "{errors}");
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!("kraken_task_crash_{name}_{}_{count}", std::process::id()));
        fs::create_dir_all(&dir).expect("a new folder");
        Self(dir)
    }

    fn c_code(&self, src: &str) -> String {
        fs::write(self.0.join("main.kr"), src).expect("a new file");
        let out = Command::new(env!("CARGO_BIN_EXE_kraken"))
            .args(["emit-c", "main.kr"])
            .current_dir(&self.0)
            .output()
            .expect("kraken runs");
        String::from_utf8(out.stdout).expect("UTF-8")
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
    check_with(mode, start, more_functions, "");
}

/// The same, and each function starts with `first`.
fn check_with(mode: &str, start: &str, more_functions: usize, first: &str) {
    let mut src = format!("{START}{TYPES}");
    for crash in CRASHES {
        src += &format!("fn {}(n: usize) {{\n{first}    {}\n}}\n\n", crash.name, crash.body);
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

/// With more than 32 values to close, the compiler keeps most of them in memory.
#[test]
fn a_crash_in_a_function_with_many_values_closes_them_all() {
    let values = |kind: &str, change: &str| -> String {
        let one = |i: usize| format!("    {kind} more_{i} = f\"{{n}}\"\n{}", change.replace('#', &i.to_string()));
        (0..40).map(one).collect()
    };
    check_with("--debug", "sync.spawn1", 0, &values("let", ""));
    check_with("--release", "sync.spawn1", 0, &values("let", ""));
    // These can change in place, and so only the first of them stay out of memory.
    check_with("--release", "sync.spawn1", 0, &values("let mut", "    more_#.push_str(\"!\")\n"));
}

/// Such a function gives a value back, loses a part of one, and has a loop with many values of its own.
#[test]
fn many_values_close_in_order_however_the_function_ends() {
    let many = |kind: &str| (0..40).map(|i| format!("let {kind}{i} = note(\"{kind}{i}\")\n")).collect::<String>();
    let src = format!(
        r#"{START}
fn many(which: int, given: Note) -> Note {{
    {}
    let pair = Pair(left: note("left"), right: note("right"))
    eat(pair.left)
    if which == 0 {{ return a3 }}
    if which == 1 {{ return given }}
    for i in 0..2 {{
        {}
        if which == 2 && i == 1 {{ print(item(9)) }}
    }}
    return late(which as usize)
}}

fn product(n: int) -> int {{
    {}
    return n * 9223372036854775807
}}

fn work(which: int) {{
    let got = many(which, note("given"))
    print("got", got.name)
}}

fn times(n: int) {{ print("got", product(n)) }}

fn main() {{
    for which in 0..4 {{
        sync.catch_panic(work, which)
        print("--")
    }}
    sync.catch_panic(times, 3)
}}
"#,
        many("a"),
        many("b"),
        many("c"),
    );
    let closed = |kind: &str| (0..40).rev().map(|i| format!("closed {kind}{i}\n")).collect::<String>();
    let start = "ate left\nclosed left\n";
    let end = format!("closed right\n{}", closed("a"));
    let wanted = |result: &str| {
        [
            format!("{start}{}closed given\ngot a3\nclosed a3\n", end.replace("closed a3\n", "")),
            format!("{start}{end}got given\nclosed given\n"),
            // The crash is in the second round.
            format!("{start}{0}{0}{end}closed given\n", closed("b")),
            format!("{start}{0}{0}{end}closed given\n", closed("b")),
            format!("{}{result}", closed("c")),
        ]
        .join("--\n")
    };
    for (mode, crashes, result) in [("--debug", 3, ""), ("--release", 2, "got 9223372036854775805\n")] {
        let (code, out, err) = TempDir::new("order").run(&src, mode);
        assert_eq!(code, Some(1), "{mode}\n{out}{err}");
        assert_eq!(err.matches("kraken panic: ").count(), crashes, "{mode}\n{err}");
        assert_eq!(out, wanted(result), "{mode}");
    }
}

/// In C, the locals of such a function are macros. So no part of an enum or a struct may have the same name as one.
#[test]
fn many_values_beside_enums_with_the_same_numbers() {
    let values: String = (0..40).map(|i| format!("let t{i} = f\"{{a}} {i}\"\n")).collect();
    let src = format!(
        r#"import "std/sync"

enum Shape {{ Round(str, int), Named(str), Pair(Shape, Shape), Many([str], str) }}

struct Row {{ v0: str, v1: Shape, v2: str, v3: int }}

fn kind(shape: &Shape) -> str {{
    when shape {{
        Shape.Round(name, size) {{ return f"{{name}} {{size}}" }}
        Shape.Named(name) {{ return f"{{name}}" }}
        Shape.Pair(a, b) {{ return f"({{kind(a)}}, {{kind(b)}})" }}
        Shape.Many(names, last) {{ return f"{{names.len()}} {{last}}" }}
    }}
}}

fn mix(a: str, b: Shape, c: str, d: Shape) -> Shape {{
    {values}
    let mut made = [Shape.Round(f"{{a}}!", 1), Shape.Named(f"{{c}}!"), Shape.Pair(b.copy(), d.copy()), Shape.Many([f"{{a}}", f"{{c}}"], str("end"))]
    let row = Row(v0: f"{{a}}", v1: d.copy(), v2: f"{{c}}", v3: 4)
    print(made[2] == Shape.Pair(b.copy(), d.copy()), row.v0, kind(&row.v1), row.v2, row.v3)
    for shape in &mut made {{
        when shape {{
            Shape.Round(name, size) {{ name.push_str("?")
                *size += 1 }}
            Shape.Named(name) {{ name.push_str("?") }}
            Shape.Pair(first, second) {{ *first = Shape.Named(f"{{t0}}") }}
            Shape.Many(names, last) {{ names.push(f"{{last}}") }}
        }}
    }}
    for shape in &made {{ print(kind(shape)) }}
    when b {{
        Shape.Round(name, size) {{ print("round", name, size) }}
        Shape.Named(name) {{ print("named", name) }}
        Shape.Pair(first, second) {{ return Shape.Pair(second, first) }}
        Shape.Many(names, last) {{ return Shape.Many(names, last) }}
    }}
    return d
}}

fn work(n: int) {{
    let shapes = [Shape.Round(str("r"), 7), Shape.Named(str("n")), Shape.Pair(Shape.Named(str("x")), Shape.Round(str("y"), 2)), Shape.Many([str("m")], str("z"))]
    print("->", kind(&mix(str("a"), shapes[n].copy(), str("c"), shapes[3 - n].copy())))
}}

fn main() {{
    for n in 0..4 {{ sync.catch_panic(work, n) }}
}}
"#
    );
    let wanted = "\
true a 1 z c 4
a!? 2
c!?
(a 0, 1 z)
3 end
round r 7
-> 1 z
true a (x, y 2) c 4
a!? 2
c!?
(a 0, (x, y 2))
3 end
named n
-> (x, y 2)
true a n c 4
a!? 2
c!?
(a 0, n)
3 end
-> (y 2, x)
true a r 7 c 4
a!? 2
c!?
(a 0, r 7)
3 end
-> 1 z
";
    for mode in ["--debug", "--release"] {
        let (code, out, err) = TempDir::new("enums").run(&src, mode);
        assert_eq!((code, out.as_str()), (Some(0), wanted), "{mode}\n{err}");
    }
}

/// After a crash, values close in the same order in a function with few and with many of them. In each function here a
/// list changes in place, and a value behind it still reads that list in its `close`, or shows in which order they close.
#[test]
fn what_a_close_reads_is_still_there_with_many_values() {
    let start = r#"import { Shared, catch_panic, shared } from "std/sync"

struct Note {
    name: str
    pub auto fn close(self) { print("closed", self.name) }
}

struct Last {
    of: &[str]
    pub auto fn close(self) { print("last", self.of) }
}

struct Text {
    of: &str
    pub auto fn close(self) { print("last", [self.of]) }
}

struct Quiet {
    n: int
    pub auto fn close(self) {}
}

enum Way { One(Last), Two(int, Last), No }

struct Pack[T] { n: int, what: T }

fn note(name: &str) -> Note { return Note(name: f"{name}") }

fn check(n: int) { assert(n != 0, "stop") }
"#;
    let reads = [
        ("itself", "let last = Last(of: &words)"),
        ("in_enum", "let last = Way.Two(1, Last(of: &words))"),
        ("in_optional", "let last: Last? = Last(of: &words)"),
        ("in_list", "let last = [Last(of: &words)]"),
        ("in_array", "let last: [Last; 1] = [Last(of: &words)]"),
        ("in_map", "let last = [1: Last(of: &words)]"),
        ("in_generic", "let last = Pack(n: 1, what: [Pack(n: 2, what: Way.One(Last(of: &words)))])"),
        ("in_text", "let mut text = str(\"first\"); text.push_str(&f\" word {n}\"); let last = Text(of: &text)"),
        (
            "between",
            "let quiet = Quiet(n: n); let mut more: [str] = []; more.push(f\"first word {n}\"); let last = Last(of: &more)",
        ),
        ("in_a_loop", "for _ in 0..1 { let last = Last(of: &words); check(n - 1); print(last.of) }"),
    ];
    // What the list holds closes something itself.
    let holds = [
        ("closures", "[fn(int) -> int]", "|x| x + inside.name.len() as int"),
        ("handles", "[Shared[Note]]", "shared(inside)"),
        ("notes", "[Note]", "inside"),
    ];
    let program = |many: usize| {
        let values: String = (0..many).map(|i| format!("    let a{i} = [{i}, n]\n")).collect();
        let used: String = (0..many).map(|i| format!("    print(a{i}.len())\n")).collect();
        let mut src = start.to_string();
        for (name, last) in reads {
            src += &format!(
                "fn {name}(n: int) {{\n{values}    let mut words: [str] = []\n    words.push(f\"first word {{n}}\")\n    \
                 {last}\n    check(n - 1)\n{used}}}\n"
            );
        }
        for (name, ty, item) in holds {
            src += &format!(
                "fn {name}(n: int) {{\n{values}    let first = note(\"first\")\n    let mut all: {ty} = []\n    \
                 let inside = note(\"inside\")\n    all.push({item})\n    let end = note(\"end\")\n    check(n - 1)\n{used}    \
                 print(all.len(), first.name, end.name)\n}}\n"
            );
        }
        let names = reads.iter().map(|(name, _)| name).chain(holds.iter().map(|(name, ..)| name));
        let calls: String = names.map(|name| format!("    print(\"{name}\", catch_panic(|| {name}(1)))\n")).collect();
        format!("{src}fn main() {{\n{calls}}}\n")
    };
    let read = reads.map(|(name, _)| format!("last [\"first word 1\"]\n{name} false\n")).concat();
    let held = holds.map(|(name, ..)| format!("closed end\nclosed inside\nclosed first\n{name} false\n")).concat();
    for mode in ["--debug", "--release"] {
        for many in [1, 24] {
            let (code, out, err) = TempDir::new("late").run(&program(many), mode);
            assert_eq!(code, Some(1), "{mode} {many}\n{out}{err}");
            assert_eq!(out, format!("{read}{held}"), "{mode} {many}");
        }
    }
}

/// Lists, tasks and `catch_panic` with closures in functions with many values, and closures with many values of their own.
/// Whatever crashes, what was made is closed once.
#[test]
fn many_values_beside_closures_close_once() {
    let many = |kind: &str| (0..20).map(|i| format!("let {kind}{i} = note(\"{kind}{i}\")\n")).collect::<String>();
    let functions = r#"import "std/sync"

struct Note {
    name: str,

    pub auto fn close(self) { print("closed", self.name) }
}

fn note(name: &str) -> Note {
    print("made", name)
    return Note(name: f"{name}")
}

/// Crashes if `bad` is this place.
fn step(bad: int, here: int) -> int { return [here][bad == here ? 1 : 0] }

fn each(from: int, to: int, f: &mut fn(int)) {
    let own = note("each")
    for i in from..to { f(i) }
    print(own.name)
}

fn lists(bad: int) -> int {
    MANY_A
    let mut words = [f"c{bad}", f"a{bad}", f"d{bad}", f"b{bad}"]
    let mut seen: [str] = []
    let mut last = note("before")
    step(bad, 1)
    words.sort_by(|a, b| {
        seen.push(f"{a}{b}")
        if seen.len() == 3 {
            last = note("changed")
            step(bad, 2)
        }
        return a < b
    })
    let made = words.map(|w| {
        let inner = note(f"in {w}")
        if w.starts_with("c") { step(bad, 3) }
        return note(f"{w}!{inner.name.len()}")
    })
    let long = made.filter(|m| step(bad, 4) == 4 && m.name.len() > 1)
    print(long.len(), made[0].name, words[0], last.name)
    return made.len() as int
}

fn caught(bad: int) -> int {
    MANY_A
    let given = note("given")
    print(sync.catch_panic(|| {
        MANY_B
        step(bad, 5)
        return f"{b0.name} {given.name}"
    }))
    return step(bad, 6)
}

fn task(bad: int) -> int {
    MANY_A
    let given = note("given")
    let first = sync.spawn(|| {
        MANY_B
        step(bad, 7)
        return given.name.len() as int + b1.name.len() as int
    })
    print(sync.catch_panic(|| first.wait()))
    return step(bad, 8)
}

fn rounds(bad: int, name: str) -> int {
    let mut sum = 0
    let mut names = [note("first")]
    for i in 9..12 {
        MANY_A
        each(i, i + 1, |x| {
            let inner = note(f"inner {a0.name}")
            sum += step(bad, x)
            names.push(note(f"{name} {x} {inner.name.len()}"))
        })
        if i == 10 { step(bad, 12) }
    }
    print(names.len())
    return sum
}

"#
    .replace("MANY_A", &many("a"))
    .replace("MANY_B", &many("b"));
    let main = r#"fn main() {
    for bad in 0..13 {
        print("--", bad, sync.catch_panic(lists, bad), sync.catch_panic(caught, bad), sync.catch_panic(task, bad))
        print(sync.catch_panic(|| rounds(bad, f"name")))
    }
"#;
    let more: String = (0..70).map(|i| format!("fn more_{i}(n: int) -> int {{ return [n, {i}][n] }}\n")).collect();
    let calls: String = (0..70).map(|i| format!("    print(more_{i}(1))\n")).collect();
    for (mode, src) in [
        ("--debug", format!("{functions}{main}}}\n")),
        ("--release", format!("{functions}{main}}}\n")),
        ("--release", format!("{functions}{more}{main}{calls}}}\n")),
    ] {
        let (_, out, err) = TempDir::new("closures").run(&src, mode);
        // One for each place from 1 to 12, and the task that crashes ends its `wait` too.
        assert_eq!(err.matches("kraken panic: ").count(), 13, "{mode}\n{out}{err}");
        assert_eq!(out.matches("\n-- ").count() + usize::from(out.starts_with("-- ")), 13, "{mode}\n{out}");
        let names = |start: &str| {
            let mut names: Vec<&str> = out.lines().filter_map(|line| line.strip_prefix(start)).collect();
            names.sort_unstable();
            names
        };
        assert!(names("made ").len() > 1000, "{mode}\n{out}");
        assert_eq!(names("made "), names("closed "), "{mode}");
        for place in [
            "called by closure 1 in lists at main.kr:",
            "called by closure 2 in lists at main.kr:",
            "called by closure 3 in lists at main.kr:",
            "called by closure 1 in caught at main.kr:",
            "called by task 1 in task at main.kr:",
            "called by closure 1 in rounds at main.kr:",
        ] {
            assert!(err.contains(place), "{mode}: {place}\n{err}");
        }
    }
}

/// Without this, the receiver waits forever for the next value of a task that has crashed.
#[test]
fn a_crash_in_a_loop_without_an_end_closes_the_sender() {
    let src = r#"import "std/os"
import "std/sync"

fn producer(sender: sync.Sender[int]) {
    let list = [1, 2]
    let mut i = 0
    while true {
        sender.send(list[i])
        i += 1
    }
}

fn give_up() {
    sync.sleep_ms(20000)
    os.exit(7)
}

fn main() {
    let channel = sync.channel[int](4)
    let receiver = channel.receiver
    sync.spawn1(producer, channel.sender)
    sync.spawn(give_up)
    while true {
        let n = receiver.recv() else { break }
        print("got", n)
    }
    print("end")
    os.exit(0)
}
"#;
    for mode in ["--debug", "--release"] {
        let (code, out, err) = TempDir::new("sender").run(src, mode);
        assert_eq!(
            (code, out.as_str()),
            (Some(0), "got 1\ngot 2\nend\n"),
            "{mode}\n{err}"
        );
    }
}

/// Functions that never return. `LOOP` is `while true`, or the same with a limit that is never reached. `step` crashes
/// when `i` is `bad`.
const ENDLESS: &[(&str, &str)] = &[
    (
        "values_before",
        r#"let a = note("before")
    LOOP { step(i, bad)
        i += 1 }"#,
    ),
    (
        "values_inside",
        r#"LOOP {
        let a = note(f"in {i}")
        let list = [note("x"), note("y")]
        step(i, bad)
        i += 1
    }"#,
    ),
    (
        "loop_in_a_loop",
        r#"LOOP {
        let a = note(f"outer {i}")
        LOOP {
            let b = note(f"inner {i}")
            step(i, bad)
            i += 1
        }
    }"#,
    ),
    (
        "both_branches",
        r#"if bad > 0 {
        let a = note("one branch")
        LOOP { step(i, bad)
            i += 1 }
    } else {
        let b = note("other branch")
        LOOP { step(i, 3)
            i += 1 }
    }"#,
    ),
    (
        "one_branch",
        r#"if bad == 2 {
        let a = note("only branch")
        LOOP { step(i, bad)
            i += 1 }
    }
    let after = note("after")"#,
    ),
    (
        "cases",
        r#"let thing = bad == 1 ? Thing.One(note("one")) : Thing.Two(note("two a"), note("two b"))
    when thing {
        Thing.One(a) { LOOP { step(i, bad)
            print(a.name)
            i += 1 } }
        Thing.Two(a, b) { LOOP { step(i, bad)
            print(b.name)
            i += 1 } }
        Thing.Empty { os.exit(4) }
    }"#,
    ),
    (
        "part_moved",
        r#"let pair = Pair(left: note("left"), right: note("right"))
    eat(pair.left)
    LOOP { step(i, bad)
        i += 1 }"#,
    ),
    (
        "part_moved_sometimes",
        r#"let pair = Pair(left: note("left"), right: note("right"))
    if bad == 2 { eat(pair.right) }
    LOOP { step(i, bad)
        i += 1 }"#,
    ),
    (
        "moved_sometimes",
        r#"let a = note("moved")
    let b = note("stays")
    if bad == 2 { eat(a) }
    LOOP { step(i, bad)
        i += 1 }"#,
    ),
    (
        "set_again",
        r#"let mut a = note("first")
    LOOP { a = note(f"new {i}")
        step(i, bad)
        i += 1 }"#,
    ),
    (
        "without_a_name",
        r#"LOOP { look(&note(f"passed on {i}"), step(i, bad))
        i += 1 }"#,
    ),
    (
        "after_an_error",
        r#"let a = refuse() else err {
        let c = note(f"{err.name} seen")
        LOOP { step(i, bad)
            i += 1 }
        return
    }"#,
    ),
    (
        "starts_again",
        r#"LOOP {
        let a = note(f"round {i}")
        i += 1
        if i == 1 { continue }
        step(i - 2, bad)
    }"#,
    ),
    (
        "over_a_list",
        r#"let list = [note("p"), note("q")]
    LOOP { for x in &list { step(i, bad)
            print(x.name) }
        i += 1 }"#,
    ),
    (
        "in_a_closure",
        r#"let out = note("outside")
    each(3, |x| {
        let a = note(f"closure {out.name}")
        let mut i = x
        LOOP { step(i, bad)
            i += 1 }
    })"#,
    ),
    (
        "in_a_task",
        r#"let own = note("own")
    let task = sync.spawn(|| {
        let a = note(f"task {own.name}")
        let mut i = 0
        LOOP { step(i, bad)
            i += 1 }
    })
    print(sync.catch_panic(|| task.wait()))"#,
    ),
    (
        "calls_one",
        r#"let a = note("around")
    values_before(bad)"#,
    ),
    (
        "calls_itself",
        r#"let a = note(f"level {bad}")
    step(bad, 5)
    calls_itself(bad + 1)"#,
    ),
    (
        "ends_the_program",
        r#"let a = note("before exit")
    step(bad, bad)
    os.exit(3)"#,
    ),
];

/// Such a function has no place where it closes its values. `before` are more values at its start.
fn check_endless(mode: &str, before: &str) {
    let run = |head: &str| {
        let mut src = START.replace(
            "    return Note(name: str(name))",
            "    print(\"made\", name)\n    return Note(name: str(name))",
        );
        src += r#"
fn step(i: int, bad: int) -> int { return [i][i == bad ? 1 : 0] }
fn look(n: &Note, x: int) { print("look", n.name, x) }
fn refuse() -> int fails Note { fail note("error") }
fn each(n: int, f: &mut fn(int)) { for i in 0..n { f(i) } }

"#;
        for (name, body) in ENDLESS {
            src += &format!(
                "fn {name}(bad: int) {{\n{before}    let mut i = 0\n    {}\n}}\n\n",
                body.replace("LOOP", head)
            );
        }
        src += "fn main() {\n    for bad in 0..3 {\n";
        for (name, _) in ENDLESS {
            src += &format!(
                "        print(\"-- {name}\", bad)\n        print(sync.catch_panic({name}, bad))\n"
            );
        }
        src += "    }\n}\n";
        TempDir::new("endless").run(&src, mode)
    };
    let (_, out, err) = run("while true");
    // Three more, because the crash of a task ends its `wait` too, and two less, because `one_branch` crashes only once.
    let crashes = 3 * ENDLESS.len() + 1;
    assert_eq!(
        err.matches("kraken panic: ").count(),
        crashes,
        "{mode}\n{out}{err}"
    );
    for part in out.split("-- ").skip(1) {
        let names = |start: &str| {
            let mut names: Vec<&str> = part
                .lines()
                .filter_map(|line| line.strip_prefix(start))
                .collect();
            names.sort_unstable();
            names
        };
        assert!(!names("made ").is_empty(), "{mode}: {part}");
        assert_eq!(names("made "), names("closed "), "{mode}: {part}");
    }
    // The order is the same as in a function that can end.
    let (_, with_limit, _) = run("while i < 1000000");
    assert_eq!(out, with_limit, "{mode}");
}

#[test]
fn a_crash_closes_the_values_of_a_function_that_never_returns() {
    check_endless("--debug", "");
    check_endless("--release", "");
}

/// So many values have one guard together.
#[test]
fn a_crash_closes_many_values_of_a_function_that_never_returns() {
    let many: String = (0..20)
        .map(|i| format!("    let m{i} = note(\"m{i}\")\n"))
        .collect();
    check_endless("--debug", &many);
    check_endless("--release", &many);
}

/// The compiler makes a function of its own out of such a loop.
#[test]
fn many_values_in_a_loop_close_in_each_round() {
    let values: String = (0..40).map(|i| format!("let b{i} = note(\"b{i}\")\n")).collect();
    let lengths: Vec<String> = (0..40).map(|i| format!("b{i}.name.len() as int")).collect();
    let src = format!(
        r#"{START}
fn make(n: int) -> [int] {{
    let mut xs: [int] = []
    for i in 0..n {{ xs.push(i) }}
    return xs
}}

fn go(n: int) {{
    let own = note("own")
    let xs = make(3)
    let ys = make(n)
    let mut sum = 0
    for i in 0..3 {{
        {values}
        sum += xs[i] * ys[i] + {}
    }}
    print("sum", sum, own.name)
}}

fn main() {{
    sync.catch_panic(go, 2)
    print("--")
    sync.catch_panic(go, 3)
}}
"#,
        lengths.join(" + ")
    );
    let round: String = (0..40).rev().map(|i| format!("closed b{i}\n")).collect();
    let rounds = round.repeat(3);
    for mode in ["--debug", "--release"] {
        let (code, out, err) = TempDir::new("loop").run(&src, mode);
        assert_eq!(code, Some(1), "{mode}\n{out}{err}");
        assert_eq!(out, format!("{rounds}closed own\n--\n{rounds}sum 335 own\nclosed own\n"), "{mode}");
    }
}

/// Each of these loops is a function of its own in C, and so is what is left of the function around them. All three have
/// many values, and a list that changes in place between them.
#[test]
fn many_values_in_two_loops_and_around_them() {
    let many = |kind: &str| -> String {
        let note = |i: usize| format!("let {kind}{i} = note(\"{kind}{i}\")\n");
        let list = format!("let mut {kind}s: [int] = []\n{kind}s.push(n)\n");
        (0..10).map(note).chain([list]).chain((10..20).map(note)).collect()
    };
    let lengths = |kind: &str| -> String { (0..20).map(|i| format!("{kind}{i}.name.len() as int + ")).collect() };
    let src = format!(
        r#"{START}
fn check(n: int) {{ assert(n != 2, "two") }}

fn go(n: int, m: int) {{
    let mut xs: [int] = []
    for i in 0..3 {{ xs.push(i) }}
    {}
    let mut sum = 0
    for x in xs {{
        {}
        check(x + n)
        sum += x + {} bs.len() as int
    }}
    for x in xs {{
        {}
        check(x + m)
        sum += x + {} cs.len() as int
    }}
    print("sum", sum + {} aas.len() as int)
}}

fn main() {{
    print(sync.catch_panic(|| go(0, 3)))
    print(sync.catch_panic(|| go(3, 0)))
    print(sync.catch_panic(|| go(3, 3)))
}}
"#,
        many("aa"),
        many("b"),
        lengths("b"),
        many("c"),
        lengths("c"),
        lengths("aa"),
    );
    let closed = |kind: &str| -> String { (0..20).rev().map(|i| format!("closed {kind}{i}\n")).collect() };
    let (a, b, c) = (closed("aa"), closed("b").repeat(3), closed("c").repeat(3));
    // 10 names with one digit and 10 with two: 50 letters in a round of a loop, and 70 around them.
    let sum = 6 * (50 + 1) + 2 * 3 + 70 + 1;
    let dir = TempDir::new("loops");
    assert_eq!(dir.c_code(&src).matches(" kr_own;").count(), 3);
    for mode in ["--debug", "--release"] {
        let (code, out, err) = dir.run(&src, mode);
        assert_eq!(code, Some(1), "{mode}\n{out}{err}");
        assert_eq!(out, format!("{b}{a}false\n{b}{c}{a}false\n{b}{c}sum {sum}\n{a}true\n"), "{mode}");
    }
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

/// `catch_panic` gives `none` after a crash, in `main` and in a task, and the program goes on.
#[test]
fn a_caught_crash_ends_only_the_function() {
    let main = r#"struct App {
    limits: [int],
    visits: sync.Mutex[int],
    news: sync.Channel[int],
}

struct Request {
    path: str,
    at: usize,
    tag: Note,
}

struct Site[A] {
    app: A,
    answer: fn(&A, &mut Request) -> str,
}

struct Turn[A] {
    site: &Site[A],
    request: Request,
}

struct Answered {
    text: str,
    at: usize,
}

struct At {
    list: &[int],
    n: usize,
}

fn add(n: &mut int) -> int {
    *n = *n + 1
    return *n
}

fn at(a: At) -> int { return a.list[a.n] }

fn page(app: &App, request: &mut Request) -> str {
    let here = note(f"page {request.at}")
    let visits = app.visits.with_lock(add)
    sync.sleep_ms(2)
    if request.path == "/news" {
        app.news.receiver.recv_timeout(2) else err { return f"{err}" }
        return str("news")
    }
    if request.path == "/inner" {
        return f"{sync.catch_panic(at, At(list: &app.limits, n: 99)) else -1} inside"
    }
    request.at += 1
    return f"{app.limits[request.at]}, visit {visits}"
}

fn answer_one[A](turn: Turn[A]) -> Answered {
    let mut request = turn.request
    let text = (turn.site.answer)(&turn.site.app, &mut request)
    return Answered(text: text, at: request.at)
}

fn ask[A](site: &Site[A], path: &str, at: usize) -> str {
    let request = Request(path: str(path), at: at, tag: note(f"tag {at}"))
    let done = sync.catch_panic(answer_one[A], Turn(site: site, request: request)) else { return f"{path} {at}: 500" }
    return f"{path} {at}: {done.text}, {done.at}"
}

fn visitor(site: sync.Shared[Site[App]], out: sync.Sender[str], n: usize) {
    let here = note(f"visitor {n}")
    let _ = out.send(ask(site.get(), "/task", n))
}

fn half(n: int) -> int? {
    if n == 0 { return none }
    return 100 / (n - 1)
}

fn pick(list: &[int]) -> &int { return &list[2] }

fn name(n: int) -> str { return f"name {10 / n}" }

fn keep(n: Note) -> Note { return n }

fn show(n: usize) { print("item", [5, 6][n]) }

fn drop_all[T](items: [T]) {
    let n = items.len()
    print("last of", n, 10 / n)
}

fn main() {
    let app = App(limits: [10, 20, 30], visits: sync.mutex(0), news: sync.channel[int](1))
    let site = Site(app: app, answer: page)
    print(ask(&site, "/", 1))
    print(ask(&site, "/", 7))
    print(ask(&site, "/news", 0))
    print(ask(&site, "/inner", 0))
    print(sync.catch_panic(half, 0) == none, sync.catch_panic(half, 1) == none, sync.catch_panic(half, 3) == none)
    print(sync.catch_panic(name, 0) else str("no name"), sync.catch_panic(name, 5) else str("no name"))
    let three = [1, 2, 3]
    let two = [1, 2]
    let first = 0
    print(sync.catch_panic(pick, &three) else &first, sync.catch_panic(pick, &two) else &first)
    let kept = sync.catch_panic(keep, note("kept")) else { return }
    print(sync.catch_panic(show, 1), sync.catch_panic(show, 2))
    if !sync.catch_panic(drop_all[int], []) { print("nothing to drop") }
    if sync.catch_panic(drop_all, [note("dropped")]) { print("all dropped") }
    let shared = sync.shared(site)
    let out = sync.channel[str](1)
    for i in 0usize..4 {
        sync.spawn3(visitor, shared.share(), out.sender.share(), i)
        // The task closes the rest after it sends.
        assert(sync.wait_all(60000))
        print(out.receiver.recv() else str("closed"))
    }
}
"#;
    let more: String = (0..60).map(|i| format!("fn more_{i}(n: int) -> int {{ return n * {i} + 1 }}\n")).collect();
    let use_more: String = (0..60).map(|i| format!("    if os.args().len() == {} {{ print(more_{i}(2)) }}\n", i + 2)).collect();
    let large = format!("{more}{}", main.replace("fn main() {\n", &format!("fn main() {{\n{use_more}")));
    for (mode, main) in [("--debug", main), ("--release", main), ("--release", &large)] {
        let (code, out, err) = TempDir::new("caught").run(&format!("{START}{main}"), mode);
        assert_eq!(code, Some(1), "{mode}\n{out}{err}");
        assert_eq!(err.matches("kraken panic: ").count(), 9, "{mode}\n{err}");
        assert_eq!(
            out,
            "\
closed page 1
closed tag 1
/ 1: 30, visit 1, 2
closed page 7
closed tag 7
/ 7: 500
closed page 0
closed tag 0
/news 0: TimedOut, 0
closed page 0
closed tag 0
/inner 0: -1 inside, 0
false true false
no name name 2
3 0
item 6
true false
nothing to drop
last of 1 10
closed dropped
all dropped
closed page 0
closed tag 0
closed visitor 0
/task 0: 20, visit 5, 1
closed page 1
closed tag 1
closed visitor 1
/task 1: 30, visit 6, 2
closed page 2
closed tag 2
closed visitor 2
/task 2: 500
closed page 3
closed tag 3
closed visitor 3
/task 3: 500
closed kept
",
            "{mode}\n{err}"
        );
    }
}

/// With only one use, clang can put more of the code for it together.
#[test]
fn a_crash_closes_everything_in_a_program_with_one_catch() {
    let main = r#"fn work(n: usize) {
    let here = note("work")
    print(100 / n)
}

fn main() {
    print(sync.catch_panic(work, os.args().len() - 1))
}
"#;
    for mode in ["--debug", "--release"] {
        let (code, out, err) = TempDir::new("one_catch").run(&format!("{START}{main}"), mode);
        assert_eq!((code, out.as_str()), (Some(1), "closed work\nfalse\n"), "{mode}\n{err}");
    }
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

/// A loop that writes to a list is faster if the list isn't in the struct for many values. Beside values with a `close`, it
/// has to close behind the ones that came after it and before the others, as it does without a crash.
#[test]
fn a_list_beside_a_close_has_a_guard_of_its_own() {
    let dir = TempDir::new("beside");
    let values: String = (0..24).map(|i| format!("    let a{i} = [{i}, n]\n")).collect();
    let used: String = (0..24).map(|i| format!("    print(a{i}.len())\n")).collect();
    let (own, list) = ("    let own = note(\"own\")\n", "    let mut all: [int] = []\n    for i in 0..n { all.push(i) }\n");
    let last = "    let last = note(\"last\")\n    print(last.name)\n";
    // In C, what is declared first closes last.
    let list_and_struct = [
        (format!("{list}{own}"), "LS"),
        (format!("{own}{list}"), "SL"),
        (format!("{own}{list}{last}"), "SLS"),
    ];
    for (body, order) in list_and_struct {
        let main = "fn main() { print(sync.catch_panic(|| work(1))) }\n";
        let src = format!("{START}fn work(n: int) {{\n{values}{body}{used}    print(own.name, all.len())\n}}\n{main}");
        let c = dir.c_code(&src);
        let work = c.split("\n}\n").find(|function| function.contains(" kr_own;")).expect("the guard for many values");
        let guards = work.lines().filter(|line| line.contains("__attribute__((cleanup("));
        let found: String = guards.map(|line| if line.contains("KrGuard_L_i64 g") { 'L' } else { 'S' }).collect();
        assert_eq!(found, order, "{body}");
    }
}

/// Without `spawn`, nothing in the C code is there for crashes.
#[test]
fn a_program_without_tasks_has_no_code_for_it() {
    let dir = TempDir::new("plain");
    let src = format!("{START}fn main() {{\n    let a = note(\"a\")\n    print(item(1))\n}}\n");
    for (src, has) in [(src.clone(), false), (src.replace("print(item(1))", "sync.spawn1(eat, a)"), true)] {
        let c = dir.c_code(&src);
        assert_eq!(c.contains("cleanup(kr_guard_"), has);
        assert_eq!(c.contains("#define KR_CLEANS_UP 1\n"), has);
    }
}
