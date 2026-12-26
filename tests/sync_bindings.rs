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
            "kraken_sync_bind_{label}_{}_{}",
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

#[test]
fn std_sync_thousand_tasks_channels_and_heap_strings() {
    let dir = TempDir::new("thousand_tasks");
    let src = dir.write(
        "main.kr",
        r#"
import "std/sync"
import { Channel, Sender } from "std/sync"

struct Job {
    id: int
    nums: Sender[int]
    msgs: Sender[str]
}

fn worker(job: Job) {
    if job.id % 17 == 0 {
        sync.yield_now()
    }
    let _ = job.nums.send(job.id)
    let _ = job.msgs.send(f"msg-{job.id}-owned-heap-string-payload")
}

fn spawner(nums: Sender[int], msgs: Sender[str]) {
    for i in 0..1000 {
        sync.spawn1(worker, Job(id: i, nums: nums.clone_handle(), msgs: msgs.clone_handle()))
    }
}

fn main() {
    sync.set_task_limit(64)
    let nums = Channel[int].new(32)
    let msgs = Channel[str].new(32)

    sync.spawn_os2(spawner, nums.sender, msgs.sender)

    let mut sum = 0
    let mut non_empty = 0
    for _ in 0..1000 {
        let n = nums.receiver.recv() else { break }
        sum += n
        let s = msgs.receiver.recv() else { break }
        if s.starts_with("msg-") {
            non_empty += 1
        }
    }

    let done = sync.wait_all(30000)
    print(done, sum, non_empty)
}
"#,
    );

    let lint = run_kraken(&dir.path, &["lint", src.to_str().unwrap()]);
    assert!(
        lint.status.success(),
        "kraken lint failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&lint.stdout),
        String::from_utf8_lossy(&lint.stderr)
    );

    let run = run_kraken(&dir.path, &["run", src.to_str().unwrap()]);
    assert!(
        run.status.success(),
        "kraken run failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    // sum(0..1000) = 999 * 1000 / 2 = 499500
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "true 499500 1000");
}

