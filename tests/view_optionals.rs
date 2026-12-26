//! A `&[T]` is a pointer and a length in C, and other pointers are only a pointer. So an optional `&[T]` is made
//! differently from other optional pointers, and each way to look into one has to know that. `kraken check` never
//! compiles the C code, so these programs run, and the tests compare what they print.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> TempDir {
        let path = std::env::temp_dir().join(format!("kraken_views_{name}_{}", std::process::id()));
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

/// The kinds of items: name | type | what they point at | two values | what to print of `it`, a pointer to one | what
/// that is for each value. The last ones are no `&[T]`, or have one behind another pointer or optional.
const ITEMS: &str = r#"
ints | &[int] | let a = [1, 2]; let b = [30, 40, 50] | &a | b[1..] | it.len(), it[0], sum(*it), *it | 2 1 3 [1, 2] | 2 40 90 [40, 50]
texts | &[str] | let a = [str("ada")]; let b = [str("obi"), str("eve")] | &a | &b | it.len(), it[0], *it | 1 ada ["ada"] | 2 obi ["obi", "eve"]
views | &[&[int]] | let c = [1, 2]; let d = [3]; let a: [&[int]] = [&c, &d]; let b: [&[int]] = [&d] | &a | &b | it.len(), it[0].len(), sum(it[0]), *it | 2 2 3 [[1, 2], [3]] | 1 1 3 [[3]]
bytes | &[u8] | let a = [1u8, 2u8]; let b = str("xyz") | &a | b.bytes() | it.len(), it[1] | 2 2 | 3 121
maybe | (&[int])? | let a = [1, 2] | &a | none | (*it).is_none(), size(it) | false 2 | true -1
text | &str | let a = str("ada"); let b = str("obi!") | a[0..2] | &b | it.len(), *it | 2 ad | 4 obi!
pointer | &int | let a = 5; let b = 6 | &a | &b | **it, *it | 5 5 | 6 6
to_list | &&[int] | let c = [1, 2]; let d = [3]; let a: &[int] = &c; let b: &[int] = &d | &a | &b | it.len(), sum(**it) | 2 3 | 1 3
int | int | | 4 | 5 | *it + 1 | 5 | 6
"#;

const HEAD: &str = r#"import "std/collections"
import { Deque, Pool } from "std/collections"

struct Holder[T] { name: int, value: T? }

fn place[T](held: &Holder[T]) -> &T? {
    let value = held.value else { return none }
    return value
}

fn place_mut[T](held: &mut Holder[T]) -> &mut T? {
    let value = &mut held.value else { return none }
    return value
}

fn or_other[T](held: &Holder[T], other: &T) -> &T { return held.value else other }

fn change[T](opt: &mut (T?) from new, new: T) {
    let slot = &mut *opt else { return }
    *slot = new
}

fn at[T](all: &[T?], i: usize) -> &T? {
    let value = all[i] else { return none }
    return value
}

fn sum(xs: &[int]) -> int {
    let mut all = 0
    for x in xs { all += x }
    return all
}

fn size(it: &((&[int])?)) -> int {
    let list = *it else { return -1 }
    return list.len() as int
}
"#;

/// The comment behind a line is what it prints: the first value, the second one, or a text.
const EACH: &str = r#"
fn look_NAME(label: &str, it: &(TYPE)) { print("NAME", label, SHOW) }

fn behind_NAME(label: &str, opt: &((TYPE)?)) {
    if *opt == none { print("NAME", label, "none"); return }
    let it = *opt else { return }
    look_NAME(label, &it)
}

