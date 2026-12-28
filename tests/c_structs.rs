//! Constants and structs of C: the values and the places of the fields come from the header, in every build.

use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, SystemTime};

const HEADER: &str = include_str!("c_structs/constants.h");
/// Constants of every type, in every place where a constant can be.
const PROGRAM: &str = include_str!("c_structs/constants.kr");
const PROGRAM_OUT: &str = include_str!("c_structs/constants.txt");
const LIMITS: &str = include_str!("c_structs/limits.kr");
const WRONG: &str = include_str!("c_structs/wrong_constants.kr");
const WRONG_OUT: &str = include_str!("c_structs/wrong_constants.txt");
const STRUCTS_HEADER: &str = include_str!("c_structs/structs.h");
/// Structs with fields of every type, in every place where a value can be. C reads and changes them.
const STRUCTS: &str = include_str!("c_structs/structs.kr");
const STRUCTS_OUT: &str = include_str!("c_structs/structs.txt");
const UNIONS_HEADER: &str = include_str!("c_structs/unions.h");
const UNIONS: &str = include_str!("c_structs/unions.kr");
const UNIONS_OUT: &str = include_str!("c_structs/unions.txt");
const VALUES_HEADER: &str = include_str!("c_structs/values.h");
/// Structs as arguments and results of C functions.
const VALUES: &str = include_str!("c_structs/values.kr");
const VALUES_OUT: &str = include_str!("c_structs/values.txt");
const READ_HEADER: &str = include_str!("c_structs/read.h");
const READ: &str = include_str!("c_structs/read.kr");
const READ_OUT: &str = include_str!("c_structs/read.txt");
const KEPT_HEADER: &str = include_str!("c_structs/kept.h");
/// C keeps pointers into lists that Kraken changes.
const KEPT: &str = include_str!("c_structs/kept.kr");
const KEPT_OUT: &str = include_str!("c_structs/kept.txt");
/// Two Kraken files use the structs of one of them.
const SHAPES: [(&str, &str); 3] = [
    ("shapes.h", include_str!("c_structs/shapes.h")),
    ("shapes.kr", include_str!("c_structs/shapes.kr")),
    ("main.kr", include_str!("c_structs/uses_shapes.kr")),
];
const SHAPES_OUT: &str = include_str!("c_structs/uses_shapes.txt");
const WRONG_SHAPES_HEADER: &str = include_str!("c_structs/wrong_shapes.h");
const WRONG_SHAPES: &str = include_str!("c_structs/wrong_shapes.kr");
const WRONG_SHAPES_OUT: &str = include_str!("c_structs/wrong_shapes.txt");
const ENDS_HEADER: &str = include_str!("c_structs/ends.h");
/// Another task calls C while a loop waits for it, and closing a value calls C.
const ENDS: &str = include_str!("c_structs/ends.kr");
const ENDS_OUT: &str = include_str!("c_structs/ends.txt");