#[test]
fn std_sync_os_threads_mutex_shared_and_timeouts() {
    let dir = TempDir::new("os_mutex_shared");
    let src = dir.write(
        "main.kr",
        r#"
import "std/sync"
import { Channel, Mutex, NotSent, Receiver, Sender, Shared } from "std/sync"

struct Config {
    prefix: str
    base: int
}

fn noop() {}

fn why(back: NotSent[int]) -> str {
    let name = when &back { Full(_) { "full" } TimedOut(_) { "too late" } NoReceiver(_) { "nobody" } }
    return f"{name} {back.value()}"
}

fn tried(out: &Sender[int], value: int) -> str {
    out.try_send(value) else back { return why(back) }
    return str("sent")
}

fn waited(out: &Sender[int], value: int) -> str {
    out.send_timeout(value, 1) else back { return why(back) }
    return str("sent")
}

fn add_delta(total: &mut int, delta: int) {
    *total += delta
}

fn append_text(items: &mut [str], value: str) {
    items.push(value)
}

fn take_sum(total: &mut int) -> int {
    return *total
}

fn count_matching(items: &mut [str], prefix: &str) -> int {
    let mut n = 0
    for s in items {
        if s.starts_with(prefix) {
            n += 1
        }
    }
    return n
}

struct OsArgs {
    ch: Receiver[int]
    m: Mutex[int]
    items: Mutex[[str]]
    cfg: Shared[Config]
}

fn run_os_worker(a: OsArgs) {
    let c = a.cfg.get()
    let mut got = 0
    for _ in 0..20 {
        let v = a.ch.recv() else { break }
        got += v
    }
    a.m.update_with(got, add_delta)
    a.items.update_with(f"{c.prefix}:os:{got}", append_text)
}

struct FiberArgs {
    id: int
    ch: Sender[int]
    m: Mutex[int]
    items: Mutex[[str]]
    cfg: Shared[Config]
}

fn run_fiber_sender(a: FiberArgs) {
    let c = a.cfg.get()
    if a.id == 0 {
        sync.sleep_ms(5)
    }
    a.m.update_with(c.base + a.id, add_delta)
    a.items.update_with(f"{c.prefix}:fiber:{a.id}", append_text)
    let _ = a.ch.send(c.base + a.id)
}

fn main() {
    sync.spawn(noop)
    sync.spawn_os(noop)

    let cfg = Shared[Config].new(Config(prefix: str("srv"), base: 10))
    let ch = sync.channel[int](4)
    let total = sync.mutex(0)
    let items = Mutex[[str]].new([])

    sync.spawn_os1(
        run_os_worker,
        OsArgs(ch: ch.receiver, m: total.clone_handle(), items: items.clone_handle(), cfg: cfg.clone_handle()),
    )

    for i in 0..20 {
        sync.spawn1(
            run_fiber_sender,
            FiberArgs(
                id: i,
                ch: ch.sender.clone_handle(),
                m: total.clone_handle(),
                items: items.clone_handle(),
                cfg: cfg.clone_handle(),
            ),
        )
    }

    let ok = sync.wait_all(15000)

    // One end is gone, and the other one still works.
    let small = Channel[int].new(1)
    let s1 = tried(&small.sender, 42)
    let s2 = tried(&small.sender, 99)
    let s3 = waited(&small.sender, 100)
    let r1 = small.receiver.try_recv() else -1
    let r2 = small.receiver.recv_timeout(1) else -1
    let e1 = small.receiver.has_ended()
    let s4 = small.sender.send(7)
    small.sender.close()
    let e2 = small.receiver.has_ended()
    let r3 = small.receiver.recv() else -1
    let r4 = small.receiver.recv() else -1
    let e3 = small.receiver.has_ended()
    let gone = Channel[int].new(1)
    gone.receiver.close()
    let s5 = gone.sender.send(1)
    let s6 = tried(&gone.sender, 2)
    let s7 = waited(&gone.sender, 3)

    let final_total = total.with_lock(take_sum)
    let matched = items.with_lock_with("srv:", count_matching)
    let cfg_ref = cfg.get()
    print(ok, final_total, matched, cfg_ref.base)
    print(s1, s2, s3, r1, r2, s4, r3, r4)
    print(e1, e2, e3, s5, s6, s7)
}
"#,
    );

    let run = run_kraken(&dir.path, &["run", src.to_str().unwrap()]);
    assert!(
        run.status.success(),
        "kraken run failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    // Each of 20 fibers adds (10 + i) = 20*10 + 190 = 390; os_worker sums all 20 (390) and adds it -> 780.
    assert_eq!(
        String::from_utf8_lossy(&run.stdout).trim(),
        "true 780 21 10\nsent full 99 too late 100 42 -1 true 7 -1\nfalse false true false nobody 2 nobody 3"
    );
}

#[test]
fn std_sync_refuses_borrows_across_tasks_and_mutex_escape() {
    let cases: &[(&str, &str, &str)] = &[
        (
            "spawn1_strview",
            r#"
import "std/sync"
fn take(s: &str) { print(s) }
fn main() {
    let owned = str("local")
    sync.spawn1(take, &owned)
}
"#,
            "cannot send `&str` across tasks",
        ),
        (
            "spawn_os1_ref",
            r#"
import "std/sync"
fn take(x: &int) { print(*x) }
fn main() {
    let n = 5
    sync.spawn_os1(take, &n)
}
"#,
            "cannot send `&i64` across tasks",
        ),
        (
            "spawn2_mut_ref",
            r#"
import "std/sync"
fn take(id: int, x: &mut int) { *x += id }
fn main() {
    let mut n = 5
    sync.spawn2(take, 1, &mut n)
}
"#,
            "cannot send `&mut i64` across tasks",
        ),
        (
            "spawn1_struct_with_borrow",
            r#"
import "std/sync"
struct Borrowed { label: &str }
fn take(b: Borrowed) { print(b.label) }
fn main() {
    let s = str("hi")
    sync.spawn1(take, Borrowed(label: &s))
}
"#,
            "cannot send `Borrowed` across tasks",
        ),
        (
            "channel_strview",
            r#"
import { Channel } from "std/sync"
fn main() {
    let _ch = Channel[&str].new(4)
}
"#,
            "cannot send `&str` across tasks",
        ),
        (
            "mutex_struct_with_borrow",
            r#"
import { Mutex } from "std/sync"
struct View { text: &str }
fn main() {
    let s = str("hi")
    let _m = Mutex[View].new(View(text: &s))
}
"#,
            "cannot send `View` across tasks",
        ),
        (
            "shared_list_of_refs",
            r#"
import { Shared } from "std/sync"
fn main() {
    let a = 1
    let _s = Shared[[&int]].new([&a])
}
"#,
            "cannot send `[&i64]` across tasks",
        ),
        (
            "mutex_with_lock_borrow_escape",
            r#"
import { Mutex } from "std/sync"
fn leak(x: &mut int) -> &int { return x }
fn main() {
    let m = Mutex[int].new(42)
    let r = m.with_lock(leak)
    print(*r)
}
"#,
            "cannot return `&i64` from a mutex lock",
        ),
        (
            "catch_panic_mut_borrow",
            r#"
import "std/sync"
struct Work { list: &mut [int], n: usize }
fn change(w: Work) -> int {
    w.list.push(1)
    return w.list[w.n]
}
fn main() {
    let mut list = [1, 2, 3]
    let _ = sync.catch_panic(change, Work(list: &mut list, n: 9))
    print(list.len())
}
"#,
            "`Work` can't be changed inside `catch_panic`",
        ),
        (
            "catch_panic_mut_borrow_without_result",
            r#"
import "std/sync"
fn change(list: &mut [int]) { list.push(1) }
fn main() {
    let mut list = [1, 2, 3]
    print(sync.catch_panic(change, &mut list))
}
"#,
            "`&mut [i64]` can't be changed inside `catch_panic`",
        ),
        (
            "catch_panic_can_fail",
            r#"
import "std/sync"
fn risky(n: int) fails str { if n == 0 { fail str("zero") } }
fn main() { print(sync.catch_panic(risky, 0)) }
"#,
            "`catch_panic` can't take a function that can fail",
        ),
        (
            "catch_panic_borrow_escape",
            r#"
import "std/sync"
fn first(list: &[int]) -> &int { return &list[0] }
fn get() -> &int? {
    let list = [1, 2, 3]
    return sync.catch_panic(first, &list)
}
fn main() { print(get() == none) }
"#,
            "cannot return a borrow of local variable `list`",
        ),
        (
            "mutex_update_with_cannot_smuggle_ref",
            r#"
import { Mutex } from "std/sync"
fn steal(x: &mut int, out: &mut [&int] from x) { out.push(x) }
fn main() {
    let m = Mutex[int].new(42)
    let mut stolen: [&int] = []
    m.update_with(&mut stolen, steal)
    print(*stolen[0])
}
"#,
            "type mismatch",
        ),
        (
            "top_level_mutex_helper_refuses_borrow",
            r#"
import "std/sync"
fn main() {
    let n = 7
    let _m = sync.mutex(&n)
}
"#,
            "cannot send `&i64` across tasks",
        ),
        (
            "top_level_shared_helper_refuses_borrow",
            r#"
import "std/sync"
fn main() {
    let s = str("hi")
    let _sh = sync.shared(&s)
}
"#,
            "cannot send `&str` across tasks",
        ),
        (
            "generic_wrapper_shared_refuses_borrow",
            r#"
import "std/sync"
import { Shared } from "std/sync"
fn wrap[T](v: T) -> Shared[T] { return sync.shared(v) }
fn main() {
    let n = 1
    let _w = wrap(&n)
}
"#,
            "cannot send `&i64` across tasks",
        ),
        (
            "shared_get_prevents_moving_shared_while_borrowed",
            r#"
import "std/sync"
import { Shared } from "std/sync"
struct Cfg { n: int }
fn eat(s: Shared[Cfg]) { let _ = s.get() }
fn main() {
    let s = Shared[Cfg].new(Cfg(n: 9))
    let r = s.get()
    sync.spawn1(eat, s)
    print(r.n)
}
"#,
            "borrow",
        ),
    ];

    for (label, source, expected_err) in cases {
        let dir = TempDir::new(label);
        let file = dir.write("main.kr", source);
        let out = run_kraken(&dir.path, &["check", file.to_str().unwrap()]);
        assert!(
            !out.status.success(),
            "expected `{label}` to be rejected, but `kraken check` succeeded"
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains(expected_err),
            "case `{label}` expected error containing `{expected_err}`, got:\n{stderr}"
        );
    }
}

#[test]
fn std_sync_headers_are_emitted_only_when_used() {
    let dir = TempDir::new("sync_headers");

    let plain = dir.write("plain.kr", "fn main() { print(1 + 2) }\n");
    let plain_out = run_kraken(&dir.path, &["emit-c", plain.to_str().unwrap()]);
    assert!(plain_out.status.success());
    let plain_c = String::from_utf8_lossy(&plain_out.stdout);
    assert!(!plain_c.contains("#define KR_TASKS 1"));
    assert!(!plain_c.contains("KR_STD_SYNC"));
    assert!(!plain_c.contains("KR_STD_TASKS"));
    assert!(!plain_c.contains("KR_STD_NET"));
    assert!(!plain_c.contains("KR_STD_SQLITE"));

    let sync_only = dir.write(
        "sync_only.kr",
        r#"
import "std/sync"
fn main() {
    sync.yield_now()
    print(sync.wait_all(100))
}
"#,
    );
    let sync_out = run_kraken(&dir.path, &["emit-c", sync_only.to_str().unwrap()]);
    assert!(
        sync_out.status.success(),
        "emit-c failed:\n{}",
        String::from_utf8_lossy(&sync_out.stderr)
    );
    let sync_c = String::from_utf8_lossy(&sync_out.stdout);
    assert!(sync_c.contains("#define KR_TASKS 1"));
    assert!(sync_c.contains("KR_STD_TASKS"));
    assert!(sync_c.contains("KR_STD_SYNC"));
    assert!(sync_c.contains("KR_STD_CLOCK"));
    assert!(!sync_c.contains("KR_STD_NET"));
    assert!(!sync_c.contains("KR_STD_SQLITE"));
    assert!(!sync_c.contains("KR_STD_FS"));
}
