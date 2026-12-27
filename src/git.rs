//! Gets the files of a library with the user's own `git`.
//!
//! Only its commands for reading are used: no clone, no checkout, no archive. So nothing that a repository says can run
//! a program here, and nothing is written except packs in a folder that is deleted afterwards. The user's keys and
//! helpers for passwords work as always.

use std::ffi::OsStr;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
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

/// A file or folder in a commit.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub path: String,
    pub kind: Kind,
    /// The name that git has for the content.
    id: String,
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
        Entry { path, kind, id: String::new() }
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
}

/// The tags of a repository that are versions.
pub fn versions(address: &Address, folder: &Path) -> Result<Vec<Version>, Problem> {
    let mut git = command(folder);
    git.args(["ls-remote", "--quiet", "--", &address.url(), "refs/tags/v*"]);
    let said = run(git, folder, &[], MAX_NAMES).map_err(|why| cannot(address, None, &why))?;
    let lines = String::from_utf8_lossy(&said).into_owned();
    let tags = lines.lines().filter_map(|line| line.split_once("\trefs/tags/v")).map(|(_, tag)| tag);
    let mut found: Vec<Version> = tags.filter_map(Version::parse).collect();
    found.sort();
    Ok(found)
}

/// Downloads the commit of a tag such as `v1.4.0` into `folder`, which has to be new.
pub fn fetch<'a>(address: &Address, version: &Version, folder: &'a Path) -> Result<Fetched<'a>, Problem> {
    let failed = |why: String| cannot(address, Some(version), &why);
    // This format is the only one that the big servers have.
    let mut init = command(folder);
    init.args(["init", "--quiet", "--bare", "--template=", "--object-format=sha1", "--"]).arg(folder);
    run(init, folder, &[], 1000).map_err(failed)?;
    // With `refs/tags/`, a branch with this name doesn't count.
    let tag = format!("refs/tags/v{version}");
    let mut fetch = command(folder);
    fetch.args(["fetch", "--progress", "--depth=1", "--no-tags", "--no-recurse-submodules", "--", &address.url(), &tag]);
    if let Err(why) = run(fetch, folder, &[], 1000) {
        // Only the server itself can say that there is no such tag.
        let mut ask = command(folder);
        ask.args(["ls-remote", "--quiet", "--", &address.url(), &tag]);
        return Err(match run(ask, folder, &[], 1000) {
            Ok(tags) if tags.is_empty() => Problem::NoTag,
            _ => failed(why),
        });
    }
    // A tag can lead to another tag, and that one to the commit.
    let mut parse = command(folder);
    parse.args(["rev-parse", "--quiet", "--verify", "--end-of-options", "FETCH_HEAD^{commit}"]);
    let commit = run(parse, folder, &[], 1000).map_err(|_| failed("its tag doesn't lead to a commit".to_string()))?;
    let commit = String::from_utf8_lossy(&commit).trim().to_string();
    if !is_commit(&commit) {
        return Err(failed("its tag doesn't lead to a commit".to_string()));
    }
    Ok(Fetched { folder, commit })
}

