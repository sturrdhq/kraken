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

// One test, because `used` can't tell two programs apart that run at the same time.
#[test]
fn large_functions_and_nested_types_need_little() {
    let dir = std::env::temp_dir().join(format!("kraken_cost_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    // The first one needed 315 MB, and 35 MB now. The second one took three times as long with each level, 16 billion
    // instructions for 12 of them, and takes 30 million now.
    for (name, source) in [("values", many_values(1000)), ("nested", nested(14))] {
        let file = dir.join(format!("{name}.kr"));
        fs::write(&file, source).unwrap();
        let (before, _) = used();
        let out = Command::new(env!("CARGO_BIN_EXE_kraken")).arg("emit-c").arg(&file).output().unwrap();
        assert!(out.status.success(), "{name}: {}", String::from_utf8_lossy(&out.stderr));
        let (after, mb) = used();
        println!("{name}: {:.2} s, at most {mb} MB", after - before);
        assert!(mb < 120, "{name}: {mb} MB");
        assert!(after - before < 15.0, "{name}: {} s", after - before);
    }
    let _ = fs::remove_dir_all(&dir);
}
