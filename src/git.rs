//! Gets the files of a library with the user's own `git`.
//!
//! Only its commands for reading are used: no clone, no checkout, no archive. So nothing that a repository says can run
//! a program here, and nothing is written except packs in a folder that is deleted afterwards. The user's keys and
//! helpers for passwords work as always.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crate::versions::{Address, Version};

/// Why there is no library.
#[derive(Debug, PartialEq)]
pub enum Problem {
    /// The server answered, and has no such version.
    NoTag,
    Other(String),
}

impl From<String> for Problem {
    fn from(message: String) -> Problem {
        Problem::Other(message)
    }
}

/// Why a call of git gave nothing.
#[derive(Debug, PartialEq)]
struct Failed {
    why: String,
    /// Git ended with an error by itself. Otherwise it was stopped, or didn't start.
    is_from_git: bool,
}

impl From<Failed> for String {
    fn from(failed: Failed) -> String {
        failed.why
    }
}

/// A file or folder in a commit.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub path: String,
    pub kind: Kind,
    /// The name that git has for the content.
    id: String,
    /// Its content is not in this pack, because it is too large for that. See `unpack`.
    pub is_left_out: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Folder,
    /// With its length.
    File(u64),
    Link,
    /// Another repository, which isn't part of this one.
    Submodule,
    /// Something that git can't have, such as a pipe.
    Other,
}

impl Entry {
    /// One that doesn't come from git.
    pub fn new(path: String, kind: Kind) -> Entry {
        Entry { path, kind, id: String::new(), is_left_out: false }
    }
}

/// How long git can say nothing, and how long it can take in all.
const SILENT: Duration = Duration::from_secs(60);
const LONGEST: Duration = Duration::from_secs(600);
/// The most that one download can write.
const MAX_DOWNLOAD: u64 = 200_000_000;
/// The most files and folders that a commit can have in the places that count, and the most text for their names.
pub const MAX_ENTRIES: usize = 20_000;
const MAX_NAMES: usize = 10_000_000;

/// One version of a library, in a repository without files that has only this commit.
pub struct Fetched<'a> {
    folder: &'a Path,
    pub commit: String,
    /// Large files can be missing.
    is_partial: bool,
}

/// Git finds nothing in a web page either, and that is no error.
const NOTHING: &str = "the server shows no repository there, or an empty one";

/// The tags of a repository that are versions.
pub fn versions(address: &Address, folder: &Path) -> Result<Vec<Version>, Problem> {
    let mut git = command(folder);
    git.args(["ls-remote", "--quiet", "--", &address.url(), "HEAD", "refs/heads/*", "refs/tags/v*"]);
    let said = ask(git, folder, MAX_NAMES).map_err(|failed| cannot(address, None, &failed.why))?;
    if said.is_empty() {
        return Err(cannot(address, None, NOTHING));
    }
    let lines = String::from_utf8_lossy(&said).into_owned();
    let tags = lines.lines().filter_map(|line| line.split_once("\trefs/tags/v")).map(|(_, tag)| tag);
    let mut found: Vec<Version> = tags.filter_map(Version::parse).collect();
    found.sort();
    Ok(found)
}

/// Downloads the commit of a tag such as `v1.4.0` into `folder`, which has to be new.
pub fn fetch<'a>(address: &Address, version: &Version, folder: &'a Path) -> Result<Fetched<'a>, Problem> {
    let failed = |failed: Failed| cannot(address, Some(version), &failed.why);
    let wrong = |why: &str| cannot(address, Some(version), why);
    empty_repository(folder).map_err(failed)?;
    // With `refs/tags/`, a branch with this name doesn't count.
    let tag = format!("refs/tags/v{version}");
    let mut fetch = command(folder);
    fetch.args(["fetch", "--progress", "--depth=1", "--no-tags", "--no-recurse-submodules", "--", &address.url(), &tag]);
    if let Err(why) = ask(fetch, folder, 1000) {
        // A server that says nothing would hold this up for the same time again.
        if !why.is_from_git {
            return Err(failed(why));
        }
        // Only the server itself can say that there is no such tag. If it shows nothing at all, it can be a web page.
        // All versions are asked for, because a repository can have tags and no branch.
        let mut names = command(folder);
        names.args(["ls-remote", "--quiet", "--", &address.url(), "HEAD", "refs/heads/*", "refs/tags/v*"]);
        return Err(match ask(names, folder, MAX_NAMES) {
            Ok(names) if names.is_empty() => wrong(NOTHING),
            Ok(names) if !String::from_utf8_lossy(&names).lines().any(|line| line.ends_with(&format!("\t{tag}"))) => Problem::NoTag,
            _ => failed(why),
        });
    }
    let commit = commit_of(folder, "FETCH_HEAD").ok_or_else(|| wrong("its tag doesn't lead to a commit"))?;
    Ok(Fetched { folder, commit, is_partial: false })
}