/// Functions in a C file, and what `calls.h` says about them. The first ones are called by their name.
const CALLS: [(&str, &str); 4] = [
    ("kraken.toml", include_str!("c_structs/calls/kraken.toml")),
    ("calls.h", include_str!("c_structs/calls/calls.h")),
    ("calls.c", include_str!("c_structs/calls/calls.c")),
    ("src/main.kr", include_str!("c_structs/calls/src/main.kr")),
];
const CALLS_OUT: &str = include_str!("c_structs/calls/out.txt");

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
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().expect("a folder")).expect("a new folder");
        fs::write(path, text).expect("a new file");
    }

    /// Without this, a header is only too new for the cache if clang starts within 2 seconds, and on a busy computer it
    /// doesn't always.
    fn changed_in_an_hour(&self, path: &str) {
        self.changed_at(path, SystemTime::now() + Duration::from_secs(3600));
    }

    fn changed_at(&self, path: &str, time: SystemTime) {
        let file = fs::File::options().write(true).open(self.0.join(path)).expect("the file is there");
        file.set_modified(time).expect("a new time");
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
    let header = "#ifdef __OPTIMIZE__\n#define LEVEL \"release\"\n#else\n#define LEVEL \"debug\"\n#endif\nstatic inline int size(void) { return sizeof(LEVEL); }\n";
    let program = "extern \"C\" from \"level.h\" {\n    const LEVEL: &str\n    fn size() -> i32\n}\nfn main() {\n    assert(size() as usize == LEVEL.len() + 1)\n    print(LEVEL)\n}\ntest \"debug\" { assert(LEVEL == \"debug\") }\n";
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

/// A constant of C can be in a range that comes before it, and only clang says so.
#[test]
fn constants_of_c_next_to_ranges() {
    let program = |arms: &str| {
        let consts = "extern \"C\" from \"constants.h\" {\n    const ZERO: i32\n    const THREE: i32\n}\n\n";
        let main = "fn main() {\n    for n in [0i32, 1, 3, 4, 9, 10] { print(name(n)) }\n}\n";
        format!("{consts}fn name(n: i32) -> int {{\n    return when n {{\n        {arms}\n        _ {{ 9 }}\n    }}\n}}\n\n{main}")
    };
    let folder = Folder::new(&[("constants.h", HEADER), ("main.kr", "")]);
    folder.write("main.kr", &program("THREE { 1 }\n        1..=9 { 2 }\n        ZERO { 3 }"));
    assert_eq!(folder.run(&["run", "main.kr"]), "3\n2\n1\n2\n2\n9\n");
    for (arms, message) in [
        ("0..=9 { 1 }\n        THREE { 2 }", "an earlier arm already covers `THREE`, so this one never runs"),
        ("THREE { 1 }\n        0..3 { 2 }\n        0..=3 { 3 }", "earlier arms already cover `0..=3`, so this one never runs"),
        ("THREE { 1 }\n        3 { 2 }", "duplicate `when` arm for `3`"),
        ("ZERO..=9 { 1 }", "the value of this constant comes from C, so it can't be the end of a range"),
    ] {
        folder.write("main.kr", &program(arms));
        let error = folder.error(&["build", "main.kr"]);
        assert_eq!(error.lines().next(), Some(&*format!("error: {message}")), "{error}");
        assert_eq!(error.matches("error: ").count(), 1, "{error}");
    }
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

#[test]
fn structs_have_the_same_places_as_in_c() {
    let folder = Folder::new(&[("structs.h", STRUCTS_HEADER), ("main.kr", STRUCTS)]);
    folder.write("parts.kr", &with_more_functions(STRUCTS));
    std::thread::scope(|scope| {
        for args in [["run", "--debug", "main.kr"], ["run", "--release", "main.kr"], ["run", "--release", "parts.kr"]] {
            let folder = &folder;
            scope.spawn(move || assert_eq!(folder.run(&args), STRUCTS_OUT, "{args:?}"));
        }
    });
    assert!(folder.run(&["lint", "main.kr"]).contains("no problems"));
}

/// With `..`, C has more fields. They are zero in a new value, and each copy has them.
#[test]
fn unions_and_unknown_fields_work_as_in_c() {
    let folder = Folder::new(&[("unions.h", UNIONS_HEADER), ("main.kr", UNIONS)]);
    folder.write("parts.kr", &with_more_functions(UNIONS));
    std::thread::scope(|scope| {
        for args in [["run", "--debug", "main.kr"], ["run", "--release", "main.kr"], ["run", "--release", "parts.kr"]] {
            let folder = &folder;
            scope.spawn(move || assert_eq!(folder.run(&args), UNIONS_OUT, "{args:?}"));
        }
    });
    assert!(folder.run(&["lint", "main.kr"]).contains("no problems"));
}

#[test]
fn structs_go_to_c_and_back_by_themselves() {
    let folder = Folder::new(&[("values.h", VALUES_HEADER), ("main.kr", VALUES)]);
    folder.write("parts.kr", &with_more_functions(VALUES));
    std::thread::scope(|scope| {
        for args in [["run", "--debug", "main.kr"], ["run", "--release", "main.kr"], ["run", "--release", "parts.kr"]] {
            let folder = &folder;
            scope.spawn(move || assert_eq!(folder.run(&args), VALUES_OUT, "{args:?}"));
        }
    });
    assert!(folder.run(&["lint", "main.kr"]).contains("no problems"));
}

/// A program calls a C function that takes or gives a struct by its name if clang does the same for both, and through a
/// small one if not. A comment in the header divides them.
#[test]
fn functions_with_structs_are_called_by_their_name() {
    let folder = Folder::new(&CALLS);
    let (_, program) = CALLS[3];
    folder.write("src/parts.kr", &with_more_functions(program));
    std::thread::scope(|scope| {
        for args in [
            ["run", "--debug", "src/main.kr"],
            ["run", "--release", "src/main.kr"],
            ["run", "--release", "src/parts.kr"],
        ] {
            let folder = &folder;
            scope.spawn(move || assert_eq!(folder.run(&args), CALLS_OUT, "{args:?}"));
        }
    });
    let made = folder.run(&["emit-c", "src/main.kr"]);
    let by_name: BTreeSet<&str> =
        made.split("KR_C_NAME(\"").skip(1).filter_map(|rest| Some(rest.split_once('"')?.0)).collect();
    let (_, first) = CALLS[1].1.split_once("// Each of these").expect("the first functions");
    let (first, _) = first.split_once("// These only").expect("the others");
    let names = first.lines().filter_map(|line| line.split_once('(')?.0.rsplit([' ', '*']).next());
    assert_eq!(by_name, names.chain(["div"]).collect());

    // The header is compared with each declaration, also if nothing calls the function.
    for (declared, wrong) in [
        ("fn nothing(b: big)", "fn nothing(b: point)"),
        ("fn make(a: i64) -> big", "fn make(a: f64) -> big"),
        ("fn kept() -> big", "fn kept() -> quad"),
    ] {
        let name = declared[3..].split('(').next().expect("a name");
        let (block, _) = program.split_once("struct Scene").expect("the end of the block");
        folder.write("src/wrong.kr", &(block.replace(declared, wrong) + "fn main() {}\n"));
        let said = folder.error(&["build", "src/wrong.kr"]);
        assert!(said.contains(&format!("`{name}` is different in \"calls.h\"")), "{said}");
    }
}

/// If only the next call or a variable needs what C gives, eight such results share a place on the stack. Each level of
/// `deep` needs room for its two variables and for a few copies.
#[test]
fn results_that_are_soon_used_share_their_place() {
    let header = "#pragma once\n#include <stdint.h>\ntypedef struct { int64_t all[40]; } block;\n\
        typedef struct { int64_t n; block b; } holder;\n\
        block turn(block b);\nint64_t sum(block b);\nint64_t here(void);\n";
    let source = "#include \"deep.h\"\nblock turn(block b) { b.all[1] += b.all[0]; return b; }\n\
        int64_t sum(block b) { return b.all[1] - b.all[0]; }\n\
        int64_t here(void) { return (int64_t)(intptr_t)__builtin_frame_address(0); }\n";
    let program = r#"extern "C" from "deep.h" {
    struct block { all: [i64; 40] }
    struct holder { n: i64, b: block }
    fn turn(b: block) -> block
    fn sum(b: block) -> i64
    fn here() -> i64
}

fn deep(n: i64, top: i64) -> i64 {
    if n == 0 { return top - here() }
    let mut a = block(all: [n; 40])
    let mut h = holder(n: n, b: block(all: [n + 1; 40]))
    a = turn(a)
    a = turn(turn(a))
    h.b = turn(h.b)
    h.b = turn(turn(h.b))
    let mut t = sum(turn(a.copy()))
    t += sum(turn(turn(h.b.copy())))
    let second = turn(a.copy()).all[1]
    let last = sum(turn(a.copy()))
    let used = deep(n - 1, top)
    if t + second + last + a.all[1] + h.b.all[1] != 26 * n + 9 {
        print("wrong", n, t, second, last)
    }
    return used
}

fn main() { print((deep(20, 0) - deep(10, 0)) / 10 < 2600) }
"#;
    let toml = "[package]\nname = \"deep\"\nversion = \"0.1.0\"\n\n[c]\nsources = [\"deep.c\"]\ninclude = [\".\"]\n";
    let files = [("kraken.toml", toml), ("deep.h", header), ("deep.c", source), ("src/main.kr", program)];
    assert_eq!(Folder::new(&files).run(&["run", "--release", "src/main.kr"]), "true\n");
}

/// A header that changes can make a function one that has to go through a small one.
#[test]
fn a_function_that_moves_into_the_header_is_seen() {
    let program = "extern \"C\" from \"n.h\" {\n    struct three { a: i64, b: i64, c: i64 }\n    fn first(t: three) -> i64\n}\n\n\
                   fn main() { print(first(three(a: 1, b: 2, c: 3))) }\n";
    let start = "#include <stdint.h>\ntypedef struct { int64_t a, b, c; } three;\n";
    let folder = Folder::new(&[
        (
            "kraken.toml",
            "[package]\nname = \"n\"\nversion = \"0.1.0\"\n\n[c]\nsources = [\"n.c\"]\ninclude = [\".\"]\n",
        ),
        ("n.h", &format!("{start}int64_t first(three t);\n")),
        ("n.c", "#include \"n.h\"\n#ifndef IN_HEADER\nint64_t first(three t) { return t.a; }\n#endif\n"),
        ("src/main.kr", program),
    ]);
    let is_by_name = || folder.run(&["emit-c", "src/main.kr"]).contains("KR_C_NAME(\"first\")");
    assert_eq!(folder.run(&["run", "src/main.kr"]), "1\n");
    assert!(is_by_name());
    folder.write("n.h", &format!("{start}#define IN_HEADER\nstatic int64_t first(three t) {{ return t.b; }}\n"));
    assert_eq!(folder.run(&["run", "src/main.kr"]), "2\n");
    assert!(!is_by_name());
    folder.write("n.h", &format!("{start}int64_t first(three t);\n"));
    assert_eq!(folder.run(&["run", "src/main.kr"]), "1\n");
    assert!(is_by_name());
}

/// The file with the function has another small C file than the one with the struct.
#[test]
fn structs_of_another_file_go_to_c_by_themselves() {
    let folder = Folder::new(&SHAPES);
    folder.write("wrong_shapes.h", WRONG_SHAPES_HEADER);
    folder.write("wrong_shapes.kr", WRONG_SHAPES);
    for kind in ["--debug", "--release"] {
        assert_eq!(folder.run(&["run", kind, "main.kr"]), SHAPES_OUT, "{kind}");
    }
    assert_eq!(folder.error(&["build", "wrong_shapes.kr"]), WRONG_SHAPES_OUT);
}

#[test]
fn values_behind_pointers_of_c_can_be_copied() {
    let folder = Folder::new(&[("read.h", READ_HEADER), ("main.kr", READ)]);
    for mode in ["--debug", "--release"] {
        assert_eq!(folder.run(&["run", mode, "main.kr"]), READ_OUT, "{mode}");
    }
    assert!(folder.run(&["lint", "main.kr"]).contains("no problems"));
}

/// With optimizations too, a loop doesn't keep an item in a register while C can look at it.
#[test]
fn c_and_a_loop_see_the_same_items() {
    let folder = Folder::new(&[("kept.h", KEPT_HEADER), ("main.kr", KEPT), ("ends.h", ENDS_HEADER), ("ends.kr", ENDS)]);
    folder.write("parts.kr", &with_more_functions(KEPT));
    folder.write("ends_parts.kr", &with_more_functions(ENDS));
    let folder = &folder;
    std::thread::scope(|scope| {
        for mode in ["--debug", "--release"] {
            for (file, wanted) in [("main.kr", KEPT_OUT), ("ends.kr", ENDS_OUT)] {
                scope.spawn(move || assert_eq!(folder.run(&["run", mode, file]), wanted, "{mode} {file}"));
            }
        }
    });
    for (file, wanted) in [("parts.kr", KEPT_OUT), ("ends_parts.kr", ENDS_OUT)] {
        assert_eq!(folder.run(&["run", "--release", file]), wanted, "{file}");
    }
}

/// Each struct that isn't as in the header is named, with all of its wrong fields.
#[test]
fn wrong_structs_say_what_c_has() {
    /// A program and its errors.
    macro_rules! refused {
        ($name:literal) => {
            (include_str!(concat!("c_structs/", $name, ".kr")), include_str!(concat!("c_structs/", $name, ".txt")))
        };
    }
    for (name, header, (program, want)) in [
        ("wrong_structs.h", include_str!("c_structs/wrong_structs.h"), refused!("wrong_structs")),
        ("structs.h", STRUCTS_HEADER, refused!("refused_structs")),
        ("structs.h", STRUCTS_HEADER, refused!("refused_uses")),
        ("unions.h", UNIONS_HEADER, refused!("wrong_unions")),
        ("unions.h", UNIONS_HEADER, refused!("refused_unions")),
        ("unions.h", UNIONS_HEADER, refused!("refused_pointers")),
        ("values.h", VALUES_HEADER, refused!("wrong_values")),
        ("values.h", VALUES_HEADER, refused!("refused_values")),
        ("values.h", VALUES_HEADER, refused!("refused_copies")),
        ("read.h", READ_HEADER, refused!("refused_read")),
    ] {
        let folder = Folder::new(&[(name, header), ("main.kr", program)]);
        assert_eq!(folder.error(&["build", "main.kr"]), want);
    }
}

/// The places are in the program, so old ones would stay wrong.
#[test]
fn a_new_order_in_the_header_is_seen() {
    let program = r#"extern "C" from "pair.h" {
    struct pair { a: i32, b: i64 }
    fn sum(p: *pair) -> i64
}

fn main() {
    print(sum(&pair(a: 1, b: 2)))
}
"#;
    let header = |fields: &str| {
        format!("typedef struct {{ {fields} }} pair;\nstatic inline long long sum(const pair *p) {{ return p->a * 10 + p->b; }}\n")
    };
    let folder = Folder::new(&[("main.kr", program), ("pair.h", &header("int a; long long b;"))]);
    let run = || folder.run(&["run", "main.kr"]);
    assert_eq!(run(), "12\n");
    folder.write("pair.h", &header("long long b; int a;"));
    assert_eq!(run(), "12\n");
    folder.write("pair.h", &header("long long b; int a, c;"));
    let error = folder.error(&["build", "main.kr"]);
    assert!(error.contains("`pair` has more fields in C: `c`"), "{error}");
}

