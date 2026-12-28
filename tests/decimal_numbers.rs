//! Decimal numbers: the results are the same on every kind of processor, in every build, and as in Rust. All
//! the numbers that are expected here come from the same program in Rust.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

/// A folder for one test, which is removed at the end.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Folder {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let path = env::temp_dir().join(format!("kraken_decimal_{}_{count}", std::process::id()));
        fs::create_dir_all(&path).expect("creates the folder");
        Folder(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn kraken(folder: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_kraken")).args(args).current_dir(folder).output().expect("starts")
}

fn printed(what: &str, output: Output) -> String {
    let err = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success() && err.is_empty(), "{what}: {}\n{err}", output.status);
    String::from_utf8(output.stdout).expect("is UTF-8")
}

/// Runs a program as a release and a debug build, and its C code with the usual flags of clang.
fn check(program: &str, expected: &str) {
    let folder = Folder::new();
    fs::write(folder.0.join("main.kr"), program).expect("writes the program");
    for build in ["--release", "--debug"] {
        assert_eq!(printed(build, kraken(&folder.0, &["run", build, "main.kr"])), expected, "{build}");
    }
    let c = printed("emit-c", kraken(&folder.0, &["emit-c", "main.kr"]));
    fs::write(folder.0.join("main.c"), &c).expect("writes the C code");
    let mut clang = Command::new("clang");
    clang.args(["-O2", "-fwrapv", "main.c", "-lm", "-o", "main"]).current_dir(&folder.0);
    printed("clang", clang.output().expect("starts clang"));
    let main = Command::new(folder.0.join("main")).output().expect("starts the program");
    assert_eq!(printed("the C code", main), expected, "the C code");
}

/// By default, clang makes one step out of `a * b + c` on ARM and rounds only once.
#[test]
fn a_product_and_a_sum_are_two_steps() {
    check(
        r#"
import "std/math"

struct Ball { place: float, speed: float }

fn main() {
    let mut x = 0.1234567
    let mut small = 0.1234567f32
    let mut ball = Ball(place: 0.1, speed: 3.7)
    let mut between = 0.3
    let mut numbers = [0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9]
    for i in 0..200000 {
        x = x * 1.0000317 + 0.0001
        small = small * 1.000031 - 0.0001
        ball.place += ball.speed * 0.01
        ball.speed -= ball.place * 0.01
        between = math.lerp(between, 0.7, 0.001 * (i % 7) as float)
    }
    for _ in 0..50 {
        for i in 0..numbers.len() { numbers[i] = numbers[i] * 1.1 + 0.1 }
    }
    let mut dot = 0.0
    for n in &numbers { dot += n * n }
    print(x, small)
    print(ball.place, ball.speed)
    print(between, dot, numbers[4])
}
"#,
        "1854.6345175402862 -1524.3127
3.392683319684479 -1.4980736926539902
0.6999999999999907 284165.21425754443 175.0862793195436
",
    );
}

