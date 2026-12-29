use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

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
            "kraken_noalias_loop_{label}_{}_{}",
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

fn run_release_debug_san(label: &str, source: &str) -> (String, String) {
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
    assert_eq!(rel_out, san_out, "release vs ASan+UBSan mismatch for {label}");

    (rel_out, c_src)
}

fn assert_panics_both_modes(
    label: &str,
    source: &str,
    expected_stdout: &str,
    expected_stderr_substr: &str,
) {
    let dir = TempDir::new(label);
    let file = dir.write("main.kr", source);
    let path_str = file.to_str().expect("utf8 path");

    for mode in ["--release", "--debug"] {
        let out = run_kraken(&dir.path, &["run", mode, path_str]);
        assert!(
            !out.status.success(),
            "expected panic in {mode} for {label}, but exited successfully with stdout:\n{}",
            String::from_utf8_lossy(&out.stdout)
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(
            stdout, expected_stdout,
            "side effects before panic differed in {mode} for {label}\nstderr:\n{stderr}"
        );
        assert!(
            stderr.contains(expected_stderr_substr),
            "expected `{expected_stderr_substr}` in stderr ({mode}, {label}), got:\n{stderr}"
        );
    }
}

#[test]
fn loop_versioning_preserves_exact_side_effects_before_oob_panic() {
    // Direct `xs[i]` with `end > xs.len()`: must print elements 0..len-1 then panic on xs[len].
    assert_panics_both_modes(
        "version_direct_oob",
        r#"
fn print_n(xs: &[int], n: usize) {
    for i in 0..n {
        print(xs[i])
    }
}
fn main() {
    let xs = [10, 20, 30]
    print_n(&xs, 5)
}
"#,
        "10\n20\n30\n",
        "list index out of bounds: index 3, len 3",
    );

    // The same for loops that have their end, also if that is the largest number.
    for (loop_, n, printed, panic) in [
        ("for i in 0..=n { print(xs[i]) }", "3", "10\n20\n30\n", "list index out of bounds: index 3, len 3"),
        ("for i in 0..=n { print(xs[i]) }", "usize.max", "10\n20\n30\n", "list index out of bounds: index 3, len 3"),
        ("for i in 1..=n { print(xs[i - 1]) }", "4", "10\n20\n30\n", "list index out of bounds: index 3, len 3"),
        ("for i in 2..=n { print(xs[i - 2 + 1]) }", "4", "20\n30\n", "list index out of bounds: index 3, len 3"),
        ("print(xs[1..=n])", "3", "", "list part out of bounds: 1..=3, len 3"),
        ("print(xs[1..=n])", "usize.max", "", "list part out of bounds: 1..=18446744073709551615, len 3"),
    ] {
        let program = |n: &str| {
            format!("fn print_n(xs: &[int], n: usize) {{\n    {loop_}\n}}\nfn main() {{\n    let xs = [10, 20, 30]\n    print_n(&xs, {n})\n}}\n")
        };
        assert_panics_both_modes("version_with_end", &program(n), printed, panic);
    }

    // Offset `xs[i - 1]` with `end > xs.len() + 1`: must print 0..2 then panic on index 3.
    assert_panics_both_modes(
        "version_sub_oob",
        r#"
fn print_shifted(xs: &[int], n: usize) {
    for i in 1..n {
        print(xs[i - 1])
    }
}
fn main() {
    let xs = [7, 8, 9]
    print_shifted(&xs, 6)
}
"#,
        "7\n8\n9\n",
        "list index out of bounds: index 3, len 3",
    );

    // Linear `xs[base + i]` with `base + n > xs.len()`: must print in-bounds elements then panic.
    assert_panics_both_modes(
        "version_add_local_oob",
        r#"
fn print_window(xs: &[int], base: usize, n: usize) {
    for i in 0..n {
        print(xs[base + i])
    }
}
fn main() {
    let xs = [1, 2, 3, 4]
    print_window(&xs, 2, 4)
}
"#,
        "3\n4\n",
        "list index out of bounds: index 4, len 4",
    );

    // Negative signed start must take fallback loop and panic immediately.
    assert_panics_both_modes(
        "version_neg_start_oob",
        r#"
fn run(xs: &[int], s: int, e: int) {
    for i in s..e {
        print(xs[i])
    }
}
fn main() {
    let xs = [10, 20]
    run(&xs, -1, 2)
}
"#,
        "",
        "list index out of bounds",
    );

    // Conditional indexing when `end > xs.len()` but branch is never taken past `len` must NOT panic!
    let (out, c_src) = run_release_debug_san(
        "version_conditional_no_panic",
        r#"
fn run(xs: &[int], n: usize) {
    for i in 0..n {
        if i < 2 {
            print(xs[i])
        }
    }
}
fn main() {
    let xs = [11, 22]
    run(&xs, 10)
}
"#,
    );
    assert_eq!(out, "11\n22\n");
    assert!(
        c_src.contains("KR_LIKELY("),
        "expected loop versioning fast-path guard in C output"
    );
}

#[test]
fn offset_elision_elides_in_bounds_and_panics_out_of_bounds() {
    // `1..xs.len()` statically elides `xs[i]` and `xs[i - 1]` with zero runtime idx checks in the loop.
    let (out, c_src) = run_release_debug_san(
        "offset_elision_ok",
        r#"
fn sum_diffs(xs: &[int]) -> int {
    let mut s = 0
    for i in 1..xs.len() {
        s += xs[i] - xs[i - 1]
    }
    return s
}
fn sum_bytes(s: &str) -> int {
    let mut acc = 0
    for j in 1..(s.len() + 1) {
        let b = s.byte(j - 1) else 0u8
        acc += b as int
    }
    return acc
}
fn main() {
    let xs = [3, 10, 14, 25]
    print(sum_diffs(&xs))
    print(sum_bytes("ABC"))
}
"#,
    );
    assert_eq!(out, "22\n198\n");

    let sum_diffs_fn = c_src
        .split("kr_fn_sum_diffs__noalias(")
        .nth(1)
        .expect("sum_diffs__noalias definition")
        .split("\n}\n")
        .next()
        .unwrap();
    assert!(
        !sum_diffs_fn.contains("idx_const") && !sum_diffs_fn.contains("idx_mut"),
        "expected static offset elision to eliminate all bounds checks in sum_diffs:\n{sum_diffs_fn}"
    );
    assert!(
        sum_diffs_fn.contains("restrict _d_v0"),
        "expected function-parameter restrict data-pointer hoisting in sum_diffs__noalias:\n{sum_diffs_fn}"
    );

    // `xs[i - 2]` with `1..xs.len()` must STILL panic at `i == 1` (bounds check in --release,
    // checked usize underflow in --debug) after printing `xs[0] == 5`.
    {
        let dir = TempDir::new("offset_elision_minus_2_panics");
        let file = dir.write(
            "main.kr",
            r#"
fn bad(xs: &[int]) -> int {
    let mut s = 0
    for i in 1..xs.len() {
        print(xs[i - 1])
        s += xs[i - 2]
    }
    return s
}
fn main() {
    let xs = [5, 6, 7]
    print(bad(&xs))
}
"#,
        );
        let p = file.to_str().unwrap();
        let rel = run_kraken(&dir.path, &["run", "--release", p]);
        assert!(!rel.status.success());
        assert_eq!(String::from_utf8_lossy(&rel.stdout), "5\n");
        assert!(String::from_utf8_lossy(&rel.stderr).contains("list index out of bounds"));
        let dbg = run_kraken(&dir.path, &["run", "--debug", p]);
        assert!(!dbg.status.success());
        assert_eq!(String::from_utf8_lossy(&dbg.stdout), "5\n");
        assert!(String::from_utf8_lossy(&dbg.stderr).contains("integer overflow"));
    }

    // `xs[i - 1]` with `0..xs.len()` must STILL panic at `i == 0`.
    {
        let dir = TempDir::new("offset_elision_zero_start_panics");
        let file = dir.write(
            "main.kr",
            r#"
fn bad0(xs: &[int]) -> int {
    let mut s = 0
    for i in 0..xs.len() {
        s += xs[i - 1]
    }
    return s
}
fn main() {
    let xs = [5, 6, 7]
    print(bad0(&xs))
}
"#,
        );
        let p = file.to_str().unwrap();
        let rel = run_kraken(&dir.path, &["run", "--release", p]);
        assert!(!rel.status.success());
        assert_eq!(String::from_utf8_lossy(&rel.stdout), "");
        assert!(String::from_utf8_lossy(&rel.stderr).contains("list index out of bounds"));
        let dbg = run_kraken(&dir.path, &["run", "--debug", p]);
        assert!(!dbg.status.success());
        assert_eq!(String::from_utf8_lossy(&dbg.stdout), "");
        assert!(String::from_utf8_lossy(&dbg.stderr).contains("integer overflow"));
    }
}

#[test]
fn data_pointer_restrict_never_hoisted_when_list_is_resized() {
    let (out, c_src) = run_release_debug_san(
        "no_hoist_resized",
        r#"
fn grow_and_sum(xs: &mut [int]) -> int {
    for i in 0..200 {
        xs.push(i)
    }
    let mut s = 0
    for i in 0..xs.len() {
        s += xs[i]
    }
    return s
}

fn pop_and_read(xs: &mut [int]) -> int {
    let _ = xs.pop()
    return xs[0] + xs[xs.len() - 1]
}

fn insert_and_read(xs: &mut [int]) -> int {
    xs.insert(1, 99)
    return xs[1] + xs[2]
}

fn clear_and_refill(xs: &mut [int]) -> int {
    xs.clear()
    xs.push(42)
    return xs[0]
}

fn append_and_read(xs: &mut [int], other: [int]) -> int {
    xs.append(other)
    return xs[xs.len() - 1]
}

fn helper_push(xs: &mut [int]) {
    for i in 0..50 {
        xs.push(i)
    }
}

fn indirect_resize(xs: &mut [int]) -> int {
    let before = xs[0]
    helper_push(xs)
    return before + xs[xs.len() - 1]
}

fn main() {
    let mut a: [int] = [1]
    print(grow_and_sum(&mut a))
    let mut b = [10, 20, 30]
    print(pop_and_read(&mut b))
    let mut c = [1, 2, 3]
    print(insert_and_read(&mut c))
    let mut d = [5, 6, 7]
    print(clear_and_refill(&mut d))
    let mut e = [1, 2]
    print(append_and_read(&mut e, [8, 9]))
    let mut f = [7]
    print(indirect_resize(&mut f))
}
"#,
    );
    assert_eq!(out, "19901\n30\n101\n42\n9\n56\n");

    for fn_name in [
        "kr_fn_grow_and_sum",
        "kr_fn_pop_and_read",
        "kr_fn_insert_and_read",
        "kr_fn_clear_and_refill",
        "kr_fn_append_and_read",
        "kr_fn_indirect_resize",
    ] {
        assert!(
            !c_src.contains(&format!("{fn_name}__noalias(")),
            "function {fn_name} resizes param v0 and MUST NOT emit __noalias helper"
        );
        let sig = format!("{fn_name}(");
        let body = c_src
            .split(&sig)
            .nth(2)
            .unwrap_or_else(|| panic!("missing definition for {fn_name}"))
            .split("\n}\n")
            .next()
            .unwrap();
        assert!(
            !body.contains("restrict _d_v0"),
            "function {fn_name} resizes param v0 and MUST NOT hoist _d_v0:\n{body}"
        );
    }
}

#[test]
fn aliased_readonly_params_and_swapped_loop_lists_are_sanitizer_clean() {
    let (out, c_src) = run_release_debug_san(
        "aliased_readonly_and_swapped",
        r#"
fn dot(a: &[int], b: &[int], n: usize) -> int {
    let mut s = 0
    for i in 0..n {
        s += a[i] * b[i]
    }
    return s
}

fn match_bytes(a: &str, b: &str) -> int {
    let n = a.len()
    let mut same = 0
    for i in 0..n {
        let ca = a.byte(i) else 0u8
        let cb = b.byte(i) else 0u8
        if ca == cb {
            same += 1
        }
    }
    return same
}

fn edit_distance(a: &[u8], b: &[u8]) -> int {
    let n = a.len()
    let m = b.len()
    let mut prev: [int] = []
    let mut curr: [int] = []
    for j in 0..(m + 1) {
        prev.push(j as int)
        curr.push(0)
    }
    for i in 1..(n + 1) {
        curr[0] = i as int
        let ai = a[i - 1]
        for j in 1..(m + 1) {
            if ai == b[j - 1] {
                curr[j] = prev[j - 1]
            } else {
                let mut best = prev[j]
                let ins = curr[j - 1]
                if ins < best { best = ins }
                let sub = prev[j - 1]
                if sub < best { best = sub }
                curr[j] = best + 1
            }
        }
        let tmp = prev
        prev = curr
        curr = tmp
    }
    return prev[m]
}

fn main() {
    let v = [2, 3, 4, 5]
    print(dot(&v, &v, v.len()))
    let s = "kitten"
    print(match_bytes(s, s))
    let a: [u8] = [107u8, 105u8, 116u8, 116u8, 101u8, 110u8]
    let b: [u8] = [115u8, 105u8, 116u8, 116u8, 105u8, 110u8, 103u8]
    print(edit_distance(&a, &b))
    print(edit_distance(&a, &a))
}
"#,
    );
    assert_eq!(out, "54\n6\n3\n0\n");

    let dot_body = c_src
        .split("kr_fn_dot__noalias(")
        .nth(1)
        .expect("dot__noalias definition")
        .split("\n}\n")
        .next()
        .unwrap();
    assert!(
        dot_body.contains("restrict _d_v0") && dot_body.contains("restrict _d_v1"),
        "expected function-parameter restrict hoisting on read-only dot params:\n{dot_body}"
    );
    assert!(
        c_src.contains("kr_loop_kr_fn_edit_distance_"),
        "expected outlined static inline loop helper with restrict params for edit_distance"
    );
}

#[test]
fn constant_divisor_div_rem_fast_and_still_panics_on_zero_and_min_neg1() {
    let (out, c_src) = run_release_debug_san(
        "const_div_rem_ok",
        r#"
fn test_divs(x: int, u: u64) -> int {
    let a = x / 2
    let b = x % 2
    let c = x / -3
    let d = x % -3
    let e = (u / 26u64) as int
    let f = (u % 26u64) as int
    return a + b + c + d + e + f
}
fn main() {
    print(test_divs(100, 1000u64))
    print(test_divs(-100, 25u64))
    print(i64.min / 2)
    print(i64.min % 2)
}
"#,
    );
    assert_eq!(out, "68\n7\n-4611686018427387904\n0\n");

    let body = c_src
        .split("kr_fn_test_divs(")
        .nth(2)
        .expect("test_divs definition")
        .split("\n}\n")
        .next()
        .unwrap();
    assert!(
        !body.contains("kr_div_") && !body.contains("kr_rem_"),
        "expected safe constant divisors to emit direct / and %:\n{body}"
    );

    assert_panics_both_modes(
        "const_div_zero",
        "fn main() { let x = 42; print(x / 0) }",
        "",
        "division by zero",
    );
    assert_panics_both_modes(
        "const_rem_zero",
        "fn main() { let x = 42; print(x % 0) }",
        "",
        "remainder by zero",
    );
    assert_panics_both_modes(
        "const_div_min_neg1",
        "fn main() { let x = i64.min; print(x / -1) }",
        "",
        "integer overflow in division",
    );
    assert_panics_both_modes(
        "const_rem_min_neg1",
        "fn main() { let x = i64.min; print(x % -1) }",
        "",
        "integer overflow in remainder",
    );
    assert_panics_both_modes(
        "const_u64_div_zero",
        "fn main() { let x: u64 = 42u64; print(x / 0u64) }",
        "",
        "division by zero",
    );

    // Regression: mutating a divisor local through `&mut` must NEVER use stale `const_ints`.
    assert_panics_both_modes(
        "const_div_mut_alias_zero",
        r#"
fn zero_it(p: &mut int) { *p = 0 }
fn crash_div(x: int) -> int {
    let mut d = 2
    zero_it(&mut d)
    return x / d
}
fn main() { print(crash_div(10)) }
"#,
        "",
        "division by zero",
    );
    assert_panics_both_modes(
        "const_rem_mut_alias_zero",
        r#"
fn zero_it(p: &mut int) { *p = 0 }
fn crash_rem(x: int) -> int {
    let mut d = 2
    zero_it(&mut d)
    return x % d
}
fn main() { print(crash_rem(10)) }
"#,
        "",
        "remainder by zero",
    );
    assert_panics_both_modes(
        "const_div_mut_alias_neg_one_overflow",
        r#"
fn set_neg_one(p: &mut int) { *p = -1 }
fn crash_min_div() -> int {
    let mut d = 2
    set_neg_one(&mut d)
    return (-9223372036854775807 - 1) / d
}
fn main() { print(crash_min_div()) }
"#,
        "",
        "integer overflow",
    );
    assert_panics_both_modes(
        "const_rem_mut_alias_neg_one_overflow",
        r#"
fn set_neg_one(p: &mut int) { *p = -1 }
fn crash_min_rem() -> int {
    let mut d = 2
    set_neg_one(&mut d)
    return (-9223372036854775807 - 1) % d
}
fn main() { print(crash_min_rem()) }
"#,
        "",
        "integer overflow",
    );
    assert_panics_both_modes(
        "const_div_mut_alias_second_block",
        r#"
fn zero_it(p: &mut int) { *p = 0 }
fn crash_div_bb2(x: int, flag: bool) -> int {
    let mut d = 2
    if flag {
        zero_it(&mut d)
    }
    return x / d
}
fn main() { print(crash_div_bb2(10, true)) }
"#,
        "",
        "division by zero",
    );
}

#[test]
fn expression_folding_respects_reassignment_order_and_overflow() {
    let (out, _) = run_release_debug_san(
        "expr_fold_order",
        r#"
fn step_vals(a0: float, b0: float) -> float {
    let mut a = a0
    let mut b = b0
    let tmp = a * a - b * b + 1.5
    b = 2.0 * a * b + 0.5
    a = tmp
    return a * 10.0 + b
}
fn main() {
    print(step_vals(3.0, 2.0) as int)
}
"#,
    );
    // tmp = 9 - 4 + 1.5 = 6.5; b = 12 + 0.5 = 12.5; 6.5*10 + 12.5 = 77.5 -> 77
    assert_eq!(out, "77\n");

    // Checked overflow in `--debug` must still panic inside folded arithmetic expressions.
    let dir = TempDir::new("expr_fold_overflow_dbg");
    let file = dir.write(
        "main.kr",
        "fn main() { let x = i64.max; let y = (x + 1) * 2; print(y) }",
    );
    let out = run_kraken(&dir.path, &["run", "--debug", file.to_str().unwrap()]);
    assert!(!out.status.success(), "expected overflow panic in --debug");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("overflow"),
        "expected overflow message, got: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn loop_carried_minmax_reassociation_is_exact_across_orderings_and_edge_values() {
    let (out, _) = run_release_debug_san(
        "minmax_reassoc_exact",
        r#"
fn dp_order1(prev: &[int], curr: &mut [int]) {
    let m = prev.len()
    for j in 1..m {
        let mut best = prev[j]
        let ins = curr[j - 1]
        if ins < best { best = ins }
        let sub = prev[j - 1]
        if sub < best { best = sub }
        curr[j] = best + 1
    }
}

fn dp_order2(prev: &[int], curr: &mut [int]) {
    let m = prev.len()
    for j in 1..m {
        let mut best = curr[j - 1]
        let del = prev[j]
        if del < best { best = del }
        let sub = prev[j - 1]
        if sub < best { best = sub }
        curr[j] = best + 1
    }
}

fn dp_max_neg(prev: &[int], curr: &mut [int]) {
    let m = prev.len()
    for j in 1..m {
        let mut best = prev[j]
        let left = curr[j - 1]
        if left > best { best = left }
        let diag = prev[j - 1]
        if diag > best { best = diag }
        curr[j] = best - 1
    }
}

fn main() {
    let prev = [10, -5, 3, -100, 50, 0]
    let mut c1 = [2, 0, 0, 0, 0, 0]
    let mut c2 = [2, 0, 0, 0, 0, 0]
    dp_order1(&prev, &mut c1)
    dp_order2(&prev, &mut c2)
    for i in 0..c1.len() {
        assert(c1[i] == c2[i])
        print(c1[i])
    }
    let mut cm = [-10, 0, 0, 0, 0, 0]
    dp_max_neg(&prev, &mut cm)
    print(cm[5])
}
"#,
    );
    assert_eq!(out, "2\n-4\n-4\n-99\n-99\n-98\n49\n");
}

#[test]
fn element_register_promotion_emits_and_preserves_early_exit_and_panic_semantics() {
    // Valid Form A (4-field struct ref) and Form B (SoA scalar buffers) emit promotion locals
    // and match cleanly across --release, --debug, and ASan+UBSan.
    let (out, c_src) = run_release_debug_san(
        "elem_promo_ok",
        r#"
struct Body {
    x: float
    y: float
    vx: float
    vy: float
}

fn step_aos(objs: &mut [Body], dt: float) {
    for b in objs {
        b.x += b.vx * dt
        b.y += b.vy * dt
        b.vy -= 9.81 * dt
        if b.y < 0.0 {
            b.y = -b.y
            b.vy = -b.vy * 0.9
        }
    }
}

fn step_soa(ys: &mut [float], vys: &mut [float], n: usize, dt: float) {
    for i in 0..n {
        ys[i] = ys[i] + vys[i] * dt
        vys[i] = vys[i] - 9.81 * dt
        if ys[i] < 0.0 {
            ys[i] = -ys[i]
            vys[i] = -vys[i] * 0.9
        }
    }
}

fn main() {
    let mut objs = [
        Body(x: 0.0, y: 0.05, vx: 1.0, vy: -5.0),
        Body(x: 1.0, y: 10.0, vx: 2.0, vy: 1.0),
    ]
    let mut ys = [0.05, 10.0]
    let mut vys = [-5.0, 1.0]
    for _ in 0..10 {
        step_aos(&mut objs, 0.02)
        step_soa(&mut ys, &mut vys, 2, 0.02)
    }
    print((objs[0].y * 1000.0) as int, (ys[0] * 1000.0) as int)
    print((objs[1].vy * 1000.0) as int, (vys[1] * 1000.0) as int)
}
"#,
    );
    assert_eq!(out, "750 750\n-962 -962\n");
    assert!(
        c_src.contains("_elem_v"),
        "expected struct element promotion in step_aos"
    );
    assert!(
        c_src.contains("_c_"),
        "expected scalar element promotion in step_soa"
    );

    // Early `break` inside `for b in objs` and `for i in 0..n` MUST preserve mutations up to break.
    let (out2, _) = run_release_debug_san(
        "elem_promo_break_safe",
        r#"
struct Pair { a: int, b: int }

fn mutate_until(ps: &mut [Pair]) {
    for p in ps {
        p.a += 10
        if p.b == 2 {
            p.b = 99
            break
        }
    }
}

fn mutate_soa_until(xs: &mut [int], n: usize) {
    for i in 0..n {
        xs[i] = xs[i] + 10
        if xs[i] > 20 {
            xs[i] = -1
            break
        }
    }
}

fn main() {
    let mut ps = [Pair(a: 1, b: 1), Pair(a: 2, b: 2), Pair(a: 3, b: 3)]
    mutate_until(&mut ps)
    print(ps[0].a, ps[1].a, ps[1].b, ps[2].a)

    let mut xs = [5, 15, 25]
    mutate_soa_until(&mut xs, 3)
    print(xs[0], xs[1], xs[2])
}
"#,
    );
    assert_eq!(out2, "11 12 99 3\n15 -1 25\n");

    // Panic mid-iteration must preserve prior writes and print exact side effects before panic.
    assert_panics_both_modes(
        "elem_promo_panic_safe",
        r#"
fn run(xs: &mut [int], ys: &[int], n: usize) {
    for i in 0..n {
        xs[i] = xs[i] + 1
        print(xs[i])
        if ys[i] == 0 {
            xs[i] = 999
        }
    }
}
fn main() {
    let mut xs = [10, 20, 30]
    let ys = [1, 0]
    run(&mut xs, &ys, 3)
}
"#,
        "11\n21\n31\n",
        "list index out of bounds: index 2, len 2",
    );
}

/// A variable that a loop sets, but doesn't read, keeps its value if the loop never sets it.
#[test]
fn variables_that_a_loop_may_not_set_keep_their_value() {
    let (out, c_src) = run_release_debug_san(
        "maybe_set",
        r#"
fn in_order(keys: &[int]) -> bool {
    let mut ok = true
    for i in 1..keys.len() as int { if keys[i - 1] >= keys[i] { ok = false } }
    return ok
}
fn last_over(xs: &[int], limit: int) -> int {
    let mut last = -7
    for row in 0..3 {
        for i in 0..xs.len() as int { if xs[i] > limit { last = xs[i] + row } }
    }
    return last
}
fn main() {
    let keys = [1, 2, 3, 4]
    let mut ok = true
    let mut at = 5
    let mut size = 1.5
    for i in 0..4 { if keys[i] < 0 { ok = false; at = i; size = 0.5 } }
    print(ok, at, size)
    ok = true
    for i in 0..4 { if keys[i] == 3 { ok = false; at = i; size = 0.5 } }
    print(ok, at, size)
    print(in_order(&keys), in_order(&[1, 3, 2]))
    print(last_over(&keys, 9), last_over(&keys, 2))
    let mut found = 'n'
    for i in 0..4 { if keys[i] > 8 { found = 'y'; break } }
    print(found)
}
"#,
    );
    assert_eq!(out, "true 5 1.5\nfalse 2 0.5\ntrue false\n-7 6\nn\n");
    assert!(c_src.contains("kr_loop_"), "no loop became a function of its own");
}

/// `for i, x in xs` reads `xs[i]` without a check, and other lists only have one check in front of the loop. None of that
/// may count for a name that stands for something else in the loop.
#[test]
fn numbers_of_items_only_leave_out_checks_that_cannot_fail() {
    let list = "list index out of bounds: index";
    let three = "let xs = [1, 2, 3]";
    let programs = [
        ("item_hides_list", "let xs = [[1], [2], [3]]\nfor i, xs in xs { print(xs[i]) }".to_string(), "1\n", "1, len 1"),
        ("number_hidden", format!("{three}\nfor i, x in xs {{ let i = i + x as usize * 5\nprint(xs[i]) }}"), "", "5, len 3"),
        ("number_hidden_in_a_block", format!("{three}\nfor i, x in xs {{ if x == 3 {{ let i = 9\nprint(xs[i]) }} }}"), "", "9, len 3"),
        ("list_hidden", format!("{three}\nfor i, x in xs {{ let xs = [x]\nprint(xs[i]) }}"), "1\n", "1, len 1"),
        ("pointer_changes", format!("{three}\nlet one = [7]\nlet mut r = &xs\nfor i, x in r {{ print(x, r[i])\nr = &one }}"), "1 1\n", "1, len 1"),
        ("shorter", format!("{three}\nlet ys = [1, 2]\nlet mut s = 0\nfor i, x in xs {{ s += x * ys[i] }}\nprint(s)"), "", "2, len 2"),
        ("after", format!("{three}\nlet mut s = 0\nfor i, x in xs {{ s += x * xs[i + 1] }}\nprint(s)"), "", "3, len 3"),
        ("outer_name", "let x = [1, 2, 3, 4]\nlet rows = [[1], [2, 3], [4]]\nlet mut s = 0\nfor i, x in rows { s += x[i] }\nprint(s, x.len())".to_string(), "", "2, len 1"),
        ("number_of_the_inner_loop", format!("{three}\nlet ys = [1, 2, 3, 4]\nfor i, x in xs {{ for i, y in ys {{ if i == 3 {{ print(x, y, xs[i]) }} }} }}"), "", "3, len 3"),
        ("changed_items", format!("let mut {}\nlet ys = [1, 2]\nfor i, x in &mut xs {{ *x += ys[i] }}\nprint(xs[0])", &three[4..]), "", "2, len 2"),
    ];
    for (label, body, stdout, panic) in programs {
        assert_panics_both_modes(label, &format!("fn main() {{\n{body}\n}}\n"), stdout, &format!("{list} {panic}"));
    }
}

#[test]
fn numbers_of_items_are_sanitizer_clean() {
    let source = r#"
struct Named { name: str, tags: [str] }

fn numbered(all: &mut [Named]) {
    for i, one in all {
        one.name = f"{i}{one.name}"
        for j, tag in &mut one.tags { tag.push_str(f"{i}{j}") }
        one.tags.push(f"{one.tags.len()}")
    }
}

fn main() {
    let mut all: [Named] = []
    for i in 0..5 { all.push(Named(name: f"n{i}", tags: [str("a"), str("b")])) }
    numbered(&mut all)
    let mut kept: [&str] = []
    for i, one in all {
        if i % 2 == 1 { continue }
        for j, tag in one.tags {
            if j == 2 && i == 4 { break }
            kept.push(tag)
        }
    }
    for i, tag in kept { print(i, tag) }
    for i, line in f"x\ny{kept.len()}\n".lines() { if i == 1 { print(line) } }
    for i, part in str("a, b, c").split(f", ") { if part == "b" { print(i) } }
    let xs = [3, 1, 2]
    let mut sum = 0
    for i, x in xs { sum += x * xs[xs.len() - 1 - i] }
    print(sum)
}
"#;
    let (out, _) = run_release_debug_san("numbers_of_items", source);
    assert_eq!(out, "0 a00\n1 b01\n2 2\n3 a20\n4 b21\n5 2\n6 a40\n7 b41\ny8\n1\n13\n");
}