/// What was built before doesn't count for another declaration. The header is old, so the cache trusts it.
#[test]
fn a_wrong_declaration_is_seen_after_a_right_one() {
    let header = "#define MOST 70000\ntypedef struct { int a; float b; } pair;\nstatic inline int first(const pair *p) { return p->a; }\n";
    let folder = Folder::new(&[("old.h", header)]);
    folder.changed_at("old.h", SystemTime::now() - Duration::from_secs(3600));
    let write = |constant: &str, fields: &str, values: &str| {
        let block = format!("    const MOST: {constant}\n    struct pair {{ {fields} }}\n    fn first(p: *pair) -> i32\n");
        let main = format!("fn main() {{ print(MOST, first(&pair({values}))) }}\n");
        folder.write("main.kr", &format!("extern \"C\" from \"old.h\" {{\n{block}}}\n{main}"));
    };
    let right = || {
        write("i32", "a: i32, b: f32", "a: 5, b: 1.0");
        assert_eq!(folder.run(&["run", "main.kr"]), "70000 5\n");
    };
    for (constant, fields, values, want) in [
        ("u16", "a: i32, b: f32", "a: 5, b: 1.0", "doesn't fit in `u16`"),
        ("i32", "a: u32, b: f32", "a: 5, b: 1.0", "write `a: i32`"),
        ("i32", "b: i32, a: f32", "a: 5.0, b: 1", "write `a: i32`"),
        ("i32", "a: i32, b: f32, c: i32", "a: 5, b: 1.0, c: 1", "`pair` has no field `c` in C"),
        ("i32", "a: i32", "a: 5", "`pair` has more fields in C: `b`"),
    ] {
        right();
        write(constant, fields, values);
        let error = folder.error(&["build", "main.kr"]);
        assert!(error.contains(want), "{fields}: {error}");
    }
    right();
}

