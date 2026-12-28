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
            "kraken_radix_sort_{label}_{}_{}",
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

fn compile_and_run_c(dir: &Path, label: &str, c_src: &str, extra_flags: &[&str]) -> String {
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
    let run = run_cmd.output().expect("run compiled binary");
    assert!(
        run.status.success(),
        "binary failed ({label}):\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    String::from_utf8(run.stdout).expect("utf8 stdout")
}

fn run_all_modes(label: &str, source: &str) -> (String, String) {
    let dir = TempDir::new(label);
    let file = dir.write("main.kr", source);
    let path_str = file.to_str().expect("utf8 path");

    // 1. kraken run --release
    let rel = run_kraken(&dir.path, &["run", "--release", path_str]);
    assert!(
        rel.status.success(),
        "kraken run --release failed for {label}\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&rel.stdout),
        String::from_utf8_lossy(&rel.stderr)
    );
    let rel_out = String::from_utf8(rel.stdout).expect("utf8 stdout");

    // 2. kraken run --debug (overflow checks + -O0)
    let dbg = run_kraken(&dir.path, &["run", "--debug", path_str]);
    assert!(
        dbg.status.success(),
        "kraken run --debug failed for {label}\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&dbg.stdout),
        String::from_utf8_lossy(&dbg.stderr)
    );
    let dbg_out = String::from_utf8(dbg.stdout).expect("utf8 stdout");
    assert_eq!(rel_out, dbg_out, "release vs debug output mismatch for {label}");

    // 3. Emitted C under ASan + UBSan + -Werror
    let c_src = emit_c(&dir.path, &file);
    let san_out = compile_and_run_c(
        &dir.path,
        "san",
        &c_src,
        &[
            "-O1",
            "-g",
            "-fsanitize=address,undefined",
            "-fno-sanitize-recover=undefined",
        ],
    );
    assert_eq!(rel_out, san_out, "release vs ASan/UBSan output mismatch for {label}");

    // 4. Emitted C under -O3 -DKR_CHECK_ALLOC_SIZE -Werror
    let chk_out = compile_and_run_c(
        &dir.path,
        "chk",
        &c_src,
        &["-O3", "-DKR_CHECK_ALLOC_SIZE"],
    );
    assert_eq!(rel_out, chk_out, "release vs KR_CHECK_ALLOC_SIZE output mismatch for {label}");

    (rel_out, c_src)
}

#[test]
fn radix_sort_all_integer_types_release_debug_and_sanitizers() {
    let source = r#"
import { is_sorted, sort } from "std/collections"

fn next_rand(seed: &mut u64) -> u64 {
    let mut x = *seed
    x ^= x << 13
    x ^= x >> 7
    x ^= x << 17
    *seed = x
    return x
}

fn check_signed[T](xs: &mut [T], sum_before: i128, xor_before: u64) {
    let n = xs.len()
    sort(xs)
    assert(xs.len() == n)
    assert(is_sorted(xs))
    let mut sum_after: i128 = 0
    let mut xor_after: u64 = 0
    for x in xs {
        sum_after += (*x) as i128
        xor_after ^= (*x) as u64
    }
    assert(sum_after == sum_before)
    assert(xor_after == xor_before)
}

fn check_unsigned[T](xs: &mut [T], sum_before: u128, xor_before: u64) {
    let n = xs.len()
    sort(xs)
    assert(xs.len() == n)
    assert(is_sorted(xs))
    let mut sum_after: u128 = 0
    let mut xor_after: u64 = 0
    for x in xs {
        sum_after += (*x) as u128
        xor_after ^= (*x) as u64
    }
    assert(sum_after == sum_before)
    assert(xor_after == xor_before)
}

fn test_i8() {
    let sizes: [usize] = [0, 1, 2, 255, 256, 257, 1000, 10000]
    let mut seed: u64 = 0x1111222233334444
    for sz in sizes {
        let mut xs: [i8] = []
        let mut sum: i128 = 0
        let mut xr: u64 = 0
        for i in 0..sz {
            let v: i8 = i == 0 ? i8.max : (i == 1 ? i8.min : (i == 2 ? -1i8 : (i == 3 ? 0i8 : (next_rand(&mut seed) as i8))))
            xs.push(v)
            sum += v as i128
            xr ^= v as u64
        }
        check_signed(&mut xs, sum, xr)
        if sz >= 2 {
            assert(xs[0] == i8.min)
            assert(xs[sz - 1] == i8.max)
        }
        // Already sorted
        check_signed(&mut xs, sum, xr)
        // Reverse sorted
        xs.reverse()
        check_signed(&mut xs, sum, xr)
    }
    // All equal & 2 distinct values
    let mut eq: [i8] = []
    let mut two: [i8] = []
    for i in 0..500usize {
        eq.push(-42i8)
        two.push(i % 2 == 0 ? 127i8 : -128i8)
    }
    sort(&mut eq)
    assert(is_sorted(&eq) && eq[0] == -42i8 && eq[499] == -42i8)
    sort(&mut two)
    assert(is_sorted(&two) && two[0] == -128i8 && two[249] == -128i8 && two[250] == 127i8)
}

fn test_u8() {
    let sizes: [usize] = [0, 1, 2, 255, 256, 257, 1000, 10000]
    let mut seed: u64 = 0x2222333344445555
    for sz in sizes {
        let mut xs: [u8] = []
        let mut sum: u128 = 0
        let mut xr: u64 = 0
        for i in 0..sz {
            let v: u8 = i == 0 ? u8.max : (i == 1 ? u8.min : (next_rand(&mut seed) as u8))
            xs.push(v)
            sum += v as u128
            xr ^= v as u64
        }
        check_unsigned(&mut xs, sum, xr)
        if sz >= 2 {
            assert(xs[0] == u8.min)
            assert(xs[sz - 1] == u8.max)
        }
        check_unsigned(&mut xs, sum, xr)
        xs.reverse()
        check_unsigned(&mut xs, sum, xr)
    }
}

fn test_i16() {
    let sizes: [usize] = [0, 1, 2, 255, 256, 257, 1000, 10000]
    let mut seed: u64 = 0x3333444455556666
    for sz in sizes {
        let mut xs: [i16] = []
        let mut sum: i128 = 0
        let mut xr: u64 = 0
        for i in 0..sz {
            let v: i16 = i == 0 ? i16.max : (i == 1 ? i16.min : (i == 2 ? -1i16 : (i == 3 ? 0i16 : (next_rand(&mut seed) as i16))))
            xs.push(v)
            sum += v as i128
            xr ^= v as u64
        }
        check_signed(&mut xs, sum, xr)
        if sz >= 2 {
            assert(xs[0] == i16.min)
            assert(xs[sz - 1] == i16.max)
        }
        check_signed(&mut xs, sum, xr)
        xs.reverse()
        check_signed(&mut xs, sum, xr)
    }
    // Small range (constant high byte) + 2 distinct values
    let mut small: [i16] = []
    let mut two: [i16] = []
    for i in 0..1000usize {
        small.push((next_rand(&mut seed) % 200) as i16)
        two.push(i % 2 == 0 ? i16.max : i16.min)
    }
    sort(&mut small)
    assert(is_sorted(&small))
    sort(&mut two)
    assert(is_sorted(&two) && two[0] == i16.min && two[999] == i16.max)
}

fn test_u16() {
    let sizes: [usize] = [0, 1, 2, 255, 256, 257, 1000, 10000]
    let mut seed: u64 = 0x4444555566667777
    for sz in sizes {
        let mut xs: [u16] = []
        let mut sum: u128 = 0
        let mut xr: u64 = 0
        for i in 0..sz {
            let v: u16 = i == 0 ? u16.max : (i == 1 ? u16.min : (next_rand(&mut seed) as u16))
            xs.push(v)
            sum += v as u128
            xr ^= v as u64
        }
        check_unsigned(&mut xs, sum, xr)
        if sz >= 2 {
            assert(xs[0] == u16.min)
            assert(xs[sz - 1] == u16.max)
        }
        check_unsigned(&mut xs, sum, xr)
        xs.reverse()
        check_unsigned(&mut xs, sum, xr)
    }
}

fn test_i32() {
    let sizes: [usize] = [0, 1, 2, 255, 256, 257, 1000, 10000, 70000]
    let mut seed: u64 = 0x5555666677778888
    for sz in sizes {
        let mut xs: [i32] = []
        let mut sum: i128 = 0
        let mut xr: u64 = 0
        for i in 0..sz {
            let v: i32 = i == 0 ? i32.max : (i == 1 ? i32.min : (i == 2 ? -1i32 : (i == 3 ? 0i32 : (next_rand(&mut seed) as i32))))
            xs.push(v)
            sum += v as i128
            xr ^= v as u64
        }
        check_signed(&mut xs, sum, xr)
        if sz >= 2 {
            assert(xs[0] == i32.min)
            assert(xs[sz - 1] == i32.max)
        }
        check_signed(&mut xs, sum, xr)
        xs.reverse()
        check_signed(&mut xs, sum, xr)
    }
}

fn test_u32() {
    let sizes: [usize] = [0, 1, 2, 255, 256, 257, 1000, 10000, 70000]
    let mut seed: u64 = 0x6666777788889999
    for sz in sizes {
        let mut xs: [u32] = []
        let mut sum: u128 = 0
        let mut xr: u64 = 0
        for i in 0..sz {
            let v: u32 = i == 0 ? u32.max : (i == 1 ? u32.min : (next_rand(&mut seed) as u32))
            xs.push(v)
            sum += v as u128
            xr ^= v as u64
        }
        check_unsigned(&mut xs, sum, xr)
        if sz >= 2 {
            assert(xs[0] == u32.min)
            assert(xs[sz - 1] == u32.max)
        }
        check_unsigned(&mut xs, sum, xr)
        xs.reverse()
        check_unsigned(&mut xs, sum, xr)
    }
}

fn test_i64() {
    let sizes: [usize] = [0, 1, 2, 255, 256, 257, 1000, 10000, 70000]
    let mut seed: u64 = 0x777788889999AAAA
    for sz in sizes {
        let mut xs: [int] = []
        let mut sum: i128 = 0
        let mut xr: u64 = 0
        for i in 0..sz {
            let v: int = i == 0 ? i64.max : (i == 1 ? i64.min : (i == 2 ? -1 : (i == 3 ? 0 : (i == 4 ? i64.min + 1 : (i == 5 ? i64.max - 1 : (next_rand(&mut seed) as int))))))
            xs.push(v)
            sum += v as i128
            xr ^= v as u64
        }
        check_signed(&mut xs, sum, xr)
        if sz >= 2 {
            assert(xs[0] == i64.min)
            assert(xs[sz - 1] == i64.max)
        }
        check_signed(&mut xs, sum, xr)
        xs.reverse()
        check_signed(&mut xs, sum, xr)
    }

    // Small-range > 65536 (constant high bytes + 2-bucket top varying byte)
    let mut sr: [int] = []
    let mut sr_sum: i128 = 0
    let mut sr_xor: u64 = 0
    for _i in 0..70000usize {
        let v = (next_rand(&mut seed) % 100000) as int
        sr.push(v)
        sr_sum += v as i128
        sr_xor ^= v as u64
    }
    check_signed(&mut sr, sr_sum, sr_xor)

    // Non-sampled outlier > 65536 (all values in 0..100 except index 12345 = i64.min, 54321 = i64.max)
    let mut outl: [int] = []
    let mut o_sum: i128 = 0
    let mut o_xor: u64 = 0
    for i in 0..70000usize {
        let v: int = i == 12345 ? i64.min : (i == 54321 ? i64.max : ((next_rand(&mut seed) % 100) as int))
        outl.push(v)
        o_sum += v as i128
        o_xor ^= v as u64
    }
    check_signed(&mut outl, o_sum, o_xor)
    assert(outl[0] == i64.min && outl[69999] == i64.max)

    // Equal prefix then descending
    let mut eq_desc: [int] = []
    for _i in 0..200usize { eq_desc.push(999) }
    for i in 0..200usize { eq_desc.push(500 - (i as int)) }
    sort(&mut eq_desc)
    assert(is_sorted(&eq_desc) && eq_desc[0] == 301 && eq_desc[399] == 999)
}

fn test_u64() {
    let sizes: [usize] = [0, 1, 2, 255, 256, 257, 1000, 10000, 70000]
    let mut seed: u64 = 0x88889999AAAABBBB
    for sz in sizes {
        let mut xs: [u64] = []
        let mut sum: u128 = 0
        let mut xr: u64 = 0
        for i in 0..sz {
            let v: u64 = i == 0 ? u64.max : (i == 1 ? u64.min : next_rand(&mut seed))
            xs.push(v)
            sum += v as u128
            xr ^= v
        }
        check_unsigned(&mut xs, sum, xr)
        if sz >= 2 {
            assert(xs[0] == u64.min)
            assert(xs[sz - 1] == u64.max)
        }
        check_unsigned(&mut xs, sum, xr)
        xs.reverse()
        check_unsigned(&mut xs, sum, xr)
    }
}

fn test_isize() {
    let sizes: [usize] = [0, 1, 2, 255, 256, 257, 1000, 10000, 70000]
    let mut seed: u64 = 0x9999AAAABBBBCCCC
    for sz in sizes {
        let mut xs: [isize] = []
        let mut sum: i128 = 0
        let mut xr: u64 = 0
        for i in 0..sz {
            let v: isize = i == 0 ? isize.max : (i == 1 ? isize.min : (i == 2 ? -1isize : (i == 3 ? 0isize : (next_rand(&mut seed) as isize))))
            xs.push(v)
            sum += v as i128
            xr ^= v as u64
        }
        check_signed(&mut xs, sum, xr)
        if sz >= 2 {
            assert(xs[0] == isize.min)
            assert(xs[sz - 1] == isize.max)
        }
        check_signed(&mut xs, sum, xr)
        xs.reverse()
        check_signed(&mut xs, sum, xr)
    }
}

fn test_usize() {
    let sizes: [usize] = [0, 1, 2, 255, 256, 257, 1000, 10000, 70000]
    let mut seed: u64 = 0xAAAABBBBCCCCDDDD
    for sz in sizes {
        let mut xs: [usize] = []
        let mut sum: u128 = 0
        let mut xr: u64 = 0
        for i in 0..sz {
            let v: usize = i == 0 ? usize.max : (i == 1 ? usize.min : (next_rand(&mut seed) as usize))
            xs.push(v)
            sum += v as u128
            xr ^= v as u64
        }
        check_unsigned(&mut xs, sum, xr)
        if sz >= 2 {
            assert(xs[0] == usize.min)
            assert(xs[sz - 1] == usize.max)
        }
        check_unsigned(&mut xs, sum, xr)
        xs.reverse()
        check_unsigned(&mut xs, sum, xr)
    }
}

fn main() {
    test_i8()
    test_u8()
    test_i16()
    test_u16()
    test_i32()
    test_u32()
    test_i64()
    test_u64()
    test_isize()
    test_usize()
    print("all-10-int-types-ok")
}
"#;

    let (out, c_src) = run_all_modes("all_ints", source);
    assert_eq!(out.trim(), "all-10-int-types-ok");
    for helper in [
        "kr_sort_i8(",
        "kr_sort_u8(",
        "kr_sort_i16(",
        "kr_sort_u16(",
        "kr_sort_i32(",
        "kr_sort_u32(",
        "kr_sort_i64(",
        "kr_sort_u64(",
        "kr_sort_isize(",
        "kr_sort_usize(",
    ] {
        assert!(c_src.contains(helper), "expected emitted C to contain {helper}");
    }
}

#[test]
fn radix_sort_f64_and_f32_release_debug_and_sanitizers() {
    let source = r#"
import { is_sorted, sort } from "std/collections"

fn next_rand(seed: &mut u64) -> u64 {
    let mut x = *seed
    x ^= x << 13
    x ^= x >> 7
    x ^= x << 17
    *seed = x
    return x
}

fn is_nan64(x: f64) -> bool {
    let y = x
    return x != y
}

fn is_nan32(x: f32) -> bool {
    let y = x
    return x != y
}

fn verify_f64(xs: &mut [f64], expected_nans: usize) {
    let n = xs.len()
    sort(xs)
    assert(xs.len() == n)
    assert(is_sorted(xs))
    let end = n - expected_nans
    for i in 0..end {
        assert(!is_nan64(xs[i]))
        if i > 0 { assert(xs[i - 1] <= xs[i]) }
    }
    for i in end..n {
        assert(is_nan64(xs[i]))
    }
}

fn verify_f32(xs: &mut [f32], expected_nans: usize) {
    let n = xs.len()
    sort(xs)
    assert(xs.len() == n)
    assert(is_sorted(xs))
    let end = n - expected_nans
    for i in 0..end {
        assert(!is_nan32(xs[i]))
        if i > 0 { assert(xs[i - 1] <= xs[i]) }
    }
    for i in end..n {
        assert(is_nan32(xs[i]))
    }
}

fn test_f64() {
    let sizes: [usize] = [0, 1, 2, 255, 256, 257, 265, 1000, 10000, 70000]
    let mut seed: u64 = 0x123456789ABCDEF0
    let sub_pos: f64 = 5e-324
    let sub_neg: f64 = -5e-324
    let neg_zero: f64 = -0.0
    let pos_zero: f64 = 0.0

    for sz in sizes {
        let mut xs: [f64] = []
        let mut nans: usize = 0
        for i in 0..sz {
            if i == 0 {
                xs.push(f64.nan)
                nans += 1
            } else if i == 1 {
                xs.push(f64.inf)
            } else if i == 2 {
                xs.push(-f64.inf)
            } else if i == 3 {
                xs.push(pos_zero)
            } else if i == 4 {
                xs.push(neg_zero)
            } else if i == 5 {
                xs.push(sub_pos)
            } else if i == 6 {
                xs.push(sub_neg)
            } else if i == 7 {
                xs.push(-f64.nan)
                nans += 1
            } else if i == 8 {
                xs.push(-1e308)
            } else if i == 9 {
                xs.push(1e308)
            } else if i % 53 == 0 {
                xs.push(f64.nan)
                nans += 1
            } else {
                let r = next_rand(&mut seed) as int
                xs.push((r as f64) * 1e-9)
            }
        }
        verify_f64(&mut xs, nans)
        if sz >= 10 {
            let end = sz - nans
            assert(xs[0] == -f64.inf)
            assert(xs[1] == -1e308)
            assert(xs[end - 2] == 1e308)
            assert(xs[end - 1] == f64.inf)
            // Both -0.0 and 0.0 are still there
            if end >= 256 {
                let mut found_neg_zero = false
                let mut found_pos_zero = false
                for k in 0..end {
                    if xs[k] == 0.0 {
                        if 1.0 / xs[k] < 0.0 {
                            found_neg_zero = true
                            assert(!found_pos_zero)
                        } else {
                            found_pos_zero = true
                        }
                    }
                }
                assert(found_neg_zero && found_pos_zero)
            }
        }
        // Re-sort already sorted list (with NaNs at end)
        verify_f64(&mut xs, nans)
        // Reverse entire list (NaNs at front, descending finites after)
        xs.reverse()
        verify_f64(&mut xs, nans)
    }

    // All NaNs (>= 256)
    let mut all_nan: [f64] = []
    for _i in 0..300usize { all_nan.push(f64.nan) }
    verify_f64(&mut all_nan, 300)

    // 1 finite + 299 NaNs
    let mut one_fin: [f64] = []
    for i in 0..300usize { one_fin.push(i == 150 ? -3.5 : f64.nan) }
    verify_f64(&mut one_fin, 299)
    assert(one_fin[0] == -3.5)

    // 100 finite + 200 NaNs (n >= 256, end < 256: a short list without the nans)
    let mut mostly_nan: [f64] = []
    for i in 0..300usize {
        if i % 3 == 0 {
            mostly_nan.push((100 - (i as int)) as f64)
        } else {
            mostly_nan.push(f64.nan)
        }
    }
    verify_f64(&mut mostly_nan, 200)

    // Narrow-range > 65536 floats (top byte constant -> exercises top < 7 branch)
    let mut narrow: [f64] = []
    for _i in 0..70000usize {
        let r = (next_rand(&mut seed) % 10000) as f64
        narrow.push(1.0 + r * 1e-7)
    }
    verify_f64(&mut narrow, 0)

    // Only 2 distinct finite floats > 65536 (exercises next_b < 0 / 2-bucket path)
    let mut two_f: [f64] = []
    for i in 0..70000usize {
        two_f.push(i % 2 == 0 ? 1.0 : -1.0)
    }
    verify_f64(&mut two_f, 0)
    assert(two_f[0] == -1.0 && two_f[34999] == -1.0 && two_f[35000] == 1.0)
}

fn test_f32() {
    let sizes: [usize] = [0, 1, 2, 255, 256, 257, 265, 1000, 10000, 70000]
    let mut seed: u64 = 0x0FEDCBA987654321
    let sub_pos: f32 = 1e-44f32
    let sub_neg: f32 = -1e-44f32
    let neg_zero: f32 = -0.0f32
    let pos_zero: f32 = 0.0f32

    for sz in sizes {
        let mut xs: [f32] = []
        let mut nans: usize = 0
        for i in 0..sz {
            if i == 0 {
                xs.push(f32.nan)
                nans += 1
            } else if i == 1 {
                xs.push(f32.inf)
            } else if i == 2 {
                xs.push(-f32.inf)
            } else if i == 3 {
                xs.push(pos_zero)
            } else if i == 4 {
                xs.push(neg_zero)
            } else if i == 5 {
                xs.push(sub_pos)
            } else if i == 6 {
                xs.push(sub_neg)
            } else if i == 7 {
                xs.push(-f32.nan)
                nans += 1
            } else if i == 8 {
                xs.push(-3e38f32)
            } else if i == 9 {
                xs.push(3e38f32)
            } else if i % 53 == 0 {
                xs.push(f32.nan)
                nans += 1
            } else {
                let r = next_rand(&mut seed) as i32
                xs.push((r as f32) * 1e-4f32)
            }
        }
        verify_f32(&mut xs, nans)
        if sz >= 10 {
            let end = sz - nans
            assert(xs[0] == -f32.inf)
            assert(xs[1] == -3e38f32)
            assert(xs[end - 2] == 3e38f32)
            assert(xs[end - 1] == f32.inf)
            if end >= 256 {
                let mut found_neg_zero = false
                let mut found_pos_zero = false
                for k in 0..end {
                    if xs[k] == 0.0f32 {
                        if 1.0f32 / xs[k] < 0.0f32 {
                            found_neg_zero = true
                            assert(!found_pos_zero)
                        } else {
                            found_pos_zero = true
                        }
                    }
                }
                assert(found_neg_zero && found_pos_zero)
            }
        }
        verify_f32(&mut xs, nans)
        xs.reverse()
        verify_f32(&mut xs, nans)
    }

    // Narrow-range > 65536 f32 (top byte constant)
    let mut narrow: [f32] = []
    for _i in 0..70000usize {
        let r = (next_rand(&mut seed) % 5000) as f32
        narrow.push(1.0f32 + r * 1e-5f32)
    }
    verify_f32(&mut narrow, 0)
}

fn main() {
    test_f64()
    test_f32()
    print("f64-f32-ok")
}
"#;

    let (out, c_src) = run_all_modes("floats", source);
    assert_eq!(out.trim(), "f64-f32-ok");
    assert!(c_src.contains("kr_sort_f64("));
    assert!(c_src.contains("kr_sort_f32("));
    assert!(!c_src.contains("kr_sort_i64("));
}

#[test]
fn user_sort_functions_are_never_hijacked() {
    // Case 1 & 2: Top-level non-generic and generic `sort` in user's own module.
    let top_level = r#"
fn sort(xs: &mut [int]) {
    xs.reverse()
}

fn main() {
    let mut xs: [int] = []
    for i in 0..300 { xs.push(i) }
    sort(&mut xs)
    assert(xs[0] == 299)
    assert(xs[299] == 0)
    print("top-level-ok")
}
"#;
    let (out, c_src) = run_all_modes("user_top_sort", top_level);
    assert_eq!(out.trim(), "top-level-ok");
    assert!(!c_src.contains("kr_sort_"));

    let top_level_generic = r#"
fn sort[T](xs: &mut [T]) {
    xs.reverse()
}

fn main() {
    let mut xs: [int] = []
    for i in 0..300 { xs.push(i) }
    sort(&mut xs)
    assert(xs[0] == 299)
    assert(xs[299] == 0)
    print("top-level-generic-ok")
}
"#;
    let (out, c_src) = run_all_modes("user_top_generic_sort", top_level_generic);
    assert_eq!(out.trim(), "top-level-generic-ok");
    assert!(!c_src.contains("kr_sort_"));

    // Case 3: User-owned local `collections/` module with generic `pub fn sort[T](values: &mut [T])`!
    let dir = TempDir::new("user_local_collections");
    dir.write(
        "collections/sort.kr",
        r#"
pub fn sort[T](values: &mut [T]) {
    values.reverse()
}
"#,
    );
    let main_kr = dir.write(
        "main.kr",
        r#"
import { sort } from "collections"

fn main() {
    let mut xs: [int] = []
    for i in 0..300 { xs.push(i) }
    sort(&mut xs)
    assert(xs[0] == 299)
    assert(xs[299] == 0)
    print("local-collections-ok")
}
"#,
    );
    let run = run_kraken(&dir.path, &["run", "--release", main_kr.to_str().unwrap()]);
    assert!(
        run.status.success(),
        "local collections test failed:\n{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "local-collections-ok");
    let c_src = emit_c(&dir.path, &main_kr);
    assert!(
        !c_src.contains("kr_sort_"),
        "user's local collections::sort must not trigger radix sort specialization"
    );
}

#[test]
fn texts_and_wide_numbers_need_no_radix_sort() {
    let source = r#"
import { is_sorted, sort } from "std/collections"

fn main() {
    let mut ss: [str] = []
    for i in 0..300 {
        ss.push(f"item-{((i * 73) % 300)}")
    }
    sort(&mut ss)
    assert(is_sorted(&ss))
    assert(ss[0] == "item-0")
    assert(ss[299] == "item-99")

    let mut views: [&str] = ["pear", "apple", "fig", "banana", "date", "cherry"]
    sort(&mut views)
    assert(is_sorted(&views))
    assert(views[0] == "apple" && views[5] == "pear")

    let mut big_i128: [i128] = []
    for i in 0..300 {
        big_i128.push(i == 0 ? i128.max : (i == 1 ? i128.min : ((300 - i) as i128)))
    }
    sort(&mut big_i128)
    assert(is_sorted(&big_i128) && big_i128[0] == i128.min && big_i128[299] == i128.max)

    let mut big_u128: [u128] = []
    for i in 0..300 {
        big_u128.push(i == 0 ? u128.max : ((300 - i) as u128))
    }
    sort(&mut big_u128)
    assert(is_sorted(&big_u128) && big_u128[0] == 1u128 && big_u128[299] == u128.max)

    print("no-radix-ok")
}
"#;
    let (out, c_src) = run_all_modes("no_radix", source);
    assert_eq!(out.trim(), "no-radix-ok");
    assert!(
        !c_src.contains("kr_radix_"),
        "a program that sorts no numbers of up to 64 bits gets the code of the radix sort"
    );
    assert!(c_src.contains("kr_sort_texts_str(v0->data") && c_src.contains("kr_sort_texts_view(v0->data"));
}

#[test]
fn texts_in_any_order() {
    let source = r#"
import { sort } from "std/collections"
import { Random } from "std/random"

/// A text with one letter more than the last, so that many texts begin in the same way.
fn some_text(random: &mut Random, letters: &[char], same: usize, most: int) -> str {
    let mut text = str("")
    for _ in 0..same { text.push('x') }
    for _ in 0..random.int(0, most) { text.push(letters[random.int(0, letters.len() as int - 1) as usize]) }
    return text
}

/// The same for the same texts, whatever their order.
fn sum(texts: &[str]) -> u64 {
    let mut all = 0u64
    for text in texts {
        let mut one = 1469598103934665603u64
        for byte in text.bytes() { one = (one ^ (byte as u64)).wrapping_mul(1099511628211u64) }
        all = all.wrapping_add(one.wrapping_mul(one | 1u64))
    }
    return all
}

fn check(texts: [str]) {
    let mut texts = texts
    let before = sum(&texts)
    {
        let mut views: [&str] = []
        for text in &texts { views.push(text) }
        sort(&mut views)
        for i in 1..views.len() { assert(!(views[i] < views[i - 1])) }
    }
    sort(&mut texts)
    for i in 1..texts.len() { assert(!(texts[i] < texts[i - 1])) }
    assert(sum(&texts) == before)
    sort(&mut texts)
    assert(sum(&texts) == before)
    texts.reverse()
    sort(&mut texts)
    for i in 1..texts.len() { assert(!(texts[i] < texts[i - 1])) }
    assert(sum(&texts) == before)
}

fn main() {
    let mut random = Random.with_seed(7)
    let kinds: [[char]] = [['a'], ['a', '\0'], ['a', 'b', 'c'], ['a', 'é', 'z', '🦀', '\u{7f}']]
    for size in [0, 1, 2, 3, 7, 20, 31, 32, 33, 34, 63, 64, 65, 200, 1000, 5000] {
        for letters in &kinds {
            for same in [0usize, 5, 8, 39, 70] {
                for most in [1, 9, 40] {
                    if size > 200 && same == 5 { continue }
                    let mut texts: [str] = []
                    for _ in 0..size { texts.push(some_text(&mut random, letters, same, most)) }
                    check(texts)
                }
            }
        }
    }
    // Few different ones, and a list that is in order except for its end.
    let mut few: [str] = []
    for i in 0..3000 { few.push(f"/users/somebody/projects/{i * 7919 % 12}") }
    check(few)
    let mut tail: [str] = []
    for i in 0..3000 { tail.push(f"name-{(i < 2990 ? i : i * 7919 % 3000) + 10000}") }
    check(tail)
    print("texts-ok")
}
"#;
    let (out, c_src) = run_all_modes("texts", source);
    assert_eq!(out.trim(), "texts-ok");
    assert!(!c_src.contains("kr_radix_"));
}

#[test]
fn emits_only_instantiated_primitive_radix_helper() {
    let dir = TempDir::new("only_i64");
    let main_kr = dir.write(
        "main.kr",
        r#"
import { sort } from "std/collections"

fn main() {
    let mut xs: [int] = [3, 1, 2]
    sort(&mut xs)
    print(xs[0], xs[1], xs[2])
}
"#,
    );
    let c_src = emit_c(&dir.path, &main_kr);
    assert!(c_src.contains("kr_sort_i64("));
    for absent in [
        "kr_sort_i8(",
        "kr_sort_u8(",
        "kr_sort_i16(",
        "kr_sort_u16(",
        "kr_sort_i32(",
        "kr_sort_u32(",
        "kr_sort_u64(",
        "kr_sort_isize(",
        "kr_sort_usize(",
        "kr_sort_f32(",
        "kr_sort_f64(",
    ] {
        assert!(!c_src.contains(absent), "unexpected unused helper {absent} emitted");
    }
}

#[test]
fn radix_sort_skewed_multilevel_msd_and_large_shorts() {
    let source = r#"
import { is_sorted, sort } from "std/collections"

fn next_rand(seed: &mut u64) -> u64 {
    let mut x = *seed
    x ^= x << 13
    x ^= x >> 7
    x ^= x << 17
    *seed = x
    return x
}

fn check_i64(xs: &mut [int], sum_before: i128, xor_before: u64) {
    let n = xs.len()
    sort(xs)
    assert(xs.len() == n)
    assert(is_sorted(xs))
    let mut sum_after: i128 = 0
    let mut xor_after: u64 = 0
    for x in xs {
        sum_after += (*x) as i128
        xor_after ^= (*x) as u64
    }
    assert(sum_after == sum_before)
    assert(xor_after == xor_before)
}

fn check_u64(xs: &mut [u64], sum_before: u128, xor_before: u64) {
    let n = xs.len()
    sort(xs)
    assert(xs.len() == n)
    assert(is_sorted(xs))
    let mut sum_after: u128 = 0
    let mut xor_after: u64 = 0
    for x in xs {
        sum_after += (*x) as u128
        xor_after ^= *x
    }
    assert(sum_after == sum_before)
    assert(xor_after == xor_before)
}

fn is_nan64(x: f64) -> bool {
    let y = x
    return x != y
}

fn is_nan32(x: f32) -> bool {
    let y = x
    return x != y
}

fn main() {
    let mut seed: u64 = 0xCAFEBABE12345678

    // 1. 100k i64 where 90% share the exact top 4 bytes (triggers multi-level in-place MSD recursion!)
    let mut shared_hi: [int] = []
    let mut s1: i128 = 0
    let mut x1: u64 = 0
    for i in 0..100000usize {
        let r = next_rand(&mut seed)
        let v: int = if i % 10 == 0 {
            r as int
        } else {
            ((0x12345678u64 << 32) | (r & 0xFFFFFFFFu64)) as int
        }
        shared_hi.push(v)
        s1 += v as i128
        x1 ^= v as u64
    }
    check_i64(&mut shared_hi, s1, x1)

    // 2. 100k i64 where 90% equal a single constant + 10% full-range random (dominant-value 3-way path)
    let mut heavy_eq: [int] = []
    let mut s2: i128 = 0
    let mut x2: u64 = 0
    for i in 0..100000usize {
        let v: int = i % 10 == 0 ? (next_rand(&mut seed) as int) : 42424242
        heavy_eq.push(v)
        s2 += v as i128
        x2 ^= v as u64
    }
    check_i64(&mut heavy_eq, s2, x2)

    // 3. 100k u64 where 90% share top 5 bytes + 10% random (raw-core multi-level MSD recursion)
    let mut shared_u64: [u64] = []
    let mut su: u128 = 0
    let mut xu: u64 = 0
    for i in 0..100000usize {
        let r = next_rand(&mut seed)
        let v: u64 = if i % 10 == 0 {
            r
        } else {
            (0xAABBCCDDEEu64 << 24) | (r & 0xFFFFFFu64)
        }
        shared_u64.push(v)
        su += v as u128
        xu ^= v
    }
    check_u64(&mut shared_u64, su, xu)

    // 4. 100k i32 where 90% share top 2 bytes + 10% random
    let mut shared_i32: [i32] = []
    let mut s32: i128 = 0
    let mut x32: u64 = 0
    for i in 0..100000usize {
        let r = next_rand(&mut seed)
        let v: i32 = if i % 10 == 0 {
            r as i32
        } else {
            (0x12340000u32 | ((r as u32) & 0xFFFFu32)) as i32
        }
        shared_i32.push(v)
        s32 += v as i128
        x32 ^= v as u64
    }
    sort(&mut shared_i32)
    assert(is_sorted(&shared_i32))
    let mut s32_a: i128 = 0
    let mut x32_a: u64 = 0
    for v in &shared_i32 { s32_a += v as i128; x32_a ^= v as u64 }
    assert(s32_a == s32 && x32_a == x32)

    // 5. 100k i16 and u16 (> 65536 -> exercises single-pass 16-bit counting sort!)
    let mut big_i16: [i16] = []
    let mut s16: i128 = 0
    let mut x16: u64 = 0
    for i in 0..100000usize {
        let v: i16 = i == 0 ? i16.max : (i == 1 ? i16.min : (i == 2 ? -1i16 : (i == 3 ? 0i16 : (next_rand(&mut seed) as i16))))
        big_i16.push(v)
        s16 += v as i128
        x16 ^= v as u64
    }
    sort(&mut big_i16)
    assert(is_sorted(&big_i16) && big_i16[0] == i16.min && big_i16[99999] == i16.max)
    let mut s16_a: i128 = 0
    let mut x16_a: u64 = 0
    for v in &big_i16 { s16_a += v as i128; x16_a ^= v as u64 }
    assert(s16_a == s16 && x16_a == x16)

    let mut big_u16: [u16] = []
    let mut su16: u128 = 0
    let mut xu16: u64 = 0
    for i in 0..100000usize {
        let v: u16 = i == 0 ? u16.max : (i == 1 ? u16.min : (next_rand(&mut seed) as u16))
        big_u16.push(v)
        su16 += v as u128
        xu16 ^= v as u64
    }
    sort(&mut big_u16)
    assert(is_sorted(&big_u16) && big_u16[0] == u16.min && big_u16[99999] == u16.max)
    let mut su16_a: u128 = 0
    let mut xu16_a: u64 = 0
    for v in &big_u16 { su16_a += v as u128; xu16_a ^= v as u64 }
    assert(su16_a == su16 && xu16_a == xu16)

    // 6. 100k skewed f64 (90% clustered in [1.0, 1.0001] + 9% wide-range + 1% NaNs)
    let mut sk_f64: [f64] = []
    let mut nans64: usize = 0
    for i in 0..100000usize {
        if i % 100 == 0 {
            sk_f64.push(f64.nan)
            nans64 += 1
        } else if i % 10 == 0 {
            sk_f64.push((next_rand(&mut seed) as int as f64) * 1e-9)
        } else {
            let frac = ((next_rand(&mut seed) & 0xFFFFu64) as f64) * 1e-9
            sk_f64.push(1.0 + frac)
        }
    }
    sort(&mut sk_f64)
    assert(is_sorted(&sk_f64))
    let end64 = 100000usize - nans64
    for i in 0..end64 {
        assert(!is_nan64(sk_f64[i]))
        if i > 0 { assert(sk_f64[i - 1] <= sk_f64[i]) }
    }
    for i in end64..100000usize { assert(is_nan64(sk_f64[i])) }

    // 7. 100k skewed f32 (90% equal + 9% random + 1% NaNs)
    let mut sk_f32: [f32] = []
    let mut nans32: usize = 0
    for i in 0..100000usize {
        if i % 100 == 0 {
            sk_f32.push(f32.nan)
            nans32 += 1
        } else if i % 10 == 0 {
            sk_f32.push((next_rand(&mut seed) as i32 as f32) * 1e-4f32)
        } else {
            sk_f32.push(3.25f32)
        }
    }
    sort(&mut sk_f32)
    assert(is_sorted(&sk_f32))
    let end32 = 100000usize - nans32
    for i in 0..end32 {
        assert(!is_nan32(sk_f32[i]))
        if i > 0 { assert(sk_f32[i - 1] <= sk_f32[i]) }
    }
    for i in end32..100000usize { assert(is_nan32(sk_f32[i])) }

    print("skewed-multilevel-ok")
}
"#;
    let (out, _c_src) = run_all_modes("skewed_multilevel", source);
    assert_eq!(out.trim(), "skewed-multilevel-ok");
}

#[test]
fn radix_sort_scratch_memory_strictly_bounded_at_512kb() {
    let source = r#"
import { is_sorted, sort } from "std/collections"

fn next_rand(seed: &mut u64) -> u64 {
    let mut x = *seed
    x ^= x << 13
    x ^= x >> 7
    x ^= x << 17
    *seed = x
    return x
}

fn main() {
    let mut seed: u64 = 0xDEADBEEF01234567
    let mut a64: [int] = []
    let mut u64s: [u64] = []
    let mut a32: [i32] = []
    let mut a16: [i16] = []
    let mut f64s: [f64] = []
    let mut f32s: [f32] = []
    for i in 0..200000usize {
        let r = next_rand(&mut seed)
        a64.push(r as int)
        u64s.push(r)
        a32.push(r as i32)
        a16.push(r as i16)
        f64s.push(i % 100 == 0 ? f64.nan : ((r as int as f64) * 1e-9))
        f32s.push(i % 100 == 0 ? f32.nan : ((r as i32 as f32) * 1e-4f32))
    }
    sort(&mut a64)
    sort(&mut u64s)
    sort(&mut a32)
    sort(&mut a16)
    sort(&mut f64s)
    sort(&mut f32s)
    assert(is_sorted(&a64) && is_sorted(&u64s) && is_sorted(&a32) && is_sorted(&a16))
    assert(is_sorted(&f64s) && is_sorted(&f32s))
    print("bounded-512kb-ok")
}
"#;
    let dir = TempDir::new("bounded_512kb");
    let file = dir.write("main.kr", source);
    let c_src = emit_c(&dir.path, &file);

    // Instrument allocations exclusively inside the emitted sort of numbers
    // to prove peak scratch <= 512 KB and zero net scratch leaks across 200k-element sorts.
    let marker = "__attribute__((__may_alias__)) kr_key";
    let start_idx = c_src
        .find(marker)
        .and_then(|at| c_src[..at].rfind("typedef "))
        .expect("the sort of numbers in the emitted C");
    let end_marker = "\nint main(";
    let end_idx = c_src[start_idx..]
        .find(end_marker)
        .map(|o| start_idx + o)
        .unwrap_or(c_src.len());

    let tracker = r#"
static size_t kr_test_radix_live = 0u;
static size_t kr_test_radix_peak = 0u;
static void* kr_test_radix_malloc(size_t sz) {
    if (sz > 524288u) {
        fprintf(stderr, "radix scratch allocation exceeded 512 KB: %zu\n", sz);
        abort();
    }
    kr_test_radix_live += sz;
    if (kr_test_radix_live > kr_test_radix_peak) kr_test_radix_peak = kr_test_radix_live;
    if (kr_test_radix_peak > 524288u) {
        fprintf(stderr, "radix peak scratch exceeded 512 KB: %zu\n", kr_test_radix_peak);
        abort();
    }
    return kr_xmalloc(sz);
}
static void kr_test_radix_free(void* p, size_t sz) {
    if (sz > kr_test_radix_live) {
        fprintf(stderr, "radix free underflow: %zu > %zu\n", sz, kr_test_radix_live);
        abort();
    }
    kr_test_radix_live -= sz;
    kr_free(p, sz);
}
"#;

    let radix_section = c_src[start_idx..end_idx]
        .replace("kr_xmalloc(", "kr_test_radix_malloc(")
        .replace("kr_free(", "kr_test_radix_free(");
    let main_section = c_src[end_idx..].replace(
        "return 0;",
        "if (kr_test_radix_live != 0u || kr_test_radix_peak == 0u || kr_test_radix_peak > 524288u) { fprintf(stderr, \"bad radix scratch stats live=%zu peak=%zu\\n\", kr_test_radix_live, kr_test_radix_peak); abort(); }\n    return 0;",
    );
    let instrumented = format!("{}{tracker}{radix_section}{main_section}", &c_src[..start_idx]);

    let chk_out = compile_and_run_c(
        &dir.path,
        "bounded_chk",
        &instrumented,
        &["-O3", "-DKR_CHECK_ALLOC_SIZE"],
    );
    assert_eq!(chk_out.trim(), "bounded-512kb-ok");

    let san_out = compile_and_run_c(
        &dir.path,
        "bounded_san",
        &instrumented,
        &[
            "-O1",
            "-g",
            "-fsanitize=address,undefined",
            "-fno-sanitize-recover=undefined",
        ],
    );
    assert_eq!(san_out.trim(), "bounded-512kb-ok");
}

#[test]
fn texts_in_all_three_ways() {
    let dir = TempDir::new("texts_check");
    dir.write("sort_texts.h", include_str!("../src/c_code/sort_texts.h"));
    // For the address checker, short texts are read in another way than in a program.
    let checked = ["-O1", "-g", "-fsanitize=address,undefined", "-fno-sanitize-recover=undefined", "-DKR_SANITIZER_ACTIVE"];
    for (label, flags) in [("checked", &checked[..]), ("fast", &["-O3"])] {
        assert_eq!(compile_and_run_c(&dir.path, label, include_str!("sorting/check.c"), flags), "right\n", "{label}");
    }
}

/// Every length up to 300 and some up to 102,000 for each type, against `qsort`, in the C code that a program really gets.
#[test]
fn numbers_of_every_type_in_short_and_long_lists() {
    let types = ["i8", "u8", "i16", "u16", "i32", "u32", "i64", "u64", "f32", "f64", "i128", "u128", "isize", "usize"];
    let mut source = "import { sort } from \"std/collections\"\n\nfn main() {\n    let mut chars = ['b', 'a']\n    sort(&mut chars)\n".to_string();
    for (at, ty) in types.iter().enumerate() {
        let value = if ty.starts_with('f') { "1.5" } else { "1" };
        source += &format!("    let mut v{at}: [{ty}] = [{value}, 0{}]\n    sort(&mut v{at})\n", &value[1..]);
    }
    source += "}\n";
    let dir = TempDir::new("numbers_of_every_type");
    let file = dir.write("main.kr", &source);
    let program = emit_c(&dir.path, &file);
    assert_eq!(program.matches("\nint main(").count(), 1);
    let checked = program.replace("\nint main(", "\nint main_of_the_program(") + include_str!("sorting/numbers.c");
    let runs = [("fast", vec!["-O3"]), ("checked", vec!["-O1", "-g", "-fsanitize=address,undefined", "-fno-sanitize-recover=undefined"])];
    for (label, mut flags) in runs {
        flags.extend(["-lpthread", "-Wno-unused-function"]);
        assert_eq!(compile_and_run_c(&dir.path, label, &checked, &flags), "right\n");
    }
}

#[test]
fn sort_by_loses_nothing_if_its_closure_crashes_or_answers_nonsense() {
    let dir = TempDir::new("sort_by_crash");
    let file = dir.write("main.kr", include_str!("sorting/crash.kr"));
    for mode in ["--release", "--debug"] {
        let out = run_kraken(&dir.path, &["run", mode, file.to_str().unwrap()]);
        assert_eq!(String::from_utf8_lossy(&out.stdout), "crashes: 1000\n", "{mode}");
        // After a panic, also one that was caught, a program ends with 1.
        assert_eq!(out.status.code(), Some(1), "{mode}");
    }
}
