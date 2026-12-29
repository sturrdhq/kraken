use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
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
            "kraken_test_runner_{label}_{}_{}",
            std::process::id(),
            id
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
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

#[test]
fn test_only_file_without_main_passes() {
    let dir = TempDir::new("no_main");
    let file = dir.write(
        "math_test.kr",
        r#"
fn add(a: int, b: int) -> int { return a + b }

test "addition works" {
    assert(add(2, 2) == 4)
}

test "negative numbers" {
    assert((-5).abs() == 5, "abs failed")
}
"#,
    );

    let out = run_kraken(&dir.path, &["test", file.to_str().expect("utf8")]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(stdout.contains("PASS"), "{stdout}");
    assert!(stdout.contains("addition works"), "{stdout}");
    assert!(stdout.contains("negative numbers"), "{stdout}");
    assert!(stdout.contains("2 passed, 0 failed"), "{stdout}");
}

#[test]
fn main_and_tests_coexist_cleanly_without_test_bloat_in_builds() {
    let dir = TempDir::new("main_and_tests");
    let file = dir.write(
        "app.kr",
        r#"
fn double(n: int) -> int { return n * 2 }

fn main() {
    print("from-main", double(21))
}

test "double works" {
    print("from-test-should-not-run-in-main")
    assert(double(4) == 8)
}
"#,
    );

    // 1. `kraken run` executes `main()` and ignores test blocks.
    let run = run_kraken(&dir.path, &["run", "--debug", file.to_str().expect("utf8")]);
    let run_stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "run failed:\n{}", String::from_utf8_lossy(&run.stderr));
    assert_eq!(run_stdout.trim(), "from-main 42");

    // 2. Normal `emit-c` strips test blocks completely.
    let emit = run_kraken(&dir.path, &["emit-c", file.to_str().expect("utf8")]);
    assert!(emit.status.success());
    let c_src = String::from_utf8_lossy(&emit.stdout);
    assert!(
        !c_src.contains("from-test-should-not-run-in-main"),
        "test body should not be emitted in normal build"
    );

    // 3. `kraken test` runs tests and ignores `main()`.
    let test = run_kraken(&dir.path, &["test", file.to_str().expect("utf8")]);
    let test_stdout = String::from_utf8_lossy(&test.stdout);
    assert!(test.status.success(), "test failed:\n{test_stdout}");
    assert!(!test_stdout.contains("from-main"), "{test_stdout}");
    assert!(test_stdout.contains("double works"), "{test_stdout}");
    assert!(test_stdout.contains("1 passed, 0 failed"), "{test_stdout}");
}

