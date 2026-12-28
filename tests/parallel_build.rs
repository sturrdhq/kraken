mod common;

use common::limit::InTime;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn kraken_bin() -> &'static str {
    env!("CARGO_BIN_EXE_kraken")
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!(
            "kraken_par_test_{label}_{}_{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("tmp")).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    /// For `TMPDIR` and `XDG_CACHE_HOME`, so tests never read, mutate, or remove the usual cache of this user.
    fn tmp_dir(&self) -> PathBuf {
        self.0.join("tmp")
    }

    /// Read-only copy of any pre-existing `sqlite3-*.o` and `libawslc-*.a` from the ambient cache into this
    /// test's private cache so integration tests don't spend minutes recompiling the 9.8 MB amalgamation of
    /// SQLite from scratch while still keeping the global cache completely untouched.
    fn seed_libraries(&self) {
        let src_dir = usual_cache();
        let Ok(entries) = fs::read_dir(&src_dir) else {
            return;
        };
        let dst_dir = self.tmp_dir().join("kraken");
        if fs::create_dir_all(&dst_dir).is_err() {
            return;
        }
        for entry in entries.flatten() {
            let name = entry.file_name();
            let s = name.to_string_lossy();
            if (s.starts_with("sqlite3-") && s.ends_with(".o")) || (s.starts_with("libawslc-") && s.ends_with(".a")) {
                let _ = fs::copy(entry.path(), dst_dir.join(&name));
            }
        }
    }
}