/// Forty digits, as in `kraken.lock`.
pub fn is_commit(text: &str) -> bool {
    text.len() == 40 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

impl Fetched<'_> {
    /// The files and folders at the top of the commit, or everything below one of its folders.
    pub fn entries(&self, below: Option<&str>) -> Result<Vec<Entry>, String> {
        let mut git = command(self.folder);
        git.args(["ls-tree", "-z", "-l", "--full-tree"]);
        if below.is_some() {
            git.args(["-r", "-t"]);
        }
        let below = below.map(|below| format!("{below}/"));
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
            let kind = match (mode, kind) {
                (_, "tree") => Kind::Folder,
                ("120000", _) => Kind::Link,
                (_, "commit") => Kind::Submodule,
                _ => Kind::File(length.parse().map_err(|_| "git gave a list that can't be read")?),
            };
            // `src/` itself is in the list too.
            if below.as_ref().is_none_or(|below| path.starts_with(&below[..])) {
                found.push(Entry { path: path.to_string(), kind, id: id.to_string() });
            }
        }
        if found.len() > MAX_ENTRIES {
            return Err(format!("it has more than {MAX_ENTRIES} files and folders"));
        }
        Ok(found)
    }

    /// The contents of these files, in the same order. The caller has added up their lengths before.
    pub fn read(&self, files: &[&Entry]) -> Result<Vec<Vec<u8>>, String> {
        let length = |entry: &&Entry| if let Kind::File(length) = entry.kind { length as usize } else { 0 };
        let all: usize = files.iter().map(length).sum();
        let mut git = command(self.folder);
        git.args(["cat-file", "--batch"]);
        let asked: String = files.iter().map(|entry| format!("{}\n", entry.id)).collect();
        let said = run(git, self.folder, asked.as_bytes(), all + files.len() * 100)?;
        let mut rest = &said[..];
        let mut found = Vec::new();
        for entry in files {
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

/// `git` for a folder of its own. It never asks anything, and only uses https and ssh.
fn command(folder: &Path) -> Command {
    let mut git = Command::new("git");
    // Inside of a hook, these lead to the repository of the user. From `git rev-parse --local-env-vars`.
    for name in [
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_COMMON_DIR",
        "GIT_CONFIG",
        "GIT_CONFIG_COUNT",
        "GIT_CONFIG_PARAMETERS",
        "GIT_DIR",
        "GIT_GRAFT_FILE",
        "GIT_IMPLICIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_INTERNAL_SUPER_PREFIX",
        "GIT_NAMESPACE",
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
    for setting in ["core.hooksPath=/dev/null", "gc.auto=0", "maintenance.auto=false", "fetch.unpackLimit=1", "fetch.writeCommitGraph=false"] {
        git.args(["-c", setting]);
    }
    git.arg(concat_path("--git-dir=", folder)).current_dir(folder);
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
}

const INTERRUPT: i32 = 2;
const KILL: i32 = 9;
const TERMINATE: i32 = 15;
const HANG_UP: i32 = 1;
/// What `signal` takes and gives for a signal that does nothing.
const IGNORED: usize = 1;

/// Every git that runs now, for Ctrl-C. It is in a session of its own, so it doesn't get that itself.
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
}

impl Running {
    fn start(mut git: Command) -> Result<Running, String> {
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
        // Without a terminal, ssh can't ask for a password there. It fails at once instead.
        // SAFETY: `setsid` can be called between `fork` and `exec`.
        unsafe {
            git.pre_exec(|| {
                setsid();
                Ok(())
            })
        };
        let child = git.spawn().map_err(|err| match err.kind() {
            std::io::ErrorKind::NotFound => "`git` is not installed, and libraries come with it".to_string(),
            _ => format!("could not start `git`: {}", crate::diagnostics::why_unreadable(&err)),
        })?;
        let process = child.id() as i32;
        let is_free = |place: &&AtomicI32| place.compare_exchange(0, process, Ordering::SeqCst, Ordering::SeqCst).is_ok();
        Ok(Running { child, place: RUNNING.iter().find(is_free) })
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        // Its helpers can still wait for the network. Its number isn't used again before `wait`.
        kill(-(self.child.id() as i32), KILL);
        let _ = self.child.wait();
        if let Some(place) = self.place {
            place.store(0, Ordering::SeqCst);
        }
    }
}

/// Runs git to its end, and gives what it printed: at most `most` bytes. An error says why it failed.
fn run(git: Command, folder: &Path, input: &[u8], most: usize) -> Result<Vec<u8>, String> {
    run_for(git, folder, input, most, SILENT, LONGEST)
}

fn run_for(git: Command, folder: &Path, input: &[u8], most: usize, silent: Duration, longest: Duration) -> Result<Vec<u8>, String> {
    let started = Instant::now();
    let mut running = Running::start(git)?;
    let (mut stdin, stdout, stderr) = (running.child.stdin.take(), running.child.stdout.take(), running.child.stderr.take());
    // The milliseconds after the start when it last printed anything.
    let last_sign = AtomicU64::new(0);
    let is_too_long = AtomicBool::new(false);
    let read = |from: Option<&mut dyn Read>, most: usize, all: bool| {
        let mut said = Vec::new();
        let mut part = [0; 16 * 1024];
        let Some(from) = from else { return said };
        while let Ok(length @ 1..) = from.read(&mut part) {
            last_sign.store(started.elapsed().as_millis() as u64, Ordering::Relaxed);
            said.extend_from_slice(&part[..length]);
            if said.len() > most {
                if all {
                    is_too_long.store(true, Ordering::Relaxed);
                    break;
                }
                // The end of the messages says why it failed.
                said.drain(..said.len() - most / 2);
            }
        }
        said
    };
    thread::scope(|scope| {
        scope.spawn(|| stdin.take().map(|mut stdin| stdin.write_all(input)));
        let (mut stdout, mut stderr) = (stdout, stderr);
        let read = &read;
        let out = scope.spawn(move || read(stdout.as_mut().map(|pipe| pipe as &mut dyn Read), most, true));
        let errors = scope.spawn(move || read(stderr.as_mut().map(|pipe| pipe as &mut dyn Read), 20_000, false));
        let mut wait = Duration::from_millis(1);
        let mut why = None;
        let mut status = None;
        while why.is_none() && status.is_none() {
            thread::sleep(wait);
            wait = (wait * 2).min(Duration::from_millis(50));
            let now = started.elapsed();
            let since = now.saturating_sub(Duration::from_millis(last_sign.load(Ordering::Relaxed)));
            why = if is_too_long.load(Ordering::Relaxed) {
                Some("it is too large".to_string())
            } else if since > silent {
                Some(format!("nothing came for {} seconds", silent.as_secs()))
            } else if now > longest {
                Some(format!("it took more than {} minutes", longest.as_secs() / 60))
            } else if size(folder) > MAX_DOWNLOAD {
                Some(format!("it is larger than {} MB", MAX_DOWNLOAD / 1_000_000))
            } else {
                None
            };
            status = running.child.try_wait().ok().flatten();
        }
        // This closes the pipes, so both threads end.
        drop(running);
        let out = out.join().unwrap_or_default();
        let errors = errors.join().unwrap_or_default();
        match (why, status) {
            (Some(why), _) => Err(why),
            (None, Some(status)) if status.success() && !is_too_long.load(Ordering::Relaxed) => Ok(out),
            (None, Some(status)) if status.success() => Err("it is too large".to_string()),
            (None, status) => Err(said_by_git(&errors, status.and_then(|status| status.signal()))),
        }
    })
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
    let mut errors: Vec<&String> = lines.iter().filter(|line| is_error(line)).collect();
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
        let folder = std::env::temp_dir();
        let short = Duration::from_millis(300);
        let run = |script: &str, most, longest| run_for(sh(script), &folder, b"in\n", most, short, longest);
        assert_eq!(run("cat; echo out; echo no >&2", 100, LONGEST), Ok(b"in\nout\n".to_vec()));
        assert_eq!(run("echo 'fatal: no\u{1b}[2J \u{202e}such' >&2; exit 3", 100, LONGEST), Err("fatal: no[2J such".to_string()));
        let said = run("echo 'Warning: x\nHost key verification failed.\nfatal: no' >&2; exit 3", 1000, LONGEST);
        assert_eq!(said, Err("Host key verification failed.\n  fatal: no".to_string()));
        assert_eq!(run("sleep 30", 100, LONGEST), Err("nothing came for 0 seconds".to_string()));
        assert_eq!(run("while :; do echo .; sleep 0.05; done", 1_000_000, short * 2), Err("it took more than 0 minutes".to_string()));
        assert_eq!(run("yes", 1000, LONGEST), Err("it is too large".to_string()));
        assert_eq!(run("kill -9 $$", 1000, LONGEST), Err("git was stopped by signal 9".to_string()));

        // Everything that it started is stopped too.
        let file = folder.join(format!("kraken_git_{}", std::process::id()));
        let script = format!("(sleep 1; echo x > '{}') & sleep 30", file.display());
        assert!(run(&script, 100, LONGEST).is_err());
        thread::sleep(Duration::from_millis(1200));
        assert!(!file.exists());
        // A helper that goes on and keeps the pipe open doesn't hold anything up.
        let start = Instant::now();
        assert_eq!(run("sleep 30 & echo x", 100, LONGEST), Ok(b"x\n".to_vec()));
        assert!(start.elapsed() < Duration::from_secs(10));
    }
}
