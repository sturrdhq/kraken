//! `.copy()` of a list: one allocation of the right size, and a single `memcpy` if the items own no memory.
//! Every program runs as a release and a debug build, with the checks of ASan and UBSan, and with a check of
//! the size of everything that is freed.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

/// A folder for one test, which is removed at the end.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Folder {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let path = env::temp_dir().join(format!("kraken_list_copy_{}_{count}", std::process::id()));
        fs::create_dir_all(&path).expect("creates the folder");
        Folder(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn kraken(folder: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_kraken")).args(args).current_dir(folder).output().expect("starts")
}

/// What a program prints. Stops the test if anything is on the error output, where UBSan writes.
fn printed(what: &str, output: Output) -> String {
    let err = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success() && err.is_empty(), "{what}: {}\n{err}", output.status);
    String::from_utf8(output.stdout).expect("is UTF-8")
}

/// Runs a program in all four ways, and returns its C code.
fn check(program: &str, expected: &str) -> String {
    let folder = Folder::new();
    fs::write(folder.0.join("main.kr"), program).expect("writes the program");
    for build in ["--release", "--debug"] {
        assert_eq!(printed(build, kraken(&folder.0, &["run", build, "main.kr"])), expected, "{build}");
    }
    let c = printed("emit-c", kraken(&folder.0, &["emit-c", "main.kr"]));
    fs::write(folder.0.join("main.c"), &c).expect("writes the C code");
    let ways: [(&str, &[&str]); 2] = [
        ("sanitized", &["-O1", "-g", "-fsanitize=address,undefined", "-fno-sanitize-recover=undefined"]),
        ("sizes", &["-O2", "-DKR_CHECK_ALLOC_SIZE"]),
    ];
    for (name, flags) in ways {
        let program = folder.0.join(name);
        let mut clang = Command::new("clang");
        clang.args(["-std=c11", "-fwrapv", "-Wall", "-Wextra", "-Werror", "main.c", "-lm", "-o", name]);
        printed("clang", clang.args(flags).current_dir(&folder.0).output().expect("starts clang"));
        // Only Linux can find memory that is never freed.
        let leaks = format!("detect_leaks={}", u8::from(cfg!(target_os = "linux")));
        let output = Command::new(program).env("ASAN_OPTIONS", leaks).output().expect("starts");
        assert_eq!(printed(name, output), expected, "{name}");
    }
    c
}

/// The C function that copies this kind of list.
fn copy_of<'a>(c: &'a str, list: &str) -> &'a str {
    let start = c.find(&format!(" kr_clone_{list}(KrList_")).expect("the function is there");
    // The first place can be the declaration, which ends with `;`.
    let start = match c[start..].find([';', '{']).map(|at| c.as_bytes()[start + at]) {
        Some(b';') => start + 1 + c[start + 1..].find(&format!(" kr_clone_{list}(KrList_")).expect("has a body"),
        _ => start,
    };
    &c[start..start + c[start..].find("\n}").expect("ends")]
}

