//! Loops that read or write several bytes as one number get one check before the loop instead of one for each number.
//! They have to do the same as with a check for each: the same bytes, the same results, and a stop at the same number.

mod common;

use common::{Source, text};

/// The type of `at` and `end`, and a loop. `NEVER` is nothing, or a `continue` that never happens: with one, the loop is an
/// ordinary one.
const LOOPS: &[(&str, &str)] = &[
    ("usize", "while end - at >= 8 { NEVER data.write_u64_le(at, data.read_u64_le(at) ^ 0x1122_3344_5566_7788); at += 8 }"),
    ("int", "while end - at >= 8 { NEVER data.write_u64_le(at, data.read_u64_le(at) ^ 0x1122_3344_5566_7788); at += 8 }"),
    ("usize", "while at + 8 <= end { NEVER sum = sum * 31 ^ data.read_u32_be(at + 4) as u64 ^ data[at + 1] as u64; at += 8 }"),
    ("int", "while at + 8 <= end { NEVER sum = sum * 31 ^ data.read_u32_be(4 + at) as u64 ^ data[at + 1] as u64; at += 8 }"),
    ("usize", "while at + 4 <= data.len() { NEVER data.write_u32_be(at, data.read_u32_le(at)); at += 4 }"),
    ("int", "while data.len() as int - at >= 4 { NEVER data.write_u16_be(at + 2, data.read_u16_le(at)); at += 4 }"),
    ("usize", "while end - at >= 8 { NEVER sum = sum * 31 ^ data.read_u64_be(at); at += 3 }"),
    ("usize", "while end - at >= 4 { NEVER data.write_u32_le(at, other.read_u32_le(at) ^ data.read_u32_be(at)); at += 4 }"),
    // It reads 8 bytes, and the condition only says that 4 are there.
    ("int", "while end - at >= 4 { NEVER sum = sum * 31 ^ data.read_u64_le(at) ^ data.read_u16_le(at) as u64; at += 4 }"),
    ("int", "while at + 2 <= end { NEVER if data.read_u16_le(at) == 0x9470 { break }; if data[at] == 200 { return 77 }; at += 2 }"),
    ("int", "while end - at >= 4 { NEVER let part = f\"{data.read_u32_le(at)}\"; sum += part.len() as u64; at += 4 }"),
    ("int", "for k in 0..end { NEVER sum = sum * 31 ^ data.read_u32_le(at + k * 6 + 2) as u64 }"),
    ("int", "for k in at..end { NEVER sum = sum * 31 ^ data.read_u32_le(k * 4) as u64 }"),
    ("usize", "for k in 0..end { NEVER data.write_u16_be(at + 2 * k, k as u16) }"),
    ("usize", "for k in 0..end { NEVER sum = sum * 31 ^ data.read_u64_le(k * 8) ^ other.read_u16_be(k + 1) as u64 }"),
    ("usize", "for k in 0..data.len() / 4 { NEVER data.write_u32_le(k * 4, data.read_u32_be(k * 4)) }"),
];

const START: &str = r#"import "std/os"
import "std/sync"

fn full(len: int, more: int) -> [u8] {
    let mut bytes: [u8] = []
    for i in 0..len { bytes.push((i * 37 + more) as u8) }
    return bytes
}

fn shown(data: &[u8], sum: u64) -> str {
    let mut hash = sum
    for b in data { hash = hash.wrapping_mul(31) ^ b as u64 }
    return f"{hash} {data.len()}"
}

"#;

/// Next to the ends of the data and of the types. `end - at` and `at + 8` go wrong there.
const PLACES: [(&str, &str); 2] = [
    ("int", "0, 1, 3, 8, 21, 24, 25, 40, -1, -8, int.max, int.max - 1, int.max - 7, int.max - 8, int.min, int.min + 7"),
    ("usize", "0, 1, 3, 8, 21, 24, 25, 40, usize.max, usize.max - 1, usize.max - 7, usize.max - 8, usize.max / 2, usize.max / 2 + 1"),
];

fn program() -> String {
    let mut code = START.to_string();
    let mut calls = String::new();
    for (i, (ty, part)) in LOOPS.iter().enumerate() {
        for (name, never) in [("once", ""), ("each", "if never { continue };")] {
            code += &format!(
                "fn {name}{i}(data: &mut [u8], other: &[u8], from: {ty}, end: {ty}, never: bool) -> u64 {{\n    let mut sum = 5u64\n    \
                 let mut at = from\n    {}\n    if never {{ at = 0 }}\n    return sum.wrapping_add(at as u64)\n}}\n\n",
                part.replace("NEVER", never).replace("sum * 31", "sum.wrapping_mul(31)")
            );
        }
        let places = PLACES.iter().find(|(of, _)| of == ty).unwrap().1;
        let run = |name: &str| {
            format!(
                "sync.catch_panic(|| {{\n                let mut data = full(len, 0)\n                \
                 let sum = {name}{i}(&mut data, &full(30, 9), from, end, never)\n                return shown(&data, sum)\n            }})"
            )
        };
        calls += &format!(
            "    let places: [{ty}] = [{places}]\n    for len in [0, 7, 24, 40] {{\n        for from in &places {{ for end in &places {{\n            \
             let once = {}\n            let each = {}\n            if once != each {{ print(\"loop {i}:\", len, from, end, once, each) }}\n            \
             if once == none {{ stops += 1 }}\n        }} }}\n    }}\n",
            run("once"),
            run("each")
        );
    }
    code + &format!("fn main() {{\n    let never = os.args().len() > 5\n    let mut stops = 0\n{calls}    print(\"stops:\", stops)\n}}\n")
}

#[test]
fn one_check_before_a_loop_does_the_same_as_one_for_each_number() {
    let source = Source::new("number_loops", &program());
    let mut printed: Vec<String> = Vec::new();
    for mode in [&["run"][..], &["run", "--release"], &["run", "--release", "--overflow=check"]] {
        let out = source.kraken(mode);
        let stdout = text(&out.stdout);
        let stops = stdout.strip_prefix("stops: ").and_then(|stops| stops.trim().parse::<usize>().ok());
        assert!(stops.is_some_and(|stops| stops > 1000), "{mode:?}:\n{stdout}{}", text(&out.stderr));
        printed.push(stdout);
    }
    assert_eq!(printed[0], printed[1]);
}
