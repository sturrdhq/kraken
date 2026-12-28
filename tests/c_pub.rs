//! What C declares can be `pub`. Then the other files of a program use it, and clang still compares it only once.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::thread;

const PROGRAM_OUT: &str = include_str!("c_pub/main.txt");

/// Two files with blocks, where the second one uses a struct of the first one.
const BOXES: &str = "extern \"C\" from \"a.h\" {
    pub struct box { w: i32, h: f32, name: [u8; 4], next: *mut box? }
    pub struct lid
    pub fn made(w: i32) -> *mut box
}
";
const BOXES_HEADER: &str = "#ifndef A_H
#define A_H
#include <stdlib.h>
struct lid { int l; };
struct box { int w; float h; char name[4]; struct box *next; };
static inline struct box *made(int w) { struct box *b = calloc(1, sizeof *b); b->w = w; return b; }
#endif
";
const WIDTH: &str = "import \"a\"\n\nextern \"C\" from \"b.h\" {\n    pub fn width(b: *mut a.box) -> i32\n}\n";
const PRINT_WIDTH: &str = "import \"a\"\nimport \"b\"\n\nfn main() { print(b.width(a.made(4))) }\n";

/// A copy of the project in `tests/c_pub`, which is removed at the end.
struct Project(PathBuf);