/// Where `src/cache.rs` puts the cache when nothing is set for a test.
fn usual_cache() -> PathBuf {
    let own = env::var_os("XDG_CACHE_HOME").map(PathBuf::from).filter(|path| path.is_absolute());
    own.or_else(|| Some(PathBuf::from(env::var_os("HOME")?).join(".cache"))).unwrap_or_default().join("kraken")
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn build_with_args(tmp_dir: &Path, kr_path: &Path, out_bin: &Path, extra_args: &[&str]) {
    let out = Command::new(kraken_bin())
        .env("TMPDIR", tmp_dir)
        .env("XDG_CACHE_HOME", tmp_dir)
        .arg("build")
        .args(extra_args)
        .arg(kr_path)
        .arg("-o")
        .arg(out_bin)
        .output()
        .expect("invoke kraken build");
    assert!(
        out.status.success(),
        "kraken build {:?} failed:\nstdout:\n{}\nstderr:\n{}",
        extra_args,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn run_bin(bin: &Path, args: &[&str]) -> String {
    let out = Command::new(bin)
        .args(args)
        .output()
        .expect("run compiled binary");
    assert!(
        out.status.success(),
        "binary {} failed ({:?}):\nstdout:\n{}\nstderr:\n{}",
        bin.display(),
        out.status,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).expect("utf-8 stdout")
}

/// Generates a rich >= 130-function Kraken program exercising structs, `auto fn close`,
/// custom `equals`, recursive structs & enums, generics, top-level scalar/str/array `const`,
/// function values across shards, maps, lists, fixed arrays, and `std/collections`.
fn generate_full_feature_sharded_program(n_helpers: usize, tweak_fn_index: usize, tweak_delta: i64) -> String {
    let mut s = String::new();
    s.push_str(
        r#"import "std/collections"

const MAGIC: int = 13
const LABEL: &str = "kraken-par"
const TABLE: [int; 6] = [2, 3, 5, 7, 11, 13]

struct Resource {
    id: int
    name: str

    auto fn close(self) {
        print("closed", self.id, &self.name)
    }
}

struct CaseInsensitiveKey {
    id: int
    label: str

    fn equals(&self, other: &CaseInsensitiveKey) -> bool {
        return self.id == other.id
    }
}

struct Node {
    val: int
    next: Node?
}

enum Expr {
    Num(int)
    Add(Expr, Expr)
    Mul(Expr, Expr)
}

struct Boxed[T] {
    value: T

    fn get(&self) -> &T {
        return &self.value
    }
}

fn wrap_val[T](v: T) -> Boxed[T] {
    return Boxed(value: v)
}

fn eval_expr(e: &Expr) -> int {
    when e {
        Expr.Num(n) { return n }
        Expr.Add(a, b) { return eval_expr(a) + eval_expr(b) }
        Expr.Mul(a, b) { return eval_expr(a) * eval_expr(b) }
    }
}

fn sum_list_nodes(n: &Node) -> int {
    let next = n.next else { return n.val }
    return n.val + sum_list_nodes(next)
}

fn apply_fn(f: fn(int) -> int, x: int) -> int {
    return f(x)
}

fn table_ref() -> &[int; 6] {
    return &TABLE
}

fn magic_ref() -> &int {
    return &MAGIC
}
"#,
    );

    for i in 0..n_helpers {
        let extra = if i == tweak_fn_index { tweak_delta } else { 0 };
        let prev_call = if i > 0 && i % 5 == 0 {
            format!("step_{}(acc)", i - 1)
        } else {
            "acc".to_string()
        };
        s.push_str(&format!(
            "fn step_{i}(x: int) -> int {{\n\
             \x20   let tbl = table_ref()\n\
             \x20   let idx: usize = ((x + {i}) as usize) % 6usize\n\
             \x20   let base = tbl[idx] + *magic_ref() + {extra}\n\
             \x20   let mut acc = (x * 3 + base + {i}) % 10007\n\
             \x20   if acc % 2 == 0 {{ acc = (acc + {prev_call}) % 10007 }}\n\
             \x20   return acc\n\
             }}\n\n"
        ));
    }

    s.push_str(&format!(
        r#"fn main() {{
    // 1. Exercise functions distributed across all shards + function values across shards
    let mut total = 0
    let f_first: fn(int) -> int = step_0
    let f_last: fn(int) -> int = step_{last}
    total += apply_fn(f_first, 5)
    total += apply_fn(f_last, 9)
"#,
        last = n_helpers - 1
    ));

    for i in 0..n_helpers {
        s.push_str(&format!("    total = (total + step_{i}(total % 31)) % 1000003\n"));
    }

    s.push_str(
        r#"    print("total:", total, LABEL)

    // 2. Recursive struct + recursive enum drop, copy, and equality
    let n3 = Node(val: 30, next: none)
    let n2 = Node(val: 20, next: n3)
    let n1 = Node(val: 10, next: n2)
    let n1_copy = n1.copy()
    print("nodes:", sum_list_nodes(&n1), n1 == n1_copy)

    let expr = Expr.Add(Expr.Mul(Expr.Num(6), Expr.Num(7)), Expr.Num(3))
    let expr_copy = expr.copy()
    print("expr:", eval_expr(&expr), expr == expr_copy)

    // 3. Generics + custom equals
    let b_int = wrap_val(42)
    let b_str = wrap_val(str("generic"))
    print("generic:", *b_int.get(), b_str.get())

    let k1 = CaseInsensitiveKey(id: 7, label: str("alpha"))
    let k2 = CaseInsensitiveKey(id: 7, label: str("beta"))
    let k3 = CaseInsensitiveKey(id: 8, label: str("alpha"))
    print("equals:", k1 == k2, k1 == k3)

    // 4. Native maps, lists, string formatting, and std/collections
    let mut m: [str: int] = [:]
    m[str("one")] = 1
    m[str("two")] = 2
    let mut im: [int: int] = [:]
    im[10] = 100
    im[20] = 200
    print("maps:", m["one"] + m["two"], im[10] + im[20])

    let mut bt: collections.BTreeMap[int, str] = collections.BTreeMap.new()
    bt.insert(3, str("three"))
    bt.insert(1, str("one"))
    bt.insert(2, str("two"))
    let v2 = bt.get(&2) else { print("missing"); return }
    let mut nums = [5, 2, 9, 1, 7]
    collections.sort(&mut nums)
    let mut dq: collections.Deque[int] = collections.Deque.new()
    dq.push_back(11)
    dq.push_front(22)
    print("collections:", bt.len(), v2, nums, dq.pop_front())

    // 5. auto fn close runs deterministically at scope exit
    {
        let _r = Resource(id: 99, name: str("handle"))
        print("inside-scope")
    }
}
"#,
    );
    s
}

#[test]
fn sharded_build_all_features_debug_and_release_match() {
    let dir = TempDir::new("all_features");
    let kr_path = dir.path().join("app.kr");
    let src = generate_full_feature_sharded_program(130, 0, 0);
    fs::write(&kr_path, &src).expect("write app.kr");

    let dbg_bin = dir.path().join("app_dbg");
    let rel_bin = dir.path().join("app_rel");
    build_with_args(&dir.tmp_dir(), &kr_path, &dbg_bin, &["--debug"]);
    build_with_args(&dir.tmp_dir(), &kr_path, &rel_bin, &["--release"]);

    let dbg_out = run_bin(&dbg_bin, &[]);
    let rel_out = run_bin(&rel_bin, &[]);
    assert_eq!(dbg_out, rel_out, "debug and release outputs diverged");
    assert!(dbg_out.contains("kraken-par"), "stdout:\n{dbg_out}");
    assert!(dbg_out.contains("nodes: 60 true"), "stdout:\n{dbg_out}");
    assert!(dbg_out.contains("expr: 45 true"), "stdout:\n{dbg_out}");
    assert!(dbg_out.contains("generic: 42 generic"), "stdout:\n{dbg_out}");
    assert!(dbg_out.contains("equals: true false"), "stdout:\n{dbg_out}");
    assert!(dbg_out.contains("maps: 3 300"), "stdout:\n{dbg_out}");
    assert!(
        dbg_out.contains("collections: 3 two [1, 2, 5, 7, 9] 22"),
        "stdout:\n{dbg_out}"
    );
    assert!(
        dbg_out.contains("inside-scope\nclosed 99 handle\n"),
        "stdout:\n{dbg_out}"
    );

    // `kraken emit-c` must remain a single self-contained C file.
    let emit = Command::new(kraken_bin())
        .arg("emit-c")
        .arg(&kr_path)
        .output()
        .expect("invoke emit-c");
    assert!(emit.status.success());
    let c_text = String::from_utf8(emit.stdout).expect("utf-8 emit-c");
    assert!(
        !c_text.contains("#include \"kr_shared.h\""),
        "emit-c must stay single-file"
    );
    assert!(c_text.contains("static const KrArr_"));
}

#[test]
fn sharded_build_overflow_modes() {
    let dir = TempDir::new("overflow");
    let mut src = String::new();
    for i in 0..125 {
        if i == 95 {
            src.push_str(
                "fn ovf_95(a: i8) -> i8 {\n    return a + 1i8\n}\n\n",
            );
        } else {
            src.push_str(&format!(
                "fn pad_{i}(x: int) -> int {{ return x + {i} }}\n"
            ));
        }
    }
    src.push_str("fn main() {\n    let mut s = 0\n");
    for i in 0..125 {
        if i != 95 {
            src.push_str(&format!("    s += pad_{i}(1)\n"));
        }
    }
    src.push_str("    print(s, ovf_95(i8.max))\n}\n");

    let kr_path = dir.path().join("ovf.kr");
    fs::write(&kr_path, &src).expect("write ovf.kr");

    // --debug (auto -> check) panics on overflow.
    let dbg_bin = dir.path().join("ovf_dbg");
    build_with_args(&dir.tmp_dir(), &kr_path, &dbg_bin, &["--debug"]);
    let dbg_run = Command::new(&dbg_bin).output().expect("run ovf_dbg");
    assert!(!dbg_run.status.success());
    assert!(String::from_utf8_lossy(&dbg_run.stderr).contains("integer overflow"));

    // --release (auto -> wrap) wraps to -128.
    let rel_bin = dir.path().join("ovf_rel");
    build_with_args(&dir.tmp_dir(), &kr_path, &rel_bin, &["--release"]);
    let rel_out = run_bin(&rel_bin, &[]);
    assert!(rel_out.trim_end().ends_with("-128"), "got: {rel_out}");

    // --release --overflow=check panics.
    let rel_chk = dir.path().join("ovf_rel_chk");
    build_with_args(&dir.tmp_dir(), &kr_path, &rel_chk, &["--release", "--overflow=check"]);
    let rel_chk_run = Command::new(&rel_chk).output().expect("run ovf_rel_chk");
    assert!(!rel_chk_run.status.success());
    assert!(String::from_utf8_lossy(&rel_chk_run.stderr).contains("integer overflow"));

    // --debug --overflow=wrap wraps to -128.
    let dbg_wrap = dir.path().join("ovf_dbg_wrap");
    build_with_args(&dir.tmp_dir(), &kr_path, &dbg_wrap, &["--debug", "--overflow=wrap"]);
    let dbg_wrap_out = run_bin(&dbg_wrap, &[]);
    assert_eq!(dbg_wrap_out, rel_out);
}

#[test]
fn sharded_build_std_os_clock_fs_exec_sqlite_and_net() {
    let dir = TempDir::new("std_all");
    dir.seed_libraries();
    let mut src = String::from(
        r#"import "std/os"
import "std/clock"
import "std/fs"
import "std/exec"
import "std/sqlite"
import "std/net"

"#,
    );
    for i in 0..125 {
        src.push_str(&format!(
            "fn mix_{i}(v: int) -> int {{ return (v + {i} * 3) % 997 }}\n"
        ));
    }
    src.push_str(
        r#"
fn main() {
    let mut acc = 0
"#,
    );
    for i in 0..125 {
        src.push_str(&format!("    acc = mix_{i}(acc)\n"));
    }
    src.push_str(
        r#"    let argv = os.args()
    let now = clock.now_ms()
    let mono = clock.monotonic_ns()

    let root = fs.make_temp_dir() else err { print("tmp-err:", err); return }
    let txt_path = f"{root}/hello.txt"
    fs.write_file(&txt_path, "from-sharded-fs") else err { print("w-err:", err); return }
    let read_back = fs.read_file(&txt_path) else err { print("r-err:", err); return }

    let r = exec.run("/bin/echo", &[str("sharded-exec")], 5000) else err {
        print("exec-err:", err)
        return
    }

    let db_path = f"{root}/par.db"
    let mut db_val = -1
    {
        let db = sqlite.Db.open(&db_path) else err { print("db-err:", err); return }
        db.exec("CREATE TABLE t (v INT); INSERT INTO t VALUES (42); PRAGMA journal_mode=DELETE;") else err {
            print("sql-err:", err)
            return
        }
        let mut q = db.prepare("SELECT v FROM t") else err { print("prep-err:", err); return }
        let _ = q.step() else err { print("step-err:", err); return }
        db_val = q.column_int(0) else err { print("col-err:", err); return }
    }

    // Exercise net runtime symbols & KR_TASKS linkage cleanly (sandbox-safe).
    let stop_before = net.stopping()
    net.stop() else err { print("net-err:", err); return }
    let stop_after = net.stopping()

    fs.remove(&db_path) else _ { return }
    fs.remove(&txt_path) else _ { return }
    fs.remove(&root) else _ { return }

    print(acc, argv.len(), argv[1], now > 0, mono > 0, &read_back, r.code, r.stdout.trim(), db_val, stop_before, stop_after)
}
"#,
    );

    let kr_path = dir.path().join("std_all.kr");
    fs::write(&kr_path, &src).expect("write std_all.kr");

    for flag in ["--debug", "--release"] {
        let bin = dir.path().join(format!("std_all_{}", flag.trim_start_matches('-')));
        build_with_args(&dir.tmp_dir(), &kr_path, &bin, &[flag]);
        let stdout = run_bin(&bin, &["cli-arg-ok"]);
        assert!(
            stdout.contains("2 cli-arg-ok true true from-sharded-fs 0 sharded-exec 42 false true"),
            "{flag} unexpected stdout:\n{stdout}"
        );
    }
}

#[test]
fn sharded_incremental_rebuild_after_single_function_edit() {
    let dir = TempDir::new("incremental");
    let kr_path = dir.path().join("inc.kr");

    let src_v1 = generate_full_feature_sharded_program(140, 42, 0);
    let src_v2 = generate_full_feature_sharded_program(140, 42, 77);

    let bin_v1 = dir.path().join("inc_v1");
    let bin_v2 = dir.path().join("inc_v2");

    for flag in ["--debug", "--release"] {
        fs::write(&kr_path, &src_v1).expect("write v1");
        build_with_args(&dir.tmp_dir(), &kr_path, &bin_v1, &[flag]);
        let out1 = run_bin(&bin_v1, &[]);

        fs::write(&kr_path, &src_v2).expect("write v2");
        build_with_args(&dir.tmp_dir(), &kr_path, &bin_v2, &[flag]);
        let out2 = run_bin(&bin_v2, &[]);

        assert_ne!(out1, out2, "{flag}: editing step_42 must change program output");
    }

    // Verify runtime, PCH, and shard cache directories were populated inside this test's private TMPDIR.
    let cache_root = dir.tmp_dir().join("kraken");
    let has_runtime_o = fs::read_dir(&cache_root)
        .expect("cache dir")
        .flatten()
        .any(|e| {
            let n = e.file_name();
            let s = n.to_string_lossy();
            s.starts_with("runtime-") && s.ends_with(".o")
        });
    assert!(has_runtime_o, "expected cached runtime-*.o in {}", cache_root.display());

    let pch_dir = cache_root.join("pch");
    if pch_dir.is_dir() {
        let has_pch = fs::read_dir(&pch_dir)
            .expect("cache/pch dir")
            .flatten()
            .any(|e| e.file_name().to_string_lossy().ends_with(".pch"));
        assert!(has_pch, "expected cached PCH in {}", pch_dir.display());
    }

    let shards_dir = cache_root.join("shards");
    let shard_count = fs::read_dir(&shards_dir)
        .expect("cache/shards dir")
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".o"))
        .count();
    assert!(shard_count >= 2, "expected cached shard .o files in {}", shards_dir.display());
}