/// C leaves some of these open, such as which one of -0.0 and 0.0 is smaller, or a number that doesn't fit.
#[test]
fn numbers_at_the_edge() {
    check(
        r#"
fn small(a: float, b: float) -> str {
    let c = a as f32
    let d = b as f32
    return f"{a.min(b)} {a.max(b)} {c.min(d)} {c.max(d)}"
}

fn whole(x: float) -> str {
    return f"{x as i8} {x as u8} {x as i32} {x as u32} {x as i64} {x as u64} {x as i128}"
}

fn main() {
    let numbers = [0.0, -0.0, 1.5, -1.5, f64.nan, f64.inf, -f64.inf]
    for a in &numbers {
        let mut line = [f"{a}"]
        for b in &numbers { line.push(small(a, b)) }
        print(line.join(", "))
    }
    // Ten pairs in a list, so that the compiler can do some of them at the same time.
    let first = [0.0, -0.0, 0.0, -0.0, 1.0, 2.0, 0.0, -0.0, f64.nan, 3.0]
    let second = [-0.0, 0.0, 0.0, -0.0, 2.0, 1.0, -0.0, 0.0, 4.0, f64.nan]
    let mut least = [1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0]
    let mut most = [1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0]
    for i in 0..first.len() { least[i] = first[i].min(second[i]) }
    for i in 0..first.len() { most[i] = first[i].max(second[i]) }
    print(least, most)
    for x in &[2.9, -2.9, 255.5, -129.0, 2147483648.0, -9223372036854775809.0, 1e40, -1e40, f64.nan, f64.inf] {
        print(whole(x))
    }
}
"#,
        "0, 0 0 0 0, -0 0 -0 0, 0 1.5 0 1.5, -1.5 0 -1.5 0, 0 0 0 0, 0 inf 0 inf, -inf 0 -inf 0
-0, -0 0 -0 0, -0 -0 -0 -0, -0 1.5 -0 1.5, -1.5 -0 -1.5 -0, -0 -0 -0 -0, -0 inf -0 inf, -inf -0 -inf -0
1.5, 0 1.5 0 1.5, -0 1.5 -0 1.5, 1.5 1.5 1.5 1.5, -1.5 1.5 -1.5 1.5, 1.5 1.5 1.5 1.5, 1.5 inf 1.5 inf, -inf 1.5 -inf 1.5
-1.5, -1.5 0 -1.5 0, -1.5 -0 -1.5 -0, -1.5 1.5 -1.5 1.5, -1.5 -1.5 -1.5 -1.5, -1.5 -1.5 -1.5 -1.5, -1.5 inf -1.5 inf, -inf -1.5 -inf -1.5
nan, 0 0 0 0, -0 -0 -0 -0, 1.5 1.5 1.5 1.5, -1.5 -1.5 -1.5 -1.5, nan nan nan nan, inf inf inf inf, -inf -inf -inf -inf
inf, 0 inf 0 inf, -0 inf -0 inf, 1.5 inf 1.5 inf, -1.5 inf -1.5 inf, inf inf inf inf, inf inf inf inf, -inf inf -inf inf
-inf, -inf 0 -inf 0, -inf -0 -inf -0, -inf 1.5 -inf 1.5, -inf -1.5 -inf -1.5, -inf -inf -inf -inf, -inf inf -inf inf, -inf -inf -inf -inf
[-0, -0, 0, -0, 1, 1, -0, -0, 4, 3] [0, 0, 0, -0, 2, 2, 0, 0, 4, 3]
2 2 2 2 2 2 2
-2 0 -2 0 -2 0 -2
127 255 255 255 255 255 255
-128 0 -129 0 -129 0 -129
127 255 2147483647 2147483648 2147483648 2147483648 2147483648
-128 0 -2147483648 0 -9223372036854775808 0 -9223372036854775808
127 255 2147483647 4294967295 9223372036854775807 18446744073709551615 170141183460469231731687303715884105727
-128 0 -2147483648 0 -9223372036854775808 0 -170141183460469231731687303715884105728
0 0 0 0 0 0 0
127 255 2147483647 4294967295 9223372036854775807 18446744073709551615 170141183460469231731687303715884105727
",
    );
}

