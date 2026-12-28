//! A time limit for the programs that tests start. Without one, a program that hangs would stop the whole `cargo test`,
//! and nobody would see which test it was.

// Not every test needs all of it.
#![allow(dead_code)]

use std::io::{self, Write};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

/// How long a program can run if the test says nothing else. That is a lot, so that no test fails on a busy computer.
pub const LIMIT: Duration = Duration::from_secs(600);

/// How long to wait until a new program can be started, see `start`.
const BUSY: Duration = Duration::from_secs(10);

/// How long to wait for the end of a program that was stopped.
const AFTER_STOP: Duration = Duration::from_secs(5);

/// A program that writes more than this is in an endless loop. It would fill the memory long before the limit.
const MOST: usize = 1 << 28;

/// How many bytes of each output a message shows, from the end.
const SHOWN: usize = 4000;

/// One program starts at a time. A Mac can't make a pipe that is closed in other programs from the first moment on. So
/// a program that another thread starts in that moment has it open too, and the output of the first one only ends when
/// both have ended.
static STARTS: Mutex<()> = Mutex::new(());

/// While this is there, the program has a limit. Drop it soon after the program has ended, because then its number can
/// belong to another program.
pub struct Watch {
    _end: Sender<()>,
    _guard: Guard,
}

pub trait InTime {
    /// Like `output`, but a program that runs for longer than `LIMIT` or writes without an end is stopped, and the test
    /// fails. It can't have an input or output of its own.
    fn output_in_time(&mut self) -> io::Result<Output>;

    /// The same with another limit, and with something to read for the program.
    fn output_within(&mut self, limit: Duration, input: &[u8]) -> io::Result<Output>;

    /// Like `spawn`, for a test that talks to the program while it runs. After the limit, the program is stopped, so
    /// the test reads the end of its output and fails. Give a program that reads an input of its own: from a terminal,
    /// the system doesn't let it read.
    fn spawn_within(&mut self, limit: Duration) -> io::Result<(Child, Watch)>;
}

impl InTime for Command {
    fn output_in_time(&mut self) -> io::Result<Output> {
        self.output_within(LIMIT, b"")
    }

    fn output_within(&mut self, limit: Duration, input: &[u8]) -> io::Result<Output> {
        self.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let (mut child, guard) = start(self)?;
        let start = Instant::now();
        // A program can end before it has read everything. That is no mistake here.
        let (mut stdin, input) = (child.stdin.take().expect("a pipe"), input.to_vec());
        thread::spawn(move || drop(stdin.write_all(&input)));

        // First both outputs, because something that the program has started can write for longer than it runs. Until
        // the program is stopped, nobody waits for it: after that, its number can belong to another one.
        let (over, events) = mpsc::channel();
        let stdout = read_all(child.stdout.take().expect("a pipe"), over.clone());
        let stderr = read_all(child.stderr.take().expect("a pipe"), over);
        let mut left = 2;
        let mut read_until = |end: Instant| {
            while left > 0 {
                match events.recv_timeout(end.saturating_duration_since(Instant::now())) {
                    Ok(Read::All) => left -= 1,
                    Ok(Read::TooMuch) => return Some(Problem::TooMuch),
                    Err(_) => return Some(Problem::TooLong),
                }
            }
            None
        };
        let mut problem = read_until(start + limit);
        let mut status = None;
        let mut pause = Duration::from_micros(100);
        while problem.is_none() && status.is_none() {
            status = child.try_wait()?;
            if status.is_none() {
                problem = (start.elapsed() >= limit).then_some(Problem::TooLong);
                thread::sleep(pause);
                pause = (2 * pause).min(Duration::from_millis(20));
            }
        }

        let ran = start.elapsed();
        if matches!(problem, Some(Problem::TooLong)) && has_ended(child.id()) {
            problem = Some(Problem::OutputOpen);
        }
        if problem.is_some() {
            stop(child.id());
            // `stop` needs two other programs. If the system can't start any more, this one still ends.
            let _ = child.kill();
            read_until(Instant::now() + AFTER_STOP);
            child.wait()?;
        }
        drop(guard);
        let taken = |bytes: &Mutex<Vec<u8>>| std::mem::take(&mut *bytes.lock().expect("reading doesn't panic"));
        let (stdout, stderr) = (taken(&stdout), taken(&stderr));
        if let Some(problem) = problem {
            let (output, errors) = (shown("output", &stdout), shown("errors", &stderr));
            panic!("{}\n{output}{errors}", message(self, &problem, ran));
        }
        Ok(Output { status: status.expect("the program has ended"), stdout, stderr })
    }