#[test]
fn sharded_kraken_test_runner_and_tiny_program() {
    let dir = TempDir::new("test_runner");

    // 1. Large >= 120 function file with `test` blocks.
    let mut test_src = String::new();
    for i in 0..125 {
        test_src.push_str(&format!(
            "fn f_{i}(x: int) -> int {{ return x + {i} }}\n"
        ));
    }
    test_src.push_str(
        r#"
test "cross_shard_sum" {
    assert(f_0(1) + f_60(2) + f_124(3) == 190)
}

test "second_sharded_test" {
    let mut total = 0
    total += f_10(5)
    total += f_110(5)
    assert(total == 130)
}
"#,
    );
    let test_kr = dir.path().join("sharded_tests.kr");
    fs::write(&test_kr, &test_src).expect("write sharded_tests.kr");

    for flag in ["--debug", "--release"] {
        let out = Command::new(kraken_bin())
            .env("TMPDIR", dir.tmp_dir())
            .env("XDG_CACHE_HOME", dir.tmp_dir())
            .args(["test", flag])
            .arg(&test_kr)
            .output()
            .expect("invoke kraken test");
        assert!(
            out.status.success(),
            "kraken test {flag} failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(stdout.contains("2 passed, 0 failed"), "stdout:\n{stdout}");
    }

    // 2. Tiny program (< 60 functions) compiles and runs cleanly.
    let tiny_kr = dir.path().join("tiny.kr");
    fs::write(
        &tiny_kr,
        "fn add(a: int, b: int) -> int { return a + b }\nfn main() { print(add(20, 22)) }\n",
    )
    .expect("write tiny.kr");
    for flag in ["--debug", "--release"] {
        let bin = dir.path().join(format!("tiny_{}", flag.trim_start_matches('-')));
        build_with_args(&dir.tmp_dir(), &tiny_kr, &bin, &[flag]);
        assert_eq!(run_bin(&bin, &[]), "42\n");
    }
}

#[test]
fn sharded_build_sync_radix_sort_ergonomics_and_noalias_loops() {
    let dir = TempDir::new("sync_radix_ergo");

    let mut src = String::from(
        r#"import "std/sync"
import { Channel, Mutex, Sender } from "std/sync"
import "std/collections"

fn add_one(v: &mut int) {
    *v += 1
}

fn worker(ch: Sender[int], mu: Mutex[int], val: int) {
    mu.update(add_one)
    let _ = ch.send(val * 2)
}

fn dot_prod(a: &[int], b: &[int]) -> int {
    let mut s = 0
    for i in 0..a.len() {
        s += a[i] * b[i]
    }
    return s
}

"#,
    );

    for i in 0..125 {
        src.push_str(&format!(
            "fn helper_{i}(x: int) -> int {{ return x + {} }}\n",
            (i % 9) + 1
        ));
    }

    src.push_str(
        r#"fn main() {
    let mut acc = 0
"#,
    );
    for i in 0..125 {
        src.push_str(&format!("    acc = helper_{i}(acc)\n"));
    }
    src.push_str(
        r#"
    // 1. std/collections::sort on >= 300 primitive i64 elements (radix sort path in sharded build)
    let mut nums: [int] = []
    for i in 0..320 {
        nums.push((320 - i) * 7 % 293)
    }
    collections.sort(&mut nums)
    let mut sorted = true
    for i in 1..nums.len() {
        if nums[i] < nums[i - 1] {
            sorted = false
        }
    }

    // 2. list.contains, array.contains, list.join, format specifiers, and streaming .lines()
    let arr: [int; 3] = [10, 20, 30]
    let words: [&str] = ["alpha", "beta", "gamma"]
    let joined = words.join("-")
    let fmt_val = f"{3.14159:.2}|{7:04}|{255:x}"
    let mut line_count = 0
    for _ in "a\nb\nc".lines() {
        line_count += 1
    }

    // 3. noalias hoisted loop across shards
    let xs: [int] = [1, 2, 3, 4]
    let ys: [int] = [10, 20, 30, 40]
    let dp = dot_prod(&xs, &ys)

    // 4. std/sync Channel + Mutex + spawn3
    let ch = Channel[int].new(8)
    let mu = Mutex[int].new(0)
    for k in 1..5 {
        sync.spawn3(worker, ch.sender.share(), mu.share(), k)
    }
    let mut ch_sum = 0
    for _ in 0..4 {
        let v = ch.receiver.recv() else { break }
        ch_sum += v
    }
    let done = sync.wait_all(10000)

    print(acc, sorted, nums.contains(nums[0]), arr.contains(20), &joined, &fmt_val, line_count, dp, ch_sum, done)
}
"#,
    );

    let kr_path = dir.path().join("sync_radix_ergo.kr");
    fs::write(&kr_path, &src).expect("write sync_radix_ergo.kr");

    let mut outputs = Vec::new();
    for flag in ["--debug", "--release"] {
        let bin = dir
            .path()
            .join(format!("sre_{}", flag.trim_start_matches('-')));
        build_with_args(&dir.tmp_dir(), &kr_path, &bin, &[flag]);
        let stdout = run_bin(&bin, &[]);
        assert!(
            stdout.contains("true true true alpha-beta-gamma 3.14|0007|ff 3 300 20 true"),
            "{flag} unexpected stdout:\n{stdout}"
        );
        outputs.push(stdout);
    }
    assert_eq!(outputs[0], outputs[1], "--debug and --release must match");
}