fn empty_repository(folder: &Path) -> Result<(), Failed> {
    // This format is the only one that the big servers have.
    let mut init = command(folder);
    init.args(["init", "--quiet", "--bare", "--template=", "--object-format=sha1", "--"]).arg(folder);
    run(init, folder, &[], 1000).map(|_| ())
}

/// The commit that a tag leads to. That can be another tag, which leads to the commit.
fn commit_of(folder: &Path, tag: &str) -> Option<String> {
    let mut parse = command(folder);
    parse.args(["rev-parse", "--quiet", "--verify", "--end-of-options", &format!("{tag}^{{commit}}")]);
    let commit = String::from_utf8_lossy(&run(parse, folder, &[], 1000).ok()?).trim().to_string();
    is_commit(&commit).then_some(commit)
}

/// The same for a commit that somebody else has downloaded: `tag` is what the tag leads to, and `pack` has everything, maybe
/// without the content of large files. Nothing uses the network.
pub fn unpack<'a>(pack: &[u8], tag: &str, folder: &'a Path) -> Result<Fetched<'a>, String> {
    empty_repository(folder)?;
    let mut index = command(folder);
    index.args(["index-pack", "--stdin"]);
    run(index, folder, pack, 1000)?;
    let commit = commit_of(folder, tag).ok_or("its tag doesn't lead to a commit")?;
    Ok(Fetched { folder, commit, is_partial: true })
}

