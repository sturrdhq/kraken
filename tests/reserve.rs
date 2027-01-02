//! `reserve(n)` for lists, texts and maps: how often they move, and what happens if there is no memory. What it does, and
//! where it is refused, is in tests/programs/lists_run.txt and lists_refused.txt. And the room that short JSON gets.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("kraken_reserve_{name}_{}", std::process::id()));
        fs::create_dir_all(&dir).expect("create the folder");
        Self(dir)
    }

    fn kraken(&self, how: &[&str], program: &str) -> Output {
        let file = self.0.join("program.kr");
        fs::write(&file, program).expect("write the program");
        Command::new(env!("CARGO_BIN_EXE_kraken")).args(how).arg(&file).output().expect("run kraken")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const STEPS: &str = r#"
fn begin() { print("begin") }

fn end(what: &str, n: usize) { print(what, n) }

fn main() {
    begin()
    let mut xs: [int] = []
    xs.reserve(100000)
    for i in 0..100000 { xs.push(i) }
    end("list, at once", xs.len())

    begin()
    let mut s = str("")
    s.reserve(100000)
    for _ in 0..100000 { s.push('a') }
    end("text, at once", s.len())

    // Each of these has 2, 3 or 4 bytes, and nothing is left at the end.
    begin()
    let mut s = str("")
    s.reserve(90000)
    for _ in 0..10000 {
        s.push('é')
        s.push('中')
        s.push('😀')
    }
    end("wide text, at once", s.len())

    begin()
    let mut m: [int: int] = [:]
    m.reserve(100000)
    for i in 0..100000 { m[i] = i }
    end("map, at once", m.len())

    begin()
    let mut xs: [int] = []
    for i in 0..100000 {
        xs.reserve(1)
        xs.push(i)
    }
    end("list, one by one", xs.len())

    begin()
    let mut s = str("")
    for _ in 0..100000 {
        s.reserve(1)
        s.push('a')
    }
    end("text, one by one", s.len())

    // It is nearly full, and each round leaves a removed slot.
    begin()
    let mut m: [int: int] = [:]
    for i in 0..57000 {
        m.reserve(1)
        m[i] = i
    }
    for i in 0..57000 {
        let _ = m.remove(i)
        m.reserve(1)
        m[57000 + i] = i
    }
    end("map, one by one", m.len())
}
"#;

/// The program made from this C code.
fn compiled(dir: &TempDir, name: &str, code: &str) -> PathBuf {
    let (file, program) = (dir.0.join(format!("{name}.c")), dir.0.join(name));
    fs::write(&file, code).expect("write the C code");
    let clang = Command::new("clang")
        .args(["-std=gnu11", "-fwrapv", "-fexceptions", "-w", "-O2", "-o"])
        .args([&program, &file])
        .arg("-lm")
        .output()
        .expect("run clang");
    assert!(clang.status.success(), "{}", String::from_utf8_lossy(&clang.stderr));
    program
}

/// Counts how often a list, a text or a map gets other memory.
#[test]
fn room_is_made_at_once_or_seldom() {
    let dir = TempDir::new("steps");
    let out = dir.kraken(&["emit-c"], STEPS);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let mut code = String::from_utf8(out.stdout).expect("C code");
    for (old, new) in [
        ("static inline void* kr_xrealloc(void* ptr, size_t old_size, size_t new_size) {\n", "    kr_moves++;\n"),
        ("static void* kr_map_table(size_t cap, size_t entry) {\n", "    kr_moves++;\n"),
        ("static void kr_fn_begin(void) {\n", "    kr_moves = 0;\n"),
    ] {
        assert!(code.contains(old), "{old}");
        code = code.replace(old, &format!("{old}{new}"));
    }
    let end = "static void kr_fn_end(KrStrView v0, size_t v1) {\n";
    assert_eq!(code.matches(end).count(), 1);
    code = code.replace(end, &format!("{end}    printf(\"%zu \", kr_moves);\n"));
    let program = compiled(&dir, "steps", &format!("#include <stddef.h>\nstatic size_t kr_moves;\n{code}"));
    let out = Command::new(&program).output().expect("run the program");
    let out = String::from_utf8(out.stdout).expect("text");
    let lines: Vec<&str> = out.lines().filter(|line| *line != "begin").collect();
    let moves = |what: &str| -> usize {
        let line = lines.iter().find(|line| line.contains(what)).expect("a line");
        line.split(' ').next().and_then(|n| n.parse().ok()).expect("a number")
    };
    for what in ["list, at once 100000", "text, at once 100000", "wide text, at once 90000", "map, at once 100000"] {
        assert_eq!(moves(what), 1, "{out}");
    }
    for what in ["list, one by one 100000", "text, one by one 100000", "map, one by one 57000"] {
        assert!(moves(what) <= 20, "{out}");
    }
}

const FIRST: &str = r#"
struct Pair { name: str, n: int }

fn end(what: &str, n: usize) { print(what, n) }

fn main() {
    let mut bytes: [u8] = []
    bytes.push(1)
    end("u8", bytes.len())
    let mut small: [u16] = []
    small.push(1)
    end("u16", small.len())
    let mut numbers: [int] = []
    for i in 0..4 { numbers.push(i) }
    end("int", numbers.len())
    numbers.push(4)
    end("int", numbers.len())
    let mut pairs: [Pair] = []
    for i in 0..4 { pairs.push(Pair(name: str("a"), n: i)) }
    end("Pair", pairs.len())
    let mut wide: [[int; 200]] = []
    wide.push([0; 200])
    end("wide", wide.len())
}
"#;

/// Most lists stay short. The first room is for 4 items, for more if they are small, and for 1 if they are large.
#[test]
fn the_first_push_makes_little_room() {
    let dir = TempDir::new("first");
    let out = dir.kraken(&["emit-c"], FIRST);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let mut code = String::from_utf8(out.stdout).expect("C code");
    let grow = "static inline void* kr_xrealloc(void* ptr, size_t old_size, size_t new_size) {\n";
    let end = "static void kr_fn_end(KrStrView v0, size_t v1) {\n";
    assert!(code.contains(grow) && code.contains(end));
    code = code.replace(grow, &format!("{grow}    kr_bytes = new_size;\n"));
    code = code.replace(end, &format!("{end}    printf(\"%zu \", kr_bytes);\n"));
    let program = compiled(&dir, "first", &format!("#include <stddef.h>\nstatic size_t kr_bytes;\n{code}"));
    let out = Command::new(&program).output().expect("run the program");
    let out = String::from_utf8(out.stdout).expect("text");
    let wanted = ["16 u8 1", "16 u16 1", "32 int 4", "64 int 5", "128 Pair 4", "1600 wide 1"];
    assert_eq!(out.lines().collect::<Vec<_>>(), wanted);
}

/// Every system refuses these sizes. For many smaller ones, macOS gives more memory than there is.
#[test]
fn too_much_room_ends_the_program_with_a_message() {
    let dir = TempDir::new("large");
    for (call, words) in [
        ("xs.reserve(5000000000000000000)", "5000000000000000000 more items\n  --> program.kr:6:16"),
        ("xs.reserve(18446744073709551615u64)", "18446744073709551615 more items\n  --> program.kr:6:16"),
        ("xs.reserve(340282366920938463463374607431768211455u128)", "18446744073709551615 more items\n  --> program.kr:6:16"),
        // 2^60 numbers of 8 bytes: less than the largest possible size, so the system says no.
        ("xs.reserve(900000000000000000)", "900000000000000000 more items\n  --> program.kr:6:16"),
        ("s.reserve(5000000000000000000)", "5000000000000000000 more bytes\n  --> program.kr:6:15"),
        ("m.reserve(5000000000000000000)", "5000000000000000000 more entries\n  --> program.kr:6:15"),
        ("m.reserve(100000000000000000)", "100000000000000000 more entries\n  --> program.kr:6:15"),
    ] {
        let program = format!(
            "fn main() {{\n    let mut xs = [1]\n    let mut s = str(\"a\")\n    let mut m = [1: 2]\n    print(xs.len(), s.len(), m.len())\n    {call}\n    print(\"after\", xs.len(), s.len(), m.len())\n}}\n"
        );
        let out = dir.kraken(&["run"], &program);
        let (shown, message) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert!(!out.status.success(), "{call}");
        assert!(!shown.contains("after"), "{call}: {shown}");
        let place = words.split("program.kr").nth(1).unwrap();
        assert!(message.contains(&format!("kraken panic: not enough memory for {}", words.split('\n').next().unwrap())), "{call}: {message}");
        assert!(message.contains(&format!("program.kr{place}\n")), "{call}: {message}");
    }
}

const ADDRESS: &str = "#include <stddef.h>\nstatic inline size_t address_of(const unsigned char *place) { return (size_t)place; }\n";

const PIECES: &str = r#"
import { Call } from "std/http"

extern "C" from "address.h" {
    fn address_of(place: *u8) -> usize
}

fn main() {
    let mut bytes: [u8] = []
    bytes.reserve(1000000)
    bytes.push(1)
    let first = address_of(&bytes)
    for i in 0..3 {
        let call = Call.put("http://127.0.0.1:1").body("text/plain", bytes)
        bytes = call.take_body()
        print(bytes, address_of(&bytes) == first)
        bytes.clear()
        while bytes.len() < 1000000 { bytes.push(i as u8) }
        print(bytes.len(), address_of(&bytes) == first)
        bytes.truncate(2)
    }
    print(Call.get("http://127.0.0.1:1").take_body(), Call.get("wrong address").take_body())
}
"#;

/// A program that sends many pieces fills the same list again and again.
#[test]
fn a_call_gives_its_list_back() {
    let dir = TempDir::new("pieces");
    fs::write(dir.0.join("address.h"), ADDRESS).expect("write the header");
    let out = dir.kraken(&["run"], PIECES);
    let text = String::from_utf8(out.stdout).expect("text");
    let wanted = "[1] true\n1000000 true\n[0, 0] true\n1000000 true\n[1, 1] true\n1000000 true\n[] []\n";
    assert_eq!(text, wanted, "{}", String::from_utf8_lossy(&out.stderr));
}

const SHORT_JSON: &str = r#"
import "std/json"
import { Json } from "std/json"

struct Id { id: int }

struct User { id: int, name: str }

struct Event { id: int, user: str, kind: str, ok: bool, at: int, ip: str }

struct Place { x: int, y: int }

struct Move { id: int, from_place: Place, to_place: Place, by: User }

struct Ten { a: int, b: int, c: int, d: int, e: int, f: int, g: int, h: int, i: int, j: int }

struct Tagged { id: int, tags: [str], points: [int] }

fn begin() { print("begin") }

fn end(what: &str, n: usize) { print(what, n) }

fn go[T](what: &str, value: &T) {
    begin()
    let text = json.stringify(value)
    end(what, text.len())
}

fn main() {
    go("number", &1)
    go("id", &Id(id: 1))
    go("numbers", &[1, 2, 3])
    let mut digits: [int] = []
    for i in 0..1000 { digits.push(i % 10) }
    go("digits", &digits)
    go("user", &User(id: 10000, name: str("Ada L")))
    let event = Event(
        id: 1000000,
        user: str("ada"),
        kind: str("login"),
        ok: true,
        at: 1798500000,
        ip: str("10.20.30.40"),
    )
    go("event", &event)
    let ada = User(id: 10005, name: str("Ada L"))
    go("move", &Move(id: 1, from_place: Place(x: 1, y: 2), to_place: Place(x: 30, y: 4), by: ada))
    go("ten", &Ten(a: 1, b: 2, c: 3, d: 4, e: 5, f: 600, g: 7000, h: 80000, i: 900000, j: 10))
    go(
        "tagged",
        &Tagged(id: 1, tags: [str("new"), str("open"), str("urgent")], points: [1, 20, 300, 4000]),
    )
    let any: Json = json.parse(&json.stringify(&event)) else { return }
    go("any", &any)
    let mut long = str("")
    for _ in 0..1000 { long.push('a') }
    go("long", &User(id: 1, name: long))
    go("text", &str("a short text"))
    go("floats", &[12.99, 0.5, -3.25])
    go("bools", &[true, false])
    go("letters", &["a", "b"])
    // A large text has the block that doubling gives, and keeps it.
    for _ in 0..19000 { digits.push(7) }
    go("large-digits", &digits)
    let mut lists = str("{")
    for i in 0..11 {
        if i > 0 { lists.push(',') }
        lists.push_str(f"\"list{i}\":[")
        for n in 0..1000 { lists.push_str(n > 0 ? ",123456" : "123456") }
        lists.push(']')
    }
    lists.push('}')
    let many: Json = json.parse(&lists) else { return }
    go("large-any", &many)
}
"#;

/// The text for a short value never has to grow, and it keeps no more memory than one that has grown: 16 bytes, or the next
/// power of two. Large texts grow as every other text does.
#[test]
fn short_json_gets_its_room_at_once() {
    let dir = TempDir::new("short_json");
    let out = dir.kraken(&["emit-c"], SHORT_JSON);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let mut code = String::from_utf8(out.stdout).expect("C code");
    for (old, new) in [
        ("static inline void kr_text_reserve(KrStr* b, size_t extra) {\n", "    kr_moves += extra > b->cap - b->len;\n"),
        ("static inline void* kr_xmalloc(size_t size) {\n", "    kr_bytes += size;\n"),
        ("static inline void kr_free(void* ptr, size_t size) {\n", "    kr_bytes -= size;\n"),
        ("    if (same_kind) {\n", "        kr_bytes += new_size - old_size;\n"),
        // A Mac moves pages of large blocks, which the lines above don't count.
        ("static inline void kr_text_fit_open(KrStr* b) {\n", "    if (b->cap >= 65536u) kr_bytes = b->cap;\n"),
        ("static void kr_text_shrink(KrStr* b) {\n", "    if (b->cap >= 65536u) kr_bytes = 0;\n"),
        ("static void kr_fn_begin(void) {\n", "    kr_moves = kr_bytes = 0;\n"),
        ("static void kr_fn_end(KrStrView v0, size_t v1) {\n", "    printf(\"%zu %zu \", kr_moves, kr_bytes);\n"),
    ] {
        assert!(code.contains(old), "{old}");
        code = code.replace(old, &format!("{old}{new}"));
    }
    let program = compiled(&dir, "short_json", &format!("#include <stddef.h>\nstatic size_t kr_moves, kr_bytes;\n{code}"));
    let out = Command::new(&program).output().expect("run the program");
    let out = String::from_utf8(out.stdout).expect("text");
    let lines: Vec<&str> = out.lines().filter(|line| *line != "begin").collect();
    assert_eq!(lines.len(), 17, "{out}");
    for line in lines {
        let [moves, bytes, what, len] = line.split(' ').collect::<Vec<_>>()[..] else { panic!("{line}") };
        let [moves, bytes, len] = [moves, bytes, len].map(|n| n.parse::<usize>().expect("a number"));
        if what.starts_with("large") {
            assert_eq!(bytes, len.next_power_of_two(), "{what}:\n{out}");
            continue;
        }
        // A text on its own needs room for the 8 bytes that are written behind it.
        let len = if what == "text" { len + 8 } else { len };
        assert_eq!(moves, 0, "{what} had to grow:\n{out}");
        assert!((len..=len.next_power_of_two().max(16)).contains(&bytes), "{what} keeps {bytes} bytes for {len}:\n{out}");
    }
}

const GROUPS: &str = r#"
fn small(t: &mut str, n: int, x: float) { t.push_str(f"{n},{x:.2} {n > 3} {'é'} {n as u8:03}") }

/// These need more than one group.
fn many(t: &mut str, n: int, x: float) {
    t.push_str(
        f"{n} {n} {n} {n} {n} {n} {n} {n} {n} {n} {n} {n} {n} {n} {n} {n} {n} {n} {n} {n} {n} {n} {n} {n} {n} {n} {x} {x} {x}.",
    )
}

fn main() {
    let mut wrong = 0
    let mut sum = 0
    for n in [0, 7, -9223372036854775807, 1234567] {
        let x = n as float * 0.37
        let mut one = str("")
        small(&mut one, n, x)
        let mut other = str("")
        many(&mut other, n, x)
        if !other.starts_with(&f"{n} {n} ") || !other.ends_with(&f" {n} {x} {x} {x}.") {
            wrong += 1
        }
        if one != f"{n},{x:.2} {n > 3} é {n as u8:03}" { wrong += 1 }
        for free in 0..700 {
            let mut t = str("")
            t.reserve(free)
            small(&mut t, n, x)
            if t != one { wrong += 1 }
            many(&mut t, n, x)
            if t.len() != one.len() + other.len() || !t.ends_with(&other) { wrong += 1 }
            sum += t.len() as int
        }
    }
    print(wrong, sum)
}
"#;

const WORDS: &str = r#"
fn bool_last(t: &mut str, n: int) { t.push_str(f",{n > 3}") }

fn char_last(t: &mut str, c: char) { t.push_str(f",{c}") }

fn main() {
    let filled = "................................"
    let mut wrong = 0
    for used in 0..32 {
        for room in used..40 {
            for n in [1, 9] {
                let mut t = str("")
                t.reserve(room)
                t.push_str(filled[..used])
                bool_last(&mut t, n)
                let word = if n > 3 { "true" } else { "false" }
                if t != f"{filled[..used]},{word}" { wrong += 1 }
            }
            for c in ['a', 'é', '€', '😀'] {
                let mut t = str("")
                t.reserve(room)
                t.push_str(filled[..used])
                char_last(&mut t, c)
                if t != f"{filled[..used]},{c}" { wrong += 1 }
            }
        }
    }
    print(wrong)
}
"#;

/// `true`, `false` and a letter go straight into a text that has only room for the longest of them.
#[test]
fn words_and_letters_are_added_with_any_room() {
    let dir = TempDir::new("words");
    for how in ["--debug", "--release"] {
        let out = dir.kraken(&["run", how], WORDS);
        assert!(out.status.success(), "{how}: {}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(String::from_utf8_lossy(&out.stdout), "0\n", "{how}");
    }
}

/// Numbers go straight into a text that has room for the largest ones, and over the stack into one that hasn't. The result is
/// the same with each amount of room.
#[test]
fn numbers_are_added_with_any_room() {
    let dir = TempDir::new("groups");
    for how in ["--debug", "--release"] {
        let out = dir.kraken(&["run", how], GROUPS);
        assert!(out.status.success(), "{how}: {}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(String::from_utf8_lossy(&out.stdout), "0 770700\n", "{how}");
    }
}

const SHORT_NUMBERS: &str = r#"
fn alone(t: &mut str, a: int) { t.push_str(f"{a}") }

fn one(t: &mut str, a: int) { t.push_str(f"<{a}>") }

fn small(t: &mut str, a: i8, b: u32) { t.push_str(f"{a}/{b}") }

fn three(t: &mut str, a: int, b: u64, c: int) { t.push_str(f"[{a},{b},{c}]") }

fn four(t: &mut str, a: int) { t.push_str(f"{a} {a} {a} {a}") }

fn main() {
    let filled = "................................................................................"
    let mut wrong = 0
    let mut sum = 0
    let limits = [
        0, 9, 10, 99, 9999999, 10000000, 67108863, 67108864, 99999999, 100000000,
        9223372036854775807,
    ]
    for limit in limits {
        for n in [limit, -limit] {
            let size = if n < 0 { 0 - n } else { n }
            let b = size as u64
            let few = (n % 100) as i8
            let half = (size % 4294967296) as u32
            let made = [
                f"{n}",
                f"<{n}>",
                f"{few}/{half}",
                f"[{n},{b},7]",
                f"[7,{b},{n}]",
                f"{n} {n} {n} {n}",
            ]
            for used in 0..80 {
                for kind in 0..6 {
                    let mut t = str("")
                    t.reserve(80)
                    t.push_str(filled[..used])
                    if kind == 0 { alone(&mut t, n) }
                    if kind == 1 { one(&mut t, n) }
                    if kind == 2 { small(&mut t, few, half) }
                    if kind == 3 { three(&mut t, n, b, 7) }
                    if kind == 4 { three(&mut t, 7, b, n) }
                    if kind == 5 { four(&mut t, n) }
                    if t != f"{filled[..used]}{made[kind]}" { wrong += 1 }
                    sum += t.len() as int
                }
            }
        }
    }
    print(wrong, sum)
}
"#;

/// A few whole numbers with at most 8 digits also go straight into a text that has only room for those.
#[test]
fn short_numbers_are_added_with_any_room() {
    let dir = TempDir::new("short-numbers");
    for how in ["--debug", "--release"] {
        let out = dir.kraken(&["run", how], SHORT_NUMBERS);
        assert!(out.status.success(), "{how}: {}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(String::from_utf8_lossy(&out.stdout), "0 582080\n", "{how}");
    }
}
