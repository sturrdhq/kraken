//! Constants of C: their values come from the header, in every build.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

const HEADER: &str = include_str!("c_structs/constants.h");
/// Constants of every type, in every place where a constant can be.
const PROGRAM: &str = include_str!("c_structs/constants.kr");
const PROGRAM_OUT: &str = include_str!("c_structs/constants.txt");
const LIMITS: &str = include_str!("c_structs/limits.kr");
const WRONG: &str = include_str!("c_structs/wrong_constants.kr");
const WRONG_OUT: &str = include_str!("c_structs/wrong_constants.txt");

/// A new folder with programs, which is removed at the end.
struct Folder(PathBuf);

impl Folder {
    fn new(files: &[(&str, &str)]) -> Self {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let folder = Self(env::temp_dir().join(format!("kraken_c_structs_{}_{count}", std::process::id())));
        fs::create_dir_all(&folder.0).expect("a new folder");
        files.iter().for_each(|(path, text)| folder.write(path, text));
        folder
    }

    fn write(&self, path: &str, text: &str) {
        fs::write(self.0.join(path), text).expect("a new file");
    }

    fn kraken(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_kraken"))
            .args(args)
            .current_dir(&self.0)
            .env("XDG_CACHE_HOME", self.0.join("cache"))
            .output()
            .expect("kraken runs")
    }

    fn run(&self, args: &[&str]) -> String {
        let out = self.kraken(args);
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        text(&out.stdout)
    }