#[test]
fn sharded_build_drop_parts_loop_out_signed_ovf_regex_and_new_std() {
    let dir = TempDir::new("cc2bb45_sharded");

    let mut src = String::from(
        r###"import "std/fs"
import "std/os"
import { TcpStream } from "std/net"
import { Regex } from "std/regex"

struct Pair {
    first: str
    second: str
}

fn take_first(p: Pair) -> str {
    // Moves `p.first` while `p.second` must be dropped by `IrInst::DropParts`.
    let out = p.first
    return out
}

fn loop_maybe_set(xs: &[int], limit: int) -> int {
    let mut found = -7
    for i in 0..xs.len() as int {
        if xs[i] > limit {
            found = xs[i]
        }
    }
    return found
}

fn wait_helper(conn: &TcpStream) -> bool {
    conn.wait(10) else _ { return false }
    return true
}

fn wrap_signed_consts() -> int {
    let a = 9223372036854775807
    let b = 1
    let c = a + b
    let d = -c
    return if d == c { 1 } else { 0 }
}

"###,
    );

    for i in 0..125 {
        src.push_str(&format!(
            "fn pad_cc_{i}(x: int) -> int {{ return x + {} }}\n",
            (i % 7) + 1
        ));
    }

    src.push_str(
        r###"fn main() {
    let mut acc = 0
"###,
    );
    for i in 0..125 {
        src.push_str(&format!("    acc = pad_cc_{i}(acc)\n"));
    }
    src.push_str(
        r###"    let _unused_fn: fn(&TcpStream) -> bool = wait_helper

    // 1. DropParts partial move
    let moved = take_first(Pair(first: str("kept"), second: str("dropped")))

    // 2. loop-out-fix across outlined loop
    let xs = [1, 2, 3, 4]
    let unchanged = loop_maybe_set(&xs, 10)
    let updated = loop_maybe_set(&xs, 2)

    // 3. std/regex in sharded build
    let re = Regex.new("(?<y>\\d{4})-(\\d\\d)") else err { print("re-err:", err.message); return }
    let m = re.find("2026-12") else { print("re-none"); return }

    // 4. os.random_bytes, os.flush, fs.append_bytes
    let rnd = os.random_bytes(16)
    let root = fs.make_temp_dir() else err { print("tmp-err:", err); return }
    let bin_path = f"{root}/dat.bin"
    let b1: [u8] = [1u8, 2u8]
    let b2: [u8] = [3u8, 4u8]
    fs.write_bytes(&bin_path, &b1) else err { print("w-err:", err); return }
    fs.append_bytes(&bin_path, &b2) else err { print("a-err:", err); return }
    let all = fs.read_bytes(&bin_path) else err { print("r-err:", err); return }
    fs.remove(&bin_path) else _ { return }
    fs.remove(&root) else _ { return }
    os.flush()

    print(acc, &moved, unchanged, updated, m.named("y") else "none", rnd.len(), all.len(), all[3])
}
"###,
    );

    let kr_path = dir.path().join("cc2bb45.kr");
    fs::write(&kr_path, &src).expect("write cc2bb45.kr");

    for flag in ["--debug", "--release"] {
        let bin = dir
            .path()
            .join(format!("cc2bb45_{}", flag.trim_start_matches('-')));
        build_with_args(&dir.tmp_dir(), &kr_path, &bin, &[flag]);
        let stdout = run_bin(&bin, &[]);
        assert!(
            stdout.contains("kept -7 4 2026 16 4 4"),
            "{flag} unexpected stdout:\n{stdout}"
        );
    }

    // Also exercise signed constant overflow pair folding under --release (wrap mode).
    let mut ovf_src = String::from(
        r#"fn wrap_signed_consts() -> int {
    let a = 9223372036854775807
    let b = 1
    let c = a + b
    let d = -c
    return if d == c { 1 } else { 0 }
}
"#,
    );
    for i in 0..70 {
        ovf_src.push_str(&format!("fn f_{i}(x: int) -> int {{ return x + {i} }}\n"));
    }
    ovf_src.push_str("fn main() {\n    let mut s = wrap_signed_consts()\n");
    for i in 0..70 {
        ovf_src.push_str(&format!("    s += f_{i}(0)\n"));
    }
    ovf_src.push_str("    print(s)\n}\n");
    let ovf_kr = dir.path().join("signed_ovf_wrap.kr");
    fs::write(&ovf_kr, &ovf_src).expect("write signed_ovf_wrap.kr");
    let ovf_bin = dir.path().join("signed_ovf_wrap");
    build_with_args(&dir.tmp_dir(), &ovf_kr, &ovf_bin, &["--release"]);
    assert_eq!(run_bin(&ovf_bin, &[]), "2416\n");
}