fn all_NAME() {
    SETUP
    let mut pool: Pool[TYPE] = Pool.new()
    let x = pool.insert(FIRST)
    let y = pool.insert(SECOND)
    let it = pool.get(&x) else { return }
    look_NAME("pool.get", it) // 0
    look_NAME("pool.get else", pool.get(&y) else it) // 1
    for entry in pool.iter() {
        if entry.handle == x { look_NAME("pool.iter", entry.value) } // 0
    }
    let slot = pool.get_mut(&x) else { return }
    look_NAME("pool.get_mut", slot) // 0
    *slot = SECOND
    look_NAME("pool.get_mut again", slot) // 1
    let gone = pool.remove(&x) else { return }
    look_NAME("pool.remove", &gone) // 1

    let mut queue: Deque[TYPE] = Deque.new()
    queue.push_back(FIRST)
    queue.push_back(SECOND)
    let front = queue.front() else { return }
    look_NAME("deque.front", front) // 0
    let back = queue.back() else { return }
    look_NAME("deque.back", back) // 1
    let mut i = 0
    for item in queue.iter() {
        if i == 0 { look_NAME("deque.iter", item) } // 0
        i += 1
    }
    let first = queue.front_mut() else { return }
    look_NAME("deque.front_mut", first) // 0
    *first = SECOND
    let popped = queue.pop_front() else { return }
    look_NAME("deque.pop_front", &popped) // 1

    let start: TYPE = FIRST
    let mut held: Holder[TYPE] = Holder(name: 1, value: start)
    let inside = place(&held) else { return }
    look_NAME("generic", inside) // 0
    let other: TYPE = SECOND
    look_NAME("generic else", or_other(&held, &other)) // 0
    let within = place_mut(&mut held) else { return }
    look_NAME("generic &mut", within) // 0
    *within = SECOND
    let changed = place(&held) else { return }
    look_NAME("generic changed", changed) // 1
    let taken = held.value.take() else { return }
    look_NAME("take", &taken) // 1
    look_NAME("none else", or_other(&held, &other)) // 1

    let one: TYPE = FIRST
    let mut maybe: (TYPE)? = one
    behind_NAME("behind", &maybe) // 0
    let two: TYPE = SECOND
    change(&mut maybe, two)
    behind_NAME("behind &mut", &maybe) // 1

    let three: TYPE = FIRST
    let some: [(TYPE)?] = [none, three]
    let item = at(&some, 1) else { return }
    look_NAME("list", item) // 0
    if at(&some, 0).is_some() { print("wrong") }
}

struct Direct_NAME { name: int, value: (TYPE)? }
enum Choice_NAME { Nothing, Maybe(name: int, value: (TYPE)?) }

fn give_NAME(held: &Direct_NAME) -> (TYPE)? { return held.value }

fn give_or_fail_NAME(held: &Direct_NAME, fails_now: bool) -> (TYPE)? fails str {
    if fails_now { fail str("no") }
    return held.value
}

fn direct_NAME() {
    SETUP
    let one: TYPE = FIRST
    let two: TYPE = SECOND
    let mut held = Direct_NAME(name: 1, value: one)
    let inside = held.value else { return }
    look_NAME("field", &inside) // 0
    look_NAME("result", &(give_NAME(&held) else { return })) // 0
    let tried = give_or_fail_NAME(&held, false) else err { print(err); return }
    let got = tried else { return }
    look_NAME("tried", &got) // 0
    let slot = &mut held.value else { return }
    *slot = two
    let after = held.value else { return }
    look_NAME("&mut field", &after) // 1
    let same = held.value == Direct_NAME(name: 2, value: two).value
    let other = held.value == Direct_NAME(name: 2, value: none).value
    print("NAME", "equal", same, other) // = NAME equal true false

    let list: [(TYPE)?] = [none, one, two]
    let item = list[1] else { return }
    look_NAME("list item", &item) // 0
    for place in &list {
        if place.is_some() { behind_NAME("in a loop", &place) } // 0 1
    }
    let last = list.get(2) else { return }
    behind_NAME("list.get", last) // 1
    let fixed: [(TYPE)?; 2] = [one, none]
    let start = fixed[0] else { return }
    look_NAME("array", &start) // 0
    let map: [int: (TYPE)?] = [1: two, 2: none]
    let found = map.get(1) else { return }
    behind_NAME("map", found) // 1

    let choice = Choice_NAME.Maybe(name: 1, value: one)
    when &choice {
        Nothing {}
        Maybe(name, value) { behind_NAME("when", &value) } // 0
    }
    when held.value {
        none { print("wrong") }
        _ { print("NAME", "some", held.name) } // = NAME some 1
    }
    when &list[0] {
        none { print("NAME", "none", list.len()) } // = NAME none 3
        _ { print("wrong") }
    }
    let old = replace(&mut held.value, none)
    behind_NAME("replace", &old) // 1
    print("NAME", "gone", held.value.is_none(), old.is_some()) // = NAME gone true true
}
"#;

