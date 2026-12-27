//! `sync.spawn` gives a task, and `wait` gives its result.

use std::env;
use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

/// A program in a file of its own.
struct Source(PathBuf);

impl Source {
    fn new(name: &str, code: &str) -> Self {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!("kraken_task_results_{name}_{}_{count}", std::process::id()));
        fs::create_dir_all(&dir).expect("a folder for the program");
        fs::write(dir.join("main.kr"), code).expect("the program");
        Self(dir)
    }

    fn kraken(&self, args: &[&str]) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_kraken"));
        command.current_dir(&self.0).args(args).arg("main.kr").output().expect("run kraken")
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The programs in a file under `tests/programs`: name, source, and the lines after `//>`.
fn programs(file: &str) -> Vec<(&str, String, Vec<&str>)> {
    let program = |text| {
        let (name, body): (&str, &str) = str::split_once(text, '\n').expect("a name");
        let (want, code): (Vec<&str>, Vec<&str>) = body.trim_end().lines().partition(|line| line.starts_with("//>"));
        (name, code.join("\n"), want.iter().map(|line| line[3..].trim_start()).collect())
    };
    file.split("=== ").skip(1).map(program).collect()
}

/// Does `check` with every program, a few at a time, and gives what it says about the wrong ones.
fn wrong_ones(all: &[(&str, String, Vec<&str>)], check: impl Fn(&str, &str, &[&str]) -> Option<String> + Sync) -> String {
    let next = AtomicUsize::new(0);
    let work = || {
        let mut wrong = String::new();
        while let Some((name, code, want)) = all.get(next.fetch_add(1, Ordering::Relaxed)) {
            wrong += &check(name, code, want).map(|found| format!("{name}: {found}\n")).unwrap_or_default();
        }
        wrong
    };
    thread::scope(|scope| {
        let threads: Vec<_> = (0..3).map(|_| scope.spawn(work)).collect();
        threads.into_iter().map(|thread| thread.join().expect("the check of a program")).collect()
    })
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn a_task_gives_its_result() {
    let all = programs(include_str!("programs/task_results_run.txt"));
    assert!(all.len() > 5);
    let wrong = wrong_ones(&all, |name, code, want| {
        let out = Source::new(name, code).kraken(&["run"]);
        let printed = text(&out.stdout);
        (printed.lines().ne(want.iter().copied())).then(|| format!("printed {printed}{}", text(&out.stderr)))
    });
    assert!(wrong.is_empty(), "{wrong}");
}

#[test]
fn wrong_uses_of_a_task_are_refused() {
    let all = programs(include_str!("programs/task_results_refused.txt"));
    assert!(all.len() > 20);
    let wrong = wrong_ones(&all, |name, code, want| {
        let out = Source::new(name, code).kraken(&["check"]);
        let found = text(&out.stderr);
        let mut lines = found.lines();
        let error = lines.next().and_then(|line| line.strip_prefix("error: "));
        let help = |help: &&str| found.lines().any(|line| line.trim() == format!("= help: {help}"));
        let is_right = !out.status.success() && error == want.first().copied() && want.get(1).is_none_or(help);
        (!is_right).then_some(found)
    });
    assert!(wrong.is_empty(), "{wrong}");
}

/// Tasks whose result somebody takes, or nobody, with long texts, lists and errors. Losing any kind of them in every
/// round would take at least 12 MB.
#[test]
fn no_result_stays_in_memory() {
    let code = r#"
import "std/sync"

fn long() -> str {
    let mut out = str("")
    for i in 0..1000 { out.push_str("abcd") }
    return out
}

fn list() -> [str] fails str {
    let mut out: [str] = []
    for i in 0..200 { out.push(f"number {i} of a list with a long text") }
    return out
}

fn wrong() -> [str] fails str { fail long() }

fn len_of(task: sync.Task[[str] fails str]) -> usize {
    let words = task.wait() else err { return err.len() }
    return words.len()
}

fn round(k: int) -> usize {
    let one = sync.spawn(long)
    let two = sync.spawn(list)
    let three = sync.spawn(wrong)
    let nobody = sync.spawn(long)
    let nobody_again = sync.spawn(wrong)
    if k % 3 == 0 { nobody.close() }
    if k % 5 == 0 { nobody_again.close() }
    sync.spawn(long)
    return one.wait().len() + len_of(two) + len_of(three)
}

fn main() {
    let mut sum: usize = 0
    for k in 0..3000 { sum += round(k) }
    print(sum)
}
"#;
    let source = Source::new("memory", code);
    let built = source.kraken(&["build", "-o", "main"]);
    assert!(built.status.success(), "{}", text(&built.stderr));
    let (printed, most) = memory_of(Command::new(source.0.join("main")));
    assert_eq!(printed.trim(), "24600000");
    assert!(most < 9 << 20, "the program had {most} bytes at once");
}

/// Runs a program, and gives what it prints and the most memory that it had, in bytes.
fn memory_of(mut command: Command) -> (String, i64) {
    unsafe extern "C" {
        fn wait4(pid: i32, status: *mut i32, options: i32, usage: *mut [i64; 18]) -> i32;
    }
    let mut child = command.stdout(Stdio::piped()).spawn().expect("the program");
    let mut printed = String::new();
    child.stdout.take().unwrap().read_to_string(&mut printed).expect("what it prints");
    let (mut status, mut usage) = (0, [0; 18]);
    // SAFETY: the array is as large as a `struct rusage`, and nobody else waits for this child.
    assert_eq!(unsafe { wait4(child.id() as i32, &mut status, 0, &mut usage) }, child.id() as i32);
    // That finds nothing more to wait for.
    let _ = child.wait();
    assert_eq!(status, 0, "{printed}");
    let most = usage[4];
    (printed, if cfg!(target_os = "macos") { most } else { most << 10 })
}
