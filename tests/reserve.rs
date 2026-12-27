//! `reserve(n)` for lists, texts and maps: how often they move, and what happens if there is no memory. What it does, and
//! where it is refused, is in tests/programs/lists_run.txt and lists_refused.txt.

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
