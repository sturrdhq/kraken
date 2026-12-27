//! Lets `kraken lsp` go on as the new program after `kraken` was installed again.
//!
//! An editor starts the server once and keeps it for days. Without this, it shows the mistakes of the old compiler until
//! somebody restarts it.
//!
//! 1. While there is nothing else to do, the server looks every few seconds if its program file is another one.
//! 2. Then it starts the new program beside itself with `lsp --try`, and gives it everything that the editor sent: the
//!    texts of the open files too, because they can be newer than on the disk. If that works, and the new program would
//!    have told the editor the same about itself, the change is safe.
//! 3. The new program takes the place of the old one in the same process, with `lsp --continue`. The connection to the
//!    editor stays open, so no editor has to know about this. If it isn't safe, the server goes on as it is and says so.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError, TryLockError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use std::{env, mem, process};

/// How long the server waits for a message before it looks at its program file.
const LOOK_EVERY: Duration = Duration::from_secs(2);
/// The same while the new program is being tried.
const LOOK_SOON: Duration = Duration::from_millis(100);
/// The new program has to answer in this time. It is long, because the computer can be busy with something else.
const TRY_FOR: Duration = Duration::from_secs(120);

/// The options that the server gives to the new program. Nobody else needs them.
pub const TRY: &str = "--try";
pub const CONTINUE: &str = "--continue";
/// What the new program prints after `--try` if it can go on, or if the editor has to start it.
pub const CAN_CONTINUE: &str = "can continue";
pub const NEEDS_RESTART: &str = "needs a restart";

// ---- Messages from the editor ----

#[repr(C)]
struct PollFd {
    fd: i32,
    events: i16,
    revents: i16,
}

#[cfg(target_os = "macos")]
type PollCount = u32;
#[cfg(not(target_os = "macos"))]
type PollCount = std::ffi::c_ulong;

/// There is something to read.
const POLLIN: i16 = 1;

unsafe extern "C" {
    fn poll(files: *mut PollFd, count: PollCount, timeout: i32) -> i32;
}

/// Waits until there is something to read, or until the other side is gone. It takes nothing out.
fn wait_for(file: &File) {
    let mut wanted = PollFd { fd: file.as_raw_fd(), events: POLLIN, revents: 0 };
    // SAFETY: `wanted` is one valid `PollFd` for the whole call.
    while unsafe { poll(&raw mut wanted, 1, -1) } < 0 {
        if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            // Reading waits too. Only the change to a new program isn't possible then.
            return;
        }
    }
}

/// What the editor sent, but what isn't a whole message yet. Whoever has this can be sure that nobody else reads.
pub type Unread = Arc<Mutex<Vec<u8>>>;

/// Reads messages in a thread of its own, beginning with what an earlier program had left over. `send` gives false when
/// nobody wants more of them.
pub fn read_messages(left: Vec<u8>, most: usize, send: impl Fn(String) -> bool + Send + 'static) -> io::Result<Unread> {
    // Without the memory of `io::stdin`, where a new program couldn't find what was read already.
    let mut input = File::from(io::stdin().as_fd().try_clone_to_owned()?);
    let unread = Arc::new(Mutex::new(left));
    let shared = Arc::clone(&unread);
    thread::spawn(move || {
        let mut chunk = vec![0; 64 * 1024];
        loop {
            let mut unread = shared.lock().unwrap_or_else(PoisonError::into_inner);
            let missing = loop {
                match next_message(&mut unread, most) {
                    Ok(Next::Message(message)) => {
                        if !send(message) {
                            return;
                        }
                    }
                    Ok(Next::Missing(count)) => break count.min(chunk.len()),
                    Err(()) => return,
                }
            };
            drop(unread);
            wait_for(&input);
            let mut unread = shared.lock().unwrap_or_else(PoisonError::into_inner);
            match input.read(&mut chunk[..missing]) {
                Ok(0) => return,
                Ok(count) => unread.extend_from_slice(&chunk[..count]),
                Err(e) if matches!(e.kind(), io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock) => {}
                Err(_) => return,
            }
        }
    });
    Ok(unread)
}

#[derive(Debug, PartialEq, Eq)]
enum Next {
    Message(String),
    /// It isn't whole yet. No more than this many bytes should be read before looking again.
    Missing(usize),
}

