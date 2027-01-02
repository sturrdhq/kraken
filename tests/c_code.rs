//! Programs that call C: every declaration in an `extern "C"` block is compared with the header, and a mistake
//! in it stops the build with the place and a line that is right.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, SystemTime};

const HEADER: &str = include_str!("c_code/store.h");
const LIBRARY: &str = include_str!("c_code/store.c");
/// Calls every function of the library.
const PROGRAM: &str = include_str!("c_code/main.kr");
const PROGRAM_OUT: &str = include_str!("c_code/main.txt");
/// Declares most functions of the library in a wrong way.
const WRONG: &str = include_str!("c_code/wrong.kr");
const WRONG_OUT: &str = include_str!("c_code/wrong.txt");

const MACROS: &str = include_str!("c_code/macros.kr");
const MACROS_OUT: &str = include_str!("c_code/macros.txt");
const MACROS_WRONG: &str = include_str!("c_code/macros_wrong.kr");
const MACROS_WRONG_OUT: &str = include_str!("c_code/macros_wrong.txt");

const MANIFEST: &str = r#"[package]
name = "store"
version = "0.1.0"

[c]
sources = ["c/store.c"]
include = ["c"]
"#;

/// A new project, which is removed at the end.
struct Project(PathBuf);

impl Project {
    fn new(files: &[(&str, &str)]) -> Self {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let project = Self(env::temp_dir().join(format!("kraken_c_code_{}_{count}", std::process::id())));
        files.iter().for_each(|(path, text)| project.write(path, text));
        project
    }