/// The parts of a program see each other's functions, so clang keeps all of them. The linker has to drop the rest.
#[test]
fn a_program_only_has_the_functions_that_it_uses() {
    let dir = TempDir::new("unused");
    let mut src: String = (0..80).map(|i| format!("fn pad_{i}(x: int) -> int {{ return x + {i} }}\n")).collect();
    src.push_str(
        r#"
struct Point { x: int }

fn nobody_calls_this(p: &Point) { print(p) }
fn only_a_value(x: int) -> int { return x * 2 }
fn call(f: fn(int) -> int, x: int) -> int { return f(x) }

fn main() {
    let f = only_a_value
    print(call(f, 21), pad_7(1))
}
"#,
    );
    let kr_path = dir.path().join("unused.kr");
    fs::write(&kr_path, &src).expect("write unused.kr");
    for flag in ["--debug", "--release"] {
        let bin = dir.path().join(format!("unused_{}", flag.trim_start_matches('-')));
        build_with_args(&dir.tmp_dir(), &kr_path, &bin, &[flag]);
        assert_eq!(run_bin(&bin, &[]), "42 8\n", "{flag}");
        // On Linux, a debug build still has the name, because it is in the information for the debugger.
        let has = |name: &str| fs::read(&bin).unwrap().windows(name.len()).any(|part| part == name.as_bytes());
        if flag == "--release" {
            assert!(!has("nobody_calls_this") && !has("kr_print_S_Point"), "unused code is in the program");
        }
    }
}

