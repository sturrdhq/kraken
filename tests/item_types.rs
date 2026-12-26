//! Everything in `std/sync` that takes or gives back an item, with each kind of item: `kraken check` never compiles
//! the C code, so only building and running these programs shows that the C types fit.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> TempDir {
        let path = std::env::temp_dir().join(format!("kraken_items_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        TempDir(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The kinds of items: name | type | two values | what to print of `it`, a pointer to one | what that is for each value.
const ITEMS: &str = r#"
ints | [int] | [1, 2, 3] | [4, 5] | it.len(), it[1], sum(it) | 3 2 6 | 2 5 9
text | str | str("ada") | str("obiora") | it, it.len() | ada 3 | obiora 6
int | int | 41 | 42 | *it + 1 | 42 | 43
byte | u8 | 4 as u8 | 5 as u8 | it | 4 | 5
float | f64 | 1.25 | 2.25 | *it * 2.0 | 2.5 | 4.5
bool | bool | true | false | it | true | false
char | char | 'a' | 'é' | it | a | é
bytes | [u8] | [1u8, 2u8] | [7u8] | it.len(), it[0] | 2 1 | 1 7
texts | [str] | [str("ada")] | [str("obi"), str("eve")] | it.len(), it[0] | 1 ada | 2 obi
lists | [[int]] | [[1, 2], [3]] | [[9]] | it.len(), sum(&it[0]) | 2 3 | 1 9
points | [Point] | [Point(x: 1, y: 2)] | [] | it.len() | 1 | 0
array | [int; 3] | [1, 2, 3] | [4, 5, 6] | it[2], sum(it) | 3 6 | 6 15
map | [str: int] | [str("a"): 1] | [:] | it.len() | 1 | 0
map_of_lists | [int: [int]] | [1: [1, 2]] | [2: [2], 3: [3]] | it.len() | 1 | 2
point | Point | Point(x: 1, y: 2) | Point(x: 3, y: 4) | it.x + it.y | 3 | 7
team | Team | Team(name: str("a"), sizes: [1, 2]) | Team(name: str("bc"), sizes: []) | it.name, it.sizes | a [1, 2] | bc []
shape | Shape | Shape.Circle(4) | Shape.Named(str("hi")) | number(it) | 4 | 2
node | Node | Node(value: 1, next: Node(value: 2, next: none)) | Node(value: 3, next: none) | it.value | 1 | 3
maybe_int | int? | 4 | none | *it == none | false | true
maybe_text | str? | str("a") | none | *it == none | false | true
maybe_list | [int]? | [1, 2] | none | *it == none | false | true
maybe_node | Node? | Node(value: 1, next: none) | none | *it == none | false | true
function | fn(int) -> int | twice | next | call(it) | 20 | 11
"#;

const HEAD: &str = r#"import "std/sync"
import { Channel, Mutex, Sender, Shared } from "std/sync"

struct Point { x: int, y: int }
struct Team { name: str, sizes: [int] }
struct Node { value: int, next: Node? }
enum Shape { Dot, Circle(r: int), Named(name: str) }

fn sum(xs: &[int]) -> int {
    let mut all = 0
    for x in xs { all += x }
    return all
}

fn number(shape: &Shape) -> int {
    when shape {
        Dot { return 0 }
        Circle(r) { return r }
        Named(name) { return name.len() as int }
    }
}

fn twice(a: int) -> int { return a * 2 }
fn next(a: int) -> int { return a + 1 }
fn call(f: &(fn(int) -> int)) -> int { return (*f)(10) }
"#;

const EACH: &str = r#"
fn first_NAME() -> TYPE { return FIRST }
fn second_NAME() -> TYPE { return SECOND }
fn look_NAME(label: &str, it: &(TYPE)) { print("NAME", label, SHOW) }

fn change_NAME(it: &mut (TYPE)) {
    look_NAME("update", it)
    *it = second_NAME()
}

fn change_to_NAME(it: &mut (TYPE), new: TYPE) { *it = new }

fn take_NAME(it: &mut (TYPE)) -> TYPE {
    look_NAME("inside", it)
    *it = second_NAME()
    return first_NAME()
}

fn trade_NAME(it: &mut (TYPE), new: TYPE) -> TYPE {
    *it = new
    return first_NAME()
}

fn send_both_NAME(jobs: Sender[TYPE]) {
    let _ = jobs.send(first_NAME())
    let _ = jobs.send(second_NAME())
}

fn send_NAME(it: TYPE, jobs: Sender[TYPE]) { let _ = jobs.send(it) }

fn send_shared_NAME(it: TYPE, shared: Shared[TYPE], jobs: Sender[TYPE]) {
    look_NAME("shared in a task", shared.get())
    let _ = jobs.send(it)
}

fn all_NAME() {
    let shared = sync.shared(first_NAME())
    look_NAME("shared", shared.get())
    let handle = shared.clone_handle()
    let it = handle.get()
    look_NAME("handle", it)

    let lock = sync.mutex(first_NAME())
    lock.update(change_NAME)
    lock.update_with(first_NAME(), change_to_NAME)
    let old = lock.with_lock(take_NAME)
    look_NAME("with_lock", &old)
    let traded = lock.with_lock_with(first_NAME(), trade_NAME)
    look_NAME("with_lock_with", &traded)
    lock.set(second_NAME())
    let swapped = lock.swap(first_NAME())
    look_NAME("swap", &swapped)

    let jobs: Channel[TYPE] = sync.channel(8)
    sync.spawn1(send_both_NAME, jobs.sender.clone_handle())
    let a = jobs.receiver.recv() else { return }
    look_NAME("recv", &a)
    let b = jobs.receiver.recv_timeout(60000) else { return }
    look_NAME("recv_timeout", &b)
    sync.spawn2(send_NAME, second_NAME(), jobs.sender.clone_handle())
    let c = jobs.receiver.recv() else { return }
    look_NAME("spawn2", &c)
    sync.spawn3(send_shared_NAME, first_NAME(), shared.clone_handle(), jobs.sender.clone_handle())
    let d = jobs.receiver.recv() else { return }
    look_NAME("spawn3", &d)
    jobs.sender.try_send(first_NAME()) else { return }
    jobs.sender.send_timeout(second_NAME(), 5) else { return }
    let e = jobs.receiver.try_recv() else { return }
    look_NAME("try_recv", &e)
}
"#;

/// Each line that `all_NAME` prints, and which of the two values it shows.
const LINES: &[(&str, usize)] = &[
    ("shared", 0),
    ("handle", 0),
    ("update", 0),
    ("inside", 0),
    ("with_lock", 0),
    ("with_lock_with", 0),
    ("swap", 1),
    ("recv", 0),
    ("recv_timeout", 1),
    ("spawn2", 1),
    ("shared in a task", 0),
    ("spawn3", 0),
    ("try_recv", 0),
];

/// A program that uses these kinds of items, and what it prints.
fn program(items: &[&str]) -> (String, String) {
    let (mut src, mut want, mut calls) = (HEAD.to_string(), String::new(), String::new());
    for item in items {
        let parts: Vec<&str> = item.split(" | ").collect();
        let [name, ty, first, second, show, shown @ ..] = &parts[..] else {
            panic!("{item}")
        };
        let each = EACH
            .replace("NAME", name)
            .replace("TYPE", ty)
            .replace("SHOW", show);
        src += &each.replace("FIRST", first).replace("SECOND", second);
        calls += &format!("    all_{name}()\n");
        for (label, which) in LINES {
            want += &format!("{name} {label} {}\n", shown[*which]);
        }
    }
    src += &format!("\nfn main() {{\n{calls}}}\n");
    (src, want)
}

fn build_and_run(name: &str, src: &str, want: &str, flags: &[&str]) {
    let dir = TempDir::new(name);
    let (file, program) = (dir.0.join("main.kr"), dir.0.join("main"));
    fs::write(&file, src).unwrap();
    let mut build = Command::new(env!("CARGO_BIN_EXE_kraken"));
    let out = build
        .arg("build")
        .arg(&file)
        .arg("-o")
        .arg(&program)
        .args(flags)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{name}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out = Command::new(&program).output().unwrap();
    assert!(
        out.status.success(),
        "{name}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), want, "{name}");
}

#[test]
fn small_programs_with_shared_items() {
    let items: Vec<&str> = ITEMS.trim().lines().take(2).collect();
    let (src, want) = program(&items);
    build_and_run("small", &src, &want, &[]);
}

/// So many functions are compiled in parts, which has code of its own.
#[test]
fn a_large_program_with_every_kind_of_item() {
    let items: Vec<&str> = ITEMS.trim().lines().collect();
    let (src, want) = program(&items);
    assert!(src.matches("\nfn ").count() > 200);
    std::thread::scope(|s| {
        s.spawn(|| build_and_run("large", &src, &want, &[]));
        s.spawn(|| build_and_run("large_release", &src, &want, &["--release"]));
    });
}

/// Pointers to lists that a function gets together with the value in a lock.
#[test]
fn lists_as_the_other_argument_of_a_lock() {
    let src = r#"import "std/sync"

fn add_all(all: &mut [int], more: &[int]) { all.extend(more) }
fn count(all: &mut [int], names: &[str]) -> usize { return all.len() * 10 + names.len() }
fn add_name(all: &mut [int], name: &str) { all.push(name.len() as int) }

fn main() {
    let lock = sync.mutex([1])
    let more = [2, 3, 4]
    let shared = sync.shared([5, 6])
    lock.update_with(&more, add_all)
    lock.update_with(more[1..], add_all)
    lock.update_with(shared.get(), add_all)
    lock.update_with("ada", add_name)
    print(lock.with_lock_with(&[str("a"), str("b")], count), lock.swap([]))
}
"#;
    build_and_run("arguments", src, "92 [1, 2, 3, 4, 3, 4, 5, 6, 3]\n", &[]);
}
