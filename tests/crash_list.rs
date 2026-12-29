//! After the place of a crash, the message lists the functions that led to it, each with the place of its call.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

const MODES: [&str; 2] = ["--debug", "--release"];

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!("kraken_crash_list_{}_{count}", std::process::id()));
        fs::create_dir_all(&dir).expect("a folder");
        Self(dir)
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().expect("a parent")).expect("a folder");
        fs::write(path, text).expect("a file");
    }

    fn kraken(&self, cache: &Path, args: &[&str]) -> (String, String) {
        let mut command = Command::new(env!("CARGO_BIN_EXE_kraken"));
        let out = command.args(args).current_dir(&self.0).env("XDG_CACHE_HOME", cache).output().expect("kraken runs");
        let text = |bytes| String::from_utf8(bytes).expect("UTF-8");
        (text(out.stdout), text(out.stderr))
    }

    /// What the program writes to the error output.
    fn run(&self, mode: &str, file: &str) -> String {
        self.kraken(&self.0.join("cache"), &["run", mode, file]).1
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Runs the program in both modes, and compares the error output. Each `@name@` in it is the place of the same mark in
/// the program, without the mark.
fn check(program: &str, wanted: &str) {
    let folder = Folder::new();
    let (program, wanted) = with_places(program, wanted);
    folder.write("main.kr", &program);
    for mode in MODES {
        assert_eq!(folder.run(mode, "main.kr"), wanted, "{mode}");
    }
}

fn with_places(program: &str, wanted: &str) -> (String, String) {
    let (mut program, mut wanted) = (program.to_string(), wanted.to_string());
    while let Some(start) = program.find('@') {
        let len = program[start + 1..].find('@').expect("the end of a mark") + 2;
        let mark = program[start..start + len].to_string();
        let line = program[..start].matches('\n').count() + 1;
        let column = start - program[..start].rfind('\n').map_or(0, |end| end + 1) + 1;
        program.replace_range(start..start + len, "");
        assert!(wanted.contains(&mark), "{mark}");
        wanted = wanted.replace(&mark, &format!("main.kr:{line}:{column}"));
    }
    (program, wanted)
}

#[test]
fn the_list_goes_back_to_where_the_thread_began() {
    let program = r#"import "std/sync"

struct Point { x: int, name: str }

fn third(xs: &[int], i: int) -> int {
    let twice = i * 2
    return xs[@index@twice]
}

fn second(xs: &[int], p: &Point) -> int {
    let y = p.x + 1
    return @third@third(xs, y) + 1
}

fn first(n: int) -> int {
    let xs = [1, 2, 3]
    let p = Point(x: n, name: str("corner"))
    return @second@second(&xs, &p) * 2
}

fn job(n: int) { print(@job@first(n)) }

fn main() {
    print(@catch@sync.catch_panic(first, 5).is_some())
    sync.spawn1(job, 7)
    print(sync.wait_all(10000))
    print(@main@first(9))
}
"#;
    let wanted = "kraken panic: list index out of bounds: index 12, len 3
  --> @index@
     in third
     called by second at @third@
     called by first at @second@
     called by main at @catch@
kraken panic: list index out of bounds: index 16, len 3
  --> @index@
     in third
     called by second at @third@
     called by first at @second@
     called by job at @job@
kraken panic: list index out of bounds: index 20, len 3
  --> @index@
     in third
     called by second at @third@
     called by first at @second@
     called by main at @main@
";
    check(program, wanted);
}

#[test]
fn every_kind_of_function_has_the_name_from_the_program() {
    let program = r#"import "std/sync"

trait Area { fn area(&self) -> int }
struct Box { sides: [int] }
impl Area for Box { fn area(&self) -> int { return self.sides[0] * self.sides[@area@1] } }

struct Stack[T] {
    items: [T],
    pub fn top(&self) -> &T { return &self.items[@top@self.items.len() / 2 + 3] }
}

struct Note {
    items: [int],
    pub auto fn close(self) { print(self.items[@close@7]) }
}

fn all[T: Area](xs: &[T]) -> int {
    let mut sum = 0
    for x in xs { sum += x.@sum@area() }
    return sum
}

fn boxes(n: int) -> int { return @boxes@all(&[Box(sides: [n, 2]), Box(sides: [n])]) }
fn stack(n: int) -> int { return *Stack[int](items: [n]).@stack@top() }
fn chosen(n: int) -> fn(int) -> int {
    if n > 100 { return boxes }
    return stack
}
fn by_value(n: int) -> int { return @value@chosen(n)(n) + 1 }
fn note(n: int) -> int {
    let a = Note(items: [n])
    return a.items[0] + 1
}

fn main() {
    print(@one@sync.catch_panic(boxes, 1).is_some())
    print(@two@sync.catch_panic(by_value, 1).is_some())
    print(@three@sync.catch_panic(note, 1).is_some())
}
"#;
    let wanted = "kraken panic: list index out of bounds: index 1, len 1
  --> @area@
     in Box.area
     called by all[Box] at @sum@
     called by boxes at @boxes@
     called by main at @one@
kraken panic: list index out of bounds: index 3, len 1
  --> @top@
     in Stack[i64].top
     called by stack at @stack@
     called by by_value at @value@
     called by main at @two@
kraken panic: list index out of bounds: index 7, len 1
  --> @close@
     in Note.close
     called by note
     called by main at @three@
";
    check(program, wanted);
}

#[test]
fn a_test_and_another_file_have_their_names() {
    let folder = Folder::new();
    folder.write("far/far.kr", "pub fn far(n: int) -> int { return near([n, n]) }\nfn near(xs: [int]) -> int { return xs[xs[0]] }\n");
    folder.write("main.kr", "import \"far\"\nfn main() {}\ntest \"far away\" { assert(far.far(3) == 1) }\n");
    let wanted = "        kraken panic: list index out of bounds: index 3, len 2
          --> far/far.kr:2:39
             in far.near
             called by far.far at far/far.kr:1:36
             called by test \"far away\" at main.kr:3:26
";
    for mode in MODES {
        let (out, err) = folder.kraken(&folder.0.join("cache"), &["test", mode, "main.kr"]);
        assert!((out.clone() + &err).contains(wanted), "{mode}: {out}{err}");
    }
}

/// A closure in a test has the name of the test, wherever that is in its own name.
#[test]
fn closures_in_a_test_have_its_name() {
    let folder = Folder::new();
    let program = r#"import "std/sync"
fn pick(xs: &[int], i: int) -> int { return xs[@index@i] }
fn each(xs: &[int], f: &mut fn(int)) { for x in xs { @f@f(x) } }
fn main() {}
test "one" {}
test "a::b, test#0" {
    let xs = [5]
    @catch@sync.catch_panic(|| @caught@pick(&xs, 1))
    let task = sync.spawn(|| @task@pick(&[1, 2], 2))
    print(sync.wait_all(10000))
    @each@each(&xs, |x| { print(@inner@pick(&xs, x)) })
}
"#;
    let wanted = r#"index 1, len 1
  --> @index@
     in pick
     called by closure 1 in test "a::b, test#0" at @caught@
     called by test "a::b, test#0" at @catch@
index 2, len 2
  --> @index@
     in pick
     called by task 1 in test "a::b, test#0" at @task@
index 5, len 1
  --> @index@
     in pick
     called by closure 2 in test "a::b, test#0" at @inner@
     called by each for closure 2 in test "a::b, test#0" at @f@
     called by test "a::b, test#0" at @each@
"#;
    let (program, wanted) = with_places(program, wanted);
    folder.write("main.kr", &program);
    for mode in MODES {
        let (out, err) = folder.kraken(&folder.0.join("cache"), &["test", mode, "main.kr"]);
        let lines = |text: &str| text.lines().map(|line| line.trim().to_string()).collect::<Vec<_>>().join("\n");
        let shown = lines(&(out + &err)).replace("kraken panic: list index out of bounds: ", "");
        assert!(shown.contains(&lines(&wanted)), "{mode}: {shown}");
    }
}

/// A closure that is kept can be called anywhere, and closes what it owns with its last copy.
#[test]
fn closures_that_are_kept_are_in_the_list() {
    let program = r#"import "std/sync"

struct Note {
    items: [int],
    pub auto fn close(self) { print(self.items[@close@7]) }
}
struct Button { name: str, pressed: fn(int) -> int }

fn pick(xs: &[int], i: int) -> int { return xs[@index@i] }
fn picker(xs: [int]) -> (fn(int) -> int) { return |i| @pick@pick(&xs, i) }
fn press(b: &Button, n: int) -> int { return @pressed@b.pressed(n) + 1 }
fn field(b: Button) -> int { return @press@press(&b, 5) }
fn variable(n: int) -> int {
    let f = picker([1, 2, 3])
    return @f@f(n)
}
fn closes(n: int) -> int {
    let note = Note(items: [n])
    let f = || note.items.len() as int
    return f()
}

fn main() {
    let b = Button(name: "a", pressed: picker([1]))
    print(@one@sync.catch_panic(field, b).is_some())
    print(@two@sync.catch_panic(variable, 6).is_some())
    print(@three@sync.catch_panic(closes, 1).is_some())
}
"#;
    let wanted = "kraken panic: list index out of bounds: index 5, len 1
  --> @index@
     in pick
     called by closure 1 in picker at @pick@
     called by press at @pressed@
     called by field at @press@
     called by main at @one@
kraken panic: list index out of bounds: index 6, len 3
  --> @index@
     in pick
     called by closure 1 in picker at @pick@
     called by variable at @f@
     called by main at @two@
kraken panic: list index out of bounds: index 7, len 1
  --> @close@
     in Note.close
     called by closes
     called by main at @three@
";
    check(program, wanted);
}

/// The body of a closure is a function too. What starts the task or catches the crash is not in the list.
#[test]
fn closures_of_tasks_and_of_catch_panic_are_in_the_list() {
    let program = r#"import "std/sync"

struct Note {
    items: [int],
    pub auto fn close(self) { print(self.items[@close@7]) }
}

fn pick(xs: &[int], i: int) -> int { return xs[@index@i * 2] }
fn half(xs: &[int], n: int) -> int {
    let got = @pick@pick(xs, n)
    return got / 2
}
fn may(xs: &[int], n: int) -> int fails str {
    if n > 100 { fail "too large" }
    return @half@half(xs, n) + 1
}
fn each(xs: &[int], f: &mut fn(int)) { for x in xs { @f@f(x) } }

fn main() {
    let xs = [1, 2, 3]
    let n = 4
    let first = xs.copy()
    sync.spawn(|| @task@half(&first, n) + 1)
    print(sync.wait_all(10000))
    let second = xs.copy()
    sync.spawn_os(|| {
        let more = @thread@half(&second, n + 1)
        print(more)
    })
    print(sync.wait_all(10000))
    let third = xs.copy()
    let failing = sync.spawn(|| try @fails@may(&third, n + 2))
    print(sync.wait_all(10000))
    print(@caught@sync.catch_panic(|| @in_caught@half(&xs, n + 3)).is_some())
    let gone = xs.copy()
    print(@given@sync.catch_panic(|| {
        let mine = gone
        return @in_given@half(&mine, n + 4)
    }).is_some())
    print(@nested@sync.catch_panic(|| {
        @each@each(&xs, |x| {
            print(@in_each@half(&xs, x + 8))
        })
    }))
    print(@waits@sync.catch_panic(|| {
        let mine = [1, 2]
        return sync.spawn(|| @waited@half(&mine, 10)).@wait@wait()
    }).is_some())
    // A crash in a `close` that runs by itself ends the program.
    let note = Note(items: [n])
    sync.spawn(|| {
        let mine = note
        print(mine.items[0])
    })
    print(sync.wait_all(10000))
}
"#;
    let from_half = |index: usize, len: usize| {
        let place = "  --> @index@\n     in pick\n     called by half at @pick@\n";
        format!("kraken panic: list index out of bounds: index {index}, len {len}\n{place}")
    };
    let wanted = [
        from_half(8, 3) + "     called by task 1 in main at @task@\n",
        from_half(10, 3) + "     called by task 2 in main at @thread@\n",
        from_half(12, 3) + "     called by may at @half@\n     called by task 3 in main at @fails@\n",
        from_half(14, 3) + "     called by closure 1 in main at @in_caught@\n     called by main at @caught@\n",
        from_half(16, 3) + "     called by closure 2 in main at @in_given@\n     called by main at @given@\n",
        from_half(18, 3)
            + "     called by closure 1 in closure 3 in main at @in_each@
     called by each for closure 1 in closure 3 in main at @f@
     called by closure 3 in main at @each@
     called by main at @nested@
",
        from_half(20, 2)
            + "     called by task 1 in closure 4 in main at @waited@
kraken panic: the task that this waits for has crashed
  --> @wait@
     in closure 4 in main
     called by main at @waits@
",
        "kraken panic: list index out of bounds: index 7, len 1
  --> @close@
     in Note.close
     called by task 4 in main
"
        .to_string(),
    ];
    check(program, &wanted.concat());
}

/// 200 calls of two functions that call each other. In the middle, they are only counted.
#[test]
fn a_long_list_is_cut_in_the_middle() {
    let program = r#"fn even(n: int, xs: &[int]) -> int {
    if n == 0 { return xs[9] }
    return odd(n - 1, xs) * 2 + 1
}
fn odd(n: int, xs: &[int]) -> int { return even(n, xs) * 2 + n }
fn main() { print(even(100, &[1, 2])) }
"#;
    let folder = Folder::new();
    folder.write("main.kr", program);
    let pair = "     called by odd at main.kr:5:44\n     called by even at main.kr:3:12\n";
    // The first 16 and the last 16 of 202.
    let start = format!("     in even\n{}     called by odd at main.kr:5:44\n", pair.repeat(7));
    let end = format!("     called by even at main.kr:3:12\n{}     called by main at main.kr:6:19\n", pair.repeat(7));
    let first = "kraken panic: list index out of bounds: index 9, len 2\n  --> main.kr:2:27\n";
    for mode in MODES {
        let err = folder.run(mode, "main.kr");
        let rest = err.strip_prefix(first).unwrap_or_else(|| panic!("{mode}: {err}"));
        let (before, after) = rest.split_once("     ... ").unwrap_or_else(|| panic!("{mode}: {err}"));
        let (more, after) = after.split_once(" more\n").unwrap_or_else(|| panic!("{mode}: {err}"));
        let more: usize = more.parse().expect("a number");
        // clang can make a loop out of some of them.
        assert!(if mode == "--debug" { more == 170 } else { (1..=170).contains(&more) }, "{mode}: {err}");
        if mode == "--debug" {
            assert_eq!((before, after), (start.as_str(), end.as_str()));
        }
        assert!(before.starts_with("     in even\n") && after.ends_with("     called by main at main.kr:6:19\n"), "{err}");
        assert_eq!((before.lines().count(), after.lines().count()), (16, 16), "{mode}: {err}");
    }
}