/// A program with so many functions that it is built in parts. It never names the types of `boxes.kr` and of
/// `std/json`, only the library copies, compares and drops them.
#[test]
fn types_that_only_a_library_uses_in_a_large_program() {
    let dir = TempDir::new("library_types");
    let library = r#"struct Label { text: str }
enum Kind { Plain, Named(Label) }
struct Box { kind: Kind, inside: [Label], next: Box? }

fn make(name: &str) -> Box {
    let inside = [Label(text: name.copy()), Label(text: "b".copy())]
    return Box(kind: Kind.Named(Label(text: name.copy())), inside: inside, next: none)
}

pub fn copies(name: &str) -> int {
    let first = make(name)
    let mut all = [first.copy(), make("other")]
    all.push(first)
    return all.copy().len() as int
}

pub fn is_same(a: &str, b: &str) -> bool { return make(a) == make(b) }
"#;
    fs::write(dir.path().join("boxes.kr"), library).unwrap();
    let mut program = "import \"boxes\"\nimport \"std/json\"\n\n".to_string();
    program.extend((0..130).map(|n| format!("fn f{n}(x: int) -> int {{ return x + {n} }}\n")));
    program += "fn main() {\n    print(boxes.copies(\"a\"), boxes.is_same(\"a\", \"a\"), boxes.is_same(\"a\", \"b\"), f0(1) + f129(2))\n    \
        let value = json.parse(\"[1, {\\\"a\\\": [true]}]\") else { return }\n    print(value.copy() == value)\n}\n";
    let source = dir.path().join("main.kr");
    fs::write(&source, program).unwrap();
    for args in [&["--debug"][..], &["--release"], &["--release", "--overflow=check"]] {
        let out = dir.path().join("main");
        build_with_args(&dir.tmp_dir(), &source, &out, args);
        assert_eq!(run_bin(&out, &[]), "3 true false 132\ntrue\n", "{args:?}");
    }
}

/// Adds and prints a text of each length. Short ones are copied in another way, and a program in parts has code of its own for it.
#[test]
fn short_texts_in_a_small_and_a_large_program() {
    let dir = TempDir::new("short_texts");
    let letters = "abcdefghijklmnopqrstuvwxyz";
    let program = format!(
        "fn main() {{\n    let letters = \"{letters}\"\n    let mut all = str(\"\")\n    for len in 0..21 {{\n        \
         let piece = letters[0..len as usize]\n        all.push_str(piece)\n        all.push('|')\n        print(piece)\n    }}\n    print(all)\n}}\n"
    );
    let pieces: Vec<&str> = (0..21).map(|len| &letters[..len]).collect();
    let wanted = format!("{}\n{}|\n", pieces.join("\n"), pieces.join("|"));
    for functions in [0, 80] {
        let many: String = (0..functions).map(|i| format!("fn pad_{i}(x: int) -> int {{ return x + {i} }}\n")).collect();
        let path = dir.path().join("short.kr");
        fs::write(&path, format!("{program}\n{many}")).expect("write short.kr");
        for flag in ["--debug", "--release"] {
            let bin = dir.path().join(format!("short_{functions}_{}", flag.trim_start_matches('-')));
            build_with_args(&dir.tmp_dir(), &path, &bin, &[flag]);
            assert_eq!(run_bin(&bin, &[]), wanted, "{functions} {flag}");
        }
    }
}

/// The same program as in `bytes_run.txt`, but with so many functions that it is built in parts.
#[test]
fn numbers_in_bytes_in_a_large_program() {
    let dir = TempDir::new("numbers_in_bytes");
    let programs = include_str!("programs/bytes_run.txt");
    let (_, program) = programs.split_once("=== numbers_in_bytes\n").expect("the program");
    let program = program.split("\n=== ").next().unwrap_or_default();
    let (program, wanted): (Vec<&str>, Vec<&str>) = program.lines().partition(|line| !line.starts_with("//> "));
    let many: String = (0..80).map(|i| format!("fn pad_{i}(x: int) -> int {{ return x + {i} }}\n")).collect();
    let path = dir.path().join("numbers.kr");
    fs::write(&path, format!("{}\n\n{many}", program.join("\n"))).expect("write numbers.kr");
    for flag in ["--debug", "--release"] {
        let bin = dir.path().join(format!("numbers_{}", flag.trim_start_matches('-')));
        build_with_args(&dir.tmp_dir(), &path, &bin, &[flag]);
        let printed = run_bin(&bin, &[]);
        let wanted: Vec<&str> = wanted.iter().map(|line| &line[4..]).collect();
        assert_eq!(printed.lines().collect::<Vec<_>>(), wanted, "{flag}");
    }
}