#[test]
fn items_without_memory_of_their_own() {
    let program = r#"
struct Point {
    x: int
    y: u8
}

enum Color {
    Red
    Mix(u8, u8)
}

fn double(x: int) -> int { return x * 2 }

fn main() {
    let none_yet: [u8] = []
    let mut bytes = none_yet.copy()
    print(bytes.len(), bytes == none_yet)
    bytes.push(7u8)
    print(bytes, none_yet.len())

    let nothing: [int] = []
    print(nothing.copy().len())
    let mut ints = [1, 2, 3]
    let mut same = ints.copy()
    ints[0] = 10
    same.push(4)
    same[1] = 20
    print(ints, same)

    let mut many: [u8] = []
    for i in 0..100000 { many.push((i % 251) as u8) }
    let mut all = many.copy()
    print(all == many, all.len(), all[99999])
    all.push(1u8)
    many.clear()
    print(all.len(), many.len(), all[250])

    let points = [Point(x: 1, y: 2u8), Point(x: 3, y: 4u8)]
    let mut moved = points.copy()
    moved[1].x = 30
    print(points[1].x, moved[1].x, moved[1].y, moved.len())

    let colors = [Color.Red, Color.Mix(1u8, 2u8)]
    print(colors.copy() == colors)
    let maybe: [int?] = [1, none, 3]
    print(maybe.copy() == maybe)
    let rows = [[1, 2], [3, 4]]
    let fixed: [[int; 2]; 2] = [[1, 2], [3, 4]]
    let mut lists: [[int; 2]] = []
    for row in fixed { lists.push(row) }
    let lines = lists.copy()
    print(lines == lists, rows.len())
    let names = ["a", "b"]
    print(names.copy())
    let calls: [fn(int) -> int] = [double]
    print(calls.copy()[0](21))
}
"#;
    let c = check(
        program,
        r#"0 true
[7] 0
0
[10, 2, 3] [1, 20, 3, 4]
true 100000 101
100001 0 250
3 30 4 2
true
true
true 2
["a", "b"]
42
"#,
    );
    for list in ["L_u8", "L_i64"] {
        let copy = copy_of(&c, list);
        assert!(copy.contains("memcpy(out.data, v.data, v.len * sizeof("), "{copy}");
        assert!(!copy.contains("for ("), "{copy}");
    }
}

#[test]
fn items_with_memory_of_their_own() {
    let program = r#"
struct User {
    name: str
    tags: [str]
}

enum Part {
    Text(str)
    Many([int])
    Nothing
}

struct Tree {
    name: str
    below: [Tree]
}

fn main() {
    let nobody: [str] = []
    let mut names = nobody.copy()
    print(names.len())
    names.push(str("Ada"))
    names.push(str("Grace"))
    let mut others = names.copy()
    others[0].push_str("!")
    others.push(str("Alan"))
    print(names, others)

    let empty: [[int]] = []
    print(empty.copy().len())
    let mut rows = [[1, 2], [], [3]]
    let mut more = rows.copy()
    more[1].push(9)
    more[0][0] = 100
    rows.push([4])
    print(rows, more)

    let mut users = [User(name: str("Ada"), tags: [str("a"), str("b")])]
    let kept = users.copy()
    users[0].tags.clear()
    users[0].name.push_str("?")
    print(kept[0].name, kept[0].tags, users[0].name, users[0].tags.len())

    let parts = [Part.Text(str("x")), Part.Many([1, 2]), Part.Nothing]
    print(parts.copy() == parts)
    let maybe: [str?] = [str("one"), none]
    print(maybe.copy() == maybe)
    let mut counts: [str: int] = [:]
    counts[str("k")] = 5
    let tables = [counts]
    print(tables.copy()[0]["k"])
    let trees = [Tree(name: str("top"), below: [Tree(name: str("leaf"), below: [])])]
    print(trees.copy()[0].below[0].name)

    let mut words: [str] = []
    for i in 0..1000 { words.push(f"word {i}") }
    let copies = words.copy()
    words.clear()
    print(copies.len(), copies[999])
}
"#;
    let c = check(
        program,
        r#"0
["Ada", "Grace"] ["Ada!", "Grace", "Alan"]
0
[[1, 2], [], [3], [4]] [[100, 2], [9], [3]]
Ada ["a", "b"] Ada? 0
true
true
5
leaf
1000 word 999
"#,
    );
    let copy = copy_of(&c, "L_str");
    assert!(copy.contains("out.data[i] = kr_str_clone(v.data[i]);"), "{copy}");
    assert!(!copy.contains("_push("), "{copy}");
}

/// A copy has no room to spare, so the next item has to make some.
#[test]
fn a_copy_grows_like_any_other_list() {
    let program = r#"
fn main() {
    let mut total = 0
    for size in 0..40 {
        let mut list: [int] = []
        for i in 0..size { list.push(i) }
        let mut copy = list.copy()
        for i in 0..20 { copy.push(100 + i) }
        copy.insert(0, 7)
        let _ = copy.remove(0)
        total += copy.len() as int
        if copy[size] != 100 { print("wrong at", size) }
        copy.append(list)
        if copy.len() as int != size * 2 + 20 { print("wrong length at", size) }
    }
    print(total)
}
"#;
    check(program, "1580\n");
}