    fn spawn_within(&mut self, limit: Duration) -> io::Result<(Child, Watch)> {
        let (child, guard) = start(self)?;
        let program = child.id();
        let message = [Problem::TooLong, Problem::NotDone].map(|problem| message(self, &problem, limit));
        let (end, ended) = mpsc::channel();
        thread::spawn(move || {
            if ended.recv_timeout(limit) == Err(RecvTimeoutError::Timeout) {
                // The test shows this when it fails.
                eprintln!("{}", message[usize::from(has_ended(program))]);
                stop(program);
            }
        });
        Ok((child, Watch { _end: end, _guard: guard }))
    }
}

/// Why a program was stopped.
enum Problem {
    TooLong,
    /// The program itself has ended, but its output has not: something that it has started still has it open, or a
    /// program that the test has started.
    OutputOpen,
    /// The program itself has ended, but the test still has its `Watch`. Only the test knows what it waits for.
    NotDone,
    TooMuch,
}

/// What a thread says when it reads no more.
enum Read {
    All,
    TooMuch,
}

/// Starts a program in a group of its own, so that everything in it can be stopped at once.
///
/// Linux refuses that with "Text file busy" while anything has the program open for writing. The test itself has closed
/// it. But if another test started clang while it was open, that process has it too, until clang begins a moment later.
/// So this tries again, as `go test` does.
fn start(command: &mut Command) -> io::Result<(Child, Guard)> {
    command.process_group(0);
    shell();
    let start = Instant::now();
    loop {
        let one = STARTS.lock().unwrap_or_else(PoisonError::into_inner);
        let started = command.spawn();
        drop(one);
        match started {
            Err(err) if err.kind() == io::ErrorKind::ExecutableFileBusy && start.elapsed() < BUSY => {
                thread::sleep(Duration::from_millis(1));
            }
            Err(err) => return Err(err),
            Ok(child) => {
                let guard = Guard::of(child.id());
                return Ok((child, guard));
            }
        }
    }
}

/// While this is there, the program is stopped when the whole test run ends, for example after Ctrl+C. That doesn't
/// reach the program itself, because it is in another group.
struct Guard {
    program: u32,
}

impl Guard {
    fn of(program: u32) -> Self {
        tell(&format!("start {program}\n"));
        Self { program }
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        tell(&format!("end {}\n", self.program));
    }
}

/// Tells a shell which programs are running. There is one for the whole test run. When that ends in any way, the shell
/// can't read any more, and stops the ones that are left. If the shell is gone, only that is missing, and no test
/// fails.
fn tell(line: &str) {
    let mut shell = shell().lock().unwrap_or_else(PoisonError::into_inner);
    let _ = shell.stdin.as_mut().expect("a pipe").write_all(line.as_bytes());
}

/// It runs until the end, so it must not have the output of any program open, see `STARTS`. That is why it starts
/// before the first one. A test can also start programs without this file, so on a Mac it closes what it got from them.
fn shell() -> &'static Mutex<Child> {
    static SHELL: OnceLock<Mutex<Child>> = OnceLock::new();
    SHELL.get_or_init(|| {
        let mut shell = Command::new("sh");
        let close = if cfg!(target_os = "macos") { CLOSE_THE_REST } else { "" };
        shell.args(["-c", &format!("{close}{STOP_THE_REST}")]);
        shell.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
        let _one = STARTS.lock().unwrap_or_else(PoisonError::into_inner);
        Mutex::new(shell.process_group(0).spawn().expect("sh"))
    })
}

