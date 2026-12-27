//! A struct, an enum or a `T?` of only numbers starts without a value in C if the program writes it before it reads it.
//! Here clang fills those locals with junk, so a value that was never written would show in the output.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> TempDir {
        let path = std::env::temp_dir().join(format!("kraken_start_{name}_{}", std::process::id()));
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

/// The name of a program, its source, what it prints and its exit code, which is 1 after a crash that it caught.
const PROGRAMS: &[(&str, &str, &str, i32)] = &[
    ("ways", include_str!("start_values/ways.kr"), include_str!("start_values/ways.txt"), 1),
    ("results", include_str!("start_values/results.kr"), include_str!("start_values/results.txt"), 0),
    ("kinds", include_str!("sizes/kinds.kr"), include_str!("sizes/kinds.txt"), 0),
    ("cases", include_str!("sizes/cases.kr"), include_str!("sizes/cases.txt"), 0),
    ("edges", include_str!("sizes/edges.kr"), include_str!("sizes/edges.txt"), 0),
    ("none_in_map", include_str!("sizes/none_in_map.kr"), include_str!("sizes/none_in_map.txt"), 0),
];

fn c_code(dir: &Path, source: &str) -> String {
    fs::write(dir.join("main.kr"), source).unwrap();
    let mut kraken = Command::new(env!("CARGO_BIN_EXE_kraken"));
    let out = kraken.args(["emit-c", "main.kr"]).current_dir(dir).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

/// The locals of the C type `ty`, each as `v1` or `v1={0}`.
fn locals<'a>(c: &'a str, ty: &str) -> Vec<&'a str> {
    let start = format!("    KR_UNUSED {ty} ");
    c.lines().filter_map(|line| line.strip_prefix(&start)).flat_map(names).collect()
}

/// The names in `v1, v2={0};`, or nothing if this is another kind of line.
fn names(list: &str) -> Vec<&str> {
    let names: Vec<&str> = list.strip_suffix(';').unwrap_or("").split(", ").collect();
    let is_local = |name: &&str| {
        let number = name.strip_prefix('v').map(|rest| rest.strip_suffix("={0}").unwrap_or(rest));
        number.is_some_and(|number| number.parse::<u32>().is_ok())
    };
    if names.iter().all(is_local) { names } else { Vec::new() }
}

/// Fills each local that starts without a value with this byte, and says how many there are.
fn fill(c: &str, byte: u8) -> (String, usize) {
    let (mut filled, mut count) = (String::new(), 0);
    for line in c.lines() {
        filled += line;
        let list = line.strip_prefix("    KR_UNUSED ").and_then(|rest| rest.split_once(' ')).map_or("", |(_, list)| list);
        for name in names(list).iter().filter(|name| !name.ends_with("={0}")) {
            filled += &format!(" memset(&{name}, {byte}, sizeof {name});");
            count += 1;
        }
        filled += "\n";
    }
    (filled, count)
}

fn clang(dir: &Path, args: &[&str]) -> String {
    let flags = ["-std=c11", "-fwrapv", "-ffp-contract=off", "-fexceptions"];
    let out = Command::new("clang").args(flags).args(args).current_dir(dir).output().unwrap();
    let errors = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{errors}");
    errors
}

#[test]
fn no_program_reads_what_was_there_before() {
    std::thread::scope(|scope| {
        for (name, source, prints, code) in PROGRAMS {
            scope.spawn(move || {
                let dir = &TempDir::new(name).0;
                let c = c_code(dir, source);
                // As a `bool`, clang reads the first byte as false and the second one as true.
                for byte in [0xAA, 1] {
                    let (filled, count) = fill(&c, byte);
                    assert!(count > 0, "{name}");
                    fs::write(dir.join("main.c"), filled).unwrap();
                    clang(dir, &["-w", "-O1", "main.c", "-o", "main", "-lm", "-lpthread"]);
                    let out = Command::new(dir.join("main")).output().unwrap();
                    assert_eq!(String::from_utf8_lossy(&out.stdout), *prints, "{name} {byte}");
                    assert_eq!(out.status.code(), Some(*code), "{name} {byte}");
                }

                fs::write(dir.join("main.c"), c).unwrap();
                let ask = ["-Wuninitialized", "-Wsometimes-uninitialized", "-Wconditional-uninitialized"];
                let warnings = clang(dir, &[&ask[..], &["-fsyntax-only", "main.c"]].concat());
                // The locals of the program are v0, v1 and so on. The others are in the runtime.
                let is_of_the_program = |line: &&str| {
                    let name = line.split("variable '").nth(1).and_then(|rest| rest.split('\'').next());
                    name.is_some_and(|name| !names(&format!("{name};")).is_empty())
                };
                assert_eq!(warnings.lines().find(is_of_the_program), None, "{name}");
            });
        }
    });
}

#[test]
fn only_numbers_with_gaps_start_without_a_value() {
    let dir = &TempDir::new("types").0;
    let c = c_code(dir, include_str!("start_values/ways.kr"));
    let starts_empty = |ty: &str| {
        let found = locals(&c, ty);
        assert!(!found.is_empty(), "{ty}");
        found.iter().any(|name| !name.ends_with("={0}"))
    };
    for ty in ["KrS_Row", "KrOpt_i64", "KrE_Shape"] {
        assert!(starts_empty(ty), "{ty}");
    }
    // A text, a list or a reference in it, its own close, no gaps, or an array.
    for ty in ["KrS_Named", "KrS_Listed", "KrS_Lent", "KrS_Door", "KrE_Color", "KrE_Word", "KrArr_A4_O_i64"] {
        assert!(!starts_empty(ty), "{ty}");
    }
}

/// While nothing fails, a function does nothing for its errors. If the text of an error had its variable at the start of the
/// function, clang would write zeros into it each time.
#[test]
fn nothing_is_done_for_an_error_that_does_not_come() {
    let dir = TempDir::new("good_way");
    let c = c_code(&dir.0, include_str!("start_values/results.kr"));
    let step =
        c.split("\nKR_UNUSED static KrRes_i64__str kr_fn_step(int64_t v0) {\n").nth(1).expect("has the function");
    let step = step.split("\n}\n").next().unwrap();
    let start: Vec<&str> = step.lines().take_while(|line| line.starts_with("    KR_UNUSED ")).collect();
    let of_an_error = |line: &&&str| line.contains(" KrStr ") || line.contains("KrRes_i64__str");
    assert_eq!(start.iter().filter(of_an_error).count(), 0, "{step}");
    // The text is made in a function of its own, and the result for it in one piece.
    assert_eq!(step.matches("text__of").count(), 2, "{step}");
    assert_eq!(step.matches("    return (KrRes_i64__str){ .is_ok = false, .u = { .err = v").count(), 2, "{step}");
}
