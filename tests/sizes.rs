//! How many bytes the values of a type take. Each number here is one that Rust needs for the same type too, unless
//! its line says something else. The program also shows that the order in memory changes nothing else.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> TempDir {
        let path = std::env::temp_dir().join(format!("kraken_sizes_{name}_{}", std::process::id()));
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

const PROGRAM: &str = r#"
struct Mixed { a: u8, b: int, c: bool, d: int }
struct Person { name: str, age: u8, email: str?, admin: bool, height: f32 }
struct Small { a: u8, b: i32, c: u16, d: bool }
struct Inner { a: bool, mixed: Mixed, b: bool, three: [u16; 3], c: char }
struct Wide { a: u8, b: i128, c: int }
struct Empty {}
struct Pair[A, B] { a: A, b: B, c: A }
struct Node { flag: bool, next: Node?, more: bool }

enum Shape { Dot, Round(u8, int, u8), Named(bool, str, bool) }

enum Color { Red, Green, Blue }
enum Mark { Number(u8), Sign(bool), Empty }
enum Form { Dot, Round(bool, int, u8), Box(u8, int, bool, int) }

struct Loud {
    small: u8
    name: Says
    mark: bool
    other: Says

    auto fn close(self) { print("close loud", self.small) }
}

struct Says {
    text: str

    auto fn close(self) { print("close", self.text) }
}

fn main() {
    let mixed = Mixed(a: 1, b: 2, c: true, d: 4)
    print(mixed, mixed == Mixed(a: 1, b: 2, c: true, d: 4), mixed == Mixed(a: 1, b: 2, c: false, d: 4))
    print([Person(name: str("ada"), age: 36, email: none, admin: true, height: 1.5)])
    print([Small(a: 1, b: -2, c: 3, d: false)])
    print([Inner(a: true, mixed: mixed, b: false, three: [1, 2, 3], c: 'x')])
    print([Wide(a: 1, b: 170141183460469231731687303715884105727, c: 3)], [Empty()].len())
    print([Pair(a: true, b: 5, c: false)], [Pair(a: 1u8, b: "two", c: 3u8)])
    print(Node(flag: true, next: Node(flag: false, next: none, more: true), more: false))
    print([Shape.Dot, Shape.Round(1, 2, 3), Shape.Named(true, str("x"), false)])
    print(Shape.Round(1, 2, 3) == Shape.Round(1, 2, 3), Shape.Round(1, 2, 3) == Shape.Round(1, 2, 4))
    print([Color.Red, Color.Blue], [Mark.Number(255), Mark.Sign(true), Mark.Empty])
    print([Form.Box(1, 2, true, 4), Form.Dot, Form.Round(false, 5, 6)], Form.Box(1, 2, true, 4) == Form.Box(1, 2, true, 5))
    let loud = Loud(small: 7, name: Says(text: str("first")), mark: true, other: Says(text: str("second")))
    print(loud.mark, loud.other.text)
}
"#;

const PRINTS: &str = r#"Mixed(a: 1, b: 2, c: true, d: 4) true false
[Person(name: "ada", age: 36, email: none, admin: true, height: 1.5)]
[Small(a: 1, b: -2, c: 3, d: false)]
[Inner(a: true, mixed: Mixed(a: 1, b: 2, c: true, d: 4), b: false, three: [1, 2, 3], c: 'x')]
[Wide(a: 1, b: 170141183460469231731687303715884105727, c: 3)] 1
[Pair(a: true, b: 5, c: false)] [Pair(a: 1, b: "two", c: 3)]
Node(flag: true, next: Node(flag: false, next: none, more: true), more: false)
[Dot, Round(1, 2, 3), Named(true, "x", false)]
true false
[Red, Blue] [Number(255), Sign(true), Empty]
[Box(1, 2, true, 4), Dot, Round(false, 5, 6)] false
true second
close loud 7
close first
close second
"#;

/// The name in C and the size.
const SIZES: &[(&str, usize)] = &[
    ("KrS_Mixed", 24),
    ("KrS_Person", 56),
    ("KrS_Small", 8),
    ("KrS_Inner", 40),
    ("KrS_Wide", 32),
    ("KrS_Node", 16),
    ("KrS_Loud", 56),
    ("KrE_Shape", 32),
    ("KrE_Color", 1),
    ("KrE_Mark", 2),
    ("KrE_Form", 24),
];

/// The optionals in `kinds.kr`, and `T??` for some of them.
const OPTIONALS: &[(&str, usize)] = &[
    ("KrOpt_bool", 1),
    ("KrOpt_O_bool", 1),
    ("KrOpt_char", 4),
    ("KrOpt_O_char", 4),
    ("KrOpt_i64", 16),
    ("KrOpt_str", 24),
    ("KrOpt_O_str", 24),
    ("KrOpt_strview", 16),
    ("KrOpt_L_i64", 24),
    ("KrOpt_M_strview__i64", 32), // 48 in Rust
    ("KrOpt_S_Point", 24),
    ("KrOpt_S_Named", 32),
    ("KrOpt_S_Seen", 24),
    ("KrOpt_S_Holder", 8),
    ("KrOpt_F26_fn_Pi64_Q_S_x2d__x3e__Si64", 8),
    ("KrOpt_E_Color", 1),
    ("KrOpt_E_Shape", 24),
    ("KrOpt_O_E_Shape", 24),
];