/// Nothing is left on the stack, on the main thread and in a task.
#[test]
fn a_full_stack_has_a_list_too() {
    let program = |start: &str| {
        format!(
            "import \"std/sync\"
fn down(n: int, seen: &[int]) -> int {{
    let mine = [n, seen[0] + n]
    return down(n + 1, &mine) + mine[1]
}}
fn job(n: int) {{ print(down(n, &[1, 2])) }}
fn main() {{ {start} }}
"
        )
    };
    let folder = Folder::new();
    folder.write("main_thread.kr", &program("job(1)"));
    folder.write("task.kr", &program("sync.spawn1(job, 1)\n    print(sync.wait_all(60000))"));
    for (file, end) in [("main_thread.kr", "called by main at main_thread.kr:7:13\n"), ("task.kr", "")] {
        for mode in MODES {
            let err = folder.run(mode, file);
            let rest = err.strip_prefix("kraken panic: stack overflow").unwrap_or_else(|| panic!("{file} {mode}: {err}"));
            let list = &rest[rest.find("     in ").unwrap_or_else(|| panic!("{file} {mode}: {err}"))..];
            let (first, list) = list.split_once('\n').expect("more than one line");
            // The last bit of the stack can also be used up in a function that `down` calls.
            assert!(first.starts_with("     in "), "{err}");
            let times = list.split_once(&format!("called by down at {file}:4:12 (")).expect(&err).1;
            let (times, after) = times.split_once(" times)\n").expect(&err);
            assert!(times.parse::<usize>().expect("a number") > 500, "{file} {mode}: {err}");
            let (job, main) = after.split_once(&format!("     called by job at {file}:6:24\n")).expect(&err);
            assert_eq!((job, main.trim_start()), ("", end), "{file} {mode}: {err}");
        }
    }
}

