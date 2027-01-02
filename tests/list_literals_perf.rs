use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

fn kraken_bin() -> &'static str {
    env!("CARGO_BIN_EXE_kraken")
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = env::temp_dir().join(format!(
            "kraken_list_lits_perf_{label}_{}_{}",
            std::process::id(),
            id
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp test dir");
        Self { path }
    }

    fn write(&self, name: &str, contents: &str) -> PathBuf {
        let file = self.path.join(name);
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent).expect("create parent dir");
        }
        fs::write(&file, contents).expect("write test file");
        file
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn run_kraken(dir: &Path, args: &[&str]) -> Output {
    Command::new(kraken_bin())
        .current_dir(dir)
        .args(args)
        .output()
        .expect("run kraken binary")
}

fn emit_c(dir: &Path, file: &Path) -> String {
    let out = run_kraken(dir, &["emit-c", file.to_str().expect("utf8 path")]);
    assert!(
        out.status.success(),
        "kraken emit-c failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).expect("utf8 C source")
}

fn compile_and_run_c(dir: &Path, label: &str, c_src: &str, extra_flags: &[&str]) -> Output {
    let c_path = dir.join(format!("{label}.c"));
    let bin_path = dir.join(format!("{label}_bin"));
    fs::write(&c_path, c_src).expect("write C file");
    let mut cmd = Command::new("clang");
    cmd.args(["-std=c11", "-fwrapv", "-Wall", "-Wextra", "-Werror"])
        .args(extra_flags)
        .arg(&c_path)
        .arg("-o")
        .arg(&bin_path)
        .arg("-lm");
    let build = cmd.output().expect("run clang");
    assert!(
        build.status.success(),
        "clang failed ({label}):\n{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let mut run_cmd = Command::new(&bin_path);
    if cfg!(target_os = "macos") {
        run_cmd.env("ASAN_OPTIONS", "detect_leaks=0");
    } else {
        run_cmd.env("ASAN_OPTIONS", "detect_leaks=1");
    }
    run_cmd.output().expect("run compiled binary")
}

fn run_all_modes(label: &str, source: &str) -> (String, String) {
    let dir = TempDir::new(label);
    let file = dir.write("main.kr", source);
    let path_str = file.to_str().expect("utf8 path");

    let rel = run_kraken(&dir.path, &["run", "--release", path_str]);
    assert!(
        rel.status.success(),
        "kraken run --release failed for {label}\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&rel.stdout),
        String::from_utf8_lossy(&rel.stderr)
    );
    let rel_out = String::from_utf8(rel.stdout).expect("utf8 stdout");

    let dbg = run_kraken(&dir.path, &["run", "--debug", path_str]);
    assert!(
        dbg.status.success(),
        "kraken run --debug failed for {label}\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&dbg.stdout),
        String::from_utf8_lossy(&dbg.stderr)
    );
    let dbg_out = String::from_utf8(dbg.stdout).expect("utf8 stdout");
    assert_eq!(rel_out, dbg_out, "release vs debug mismatch for {label}");

    let c_src = emit_c(&dir.path, &file);

    let san = compile_and_run_c(
        &dir.path,
        "san",
        &c_src,
        &[
            "-O3",
            "-fno-math-errno",
            "-ffp-contract=off",
            "-fsanitize=address,undefined",
            "-fno-omit-frame-pointer",
        ],
    );
    assert!(
        san.status.success(),
        "ASan+UBSan failed for {label}\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&san.stdout),
        String::from_utf8_lossy(&san.stderr)
    );
    let san_out = String::from_utf8(san.stdout).expect("utf8 stdout");
    assert_eq!(
        rel_out, san_out,
        "release vs ASan+UBSan mismatch for {label}"
    );

    let chk = compile_and_run_c(
        &dir.path,
        "chk",
        &c_src,
        &["-O3", "-DKR_CHECK_ALLOC_SIZE"],
    );
    assert!(
        chk.status.success(),
        "KR_CHECK_ALLOC_SIZE failed for {label}\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&chk.stdout),
        String::from_utf8_lossy(&chk.stderr)
    );
    let chk_out = String::from_utf8(chk.stdout).expect("utf8 stdout");
    assert_eq!(
        rel_out, chk_out,
        "release vs KR_CHECK_ALLOC_SIZE mismatch for {label}"
    );

    (rel_out, c_src)
}

#[test]
fn large_4000_int_list_literal_values_mutation_and_fast_compile() {
    let n: i64 = 4000;
    let elems: Vec<String> = (0..n).map(|i| (i * 3 - 2000).to_string()).collect();
    let expected_sum: i64 = (0..n).map(|i| i * 3 - 2000).sum();
    let source = format!(
        r#"
fn sum_list(xs: &[int]) -> int {{
    let mut s = 0
    for i in 0..xs.len() {{
        s += xs[i]
    }}
    return s
}}

fn make_and_mutate(delta: int) -> int {{
    let mut xs = [{joined}]
    xs[0] += delta
    xs.push(9999)
    let popped = xs.pop() else {{ return -1 }}
    xs.push(popped + 1)
    return xs[0] + xs[3999] + xs[4000]
}}

fn main() {{
    let mut xs = [{joined}]
    let s0 = sum_list(&xs)
    let first = xs[0]
    let mid = xs[2000]
    let last = xs[3999]
    xs.push(42)
    xs.push(-7)
    let p1 = xs.pop() else {{ return }}
    xs[0] = 12345
    let r1 = make_and_mutate(10)
    let r2 = make_and_mutate(20)
    print(s0, first, mid, last, xs.len(), xs[0], xs[4000], p1, r1, r2)
}}
"#,
        joined = elems.join(", ")
    );

    let (out, c_src) = run_all_modes("large_4000_int", &source);
    let first = -2000_i64;
    let mid = 2000 * 3 - 2000;
    let last = 3999 * 3 - 2000;
    let r1 = (first + 10) + last + 10000;
    let r2 = (first + 20) + last + 10000;
    assert_eq!(
        out.trim(),
        format!("{expected_sum} {first} {mid} {last} 4001 12345 42 -7 {r1} {r2}")
    );

    // Must emit static const table + memcpy, never 4,000 per-element push calls.
    assert!(
        c_src.contains("static const int64_t _kr_lconst_"),
        "expected static const array for 4,000-element [int] literal"
    );
    assert!(
        c_src.contains("memcpy("),
        "expected memcpy initialization for constant [int] literal"
    );
    let main_body = c_src
        .split("static void kr_fn_main(void) {")
        .nth(1)
        .expect("kr_fn_main body");
    // Only the 2 explicit `.push()` calls in `main`, zero per-element literal pushes.
    assert_eq!(
        main_body.matches("kr_list_i64_push(").count(),
        2,
        "expected only the 2 explicit .push() calls in main"
    );

    // Measure `kraken build --release` wall time to guard against quadratic regressions.
    let dir = TempDir::new("large_4000_bench");
    let file = dir.write("main.kr", &source);
    let bin = dir.path.join("out_bin");
    let start = Instant::now();
    let built = run_kraken(
        &dir.path,
        &[
            "build",
            "--release",
            file.to_str().expect("utf8"),
            "-o",
            bin.to_str().expect("utf8"),
        ],
    );
    let elapsed = start.elapsed();
    assert!(
        built.status.success(),
        "kraken build --release failed:\n{}",
        String::from_utf8_lossy(&built.stderr)
    );
    assert!(
        elapsed.as_secs_f64() < 15.0,
        "4,000-element constant list compile took too long: {elapsed:?}"
    );
}

#[test]
fn constant_scalar_list_literals_all_types() {
    let source = r#"
const TOP_I64: int = 77
const TOP_STR: &str = "top-level"
const TOP_BOOL: bool = true

fn main() {
    let v_i8: [i8] = [i8.min, -128, -42, -0, 0, 42, 127, i8.max]
    let v_i16: [i16] = [i16.min, -32768, -1, 0, 32767, i16.max]
    let v_i32: [i32] = [i32.min, -2147483648, -42, 0, 42, i32.max]
    let v_int: [int] = [i64.min, -9223372036854775808, -42, 0, 42, i64.max]
    let v_isize: [isize] = [isize.min, -1, 0, isize.max]
    let v_u8: [u8] = [0, 1u8, 127, 255, u8.max]
    let v_u16: [u16] = [0, 1000, u16.max]
    let v_u32: [u32] = [0, 42u32, u32.max]
    let v_u64: [u64] = [0, 42, 18446744073709551615, u64.max]
    let v_usize: [usize] = [0, 7, usize.max]
    let v_i128: [i128] = [i128.min, -100000000000000000000, -1, 0, 1, 100000000000000000000, i128.max]
    let v_u128: [u128] = [0, 1, 340282366920938463463374607431768211455, u128.max]
    let v_f64: [float] = [-0.0, 0.0, -1.5, 3.25, float.min, float.max, float.inf, -float.inf, float.nan]
    let v_f32: [f32] = [-0.0f32, -1.5f32, 2.5, f32.min, f32.max, f32.inf, -f32.inf, f32.nan]
    let v_bool: [bool] = [true, false, TOP_BOOL, false]
    let v_char: [char] = ['a', '\n', '\'', '\\', 'λ']
    let v_str: [&str] = ["", "hello", "with \"quotes\" and \\ slash\nline2", TOP_STR, "café"]

    // Inferred element types from first element suffix / literal
    let inf_u8 = [1u8, 2, 3, 255]
    let inf_f32 = [-1.25f32, 0.5, 2.75]
    let inf_f64 = [-1.25, 0.5, 2.75]
    let from_consts = [TOP_I64, -1, 0, TOP_I64]

    // Local variable shadowing top-level const MUST NOT be folded as TOP_I64
    let TOP_I64 = 999
    let shadowed = [TOP_I64, 1]

    print(v_i8[0] == i8.min, v_i8[1] == i8.min, v_i8[2], v_i8[3], v_i8[7] == i8.max)
    print(v_i16[0] == i16.min, v_i16[1] == i16.min, v_i16[5] == i16.max)
    print(v_i32[0] == i32.min, v_i32[1] == i32.min, v_i32[2], v_i32[5] == i32.max)
    print(v_int[0] == i64.min, v_int[1] == i64.min, v_int[2], v_int[5] == i64.max)
    print(v_isize[0] == isize.min, v_isize[3] == isize.max)
    print(v_u8[0], v_u8[1], v_u8[3], v_u8[4] == u8.max)
    print(v_u16[1], v_u16[2] == u16.max)
    print(v_u32[1], v_u32[2] == u32.max)
    print(v_u64[1], v_u64[2] == u64.max, v_u64[3] == u64.max)
    print(v_usize[1], v_usize[2] == usize.max)
    print(v_i128[0] == i128.min, v_i128[1] + v_i128[5], v_i128[6] == i128.max)
    print(v_u128[1], v_u128[2] == u128.max, v_u128[3] == u128.max)
    print(1.0 / v_f64[0] == -float.inf, v_f64[2], v_f64[3], v_f64[4] == float.min, v_f64[5] == float.max, v_f64[6].is_inf(), v_f64[7] == -float.inf, v_f64[8].is_nan())
    print(1.0f32 / v_f32[0] == -f32.inf, v_f32[1] == -1.5f32, v_f32[2] == 2.5f32, v_f32[3] == f32.min, v_f32[4] == f32.max, v_f32[5].is_inf(), v_f32[6] == -f32.inf, v_f32[7].is_nan())
    print(v_bool[0], v_bool[1], v_bool[2], v_bool[3])
    print(v_char[0], v_char[1] == '\n', v_char[2] == '\'', v_char[3] == '\\', v_char[4])
    print(v_str[0].len(), v_str[1], v_str[2].len(), v_str[3], v_str[4])
    print(inf_u8[0], inf_u8[3], inf_f32[0] == -1.25f32, inf_f32[2] == 2.75f32, inf_f64[0], inf_f64[2])
    print(from_consts[0], from_consts[1], shadowed[0], shadowed[1])
}
"#;

    // A list that is only read is a table in the program, except with a `-0.0` in it, as in `v_f64` and `v_f32`. Once something changes it, it is filled from a constant array.
    let last = "shadowed[0], shadowed[1])\n";
    let names = source.lines().filter_map(|line| line.strip_prefix("    let v_")?.split(':').next());
    let clears: String = names.map(|name| format!("    v_{name}.clear()\n")).collect();
    assert_eq!(clears.lines().count(), 17);
    let changed = source.replace("let v_", "let mut v_").replace(last, &format!("{last}{clears}"));

    let expected = [
        "true true -42 0 true",
        "true true true",
        "true true -42 true",
        "true true -42 true",
        "true true",
        "0 1 255 true",
        "1000 true",
        "42 true",
        "42 true true",
        "7 true",
        "true 0 true",
        "1 true true",
        "true -1.5 3.25 true true true true true",
        "true true true true true true true true",
        "true false true false",
        "a true true true λ",
        "0 hello 31 top-level café",
        "1 255 true true -1.25 2.75",
        "77 -1 999 1",
    ];
    for (label, source, array) in
        [("all_scalar_types", source, "_kr_table_"), ("all_scalar_types_changed", changed.as_str(), "_kr_lconst_")]
    {
        let (out, c_src) = run_all_modes(label, source);
        assert_eq!(out.lines().collect::<Vec<_>>(), expected, "{label}");
        let main_body = c_src.split("static void kr_fn_main(void) {").nth(1).expect("kr_fn_main body");
        for ty in ["int8_t", "uint8_t", "kr_i128", "kr_u128", "KrStrView", "float", "double"] {
            assert!(main_body.contains(&format!("static const {ty} {array}")), "{label}: {ty}");
        }
        // None of the constant lists in `main` should invoke `kr_list_*_push`.
        for ty in ["i8", "i128", "strview", "i64"] {
            assert!(!main_body.contains(&format!("kr_list_{ty}_push(")), "{label}: {ty}");
        }
    }
}

#[test]
fn fixed_size_constant_array_1000_and_scalars() {
    let n: i64 = 1000;
    let elems: Vec<String> = (0..n).map(|i| (i * 2 - 500).to_string()).collect();
    let expected_sum: i64 = (0..n).map(|i| i * 2 - 500).sum();
    let source = format!(
        r#"
fn mutate_copy(add: int) -> int {{
    let mut a: [int; 1000] = [{joined}]
    a[0] += add
    a[999] -= add
    return a[0] * 10 + a[999]
}}

fn main() {{
    let a: [int; 1000] = [{joined}]
    let mut s = 0
    for i in 0..a.len() {{
        s += a[i]
    }}
    let bytes: [u8; 4] = [0, 1, 128, 255]
    let words: [&str; 3] = ["alpha", "beta", "gamma"]
    let bigs: [i128; 3] = [i128.min, 0, i128.max]
    let flts: [f32; 4] = [-0.0f32, 1.5, f32.inf, f32.nan]
    let flags: [bool; 3] = [true, false, true]
    let chars: [char; 3] = ['x', 'y', 'z']

    let m1 = mutate_copy(5)
    let m2 = mutate_copy(100)
    print(s, a[0], a[999], m1, m2)
    print(bytes[0], bytes[3], words[0], words[2])
    print(bigs[0] == i128.min, bigs[2] == i128.max, 1.0f32 / flts[0] == -f32.inf, flts[2].is_inf(), flts[3].is_nan())
    print(flags[0], flags[1], chars[0], chars[2])
}}
"#,
        joined = elems.join(", ")
    );

    let (out, c_src) = run_all_modes("fixed_array_1000", &source);
    let first = -500_i64;
    let last = 999 * 2 - 500;
    let m1 = (first + 5) * 10 + (last - 5);
    let m2 = (first + 100) * 10 + (last - 100);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(
        lines,
        [
            format!("{expected_sum} {first} {last} {m1} {m2}"),
            "0 255 alpha gamma".to_string(),
            "true true true true true".to_string(),
            "true false x z".to_string(),
        ]
    );

    assert!(
        c_src.contains("static const KrArr_A1000_i64 _kr_aconst_"),
        "expected static const KrArr_A1000_i64 for [int; 1000] literal"
    );
    assert!(
        c_src.contains("static const KrArr_A3_strview _kr_aconst_"),
        "expected static const KrArr_A3_strview for [&str; 3] literal"
    );
    // Must not emit 1,000 individual `.data[i] =` assignments for the constant array.
    assert!(
        !c_src.contains(".data[999] ="),
        "constant array should be copied from static const, not element-by-element initialized"
    );
}

#[test]
fn non_constant_list_literals_order_nesting_and_early_exit_cleanup() {
    let source = r#"
struct Tracked {
    id: int
    label: str

    auto fn close(self) {
        print("close", self.id, &self.label)
    }
}

fn make_tracked(id: int, tag: &str) -> Tracked {
    print("make", id, tag)
    return Tracked(id: id, label: str(tag))
}

fn fail_tracked() -> Tracked fails str {
    print("failing")
    fail str("boom")
}

fn maybe_tracked(ok: bool) -> Tracked? {
    print("maybe", ok)
    if ok {
        return Tracked(id: 50, label: str("ok"))
    }
    return none
}

fn fail_str() -> str fails str {
    fail str("str_err")
}

fn try_mid_literal() -> int fails str {
    let xs = [
        make_tracked(1, "one"),
        make_tracked(2, "two"),
        try fail_tracked(),
        make_tracked(4, "four"),
    ]
    return xs.len() as int
}

fn try_mid_literal_with_moved_local() -> int fails str {
    let pre = make_tracked(99, "pre")
    let xs = [
        pre,
        make_tracked(100, "second"),
        try fail_tracked(),
        make_tracked(101, "never"),
    ]
    return xs.len() as int
}

fn try_mid_str_literal() -> int fails str {
    let xs = [str("alpha"), str("beta"), try fail_str(), str("gamma")]
    return xs.len() as int
}

fn else_mid_literal() -> str {
    let xs = [
        make_tracked(10, "ten"),
        maybe_tracked(false) else { return str("early-else") },
        make_tracked(30, "thirty"),
    ]
    return f"{xs.len()}"
}

fn run_try_mid_literal() -> int {
    let n = try_mid_literal() else err {
        print("err1", &err)
        return 0
    }
    return n
}

fn run_try_mid_literal_moved() -> int {
    let n = try_mid_literal_with_moved_local() else err {
        print("err2", &err)
        return 0
    }
    return n
}

fn run_try_mid_str_literal() -> int {
    let n = try_mid_str_literal() else err {
        print("err3", &err)
        return 0
    }
    return n
}

fn tick(log: &mut [int], v: int) -> int {
    log.push(v)
    return v * 10
}

fn main() {
    // Owned strings via ListInit
    let mut strs = [str("a"), str("b"), str("c")]
    strs.push(str("d"))
    let last_s = strs.pop() else { return }
    print(&strs[0], &strs[1], &strs[2], &last_s, strs.len())

    // Nested list literals (outer ListInit, inner ListConst)
    let nested = [[1, 2], [3, 4], [5, 6]]
    print(nested.len(), nested[0][0], nested[1][1], nested[2][0], nested[2][1])

    // Strict left-to-right side-effect evaluation order
    let mut order: [int] = []
    let vals = [tick(&mut order, 1), tick(&mut order, 2), tick(&mut order, 3)]
    print(order[0], order[1], order[2], vals[0], vals[1], vals[2])

    // Early exit via `try` mid-literal: already-created items must close in LIFO order
    let r1 = run_try_mid_literal()
    print("r1", r1)

    // Moved local + newly created item before `try` failure
    let r2 = run_try_mid_literal_moved()
    print("r2", r2)

    // Owned `str` early exit via `try`
    let r3 = run_try_mid_str_literal()
    print("r3", r3)

    // Early exit via `else { return ... }` mid-literal
    let r4 = else_mid_literal()
    print("r4", &r4)
}
"#;

    let (out, c_src) = run_all_modes("non_const_and_cleanup", source);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(
        lines,
        [
            "a b c d 3",
            "3 1 4 5 6",
            "1 2 3 10 20 30",
            "make 1 one",
            "make 2 two",
            "failing",
            "close 2 two",
            "close 1 one",
            "err1 boom",
            "r1 0",
            "make 99 pre",
            "make 100 second",
            "failing",
            "close 100 second",
            "close 99 pre",
            "err2 boom",
            "r2 0",
            "err3 str_err",
            "r3 0",
            "make 10 ten",
            "maybe false",
            "close 10 ten",
            "r4 early-else",
        ]
    );

    // Non-constant list literals use single kr_xmalloc (ListInit) instead of repeated push calls.
    // `strs.push(str("d"))` is the single `kr_list_str_push` call in `main`.
    let main_body = c_src
        .split("static void kr_fn_main(void) {")
        .nth(1)
        .expect("kr_fn_main body");
    assert_eq!(
        main_body.matches("kr_list_str_push(").count(),
        1,
        "expected only the 1 explicit strs.push() in main (ListInit for literal)"
    );
    assert!(
        !main_body.contains("kr_list_L_i64_push("),
        "expected ListInit for nested [[int]] literal without per-element push"
    );
    assert!(
        main_body.contains("kr_xmalloc((size_t)3u * sizeof(KrStr))"),
        "expected single exact-capacity kr_xmalloc for [str(\"a\"), str(\"b\"), str(\"c\")]"
    );
}

#[test]
fn coercions_optionals_and_empty_literals() {
    let source = r#"
fn pick_opt(flag: bool) -> [int?] {
    return flag ? [none] : [42]
}

fn pick_empty(flag: bool) -> [int] {
    return flag ? [] : [7, 8]
}

fn main() {
    let xs: [int?] = [1, 2, none]
    let all_some: [int?] = [10, 20, 30]
    let opt_list: [int]? = [4, 5, 6]
    let opt_arr: [int; 3]? = [7, 8, 9]
    let mut empty_list: [int] = []
    empty_list.push(99)
    let empty_arr: [int; 0] = []
    let nested_empty: [[int]] = [[], [1, 2], []]
    let opt_strs: [str?] = [str("hi"), none, str("yo")]

    let a0 = xs[0] else -1
    let a1 = xs[1] else -1
    let a2 = xs[2] else -1
    let b0 = all_some[0] else -1
    let b2 = all_some[2] else -1
    let ol = opt_list else { return }
    let oa = opt_arr else { return }
    let s0 = opt_strs[0] else "missing"
    let s1 = opt_strs[1] else "missing"
    let s2 = opt_strs[2] else "missing"
    let p_none = pick_opt(true)
    let p_val = pick_opt(false)
    let pv0 = p_none[0] else -9
    let pv1 = p_val[0] else -9
    let pe0 = pick_empty(true)
    let pe1 = pick_empty(false)

    print(a0, a1, a2, b0, b2)
    print(ol.len(), ol[0], ol[2], oa.len(), oa[0], oa[2])
    print(empty_list.len(), empty_list[0], empty_arr.len())
    print(nested_empty.len(), nested_empty[0].len(), nested_empty[1][1], nested_empty[2].len())
    print(s0, s1, s2)
    print(pv0, pv1, pe0.len(), pe1.len(), pe1[1])
}
"#;

    let (out, _c_src) = run_all_modes("coercions_and_empty", source);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(
        lines,
        [
            "1 2 -1 10 30",
            "3 4 6 3 7 9",
            "1 99 0",
            "3 0 2 0",
            "hi missing yo",
            "-9 42 0 2 8",
        ]
    );
}

#[test]
fn c11_trigraphs_in_strings_consts_lists_and_arrays() {
    let source = r#"
const TRIGRAPH_CONST: &str = "??= ??( ??/ ??) ??' ??< ??! ??> ??-"
const TRAILING_SLASH: &str = "end??/"

fn main() {
    let direct = "what??= a??(b ??/n ??) ??' ??< ??! ??> ??-"
    let trailing = "quote??/"
    let list: [&str] = [
        "??=",
        "??(",
        "??/",
        "??)",
        "??'",
        "??<",
        "??!",
        "??>",
        "??-",
    ]
    let arr: [&str; 9] = [
        "??=",
        "??(",
        "??/",
        "??)",
        "??'",
        "??<",
        "??!",
        "??>",
        "??-",
    ]
    let n = 42
    let ftext = f"??={n}??/end"
    print(TRIGRAPH_CONST, TRIGRAPH_CONST.len())
    print(TRAILING_SLASH, TRAILING_SLASH.len())
    print(direct, direct.len())
    print(trailing, trailing.len())
    print(list.len(), list[0], list[2], list[8], list[2].len())
    print(arr.len(), arr[1], arr[2], arr[7], arr[2].len())
    print(ftext, ftext.len())
}
"#;

    let (out, _c_src) = run_all_modes("c11_trigraphs", source);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(
        lines,
        [
            "??= ??( ??/ ??) ??' ??< ??! ??> ??- 35",
            "end??/ 6",
            "what??= a??(b ??/n ??) ??' ??< ??! ??> ??- 42",
            "quote??/ 8",
            "9 ??= ??/ ??- 3",
            "9 ??( ??/ ??> 3",
            "??=42??/end 11",
        ]
    );
}
