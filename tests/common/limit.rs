//! A time limit for the programs that tests start. Without one, a program that hangs would stop the whole `cargo test`,
//! and nobody would see which test it was.

// Not every test needs all of it.
#![allow(dead_code)]

use std::io::{self, Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// How long a program can run if the test says nothing else. That is a lot, so that no test fails on a busy computer.
pub const LIMIT: Duration = Duration::from_secs(600);

/// How long to wait for the end of a program that was stopped.
const AFTER_STOP: Duration = Duration::from_secs(5);

/// How many bytes of each output a message shows, from the end.
const SHOWN: usize = 4000;

/// A program that isn't stopped any more when this is dropped.
pub struct Watch {
    _end: Sender<()>,
}

pub trait InTime {
    /// Like `output`, but a program that runs for longer than `LIMIT` is stopped, and the test fails.
    fn output_in_time(&mut self) -> io::Result<Output>;

    /// The same with another limit, and with something to read for the program.
    fn output_within(&mut self, limit: Duration, input: &[u8]) -> io::Result<Output>;

    /// Like `spawn`, for a test that talks to the program while it runs. After the limit, the program is stopped, so the
    /// test reads the end of its output and fails.
    fn spawn_within(&mut self, limit: Duration) -> io::Result<(Child, Watch)>;
}

impl InTime for Command {
    fn output_in_time(&mut self) -> io::Result<Output> {
        self.output_within(LIMIT, b"")
    }

    fn output_within(&mut self, limit: Duration, input: &[u8]) -> io::Result<Output> {
        self.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = self.process_group(0).spawn()?;
        let start = Instant::now();
        let program = child.id();
        // A program can end before it has read everything. That is no mistake here.
        let (mut stdin, input) = (child.stdin.take().expect("a pipe"), input.to_vec());
        thread::spawn(move || drop(stdin.write_all(&input)));

        // Each of the three says when it is over, and the program itself also how. Something that it has started can write
        // for longer than it runs.
        let (over, events) = mpsc::channel();
        let stdout = read_all(child.stdout.take().expect("a pipe"), over.clone());
        let stderr = read_all(child.stderr.take().expect("a pipe"), over.clone());
        thread::spawn(move || over.send(Some(child.wait())));
        let (mut left, mut status) = (3, None);
        let mut are_over = |end: Instant| {
            while left > 0
                && let Ok(event) = events.recv_timeout(end.saturating_duration_since(Instant::now()))
            {
                left -= 1;
                status = event.or(status.take());
            }
            left == 0
        };

        let in_time = are_over(start + limit);
        let ran = start.elapsed();
        if !in_time {
            stop(program);
            are_over(Instant::now() + AFTER_STOP);
        }
        let taken = |bytes: &Mutex<Vec<u8>>| std::mem::take(&mut *bytes.lock().expect("reading doesn't panic"));
        let (stdout, stderr) = (taken(&stdout), taken(&stderr));
        if !in_time {
            panic!("{}\n{}{}", too_long(self, ran), shown("output", &stdout), shown("errors", &stderr));
        }
        Ok(Output { status: status.expect("the program has ended")?, stdout, stderr })
    }

    fn spawn_within(&mut self, limit: Duration) -> io::Result<(Child, Watch)> {
        let child = self.process_group(0).spawn()?;
        let program = child.id();
        let message = too_long(self, limit);
        let (end, ended) = mpsc::channel();
        thread::spawn(move || {
            if ended.recv_timeout(limit) == Err(RecvTimeoutError::Timeout) {
                // The test shows this when it fails.
                eprintln!("{message}");
                stop(program);
            }
        });
        Ok((child, Watch { _end: end }))
    }
}

/// Reads in a thread of its own. What is there already can be used before the end.
fn read_all<T>(mut from: impl Read + Send + 'static, over: Sender<Option<T>>) -> Arc<Mutex<Vec<u8>>>
where
    T: Send + 'static,
{
    let all = Arc::new(Mutex::new(Vec::new()));
    let to = all.clone();
    thread::spawn(move || {
        let mut part = vec![0; 1 << 16];
        while let Ok(size @ 1..) = from.read(&mut part) {
            to.lock().expect("nobody panics with it").extend(&part[..size]);
        }
        over.send(None)
    });
    all
}

/// Stops a program and everything it has started. Most of that is in its group. What `std/exec` starts has a group of its
/// own.
fn stop(program: u32) {
    let ps = Command::new("ps").args(["-Ao", "pid=,ppid="]).output();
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
    let _ = Command::new("sh").args(["-c", &kill]).output();
}

fn too_long(command: &Command, ran: Duration) -> String {
    format!("a program was stopped, because it was still running after {:.0?}: {command:?}", ran)
}

fn shown(name: &str, bytes: &[u8]) -> String {
    let start = bytes.len().saturating_sub(SHOWN);
    let cut = if start > 0 { ", only the end" } else { "" };
    format!("--- its {name}, {} bytes{cut} ---\n{}\n", bytes.len(), String::from_utf8_lossy(&bytes[start..]))
}