/// Takes the first message out. An error if this can't be a message.
fn next_message(bytes: &mut Vec<u8>, most: usize) -> Result<Next, ()> {
    let mut length = None;
    let mut at = 0;
    loop {
        let Some(end) = bytes[at..].iter().position(|&b| b == b'\n') else {
            return if bytes.len() - at > most { Err(()) } else { Ok(Next::Missing(usize::MAX)) };
        };
        let line = String::from_utf8_lossy(&bytes[at..at + end]);
        let line = line.trim();
        at += end + 1;
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse::<usize>().ok();
        }
    }
    let length = length.filter(|&n| n <= most).ok_or(())?;
    if bytes.len() < at + length {
        // A large text would need up to twice the memory without this.
        let missing = at + length - bytes.len();
        bytes.reserve_exact(missing);
        return Ok(Next::Missing(missing));
    }
    let rest = bytes.split_off(at + length);
    let mut message = mem::replace(bytes, rest);
    message.drain(..at);
    String::from_utf8(message).map(Next::Message).map_err(|_| ())
}

// ---- What the new program gets ----

/// A file with everything that the new program needs to know. Only this user can read it, because the texts in it can be
/// private, and it is gone as soon as it was read.
struct Handover(PathBuf);

impl Handover {
    /// `state` is one line, and `unread` is what comes after it.
    fn new(state: &str, unread: &[u8]) -> io::Result<Handover> {
        let mut number = 0;
        loop {
            let path = env::temp_dir().join(format!("kraken-lsp-{}-{number}", process::id()));
            match OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path) {
                Ok(mut file) => {
                    let handover = Handover(path);
                    file.write_all(state.as_bytes())?;
                    file.write_all(b"\n")?;
                    file.write_all(unread)?;
                    return Ok(handover);
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists && number < 100 => number += 1,
                Err(e) => return Err(e),
            }
        }
    }
}

impl Drop for Handover {
    fn drop(&mut self) {
        _ = fs::remove_file(&self.0);
    }
}

/// The state in such a file, and what is unread. The file is gone after this.
pub fn read_handover(path: &Path) -> io::Result<(String, Vec<u8>)> {
    let bytes = fs::read(path);
    _ = fs::remove_file(path);
    let mut bytes = bytes?;
    let end = bytes.iter().position(|&b| b == b'\n').ok_or(io::ErrorKind::InvalidData)?;
    let unread = bytes.split_off(end + 1);
    bytes.pop();
    let state = String::from_utf8(bytes).map_err(|_| io::ErrorKind::InvalidData)?;
    Ok((state, unread))
}

// ---- The program file ----

/// What tells one program file from another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    device: u64,
    number: u64,
    size: u64,
    changed: (i64, i64),
}