impl Project {
    fn new(name: &str) -> Self {
        let project = Self(env::temp_dir().join(format!("kraken_c_pub_{name}_{}", std::process::id())));
        copy(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/c_pub"), &project.0);
        project
    }

    /// A program of `main.kr`, `a.kr` and `b.kr`, with the header for `b.kr`.
    fn with_boxes(name: &str, main: &str, b: &str, header: &str) -> Self {
        let project = Self(env::temp_dir().join(format!("kraken_c_pub_{name}_{}", std::process::id())));
        fs::create_dir_all(&project.0).expect("a new folder");
        for (path, text) in [("main.kr", main), ("a.kr", BOXES), ("a.h", BOXES_HEADER), ("b.kr", b), ("b.h", header)] {
            fs::write(project.0.join(path), text).expect("a new file");
        }
        project
    }

    fn change(&self, path: &str, old: &str, new: &str) {
        let path = self.0.join(path);
        let text = fs::read_to_string(&path).expect("a file");
        assert!(text.contains(old), "{old}");
        fs::write(&path, text.replace(old, new)).expect("a new file");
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
        String::from_utf8_lossy(&out.stdout).into_owned()
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("a new folder");
    for entry in fs::read_dir(from).expect("a folder").map(|entry| entry.expect("an entry")) {
        let to = to.join(entry.file_name());
        match entry.path() {
            path if path.is_dir() => copy(&path, &to),
            path => _ = fs::copy(path, to).expect("a copy"),
        }
    }
}

/// Six files declare something of C. Two of them have the same names for other things, and two have a struct and a
/// function called `stat`.
#[test]
fn other_files_can_use_it() {
    let project = Project::new("use");
    thread::scope(|scope| {
        for args in [["run", "--release"], ["run", "--debug"]] {
            let project = &project;
            scope.spawn(move || assert_eq!(project.run(&args), PROGRAM_OUT, "{args:?}"));
        }
    });
    assert_eq!(project.run(&["lint"]), "7 files checked, no problems\n");
}

/// Each block is compared in the file that has it, and not again for a file that imports it.
#[test]
fn each_block_is_compared_once() {
    let project = Project::new("once");
    project.run(&["run"]);
    let files = fs::read_dir(project.0.join("cache/kraken")).expect("the cache");
    let names = files.map(|file| file.expect("a file").file_name().into_string().expect("a name"));
    let objects: Vec<String> = names.filter(|name| name.starts_with("c-") && name.ends_with(".o")).collect();
    assert_eq!(objects.len(), 6, "{objects:?}");
}

/// The header of a function can write the struct in another way than the header of the file that declares it.
#[test]
fn functions_and_fields_with_a_struct_of_another_file() {
    let same = "#include \"a.h\"\n";
    let only_the_name = "struct box; static inline int width(struct box *b) { return *(int *)b; }\n";
    let any_pointer = "static inline int width(void *b) { return *(int *)b; }\n";
    let list = format!("{same}static inline int width(struct box b[], int n) {{ return b[n - 1].w; }}\n");
    let with_list = "import { box as Box } from \"a\"\n\nextern \"C\" from \"b.h\" {\n    pub fn width(b: *mut Box, n: i32) -> i32\n}\n";
    let called = format!("{same}static inline int each(void (*f)(void *, struct box *), void *data) {{ struct box b = {{3}}; f(data, &b); f(data, &b); return 2; }}\n");
    let with_called = "import \"a\"\n\nextern \"C\" from \"b.h\" {\n    pub fn each(f: &mut fn(f.data, *mut a.box), f.data) -> i32\n}\n";
    let fields = format!(
        "{same}struct pair {{ int n; struct box one; struct box two[2]; struct lid *lid; }};
static inline int sum(const struct pair *p) {{ return p->one.w + p->two[1].w + p->n; }}\n"
    );
    let with_fields = "import \"a\"\n\nextern \"C\" from \"b.h\" {\n    pub struct pair { n: i32, one: a.box, two: [a.box; 2], lid: *mut a.lid? }\n    pub fn sum(p: *pair) -> i32\n}\n";
    let use_fields = "import \"a\"
import \"b\"

fn main() {
    let one = a.box(w: 1, h: 0.5, name: [104, 105, 0, 0], next: none)
    let two = a.box(w: 20, h: 1.5, name: [0; 4], next: none)
    let p = b.pair(n: 300, one: one.copy(), two: [one, two], lid: none)
    print(b.sum(&p), p.two[1].h, p.one.name)
}
";
    let use_list = PRINT_WIDTH.replace("made(4)", "made(7), 1");
    let use_called = "import \"b\"\n\nfn main() {\n    let mut n = 0\n    print(b.each(|_b| n += 1), n)\n}\n";
    let check = |name: &str, main: &str, b: &str, header: &str, want: &str| {
        assert_eq!(Project::with_boxes(name, main, b, header).run(&["run", "main.kr"]), want, "{name}");
    };
    thread::scope(|scope| {
        scope.spawn(|| check("name", PRINT_WIDTH, WIDTH, only_the_name, "4\n"));
        scope.spawn(|| check("pointer", PRINT_WIDTH, WIDTH, any_pointer, "4\n"));
        scope.spawn(|| check("list", &use_list, with_list, &list, "7\n"));
        scope.spawn(|| check("called", use_called, with_called, &called, "2 2\n"));
        scope.spawn(|| check("fields", use_fields, with_fields, &fields, "321 1.5 [104, 105, 0, 0]\n"));
    });
}

/// A header without a guard can only be included once in a C file. So two blocks for it don't include it twice.
#[test]
fn two_blocks_for_a_header_without_a_guard() {
    let header = "struct pair { int one; int two; };\nstatic int sum(const struct pair *p) { return p->one + p->two; }\n";
    let b = "extern \"C\" from \"b.h\" {\n    pub struct pair { one: i32, two: i32 }\n}\n\nextern \"C\" from \"b.h\" {\n    pub fn sum(p: *pair) -> i32\n}\n";
    let main = "import \"b\"\n\nfn main() { print(b.sum(&b.pair(one: 1, two: 2))) }\n";
    assert_eq!(Project::with_boxes("twice", main, b, header).run(&["run", "main.kr"]), "3\n");
}

/// Both headers have a struct with this name, but it isn't the same one.
#[test]
fn another_struct_with_the_same_name() {
    let headers = [
        ("size", "int w;", "w"),
        ("type", "float w; float h; char name[4]; struct box *next;", "w"),
        ("field", "int width; float h; char name[4]; struct box *next;", "width"),
        ("order", "float h; int w; char name[4]; struct box *next;", "w"),
        ("number", "int w; float h; char name[4]; long long next;", "w"),
        ("list", "int w; float h; char name[4]; char next[8];", "w"),
        ("items", "int w; float h; short name[2]; struct box *next;", "w"),
        ("one", "int w; float h; int name; struct box *next;", "w"),
    ];
    let check = |(name, fields, first): (&str, &str, &str)| {
        let header = format!("struct box {{ {fields} }}; static inline int width(struct box *b) {{ return b->{first}; }}\n");
        // Another test has a project called "list", and both can run at the same time.
        let project = format!("same_name_{name}");
        let out = Project::with_boxes(&project, PRINT_WIDTH, WIDTH, &header).kraken(&["build", "main.kr"]);
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(error.starts_with("error: `box` in \"b.h\" isn't the same as in \"a.h\"\n --> b.kr:4:26"), "{name}: {error}");
        assert_eq!(error.matches("error: ").count(), 1, "{name}: {error}");
    };
    thread::scope(|scope| headers.map(|header| scope.spawn(move || check(header))).map(|check| check.join().expect("right")));
}

/// The structs inside of the struct are compared too, also if they have another name in the other header.
#[test]
fn another_struct_inside_of_the_struct() {
    let a = "extern \"C\" from \"a.h\" {\n    pub struct ends { n: i64, last: i32 }\n    pub struct box { w: i32, one: ends, more: [ends; 2] }\n}\n";
    let header = |ends: &str, name: &str| {
        format!(
            "struct {name} {{ {ends} }}; struct box {{ int w; struct {name} one, more[2]; }};
static inline int width(struct box *b) {{ return b->w; }}\n"
        )
    };
    let main = "import \"a\"\nimport \"b\"\n\nfn main() {\n    let end = a.ends(n: 1, last: 2)\n    let mut x = a.box(w: 4, one: end.copy(), more: [end.copy(), end])\n    print(b.width(&mut x))\n}\n";
    let check = |(name, here, is_same): (&str, String, bool)| {
        let project = Project::with_boxes(name, main, WIDTH, &here);
        fs::write(project.0.join("a.kr"), a).expect("a new file");
        fs::write(project.0.join("a.h"), header("long long n; int last;", "ends")).expect("a new file");
        if is_same {
            return assert_eq!(project.run(&["run", "main.kr"]), "4\n", "{name}");
        }
        let error = String::from_utf8_lossy(&project.kraken(&["build", "main.kr"]).stderr).into_owned();
        assert!(error.starts_with("error: `box` in \"b.h\" isn't the same as in \"a.h\"\n --> b.kr:4:26"), "{name}: {error}");
    };
    let cases = [
        ("inside_same", header("long long n; int last;", "ends"), true),
        ("inside_name", header("long long n; int last;", "other"), true),
        ("inside_pointer", header("const char *n; int last;", "ends"), false),
        ("inside_type", header("double n; int last;", "ends"), false),
        ("inside_field", header("long long m; int last;", "ends"), false),
        ("inside_other", header("const char *n; int last;", "other"), false),
    ];
    thread::scope(|scope| cases.map(|case| scope.spawn(|| check(case))).map(|check| check.join().expect("right")));
}

/// The messages about a declaration write a struct of another file as this file does.
#[test]
fn messages_name_the_struct_of_another_file() {
    let b = "import \"a\"\n\nextern \"C\" from \"b.h\" {\n    pub struct pair { one: i32, two: [a.box; 3] }\n}\n";
    let header = "#include \"a.h\"\nstruct pair { struct box one; struct box two[2]; };\n";
    let main = "import \"b\"\n\nfn main() { print(b.pair(..).one) }\n";
    let out = Project::with_boxes("fields_wrong", main, b, header).kraken(&["build", "main.kr"]);
    let error = String::from_utf8_lossy(&out.stderr);
    assert!(error.contains("write `one: a.box`") && error.contains("write `two: [a.box; 2]`"), "{error}");

    let header = "#include \"a.h\"\nstatic inline int width(const struct box *b, struct box *other) { return b->w; }\n";
    let out = Project::with_boxes("count_wrong", PRINT_WIDTH, WIDTH, header).kraken(&["build", "main.kr"]);
    let error = String::from_utf8_lossy(&out.stderr);
    assert!(error.contains("write `fn width(") && error.contains("a.box") && !error.contains("to the block"), "{error}");
}

#[test]
fn a_mistake_is_reported_once() {
    let project = Project::new("mistake");
    project.change("src/shapes.kr", "pub fn pen_draw(p: *mut pen, points: *Point, n: usize)", "pub fn pen_draw(p: *mut pen, points: *Point, n: i32)");
    let out = project.kraken(&["build"]);
    let error = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{error}");
    assert_eq!(error.matches("error: ").count(), 1, "{error}");
    assert!(error.contains("src/shapes.kr:14:") && error.contains("n: usize"), "{error}");
}