/// A `clang` that writes down what it compiles, and can run a script before or after that.
const CLANG: &str = r#"#!/bin/sh
PATH="${PATH#*:}"
part=
for file; do
    case "$file" in
        */tmp_c_*.c) if grep -q KRAKEN-ANSWER "$file"; then part=answers; else part=functions; fi ;;
        n.c) part=source ;;
    esac
done
[ -n "$part" ] || exec clang "$@"
echo $part >> parts
[ -f before-$part ] && sh ./before-$part
clang "$@" || exit 1
[ -f after-$part ] && sh ./after-$part
exit 0
"#;

/// Prints the same number as Kraken knows it, as a small C function gives it, and as a C file gives it.
const NUMBER: &str = r#"extern "C" from "n.h" {
    const N: i32
    fn in_header() -> i32
    fn in_source() -> i32
}
fn main() { print(N, in_header(), in_source()) }
"#;

fn number_header(n: i32) -> String {
    format!("#define N {n}\nstatic inline int in_header(void) {{ return N; }}\nint in_source(void);\n")
}

/// A project with `NUMBER`, which was saved some time ago. Only then the cache keeps something.
fn with_number(header: &str, more: &[(&str, &str)]) -> Folder {
    let manifest = "[package]\nname = \"n\"\nversion = \"0.1.0\"\nentry = \"main.kr\"\n\n[c]\nsources = [\"n.c\"]\n";
    let source = "#include \"n.h\"\nint in_source(void) { return N; }\n";
    let folder = Folder::new(&[("kraken.toml", manifest), ("n.h", header), ("n.c", source), ("main.kr", NUMBER)]);
    more.iter().for_each(|(path, text)| folder.write(path, text));
    fs::create_dir(folder.0.join("bin")).expect("a new folder");
    folder.write("bin/clang", CLANG);
    fs::set_permissions(folder.0.join("bin/clang"), fs::Permissions::from_mode(0o755)).expect("a program");
    thread::sleep(Duration::from_millis(2100));
    folder
}