const CLOSE_THE_REST: &str = "
for file in /dev/fd/*; do
    number=${file##*/}
    [ $number -le 2 ] || eval \"exec $number>&-\"
done
";

const STOP_THE_REST: &str = "
all=
while read -r what id; do
    if [ $what = start ]; then
        all=\"$all $id\"
    else
        left=
        for one in $all; do
            [ $one = $id ] || left=\"$left $one\"
        done
        all=$left
    fi
done
for one in $all; do
    kill -s KILL -- -$one
done
";

/// Reads in a thread of its own. What is there already can be used before the end.
fn read_all(mut from: impl io::Read + Send + 'static, over: Sender<Read>) -> Arc<Mutex<Vec<u8>>> {
    let all = Arc::new(Mutex::new(Vec::new()));
    let to = all.clone();
    thread::spawn(move || {
        let mut part = vec![0; 1 << 16];
        while let Ok(size @ 1..) = from.read(&mut part) {
            let mut all = to.lock().expect("nobody panics with it");
            all.extend(&part[..size]);
            if all.len() > MOST {
                return over.send(Read::TooMuch);
            }
        }
        over.send(Read::All)
    });
    all
}

/// Stops a program and everything it has started. Most of that is in its group. What `std/exec` starts has a group of
/// its own, and is found because the program is its parent. If that parent has ended already, nothing finds it any
/// more, and it goes on.
fn stop(program: u32) {
    let ps = answer(Command::new("ps").args(["-Ao", "pid=,ppid="]));
    let text = ps.map(|out| String::from_utf8_lossy(&out.stdout).into_owned()).unwrap_or_default();
    let number = |word: Option<&str>| word.and_then(|word| word.parse::<u32>().ok());
    let mut all = vec![program];
    let mut at = 0;
    while at < all.len() {
        for line in text.lines() {
            let mut words = line.split_whitespace();
            if let (Some(id), Some(parent)) = (number(words.next()), number(words.next()))
                && parent == all[at]
            {
                all.push(id);
            }
        }
        at += 1;
    }
    // The shell has its own `kill`. Small Linux systems have no other one.
    let ids: Vec<String> = all.iter().map(u32::to_string).collect();
    let kill = format!("kill -s KILL -- -{program} {}", ids.join(" "));
    let _ = answer(Command::new("sh").args(["-c", &kill]));
}

/// Like `output`, for the short programs of this file, see `STARTS`.
fn answer(command: &mut Command) -> io::Result<Output> {
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let one = STARTS.lock().unwrap_or_else(PoisonError::into_inner);
    let started = command.spawn();
    drop(one);
    started?.wait_with_output()
}

/// Whether the program has ended, and nobody has waited for it yet.
fn has_ended(program: u32) -> bool {
    let ps = answer(Command::new("ps").args(["-o", "stat=", "-p", &program.to_string()]));
    ps.is_ok_and(|out| out.stdout.trim_ascii().starts_with(b"Z"))
}

fn message(command: &Command, problem: &Problem, ran: Duration) -> String {
    let what = match problem {
        Problem::TooLong => "a program was stopped, because it was still running",
        Problem::OutputOpen => "a program has ended, but something else still had its output open",
        Problem::NotDone => "a program has ended, but the test was not done with it",
        Problem::TooMuch => "a program was stopped, because it had written too much, more than 256 MB,",
    };
    format!("{what} after {ran:.0?}: {command:?}")
}

fn shown(name: &str, bytes: &[u8]) -> String {
    let start = bytes.len().saturating_sub(SHOWN);
    let cut = if start > 0 { ", only the end" } else { "" };
    format!("--- its {name}, {} bytes{cut} ---\n{}\n", bytes.len(), String::from_utf8_lossy(&bytes[start..]))
}