/// A program that uses these kinds of items, and what it prints.
fn program(items: &[&str]) -> (String, String) {
    let (mut src, mut want, mut calls) = (HEAD.to_string(), String::new(), String::new());
    for item in items {
        let parts: Vec<&str> = item.split(" |").map(str::trim).collect();
        let [name, ty, setup, first, second, show, shown @ ..] = &parts[..] else {
            panic!("{item}")
        };
        let each = EACH
            .replace("NAME", name)
            .replace("TYPE", ty)
            .replace("SETUP", setup);
        src += &each
            .replace("FIRST", first)
            .replace("SECOND", second)
            .replace("SHOW", show);
        calls += &format!("    all_{name}()\n    direct_{name}()\n");
        for (code, prints) in EACH.lines().filter_map(|line| line.split_once(" // ")) {
            if let Some(text) = prints.strip_prefix("= ") {
                want += &format!("{}\n", text.replace("NAME", name));
                continue;
            }
            let label = code.split('"').nth(1).unwrap();
            for which in prints.split(' ') {
                want += &format!(
                    "{name} {label} {}\n",
                    shown[which.parse::<usize>().unwrap()]
                );
            }
        }
    }
    src += &format!("\nfn main() {{\n{calls}}}\n");
    (src, want)
}

fn kraken(dir: &Path, args: &[&str]) -> Vec<u8> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_kraken"));
    let out = command.args(args).current_dir(dir).output().unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}