/// The same program as in `debug_run.txt`, but with so many functions that it is built in parts.
#[test]
fn a_type_with_its_own_string_in_a_large_program() {
    let dir = TempDir::new("own_string");
    let programs = include_str!("programs/debug_run.txt");
    let (_, program) = programs.split_once("=== a_text_that_is_taken_over\n--- main.kr\n").expect("the program");
    let (program, wanted) = program.split_once("\n//> ").expect("what it prints");
    let many: String = (0..80).map(|i| format!("fn pad_{i}(x: int) -> int {{ return x + {i} }}\n")).collect();
    let path = dir.path().join("own_string.kr");
    fs::write(&path, format!("{program}\n{many}")).expect("write own_string.kr");
    for flag in ["--debug", "--release"] {
        let bin = dir.path().join(format!("own_string_{}", flag.trim_start_matches('-')));
        build_with_args(&dir.tmp_dir(), &path, &bin, &[flag]);
        assert_eq!(run_bin(&bin, &[]).trim_end(), wanted.lines().next().unwrap_or_default(), "{flag}");
    }
}

/// Here, the code of a module is in a file of its own, which only knows the headers that this module asks for. In a small
/// program, they can come from somewhere else. The cache only has finished libraries, because it would
/// still have a file that was right once.
#[test]
fn every_module_builds_in_a_large_program() {
    let many: String = (0..80).map(|i| format!("fn pad_{i}(x: int) -> int {{ return x + {i} }}\n")).collect();
    let calls = [
        ("clock", "print(clock.monotonic_ns() > 0)"),
        ("compress", "print(compress.gzip(&[]).len() > 0)"),
        ("encoding", "print(encoding.encode_hex(&[1]) == \"01\")"),
        ("exec", "print((try exec.run(\"true\", &[], 9000)).code == 0)"),
        ("fs", "print(!fs.exists(\"no such file\"))"),
        ("hash", "print(hash.sha256(&[]).len() == 32)"),
        ("math", "print(math.sin(0.0) == 0.0)"),
        ("net", "print((try net.TcpListener.bind(\"127.0.0.1\", 0)).port() > 0)"),
        ("os", "print(os.pid() > 0)"),
        ("os", "let mut out = os.output()\nout.write_str(\"true\\n\")\n"),
        ("random", "print(random.float() < 1.0)"),
        ("sqlite", "print(sqlite.fts5_quote(\"hi\").len() == 4)"),
        ("sync", "print(sync.spawn(|| 1).wait() == 1)"),
        ("tls", "let _ = tls.Trust.from_pem(\"no certificate\") else err {\n    print(err.len() > 0)\n    return\n}"),
    ];
    let build = |(module, call): (&str, &str)| {
        let dir = TempDir::new(module);
        let path = dir.path().join("main.kr");
        let bin = dir.path().join("program");
        let src = |functions: &str| format!("import \"std/{module}\"\n\n{functions}\nfn main() fails str {{ {call} }}\n");
        if ["sqlite", "tls"].contains(&module) {
            // The usual cache has the library after this. Making it only for this test would take long.
            fs::write(&path, src("")).unwrap();
            let out = Command::new(kraken_bin()).args(["build", "--debug"]).arg(&path).arg("-o").arg(&bin).output().unwrap();
            assert!(out.status.success(), "{module}: {}", String::from_utf8_lossy(&out.stderr));
            dir.seed_libraries();
        }
        fs::write(&path, src(&many)).unwrap();
        build_with_args(&dir.tmp_dir(), &path, &bin, &["--debug"]);
        assert_eq!(run_bin(&bin, &[]), "true\n", "{module}");
    };
    std::thread::scope(|s| {
        for some in calls.chunks(calls.len().div_ceil(3)) {
            s.spawn(move || some.iter().copied().for_each(build));
        }
    });
}

/// Libraries can come with the compiler, in `lib/kraken` next to its `bin` folder.
#[test]
fn a_finished_library_is_not_made_again() {
    let dir = TempDir::new("finished_library");
    let (bin, lib) = (dir.path().join("bin"), dir.path().join("lib/kraken"));
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(&lib).unwrap();
    fs::set_permissions(&lib, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    fs::copy(kraken_bin(), bin.join("kraken")).unwrap();

    let many: String = (0..70).map(|i| format!("fn step_{i}(a: int) -> int {{ return a * {i} }}\n")).collect();
    let calls: String = (0..70).map(|i| format!("    sum = sum + step_{i}(1)\n")).collect();
    let quote = "    print(sqlite.fts5_quote(\"hi\"))\n}\n";
    let small = format!("import \"std/sqlite\"\n\nfn main() {{\n{quote}");
    let sum = format!("    let mut sum = 0\n{calls}    assert(sum == 2415)\n");
    let large = format!("import \"std/sqlite\"\n\n{many}\nfn main() {{\n{sum}{quote}");
    let build = |kraken: &Path, name: &str, src: &str, cache: Option<&Path>| {
        let file = dir.path().join("main.kr");
        fs::write(&file, src).unwrap();
        let mut command = Command::new(kraken);
        if let Some(cache) = cache {
            command.env("XDG_CACHE_HOME", cache);
        }
        let out = command.arg("build").arg(&file).arg("-o").arg(dir.path().join(name)).output().unwrap();
        assert!(out.status.success(), "{name}: {}", String::from_utf8_lossy(&out.stderr));
        let out = Command::new(dir.path().join(name)).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "\"hi\"\n", "{name}");
    };
    let is_sqlite = |file: &fs::DirEntry| file.file_name().to_string_lossy().starts_with("sqlite3-");

    // The usual cache has it after this. Making it only for this test would take long.
    build(Path::new(kraken_bin()), "first", &small, None);
    for file in fs::read_dir(usual_cache()).unwrap().flatten().filter(is_sqlite) {
        fs::copy(file.path(), lib.join(file.file_name())).unwrap();
        fs::set_permissions(lib.join(file.file_name()), std::os::unix::fs::PermissionsExt::from_mode(0o644)).unwrap();
    }
    for (name, src) in [("small", &small), ("large", &large)] {
        let cache = dir.path().join(format!("cache_{name}"));
        fs::create_dir(&cache).unwrap();
        build(&bin.join("kraken"), name, src, Some(&cache));
        let made = fs::read_dir(cache.join("kraken")).into_iter().flatten().flatten();
        assert_eq!(made.filter(is_sqlite).count(), 0, "{name}");
    }
}

