//! A release build compares a text with a fixed one of up to 32 bytes without a call (`kr_same_bytes`). Here every single
//! byte differs once, for each length.

use std::fmt::Write;
use std::process::Command;
use std::{env, fs, process};

const LONGEST: usize = 40;

#[test]
fn every_byte_of_a_fixed_text_counts() {
    let mut src = String::new();
    let mut main = String::from("fn main() {\n    let mut wrong = 0\n    let mut right = 0\n");
    for len in 1..=LONGEST {
        let text: String = ('a'..='z').cycle().skip(len).take(len).collect();
        writeln!(
            src,
            "fn is_{len}(x: &str) -> bool {{ return x == \"{text}\" }}\n\
             fn starts_{len}(x: &str) -> bool {{ return x.starts_with(\"{text}\") }}\n\
             fn ends_{len}(x: &str) -> bool {{ return x.ends_with(\"{text}\") }}\n\
             fn left_{len}(x: &str) -> &str {{ return x.strip_prefix(\"{text}\") else \"?\" }}\n\
             fn when_{len}(x: &str) -> bool {{ return when x {{ \"{text}\" {{ true }} _ {{ false }} }} }}"
        )
        .unwrap();
        writeln!(
            main,
            "    for at in 0..{len}usize {{\n\
             \x20       let other = changed(\"{text}\", at)\n\
             \x20       let before = f\"-{{other}}\"\n\
             \x20       let after = f\"{{other}}-\"\n\
             \x20       if is_{len}(&other) || starts_{len}(&after) || ends_{len}(&before) || when_{len}(&other) {{ wrong += 1 }}\n\
             \x20       if left_{len}(&after) != \"?\" {{ wrong += 1 }}\n\
             \x20   }}\n\
             \x20   let same = str(\"{text}\")\n\
             \x20   if is_{len}(&same) && starts_{len}(&f\"{{same}}-\") && ends_{len}(&f\"-{{same}}\") && when_{len}(&same) && left_{len}(&f\"{{same}}-\") == \"-\" {{ right += 1 }}"
        )
        .unwrap();
    }
    src.push_str(
        "fn changed(text: &str, at: usize) -> str {\n    let mut out = str(\"\")\n    let mut i = 0usize\n    for c in text {\n\
         \x20       out.push(i == at ? 'A' : c)\n        i += 1\n    }\n    return out\n}\n",
    );
    write!(src, "{main}    print(wrong, right)\n}}\n").unwrap();
    let dir = env::temp_dir().join(format!("kraken_fixed_texts_{}", process::id()));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("main.kr");
    fs::write(&file, src).unwrap();
    for mode in ["--debug", "--release"] {
        let out = Command::new(env!("CARGO_BIN_EXE_kraken")).arg("run").arg(mode).arg(&file).output().unwrap();
        let (text, errors) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        assert_eq!(text, format!("0 {LONGEST}\n"), "{mode}: {errors}");
    }
    fs::remove_dir_all(&dir).unwrap();
}