/// Forty digits, as in `kraken.lock`.
pub fn is_commit(text: &str) -> bool {
    text.len() == 40 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

impl Fetched<'_> {
    /// The files and folders at the top of the commit, or everything below one of its folders.
    pub fn entries(&self, below: Option<&str>) -> Result<Vec<Entry>, String> {
        self.list(below.is_some(), below.map(|below| format!("{below}/")))
    }

    /// All files of the commit whose content is not in the pack.
    pub fn left_out(&self) -> Result<Vec<String>, String> {
        let all = self.list(true, None)?;
        Ok(all.into_iter().filter(|entry| entry.is_left_out).map(|entry| entry.path).collect())
    }

    fn list(&self, with_folders: bool, below: Option<String>) -> Result<Vec<Entry>, String> {
        let mut git = command(self.folder);
        git.args(["ls-tree", "-z", "-l", "--full-tree"]);
        if with_folders {
            git.args(["-r", "-t"]);
        }
        git.arg(&self.commit).args(below.as_ref().map(|below| ["--", below]).into_iter().flatten());
        let said = run(git, self.folder, &[], MAX_NAMES)?;
        let mut found = Vec::new();
        for line in said.split(|&b| b == 0).filter(|line| !line.is_empty()) {
            let text = std::str::from_utf8(line).map_err(|_| "it has a name with other signs than letters, digits, `_`, `-` and `.`")?;
            let (about, path) = text.split_once('\t').ok_or("git gave a list that can't be read")?;
            let about: Vec<&str> = about.split_ascii_whitespace().collect();
            let &[mode, kind, id, length] = &about[..] else {
                return Err("git gave a list that can't be read".to_string());
            };
            let is_left_out = self.is_partial && kind == "blob" && length == "BAD";
            let kind = match (mode, kind) {
                (_, "tree") => Kind::Folder,
                ("120000", _) => Kind::Link,
                (_, "commit") => Kind::Submodule,
                _ if is_left_out => Kind::File(0),
                _ => Kind::File(length.parse().map_err(|_| "git gave a list that can't be read")?),
            };
            // `src/` itself is in the list too.
            if below.as_ref().is_none_or(|below| path.starts_with(&below[..])) {
                found.push(Entry { path: path.to_string(), kind, id: id.to_string(), is_left_out });
            }
        }
        if found.len() > MAX_ENTRIES {
            return Err(format!("it has more than {MAX_ENTRIES} files and folders"));
        }
        // Git itself never makes such a commit.
        let mut paths = HashSet::new();
        if let Some(twice) = found.iter().find(|entry| !paths.insert(&entry.path)) {
            return Err(format!("it has `{}` twice", twice.path.escape_debug()));
        }
        Ok(found)
    }

    /// The contents of these files, in the same order. The caller has added up their lengths before. Nothing for one that is
    /// left out.
    pub fn read(&self, files: &[&Entry]) -> Result<Vec<Vec<u8>>, String> {
        let length = |entry: &&Entry| if let Kind::File(length) = entry.kind { length as usize } else { 0 };
        let all: usize = files.iter().map(length).sum();
        let mut git = command(self.folder);
        git.args(["cat-file", "--batch"]);
        let asked: String = files.iter().filter(|entry| !entry.is_left_out).map(|entry| format!("{}\n", entry.id)).collect();
        let said = run(git, self.folder, asked.as_bytes(), all + files.len() * 100)?;
        let mut rest = &said[..];
        let mut found = Vec::new();
        for entry in files {
            if entry.is_left_out {
                found.push(Vec::new());
                continue;
            }
            let start = format!("{} blob {}\n", entry.id, length(entry));
            let content = rest.strip_prefix(start.as_bytes()).filter(|rest| rest.get(length(entry)) == Some(&b'\n'));
            let content = content.ok_or_else(|| format!("git gave something else for `{}`", entry.path))?;
            found.push(content[..length(entry)].to_vec());
            rest = &content[length(entry) + 1..];
        }
        Ok(found)
    }
}

fn cannot(address: &Address, version: Option<&Version>, why: &str) -> Problem {
    let library = version.map_or(address.to_string(), |version| format!("{address} {version}"));
    // Servers don't say if a repository is private or not there, so git wants to ask for a name.
    if address.ssh_user.is_none() && why.contains("terminal prompts disabled") {
        let private = format!("for a private one, write `ssh://git@{address}`");
        return Problem::Other(format!("could not get {library}: nobody can read a repository there without a password ({private})"));
    }
    Problem::Other(format!("could not get {library}: {why}"))
}

/// What git says about the repository of the user that this folder is in. None after an error, or if it says nothing.
pub fn own(folder: &Path, args: &[&str]) -> Option<String> {
    let said = quiet().args(args).current_dir(folder).stdin(Stdio::null()).output().ok()?;
    Some(String::from_utf8_lossy(&said.stdout).trim().to_string()).filter(|text| said.status.success() && !text.is_empty())
}

/// `git` for a folder of its own.
fn command(folder: &Path) -> Command {
    let mut git = quiet();
    for setting in ["core.hooksPath=/dev/null", "gc.auto=0", "maintenance.auto=false", "fetch.unpackLimit=1", "fetch.writeCommitGraph=false"] {
        git.args(["-c", setting]);
    }
    git.arg(concat_path("--git-dir=", folder)).current_dir(folder);
    git
}

/// `git` that never asks anything, and only uses https and ssh.
fn quiet() -> Command {
    let mut git = Command::new("git");
    // Inside of a hook, these lead to the repository of the user. From `git rev-parse --local-env-vars`, with the ones
    // that change what a path means.
    for name in [
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_COMMON_DIR",
        "GIT_CONFIG",
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_PARAMETERS",
        "GIT_DIR",
        "GIT_GLOB_PATHSPECS",
        "GIT_GRAFT_FILE",
        "GIT_ICASE_PATHSPECS",
        "GIT_IMPLICIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_INTERNAL_SUPER_PREFIX",
        "GIT_LITERAL_PATHSPECS",
        "GIT_NAMESPACE",
        "GIT_NOGLOB_PATHSPECS",
        "GIT_NO_REPLACE_OBJECTS",
        "GIT_OBJECT_DIRECTORY",
        "GIT_PREFIX",
        "GIT_QUARANTINE_PATH",
        "GIT_REPLACE_REF_BASE",
        "GIT_SHALLOW_FILE",
        "GIT_WORK_TREE",
    ] {
        git.env_remove(name);
    }
    git.env("GIT_ALLOW_PROTOCOL", "https:ssh").env("GIT_TERMINAL_PROMPT", "0").env("GIT_OPTIONAL_LOCKS", "0");
    // `said_by_git` looks for English words.
    git.env("LC_ALL", "C");
    git
}

