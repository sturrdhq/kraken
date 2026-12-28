//! Tests for `common/limit.rs`: a program that hangs fails its test, with everything that helps to find the reason.

mod common;

use common::limit::InTime;
use std::env;
use std::fs;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// Until a program that hangs is stopped. Before that, it has to write what the test wants to see, also on a busy computer.
const SHORT: Duration = Duration::from_secs(5);

fn shell(script: &str) -> Command {
    let mut command = Command::new("sh");
    command.args(["-c", script]);
    command
}

/// The message of the test that this program fails, because it hangs.
fn message(script: &str) -> String {
    message_with(script, "a program was stopped, because it was still running")
}

fn message_with(script: &str, start_of_it: &str) -> String {
    let start = Instant::now();
    let failed = catch_unwind(AssertUnwindSafe(|| shell(script).output_within(SHORT, b"")));
    let took = start.elapsed();
    assert!(took >= SHORT && took < Duration::from_secs(60), "{took:?}");
    let message = *failed.expect_err("it has to fail").downcast::<String>().expect("a text");
    assert!(message.starts_with(&format!("{start_of_it} after 5s: ")), "{message}");
    assert!(message.contains(script), "{message}");
    message
}

/// Whether a program with this number ends soon. The system may need a moment for that.
fn ends(id: &str) -> bool {
    (0..200).any(|_| {
        thread::sleep(Duration::from_millis(50));
        !shell(&format!("kill -0 {id}")).output().expect("sh").status.success()
    })
}

#[test]
fn a_program_that_hangs_is_stopped_with_all_that_it_has_started() {
    let message = message("echo before; echo wrong >&2; sleep 1000 & echo $!; sleep 1000");
    let mut output = message.split_once("--- its output, ").expect("the output").1.lines().skip(1);
    assert_eq!(output.next(), Some("before"), "{message}");
    assert!(ends(output.next().expect("the number of the other program")), "{message}");
    assert!(message.contains("--- its errors, 6 bytes ---\nwrong\n"), "{message}");
}

#[test]
fn what_a_program_leaves_behind_is_stopped_too() {
    // The program itself has ended, but what it has started still holds its output. The message says so.
    let start = "a program has ended, but something else still had its output open";
    let message = message_with("sleep 1000 & echo $!", start);
    let id = message.split_once("--- its output, ").expect("the output").1.lines().nth(1);
    assert!(ends(id.expect("the number of the other program")), "{message}");
}

#[test]
fn another_group_is_stopped_too() {
    // With `-m`, the shell gives each program in the background a group of its own, as `std/exec` does.
    let message = message("set -m; sleep 1000 & echo $!; sleep 1000");
    let id = message.split_once("--- its output, ").expect("the output").1.lines().nth(1);
    assert!(ends(id.expect("the number of the other program")), "{message}");
}

#[test]
fn a_program_that_writes_without_an_end_is_stopped_early() {
    let start = Instant::now();
    let endless = || shell("echo $$; exec yes and on and on").output_within(Duration::from_secs(300), b"");
    let failed = catch_unwind(AssertUnwindSafe(endless)).expect_err("it has to fail");
    let message = *failed.downcast::<String>().expect("a text");
    assert!(message.contains("because it had written too much, more than 256 MB, after "), "{message}");
    assert!(message.len() < 6000 && message.contains("and on and on\n"), "{message}");
    assert!(start.elapsed().as_secs() < 200, "{message}");
}

/// A test run that somebody stops can't stop its programs any more.
#[test]
fn a_test_run_that_is_stopped_leaves_nothing_behind() {
    let folder = env::temp_dir().join(format!("kraken_time_limit_{}", std::process::id()));
    fs::create_dir_all(&folder).expect("a folder");
    let mut run = Command::new(env::current_exe().expect("this program"));
    run.args(["--exact", "hangs_for_another_test"]).env(HANGS, &folder).stdout(Stdio::null());
    let mut run = run.spawn().expect("this program again");
    let id = |name: &str| {
        let read = |_| {
            thread::sleep(Duration::from_millis(20));
            fs::read_to_string(folder.join(name)).ok().filter(|text| text.ends_with('\n'))
        };
        (0..1000).find_map(read).expect("a number")
    };
    let ids = [id("output"), id("spawn")];
    // What stops the programs starts right after them.
    thread::sleep(Duration::from_secs(3));
    run.kill().expect("it runs");
    run.wait().expect("it has ended");
    assert!(ids.iter().all(|id| ends(id.trim())), "{ids:?}");
    fs::remove_dir_all(&folder).expect("the folder");
}