impl Folder {
    /// Runs a program with `CLANG`. Gives what it prints, or the error, and what clang has compiled.
    fn run_counted(&self, args: &[&str]) -> (String, String) {
        let path = format!("{}:{}", self.0.join("bin").display(), env::var("PATH").expect("a PATH"));
        let kraken = Command::new(env!("CARGO_BIN_EXE_kraken"))
            .arg("run")
            .args(args)
            .current_dir(&self.0)
            .env("XDG_CACHE_HOME", self.0.join("cache"))
            .env("PATH", path)
            .output()
            .expect("kraken runs");
        let mut parts: Vec<String> =
            fs::read_to_string(self.0.join("parts")).unwrap_or_default().lines().map(str::to_string).collect();
        let _ = fs::remove_file(self.0.join("parts"));
        parts.sort();
        (text(if kraken.status.success() { &kraken.stdout } else { &kraken.stderr }), parts.join(" "))
    }

    fn delete_kept(&self, end: &str) {
        let kept = fs::read_dir(self.0.join("cache/kraken")).expect("the cache").map(|file| file.expect("a file").path());
        let kept: Vec<PathBuf> = kept.filter(|file| file.extension().is_some_and(|found| found == end)).collect();
        assert!(!kept.is_empty(), "{end}");
        kept.iter().for_each(|file| fs::remove_file(file).expect("it was there"));
    }
}