    /// What a build that has to fail writes about it.
    fn error(&self, args: &[&str]) -> String {
        let out = self.kraken(args);
        assert_eq!(out.status.code(), Some(1), "{}", String::from_utf8_lossy(&out.stderr));
        text(&out.stderr)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Without the spaces at the ends of lines.
fn text(bytes: &[u8]) -> String {
    let text = String::from_utf8(bytes.to_vec()).expect("UTF-8");
    text.lines().map(|line| format!("{}\n", line.trim_end())).collect()
}

/// With so many functions that the program is compiled in parts.
fn with_more_functions(program: &str) -> String {
    let mut src = program.replace("fn main() {\n", "fn main() {\n    if more_0(1) != 1 { print(all()) }\n");
    (0..70).for_each(|i| src += &format!("fn more_{i}(n: int) -> int {{ return n * {i} + 1 }}\n"));
    let all: Vec<String> = (0..70).map(|i| format!("more_{i}(2)")).collect();
    src + &format!("fn all() -> int {{ return {} }}\n", all.join(" + "))
}

#[test]
fn constants_have_the_values_of_the_header() {
    let folder = Folder::new(&[("constants.h", HEADER), ("limits.kr", LIMITS), ("main.kr", PROGRAM)]);
    folder.write("parts.kr", &with_more_functions(PROGRAM));
    std::thread::scope(|scope| {
        for args in [["run", "--debug", "main.kr"], ["run", "--release", "main.kr"], ["run", "--release", "parts.kr"]] {
            let folder = &folder;
            scope.spawn(move || assert_eq!(folder.run(&args), PROGRAM_OUT, "{args:?}"));
        }
    });
    assert!(!folder.run(&["lint", "main.kr"]).contains("never used"));
}

#[test]
fn all_wrong_constants_are_named_at_once() {
    let folder = Folder::new(&[("constants.h", HEADER), ("main.kr", WRONG)]);
    assert_eq!(folder.error(&["build", "main.kr"]), WRONG_OUT);
    let json = folder.kraken(&["build", "--error-format=json", "main.kr"]);
    let json = text(&json.stdout) + &text(&json.stderr);
    assert!(json.contains(r#""code":"c-declaration""#) && json.contains(r#""line":2,"column":17"#), "{json}");
    // `check` doesn't need a C compiler or the header.
    fs::remove_file(folder.0.join("constants.h")).expect("the header is there");
    folder.run(&["check", "main.kr"]);
}

/// The numbers are in the program, so an old one would stay wrong.
#[test]
fn a_new_value_in_the_header_is_seen() {
    let program = r#"extern "C" from "size.h" {
    const SIZE: i32
}

fn main() {
    let xs = [SIZE; 2]
    print(xs, when 8i32 { SIZE { "same" } _ { "other" } })
}
"#;
    let folder = Folder::new(&[("main.kr", program), ("size.h", "#include \"inner.h\"\n#define SIZE (INNER * 2)\n")]);
    let run = || folder.run(&["run", "main.kr"]);
    folder.write("inner.h", "#define INNER 4\n");
    assert_eq!(run(), "[8, 8] same\n");
    assert_eq!(run(), "[8, 8] same\n");
    folder.write("inner.h", "#define INNER 5\n");
    assert_eq!(run(), "[10, 10] other\n");
    fs::remove_file(folder.0.join("inner.h")).expect("the header is there");
    let error = folder.error(&["build", "main.kr"]);
    assert!(error.contains("'inner.h' file not found"), "{error}");
}

/// A header can give other values in a release build.
#[test]
fn the_values_fit_the_kind_of_build() {
    let header = "#ifdef __OPTIMIZE__\n#define LEVEL \"release\"\n#else\n#define LEVEL \"debug\"\n#endif\n";
    let program = "extern \"C\" from \"level.h\" {\n    const LEVEL: &str\n}\nfn main() { print(LEVEL) }\ntest \"debug\" { assert(LEVEL == \"debug\") }\n";
    let folder = Folder::new(&[("level.h", header), ("main.kr", program)]);
    assert_eq!(folder.run(&["run", "--release", "main.kr"]), "release\n");
    assert_eq!(folder.run(&["run", "--debug", "main.kr"]), "debug\n");
    folder.run(&["test", "--debug", "main.kr"]);
}

/// Only clang knows that two arms are the same.
#[test]
fn arms_that_never_match_are_mistakes() {
    let program = r#"extern "C" from "constants.h" {
    const NO_NUMBER: f32
    const RED: i32
    const ZERO: i32
    const FIFTH: f32
}

const OWN_FIFTH: f32 = 0.2

fn color[T](_x: &T, n: i32) -> int {
    return when n {
        RED { 1 }
        ZERO { 2 }
        _ { 3 }
    }
}

fn main() {
    print(color(&1, 2), color(&"a", 2))
    print(when 0.5f32 {
        NO_NUMBER { 1 }
        OWN_FIFTH { 2 }
        FIFTH { 3 }
        _ { 4 }
    })
}
"#;
    let folder = Folder::new(&[("constants.h", HEADER), ("main.kr", program)]);
    let expected = "\
error: duplicate `when` arm: `ZERO` is `0`, and so is an earlier arm
  --> main.kr:13:9
   |
12 |         RED { 1 }
   |         --- first arm here
13 |         ZERO { 2 }
   |         ^^^^

error: `NO_NUMBER` is NaN, and no value is equal to that, so this arm never matches
  --> main.kr:21:9
   |
21 |         NO_NUMBER { 1 }
   |         ^^^^^^^^^
   = help: ask with `is_nan()` before the `when`

error: duplicate `when` arm: `FIFTH` is `0.2`, and so is an earlier arm
  --> main.kr:23:9
   |
22 |         OWN_FIFTH { 2 }
   |         --------- first arm here
23 |         FIFTH { 3 }
   |         ^^^^^

";
    assert_eq!(folder.error(&["build", "main.kr"]), expected);
}

#[test]
fn tests_and_their_files_know_the_constants() {
    let program = r#"extern "C" from "constants.h" {
    const GREEN: i32
}

test "green" {
    assert(GREEN == 5)
}
"#;
    let folder = Folder::new(&[("constants.h", HEADER), ("main.kr", program)]);
    let out = folder.run(&["test", "main.kr"]);
    assert!(out.contains("1 passed"), "{out}");
}