/// The list needs no memory, and a held lock doesn't matter.
#[test]
fn a_crash_without_memory_or_with_a_lock_has_a_list() {
    let program = r#"import "std/sync"

fn grow(n: usize) -> usize {
    let mut xs: [int] = []
    xs.reserve(n)
    return xs.len()
}
fn main() { print(@main@grow(1000000000000000000)) }
"#;
    let folder = Folder::new();
    let (program, main) = with_places(program, "     called by main at @main@\n");
    folder.write("main.kr", &program);
    for mode in MODES {
        let err = folder.run(mode, "main.kr");
        assert!(err.contains("     in grow") && err.ends_with(&main), "{mode}: {err}");
    }

    let program = r#"import "std/sync"

fn change(n: &mut int, xs: &[int]) -> int { return xs[@index@*n + 8] }
fn add(n: &mut int) -> int {
    *n = @change@change(n, &[1, 2])
    return *n
}
fn job(n: int) {
    let m = sync.Mutex.new(n)
    print(m.@lock@with_lock(add))
}
fn main() {
    sync.spawn1(job, 1)
    print(sync.wait_all(10000))
}
"#;
    let wanted = "kraken panic: list index out of bounds: index 9, len 2
  --> @index@
     in change
     called by add at @change@
     called by closure 1 of add in job
     called by std/sync.Mutex[i64].with_lock[i64] for closure 1 of add in job
     called by job at @lock@
";
    let folder = Folder::new();
    let (program, wanted) = with_places(program, wanted);
    folder.write("main.kr", &program);
    for mode in MODES {
        let err = folder.run(mode, "main.kr");
        // The line in the library doesn't matter here.
        let lines = err.lines().map(|line| line.split(" at std/sync/").next().unwrap_or(line));
        assert_eq!(lines.map(|line| format!("{line}\n")).collect::<String>(), wanted, "{mode}");
    }
}