#[test]
fn the_cache_keeps_the_answers_until_something_changes() {
    let more = [("constants.h", HEADER), ("limits.kr", LIMITS), ("all.kr", PROGRAM)];
    let folder = with_number(&number_header(1), &more);
    let run = || folder.run_counted(&[]);
    let expect = |n: i32, parts: &str| (format!("{n} {n} {n}\n"), parts.to_string());
    assert_eq!(run(), expect(1, "answers functions source"));
    assert_eq!(run(), expect(1, ""), "nothing changed");
    folder.delete_kept("json");
    assert_eq!(run(), expect(1, "answers"));
    folder.delete_kept("o");
    assert_eq!(run(), expect(1, "functions source"));
    folder.write("n.h", &number_header(2));
    folder.changed_in_an_hour("n.h");
    assert_eq!(run(), expect(2, "answers functions source"));
    // The header is too new for the cache.
    assert_eq!(run(), expect(2, "answers functions source"));
    folder.write("main.kr", &NUMBER.replace("const N: i32", "const N: u8"));
    assert_eq!(run().0, "2 2 2\n");

    // Every kind of value is the same from the cache.
    assert_eq!(folder.run_counted(&["all.kr"]), (PROGRAM_OUT.to_string(), "answers".to_string()));
    assert_eq!(folder.run_counted(&["all.kr"]), (PROGRAM_OUT.to_string(), String::new()));
}

