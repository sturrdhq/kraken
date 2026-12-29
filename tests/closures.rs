//! Closures in whole programs: with tasks, in `kraken test`, and in a program that is split over several C files.

use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::{env, fs, process};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

/// Runs `kraken` with `args` on a file with `source`.
fn kraken(args: &[&str], source: &str) -> Output {
    kraken_with(args, source, &[])
}

/// The same, and the program gets `given`.
fn kraken_with(args: &[&str], source: &str, given: &[&str]) -> Output {
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir: PathBuf = env::temp_dir().join(format!("kraken_closures_{}_{id}", process::id()));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("main.kr");
    fs::write(&file, source).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_kraken")).args(args).arg(&file).args(given).output().unwrap();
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
             let mut xs = [k, {i}, 2]\n    xs.sort_by(|a, b| b < a)\n    xs.retain(|x| x != k)\n    \
             return n + sum(&[k], double) + xs.map(|x| x + 1).filter(|x| x > 3).len() as int\n}}\n"
        );
        main += &format!("    all += part{i}({})\n", i % 5);
    }
    source += &main;
    source += "    print(all)\n}\n";
    let mut want = 0;
    for i in 0..80_i64 {
        let k = i % 5;
        want += i + 2 * k + (0..3).map(|x| (x * i + x) + (k * i + x)).sum::<i64>();
        want += [i, 2].iter().filter(|x| **x != k && **x > 2).count() as i64;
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

test "lists" {
    let mut xs = [3, 1, 2]
    xs.sort_by(|a, b| a < b)
    xs.retain(|x| x > 1)
    assert(xs == [2, 3] && xs.any(|x| x == 3))
}
"#;
    let out = kraken(&["test"], source);
    assert!(stdout(&out).contains("2 passed, 1 failed"), "{}", stdout(&out));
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

/// If the closure of `map`, `retain` or `sort_by` crashes, each item closes once: the new ones that are done, and all
/// that were in the list.
#[test]
fn a_crash_in_the_closure_of_a_list_function() {
    let source = r#"
import "std/sync"

struct Note {
    id: int
    text: str

    auto fn close(self) { print("closed", self.id) }
}

fn note(id: int) -> Note { return Note(id: id, text: f"a text that is long enough for the heap {id}") }

fn notes(n: int) -> [Note] {
    let mut out: [Note] = []
    for i in 0..n { out.push(note((i * 7 + 3) % n)) }
    return out
}

fn check(id: int, bad: int) -> bool {
    let ok = [1, 2]
    return ok[id == bad ? 2 : 0] == 1
}

fn mapping(bad: int) -> int {
    let from = [0, 1, 2, 3]
    let made = from.map(|x| {
        check(x, bad)
        return note(x)
    })
    return made.len() as int
}

fn keeping(bad: int) -> int {
    let mut all = notes(5)
    let mut asked = 0
    all.retain(|n| {
        asked += 1
        return check(asked, bad) && n.id % 2 == 0
    })
    return all.len() as int
}

fn sorting(bad: int) -> int {
    let mut all = notes(5)
    let mut asked = 0
    all.sort_by(|a, b| {
        asked += 1
        return check(asked, bad) && a.id < b.id
    })
    return all[0].id
}

fn sorting_many(bad: int) -> int {
    let mut all: [str] = []
    for i in 0..300 { all.push(f"a text that is long enough for the heap {i * 7919 % 300}") }
    let mut asked = 0
    all.sort_by(|a, b| {
        asked += 1
        return check(asked, bad) && a < b
    })
    return all.len() as int
}

fn main() {
    for f in [mapping, keeping, sorting] { print("crash", sync.catch_panic(f, 3).is_none()) }
    for bad in [1, 2, 40, 299, 300, 700, 1500] { print(sync.catch_panic(sorting_many, bad).is_none()) }
    print(sorting_many(1000000))
}
"#;
    let mut want = String::new();
    // Three new items are done, then: 3 goes at once and the others with the list, and nothing is sorted yet.
    for closed in [&[0, 1, 2][..], &[3, 0, 2, 4, 1], &[0, 2, 3, 4, 1]] {
        want += &closed.iter().map(|id| format!("closed {id}\n")).collect::<String>();
        want += "crash true\n";
    }
    want += &"true\n".repeat(7);
    want += "300\n";
    for mode in ["--debug", "--release"] {
        let out = kraken(&["run", mode], source);
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(stdout(&out), want, "{mode}: {err}");
        assert_eq!(err.matches("in check\n").count(), 10, "{mode}: {err}");
    }
}

/// `sort_by` of `std/collections` takes the name of a function. Equal items keep their order, and each item is still there
/// exactly once if the function contradicts itself, or if it crashes.
#[test]
fn sort_by_with_the_name_of_a_function() {
    let source = r#"
import { sort_by } from "std/collections"
import "std/sync"

struct Note {
    id: int
    age: int
    text: str

    auto fn close(self) { print("closed", self.id) }
}

fn notes(n: int, ages: int) -> [Note] {
    let mut out: [Note] = []
    for i in 0..n { out.push(Note(id: i, age: i * 7919 % ages, text: f"a text that is long enough for the heap {i}")) }
    return out
}

fn younger(a: &Note, b: &Note) -> bool { return a.age < b.age }

fn nonsense(a: &Note, b: &Note) -> bool { return (a.id * 7919 + b.id * 104729) % 3 == 0 }

fn crashes(a: &Note, b: &Note) -> bool {
    let ok = [1, 2]
    return ok[a.id == 17 ? 2 : 0] == 1 && a.age < b.age
}

fn sorting(n: int) -> int {
    let mut all = notes(n, 1000)
    sort_by(&mut all, crashes)
    return all[0].id
}

fn main() {
    for n in [0, 1, 2, 3, 20, 33, 1000, 20000] {
        let mut all = notes(n, 13)
        sort_by(&mut all, younger)
        let mut wrong = 0
        for i in 1..all.len() {
            let a = &all[i - 1]
            let b = &all[i]
            if a.age > b.age || a.age == b.age && a.id >= b.id { wrong += 1 }
        }
        print("sorted", n, all.len(), wrong)
    }
    for n in [2, 20, 33, 1000, 20000] {
        let mut all = notes(n, 13)
        sort_by(&mut all, nonsense)
        let mut seen = all.map(|note| note.id)
        seen.sort_by(|a, b| a < b)
        let mut wrong = 0
        for i, id in &seen { if id != i as int { wrong += 1 } }
        print("nonsense", n, all.len(), wrong)
    }
    for n in [18, 40, 1000] { print("crash", n, sync.catch_panic(sorting, n).is_none()) }
}
"#;
    for mode in ["--debug", "--release"] {
        let out = kraken(&["run", mode], source);
        let err = String::from_utf8_lossy(&out.stderr);
        let text = stdout(&out);
        let mut closed: Vec<i64> = Vec::new();
        let mut lines = text.lines();
        let mut until = |wanted: String| {
            closed.clear();
            for line in lines.by_ref() {
                match line.strip_prefix("closed ") {
                    Some(id) => closed.push(id.parse().unwrap()),
                    None => {
                        assert_eq!(line, wanted, "{mode}: {err}");
                        return std::mem::take(&mut closed);
                    }
                }
            }
            panic!("{mode}: `{wanted}` is missing: {err}")
        };
        // The list of one round closes before the line of the next one.
        let mut before = 0;
        let lists = [0, 1, 2, 3, 20, 33, 1000, 20000].map(|n| ("sorted", n));
        for (what, n) in lists.into_iter().chain([2, 20, 33, 1000, 20000].map(|n| ("nonsense", n))) {
            let mut ids = until(format!("{what} {n} {n} 0"));
            ids.sort_unstable();
            assert!(ids.into_iter().eq(0..before), "{mode}: a list of {before}");
            before = n;
        }
        for (i, n) in [18, 40, 1000].into_iter().enumerate() {
            let mut ids = until(format!("crash {n} true"));
            if i == 0 {
                // The last list from above closes here, too.
                ids.drain(..before as usize);
            }
            ids.sort_unstable();
            assert!(ids.into_iter().eq(0..n), "{mode}: a crash with {n}");
        }
    }
}

/// The list of a crash says which closure and which task it was, whichever of them is inside of the other. The items of the
/// list close, and the program goes on after `catch_panic`.
#[test]
fn a_crash_with_a_list_function_and_a_task() {
    let source = r#"
import "std/os"
import "std/sync"

struct Item {
    n: int

    auto fn close(self) { print("closed", self.n) }
}

fn part(x: int) -> int {
    let l = [1, 2, 3]
    return l[x]
}

fn chain_in_task(xs: [int]) { print(sync.spawn(|| xs.map(|x| part(x))).wait()) }

fn task_in_chain(xs: [int]) { print(sync.wait_each(xs.map(|x| sync.spawn(|| part(x))))) }

fn sort_in_task(xs: [int]) {
    let task = sync.spawn(|| {
        let mut own = xs
        own.sort_by(|a, b| part(a) < part(b))
        return own
    })
    print(task.wait())
}

fn retain_in_catch(xs: [int]) {
    let kept = sync.catch_panic(|| {
        let mut items = xs.map(|x| Item(n: x))
        items.retain(|i| part(i.n) > 2)
        return items.len()
    })
    print(kept.is_none())
}

fn main() {
    let xs = [1, 7]
    when os.args()[1] {
        "1" { chain_in_task(xs) }
        "2" { task_in_chain(xs) }
        "3" { sort_in_task(xs) }
        _ { retain_in_catch(xs) }
    }
}
"#;
    let cases = [
        ("1", "", "closure 1 in task 1 in chain_in_task\n     called by task 1 in chain_in_task"),
        ("2", "", "task 1 in closure 1 in task_in_chain"),
        ("3", "", "closure 1 in task 1 in sort_in_task\n     called by task 1 in sort_in_task"),
        ("4", "closed 1\nclosed 7\ntrue\n", "closure 2 in closure 1 in retain_in_catch\n     called by closure 1 in retain_in_catch"),
    ];
    for mode in ["--debug", "--release"] {
        for (which, printed, way) in cases {
            let out = kraken_with(&["run", mode], source, &["--", which]);
            let error = String::from_utf8_lossy(&out.stderr);
            assert_eq!(stdout(&out), printed, "{mode} {which}: {error}");
            let calls: Vec<&str> = error.lines().map(|line| line.split(" at main.kr").next().unwrap()).collect();
            let want = format!("     in part\n     called by {way}");
            assert!(calls.join("\n").contains(&want), "{mode} {which}: {error}");
        }
    }
}