#[test]
fn failing_assert_does_not_abort_remaining_tests() {
    let dir = TempDir::new("isolated_failure");
    let file = dir.write(
        "mixed.kr",
        r#"
test "fails on assert" {
    assert(1 == 2, "one does not equal two")
}

test "still runs after failure" {
    assert(3 * 3 == 9)
}
"#,
    );

    let out = run_kraken(&dir.path, &["test", file.to_str().expect("utf8")]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(!out.status.success(), "expected exit code 1:\n{stdout}");
    assert!(stdout.contains("FAIL"), "{stdout}");
    assert!(stdout.contains("fails on assert"), "{stdout}");
    assert!(stdout.contains("one does not equal two"), "{stdout}");
    assert!(stdout.contains("PASS"), "{stdout}");
    assert!(stdout.contains("still runs after failure"), "{stdout}");
    assert!(stdout.contains("1 passed, 1 failed"), "{stdout}");
}

#[test]
fn filter_selects_matching_tests_only() {
    let dir = TempDir::new("filter");
    let file = dir.write(
        "suite.kr",
        r#"
test "alpha one" { assert(true) }
test "beta two" { assert(false, "should be skipped by filter") }
test "alpha two" { assert(true) }
"#,
    );

    let out = run_kraken(
        &dir.path,
        &["test", file.to_str().expect("utf8"), "--filter", "alpha"],
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "filter failed:\n{stdout}");
    assert!(stdout.contains("alpha one"), "{stdout}");
    assert!(stdout.contains("alpha two"), "{stdout}");
    assert!(!stdout.contains("beta two"), "{stdout}");
    assert!(stdout.contains("2 passed, 0 failed"), "{stdout}");

    // Short `-f` flag also works.
    let short = run_kraken(
        &dir.path,
        &["test", "-f", "one", file.to_str().expect("utf8")],
    );
    let short_out = String::from_utf8_lossy(&short.stdout);
    assert!(short.status.success(), "short filter failed:\n{short_out}");
    assert!(short_out.contains("1 passed, 0 failed"), "{short_out}");
}

#[test]
fn directory_discovery_skips_non_test_files_and_supports_modules_and_stdlib() {
    let dir = TempDir::new("dir_discovery");
    // Helper module with its own test AND exported function.
    dir.write(
        "calc.kr",
        r#"
pub fn square(x: int) -> int { return x * x }

test "calc square" {
    assert(square(5) == 25)
}
"#,
    );
    // Plain library file with zero tests (must be skipped cleanly).
    dir.write("plain_helper.kr", "pub fn id(x: int) -> int { return x }\n");
    // Hidden dir and target dir files (must be skipped even if they have tests).
    dir.write("target/ignored.kr", "test \"ignored target\" { assert(false) }\n");
    dir.write(".hidden/ignored.kr", "test \"ignored hidden\" { assert(false) }\n");
    // Main file importing both local `calc` and bundled `"std/collections"`.
    dir.write(
        "app.kr",
        r#"
import { BTreeMap, sort } from "std/collections"
import square from "calc"

test "uses local module and stdlib" {
    let mut xs = [3, 1, 2]
    sort(&mut xs)
    assert(xs[0] == 1 && xs[2] == 3)
    let mut m = BTreeMap[int, str].new()
    m.insert(square(3), str("nine"))
    assert(m.contains(&9))
}
"#,
    );

    // Run `kraken test` with default `.` in the temp directory.
    let out = run_kraken(&dir.path, &["test", "--debug"]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "dir test failed:\nstdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(stdout.contains("calc square"), "{stdout}");
    assert!(stdout.contains("uses local module and stdlib"), "{stdout}");
    assert!(!stdout.contains("ignored target"), "{stdout}");
    assert!(!stdout.contains("ignored hidden"), "{stdout}");
    // Exactly 2 tests total (calc's test was NOT double-run when testing app.kr!).
    assert!(stdout.contains("2 passed, 0 failed"), "{stdout}");
}

#[test]
fn contextual_test_identifier_fmt_lint_and_lsp_work_cleanly() {
    let dir = TempDir::new("tooling");

    // 1. `test` remains a normal identifier for variables and functions.
    let ctx = dir.write(
        "contextual.kr",
        r#"fn test(x: int) -> int {
    let test = x + 1
    return test
}

/// Verifies `test` works as a regular name alongside a `test` block.
test "contextual keyword" {
    assert(test(41) == 42)
}
"#,
    );
    let run_ctx = run_kraken(&dir.path, &["test", ctx.to_str().expect("utf8")]);
    assert!(
        run_ctx.status.success(),
        "contextual test failed:\n{}",
        String::from_utf8_lossy(&run_ctx.stdout)
    );

    // 2. `kraken fmt --check` passes cleanly.
    let fmt = run_kraken(&dir.path, &["fmt", "--check", ctx.to_str().expect("utf8")]);
    assert!(
        fmt.status.success(),
        "fmt --check failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&fmt.stdout),
        String::from_utf8_lossy(&fmt.stderr)
    );

    // 3. `kraken lint` sees `fn test` as USED (called inside the test block) with zero problems.
    let lint = run_kraken(&dir.path, &["lint", ctx.to_str().expect("utf8")]);
    let lint_out = String::from_utf8_lossy(&lint.stdout);
    assert!(lint.status.success(), "lint failed:\n{lint_out}");
    assert!(lint_out.contains("1 file checked, no problems"), "{lint_out}");

    // 4. Duplicate test names in the same file are refused cleanly.
    let dup = dir.write(
        "dup.kr",
        "test \"same\" { assert(true) }\ntest \"same\" { assert(true) }\n",
    );
    let chk_dup = run_kraken(&dir.path, &["check", dup.to_str().expect("utf8")]);
    assert!(!chk_dup.status.success());
    let dup_err = String::from_utf8_lossy(&chk_dup.stderr);
    assert!(dup_err.contains("there are two tests called \"same\""), "{dup_err}");

    // 5. `kraken lsp` supports outline, hover, go-to-definition, and zero diagnostics on test files.
    let src = fs::read_to_string(&ctx).expect("read");
    let uri = format!("file://{}", ctx.to_str().expect("utf8"));
    let escaped = src
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n");

    let messages = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"capabilities":{}}}"#.to_string(),
        r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#.to_string(),
        format!(
            r#"{{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{{"textDocument":{{"uri":"{uri}","languageId":"kraken","version":1,"text":"{escaped}"}}}}}}"#
        ),
        // Outline includes `test "contextual keyword"`.
        format!(
            r#"{{"jsonrpc":"2.0","id":2,"method":"textDocument/documentSymbol","params":{{"textDocument":{{"uri":"{uri}"}}}}}}"#
        ),
        // Hover on `test` call inside the test block (line 7, char 12).
        format!(
            r#"{{"jsonrpc":"2.0","id":3,"method":"textDocument/hover","params":{{"textDocument":{{"uri":"{uri}"}},"position":{{"line":7,"character":12}}}}}}"#
        ),
        // Go-to-definition on `test` call inside the test block.
        format!(
            r#"{{"jsonrpc":"2.0","id":4,"method":"textDocument/definition","params":{{"textDocument":{{"uri":"{uri}"}},"position":{{"line":7,"character":12}}}}}}"#
        ),
        r#"{"jsonrpc":"2.0","id":5,"method":"shutdown","params":null}"#.to_string(),
        r#"{"jsonrpc":"2.0","method":"exit","params":null}"#.to_string(),
    ];

    let mut payload = String::new();
    for msg in &messages {
        payload.push_str(&format!("Content-Length: {}\r\n\r\n{msg}", msg.len()));
    }

    let mut child = Command::new(kraken_bin())
        .current_dir(&dir.path)
        .arg("lsp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn lsp");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(payload.as_bytes())
        .expect("write payload");
    let lsp_out = child.wait_with_output().expect("wait lsp");
    let lsp_stdout = String::from_utf8_lossy(&lsp_out.stdout);
    assert!(lsp_out.status.success(), "lsp failed:\n{lsp_stdout}");
    assert!(!lsp_stdout.contains("crashed"), "lsp crashed:\n{lsp_stdout}");
    assert!(lsp_stdout.contains("\"diagnostics\":[]"), "unexpected diagnostics:\n{lsp_stdout}");
    assert!(
        lsp_stdout.contains("test \\\"contextual keyword\\\""),
        "missing test block in documentSymbol:\n{lsp_stdout}"
    );
    assert!(
        lsp_stdout.contains("fn test(x: int) -> int"),
        "missing hover inside test block:\n{lsp_stdout}"
    );
}