/// The same for the places of fields. With old ones, a program would read a field where C has another one.
#[test]
fn the_cache_keeps_the_places_of_fields() {
    let program = r#"extern "C" from "pair.h" {
    struct pair { a: i32, b: i64 }
    fn fill(p: *mut pair)
}

fn main() {
    let mut p = pair(a: 0, b: 0)
    fill(&mut p)
    print(p.a, p.b)
}
"#;
    let header = |fields: &str| {
        format!("struct pair {{ {fields} }};\nstatic inline void fill(struct pair *p) {{ p->a = 1; p->b = 2; }}\n")
    };
    let folder = with_number(&number_header(1), &[("pair.h", &header("int a; long long b;")), ("pair.kr", program)]);
    let run = || folder.run_counted(&["pair.kr"]);
    let expect = |parts: &str| ("1 2\n".to_string(), parts.to_string());
    // The first try is without the word `struct`.
    assert_eq!(run(), expect("answers answers functions functions source"));
    assert_eq!(run(), expect(""), "nothing changed");
    folder.write("pair.h", &header("long long b; int a;"));
    folder.changed_in_an_hour("pair.h");
    assert_eq!(run(), expect("answers answers functions functions"));
    folder.changed_at("pair.h", SystemTime::now());
    thread::sleep(Duration::from_millis(2100));
    assert_eq!(run(), expect("answers answers functions functions"), "now the header is old enough");
    assert_eq!(run(), expect(""), "nothing changed");
    // The header changes after clang has answered.
    folder.write("before-functions", &format!("cat > new.h <<'END'\n{}END\nmv new.h pair.h\n", header("int a; long long b;")));
    folder.delete_kept("o");
    let error = "error: the constants or structs in \"pair.h\" have changed\nhelp: build it again, and Kraken asks clang for the new ones\n";
    assert_eq!(run().0, error);
    fs::remove_file(folder.0.join("before-functions")).expect("the script is there");
    assert_eq!(run().0, "1 2\n");
}

