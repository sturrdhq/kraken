//! How much memory and time the compiler needs for programs that made it use far too much of them.

use std::fmt::Write;
use std::fs;
use std::process::Command;

unsafe extern "C" {
    fn getrusage(who: i32, usage: *mut [i64; 18]) -> i32;
}

/// The seconds of processor time that all programs took which this test has started, and the most MB that one of them had.
fn used() -> (f64, i64) {
    let mut usage = [0; 18];
    let of_children = -1;
    assert_eq!(unsafe { getrusage(of_children, &mut usage) }, 0);
    // Seconds and microseconds in the program itself, the same in the system, and the memory.
    let [seconds, micros, _, _, memory, ..] = usage;
    let mb = if cfg!(target_os = "macos") { memory / 1_000_000 } else { memory / 1000 };
    // Only the lower half of the second number counts on macOS.
    (seconds as f64 + (micros as i32) as f64 / 1e6, mb)
}

/// `count` values that are made first and used last, with as many ifs in between.
fn many_values(count: usize) -> String {
    let mut s = "struct P {\n    a: int?\n    b: u8\n}\n\nfn make(n: int) -> P { return P(a: n % 3 == 0 ? none : n, b: 1) }\n\n".to_string();
    s += "fn run(n: int) -> int {\n    let mut sum = 0\n";
    for i in 0..count {
        writeln!(s, "    let p{i} = make(n + {i})").unwrap();
    }
    for i in 0..count {
        writeln!(s, "    if n > {i} {{ sum += {i} }}").unwrap();
    }
    for i in 0..count {
        writeln!(s, "    sum += (p{i}.a else 1) + p{i}.b as int").unwrap();
    }
    s + "    return sum\n}\n\nfn main() { print(run(7)) }\n"
}

/// Enums with three cases, and each holds the enum before.
fn nested(depth: usize) -> String {
    let mut s = "enum E0 { Z, N(int) }\n".to_string();
    let mut value = "E0.N(n)".to_string();
    for i in 1..=depth {
        let below = i - 1;
        writeln!(s, "enum E{i} {{ A(E{below}), B(E{below}), C(E{below}, u8) }}").unwrap();
        value = format!("E{i}.B({value})");
    }
    s + &format!("fn make(n: int) -> E{depth} {{ return {value} }}\nfn main() {{ print(make(1) == make(2)) }}\n")
}

/// Structs that all have lists of each other.
fn mutual(count: usize) -> String {
    let mut s = String::new();
    for i in 0..count {
        writeln!(s, "struct T{i} {{").unwrap();
        for field in 0..count {
            writeln!(s, "    f{field}: [T{field}]").unwrap();
        }
        s += "}\n";
    }
    let values: Vec<_> = (0..count).map(|field| format!("f{field}: []")).collect();
    s + &format!("fn main() {{\n    let x = T0({})\n    print(x.f0.len())\n}}\n", values.join(", "))
}

/// Pointers to pointers that go around in two loops. The checker didn't come to an end with this, and it has mistakes that it should find.
/// Divisions that each need the results of all before them, also by the numbers of a fixed list and in another function.
fn divisions(count: usize) -> String {
    let mut s = "fn part(n: int, d: int) -> int { return n / d }\n\n".to_string();
    s += "fn run(n: int) -> int {\n    let by = [2, 3, 5]\n    let mut a = 1\n";
    for i in 0..count {
        let place = i % 3;
        writeln!(s, "    a = n / (a * a + {})", i + 1).unwrap();
        writeln!(s, "    a = n / (a * a + by[{place}]) + a % by[{place}]").unwrap();
        writeln!(s, "    a = part(n, a * a + {})", i + 1).unwrap();
        writeln!(s, "    a = a / by[(n + {i}) as usize % 3] + 1000").unwrap();
    }
    s + "    return a\n}\n\nfn main() { print(run(7)) }\n"
}