/// The same if the compiler of C knows the numbers while it builds: all of them, or only some. clang 18 for ARM
/// calculates `min` and `max` itself then, and takes any zero.
#[test]
fn zeros_that_are_known_before_the_program_runs() {
    check(
        r#"
import "std/os"

fn least(a: float) -> str { return f"{a.min(0.0).min(-0.0)} {a.min(-0.0).min(0.0)} {a.min(-0.0)} {(-0.0).min(a)}" }

fn most(a: float) -> str { return f"{a.max(0.0).max(-0.0)} {a.max(-0.0).max(0.0)} {a.max(-0.0)} {(-0.0).max(a)}" }

fn least32(a: f32) -> str { return f"{a.min(0.0).min(-0.0)} {a.min(-0.0).min(0.0)} {a.min(-0.0)} {(-0.0f32).min(a)}" }

fn most32(a: f32) -> str { return f"{a.max(0.0).max(-0.0)} {a.max(-0.0).max(0.0)} {a.max(-0.0)} {(-0.0f32).max(a)}" }

fn main() {
    let zero = 0.0
    let minus = -zero
    let nan = zero / zero
    print(zero.min(minus), minus.min(zero), minus.min(minus), zero.min(zero), nan.min(minus), minus.min(nan))
    print(zero.max(minus), minus.max(zero), minus.max(minus), zero.max(zero), nan.max(minus), minus.max(nan))
    let zero32 = 0.0f32
    let minus32 = -zero32
    print(zero32.min(minus32), minus32.min(zero32), minus32.min(minus32), zero32.min(zero32))
    print(zero32.max(minus32), minus32.max(zero32), minus32.max(minus32), zero32.max(zero32))
    // Nobody can know this number before the program runs.
    let one = os.args().len() as float
    for a in [one - one, -(one - one), one, -one] {
        print(least(a), most(a))
        print(least32(a as f32), most32(a as f32))
    }
    // Lists that are known completely, short and long enough for several steps at once.
    let short = [0.0, -0.0]
    let long = [-0.0, 0.0, -0.0, -0.0, 0.0, -0.0, -0.0, 0.0, 0.0, -0.0, 0.0, -0.0, 0.0, 0.0, -0.0, -0.0]
    let mut ends = [short[1], short[0], long[1], long[0]]
    for x in short {
        ends[0] = ends[0].max(x)
        ends[1] = ends[1].min(x)
    }
    for x in long {
        ends[2] = ends[2].min(x)
        ends[3] = ends[3].max(x)
    }
    print(ends)
}
"#,
        "-0 -0 -0 0 -0 -0
0 0 -0 0 -0 -0
-0 -0 -0 0
0 0 -0 0
-0 -0 -0 -0 0 0 0 0
-0 -0 -0 -0 0 0 0 0
-0 -0 -0 -0 0 0 -0 -0
-0 -0 -0 -0 0 0 -0 -0
-0 -0 -0 -0 1 1 1 1
-0 -0 -0 -0 1 1 1 1
-1 -1 -1 -1 0 0 -0 -0
-1 -1 -1 -1 0 0 -0 -0
[0, -0, -0, 0]
",
    );
}

/// An `f32` in the source is the nearest one to what is written, and a constant is the same number as in a
/// function that runs.
#[test]
fn numbers_become_f32_in_one_step() {
    check(
        r#"
const BIG: i64 = 1152921573326323713
const NEGATIVE: i64 = -1152921573326323713
const FROM_BIG: f32 = BIG as f32
const FROM_NEGATIVE: f32 = NEGATIVE as f32
const LONG: f32 = 1.00000017881393432617187499
const LONG_AS: f32 = -1.00000017881393432617187499 as f32

fn same[T](x: T) -> T { return x }

fn main() {
    print(FROM_BIG, FROM_NEGATIVE, same(BIG) as f32, same(NEGATIVE) as f32)
    let long: f32 = 1.00000017881393432617187499
    let above: f32 = 1.00000017881393432617187501
    print(LONG, long, 1.00000017881393432617187499f32, -1.00000017881393432617187499f32, above)
    print(LONG_AS, 1.00000017881393432617187499 as f32, 1.00000017881393432617187499 as float as f32)
    print(1152921573326323713.0f32, 0.1f32 as float, 16777217.0f32, 3.4028235677973366e38f32)
}
"#,
        "1.1529216e+18 -1.1529216e+18 1.1529216e+18 -1.1529216e+18
1.0000001 1.0000001 1.0000001 -1.0000001 1.0000002
-1.0000001 1.0000001 1.0000002
1.1529216e+18 0.10000000149011612 16777216 3.4028235e+38
",
    );
}