/// `union` and `..` are in the declaration, and only the places are in the cache. What a program may write into a union
/// depends on both.
#[test]
fn unions_and_unknown_fields_are_the_same_from_the_cache() {
    let header = "struct more { int a; void *hidden; };\nstruct only { int hidden; };\nunion one { unsigned long long number; const char *text; int small[4]; };\n";
    let program = r#"extern "C" from "one.h" {
    struct more { a: i32, .. }
    struct only { .. }
    union one { number: u64, text: *u8?, .. }
}

fn main() {
    let mut u = one(..)
    u.text = none
    print(more(a: 1, ..), only(..), u.number)
}
"#;
    let folder = with_number(&number_header(1), &[("one.h", header), ("one.kr", program)]);
    let run = || folder.run_counted(&["one.kr"]);
    let expect = |parts: &str| ("more(a: 1, ..) only(..) 0\n".to_string(), parts.to_string());
    assert_eq!(run(), expect("answers answers functions functions source"));
    assert_eq!(run(), expect(""), "nothing changed");
    folder.write("one.kr", &program.replace("u.text = none", "u.number = 1"));
    let (error, parts) = run();
    assert!(error.contains("only C can change `number` in the union `one`"), "{error}");
    assert_eq!(parts, "", "the answers were there");
    folder.delete_kept("json");
    assert_eq!(run(), (error, "answers answers".to_string()));
    // Another word is another question.
    folder.write("one.kr", &program.replace("union one", "struct one"));
    let (error, _) = run();
    assert!(error.contains("`one` is a `union` in C"), "{error}");
}

/// Otherwise a program could have an old number, and C the new one.
#[test]
fn all_parts_come_from_the_same_header() {
    let changed = "error: `n.h` changed while the program was built\nhelp: build it again\n";
    let new_number = "error: the constants or structs in \"n.h\" have changed\nhelp: build it again, and Kraken asks clang for the new ones\n";
    let header = number_header(2);
    let change = format!("cat > new.h <<'END'\n{header}END\nmv new.h n.h\n");
    let cases = [
        ("after-answers", new_number),
        ("before-functions", new_number),
        ("after-functions", changed),
        ("before-source", changed),
        ("after-source", changed),
    ];
    thread::scope(|scope| {
        for (moment, error) in cases {
            let change = &change;
            scope.spawn(move || {
                let folder = with_number(&number_header(1), &[(moment, change)]);
                assert_eq!(folder.run_counted(&[]).0, error, "{moment}");
                fs::remove_file(folder.0.join(moment)).expect("the script is there");
                assert_eq!(folder.run_counted(&[]).0, "2 2 2\n", "{moment}");
            });
        }
        // clang doesn't say that it has looked for `more.h`, so the answers in the cache are old.
        scope.spawn(|| {
            let old = format!("#if __has_include(\"more.h\")\n#include \"more.h\"\n#else\n{}#endif\n", number_header(1));
            let folder = with_number(&old, &[]);
            assert_eq!(folder.run_counted(&[]).0, "1 1 1\n");
            folder.write("more.h", &number_header(2));
            folder.delete_kept("o");
            assert_eq!(folder.run_counted(&[]).0, new_number);
            assert_eq!(folder.run_counted(&[]).0, "2 2 2\n");
        });
    });
}

/// `__LINE__` is another number in each C file, and `__TIME__` is another text a second later. The header is the same.
#[test]
fn a_constant_can_depend_on_its_place() {
    let header = "#define PLACE __LINE__\n#define FILE_NAME __FILE__\n#define MADE __TIME__\nstatic inline int one(void) { return 1; }\n";
    let program = r#"extern "C" from "place.h" {
    const PLACE: i32
    const FILE_NAME: &str
    const MADE: &str
    fn one() -> i32
}
fn main() { print(PLACE > 0, FILE_NAME, MADE.len(), one()) }
"#;
    let later = ("before-functions", "sleep 1.1");
    let folder = with_number(&number_header(1), &[("place.h", header), ("place.kr", program), later]);
    assert_eq!(folder.run_counted(&["place.kr"]).0, "true kraken.c 8 1\n");
}