impl Stamp {
    fn of(path: &Path) -> Option<Stamp> {
        let file = fs::metadata(path).ok()?;
        Some(Stamp { device: file.dev(), number: file.ino(), size: file.size(), changed: (file.mtime(), file.mtime_nsec()) })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Trial {
    /// The new program can go on.
    Works,
    /// It runs, but only the editor can start it.
    NeedsRestart,
    Broken,
}

const RESTART: &str = "Kraken was installed again. Restart the language server or the editor to use the new version here.";

/// What the server should do after a look at its program file.
#[derive(Debug, PartialEq, Eq)]
pub enum News {
    Nothing,
    /// Let the new program go on, with [`Updates::go_on`].
    Ready,
    /// Show this in the editor, once.
    Tell(String),
}

pub struct Updates {
    program: PathBuf,
    running: Option<Stamp>,
    /// The file at the last look. While it is still being copied, it is another one at each look.
    seen: Option<Stamp>,
    /// The file that was tried last, and what came out.
    tried: Option<(Stamp, Trial)>,
    trying: Option<(Stamp, JoinHandle<Trial>)>,
}

impl Updates {
    pub fn new() -> Updates {
        // On Linux, this path is only right as long as the file is there, so nobody can ask later.
        Updates::of(env::current_exe().unwrap_or_default())
    }

    fn of(program: PathBuf) -> Updates {
        let running = Stamp::of(&program);
        Updates { program, running, seen: running, tried: None, trying: None }
    }

    /// How long to wait for a message before the next look.
    pub fn wait(&self) -> Duration {
        if self.trying.is_some() { LOOK_SOON } else { LOOK_EVERY }
    }

    /// Looks if there is another program. `state` is what it would get, or None if it can't go on now.
    pub fn look(&mut self, state: impl FnOnce() -> Option<String>) -> News {
        if let Some((stamp, trial)) = self.trying.take_if(|(_, trial)| trial.is_finished()) {
            let found = trial.join().unwrap_or(Trial::Broken);
            self.tried = Some((stamp, found));
            match found {
                Trial::Works => {}
                Trial::NeedsRestart => return News::Tell(RESTART.to_string()),
                Trial::Broken => return self.is_broken(),
            }
        }
        let now = Stamp::of(&self.program);
        let is_new = mem::replace(&mut self.seen, now) == now && now != self.running;
        let Some(now) = now.filter(|_| is_new && self.trying.is_none()) else {
            return News::Nothing;
        };
        match self.tried {
            Some((stamp, trial)) if stamp == now => match trial {
                Trial::Works => News::Ready,
                _ => News::Nothing,
            },
            _ => {
                let Some(state) = state() else {
                    return News::Nothing;
                };
                let Ok(handover) = Handover::new(&state, &[]) else {
                    return self.needs_restart(now);
                };
                let program = self.program.clone();
                self.trying = Some((now, thread::spawn(move || try_out(&program, &handover))));
                News::Nothing
            }
        }
    }

    fn is_broken(&self) -> News {
        let program = self.program.display();
        News::Tell(format!("`{program}` was installed again, but it doesn't run. The editor still uses the version from before."))
    }

    fn needs_restart(&mut self, stamp: Stamp) -> News {
        self.tried = Some((stamp, Trial::NeedsRestart));
        News::Tell(RESTART.to_string())
    }

    /// Puts the new program in the place of this one. It only comes back if that wasn't possible. `is_idle` is asked
    /// when nothing more can come in, and has to be false if there is a message that nobody has answered.
    pub fn go_on(&mut self, state: &str, unread: &Unread, is_idle: impl FnOnce() -> bool) -> News {
        let unread = match unread.try_lock() {
            Ok(unread) => unread,
            Err(TryLockError::Poisoned(unread)) => unread.into_inner(),
            // A message is just coming in.
            Err(TryLockError::WouldBlock) => return News::Nothing,
        };
        if !is_idle() {
            return News::Nothing;
        }
        if let Ok(handover) = Handover::new(state, &unread) {
            _ = Command::new(&self.program).args(["lsp", CONTINUE]).arg(&handover.0).exec();
        }
        // Still here, although the new program was fine a moment ago.
        self.tried.map_or(News::Nothing, |(stamp, _)| self.needs_restart(stamp))
    }
}

/// Starts the new program beside this one, and lets it read what it would get.
fn try_out(program: &Path, handover: &Handover) -> Trial {
    let said = answer(Command::new(program).args(["lsp", TRY]).arg(&handover.0));
    match said.as_deref().map(str::trim) {
        Some(CAN_CONTINUE) => Trial::Works,
        Some(NEEDS_RESTART) => Trial::NeedsRestart,
        // An older version doesn't know `--try`.
        _ if answer(Command::new(program).arg("--version")).is_some() => Trial::NeedsRestart,
        _ => Trial::Broken,
    }
}

/// What a program prints. None if it can't run, takes too long, or ends with an error.
fn answer(command: &mut Command) -> Option<String> {
    let command = command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = command.spawn().ok()?;
    let start = Instant::now();
    // What it prints is a few words, so they always fit into the pipe.
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if start.elapsed() < TRY_FOR => thread::sleep(Duration::from_millis(20)),
            _ => {
                _ = child.kill();
                _ = child.wait();
                return None;
            }
        }
    };
    let mut said = String::new();
    child.stdout.take()?.read_to_string(&mut said).ok()?;
    status.success().then_some(said)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOST: usize = 1000;

    fn message(text: &str) -> Vec<u8> {
        format!("Content-Length: {}\r\n\r\n{text}", text.len()).into_bytes()
    }