/// A task looks up an address on the stack of its worker, because the system needs a lot of stack for that. The functions
/// that led there are on its own stack. This program has a lookup of its own, which never gets to its end.
#[test]
fn a_crash_on_the_stack_of_the_worker_has_a_list() {
    let lookup = r#"#include <netdb.h>

static int deeper(volatile char* before) {
    volatile char here[1000];
    here[0] = before[0];
    return deeper(here) + here[0];
}

int getaddrinfo(const char* host, const char* service, const struct addrinfo* want, struct addrinfo** out) {
    volatile char here[1] = {1};
    return deeper(here);
}
"#;
    let program = r#"import "std/net"
import "std/sync"

fn reach(port: u16) -> bool {
    let stream = @connect@net.TcpStream.connect("127.0.0.1", port, 1000) else { return false }
    return true
}

fn job(port: u16) { print(@reach@reach(port)) }

fn main() {
    let task = sync.spawn(|| @job@job(80))
    task.wait()
}
"#;
    let wanted = "kraken panic: stack overflow
  --> @connect@
     in reach
     called by job at @reach@
     called by task 1 in main at @job@
";
    let folder = Folder::new();
    let (program, wanted) = with_places(program, wanted);
    let manifest =
        "[package]\nname = \"lookup\"\nversion = \"0.1.0\"\nentry = \"main.kr\"\n\n[c]\nsources = [\"lookup.c\"]\n";
    for (name, text) in [("kraken.toml", manifest), ("lookup.c", lookup), ("main.kr", &program)] {
        folder.write(name, text);
    }
    for mode in MODES {
        assert_eq!(folder.run(mode, "main.kr"), wanted, "{mode}");
    }
}

/// Many tasks crash on several threads. The lines of a message stay together.
#[test]
fn messages_of_many_tasks_stay_whole() {
    let program = r#"import "std/sync"

fn pick(xs: &[int], i: int) -> int { return xs[@index@i * 2] }
fn work(n: int) -> int {
    let xs = [1, 2, 3]
    return @pick@pick(&xs, n + 5) + 1
}
fn job(n: int) { print(@job@work(n)) }
fn main() {
    for i in 0..500 { sync.spawn1(job, i) }
    print(sync.wait_all(60000))
}
"#;
    let list = "
  --> @index@
     in pick
     called by work at @pick@
     called by job at @job@
";
    let folder = Folder::new();
    let (program, list) = with_places(program, list);
    folder.write("main.kr", &program);
    for mode in MODES {
        let err = folder.run(mode, "main.kr");
        let mut messages: Vec<&str> = err.split_inclusive(&list[..]).collect();
        messages.sort_unstable();
        let mut wanted: Vec<String> = (0..500)
            .map(|i| format!("kraken panic: list index out of bounds: index {}, len 3{list}", i * 2 + 10))
            .collect();
        wanted.sort_unstable();
        assert!(messages == wanted, "{mode}: {err}");
    }
}

/// A program with many functions is compiled in several pieces, and a piece that didn't change is not compiled again.
/// What the list needs is in the cache too.
#[test]
fn a_large_program_has_a_list_also_from_the_cache() {
    let folder = Folder::new();
    let steps = 90;
    let program = |lines: usize| {
        let mut text = "\n".repeat(lines) + "fn step0(xs: &[int], i: int) -> int { return xs[i] }\n";
        for i in 1..=steps {
            let last = i - 1;
            text += &format!("fn step{i}(xs: &[int], i: int) -> int {{\n    let more = xs[0] + {i}\n");
            text += &format!("    return step{last}(xs, i + 1) * 2 + more\n}}\n");
        }
        text + &format!("fn main() {{ print(step{steps}(&[1, 2, 3], 0)) }}\n")
    };
    let wanted = |lines: usize| {
        let mut text = format!("kraken panic: list index out of bounds: index {steps}, len 3\n");
        text += &format!("  --> main.kr:{}:49\n     in step0\n", lines + 1);
        let call = |i: usize| format!("     called by step{i} at main.kr:{}:12\n", lines + i * 4);
        text += &(1..16).map(call).collect::<String>();
        text += &format!("     ... {} more\n", steps + 2 - 32);
        text += &(steps - 14..=steps).map(call).collect::<String>();
        text + &format!("     called by main at main.kr:{}:19\n", lines + steps * 4 + 2)
    };
    let shards = || {
        let files = fs::read_dir(folder.0.join("cache/kraken/shards")).expect("the pieces");
        files.map(|file| file.expect("a file").path()).filter(|path| path.extension().is_some_and(|e| e == "calls"))
    };
    for mode in MODES {
        folder.write("main.kr", &program(0));
        assert_eq!(folder.run(mode, "main.kr"), wanted(0), "{mode}");
        let count = shards().count();
        assert!(count > 1, "{mode}: {count}");
        folder.write("main.kr", &program(3));
        assert_eq!(folder.run(mode, "main.kr"), wanted(3), "{mode}, three lines further");
        // Only the piece with the places of the checks is a new one.
        assert_eq!(shards().count(), count + 1, "{mode}");
        for path in shards() {
            fs::write(path, "f 1 2").expect("a file");
        }
        assert_eq!(folder.run(mode, "main.kr"), wanted(3), "{mode}, with damaged files in the cache");
    }
}