fn concat_path(before: &str, path: &Path) -> std::ffi::OsString {
    let mut all = std::ffi::OsString::from(before);
    all.push::<&OsStr>(path.as_ref());
    all
}

// --- running it ---

unsafe extern "C" {
    safe fn setsid() -> i32;
    safe fn kill(process: i32, signal: i32) -> i32;
    safe fn raise(signal: i32) -> i32;
    fn signal(signal: i32, handler: usize) -> usize;
    fn waitid(kind: i32, process: u32, info: *mut [u64; 32], options: i32) -> i32;
    fn poll(files: *mut Ready, count: Count, milliseconds: i32) -> i32;
}

#[cfg(target_os = "macos")]
type Count = u32;
#[cfg(not(target_os = "macos"))]
type Count = std::ffi::c_ulong;

/// What `poll` takes for each pipe: struct pollfd. It leaves out a negative number.
#[repr(C)]
struct Ready {
    file: i32,
    asked: i16,
    found: i16,
}

const CAN_READ: i16 = 1;

const INTERRUPT: i32 = 2;
const KILL: i32 = 9;
const TERMINATE: i32 = 15;
const HANG_UP: i32 = 1;
/// What `signal` takes and gives for a signal that does nothing.
const IGNORED: usize = 1;

/// Every git that runs now, for Ctrl-C. It is in a group of its own, so it doesn't get that itself.
static RUNNING: [AtomicI32; 32] = [const { AtomicI32::new(0) }; 32];

extern "C" fn stop_all(number: i32) {
    // Only calls that are allowed in here.
    for process in &RUNNING {
        let process = process.load(Ordering::SeqCst);
        if process > 0 {
            kill(-process, KILL);
        }
    }
    // SAFETY: 0 stands for what happens without a handler.
    unsafe { signal(number, 0) };
    raise(number);
}

/// A git with everything that it has started. All of that is stopped at the end, in every case.
struct Running {
    child: Child,
    place: Option<&'static AtomicI32>,
    is_stopped: bool,
}

impl Running {
    /// Only what asks a server gets a session of its own. Everything else gets a group of its own, which is enough to stop it.
    /// For a session, Rust needs a pair of sockets on Linux, and the website makes its pages where no program can have one.
    fn start(mut git: Command, asks_a_server: bool) -> Result<Running, Failed> {
        static HANDLERS: std::sync::Once = std::sync::Once::new();
        HANDLERS.call_once(|| {
            for number in [INTERRUPT, TERMINATE, HANG_UP] {
                // SAFETY: `stop_all` only makes calls that a handler can make.
                let before = unsafe { signal(number, stop_all as extern "C" fn(i32) as usize) };
                if before == IGNORED {
                    // As with `nohup`.
                    unsafe { signal(number, IGNORED) };
                }
            }
        });
        git.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        if asks_a_server {
            // Without a terminal, ssh can't ask for a password there. It fails at once instead.
            // SAFETY: `setsid` can be called between `fork` and `exec`.
            unsafe {
                git.pre_exec(|| {
                    setsid();
                    Ok(())
                })
            };
        } else {
            git.process_group(0);
        }
        let child = git.spawn().map_err(|err| {
            let why = match err.kind() {
                std::io::ErrorKind::NotFound => "`git` is not installed, and libraries come with it".to_string(),
                _ => format!("could not start `git`: {}", crate::diagnostics::why_unreadable(&err)),
            };
            Failed { why, is_from_git: false }
        })?;
        let process = child.id() as i32;
        let is_free = |place: &&AtomicI32| place.compare_exchange(0, process, Ordering::SeqCst, Ordering::SeqCst).is_ok();
        Ok(Running { child, place: RUNNING.iter().find(is_free), is_stopped: false })
    }