#[test]
fn tests_support_loops_generics_consts_and_private_items() {
    let dir = TempDir::new("rich_features");
    let file = dir.write(
        "rich.kr",
        r#"
const BASE: int = 10

struct Boxed[T] {
    value: T
}

fn identity[T](x: T) -> T {
    return x
}

test "for loop and const" {
    let mut sum = BASE
    for i in 1..5 {
        sum += i
    }
    assert(sum == 20)
}

test "generic function and struct" {
    let b = Boxed(identity(42))
    assert(b.value == 42)
}
"#,
    );

    let out = run_kraken(&dir.path, &["test", file.to_str().expect("utf8")]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(stdout.contains("2 passed, 0 failed"), "{stdout}");

    // Non-generic file with `for` loop inside a test block (exercises `finish_loops`).
    let loops = dir.write(
        "loops.kr",
        r#"
test "for over list" {
    let xs = [1, 2, 3, 4]
    let mut total = 0
    for x in xs {
        total += x
    }
    assert(total == 10)
}
"#,
    );
    let out2 = run_kraken(&dir.path, &["test", loops.to_str().expect("utf8")]);
    let stdout2 = String::from_utf8_lossy(&out2.stdout);
    let stderr2 = String::from_utf8_lossy(&out2.stderr);
    assert!(out2.status.success(), "stdout:\n{stdout2}\nstderr:\n{stderr2}");
    assert!(stdout2.contains("1 passed, 0 failed"), "{stdout2}");
}

/// What the C code needs for a function has to be there as well if only a test uses it. Each of these is its own program.
#[test]
fn what_only_a_test_uses_is_there() {
    let dir = TempDir::new("only_in_a_test");
    let bodies = [
        (
            "lists",
            "",
            r#"let mut a: [int] = [3, 1, 2]
    a.append([4, 5])
    a.extend(&[6])
    a.insert(0, 9)
    assert(a.remove(1).is_some())
    a.truncate(4)
    a.reverse()
    assert(a == [4, 2, 1, 9])
    a.retain(|x| x != 2)
    assert(a == [4, 1, 9])
    a.clear()
    let mut b = [str("x")]
    b.clear()
    assert(a.is_empty() && b.is_empty())"#,
        ),
        ("lines", "", "let mut n: usize = 0\n    for line in \"a\\nbc\".lines() { n += line.len() }\n    assert(n == 3)"),
        ("parts", "", "let mut n: usize = 0\n    for part in \"a,bc\".split(\",\") { n += part.len() }\n    assert(n == 3)"),
        ("task", "import \"std/sync\"\n", "assert(sync.spawn(|| 5).wait() == 5)"),
        ("caught", "import \"std/sync\"\n", "assert(sync.catch_panic(|| 5).is_some())"),
        ("random", "import \"std/random\"\n", "assert(random.int(3, 3) == 3)"),
        ("sorted", "import \"std/collections\"\n", "let mut a = [2, 1]\n    collections.sort(&mut a)\n    assert(a == [1, 2])"),
        (
            "own",
            r#"struct Log {
    n: int

    auto fn close(self) { print("closed", self.n) }

    fn equals(&self, other: &Log) -> bool { return self.n % 10 == other.n % 10 }
}

impl Debug for Log {
    fn string(&self) -> str { return f"log {self.n}" }
}
"#,
            "let a = Log(n: 1)\n    assert(a == Log(n: 11) && f\"{a}\" == \"log 1\")",
        ),
        ("kept", "", "let by = 2\n    let all: [fn(int) -> int] = [|x| x * by, |x| x + by]\n    assert(all[0](5) + all[1](5) == 17)"),
    ];
    for (name, before, body) in bodies {
        dir.write(&format!("{name}.kr"), &format!("{before}\ntest \"{name}\" {{\n    {body}\n}}\n"));
    }
    for mode in ["--debug", "--release"] {
        let out = run_kraken(&dir.path, &["test", mode, "."]);
        let shown = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success() && shown.contains(&format!("{} passed, 0 failed", bodies.len())), "{mode}:\n{shown}");
    }
}