/// Somebody who only builds small programs now can still have the files of a large one.
#[test]
fn a_build_of_a_small_program_cleans_the_cache() {
    use std::os::unix::fs::DirBuilderExt;
    use std::time::{Duration, SystemTime};

    let dir = TempDir::new("small");
    let parts = dir.tmp_dir().join("kraken/shards");
    fs::DirBuilder::new().mode(0o700).recursive(true).create(&parts).unwrap();
    for (name, days) in [("shard-old.o", 6), ("shard-new.o", 1)] {
        let file = fs::File::create(parts.join(name)).unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(days * 24 * 3600)).unwrap();
    }
    fs::write(dir.path().join("main.kr"), "fn main() { print(1) }\n").unwrap();
    let mut build = Command::new(kraken_bin());
    build.current_dir(dir.path()).env("XDG_CACHE_HOME", dir.tmp_dir()).args(["build", "main.kr", "-o", "program"]);
    let out = build.output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let left: Vec<_> = fs::read_dir(&parts).unwrap().map(|file| file.unwrap().file_name()).collect();
    assert_eq!(left, ["shard-new.o"]);
}

/// A person can empty the cache folder at any time. The build then starts again and doesn't fail.
#[test]
fn the_folder_is_emptied_while_a_library_is_compiled() {
    let many: String = (0..70).map(|i| format!("fn step_{i}(a: int) -> int {{ return a * {i} }}\n")).collect();
    let calls: String = (0..70).map(|i| format!("    sum = sum + step_{i}(1)\n")).collect();
    let sqlite = ("sqlite3_src_", "import \"std/sqlite\"\n", "    print(sqlite.fts5_quote(\"hi\"))\n");
    let compress = ("tmp_libdeflate_", "import \"std/compress\"\n", "    print(compress.gzip(&[]).len() > 0)\n");
    // The code for the list of a crash, which every program has.
    let list = ("tmp_calls_", "", "    print(true)\n");
    let clang = Command::new("sh").args(["-c", "command -v clang"]).output().unwrap();
    let clang = String::from_utf8(clang.stdout).unwrap();
    let clang = clang.trim();

    let test = &|(source, import, call): (&str, &str, &str), is_large: bool, is_before: bool| {
        let name = format!("{source} large: {is_large} before: {is_before}");
        let dir = TempDir::new("emptied");
        let path = |name: &str| dir.path().join(name);
        let (functions, sum) = if is_large { (many.as_str(), calls.as_str()) } else { ("", "") };
        let src = format!("{import}\n{functions}\nfn main() {{\n    let mut sum = 0\n{sum}{call}    sum = sum + 1\n}}\n");
        fs::write(path("main.kr"), src).unwrap();
        // The first time, it empties the folder before it compiles the library, or after that. Then the source is still
        // there, as if it were the last one to go. Without `-O0`, SQLite takes long.
        let what = if is_before { "" } else { "! -name '*.c'" };
        let folder = path("tmp/kraken");
        let empty = format!("[ -e emptied ] || {{ echo > emptied; find {} -mindepth 1 {what} -delete; }}", folder.display());
        let (before, after) = if is_before { (empty.as_str(), ":") } else { (":", empty.as_str()) };
        let script = format!(
            "#!/bin/sh\ncase \"$*\" in *{source}*) {before}; {clang} \"$@\" -O0 || exit 1; {after}; exit 0;; esac\nexec {clang} \"$@\"\n"
        );
        fs::create_dir(path("bin")).unwrap();
        fs::write(path("bin/clang"), script).unwrap();
        fs::set_permissions(path("bin/clang"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        // Linux doesn't start it while a process of another test has it open. This waits until none has.
        Command::new(path("bin/clang")).arg("--version").output_in_time().expect("clang");
        let out = Command::new(kraken_bin())
            .current_dir(dir.path())
            .env("PATH", format!("{}:{}", path("bin").display(), env::var("PATH").unwrap()))
            .env("XDG_CACHE_HOME", dir.tmp_dir())
            .args(["build", "main.kr", "-o", "program"])
            .output()
            .unwrap();
        assert!(path("emptied").exists(), "{name}: the folder was not emptied");
        assert!(out.status.success(), "{name}: {}", String::from_utf8_lossy(&out.stderr));
        let has_list = fs::read(path("program")).unwrap().windows(10).any(|text| text == b"called by ");
        assert!(has_list, "{name}: a crash has no list of functions");
        let shown = run_bin(&path("program"), &[]);
        assert!(["\"hi\"\n", "true\n"].contains(&shown.as_str()), "{name}: {shown}");
    };
    std::thread::scope(|s| {
        for library in [sqlite, compress, list] {
            s.spawn(move || {
                for (is_large, is_before) in [(false, false), (false, true), (true, false), (true, true)] {
                    test(library, is_large, is_before);
                }
            });
        }
    });
}