    /// Whether git itself has ended. Its number stays taken until `stop`, so no other program can get it.
    fn has_ended(&self) -> bool {
        const BY_NUMBER: i32 = 1;
        const NOT_YET: i32 = 1;
        const ENDED: i32 = 4;
        const STAYS: i32 = if cfg!(target_os = "macos") { 0x20 } else { 0x0100_0000 };
        // More than `siginfo_t` needs. It starts with the number of a signal, or 0 if nothing has happened.
        let mut info = [0; 32];
        // SAFETY: `info` is large enough and lives until this returns.
        let result = unsafe { waitid(BY_NUMBER, self.child.id(), &mut info, ENDED | NOT_YET | STAYS) };
        // Without such a child, there is nothing to wait for.
        result != 0 || info[0] as u32 != 0
    }

    /// Stops everything that is left of it, and says how git itself ended.
    fn stop(&mut self) -> Option<ExitStatus> {
        if !std::mem::replace(&mut self.is_stopped, true) {
            // Its helpers can still wait for the network.
            kill(-(self.child.id() as i32), KILL);
            if let Some(place) = self.place {
                place.store(0, Ordering::SeqCst);
            }
        }
        self.child.wait().ok()
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop();
    }
}

/// What a program prints into a pipe.
struct Said<Pipe> {
    /// None after the end.
    pipe: Option<Pipe>,
    text: Vec<u8>,
}

impl<Pipe: Read + AsRawFd> Said<Pipe> {
    fn new(pipe: Option<Pipe>) -> Self {
        Said { pipe, text: Vec::new() }
    }

    fn ready(&self) -> Ready {
        Ready { file: self.pipe.as_ref().map_or(-1, |pipe| pipe.as_raw_fd()), asked: CAN_READ, found: 0 }
    }

    /// Reads what is there, after `poll` has found something.
    fn read(&mut self) {
        let mut part = [0; 16 * 1024];
        match self.pipe.as_mut().map(|pipe| pipe.read(&mut part)) {
            Some(Ok(length @ 1..)) => self.text.extend_from_slice(&part[..length]),
            Some(Err(err)) if err.kind() == std::io::ErrorKind::Interrupted => {}
            _ => self.pipe = None,
        }
    }
}

/// Runs git to its end, and gives what it printed: at most `most` bytes. An error says why it failed. This is for what is on
/// this computer already.
fn run(git: Command, folder: &Path, input: &[u8], most: usize) -> Result<Vec<u8>, Failed> {
    run_for(Running::start(git, false)?, folder, input, most, SILENT, LONGEST)
}

/// The same for what asks a server.
fn ask(git: Command, folder: &Path, most: usize) -> Result<Vec<u8>, Failed> {
    run_for(Running::start(git, true)?, folder, &[], most, SILENT, LONGEST)
}