/// Builds the program in debug and in release, and with checks for each read and write outside its place.
fn runs_in_each_way(name: &str, src: &str, want: &str) {
    let dir = TempDir::new(name);
    let dir = &dir.0;
    fs::write(dir.join("main.kr"), src).unwrap();
    let checked = || {
        fs::write(dir.join("main.c"), kraken(dir, &["emit-c", "main.kr"])).unwrap();
        let mut clang = Command::new("clang");
        clang.args([
            "-std=c11",
            "-fwrapv",
            "-Wall",
            "-Wextra",
            "-Werror",
            "-O1",
            "-g",
            "-DKR_PLAIN_MALLOC",
        ]);
        clang.args(["-fsanitize=address,undefined", "-fno-sanitize-recover=all"]);
        clang.args(["main.c", "-lm", "-o", "checked"]);
        let out = clang.current_dir(dir).output().unwrap();
        assert!(
            out.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    std::thread::scope(|s| {
        s.spawn(|| kraken(dir, &["build", "main.kr", "-o", "debug"]));
        s.spawn(|| kraken(dir, &["build", "--release", "main.kr", "-o", "release"]));
        s.spawn(checked);
    });
    for way in ["debug", "release", "checked"] {
        let out = Command::new(dir.join(way)).output().unwrap();
        let errors = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{name}, {way}: {errors}");
        assert_eq!(String::from_utf8_lossy(&out.stdout), want, "{name}, {way}");
    }
}

#[test]
fn a_small_program_with_optional_views() {
    let (src, want) = program(&[ITEMS.trim().lines().next().unwrap()]);
    runs_in_each_way("small", &src, &want);
}

/// So many functions are compiled in parts, which has code of its own.
#[test]
fn a_large_program_with_every_kind_of_item() {
    let items: Vec<&str> = ITEMS.trim().lines().collect();
    let (src, want) = program(&items);
    runs_in_each_way("large", &src, &want);
}

/// Lists, arrays, maps, structs, trees and functions with a `&[T]` in them, and also a few optional ones.
#[test]
fn views_in_every_other_place() {
    let src = r#"import "std/collections"
import { BTreeMap } from "std/collections"

struct Row { cells: &[int], next: (&[int])? }
struct Pair[A, B] { a: A, b: B }

fn sum(xs: &[int]) -> int {
    let mut all = 0
    for x in xs { all += x }
    return all
}
fn longer(a: &[int], b: &[int]) -> &[int] from a, b { return if a.len() > b.len() { a } else { b } }
fn tail(xs: &[int]) -> &[int] fails str {
    if xs.is_empty() { fail str("empty") }
    return xs[1..]
}
fn first_or[T](xs: &[T], other: &T) -> &T { return xs.get(0) else other }
fn same[T](a: &T, b: &T) -> bool { return *a == *b }
fn copied[T](a: &T) -> T { return a.copy() }
fn set[T](place: &mut T from new, new: T) { *place = new }
fn behind(it: &&[int]) -> usize { return it.len() }
fn use_it(f: fn(&[int]) -> int, xs: &[int]) -> int { return f(xs) }
fn put(place: &mut (&[int]) from xs, xs: &[int]) { *place = xs }
fn grow(xs: &mut [int]) -> &[int] { xs.push(9); return xs }

fn main() {
    let a = [1, 2]
    let b = [3, 4, 5]
    let c = [1, 2]
    let va: &[int] = &a
    let vb: &[int] = &b
    let vc: &[int] = &c
    let mut all: [&[int]] = [&a, &b]
    print(all.contains(&vc), all.index_of(&vb) else 99, all == [vc, vb])
    all.push(&c)
    all.insert(0, b[2..])
    all.swap(0, 1)
    print(all, all.len(), all[1], all[1][0], all[0].len())
    print(all.pop() else &[], all.remove(0), all)
    all[0] = &a
    let row = &mut all[1]
    *row = a[1..]
    print(all, sum(all[1]))
    let fixed: [&[int]; 2] = [&a, &b]
    for xs in &fixed { print(xs.len(), xs, sum(xs)) }
    print(fixed[1], fixed.get(1) else &va)
    let mut map: [str: &[int]] = [str("a"): &a, str("b"): &b]
    print(map.get("a") else &vb, map.get("x") else &vb, map["b"].len(), map.contains("b"))
    let gone = map.remove("a") else { return }
    print(gone, map.len())
    for key, value in &map { print(key, value.len(), value) }
    let mut row1 = Row(cells: &a, next: b[1..])
    print(row1, row1.cells[1], row1.next else &[])
    row1.cells = &b
    row1.next = none
    print(row1.cells.len(), row1.next.is_none(), row1.next else a[..1])
    print(row1.next == none, Row(cells: &a, next: &b) == Row(cells: &c, next: &b))
    print(longer(&a, &b), tail(&b) else &[], sum(tail(&[]) else &a))
    print(first_or(&all, &vb), same(&va, &vc), same(&va, &vb), copied(&vb).len(), behind(&va))
    let mut xs: &[int] = &a
    set(&mut xs, &b)
    print(xs)
    put(&mut xs, &a)
    let old = replace(&mut xs, b[..1])
    print(xs, old, use_it(sum, old))
    let pair = Pair(a: va, b: all[..])
    print(pair.a.len(), pair.b.len(), pair)
    let mut tree: BTreeMap[int, &[int]] = BTreeMap.new()
    for i in 0..40 { let _ = tree.insert(i, if i % 2 == 0 { va } else { vb }) }
    let mut count = 0usize
    for entry in tree.iter() { count += entry.value.len() }
    print(count, tree.get(&7) else &va, tree.get(&70).is_none())
    let place = tree.get_mut(&7) else { return }
    *place = &a
    let least = tree.min() else { return }
    print(least.key, least.value)
    print(tree.remove(&7) else vb, tree.len())
    collections.sort_by(&mut all, by_length)
    print(all)
    let mut own = [1]
    print(grow(&mut own).len(), own)
    let maybe: [(&[int])?; 3] = [none, &a, b[1..]]
    print(maybe, maybe == [none, &c, b[1..]], maybe.contains(none), maybe.copy())
    let nested: [[&[int]]] = [[&a], [&b, &a]]
    print(nested, nested[1][0][2], nested.get(1) else &[])
}

fn by_length(a: &&[int], b: &&[int]) -> bool { return a.len() < b.len() }
"#;
    let want = r#"true 1 true
[[1, 2], [5], [3, 4, 5], [1, 2]] 4 [5] 5 2
[1, 2] [1, 2] [[5], [3, 4, 5]]
[[1, 2], [2]] 2
2 [1, 2] 3
3 [3, 4, 5] 12
[3, 4, 5] [3, 4, 5]
[1, 2] [3, 4, 5] 3 true
[1, 2] 1
b 3 [3, 4, 5]
Row(cells: [1, 2], next: [4, 5]) 2 [4, 5]
3 true [1]
true true
[3, 4, 5] [4, 5] 3
[1, 2] true false 3 2
[3, 4, 5]
[3] [1, 2] 3
2 2 Pair(a: [1, 2], b: [[1, 2], [2]])
100 [3, 4, 5] true
0 [1, 2]
[1, 2] 39
[[2], [1, 2]]
2 [1, 9]
[none, [1, 2], [4, 5]] true true [none, [1, 2], [4, 5]]
[[[1, 2]], [[3, 4, 5], [1, 2]]] 5 [[3, 4, 5], [1, 2]]
"#;
    runs_in_each_way("other", src, want);
}

/// The code for loops keeps pointers to the items of a list before it starts.
#[test]
fn loops_that_count_through_views() {
    let src = r#"fn by_index(xs: &&[int]) -> int {
    let mut all = 0
    for i in 0..xs.len() { all += xs[i] }
    return all
}

fn grid(rows: &[&[int]]) -> int {
    let mut all = 0
    for i in 0..rows.len() {
        for j in 0..rows[i].len() { all = all * 10 + rows[i][j] }
    }
    return all
}

fn point_all_at(rows: &mut [&[int]] from xs, xs: &[int]) {
    for i in 0..rows.len() { rows[i] = xs }
}

fn lengths(rows: &[(&[int])?]) -> [usize] {
    let mut all: [usize] = []
    let none_yet: [int] = []
    let mut i = 0usize
    while i < rows.len() {
        let row = rows[i] else none_yet[..]
        all.push(row.len())
        i += 1
    }
    return all
}

fn double(rows: &[&mut [int]]) -> int {
    let mut all = 0
    for i in 0..rows.len() {
        for j in 0..rows[i].len() { all += rows[i][j] * 2 }
    }
    return all
}

fn main() {
    let a = [1, 2]
    let b = [3, 4, 5]
    let mut c = [6, 7]
    let mut rows: [&[int]] = [&a, &b]
    print(by_index(&rows[1]), grid(&rows), lengths(&[none, &a, b[2..]]))
    point_all_at(&mut rows, b[1..])
    print(rows, grid(&rows), double(&[&mut c]))
    let fixed: [&[int]; 2] = [&b, &a]
    let mut all = 0
    for i in 0..2 {
        for j in 0..fixed[i].len() { all = all * 10 + fixed[i][j] }
    }
    print(all)
}
"#;
    let want = "12 12345 [0, 2, 1]\n[[4, 5], [4, 5]] 4545 26\n34512\n";
    runs_in_each_way("loops", src, want);
}

/// An optional of its own type is a pointer to memory of its own, and an optional view next to it isn't.
#[test]
fn views_in_a_type_that_contains_itself() {
    let src = r#"struct Node { v: &[int], o: (&[int])?, next: Node? }

fn look(node: &Node) -> &[int] {
    let next = node.next else { return node.v }
    let inside = next.o else { return next.v }
    return inside
}

fn main() {
    let a = [1, 2]
    let b = [3, 4, 5]
    let last = Node(v: &b, o: &a, next: none)
    let mut first = Node(v: &a, o: none, next: last)
    let same = first.copy()
    print(first, first == same, look(&first))
    let next = &mut first.next else { return }
    next.o = b[1..]
    print(look(&first), first == same)
    let place = &mut first.next else { return }
    place.o = none
    print(look(&first), same.next)
}
"#;
    let want = "Node(v: [1, 2], o: none, next: Node(v: [3, 4, 5], o: [1, 2], next: none)) true [1, 2]\n\
        [4, 5] false\n[3, 4, 5] Node(v: [3, 4, 5], o: [1, 2], next: none)\n";
    runs_in_each_way("node", src, want);
}

#[test]
fn tests_of_a_program_see_the_same() {
    let dir = TempDir::new("test");
    let src = r#"import "std/collections"

test "a view in a pool" {
    let list = [1, 2]
    let mut pool: collections.Pool[&[int]] = collections.Pool.new()
    let handle = pool.insert(&list)
    let found = pool.get(&handle) else { return }
    assert(found.len() == 2 && found[1] == 2)
}
"#;
    fs::write(dir.0.join("main.kr"), src).unwrap();
    kraken(&dir.0, &["test", "main.kr"]);
}