    /// The library, and a program in `src/main.kr`.
    fn with_library(program: &str) -> Self {
        Self::new(&[("kraken.toml", MANIFEST), ("c/store.h", HEADER), ("c/store.c", LIBRARY), ("src/main.kr", program)])
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().expect("a folder")).expect("a new folder");
        fs::write(path, text).expect("a new file");
    }

    fn kraken(&self, args: &[&str]) -> Output {
        self.kraken_in(&self.0, args)
    }

    fn kraken_in(&self, folder: &Path, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_kraken"))
            .args(args)
            .current_dir(folder)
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
    fn build_error(&self, args: &[&str]) -> String {
        let out = self.kraken(&[&["build"], args].concat());
        assert_eq!(out.status.code(), Some(1), "{}", String::from_utf8_lossy(&out.stderr));
        text(&out.stderr)
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Without the spaces at the ends of lines.
fn text(bytes: &[u8]) -> String {
    let text = String::from_utf8(bytes.to_vec()).expect("UTF-8");
    text.lines().map(|line| format!("{}\n", line.trim_end())).collect()
}

/// The program with so many functions that it is compiled in parts.
fn with_more_functions(program: &str) -> String {
    let mut src = program.replace("fn main() {\n", "fn main() {\n    if more_0(1) != 1 { print(all()) }\n");
    (0..70).for_each(|i| src += &format!("fn more_{i}(n: int) -> int {{ return n * {i} + 1 }}\n"));
    let all: Vec<String> = (0..70).map(|i| format!("more_{i}(2)")).collect();
    src + &format!("fn all() -> int {{ return {} }}\n", all.join(" + "))
}

#[test]
fn every_kind_of_c_function_can_be_called() {
    let project = Project::with_library(PROGRAM);
    for mode in ["--debug", "--release"] {
        assert_eq!(project.run(&["run", mode]), PROGRAM_OUT, "{mode}");
    }
    project.write("src/main.kr", &with_more_functions(PROGRAM));
    for mode in ["--debug", "--release"] {
        assert_eq!(project.run(&["run", mode]), PROGRAM_OUT, "{mode}, in parts");
    }
}

/// A C file can do something by itself, and a mistake in it is one in any case.
#[test]
fn c_files_are_built_without_an_extern_block() {
    let project = Project::with_library("fn main() { print(\"from Kraken\") }\n");
    let starts = "#include <stdio.h>\n__attribute__((constructor)) static void starts(void) { puts(\"from C\"); fflush(stdout); }\n";
    project.write("c/store.c", starts);
    for mode in ["--debug", "--release"] {
        assert_eq!(project.run(&["run", mode]), "from C\nfrom Kraken\n", "{mode}");
    }
    project.write("c/store.c", "nonsense\n");
    assert!(project.build_error(&[]).contains("could not build the C file `c/store.c`"));
    // Another file of the project doesn't need them.
    project.write("tools/one.kr", "fn main() { print(1) }\n");
    assert_eq!(project.run(&["run", "tools/one.kr"]), "1\n");
}

/// C has other rules than Kraken for the byte of a `bool`.
#[test]
fn a_bool_from_c_is_true_or_false() {
    let project = Project::with_library(include_str!("c_code/bools.kr"));
    project.write("kraken.toml", &MANIFEST.replace("\"c/store.c\"", "\"c/bools.c\""));
    project.write("c/bools.h", include_str!("c_code/bools.h"));
    project.write("c/bools.c", include_str!("c_code/bools.c"));
    for mode in ["--debug", "--release"] {
        assert_eq!(project.run(&["run", mode]), include_str!("c_code/bools.txt"), "{mode}");
    }
    // C can't change these, so nothing has to be looked at after the call.
    let main = "extern \"C\" from \"bools.h\" {
    fn reads(items: *bool, count: usize) -> i32
}

fn all(xs: &mut [bool]) -> i32 {
    let count = xs.len()
    return reads(xs, count)
}

fn main() {
    let mut one = true
    let mut two = [true, true, false]
    print(reads(&mut one, 1), all(&mut two))
}
";
    project.write("src/main.kr", main);
    assert_eq!(project.run(&["run"]), "1 2\n");
}

/// A macro can be a value or a statement, and it has no types.
#[test]
fn macros_can_be_called_like_functions() {
    let project = Project::with_library(MACROS);
    project.write("c/macros.h", include_str!("c_code/macros.h"));
    for mode in ["--debug", "--release"] {
        assert_eq!(project.run(&["run", mode]), MACROS_OUT, "{mode}");
    }
    project.write("src/main.kr", MACROS_WRONG);
    assert_eq!(project.build_error(&["--debug"]), MACROS_WRONG_OUT);
}

#[test]
fn a_wrong_declaration_stops_the_build() {
    let project = Project::with_library(WRONG);
    assert_eq!(project.build_error(&["--debug"]), WRONG_OUT);
    project.write("src/main.kr", &with_more_functions(WRONG));
    assert_eq!(project.build_error(&["--release"]), WRONG_OUT);
    // `check` doesn't need a C compiler or the header.
    project.run(&["check"]);

    let json = Command::new(env!("CARGO_BIN_EXE_kraken"))
        .args(["build", "--error-format=json"])
        .current_dir(&project.0)
        .output()
        .expect("kraken runs");
    let json = text(&json.stdout) + &text(&json.stderr);
    assert!(json.contains(r#""code":"c-declaration""#) && json.contains(r#""line":4,"column":34"#), "{json}");
}

#[test]
fn a_change_in_c_is_seen() {
    let project = Project::with_library(
        "extern \"C\" from \"store.h\" {\n    fn half(x: f64) -> f64\n}\nfn main() { print(half(3.0)) }\n",
    );
    assert_eq!(project.run(&["run"]), "1.5\n");
    project.write("c/store.c", &LIBRARY.replace("return x / 2;", "return x / 4;"));
    assert_eq!(project.run(&["run"]), "0.75\n");
    let (old, new) = ("double half(double x)", "double half(float x)");
    project.write("c/store.h", &HEADER.replace(old, new));
    project.write("c/store.c", &LIBRARY.replace(old, new));
    let error = project.build_error(&[]);
    assert!(error.contains("C has `float`") && error.contains("write `fn half(x: f32) -> f64`"), "{error}");
}

/// The linker only knows the names in the cache.
#[test]
fn mistakes_of_the_linker_name_the_file_of_the_project() {
    let project = Project::new(&[
        ("kraken.toml", "[package]\nname = \"n\"\nversion = \"0.1.0\"\n\n[c]\nsources = [\"o.c\", \"two.c\", \"c/one.c\", \"c/sub/two.c\"]\ninclude = [\"c\"]\n"),
        ("c/n.h", "int one(void);\nint two(void);\n"),
        // Their names are also in the ones of the files with a mistake.
        ("o.c", "int three(void) { return 3; }\n"),
        ("two.c", "int four(void) { return 4; }\n"),
        ("src/main.kr", "extern \"C\" from \"n.h\" {\n    fn one() -> i32\n    fn two() -> i32\n}\nfn main() { print(one() + two()) }\n"),
    ]);
    let (one, two) = ("int one(void) { return 1; }\n", "int two(void) { return 2; }\n");
    let main = "int main(void) { return 0; }\n";
    let help = "help: give it another name, or take the file out of `sources` in `[c]` inside `kraken.toml`\n";
    for mode in ["--debug", "--release"] {
        let error_with = |one: &str, two: &str| {
            project.write("c/one.c", one);
            project.write("c/sub/two.c", two);
            project.build_error(&[mode])
        };
        let error = error_with(one, &format!("{two}{main}"));
        assert_eq!(error, format!("error: `c/sub/two.c` has a `main` too, but the program starts in the one of Kraken\n{help}"), "{mode}");
        let error = error_with(&format!("{one}{main}"), &format!("{two}{main}"));
        assert_eq!(error, format!("error: `c/one.c` and `c/sub/two.c` have a `main` too, but the program starts in the one of Kraken\n{help}"), "{mode}");

        let error = error_with(one, "int gone(void);\nint two(void) { return gone(); }\n");
        assert!(error.starts_with("error: something that the C code uses wasn't found:\n"), "{error}");
        assert!(error.contains("gone") && error.contains("c/sub/two.c") && !error.contains("/c-"), "{error}");
        // In release, the linker of macOS allows this if nothing calls it.
        if mode == "--debug" {
            let other = "int main_menu(void) { return 3; }\n";
            let error = error_with(&format!("{one}{other}"), &format!("{two}{other}"));
            assert!(!error.contains("a `main` too"), "{error}");
            assert!(error.contains("main_menu") && error.contains("c/one.c") && error.contains("c/sub/two.c") && !error.contains("/c-"), "{error}");
        }
    }
}

#[test]
fn a_header_can_be_in_the_folder_of_the_project() {
    let project = Project::with_library("extern \"C\" from \"top.h\" {\n    fn six() -> i32\n}\nfn main() { print(six()) }\n");
    project.write("top.h", "static inline int six(void) { return 6; }\n");
    for folder in [".", "./", "c/../"] {
        project.write("kraken.toml", &MANIFEST.replace("include = [\"c\"]", &format!("include = [\"c\", \"{folder}\"]\nfolders = [\"{folder}\"]")));
        assert_eq!(project.run(&["run"]), "6\n", "{folder}");
    }
}

/// The files that a build made for C, from the names in the cache.
fn objects(project: &Project) -> Vec<String> {
    let files = fs::read_dir(project.0.join("cache/kraken")).expect("the cache");
    let names = files.map(|file| file.expect("a file").file_name().into_string().expect("a name"));
    let mut found: Vec<String> = names.filter(|name| name.starts_with("c-") || name.starts_with("tmp_c_")).collect();
    found.sort();
    found
}

/// A file that was saved just before a build is compiled again by the next one.
fn wait_until_saved() {
    thread::sleep(Duration::from_millis(2100));
}

/// The project is inside the folder for temporary files, and the build starts there or at the top.
#[test]
fn a_file_is_compiled_again_only_after_a_change() {
    let half = "extern \"C\" from \"store.h\" {\n    fn half(x: f64) -> f64\n}\nfn main() { print(half(3.0)) }\n";
    let check = |at_the_top: bool| {
        let project = Project::with_library(half);
        let run = || {
            let main = project.0.join("src/main.kr");
            let out = match at_the_top {
                true => project.kraken_in(Path::new("/"), &["run", main.to_str().expect("UTF-8")]),
                false => project.kraken(&["run"]),
            };
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            text(&out.stdout)
        };
        wait_until_saved();
        assert_eq!(run(), "1.5\n");
        let first = objects(&project);
        assert_eq!(run(), "1.5\n");
        assert_eq!(objects(&project), first, "nothing changed");
        assert_eq!(first.len(), 4, "two objects and their lists: {first:?}");

        project.write("c/store.c", &LIBRARY.replace("return x / 2;", "return x / 4;"));
        wait_until_saved();
        assert_eq!(run(), "0.75\n");
        assert_eq!(objects(&project).len(), 5);
        project.write("c/store.h", &format!("{HEADER}\n"));
        wait_until_saved();
        assert_eq!(run(), "0.75\n");
        assert_eq!(objects(&project).len(), 7);
    };
    thread::scope(|scope| [false, true].map(|at_the_top| scope.spawn(move || check(at_the_top))).map(|check| check.join().expect("right")));
}

/// Clang writes `lib/num.h` for a header in the current folder, and not `./lib/num.h`. The same for `./src`.
#[test]
fn a_new_header_in_the_current_folder_is_seen() {
    let project = Project::new(&[
        ("kraken.toml", "[package]\nname = \"n\"\nversion = \"0.1.0\"\nentry = \"main.kr\"\n\n[c]\nsources = [\"n.c\"]\ninclude = [\"a\"]\n"),
        ("a/deep.h", "#define N 1\n"),
        ("lib/num.h", "#include \"deep.h\"\nint n(void);\nstatic inline int num(void) { return N; }\n"),
        ("n.c", "#include \"lib/num.h\"\nint n(void) { return N; }\n"),
        ("main.kr", "extern \"C\" from \"lib/num.h\" {\n    fn num() -> i32\n    fn n() -> i32\n}\nfn main() { print(num(), n()) }\n"),
    ]);
    let below = Project::new(&[
        ("src/deep.h", "#define N 1\n"),
        ("src/lib/num.h", "#include \"deep.h\"\nstatic inline int num(void) { return N; }\n"),
        ("src/main.kr", "extern \"C\" from \"lib/num.h\" {\n    fn num() -> i32\n}\nfn main() { print(num()) }\n"),
    ]);
    wait_until_saved();
    for path in ["src/main.kr", "./src/main.kr"] {
        assert_eq!(below.run(&["run", path]), "1\n");
    }
    below.write("src/lib/deep.h", "#define N 3\n");
    for path in ["src/main.kr", "./src/main.kr"] {
        assert_eq!(below.run(&["run", path]), "3\n", "{path}");
    }

    assert_eq!(project.run(&["run"]), "1 1\n");
    let first = objects(&project);
    assert_eq!(project.run(&["run"]), "1 1\n");
    assert_eq!(objects(&project), first, "nothing changed");
    project.write("lib/deep.h", "#define N 3\n");
    assert_eq!(project.run(&["run"]), "3 3\n");
}

/// Clang also looks into the folders of `CPATH`, and an empty part of it is the current folder.
#[test]
fn folders_for_clang_in_the_environment_are_looked_through() {
    let project = Project::new(&[
        ("main.kr", "extern \"C\" from \"num.h\" {\n    fn num() -> i32\n}\nfn main() { print(num()) }\n"),
        ("one/x.h", ""),
        ("two/num.h", "static inline int num(void) { return 2; }\n"),
        ("three/num.h", "static inline int num(void) { return 3; }\n"),
    ]);
    let run = |folders: &str| {
        let mut kraken = Command::new(env!("CARGO_BIN_EXE_kraken"));
        kraken.args(["run", "main.kr"]).current_dir(&project.0).env("XDG_CACHE_HOME", project.0.join("cache")).env("CPATH", folders);
        let out = kraken.output().expect("kraken runs");
        assert!(out.status.success(), "{folders}: {}", String::from_utf8_lossy(&out.stderr));
        text(&out.stdout)
    };
    wait_until_saved();
    assert_eq!([run("one:two"), run(":two/"), run("three")], ["2\n", "2\n", "3\n"]);
    let first = objects(&project);
    assert_eq!([run("one:two"), run(":two/"), run("three")], ["2\n", "2\n", "3\n"]);
    assert_eq!(objects(&project), first, "nothing changed");
    project.write("one/num.h", "static inline int num(void) { return 1; }\n");
    assert_eq!([run("one:two"), run(":two/"), run("three")], ["1\n", "2\n", "3\n"]);
    project.write("num.h", "static inline int num(void) { return 0; }\n");
    assert_eq!(run(":two/"), "0\n");
}

/// Each time, `n.h` or what it says changes without another size or time of a file that clang has read.
#[test]
fn a_header_that_clang_would_find_now_is_seen() {
    let manifest = "[package]\nname = \"n\"\nversion = \"0.1.0\"\n\n[c]\nsources = [\"c/n.c\"]\ninclude = [\"a\", \"b\"]\n";
    let program = "extern \"C\" from \"num.h\" {\n    fn num() -> i32\n    fn n() -> i32\n}\nfn main() { print(num(), n()) }\n";
    let num = "#include <lib/n.h>\nint n(void);\nstatic inline int num(void) { return N; }\n";
    let old = SystemTime::now() - Duration::from_secs(9 * 3600);
    let write = |project: &Project, path: &str, text: &str| {
        project.write(path, text);
        fs::File::open(project.0.join(path)).expect("the file").set_modified(old).expect("another time");
    };
    let cases = [
        ("the same size and time", "b/lib/n.h", "3 3\n"),
        ("an earlier folder", "a/lib/n.h", "3 3\n"),
        // Only the C file names it in quotes, and it is in this folder.
        ("the folder of the C file", "c/lib/n.h", "1 3\n"),
        ("the folder of the Kraken file", "src/lib/n.h", "3 1\n"),
        ("a header of the system", "a/limits.h", "1 1\n"),
        ("a name that clang doesn't use", "b/n.h", "1 1\n"),
    ];
    let projects = cases.map(|_| {
        let project = Project::new(&[]);
        write(&project, "kraken.toml", manifest);
        write(&project, "a/lib/other.h", "");
        write(&project, "b/lib/n.h", "#include <limits.h>\n#define N 1\n");
        write(&project, "b/num.h", num);
        write(&project, "c/n.c", "#include \"lib/n.h\"\nint n(void) { return N; }\n");
        write(&project, "src/main.kr", program);
        project
    });
    wait_until_saved();
    let check = |project: &Project, (name, path, want): (&str, &str, &str)| {
        let before = project.run(&["run"]);
        assert_eq!(before, "1 1\n", "{name}");
        let first = objects(project);
        assert_eq!(project.run(&["run"]), before, "{name}");
        assert_eq!(objects(project), first, "{name}: nothing changed");
        write(project, path, if path.ends_with("limits.h") { "" } else { "#include <limits.h>\n#define N 3\n" });
        // The new one is too young for a list, so clang looks again.
        assert_eq!(project.run(&["run"]), want, "{name}");
        assert_ne!(objects(project), first, "{name}");
        wait_until_saved();
        assert_eq!(project.run(&["run"]), want, "{name}");
        let last = objects(project);
        assert_eq!(project.run(&["run"]), want, "{name}");
        assert_eq!(objects(project), last, "{name}: compiled only once");
    };
    thread::scope(|scope| {
        let checks: Vec<_> = projects.iter().zip(cases).map(|(project, case)| scope.spawn(move || check(project, case))).collect();
        checks.into_iter().for_each(|check| check.join().expect("right"));
    });
}

/// Tasks have a stack like the one of the main thread, and a C function that waits doesn't stop other tasks.
#[test]
fn c_works_in_tasks() {
    let source = r#"#include "jobs.h"
#include <string.h>
#include <unistd.h>
void wait_ms(int ms) { usleep((useconds_t)ms * 1000); }
int large(int seed) {
    unsigned char bytes[4 << 20];
    memset(bytes, seed, sizeof bytes);
    wait_ms(20);
    int sum = 0;
    for (size_t i = 0; i < sizeof bytes; i += 4096) sum += bytes[i];
    return sum;
}
"#;
    let program = r#"import "std/sync"

extern "C" from "jobs.h" {
    fn wait_ms(ms: i32)
    fn large(seed: i32) -> i32
}

fn wait_long(done: sync.Sender[int]) {
    wait_ms(2000)
    done.send(1)
}

fn use_much(done: sync.Sender[int]) {
    done.send(large(3) as int)
}

fn main() {
    let slow = sync.Channel[int].new(100)
    let quick = sync.Channel[int].new(100)
    // More than most computers have processors.
    for i in 0..32 { sync.spawn1(wait_long, slow.sender.share()) }
    for i in 0..64 { sync.spawn1(use_much, quick.sender.share()) }
    let mut sum = 0
    for i in 0..64 { sum += quick.receiver.recv() else 0 }
    let early = slow.receiver.try_recv() else 0
    print("large", sum, early)
    let mut ended = 0
    for i in 0..32 { ended += slow.receiver.recv() else 0 }
    print("slow", ended)
}
"#;
    let manifest = MANIFEST.replace("store", "jobs");
    let header = "void wait_ms(int ms);\nint large(int seed);\n";
    let project = Project::new(&[("kraken.toml", &manifest), ("c/jobs.h", header), ("c/jobs.c", source), ("src/main.kr", program)]);
    for mode in ["--debug", "--release"] {
        assert_eq!(project.run(&["run", mode]), "large 196608 0\nslow 32\n", "{mode}");
    }
    // The end of the stack of a task is noticed in C as well.
    project.write("src/main.kr", &program.replace("large(3)", "larger(3)").replace("fn large(", "fn larger("));
    project.write("c/jobs.h", &header.replace("large(", "larger("));
    project.write("c/jobs.c", &source.replace("large(", "larger(").replace("4 << 20", "12 << 20"));
    let out = project.kraken(&["run"]);
    let error = text(&out.stderr);
    assert!(!out.status.success() && error.contains("stack overflow"), "{error}");
}

#[test]
fn a_mistake_in_the_c_code_is_shown() {
    let project = Project::with_library(PROGRAM);
    project.write("c/store.c", "#include \"store.h\"\nint fill(void *out, int c, size_t n) { return wrong; }\n");
    let error = project.build_error(&[]);
    assert!(error.contains("c/store.c") && error.contains("'wrong'"), "{error}");
    assert!(!error.contains("panicked"), "{error}");
}

#[test]
fn missing_headers_and_functions_have_help() {
    let cases = [
        (
            "extern \"C\" from \"not_there.h\" {\n    fn f(x: i32) -> i32\n}\nfn main() { print(f(1)) }\n",
            r#"error: the C header "not_there.h" wasn't found
 --> main.kr:1:17
  |
1 | extern "C" from "not_there.h" {
  |                 ^^^^^^^^^^^^^
  = help: install the library that it belongs to, or add its folder to `include` in `[c]` inside `kraken.toml`

"#,
        ),
        (
            "extern \"C\" from \"broken.h\" {\n    fn f(x: i32) -> i32\n}\nfn main() { print(f(1)) }\n",
            r#"error: clang found a mistake in "broken.h"
 --> main.kr:1:17
  |
1 | extern "C" from "broken.h" {
  |                 ^^^^^^^^^^
  = note: ./broken.h:2:7: error: unknown type name 'number'
  = help: if it needs another header before it, add an empty block for that one: `extern "C" from "stdio.h" {}`

"#,
        ),
        (
            "extern \"C\" from \"some.h\" {\n    struct sone\n    struct kind\n}\nfn main() {}\n",
            r#"error: C has no type `sone` in "some.h"
 --> main.kr:2:12
  |
2 |     struct sone
  |            ^^^^

error: `kind` is an `enum` in C
 --> main.kr:3:12
  |
3 |     struct kind
  |            ^^^^
  = help: write `i32` where C has it

"#,
        ),
        (
            "extern \"C\" from \"some.h\" {\n    fn one(x: i32) -> i32\n}\nfn main() { print(one(1)) }\n",
            "error: the code of the C function `one` wasn't found, only its declaration in \"some.h\"
help: add its library to `link`, or its C file to `sources`, in `[c]` inside `kraken.toml`
",
        ),
        (
            "extern \"C\" from \"some.h\" {\n    fn one(x: i32) -> i32\n    fn two(x: i32) -> i32\n}\nfn main() { print(one(1) + two(2)) }\n",
            "error: the code of these C functions wasn't found, only their declarations: `one`, `two`
help: add its library to `link`, or its C file to `sources`, in `[c]` inside `kraken.toml`
",
        ),
    ];
    for (program, want) in cases {
        let project = Project::new(&[
            ("main.kr", program),
            ("broken.h", "int g(int x);\nint f(number x);\n"),
            ("some.h", "struct some;\nenum kind { A, B };\nint one(int x);\nint two(int x);\n"),
        ]);
        assert_eq!(project.build_error(&["main.kr"]), want);
    }
    // Another block with its header is enough here.
    let project = Project::new(&[
        ("main.kr", "extern \"C\" from \"types.h\" {}\nextern \"C\" from \"needs.h\" {\n    fn f(x: i32) -> i32\n}\nfn main() { print(f(1)) }\n"),
        ("types.h", "typedef int number;\n"),
        ("needs.h", "static inline int f(number x) { return x + 1; }\n"),
    ]);
    assert_eq!(project.run(&["run", "main.kr"]), "2\n");
}

#[test]
fn c_pointers_are_values() {
    let program = r#"extern "C" from "stdlib.h" {
    fn malloc(n: usize) -> *mut u8?
    fn free(p: *mut u8?)
}

struct Room { start: *mut u8, name: str }
struct Rooms { all: [*mut u8], last: *mut u8?, maybe: (*mut u8?)? }
struct Pair[A, B] { a: A, b: B }

fn same[T](x: T) -> T { return x }
fn first[T](items: &[T]) -> T? {
    for x in items { return x.copy() }
    return none
}
fn only_read(p: *u8) -> *u8 { return p }

fn main() {
    let p = malloc(4) else { return }
    let q = malloc(4) else { return }
    let mut last: *mut u8? = none
    print(p == p.copy(), p == q, last == none)
    last = p
    print(last == none, only_read(p) == only_read(p), only_read(p) != only_read(q))
    print(Room(start: p, name: str("a")) == Room(start: p, name: str("a")))
    let rooms = Rooms(all: [p, q], last: none, maybe: none)
    print(rooms == rooms.copy(), rooms.all.contains(q), rooms.all.len())
    let pair = Pair[*mut u8, int](a: same[*mut u8](p), b: 3)
    print(pair == Pair(a: same(p), b: 3))
    let found = first(&[q, p]) else { return }
    print(found == q, found == p)
    free(p)
    free(q)
    free(none)
}
"#;
    let project = Project::new(&[("main.kr", program)]);
    let want = "true false true\nfalse true true\ntrue\ntrue true 2\ntrue\ntrue false\n";
    for mode in ["--debug", "--release"] {
        assert_eq!(project.run(&["run", mode, "main.kr"]), want, "{mode}");
    }
}

/// An `else` must not hide which pointer C gets: a value, a list or a part of one.
#[test]
fn a_pointer_for_c_can_have_an_else() {
    let header = "static inline int sum(const int *p, int n) { int all = 0; for (int i = 0; i < n; i++) all += p[i]; return all; }
static inline int add(int *to, int n) { return *to += n; }
";
    let program = r#"extern "C" from "sum.h" {
    fn sum(p: *i32, n: i32) -> i32
    fn add(to: *mut i32, n: i32) -> i32
}

struct Parts { some: &[i32]?, one: &i32? }

fn maybe(xs: &mut [i32], n: int) -> &mut i32? { return n > 0 ? &mut xs[0] : none }

fn load(n: int) -> [i32] fails str {
    if n == 0 { fail "nothing" }
    return [100i32, 200]
}

fn main() {
    let all = [1i32, 2, 3, 4]
    let mut changed = [10i32, 20]
    for n in 0..2 {
        let parts = Parts(some: n > 0 ? all[2..] : none, one: n > 0 ? &all[3] : none)
        print(sum(parts.some else all[..2], 2), sum(parts.one else &all[0], 1), sum(&(load(n) else [5, 6]), 2))
        print(add(maybe(&mut changed, n) else &mut changed[1], 1), changed)
        print(sum(parts.some else { continue }, 2))
    }
}
"#;
    let project = Project::new(&[("sum.h", header), ("main.kr", program)]);
    let want = "3 1 11\n21 [10, 21]\n7 4 300\n11 [11, 21]\n7\n";
    for mode in ["--debug", "--release"] {
        assert_eq!(project.run(&["run", mode, "main.kr"]), want, "{mode}");
    }
}

/// C only gets an address, so the arguments after it can read the data. They can't move or change it, and when C runs,
/// nothing else may point there.
#[test]
fn arguments_after_a_pointer_can_read_the_data() {
    let header = "typedef struct { int n; int items[2]; } box;
static inline int fill(int *p, unsigned long n) { for (unsigned long i = 0; i < n; i++) p[i] = (int)n; return (int)n; }
static inline int two(int *p, unsigned long n, int *q, unsigned long m) { return fill(p, n) + fill(q, m); }
static inline int copy(int *to, const int *from) { return *to = *from; }
static inline int add(box *b, int n) { return b->n += n; }
";
    let start = r#"extern "C" from "fill.h" {
    struct box { n: i32, items: [i32; 2] }
    fn fill(p: *mut i32, n: usize) -> i32
    fn two(p: *mut i32, n: usize, q: *mut i32, m: usize) -> i32
    fn copy(to: *mut i32, from: *i32) -> i32
    fn add(b: *mut box, n: i32) -> i32
}
struct Held { p: &i32 }
fn size(xs: &[i32]) -> usize { return xs.len() }
fn grow(xs: &mut [i32]) -> usize {
    xs.push(1)
    return xs.len()
}
fn take(xs: [i32]) -> usize { return xs.len() }
fn hold(h: &mut Held from p, p: &i32) -> usize {
    h.p = p
    return 1
}
fn in_kraken(xs: &mut [i32], n: usize) { xs[0] = n as i32 }
"#;
    let main = r#"fn all_of(xs: &mut [i32]) -> i32 {
    fill(xs, xs.len())
    xs[0] = 7
    return fill(&mut xs[1], xs.len() - 1)
}
fn main() {
    let mut xs: [i32] = [1, 2, 3]
    let mut b = box(n: 2, items: [5, 6])
    print(fill(&mut xs, xs.len()), xs)
    print(fill(&mut xs, size(&xs) - xs[0] as usize + 2), xs)
    print(all_of(&mut xs), xs)
    print(two(&mut xs, xs.len(), &mut b.items, b.items.len()), xs, b.items)
    print(add(&mut b, b.n), two(&mut b.items, b.items.len(), &mut b.n, 1), b.n)
    let mut lists: [[i32]] = [[1, 2], [3]]
    print(fill(&mut lists[0], lists[1].len()), fill(&mut lists[1], lists[1].len()), lists)
}
"#;
    let project = Project::new(&[("fill.h", header), ("main.kr", &format!("{start}{main}"))]);
    let want = "3 [3, 3, 3]\n2 [2, 2, 3]\n2 [7, 2, 2]\n5 [3, 3, 3] [2, 2]\n4 3 1\n1 1 [[1, 2], [1]]\n";
    for mode in ["--debug", "--release"] {
        assert_eq!(project.run(&["run", mode, "main.kr"]), want, "{mode}");
    }

    let twice = "cannot borrow `xs` more than once in the same call when one borrow is `&mut`";
    let kept = "cannot modify `xs` while `h` keeps a borrow of it from the same statement";
    let wrong = [
        ("fill(&mut xs, grow(&mut xs))", twice),
        ("fill(&mut xs, fill(&mut xs, 1) as usize)", twice),
        ("fill(&mut xs, take(xs))", "cannot move `xs` while it is borrowed"),
        ("fill(&mut xs, if true { xs.push(1); 1 } else { 0 })", "cannot push into `xs` while it is borrowed"),
        ("fill(&mut xs, if true { xs = []; 1 } else { 0 })", "cannot reassign `xs` while it is borrowed"),
        ("copy(&mut xs, &xs)", twice),
        ("copy(&mut xs[0], &xs[1])", twice),
        ("two(&mut xs, xs.len(), &mut xs, xs.len())", twice),
        ("fill(&mut xs, hold(&mut h, &xs[0]))", kept),
        ("in_kraken(&mut xs, xs.len())", "cannot use `xs` while it is mutably borrowed"),
    ];
    for (call, message) in wrong {
        let main = format!("fn main() {{\n    let mut xs: [i32] = [1, 2]\n    let y: i32 = 1\n    let mut h = Held(p: &y)\n    {call}\n    print(*h.p)\n}}\n");
        project.write("main.kr", &format!("{start}{main}"));
        let error = project.build_error(&["main.kr"]);
        assert!(error.contains(message), "{call}: {error}");
    }
}

#[test]
fn null_from_c_without_a_question_mark_stops_the_program() {
    let program = r#"import "std/c"

extern "C" from "stdlib.h" {
    fn getenv(name: *u8) -> *u8
}

fn main() {
    let name = c.text("KRAKEN_IS_NOT_SET") else { return }
    print("before")
    print(c.read_text(getenv(&name)) else str("?"))
}
"#;
    let project = Project::new(&[("main.kr", program)]);
    for mode in ["--debug", "--release"] {
        let out = project.kraken(&["run", mode, "main.kr"]);
        assert_eq!((out.status.code(), text(&out.stdout).as_str()), (Some(1), "before\n"), "{mode}");
        let error = "kraken panic: the C function `getenv` gave null, but its type has no `?`\n  --> main.kr:10:23\n     \
                     in main\n";
        assert_eq!(text(&out.stderr), error, "{mode}");
    }
    project.write("main.kr", &program.replace("-> *u8", "-> *u8?").replace("getenv(&name))", "getenv(&name) else { return })"));
    assert_eq!(project.run(&["run", "main.kr"]), "before\n");
}

/// The linker drops code that nothing uses, but not what only C calls, or what runs before the program.
#[test]
fn c_code_that_only_c_uses_stays() {
    let program = "extern \"C\" from \"steps.h\" {\n    fn answer() -> i32\n}\nfn main() {\n    print(answer())\n}\n";
    let project = Project::new(&[
        ("kraken.toml", "[package]\nname = \"steps\"\nversion = \"0.1.0\"\n\n[c]\nsources = [\"c/steps.c\", \"c/more.c\"]\ninclude = [\"c\"]\n"),
        ("c/steps.h", "int answer(void);\nint add_one(int n);\nextern int ready;\n"),
        ("c/steps.c", "#include \"steps.h\"\nstatic int (*const steps[])(int) = {add_one};\nint answer(void) { return steps[0](ready); }\n"),
        ("c/more.c", "#include \"steps.h\"\nint ready;\n__attribute__((constructor)) static void start(void) { ready = 41; }\nint add_one(int n) { return n + 1; }\n"),
        ("src/main.kr", program),
    ]);
    for program in [program.to_string(), with_more_functions(program)] {
        project.write("src/main.kr", &program);
        for mode in ["--debug", "--release"] {
            assert_eq!(project.run(&["run", mode]), "42\n", "{mode}");
        }
    }
}

/// A finished program has no list of its functions for others. With C parts it has one, because C code can load a
/// library that calls functions of the program.
#[cfg(target_os = "macos")]
#[test]
fn only_a_program_with_c_shows_its_functions() {
    let shown = |project: &Project, bin: &str| {
        let out = Command::new("nm").arg("-gU").arg(project.0.join(bin)).output().expect("nm runs");
        text(&out.stdout)
    };
    let plain = "fn twice(n: int) -> int { return 2 * n }\nfn main() {\n    print(twice(21))\n}\n";
    let project = Project::new(&[("main.kr", plain)]);
    for program in [plain.to_string(), with_more_functions(plain).replace("more_0(1) != 1", "more_1(1) != 2")] {
        project.write("main.kr", &program);
        assert_eq!(project.run(&["run", "--release", "main.kr"]), "42\n");
        project.run(&["build", "--release", "main.kr", "-o", "plain"]);
        assert_eq!(shown(&project, "plain"), "");
    }

    let program = r#"
import "std/c"

extern "C" from "host.h" {
    fn load_and_ask(path: *u8, n: i32) -> i32
}

fn main() {
    let path = c.text("./plugin.dylib") else { return }
    print(load_and_ask(&path, 20))
}
"#;
    let host = r#"#include "host.h"
#include <dlfcn.h>
__attribute__((used)) int host_twice(int n) { return 2 * n; }
int load_and_ask(const char* path, int n) {
    void* library = dlopen(path, RTLD_NOW);
    return library != 0 ? ((int (*)(int))dlsym(library, "ask"))(n) : -1;
}
"#;
    let project = Project::new(&[
        ("kraken.toml", "[package]\nname = \"host\"\nversion = \"0.1.0\"\n\n[c]\nsources = [\"c/host.c\"]\ninclude = [\"c\"]\n"),
        ("c/host.h", "int load_and_ask(const char* path, int n);\n"),
        ("c/host.c", host),
        ("plugin.c", "int host_twice(int n);\nint ask(int n) { return host_twice(n) + 1; }\n"),
        ("src/main.kr", program),
    ]);
    let args = ["-dynamiclib", "-undefined", "dynamic_lookup", "plugin.c", "-o", "plugin.dylib"];
    let made = Command::new("clang").args(args).current_dir(&project.0).status().expect("clang runs");
    assert!(made.success());
    for program in [program.to_string(), with_more_functions(program)] {
        project.write("src/main.kr", &program);
        for mode in ["--debug", "--release"] {
            assert_eq!(project.run(&["run", mode]), "41\n", "{mode}");
        }
    }
}

#[test]
fn tests_can_call_c() {
    let test = "\ntest \"C\" {\n    assert(half(3.0) == 1.5)\n    assert(TWICE(4) == 8)\n}\n";
    let project = Project::with_library(&format!("{PROGRAM}{test}"));
    let out = project.run(&["test"]);
    assert!(out.contains("1 passed, 0 failed"), "{out}");
}

const OBJECTIVE_C_MANIFEST: &str = r#"[package]
name = "items"
version = "0.1.0"

[c]
frameworks = ["CoreFoundation"]
sources = ["mac/items.m"]
include = ["mac"]
"#;

const ITEMS_HEADER: &str = "int length(const char *text);\nvoid make_item(void);\nint items_closed(void);\nint is_first_thread(void);\n";

/// It uses the framework Foundation, which `kraken.toml` doesn't name.
const ITEMS: &str = r#"#import <Foundation/Foundation.h>
#import "items.h"

static int closed = 0;

@interface Item : NSObject
@end

@implementation Item
- (void)dealloc { closed += 1; }
@end

int length(const char *text) {
    @autoreleasepool { return (int)[@(text) length]; }
}
void make_item(void) { [[Item new] hash]; }
int items_closed(void) { return closed; }
int is_first_thread(void) { return [NSThread isMainThread]; }
"#;

const ITEMS_PROGRAM: &str = r#"import "std/c"
import "std/sync"

extern "C" from "items.h" {
    fn length(text: *u8) -> i32
    fn make_item()
    fn items_closed() -> i32
    fn is_first_thread() -> i32
}
extern "C" from "CoreFoundation/CoreFoundation.h" {
    fn CFAbsoluteTimeGetCurrent() -> f64
}

fn main() {
    let text = c.text("größer") else { return }
    print("length", length(&text), CFAbsoluteTimeGetCurrent() > 0.0)
    for i in 0..3 { make_item() }
    print("closed", items_closed())
    // Windows and buttons only work in the first thread, so `main` has to stay there, also after it has waited.
    let mut others = 0
    for i in 0..50 {
        let task = sync.spawn(|| is_first_thread() as int)
        others += task.wait()
    }
    print("first thread", is_first_thread(), others)
}

test "Objective-C" { assert(is_first_thread() == 1) }
"#;

fn with_objective_c() -> Project {
    Project::new(&[
        ("kraken.toml", OBJECTIVE_C_MANIFEST),
        ("mac/items.h", ITEMS_HEADER),
        ("mac/items.m", ITEMS),
        ("src/main.kr", ITEMS_PROGRAM),
    ])
}

/// With ARC, so an object is closed when nothing uses it any more.
#[cfg(target_os = "macos")]
#[test]
fn objective_c_is_built_with_the_program() {
    let project = with_objective_c();
    for program in [ITEMS_PROGRAM.to_string(), with_more_functions(ITEMS_PROGRAM)] {
        project.write("src/main.kr", &program);
        for mode in ["--debug", "--release"] {
            assert_eq!(project.run(&["run", mode]), "length 6 true\nclosed 3\nfirst thread 1 0\n", "{mode}");
        }
    }
    let out = project.run(&["test"]);
    assert!(out.contains("1 passed, 0 failed"), "{out}");

    // Nothing else is needed for it, and no framework if the file uses none.
    project.write("kraken.toml", &OBJECTIVE_C_MANIFEST.replace("frameworks = [\"CoreFoundation\"]\n", ""));
    project.write("mac/items.m", "int length(const char *text) { @autoreleasepool { return text[0]; } }\n");
    project.write("src/main.kr", "extern \"C\" from \"items.h\" {\n    fn length(text: *u8) -> i32\n}\nfn main() { print(length(&(65 as u8))) }\n");
    assert_eq!(project.run(&["run"]), "65\n");
}

#[cfg(target_os = "macos")]
#[test]
fn objective_c_is_compiled_again_only_after_a_change() {
    let project = with_objective_c();
    wait_until_saved();
    let first_line = || project.run(&["run"]).lines().next().map(str::to_string);
    assert_eq!(first_line().as_deref(), Some("length 6 true"));
    let first = objects(&project);
    assert_eq!(first.len(), 4, "two objects and their lists: {first:?}");
    assert_eq!(first_line().as_deref(), Some("length 6 true"));
    assert_eq!(objects(&project), first, "nothing changed");
    // Also a header of its own.
    project.write("mac/items.h", &format!("{ITEMS_HEADER}#define length(text) length(text) + 1\n"));
    project.write("mac/items.m", &ITEMS.replace("int length(const char *text)", "int (length)(const char *text)"));
    assert_eq!(first_line().as_deref(), Some("length 6 true"), "the function is called, and not the macro");
    project.write("mac/items.m", &ITEMS.replace("[@(text) length]", "[@(text) length] * 2"));
    assert!(project.build_error(&[]).contains("could not build the Objective-C file `mac/items.m`"));
    project.write("mac/items.h", ITEMS_HEADER);
    assert_eq!(first_line().as_deref(), Some("length 12 true"));
}

#[cfg(target_os = "macos")]
#[test]
fn mistakes_with_frameworks_and_objective_c_have_help() {
    let project = with_objective_c();
    let error_with = |manifest: &str| {
        project.write("kraken.toml", manifest);
        project.build_error(&[])
    };
    project.write("mac/items.mm", ITEMS);
    assert_eq!(
        error_with(&OBJECTIVE_C_MANIFEST.replace("items.m", "items.mm")),
        "error: `sources` can only have `.c` and `.m` files
 --> kraken.toml:7:12
  |
7 | sources = [\"mac/items.mm\"]
  |            ^^^^^^^^^^^^^^
  = help: Kraken can't build C++: make a library of it, and add that to `link`

"
    );
    assert_eq!(
        error_with(&OBJECTIVE_C_MANIFEST.replace("CoreFoundation", "CoreFundation")),
        "error: the framework `CoreFundation` wasn't found
help: check its name: a framework of macOS is called like its folder in /System/Library/Frameworks
"
    );

    // What the functions of a framework need, if no `.m` file imports it.
    let manifest = OBJECTIVE_C_MANIFEST.replace("frameworks = [\"CoreFoundation\"]\n", "");
    let program = "extern \"C\" from \"CoreGraphics/CoreGraphics.h\" {\n    fn CGMainDisplayID() -> u32\n}\nfn main() { print(CGMainDisplayID()) }\n";
    project.write("mac/items.m", "");
    project.write("src/main.kr", program);
    assert_eq!(
        error_with(&manifest),
        "error: the code of the C function `CGMainDisplayID` wasn't found, only its declaration in \"CoreGraphics/CoreGraphics.h\"
help: add its framework to `kraken.toml`: `frameworks = [\"CoreGraphics\"]` in `[c]`
"
    );
    // The same for a C file, which has no modules.
    project.write("src/main.kr", "extern \"C\" from \"items.h\" {\n    fn items_closed() -> i32\n}\nfn main() { print(items_closed()) }\n");
    project.write("mac/plain.c", "#include <CoreFoundation/CoreFoundation.h>\nint items_closed(void) { return CFAbsoluteTimeGetCurrent() > 0; }\n");
    let error = error_with(&manifest.replace("items.m", "plain.c"));
    assert!(error.starts_with("error: something that the C code uses wasn't found:\nUndefined symbols"), "{error}");
    assert!(error.contains("CFAbsoluteTimeGetCurrent") && error.contains("its framework to `frameworks`"), "{error}");
    project.write("kraken.toml", &OBJECTIVE_C_MANIFEST.replace("items.m", "plain.c"));
    assert_eq!(project.run(&["run"]), "1\n");

    // Each project of Xcode has a file like this one.
    project.write("mac/main.m", "#import <Foundation/Foundation.h>\nint items_closed(void) { return 1; }\nint main(void) { return 0; }\n");
    assert_eq!(
        error_with(&manifest.replace("items.m", "main.m")),
        "error: `mac/main.m` has a `main` too, but the program starts in the one of Kraken
help: give it another name, or take the file out of `sources` in `[c]` inside `kraken.toml`
"
    );
    project.write("kraken.toml", &OBJECTIVE_C_MANIFEST.replace("items.m", "plain.c"));

    // A header with Objective-C in it, or in a header that it imports.
    let line = "extern \"C\" from \"items.h\" {\n";
    for header in ["int items_closed(void);\n@class NSString;\n", "#import <Foundation/Foundation.h>\nint items_closed(void);\n"] {
        project.write("mac/items.h", header);
        let error = project.build_error(&[]);
        assert!(error.starts_with("error: there is Objective-C in \"items.h\", and Kraken can only use C\n --> src/main.kr:1:17\n"), "{error}");
        assert!(error.contains(line) && error.contains("put it between `#ifdef __OBJC__` and `#endif`"), "{error}");
    }
    project.write("mac/items.h", "#ifdef __OBJC__\n#import <Foundation/Foundation.h>\n@class Item;\n#endif\nint items_closed(void);\n");
    assert_eq!(project.run(&["run"]), "1\n");
}

#[cfg(not(target_os = "macos"))]
#[test]
fn only_a_mac_can_build_objective_c() {
    let project = with_objective_c();
    let want = "error: the framework `CoreFoundation` is a part of macOS, so this can only be built on a Mac
 --> kraken.toml:6:15
  |
6 | frameworks = [\"CoreFoundation\"]
  |               ^^^^^^^^^^^^^^^^
  = help: `kraken check` works on every computer

error: `mac/items.m` is Objective-C, which can only be built on a Mac
 --> kraken.toml:7:12
  |
7 | sources = [\"mac/items.m\"]
  |            ^^^^^^^^^^^^^
  = help: `kraken check` works on every computer

";
    assert_eq!(project.build_error(&[]), want);
    for command in ["run", "test"] {
        let out = project.kraken(&[command]);
        assert_eq!(out.status.code(), Some(1), "{command}");
        assert!(text(&out.stderr).starts_with(want), "{command}: {}", text(&out.stderr));
    }
    project.run(&["check"]);
}
