//! A release build compares a text with a fixed one of up to 32 bytes without a call (`kr_same_fixed`). Here every single
//! byte differs once, for each length.

use std::fmt::Write;
use std::process::Command;
use std::{env, fs, process};

const LONGEST: usize = 40;

/// The program, with `more` functions that do nothing here.
fn program(more: usize) -> String {
    let mut src = String::from(
        "fn changed(text: &str, at: usize) -> str {
    let mut out = str(\"\")
    let mut i = 0usize
    for c in text {
        out.push(i == at ? 'A' : c)
        i += 1
    }
    return out
}
",
    );
    let mut main = String::from("fn main() {\n    let mut wrong = 0\n    let mut right = 0\n    let mut sum = 0\n");
    for len in 1..=LONGEST {
        let text: String = ('a'..='z').cycle().skip(len).take(len).collect();
        // Each way to compare is one bit.
        writeln!(
            src,
            "fn same_{len}(x: &str) -> int {{
    let before = f\"-{{x}}\"
    let after = f\"{{x}}-\"
    let mut found = x == \"{text}\" ? 1 : 0
    if \"{text}\" == x {{ found += 2 }}
    if after.starts_with(\"{text}\") {{ found += 4 }}
    if before.ends_with(\"{text}\") {{ found += 8 }}
    if let rest = after.strip_prefix(\"{text}\") {{ found += rest == \"-\" ? 16 : 1000 }}
    if let rest = before.strip_suffix(\"{text}\") {{ found += rest == \"-\" ? 32 : 1000 }}
    return found + when x {{
        \"{text}\" {{ 64 }}
        _ {{ 0 }}
    }}
}}"
        )
        .unwrap();
        writeln!(
            main,
            "    for at in 0..{len}usize {{ wrong += same_{len}(&changed(\"{text}\", at)) }}
    if same_{len}(\"{text}\") == 127 {{ right += 1 }}"
        )
        .unwrap();
    }
    for n in 0..more {
        writeln!(src, "fn more_{n}(x: int) -> int {{ return x ^ {n} }}").unwrap();
        writeln!(main, "    sum += more_{n}(right)").unwrap();
    }
    write!(src, "{main}    print(wrong, right, sum >= 0)\n}}\n").unwrap();
    src
}

#[test]
fn every_byte_of_a_fixed_text_counts() {
    let dir = env::temp_dir().join(format!("kraken_fixed_texts_{}", process::id()));
    fs::create_dir_all(&dir).unwrap();
    // A program with 60 functions or more is built in parts, and these have a copy of the runtime's functions.
    for (name, more) in [("small", 0), ("large", 60)] {
        let file = dir.join(format!("{name}.kr"));
        fs::write(&file, program(more)).unwrap();
        for mode in ["--debug", "--release"] {
            let out = Command::new(env!("CARGO_BIN_EXE_kraken")).arg("run").arg(mode).arg(&file).output().unwrap();
            let (text, errors) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            assert_eq!(text, format!("0 {LONGEST} true\n"), "{name} {mode}: {errors}");
        }
    }
    fs::remove_dir_all(&dir).unwrap();
}
