//! Tests for expression depth/nesting guards, `list.contains` / `[T; N].contains`,
//! `list.join`, and f-string format specifiers (`:.N`, `:x`, `:X`, `:0W`, `:0Wx`, `:0WX`).

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Folder(PathBuf);

impl Folder {
    fn new() -> Folder {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let path = env::temp_dir().join(format!(
            "kraken_ergonomics_depth_{}_{count}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("creates test folder");
        Folder(path)
    }

    fn with(files: &[(&str, &str)]) -> Folder {
        let folder = Folder::new();
        for (name, text) in files {
            let path = folder.0.join(name);
            fs::create_dir_all(path.parent().expect("has parent")).expect("creates parent");
            fs::write(path, text).expect("writes file");
        }
        folder
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Said {
    code: Option<i32>,
    out: String,
    err: String,
}

fn kraken(folder: &Path, args: &[&str]) -> Said {
    let output = Command::new(env!("CARGO_BIN_EXE_kraken"))
        .args(args)
        .current_dir(folder)
        .output()
        .expect("starts kraken");
    Said {
        code: output.status.code(),
        out: String::from_utf8(output.stdout).expect("stdout is UTF-8"),
        err: String::from_utf8(output.stderr).expect("stderr is UTF-8"),
    }
}

fn run_ok(src: &str) -> String {
    let folder = Folder::with(&[("main.kr", src)]);
    let said = kraken(&folder.0, &["run", "main.kr"]);
    assert_eq!(
        said.code,
        Some(0),
        "expected exit 0, got {:?}\nstderr:\n{}\nstdout:\n{}",
        said.code,
        said.err,
        said.out
    );
    said.out
}

fn check_err(src: &str) -> String {
    let folder = Folder::with(&[("main.kr", src)]);
    let said = kraken(&folder.0, &["check", "main.kr"]);
    assert_eq!(
        said.code,
        Some(1),
        "expected clean exit 1 (not signal/success), got {:?}\nstderr:\n{}\nstdout:\n{}",
        said.code,
        said.err,
        said.out
    );
    said.err
}

// =============================================================================
// 1. Nesting & expression depth guard
// =============================================================================

#[test]
fn sum_of_3000_terms_still_compiles_and_runs() {
    let sum = vec!["1"; 3000].join(" + ");
    let src = format!("fn main() {{\n    print({sum})\n}}\n");
    assert_eq!(run_ok(&src), "3000\n");
}

#[test]
fn sum_of_20000_terms_fails_cleanly_without_crash() {
    let sum = vec!["1"; 20_000].join(" + ");
    let src = format!("fn main() {{\n    print({sum})\n}}\n");
    let folder = Folder::with(&[("main.kr", &src)]);
    for cmd in ["check", "lint", "ast", "fmt", "build"] {
        let said = kraken(&folder.0, &[cmd, "main.kr"]);
        assert_eq!(
            said.code,
            Some(1),
            "`kraken {cmd}` on 20k-term sum should exit 1 (no signal), got {:?}\nstderr:\n{}",
            said.code,
            said.err
        );
        let combined = format!("{}{}", said.out, said.err);
        assert!(
            combined.contains("expression is too deeply nested"),
            "`kraken {cmd}` expected depth diagnostic, got:\n{combined}"
        );
    }
}

#[test]
fn deep_parens_and_constructs_fail_cleanly_without_crash() {
    let cases = [
        (
            "parens_2000",
            format!(
                "fn main() {{\n    let x = {}1{}\n    print(x)\n}}\n",
                "(".repeat(2_000),
                ")".repeat(2_000)
            ),
        ),
        (
            "else_if_2000",
            format!(
                "fn main() {{\n    if false {{ print(0) }}{} else {{ print(1) }}\n}}\n",
                " else if false { print(0) }".repeat(2_000)
            ),
        ),
        (
            "opt_type_2000",
            format!("fn f(x: int{}) {{}}\nfn main() {{}}\n", "?".repeat(2_000)),
        ),
        (
            "unary_2000",
            format!("fn main() {{\n    let x = {}1\n    print(x)\n}}\n", "-".repeat(2_000)),
        ),
        (
            "field_chain_5000",
            format!("fn main() {{\n    let x = a{}\n}}\n", ".f".repeat(5_000)),
        ),
        (
            "block_plus_chain_4000",
            format!(
                "fn main() {{\n    let x = {{ {} }} + {}\n}}\n",
                vec!["1"; 2_000].join(" + "),
                vec!["1"; 2_000].join(" + ")
            ),
        ),
    ];

    for (name, src) in cases {
        let folder = Folder::with(&[("main.kr", &src)]);
        for cmd in ["check", "lint", "fmt"] {
            let said = kraken(&folder.0, &[cmd, "main.kr"]);
            assert_eq!(
                said.code,
                Some(1),
                "{name} (`kraken {cmd}`): expected exit 1, got {:?}\nstderr:\n{}",
                said.code,
                said.err
            );
            let combined = format!("{}{}", said.out, said.err);
            assert!(
                combined.contains("nested too deeply") || combined.contains("too deeply nested"),
                "{name} (`kraken {cmd}`): expected depth diagnostic, got:\n{combined}"
            );
        }
    }
}

// =============================================================================
// 2. `list.contains(value)` and `[T; N].contains(value)`
// =============================================================================

#[test]
fn list_and_array_contains_runtime() {
    let src = r#"
struct Point {
    x: int
    y: int
}

struct Named {
    label: str
    id: int
}

struct Tag {
    id: int
    note: str

    fn equals(&self, other: &Tag) -> bool {
        return self.id == other.id
    }
}

enum Shape {
    Empty
    Circle(int)
    Rect(int, int)
}

fn has_item[T](xs: &[T], target: &T) -> bool {
    return xs.contains(target)
}

fn has_str(xs: &[str], target: &str) -> bool {
    return xs.contains(target)
}

fn has_mut_int(xs: &mut [int], target: int) -> bool {
    return xs.contains(target)
}

fn main() {
    // [int] and empty list
    let mut nums = [10, 20, 30]
    let target_num = 20
    let empty_nums: [int] = []
    print(nums.contains(20), nums.contains(99), nums.contains(&target_num), empty_nums.contains(10))
    print(has_mut_int(&mut nums, 30), has_mut_int(&mut nums, 5))

    // [u8] unsuffixed literal inference
    let bytes: [u8] = [1, 42, 255]
    print(bytes.contains(42), bytes.contains(255), bytes.contains(0))

    // [str] with &str literal, owned str variable (not consumed!), &str view, f-string temp
    let words = [str("alpha"), str("beta"), str("gamma")]
    let owned = str("beta")
    let missing = str("delta")
    let part = "gam"
    print(words.contains("alpha"), words.contains("nope"))
    print(words.contains(owned), words.contains(&owned), words.contains(missing))
    // `owned` and `missing` must still be usable after `.contains()`
    print(owned, missing)
    print(words.contains(f"{part}ma"), has_str(&words, "gamma"), has_str(&words, "zzz"))

    // [&str] with &str and owned str (not consumed!)
    let views: [&str] = ["one", "two", "three"]
    let owned_two = str("two")
    print(views.contains("one"), views.contains(owned_two), views.contains("four"), owned_two)

    // Struct with structural == (owned value not moved, and &ref works)
    let pts = [Point(x: 1, y: 2), Point(x: 3, y: 4)]
    let p = Point(x: 3, y: 4)
    print(pts.contains(p), pts.contains(&p), pts.contains(Point(x: 9, y: 9)), p.x)

    // Non-copy struct with owned str field (not consumed!)
    let items = [Named(label: str("a"), id: 1), Named(label: str("b"), id: 2)]
    let probe = Named(label: str("b"), id: 2)
    print(items.contains(probe), items.contains(&probe), probe.label)

    // Struct with custom `equals` (direct + generic!)
    let tags = [Tag(id: 7, note: str("first")), Tag(id: 9, note: str("second"))]
    let probe_tag = Tag(id: 7, note: str("ignored"))
    let miss_tag = Tag(id: 8, note: str("first"))
    print(tags.contains(probe_tag), tags.contains(&probe_tag), tags.contains(miss_tag))
    print(has_item(&tags, &probe_tag), has_item(&tags, &miss_tag), probe_tag.note)

    // Enum with payloads
    let shapes = [Shape.Empty, Shape.Circle(5), Shape.Rect(2, 3)]
    print(shapes.contains(Shape.Circle(5)), shapes.contains(Shape.Circle(6)), shapes.contains(Shape.Empty))

    // Nested list and optional list
    let nested = [[1, 2], [3, 4]]
    let sub = [3, 4]
    print(nested.contains(sub), nested.contains(&sub), nested.contains([5]), sub.len())

    let opts: [int?] = [1, none, 3]
    print(opts.contains(none), opts.contains(3), opts.contains(2))

    // Fixed arrays [T; N]
    let arr: [int; 3] = [5, 10, 15]
    let arr_ref = &arr
    let sarr: [str; 2] = [str("hi"), str("yo")]
    let empty_arr: [int; 0] = []
    print(arr.contains(10), arr_ref.contains(15), arr.contains(99), sarr.contains("yo"), empty_arr.contains(1))
}
"#;
    let out = run_ok(src);
    assert_eq!(
        out,
        "\
true false true false
true false
true true false
true false
true true false
beta delta
true true false
true true false two
true true false 3
true true b
true true false
true false ignored
true false true
true true false 2
true true false
true true false true false
"
    );
}

#[test]
fn list_contains_rejects_invalid_uses() {
    // Function elements cannot be compared
    let err = check_err(
        "fn inc(x: int) -> int { return x + 1 }\n\
         fn main() {\n\
             let fs: [fn(int) -> int] = [inc]\n\
             print(fs.contains(inc))\n\
         }\n",
    );
    assert!(
        err.contains("functions cannot be compared"),
        "unexpected error:\n{err}"
    );

    // Fixed array of functions cannot be compared
    let err = check_err(
        "fn inc(x: int) -> int { return x + 1 }\n\
         fn main() {\n\
             let fs: [fn(int) -> int; 1] = [inc]\n\
             print(fs.contains(inc))\n\
         }\n",
    );
    assert!(
        err.contains("functions cannot be compared"),
        "unexpected error:\n{err}"
    );

    // Type mismatch
    let err = check_err(
        "fn main() {\n\
             let xs = [1, 2, 3]\n\
             print(xs.contains(\"hi\"))\n\
         }\n",
    );
    assert!(err.contains("type mismatch"), "unexpected error:\n{err}");

    // Wrong arity
    let err = check_err(
        "fn main() {\n\
             let xs = [1, 2, 3]\n\
             print(xs.contains())\n\
         }\n",
    );
    assert!(
        err.contains("expects 1 positional argument"),
        "unexpected error:\n{err}"
    );

    // Mutating list while searching it is blocked by borrow lock
    let err = check_err(
        "fn bump(xs: &mut [int]) -> int { xs.push(9); return 9 }\n\
         fn main() {\n\
             let mut xs = [1, 2]\n\
             print(xs.contains(bump(&mut xs)))\n\
         }\n",
    );
    assert!(
        err.contains("cannot mutably borrow") || err.contains("borrowed"),
        "unexpected error:\n{err}"
    );
}

// =============================================================================
// 3. `list.join(sep)`
// =============================================================================

#[test]
fn list_join_runtime() {
    let src = r#"
fn csv_owned(xs: &[str]) -> str {
    return xs.join(",")
}

fn csv_mut(xs: &mut [str]) -> str {
    return xs.join(" | ")
}

fn csv_views(xs: &[&str]) -> str {
    return xs.join(", ")
}

fn main() {
    // [str]: empty, 1 item, many items, empty sep, UTF-8 sep, owned sep (not consumed!)
    let empty_s: [str] = []
    let one_s = [str("solo")]
    let mut many_s = [str("alpha"), str("beta"), str("gamma")]
    let empties = [str(""), str(""), str("")]
    let sep = str(" — ")

    print(f"[{empty_s.join(", ")}]")
    print(f"[{one_s.join(", ")}]")
    print(f"[{many_s.join(", ")}]")
    print(f"[{many_s.join("")}]")
    print(f"[{many_s.join(sep)}]")
    // `sep` must still be usable after `.join(sep)`
    print(f"[{many_s.join(&sep)}]|{sep}")
    print(f"[{empties.join("-")}]|[{empties.join("")}]")
    print(f"[{many_s.join("🦀")}]")

    // Through &[str] and &mut [str]
    print(csv_owned(&many_s))
    print(csv_mut(&mut many_s))

    // [&str]: empty, 1 item, many items, split + join round-trip
    let empty_v: [&str] = []
    let one_v: [&str] = ["only"]
    let many_v: [&str] = ["red", "green", "blue"]
    print(f"[{empty_v.join(", ")}]|[{one_v.join(", ")}]|[{many_v.join(", ")}]")
    print(csv_views(&many_v))
    print("a,b,c".split(",").join(" -> "))
}
"#;
    let out = run_ok(src);
    assert_eq!(
        out,
        "\
[]
[solo]
[alpha, beta, gamma]
[alphabetagamma]
[alpha — beta — gamma]
[alpha — beta — gamma]| — 
[--]|[]
[alpha🦀beta🦀gamma]
alpha,beta,gamma
alpha | beta | gamma
[]|[only]|[red, green, blue]
red, green, blue
a -> b -> c
"
    );
}

#[test]
fn list_join_rejects_non_string_lists() {
    let err = check_err(
        "fn main() {\n\
             let xs = [1, 2, 3]\n\
             print(xs.join(\",\"))\n\
         }\n",
    );
    assert!(
        err.contains("`.join()` can only be called on `[str]` or `[&str]`, found `[i64]`"),
        "unexpected error:\n{err}"
    );

    let err = check_err(
        "fn main() {\n\
             let xs = [str(\"a\"), str(\"b\")]\n\
             print(xs.join(42))\n\
         }\n",
    );
    assert!(err.contains("type mismatch"), "unexpected error:\n{err}");
}

// =============================================================================
// 4. F-string format specifiers
// =============================================================================

#[test]
fn fstring_format_specifiers_runtime() {
    let src = r#"
struct Point {
    x: int
    y: int
}

fn main() {
    let pi = 3.14159265
    let r_pi = &pi
    let half = 1.5
    let neg_zero = -0.0
    let small: f32 = 2.5f32
    print(f"{pi:.2} {pi:.0} {half:.0} {pi:.4} {neg_zero:.2} {r_pi:.3} {small:.2}")
    print(f"{f64.nan:.2} {f64.inf:.2} {-f64.inf:.2}")

    // Huge float with precision must not overflow or truncate
    let big = 1e100
    let big_str = f"{big:.2}"
    print(big_str.len(), big_str.starts_with("1000"), big_str.ends_with(".00"))

    // Integer hex and zero-pad
    let n = 255
    let r_n = &n
    let zero = 0
    let neg = -42
    let pos = 42
    let big_n = 12345
    let byte: u8 = 10u8
    print(f"{n:x} {n:X} {n:04x} {n:04X} {r_n:04x} {zero:x} {zero:04x}")
    print(f"{pos:05} {neg:05} {pos:04} {zero:04} {big_n:03} {neg:x} {neg:05x} {byte:02X}")

    // Ternary expressions, nested ternaries, map indexing, map literals, struct named args
    let ok = true
    let no = false
    let scores = [str("a:b"): 3.14159]
    print(f"{ok ? 1 : 2} {no ? 1 : 2} {ok ? 1 : 2:04} {(no ? 1 : 2):04}")
    print(f"{no ? 1 : ok ? 2 : 3} {scores["a:b"]:.2} {[1: 2].len()} {Point(x: 7, y: 8).x:04}")
}
"#;
    let out = run_ok(src);
    assert_eq!(
        out,
        "\
3.14 3 2 3.1416 -0.00 3.142 2.50
nan inf -inf
104 true true
ff FF 00ff 00FF 00ff 0 0000
00042 -0042 0042 0000 12345 -2a -002a 0A
1 2 0001 0002
2 3.14 1 0007
"
    );
}

#[test]
fn fstring_format_specifiers_fmt_round_trip() {
    let src = "fn main() {\n    let pi = 3.14159\n    let n = 255\n    let ok = true\n    print(f\"{pi:.2} {n:x} {n:X} {n:04} {n:04x} {ok ? 1 : 2} {(ok ? 1 : 2):04}\")\n}\n";
    let folder = Folder::with(&[("main.kr", src)]);
    let check1 = kraken(&folder.0, &["fmt", "--check", "main.kr"]);
    assert_eq!(
        check1.code,
        Some(0),
        "already-canonical source should pass `fmt --check`\nstdout: {}\nstderr: {}",
        check1.out,
        check1.err
    );

    // Messy whitespace inside interpolation should format cleanly and be idempotent.
    let messy = "fn main() {\n    let pi=3.14159\n    let n=255\n    let ok=true\n    print(f\"{pi :.2} {n :04x} {ok?1:2}\")\n}\n";
    let folder2 = Folder::with(&[("main.kr", messy)]);
    let fmt1 = kraken(&folder2.0, &["fmt", "main.kr"]);
    assert_eq!(fmt1.code, Some(0), "fmt failed: {}", fmt1.err);
    let formatted = fs::read_to_string(folder2.0.join("main.kr")).expect("reads formatted");
    assert_eq!(
        formatted,
        "fn main() {\n    let pi = 3.14159\n    let n = 255\n    let ok = true\n    print(f\"{pi:.2} {n:04x} {ok ? 1 : 2}\")\n}\n"
    );
    let fmt2 = kraken(&folder2.0, &["fmt", "--check", "main.kr"]);
    assert_eq!(fmt2.code, Some(0), "fmt not idempotent: {}", fmt2.err);
}

#[test]
fn fstring_format_specifiers_compile_errors() {
    let cases = [
        (
            "fn main() {\n    let name = \"hi\"\n    print(f\"{name:.2}\")\n}\n",
            "requires a floating-point value",
        ),
        (
            "fn main() {\n    let n = 42\n    print(f\"{n:.2}\")\n}\n",
            "requires a floating-point value",
        ),
        (
            "fn main() {\n    let x = 3.14\n    print(f\"{x:x}\")\n}\n",
            "requires an integer value",
        ),
        (
            "fn main() {\n    let b = true\n    print(f\"{b:04}\")\n}\n",
            "requires an integer value",
        ),
        (
            "fn main() {\n    let x = 3.14\n    print(f\"{x:.99}\")\n}\n",
            "float precision `99` is too large",
        ),
        (
            "fn main() {\n    let n = 42\n    print(f\"{n:065}\")\n}\n",
            "zero-pad width must be between 1 and 64",
        ),
        (
            "fn main() {\n    let n = 42\n    print(f\"{n:00}\")\n}\n",
            "zero-pad width must be between 1 and 64",
        ),
        (
            "fn main() {\n    let x = 42\n    print(f\"{x:bogus}\")\n}\n",
            "invalid format specifier `bogus`",
        ),
        (
            "fn main() {\n    let x = 42\n    print(f\"{x:}\")\n}\n",
            "empty format specifier",
        ),
    ];

    for (src, want) in cases {
        let err = check_err(src);
        assert!(
            err.contains(want),
            "expected `{want}` for:\n{src}\ngot:\n{err}"
        );
    }
}

#[test]
fn lint_recognizes_contains_join_and_format_specs() {
    let src = r#"struct Tag {
    id: int

    fn equals(&self, other: &Tag) -> bool {
        return self.id == other.id
    }
}

fn main() {
    let xs = [1, 2, 3]
    let arr: [int; 2] = [1, 2]
    let words = [str("a"), str("b")]
    let views: [&str] = ["x", "y"]
    let tags = [Tag(id: 1)]
    let joined: str = words.join(", ")
    let vjoined: str = views.join("-")
    let pi = 3.14159
    let n = 255
    let ok = true
    let has = xs.contains(2) && arr.contains(1) && words.contains("a") && tags.contains(Tag(id: 1))
    print(has, joined, vjoined, f"{pi:.2} {n:04x} {ok ? 1 : 2}")
}
"#;
    let folder = Folder::with(&[("main.kr", src)]);
    let said = kraken(&folder.0, &["lint", "main.kr"]);
    assert_eq!(
        said.code,
        Some(0),
        "lint failed:\nstdout:\n{}\nstderr:\n{}",
        said.out,
        said.err
    );
    assert_eq!(said.out, "1 file checked, no problems\n");
}