    /// The bytes can come in any pieces, and what is over stays for the next message.
    #[test]
    fn messages_in_pieces() {
        let all = [message("{\"a\":\"ü\"}"), message(""), message("[]")].concat();
        for cut in 0..=all.len() {
            let mut bytes = Vec::new();
            let mut found = Vec::new();
            for piece in [&all[..cut], &all[cut..]] {
                bytes.extend_from_slice(piece);
                while let Next::Message(text) = next_message(&mut bytes, MOST).expect("a message") {
                    found.push(text);
                }
            }
            assert_eq!(found, ["{\"a\":\"ü\"}", "", "[]"], "cut at {cut}");
            assert!(bytes.is_empty());
        }
    }

    #[test]
    fn headers() {
        let read = |text: &str| next_message(&mut text.as_bytes().to_vec(), MOST);
        assert_eq!(read("content-length:2\nContent-Type: x\n\n{}"), Ok(Next::Message("{}".to_string())));
        assert_eq!(read("Content-Length: 2\r\n"), Ok(Next::Missing(usize::MAX)));
        assert_eq!(read("Content-Length: 7\r\n\r\n{"), Ok(Next::Missing(6)));
        assert_eq!(read("Content-Length: 1001\r\n\r\n{"), Err(()));
        assert_eq!(read("Content-Length: x\r\n\r\n{}"), Err(()));
        assert_eq!(read("\r\n{}"), Err(()));
        assert_eq!(read(&"x".repeat(MOST + 1)), Err(()));
        assert_eq!(next_message(&mut b"Content-Length: 1\r\n\r\n\xff".to_vec(), MOST), Err(()));
    }

    /// Texts that aren't saved are private, and they don't stay on the disk.
    #[test]
    fn a_handover_is_private_and_read_once() {
        let handover = Handover::new("{\"open\":[]}", b"Content-Le\n\xc3").expect("writes the file");
        let mode = fs::metadata(&handover.0).expect("is there").mode();
        assert_eq!(mode & 0o777, 0o600);
        let read = read_handover(&handover.0).expect("reads the file");
        assert_eq!(read, ("{\"open\":[]}".to_string(), b"Content-Le\n\xc3".to_vec()));
        assert!(!handover.0.exists());
        assert!(read_handover(&handover.0).is_err());

        let path = Handover::new("", b"").expect("writes the file").0.clone();
        assert!(!path.exists());
    }

    /// What the server does after each installation. A script stands for the new program.
    #[test]
    fn news() {
        let folder = env::temp_dir().join(format!("kraken_news_{}", process::id()));
        fs::create_dir_all(&folder).expect("creates the folder");
        let program = folder.join("kraken");
        let install = |text: &str| {
            let new = folder.join("kraken.new");
            let mut file = OpenOptions::new().write(true).create_new(true).mode(0o755).open(&new).expect("a new file");
            file.write_all(text.as_bytes()).expect("writes the file");
            drop(file);
            fs::rename(new, &program).expect("replaces the program");
        };
        let state = || Some("{}".to_string());
        install("first");
        let mut updates = Updates::of(program.clone());
        assert_eq!(updates.look(|| panic!("nothing is new")), News::Nothing);
        for (text, want) in [
            ("#!/bin/sh\necho 'can continue'", News::Ready),
            ("#!/bin/sh\necho 'needs a restart'", News::Tell(RESTART.to_string())),
            // An older version: only `--version` works.
            ("#!/bin/sh\n[ \"$1\" = --version ]", News::Tell(RESTART.to_string())),
            ("#!/bin/sh\nexit 1", updates.is_broken()),
            ("half a file", updates.is_broken()),
        ] {
            install(text);
            // It could still be written.
            assert_eq!(updates.look(|| panic!("too early")), News::Nothing, "{text}");
            // Maybe the editor isn't ready yet.
            assert_eq!(updates.look(|| None), News::Nothing, "{text}");
            assert_eq!(updates.look(state), News::Nothing, "{text}");
            assert_eq!(updates.wait(), LOOK_SOON);
            while !updates.trying.as_ref().expect("a trial").1.is_finished() {
                thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(updates.look(state), want, "{text}");
            // Nobody has to read the same warning twice.
            let again = if want == News::Ready { News::Ready } else { News::Nothing };
            assert_eq!(updates.look(|| panic!("tried already")), again, "{text}");
        }
        fs::remove_dir_all(&folder).expect("removes the folder");
        assert_eq!(updates.look(state), News::Nothing);
        assert_eq!(updates.look(state), News::Nothing);
    }
}