const POINTERS_IN_LOOPS: &str = r#"
struct P { a: [int], b: int }
struct M { a: &mut [int], b: &mut [int] }
struct W { a: &mut M, b: [int] }
fn f(x: &mut &mut [int] from y, z, y: &mut P, z: &[int]) -> &[int] {
    let c: P = (*y).copy()
    let r: &[int] = &c.a
    return r
}
fn main() {
    let mut s: [int] = []
    let mut m: M = M(a: &mut s, b: &mut s)
    let mut mp: &mut M = &mut m
    let mut w: W = W(a: mp, b: [])
    let mut i: int = 2
    while i != 0 {
        let mut p: P = P(a: [], b: 1)
        let mut q: &mut P = &mut p
        while i != 0 {
            let mut t: &mut [int] = &mut q.a
            w.a.a = t
        }
        let mut x: &mut &mut [int] = &mut w.a.a
        let mut y: &mut &mut [int] = &mut w.a.a
        let mut z: &[int] = &*w.a.b
        let mut c: &[int] = f(y, q, z)
        let mut d: &[int] = f(x, &mut p, c)
    }
}
"#;

/// JSON that is written in a call inside of a call, and in a closure inside of a closure.
fn json_in_json(depth: usize) -> String {
    let (mut calls, mut closures) = ("[\"id\": 1, \"name\": \"x\"]".to_string(), "[\"id\": 1, \"name\": \"x\"]".to_string());
    for i in 0..depth {
        calls = format!("[\"a\": json.stringify(&{calls}), \"b\": {i}]");
        closures = format!("[\"a\": maybe(|x{i}| {closures}), \"b\": \"t\"]");
    }
    let head = "import { Json } from \"std/json\"\nimport \"std/json\"\n\nfn maybe[U](f: fn(int) -> U?) -> U? { return f(1) }\n\n";
    head.to_string()
        + &format!("fn main() {{\n    print(json.stringify(&{calls}).len())\n    let all: Json = {closures}\n    print(all)\n}}\n")
}

/// A few hundred objects in one value. All of it was one function in C, and clang needed 30 s for that.
fn large_json(count: usize) -> String {
    let one = |i: usize| format!("        [\"id\": {i}, \"name\": \"name {i}\", \"ok\": {}, \"tags\": [\"a{i}\", \"b\"]],\n", i.is_multiple_of(2));
    let all: String = (0..count).map(one).collect();
    format!("import {{ Json }} from \"std/json\"\n\nfn main() {{\n    let all: Json = [\n{all}    ]\n    print(all.to_text().len())\n}}\n")
}

// One test, because `used` can't tell two programs apart that run at the same time.
#[test]
fn large_functions_and_nested_types_need_little() {
    let dir = std::env::temp_dir().join(format!("kraken_cost_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    // The first one needed 315 MB, and 35 MB now. The second one took three times as long with each level, 16 billion
    // instructions for 12 of them, and takes 30 million now. The third one took more than 50 seconds with 12 structs. The
    // time for the divisions grew with the square of their length, to more than 77 seconds. The calls in the last one took twice
    // as long with each level.
    let programs = [
        ("values", many_values(1000), true, 15.0),
        ("nested", nested(14), true, 15.0),
        ("mutual", mutual(15), true, 1.0),
        ("pointers", POINTERS_IN_LOOPS.to_string(), false, 1.0),
        ("divisions", divisions(1500), true, 15.0),
        ("json_in_json", json_in_json(24), true, 2.0),
    ];
    for (name, source, is_right, limit) in programs {
        let file = dir.join(format!("{name}.kr"));
        fs::write(&file, source).unwrap();
        let (before, _) = used();
        let out = Command::new(env!("CARGO_BIN_EXE_kraken")).arg("emit-c").arg(&file).output().unwrap();
        assert_eq!(out.status.code(), Some(i32::from(!is_right)), "{name}: {}", String::from_utf8_lossy(&out.stderr));
        let (after, mb) = used();
        println!("{name}: {:.2} s, at most {mb} MB", after - before);
        assert!(mb < 120, "{name}: {mb} MB");
        assert!(after - before < limit, "{name}: {} s", after - before);
    }
    // The time of clang counts here. It is 2 s on a fast computer, and was 31 s.
    let file = dir.join("large_json.kr");
    fs::write(&file, large_json(400)).unwrap();
    let (before, _) = used();
    let mut kraken = Command::new(env!("CARGO_BIN_EXE_kraken"));
    let out = kraken.args(["build", "--release"]).arg(&file).arg("-o").arg(dir.join("large_json")).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let (after, _) = used();
    println!("large_json: {:.2} s", after - before);
    assert!(after - before < 20.0, "large_json: {} s", after - before);
    let _ = fs::remove_dir_all(&dir);
}