fn run_for(mut running: Running, folder: &Path, input: &[u8], most: usize, silent: Duration, longest: Duration) -> Result<Vec<u8>, Failed> {
    let started = Instant::now();
    let mut stdin = running.child.stdin.take();
    let (mut out, mut errors) = (Said::new(running.child.stdout.take()), Said::new(running.child.stderr.take()));
    // Reads what is there, and waits for it at most this long. False if nothing came.
    let mut read = |wait: Duration| {
        let mut ready = [out.ready(), errors.ready()];
        // SAFETY: there are two of them, and both live until this returns.
        let count = unsafe { poll(ready.as_mut_ptr(), 2, wait.as_millis() as i32) };
        if count > 0 && ready[0].found != 0 {
            out.read();
        }
        if count > 0 && ready[1].found != 0 {
            errors.read();
            // The end of the messages says why it failed.
            let long = errors.text.len().saturating_sub(20_000);
            errors.text.drain(..if long > 0 { long + 10_000 } else { 0 });
        }
        (count > 0, out.text.len() > most)
    };
    let (why, status) = thread::scope(|scope| {
        scope.spawn(|| stdin.take().map(|mut stdin| stdin.write_all(input)));
        let (mut wait, mut last_sign) = (Duration::from_millis(1), started);
        let mut why = None;
        while why.is_none() && !running.has_ended() {
            let (has_come, is_too_long) = read(wait);
            (wait, last_sign) = match has_come {
                true => (Duration::from_millis(1), Instant::now()),
                false => ((wait * 2).min(Duration::from_millis(50)), last_sign),
            };
            why = if is_too_long {
                Some("it is too large".to_string())
            } else if last_sign.elapsed() > silent {
                Some(format!("nothing came for {} seconds", silent.as_secs()))
            } else if started.elapsed() > longest {
                Some(format!("it took more than {} minutes", longest.as_secs() / 60))
            } else if size(folder) > MAX_DOWNLOAD {
                Some(format!("it is larger than {} MB", MAX_DOWNLOAD / 1_000_000))
            } else {
                None
            };
        }
        (why, running.stop())
    });
    // Everything from git itself is in the pipes now. A helper with a session of its own can keep them open for longer, as
    // ssh does if it keeps a connection for the next time, so nobody waits for their end.
    let end = Instant::now() + Duration::from_secs(1);
    let mut is_too_long = false;
    while why.is_none() && !is_too_long && Instant::now() < end {
        let (has_come, is_long) = read(Duration::ZERO);
        is_too_long = is_long;
        if !has_come {
            break;
        }
    }
    let stopped = |why: String| Err(Failed { why, is_from_git: false });
    match (why, status) {
        (Some(why), _) => stopped(why),
        (None, Some(status)) if status.success() && !is_too_long => Ok(out.text),
        (None, Some(status)) if status.success() => stopped("it is too large".to_string()),
        (None, status) => Err(Failed { why: said_by_git(&errors.text, status.and_then(|status| status.signal())), is_from_git: true }),
    }
}

/// The bytes that git has written so far.
fn size(folder: &Path) -> u64 {
    let pack = folder.join("objects/pack");
    fs::read_dir(pack).into_iter().flatten().flatten().filter_map(|file| file.metadata().ok()).map(|about| about.len()).sum()
}

/// The last lines of what git said. A server can write there too, so nothing in it can move the cursor or change colors.
fn said_by_git(errors: &[u8], signal: Option<i32>) -> String {
    let text = String::from_utf8_lossy(errors);
    let clean = |line: &str| line.chars().filter(|c| !c.is_control() && !is_hidden(*c)).take(300).collect::<String>();
    // Each step of the progress ends with `\r`, so only the last one is there.
    let lines = text.lines().filter_map(|line| line.rsplit('\r').find(|part| !part.trim().is_empty())).map(clean);
    let is_error = |line: &String| {
        ["fatal:", "error:", "ERROR:", "ssh:", "Host key"].iter().any(|start| line.starts_with(start)) || line.contains("Permission denied")
    };
    let lines: Vec<String> = lines.filter(|line| !line.trim().is_empty()).collect();
    // With ssh, only the lines before this one say what is wrong.
    let end = lines.iter().position(|line| line.starts_with("fatal: Could not read from remote repository")).unwrap_or(0);
    let is_reason = |(at, line): &(usize, &String)| is_error(line) || (end.saturating_sub(2)..end).contains(at);
    let mut errors: Vec<&String> = lines.iter().enumerate().filter(is_reason).map(|(_, line)| line).collect();
    if errors.is_empty() {
        errors = lines.iter().rev().take(3).rev().collect();
    }
    errors.truncate(5);
    match (errors.is_empty(), signal) {
        (true, Some(signal)) => format!("git was stopped by signal {signal}"),
        (true, None) => "git failed without a message".to_string(),
        _ => errors.iter().map(|line| line.trim()).collect::<Vec<_>>().join("\n  "),
    }
}