/// A test can have a panic on purpose, if it catches it itself. Any other panic is still a mistake.
#[test]
fn a_caught_panic_does_not_fail_a_test() {
    let dir = TempDir::new("caught_panics");
    let caught = r#"import "std/sync"
import "std/clock"

struct Loud {
    name: str
    seen: sync.Mutex[int]
    auto fn close(self) { self.seen.update(|n| *n += 1) }
}

fn third(xs: [int]) -> int { return xs[2] }

fn nothing(xs: [int]) { print(xs[2]) }

pub fn half(n: int) -> int {
    assert(n % 2 == 0)
    return n / 2
}

test "panics as it should" {
    assert(!sync.catch_panic(|| assert(false)))
    assert(sync.catch_panic(|| half(3)).is_none())
    assert((sync.catch_panic(|| half(4)) else 0) == 2)
}

test "with a value" {
    assert(sync.catch_panic(third, [1, 2]).is_none())
    assert(!sync.catch_panic(nothing, [1]))
    assert((sync.catch_panic(third, [1, 2, 3]) else 0) == 3)
}

fn run(f: fn(fn(int) -> int, int) -> int?, n: int) -> int? { return f(half, n) }

test "as a value" { assert(run(sync.catch_panic[int, int], 3).is_none()) }

struct Checks { catch: fn(fn(int) -> bool, int) -> bool? }

fn is_even(n: int) -> bool {
    assert(n % 2 == 0)
    return true
}

test "in a field" {
    let checks = Checks(catch: sync.catch_panic)
    assert((checks.catch)(is_even, 3).is_none())
}

test "closes all" {
    let seen = sync.mutex(0)
    let handle = seen.share()
    let _ = sync.catch_panic(|| {
        let a = Loud(name: "a", seen: handle)
        let xs = [1]
        print(xs[a.name.len()])
    })
    assert(seen.with_lock(|n| *n) == 1)
}

test "one in another" {
    let outer = sync.catch_panic(|| {
        let inner = sync.catch_panic(|| half(1))
        assert(inner.is_none())
        return half(8)
    })
    assert((outer else 0) == 4)
}

test "caught in a task" {
    let task = sync.spawn(|| sync.catch_panic(|| half(5)) else -1)
    assert(task.wait() == -1)
}

test "in many tasks" {
    let mut tasks: [sync.Task[int]] = []
    for i in 0..200 { tasks.push(sync.spawn(|| sync.catch_panic(|| half(i)) else -1)) }
    let mut odd = 0
    for n in sync.wait_each(tasks) { if n == -1 { odd += 1 } }
    assert(odd == 100)
}

test "fails: a task that nobody catches" {
    let task = sync.spawn(|| { let xs = [1]; print(xs[task_index()]) })
    clock.sleep_ms(20)
}

test "fails: a task inside of a catch" {
    let _ = sync.catch_panic(|| {
        sync.spawn(|| half(3))
        clock.sleep_ms(20)
    })
}

test "fails: caught, and then a wrong assert" {
    assert(sync.catch_panic(|| half(3)).is_none())
    assert(half(4) == 3)
}

test "fails: wait for a panic" {
    let task = sync.spawn(|| half(3))
    assert(sync.catch_panic(|| task.wait()).is_none())
}

test "fails: with a lock" {
    let m = sync.mutex(1)
    let _ = sync.catch_panic(|| m.update(|v| { assert(*v == 2) }))
}

fn task_index() -> int { return 7 }
"#;
    // `std/http` answers with `500` after such a panic, but nobody expected it.
    let served = r#"import "std/http"
import "std/net"
import "std/sync"

fn first(_: &http.Request) -> http.Response {
    let xs = [1]
    return http.Response.text(http.Status.Ok, &f"{xs[2]}")
}

fn visit(port: u16) -> str fails str {
    let mut stream = try net.TcpStream.connect("127.0.0.1", port, 5000)
    try stream.write_str("GET / HTTP/1.0\r\n\r\n", 5000)
    let mut bytes: [u8] = []
    while (try stream.read(&mut bytes, 4096, 10000)) > 0 {}
    try net.stop()
    let mut answer = str("")
    for byte in &bytes { answer.push(byte as char) }
    return answer
}

fn serve() -> str fails str {
    let listener = try net.TcpListener.bind("127.0.0.1", 0u16)
    let port = listener.port()
    let visitor = sync.spawn(|| visit(port) else "")
    let mut server = http.Server.new()
    try server.get("/", first)
    try server.listen_on(listener)
    return visitor.wait()
}

test "fails: a panic in the function of a visitor" {
    let answer = serve() else ""
    assert(answer.starts_with("HTTP/1.1 500"))
}
"#;
    // With this many functions, the C code is in several files.
    let more: String = (0..70).map(|i| format!("fn more_{i}(n: int) -> int {{ return n * {i} }}\n")).collect();
    let sum: Vec<String> = (0..70).map(|i| format!("more_{i}(1)")).collect();
    dir.write("caught.kr", caught);
    dir.write("served.kr", served);
    dir.write("large.kr", &format!("{caught}\n{more}\ntest \"more\" {{ assert({} == 2415) }}\n", sum.join(" + ")));
    for mode in ["--debug", "--release"] {
        let out = run_kraken(&dir.path, &["test", mode, "."]);
        let shown = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
        let wrong = |line: &&str| match line.trim_start().split_once("  ") {
            Some(("PASS", test)) => test.contains(":: fails: "),
            Some(("FAIL", test)) => !test.contains(":: fails: "),
            _ => false,
        };
        assert_eq!(shown.lines().filter(wrong).collect::<Vec<_>>(), [""; 0], "{mode}:\n{shown}");
        assert!(shown.contains("17 passed, 11 failed"), "{mode}:\n{shown}");
    }
    // Outside of tests, nothing has changed.
    let program = "import \"std/sync\"\n\nfn main() { print(sync.catch_panic(|| assert(false))) }\n";
    let out = run_kraken(&dir.path, &["run", dir.write("main.kr", program).to_str().unwrap()]);
    assert_eq!((out.status.code(), &out.stdout[..]), (Some(1), &b"false\n"[..]));
}