/// The linker leaves out what nobody uses, and then the list doesn't have its name either. Some functions are only used
/// where the program doesn't say it: to close a value, to show one or to compare two.
#[test]
fn only_functions_that_are_used_have_a_name() {
    let mut program = r#"import "std/sync"

struct Point { x: int }
struct Shown { x: int }
impl Debug for Shown {
    fn string(&self) -> str { return f"{@string@get(self.x)}" }
}
struct Same {
    x: int
    fn equals(&self, other: &Same) -> bool { return @equals@get(self.x) == other.x }
}
struct File {
    x: int
    auto fn close(self) { print(@close@get(self.x)) }
}

fn get(i: int) -> int { return [1, 2][@get@i] }
fn by_value(i: int) -> int { return @by_value@get(i) + 1 }
fn call(f: fn(int) -> int, i: int) -> int { return @call@f(i) }
fn values(n: int) { print(@values@call(by_value, n + 1)) }
fn show(n: int) { print(Shown(x: n + 2)) }
fn compare(n: int) { print(Same(x: n + 3) == Same(x: 4)) }
fn close(n: int) { let file = File(x: n + 4) }
fn main() {
    @main_values@sync.catch_panic(values, 1)
    @main_show@sync.catch_panic(show, 1)
    @main_compare@sync.catch_panic(compare, 1)
    @main_close@sync.catch_panic(close, 1)
    print(SUM)
}
"#
    .to_string();
    let steps: Vec<String> = (0..60).map(|i| format!("step_{i}(1)")).collect();
    program = program.replace("SUM", &steps.join(" + "));
    for i in 0..60 {
        program += &format!("fn step_{i}(x: int) -> int {{ return x + {i} }}\n");
        // They only use each other.
        program += &format!("fn idle_{i}(p: &Point) -> int {{ return idle_{}(p) + p.x }}\n", (i + 1) % 60);
    }
    let lists = [
        "by_value at @by_value@, call at @call@, values at @values@, main at @main_values@",
        "Shown.string at @string@, show, main at @main_show@",
        "Same.equals at @equals@, compare, main at @main_compare@",
        "File.close at @close@, close, main at @main_close@",
    ];
    let wanted: String = (2..)
        .zip(lists)
        .map(|(i, list)| {
            let calls: String = list.split(", ").map(|call| format!("     called by {call}\n")).collect();
            format!("kraken panic: list index out of bounds: index {i}, len 2\n  --> @get@\n     in get\n{calls}")
        })
        .collect();
    check(&program, &wanted);

    let folder = Folder::new();
    folder.write("main.kr", &with_places(&program, &wanted).0);
    let (_, err) = folder.kraken(&folder.0.join("cache"), &["build", "--release", "main.kr", "-o", "program"]);
    let program = fs::read(folder.0.join("program")).expect(&err);
    let has = |name: &str| program.windows(name.len()).any(|part| part == name.as_bytes());
    assert!(has("by_value") && !has("idle_"), "the names in the program");
}

/// The compiler needs the cache for the list. Without it, a program works as before.
#[test]
fn without_a_cache_the_place_is_still_there() {
    let folder = Folder::new();
    folder.write("no_folder", "");
    folder.write("main.kr", "fn main() {\n    let xs = [1, 2]\n    print(xs[xs[1]])\n}\n");
    for mode in MODES {
        let (_, err) = folder.kraken(&folder.0.join("no_folder"), &["run", mode, "main.kr"]);
        let start = "kraken panic: list index out of bounds: index 2, len 2\n  --> main.kr:3:14\n";
        assert!(err.starts_with(start), "{mode}: {err}");
    }
}

/// If there is no folder for the cache at all, the build says that the list will be missing, and why.
#[test]
fn a_program_without_a_list_says_so() {
    let folder = Folder::new();
    folder.write("main.kr", "fn main() {\n    let xs = [1, 2]\n    print(xs[xs[1]])\n}\n");
    folder.write("a_file", "");
    let user = Command::new("id").arg("-u").output().expect("id runs").stdout;
    let shared = format!("kraken-cache-{}", String::from_utf8(user).expect("a number").trim());
    folder.write(&shared, "");
    let nowhere = folder.0.join("a_file");
    for mode in MODES {
        let mut command = Command::new(env!("CARGO_BIN_EXE_kraken"));
        command.args(["run", mode, "main.kr"]).current_dir(&folder.0).env("TMPDIR", &folder.0);
        let out = command.env("XDG_CACHE_HOME", &nowhere).env("HOME", &nowhere).output().expect("kraken runs");
        let wanted = format!(
            "note: if this program crashes, it can't show which functions led to that: cannot use cache folder `{}`: it \
             is not a folder\nkraken panic: list index out of bounds: index 2, len 2\n  --> main.kr:3:14\n",
            folder.0.join(&shared).display()
        );
        assert_eq!(String::from_utf8_lossy(&out.stderr), wanted, "{mode}");
    }
}

