//! Closures in whole programs: with tasks, in `kraken test`, and in a program that is split over several C files.

use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::{env, fs, process};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

/// Runs `kraken` with `args` on a file with `source`.
fn kraken(args: &[&str], source: &str) -> Output {
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir: PathBuf = env::temp_dir().join(format!("kraken_closures_{}_{id}", process::id()));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("main.kr");
    fs::write(&file, source).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_kraken")).args(args).arg(&file).output().unwrap();
    let _ = fs::remove_dir_all(&dir);
    out
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// Everything closes once: what the closure owns, the items that it made before, and what is outside.
#[test]
fn a_crash_in_a_closure() {
    let source = r#"
import "std/sync"

struct Note {
    name: str
    auto fn close(self) { print("closed", self.name) }
}

fn make(xs: &[int], f: &fn(int) -> Note) -> [Note] {
    let mut out: [Note] = []
    for x in xs { out.push(f(x)) }
    return out
}

fn work(n: int) -> int {
    let own = Note(name: str("own"))
    let zero = n - n
    let l = make(&[1, 2, 3], |x| {
        let inside = Note(name: f"inside {x}")
        if x == 3 { return Note(name: f"{own.name} {x / zero}") }
        return Note(name: f"{x} from {inside.name}")
    })
    return l.len() as int
}

fn main() { print("after", sync.catch_panic(work, 1) else -1) }
"#;
    let out = kraken(&["run"], source);
    let want = "closed inside 1\nclosed inside 2\nclosed inside 3\nclosed 1 from inside 1\n\
                closed 2 from inside 2\nclosed own\nafter -1\n";
    assert_eq!(stdout(&out), want, "{}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn a_closure_that_waits_in_a_task() {
    let source = r#"
import "std/sync"

fn each(xs: &[int], f: &mut fn(int)) { for x in xs { f(x) } }

fn work(out: sync.Sender[int], n: int) {
    let mut sum = 0
    each(&[1, 2, 3], |x| {
        sum += x * n
        let _ = out.send(sum)
    })
}

fn add(n: &mut int, x: int) { *n += x }

fn read(n: &mut int) -> int { return *n }

fn main() {
    let c = sync.channel[int](1)
    sync.spawn2(work, c.sender, 2)
    let mut all: [int] = []
    while true { all.push(c.receiver.recv() else { break }) }
    print(all)
    let m = sync.mutex(5)
    let k = 3
    each(&[1, 2], |x| m.update_with(x * k, add))
    print(m.with_lock(read))
}
"#;
    let out = kraken(&["run"], source);
    assert_eq!(stdout(&out), "[2, 6, 12]\n14\n", "{}", String::from_utf8_lossy(&out.stderr));
}

/// With 60 functions or more, the C code is in several files.
#[test]
fn a_program_in_several_c_files() {
    let mut source = String::from(
        "fn sum(xs: &[int], f: &fn(int) -> int) -> int {\n    let mut n = 0\n    for x in xs { n += f(x) }\n    \
         return n\n}\n\nfn change(f: &mut fn(int)) { for i in 0..3 { f(i) } }\n\nfn double(x: int) -> int { return x * 2 }\n",
    );
    let mut main = String::from("fn main() {\n    let mut all = 0\n");
    for i in 0..80 {
        source += &format!(
            "\nfn part{i}(k: int) -> int {{\n    let mut n = {i}\n    change(|x| n += sum(&[x, k], |y| y * {i} + x))\n    \
             return n + sum(&[k], double)\n}}\n"
        );
        main += &format!("    all += part{i}({})\n", i % 5);
    }
    source += &main;
    source += "    print(all)\n}\n";
    let mut want = 0;
    for i in 0..80_i64 {
        let k = i % 5;
        want += i + 2 * k + (0..3).map(|x| (x * i + x) + (k * i + x)).sum::<i64>();
    }
    for args in [&["run"][..], &["run", "--release"]] {
        let out = kraken(args, &source);
        assert_eq!(stdout(&out), format!("{want}\n"), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    }
}

#[test]
fn a_closure_in_a_test_block() {
    let source = r#"
fn sum(xs: &[int], f: &fn(int) -> int) -> int {
    let mut n = 0
    for x in xs { n += f(x) }
    return n
}

test "with a variable from outside" {
    let k = 3
    assert(sum(&[1, 2], |x| x * k) == 9)
}

test "a wrong one" { assert(sum(&[1, 2], |x| x) == 4) }
"#;
    let out = kraken(&["test"], source);
    assert!(stdout(&out).contains("1 passed, 1 failed"), "{}", stdout(&out));
}

/// The list of functions after a crash goes through closures, in debug and in release. Here, only the places count.
#[test]
fn a_crash_in_a_closure_shows_the_whole_way() {
    let source = "\
fn call(f: &fn(int) -> int, n: int) -> int {
    let got = f(n)
    return got + 1
}
fn each(xs: &[int], f: &mut fn(int)) { for x in xs { f(x) } }
fn part(xs: &[int], n: int) -> int { return xs[n as usize] }
fn main() {
    let xs = [1, 2, 3]
    let mut total = 0
    each(&xs, |x| {
        total += call(|n| part(&xs, n + x), 1)
        print(total)
    })
}
";
    for mode in ["--debug", "--release"] {
        let out = kraken(&["run", mode], source);
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(stdout(&out), "4\n", "{mode}: {err}");
        let places: Vec<&str> = err.lines().filter_map(|line| line.split_once("main.kr:").map(|(_, at)| at)).collect();
        assert_eq!(places, ["6:48", "11:27", "2:15", "11:18", "5:54", "10:5"], "{mode}: {err}");
        assert!(err.contains("index 3, len 3") && err.contains("called by main at "), "{mode}: {err}");
    }
}