const HANGS: &str = "KRAKEN_TEST_HANGS_IN";

/// Only does something when `a_test_run_that_is_stopped_leaves_nothing_behind` starts it.
#[test]
fn hangs_for_another_test() {
    let Some(folder) = env::var_os(HANGS).map(PathBuf::from) else { return };
    let script = |name: &str| format!("echo $$ > '{}'; sleep 1000", folder.join(name).display());
    let limit = Duration::from_secs(60);
    let _program = shell(&script("spawn")).spawn_within(limit).expect("sh");
    shell(&script("output")).output_within(limit, b"").expect("sh");
}

#[test]
fn only_the_end_of_a_long_output_is_shown() {
    let message = message("i=0; while [ $i -lt 3000 ]; do echo line $i; i=$((i + 1)); done; sleep 1000");
    assert!(message.contains(" bytes, only the end ---\n") && message.contains("line 2999\n"), "{message}");
    assert!(message.len() < 6000 && !message.contains("line 1000\n"), "{message}");
}

#[test]
fn a_program_that_ends_in_time_gives_its_output() {
    let long = "x".repeat(1 << 20);
    let out = shell("cat; echo wrong >&2; exit 7").output_within(Duration::from_secs(60), long.as_bytes()).expect("sh");
    assert_eq!((out.status.code(), out.stdout.len(), &out.stderr[..]), (Some(7), 1 << 20, &b"wrong\n"[..]));
    // It doesn't have to read what it gets.
    let out = shell("echo done").output_within(Duration::from_secs(60), long.as_bytes()).expect("sh");
    assert!(out.status.success() && out.stdout == b"done\n");
    assert!(Command::new("/no/such/program").output_in_time().is_err());
}

/// Linux doesn't start a program that anything still has open for writing, such as a process that another test starts.
#[test]
fn a_program_that_is_still_open_starts_a_moment_later() {
    let program = env::temp_dir().join(format!("kraken_time_limit_open_{}", std::process::id()));
    fs::write(&program, "#!/bin/sh\necho started\n").expect("a script");
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).expect("can run");
    let open = fs::OpenOptions::new().append(true).open(&program).expect("the script");
    let other = thread::spawn(move || {
        thread::sleep(Duration::from_millis(300));
        drop(open);
    });
    let out = Command::new(&program).output_in_time();
    other.join().expect("it only waits");
    fs::remove_file(&program).expect("the script");
    assert_eq!(out.expect("it starts").stdout, b"started\n");
}

#[test]
fn a_test_that_talks_to_a_program_reads_its_end() {
    let mut command = shell("echo ready; sleep 1000");
    let (mut child, _watch) = command.stdout(Stdio::piped()).spawn_within(SHORT).expect("sh");
    let mut text = String::new();
    child.stdout.take().expect("a pipe").read_to_string(&mut text).expect("text");
    assert_eq!(text, "ready\n");
    assert!(!child.wait().expect("it ends").success());
}

#[test]
fn a_test_that_is_not_done_with_a_program_that_has_ended_hears_so() {
    let mut run = Command::new(env::current_exe().expect("this program"));
    run.args(["--exact", "forgets_a_program_for_another_test", "--nocapture"]).env(FORGETS, "1");
    let out = run.output_within(Duration::from_secs(60), b"").expect("this program again");
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("a program has ended, but the test was not done with it after 1s: "), "{said}");
}

const FORGETS: &str = "KRAKEN_TEST_FORGETS";

/// Only does something when `a_test_that_is_not_done_with_a_program_that_has_ended_hears_so` starts it.
#[test]
fn forgets_a_program_for_another_test() {
    if env::var_os(FORGETS).is_none() {
        return;
    }
    let (mut child, _watch) = shell("exit 0").spawn_within(Duration::from_secs(1)).expect("sh");
    thread::sleep(Duration::from_secs(4));
    child.wait().expect("it has ended");
}

#[test]
fn a_program_is_left_alone_when_the_test_is_done_with_it() {
    let (mut child, watch) = shell("sleep 3").spawn_within(Duration::from_secs(1)).expect("sh");
    drop(watch);
    assert!(child.wait().expect("it ends").success());
}