/// Each small function here has more than one caller, and their crashes look the same to clang. It must not make one out
/// of them, or the list has the name of the wrong function.
#[test]
fn small_functions_with_the_same_check_keep_their_names() {
    let lists = |kind: &str, from: &str, call: &str, then: &str, job: &str| {
        let start = format!("kraken panic: list index out of bounds: index 2, len 2\n  --> @{kind}@\n     in {kind}\n");
        start + &format!("     called by {from} at @{call}@\n     called by {job} at @{then}@\n     called by main at @{job}@\n")
    };
    let wanted = lists("price", "worth", "worth_price", "show_worth", "show")
        + &lists("price", "line", "line_price", "tell_line", "tell")
        + &lists("stock", "worth", "worth_stock", "show_worth", "show")
        + &lists("stock", "line", "line_stock", "tell_line", "tell");
    check(
        "import \"std/sync\"
struct Shop { prices: [int], stock: [int] }
fn price(s: &Shop, i: int) -> int { return s.prices[@price@i] }
fn stock(s: &Shop, i: int) -> int { return s.stock[@stock@i] }
fn worth(s: &Shop, i: int) -> int { return @worth_price@price(s, i) * @worth_stock@stock(s, i) }
fn line(s: &Shop, i: int) -> str { return f\"{@line_price@price(s, i)} for {@line_stock@stock(s, i)}\" }
fn open(which: int) -> Shop {
    let mut s = Shop(prices: [3, 4, 5], stock: [1, 2, 3])
    if which == 0 { s.prices = [3, 4] } else { s.stock = [1, 2] }
    return s
}
fn show(which: int) -> int {
    let s = open(which)
    print(@show_worth@worth(&s, 2))
    return 0
}
fn tell(which: int) -> int {
    let s = open(which)
    print(@tell_line@line(&s, 2))
    return 0
}
fn main() {
    for which in 0..2 {
        @show@sync.catch_panic(show, which)
        @tell@sync.catch_panic(tell, which)
    }
}
",
        &wanted,
    );
}

/// The task has its list, once. There is no result to wait for, so that is a panic too, with the list of who waits.
#[test]
fn a_crash_in_a_task_that_somebody_waits_for() {
    let program = r#"import "std/sync"
fn bad(n: usize) -> int { return [1, 2][@bad@n] }
fn three() -> int { return @three@bad(3) + 1 }
fn waits() -> int { return sync.spawn(three).@waits@wait() + 1 }
fn twice(n: int) -> int { return sync.spawn(waits).@twice@wait() + n }
fn alone(n: int) -> int {
    sync.spawn(three).close()
    sync.wait_all(-1)
    return n
}
fn main() {
    assert(@main_twice@sync.catch_panic(twice, 5).is_none())
    assert(sync.catch_panic(alone, 5).is_some())
    print(sync.spawn_os(three).@main@wait())
}
"#;
    let task = "kraken panic: list index out of bounds: index 3, len 2
  --> @bad@
     in bad
     called by three at @three@
";
    let waiter = "kraken panic: the task that this waits for has crashed\n  --> ";
    let wanted = format!(
        "{task}{waiter}@waits@\n     in waits\n{waiter}@twice@\n     in twice\n     called by main at @main_twice@\n{task}{task}{waiter}@main@\n     in main\n"
    );
    check(program, &wanted);
}

/// The linker gets the folder of the table as an argument.
#[test]
fn a_folder_can_have_a_comma_in_its_name() {
    let folder = Folder::new();
    folder.write("a, b/main.kr", "fn main() {\n    let xs = [1, 2]\n    print(xs[xs[1]])\n}\n");
    let inside = folder.0.join("a, b");
    for mode in MODES {
        let mut command = Command::new(env!("CARGO_BIN_EXE_kraken"));
        command.args(["run", mode, "main.kr"]).current_dir(&inside);
        let out = command.env("XDG_CACHE_HOME", inside.join("cache")).env("TMPDIR", &inside).output().expect("kraken runs");
        let err = String::from_utf8(out.stderr).expect("UTF-8");
        let wanted = "kraken panic: list index out of bounds: index 2, len 2\n  --> main.kr:3:14\n     in main\n";
        assert_eq!(err, wanted, "{mode}");
    }
}

/// A function written in C has no place of its own, so the message has the one of the call. In release, the C compiler
/// would turn the last call of a function into a jump, and then the place would be in the function around it.
#[test]
fn a_crash_in_c_code_has_its_place_as_the_last_call_too() {
    let program = r#"import "std/sync"

fn pick(xs: &[int], i: int) -> int { return xs[@index@i] }
fn bad() -> int { return @pick@pick(&[1], 7) }
fn in_function(n: int) -> int {
    let task = sync.spawn(bad)
    return task.@function@wait()
}
fn ask(f: &fn(sync.Task[int]) -> int) -> int { return @f@f(sync.spawn(bad)) + 1 }
fn in_closure(n: int) -> int { return @ask@ask(|task| task.@closure@wait()) + n }
fn in_task() -> int {
    let task = sync.spawn(bad)
    return task.@task@wait()
}
fn every(n: int) -> bool { return @every@sync.wait_all(n) }
fn wait_for_all() { @all@every(5) }
fn limit(n: usize) { @limit@sync.set_task_limit(n) }

fn main() {
    print(@one@sync.catch_panic(in_function, 1))
    print(@two@sync.catch_panic(in_closure, 1))
    sync.spawn(in_task)
    print(sync.wait_all(10000))
    sync.spawn(wait_for_all)
    print(sync.wait_all(10000))
    print(@three@sync.catch_panic(limit, 0))
    more()
}
"#;
    let bad = "kraken panic: list index out of bounds: index 7, len 1
  --> @index@
     in pick
     called by bad at @pick@
kraken panic: the task that this waits for has crashed
";
    let wanted = [
        bad,
        "  --> @function@
     in in_function
     called by main at @one@
",
        bad,
        "  --> @closure@
     in closure 1 in in_closure
     called by ask for closure 1 in in_closure at @f@
     called by in_closure at @ask@
     called by main at @two@
",
        bad,
        "  --> @task@
     in in_task
kraken panic: a task cannot wait until every task has ended
  --> @every@
     in every
     called by wait_for_all at @all@
kraken panic: the limit has to allow at least one task
  --> @limit@
     in limit
     called by main at @three@
",
    ]
    .concat();
    check(&format!("{program}fn more() {{}}\n"), &wanted);
    // Such a program is split into several files in C.
    let many: String = (0..70).map(|i| format!("fn more_{i}(n: int) -> int {{ return [n, {i}][n] }}\n")).collect();
    let calls: String = (0..70).map(|i| format!("    print(more_{i}(1))\n")).collect();
    check(&format!("{program}{many}fn more() {{\n{calls}}}\n"), &wanted);
}

/// A function that hands on the result of another one is still in the list, also where the call could be a jump. Here clang
/// can't put one into the other.
#[test]
fn a_function_that_hands_on_a_result_is_in_the_list() {
    let program = r#"struct Error { line: int, text: str }

fn down(xs: &[int], n: int) -> [str] fails Error {
    if n < 0 { fail Error(line: n, text: str("too deep")) }
    if n == 0 { return [f"{xs[@index@n + 7]}"] }
    return try @down@down(xs, n - 1)
}

fn check(xs: &[int], n: int) fails Error {
    if n == 0 {
        let list = try @list@down(xs, 1)
        print(list)
    } else {
        try @check@check(xs, n - 1)
    }
}

fn main() {
    let xs = [1, 2, 3]
    @main@check(&xs, 2) else err {
        print(err.text, err.line)
        return
    }
}
"#;
    let wanted = "kraken panic: list index out of bounds: index 7, len 3
  --> @index@
     in down
     called by down at @down@
     called by check at @list@
     called by check at @check@ (2 times)
     called by main at @main@
";
    check(program, wanted);
}

/// The same, if the other function also gets a large argument. On x86-64, that is only the address of the one that this
/// function has got, or of a part of it, so nothing here has to stay on the stack for it.
#[test]
fn a_function_that_hands_on_a_result_and_a_large_argument_is_in_the_list() {
    let program = r#"struct Big { a: int, b: int, c: int, d: int }

fn read(big: Big, n: int) -> [int] fails str {
    if n > 9 { fail str("too many") }
    if n > 0 { return try @read@itself(big, n - 1) }
    let xs = [1, 2, 3]
    return [xs[@index@big.a]]
}

fn itself(big: Big, n: int) -> [int] fails str { return try @itself@read(big, n) }

fn out_of(big: Big?, n: int) -> [int] fails str {
    let found = big else { fail str("nothing") }
    return try @out_of@read(found, n)
}

fn main() {
    let xs = @main@out_of(Big(a: 7, b: 1, c: 2, d: 3), 1) else [0]
    print(xs)
}
"#;
    let wanted = "kraken panic: list index out of bounds: index 7, len 3
  --> @index@
     in read
     called by itself at @itself@
     called by read at @read@
     called by out_of at @out_of@
     called by main at @main@
";
    check(program, wanted);
}

/// The same without an error, for a function that takes a value out of its large argument. Nobody knows here which functions
/// run, so clang can't put them into each other.
#[test]
fn a_function_that_gives_a_part_of_its_argument_on_is_in_the_list() {
    let program = r#"struct Big { a: int, b: int, c: int, d: int }

fn first(big: Big, n: int) -> int {
    let xs = [1, 2, 3]
    return xs[@index@big.a + n]
}

fn second(big: Big, n: int) -> int { return big.b + n }

fn out_of(big: Big?, n: int, f: fn(Big, int) -> int) -> int {
    let found = big else { return 0 }
    return @out_of@f(found, n)
}

fn other(big: Big?, n: int, f: fn(Big, int) -> int) -> int { return big.is_some() ? n : 0 }

fn main() {
    let big = Big(a: 7, b: 1, c: 2, d: 3)
    let ways: [fn(Big, int) -> int] = [first, second]
    let around: [fn(Big?, int, fn(Big, int) -> int) -> int] = [out_of, other]
    let mut at = 0
    while at < 2 {
        let f = around[at]
        let way = ways[at]
        print(@main@f(big.copy(), at, way))
        at += 1
    }
}
"#;
    let wanted = "kraken panic: list index out of bounds: index 7, len 3
  --> @index@
     in first
     called by out_of at @out_of@
     called by main at @main@
";
    check(program, wanted);
    // `when` copies the argument first, so the other function gets the address of a variable of this one.
    let changes = [
        ("fn first(", "enum Kind {\n    One(Big)\n    Nobody\n}\n\nfn first("),
        ("big: Big?", "big: Kind"),
        ("fn(Big?", "fn(Kind"),
        ("    let found = big else { return 0 }\n    return @out_of@f(found, n)", "    return when big { One(found) { @out_of@f(found, n) } Nobody { 0 } }"),
        ("big.is_some() ? n : 0", "when big { One(found) { found.a + n } Nobody { 0 } }"),
        ("big.copy()", "Kind.One(big.copy())"),
    ];
    let with_when = changes.iter().fold(program.to_string(), |program, (from, to)| {
        assert!(program.contains(from), "{from}");
        program.replace(from, to)
    });
    check(&with_when, wanted);
}

/// It also gives the whole argument on. On x86-64, that call can become a jump, so that it needs no stack. The one with the
/// part comes back.
#[test]
fn a_function_that_gives_its_argument_on_and_a_part_of_it_is_in_the_list() {
    let program = r#"struct Big { a: int, b: int, c: int, d: int }

fn first(big: Big, n: int) -> int {
    let xs = [1, 2, 3]
    return xs[@index@big.a + n]
}

fn second(big: Big, n: int) -> int { return big.b + n }

fn out_of(big: Big?, n: int, f: fn(Big, int) -> int) -> int {
    if n > 0 { return out_of(big, n - 1, f) }
    let found = big else { return 0 }
    return @out_of@f(found, n)
}

fn other(big: Big?, n: int, f: fn(Big, int) -> int) -> int { return big.is_some() ? n : 0 }

fn main() {
    let big = Big(a: 7, b: 1, c: 2, d: 3)
    let ways: [fn(Big, int) -> int] = [second, first]
    let around: [fn(Big?, int, fn(Big, int) -> int) -> int] = [out_of, out_of, other]
    let mut at = 0
    while at < 3 {
        let f = around[at]
        let way = ways[at % 2]
        print(@main@f(big.copy(), at == 0 ? DEEP : 0, way))
        at += 1
    }
}
"#;
    let wanted = "kraken panic: list index out of bounds: index 7, len 3
  --> @index@
     in first
     called by out_of at @out_of@
     called by main at @main@
";
    // Without a jump, 50 million calls would need more stack than there is.
    let (program, wanted) = with_places(program, wanted);
    let folder = Folder::new();
    for mode in MODES {
        let deep = if cfg!(target_arch = "x86_64") && mode == "--release" { "50000000" } else { "50" };
        folder.write("main.kr", &program.replace("DEEP", deep));
        assert_eq!(folder.run(mode, "main.kr"), wanted, "{mode}");
    }
}

/// A large program is compiled in several C files, with copies of small functions in the files that call them. If clang
/// doesn't put such a copy into its caller, it says nothing about the calls of it, and from 0.4.0 to 0.5.1, functions were
/// missing in the list for that. Also with a function in a variable, and with C code of the program that calls back.
#[test]
fn a_large_program_has_a_complete_list() {
    const COUNT: usize = 10;
    let mut program = String::from(
        r#"import "std/sync"

extern "C" from "twice.h" {
    fn twice(f: &fn(i32) -> i32, x: i32) -> i32
}

fn item(xs: &[int], n: int) -> int {
    print("item", n)
    print(xs.len())
    print(n * 3, xs.is_empty())
    return xs[@index@n]
}
"#,
    );
    for i in 0..COUNT {
        program += &format!(
            "fn row{i}(xs: &[int], n: int) -> int {{
    return item(xs, n) + @row{i}@item(xs, n + 1) * {i} - item(xs, n / 2) + item(xs, n % 3) * item(xs, 1) + item(xs, 0) * item(xs, 2)
}}
fn table{i}(xs: &[int], n: int) -> int {{
    let mut sum = 0
    for i in 0..n {{ sum += @table{i}@row{i}(xs, i) }}
    for i in 0..n {{ sum -= row{}(xs, i) }}
    return sum
}}
",
            (i + 1) % COUNT
        );
    }
    program += "fn value(n: int) -> int {
    let ways: [fn(&[int], int) -> int] = [row0, row1, row2]
    return @value@ways[n](&[1, 2, 3], n + 1) - ways[0](&[4, 5, 6], 0)
}
fn through_c(n: int) -> int {
    return @through_c@twice(|x| (@back@row3(&[1, 2, 3], x as int) - row4(&[1, 2, 3], 0)) as i32, 1) as int + n
}
";
    for i in 0..80 {
        program += &format!("fn pad{i}(x: int) -> int {{ return x * {i} + 1 }}\n");
    }
    program += "fn main() {\n    let xs = [5, 6, 7, 8]\n";
    for i in 0..COUNT {
        program += &format!("    print(@main{i}@sync.catch_panic(|| @closure{i}@table{i}(&xs, 5)) else -1)\n");
    }
    // Without the `* 2`, clang can jump to `value`, and then nothing remembers the closure.
    program += "    print(@main_value@sync.catch_panic(|| @closure_value@value(1) * 2) else -1)\n";
    let pads: Vec<String> = (0..80).map(|i| format!("pad{i}(1)")).collect();
    program += &format!("    print({})\n    print(@main_c@through_c(4))\n}}\n", pads.join(" + "));

    let list = |len: usize, calls: &str| {
        let calls: String = calls.split(", ").map(|call| format!("     called by {call}\n")).collect();
        format!("kraken panic: list index out of bounds: index {len}, len {len}\n  --> @index@\n     in item\n{calls}")
    };
    let mut wanted = String::new();
    for i in 0..COUNT {
        let closure = i + 1;
        wanted += &list(4, &format!(
            "row{i} at @row{i}@, table{i} at @table{i}@, closure {closure} in main at @closure{i}@, main at @main{i}@"
        ));
    }
    wanted += &list(3, "row1 at @row1@, value at @value@, closure 11 in main at @closure_value@, main at @main_value@");
    wanted += &list(3, "row3 at @row3@, closure 1 in through_c at @back@, C code, through_c at @through_c@, main at @main_c@");

    let folder = Folder::new();
    let (program, wanted) = with_places(&program, &wanted);
    folder.write("main.kr", &program);
    let manifest = "[package]\nname = \"lists\"\nversion = \"0.1.0\"\nentry = \"main.kr\"\n\n[c]\nsources = [\"c/twice.c\"]\ninclude = [\"c\"]\n";
    folder.write("kraken.toml", manifest);
    folder.write("c/twice.h", "int twice(int (*f)(int x), int x);\n");
    folder.write("c/twice.c", "#include \"twice.h\"\n\nint twice(int (*f)(int x), int x) { return f(x) + f(x + 1); }\n");
    for mode in MODES {
        assert_eq!(folder.run(mode, "main.kr"), wanted, "{mode}");
    }
}