/// Signs that change the direction of a text, or that nobody can see.
fn is_hidden(c: char) -> bool {
    matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(script: &str) -> Command {
        let mut sh = Command::new("sh");
        sh.args(["-c", script]);
        sh
    }

    #[test]
    fn a_program_that_does_not_end() {
        thread::scope(|scope| {
            scope.spawn(|| check_endings(false));
            check_endings(true);
        });
    }

    fn check_endings(asks_a_server: bool) {
        let folder = std::env::temp_dir();
        // What has to work gets a lot of time, because on a busy computer `sh` alone can need a second to start. Only what has
        // to be stopped gets a short limit.
        let short = Duration::from_millis(300);
        let run_within = |script: &str, most, silent, longest| run_for(Running::start(sh(script), asks_a_server)?, &folder, b"in\n", most, silent, longest);
        let run = |script: &str, most| run_within(script, most, LONGEST, LONGEST);
        let from_git = |why: &str| Err(Failed { why: why.to_string(), is_from_git: true });
        let stopped = |why: &str| Err(Failed { why: why.to_string(), is_from_git: false });
        assert_eq!(run("cat; echo out; echo no >&2", 100), Ok(b"in\nout\n".to_vec()));
        assert_eq!(run("echo 'fatal: no\u{1b}[2J \u{202e}such' >&2; exit 3", 100), from_git("fatal: no[2J such"));
        let said = run("echo 'Warning: x\nHost key verification failed.\nfatal: no' >&2; exit 3", 1000);
        assert_eq!(said, from_git("Host key verification failed.\n  fatal: no"));
        // ssh says why, and git only that it didn't work.
        let ssh = "kex_exchange_identification: read: Connection reset by peer";
        let git = "fatal: Could not read from remote repository.\n\nPlease make sure you have the correct access rights\nand the repository exists.";
        let said = run(&format!("echo 'progress\n{ssh}\nConnection reset by 10.0.0.1 port 22\n{git}' >&2; exit 128"), 1000);
        assert_eq!(said, from_git(&format!("{ssh}\n  Connection reset by 10.0.0.1 port 22\n  fatal: Could not read from remote repository.")));
        assert_eq!(run_within("sleep 30", 100, short, LONGEST), stopped("nothing came for 0 seconds"));
        assert_eq!(run_within("while :; do echo .; sleep 0.05; done", 1_000_000, LONGEST, short * 2), stopped("it took more than 0 minutes"));
        assert_eq!(run("yes", 1000), stopped("it is too large"));
        assert_eq!(run("kill -9 $$", 1000), from_git("git was stopped by signal 9"));

        // Everything that it started is stopped too.
        let file = folder.join(format!("kraken_git_{}_{asks_a_server}", std::process::id()));
        let script = format!("(while :; do echo x >> '{}'; sleep 0.05; done) & sleep 60", file.display());
        // With the shortest limit it may be stopped before it has started anything.
        let has_started = [1, 4, 16, 64].iter().any(|&times| {
            let why = format!("nothing came for {} seconds", (short * times).as_secs());
            assert_eq!(run_within(&script, 100, short * times, LONGEST), stopped(&why));
            file.exists()
        });
        assert!(has_started);
        thread::sleep(short);
        let size = || std::fs::metadata(&file).expect("the file").len();
        let before = size();
        thread::sleep(short * 2);
        assert_eq!(size(), before);
        std::fs::remove_file(&file).expect("the file");
        // A helper that goes on and keeps the pipes open doesn't hold anything up, also with a session of its own. Everything
        // from the program itself is there.
        let start = Instant::now();
        assert_eq!(run("sleep 60 & echo x", 100), Ok(b"x\n".to_vec()));
        let own = "perl -MPOSIX -e 'exit if fork; POSIX::setsid(); sleep 60'";
        assert_eq!(run(&format!("{own}; echo x"), 100), Ok(b"x\n".to_vec()));
        assert_eq!(run(&format!("{own}; echo 'fatal: x' >&2; exit 1"), 100), from_git("fatal: x"));
        assert_eq!(run_within(&format!("{own}; sleep 60"), 100, short, LONGEST), stopped("nothing came for 0 seconds"));
        let long = run(&format!("{own}; head -c 5000000 /dev/zero"), 5_000_000).expect("works");
        assert_eq!(long.len(), 5_000_000);
        assert!(start.elapsed() < Duration::from_secs(55));
    }
}