/// The enums in `cases.kr`. For most of them the tag is a value that never occurs in the largest case.
const ENUMS: &[(&str, usize)] = &[
    ("KrE_Tree", 16),
    ("KrE_Chain", 16),
    ("KrE_Three", 24),
    ("KrE_Json", 32), // 56 in Rust
    ("KrE_Order", 32),
    ("KrE_Tight", 32),
    ("KrE_Full", 32),
    ("KrE_Front", 16),
    ("KrE_Letter", 8),
    ("KrE_Only", 16),
    ("KrE_Bare", 8),
    ("KrE_Paint", 1),
    ("KrE_Outer", 32), // 56 in Rust
    ("KrE_Pointer", 8),
    ("KrE_Call", 8),
    ("KrE_Deep", 48),
    ("KrE_Fixed", 48),
    ("KrE_Maybe", 24),
    ("KrE_Owner", 32),
];

/// Programs that make a `T?` in each way there is: `places.kr` with a type that closes itself, so that a `none` that
/// becomes a value prints a line too much, and `kinds.kr` with each kind of `T`. `cases.kr` does the same with many
/// kinds of enums. `edges.kr` takes something out of lists and maps where nothing is, and `none_in_map.kr` reads back
/// each `none` that it put into a map. The number is the exit code.
const PROGRAMS: &[(&str, &str, &str, i32)] = &[
    ("places", include_str!("sizes/places.kr"), include_str!("sizes/places.txt"), 1),
    ("kinds", include_str!("sizes/kinds.kr"), include_str!("sizes/kinds.txt"), 0),
    ("cases", include_str!("sizes/cases.kr"), include_str!("sizes/cases.txt"), 0),
    ("edges", include_str!("sizes/edges.kr"), include_str!("sizes/edges.txt"), 0),
    ("none_in_map", include_str!("sizes/none_in_map.kr"), include_str!("sizes/none_in_map.txt"), 0),
    ("empty_in_map", include_str!("sizes/empty_in_map.kr"), include_str!("sizes/empty_in_map.txt"), 0),
];

fn succeeds(command: &mut Command) -> String {
    let out = command.output().unwrap();
    assert!(out.status.success(), "{command:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

fn kraken(dir: &Path, args: &[&str]) -> String {
    succeeds(Command::new(env!("CARGO_BIN_EXE_kraken")).args(args).current_dir(dir))
}

fn have_sizes(name: &str, program: &str, sizes: &[(&str, usize)]) {
    let dir = &TempDir::new(name).0;
    fs::write(dir.join("main.kr"), program).unwrap();
    let mut c = kraken(dir, &["emit-c", "main.kr"]).replace("int main(", "int program_main(");
    c.push_str("int main(void) {\n");
    for (name, _) in sizes {
        c.push_str(&format!("    printf(\"{name} %zu\\n\", sizeof({name}));\n"));
    }
    c.push_str("    return 0;\n}\n");
    fs::write(dir.join("sizes.c"), c).unwrap();
    succeeds(
        Command::new("clang")
            .args(["-std=c11", "-fwrapv", "-fexceptions", "-w", "sizes.c", "-lm", "-lpthread", "-o", "sizes"])
            .current_dir(dir),
    );
    let want: String = sizes.iter().map(|(name, size)| format!("{name} {size}\n")).collect();
    assert_eq!(succeeds(&mut Command::new(dir.join("sizes"))), want);
}

#[test]
fn values_have_no_gaps() {
    have_sizes("gaps", PROGRAM, SIZES);
}

#[test]
fn optionals_need_no_more_than_their_value() {
    have_sizes("optionals", PROGRAMS[1].1, OPTIONALS);
}

#[test]
fn enums_need_no_more_than_their_largest_case() {
    have_sizes("enums", PROGRAMS[2].1, ENUMS);
}

#[test]
fn a_program_prints_compares_and_closes_in_the_order_of_its_source() {
    let dir = &TempDir::new("order").0;
    fs::write(dir.join("main.kr"), PROGRAM).unwrap();
    for (name, more) in [("debug", None), ("release", Some("--release"))] {
        let mut args = vec!["build", "main.kr", "-o", name];
        args.extend(more);
        kraken(dir, &args);
        assert_eq!(succeeds(&mut Command::new(dir.join(name))), PRINTS, "{name}");
    }
}

#[test]
fn values_stay_what_they_are() {
    std::thread::scope(|scope| {
        for program in PROGRAMS {
            scope.spawn(move || runs_in_each_way(program));
        }
    });
}

fn runs_in_each_way((program, source, want, code): &(&str, &str, &str, i32)) {
    let dir = &TempDir::new(program).0;
    fs::write(dir.join("main.kr"), source).unwrap();
    kraken(dir, &["build", "main.kr", "-o", "debug"]);
    kraken(dir, &["build", "--release", "main.kr", "-o", "release"]);
    fs::write(dir.join("main.c"), kraken(dir, &["emit-c", "main.kr"])).unwrap();
    succeeds(
        Command::new("clang")
            .args(["-std=c11", "-fwrapv", "-fexceptions", "-Wall", "-Wextra", "-Werror", "-O1", "-g"])
            .args(["-DKR_PLAIN_MALLOC", "-fsanitize=address,undefined", "-fno-sanitize-recover=all"])
            .args(["main.c", "-lm", "-lpthread", "-o", "checked"])
            .current_dir(dir),
    );
    for way in ["debug", "release", "checked"] {
        let out = Command::new(dir.join(way)).stdin(Stdio::null()).output().unwrap();
        let errors = String::from_utf8_lossy(&out.stderr);
        assert_eq!(String::from_utf8_lossy(&out.stdout), *want, "{program}, {way}: {errors}");
        assert_eq!(out.status.code(), Some(*code), "{program}, {way}: {errors}");
    }
}
