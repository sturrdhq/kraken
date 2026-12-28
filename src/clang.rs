//! Starts clang, and says why it failed.
//!
//! On macOS, `/usr/bin/clang` is only a small program that looks for the real clang and its headers. That takes longer
//! than the start of clang itself, and it happens again for each file. So if nothing special is set, this does the same
//! once, and then starts the real one.

use std::ffi::c_int;
use std::io;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Output};
use std::sync::OnceLock;

use crate::diagnostics::{AT_LIMIT, NO_MEMORY, how_stopped, why};

/// A command that runs `clang`.
pub fn clang() -> Command {
    static REAL: OnceLock<Option<Real>> = OnceLock::new();
    match REAL.get_or_init(Real::find) {
        Some(real) => real.command(),
        None => Command::new("clang"),
    }
}

/// Runs clang, or another tool that a build needs. The error says what went wrong.
pub fn run(tool: &mut Command) -> Result<(), String> {
    let name = Path::new(tool.get_program()).file_name().unwrap_or_default().to_string_lossy().into_owned();
    let out = tool.output().map_err(|err| not_run(&name, &err))?;
    if out.status.success() {
        return Ok(());
    }
    Err(stopped(&name, &out).unwrap_or_else(|| format!("`{name}` failed:\n{}", String::from_utf8_lossy(&out.stderr))))
}

pub fn not_run(name: &str, err: &io::Error) -> String {
    match err.kind() {
        io::ErrorKind::NotFound => format!("could not run `{name}`: command not found"),
        _ => format!("could not run `{name}`: {}", why(err)),
    }
}

/// Why a tool failed, if its own messages don't say it: a signal stopped it, or it wrote nothing.
pub fn stopped(name: &str, out: &Output) -> Option<String> {
    if out.status.success() {
        return None;
    }
    let said = String::from_utf8_lossy(&out.stderr);
    let said = said.trim_end();
    // A script that starts the real clang, such as one for a cache, ends with 128 and the number of the signal.
    let by_script = out.status.code().filter(|code| (129..=159).contains(code)).map(|code| ExitStatus::from_raw(code - 128));
    let status = by_script.unwrap_or(out.status);
    // Clang starts the linker and sometimes itself once more, and says how that one ended.
    let is_killed = status.signal() == Some(9) || said.contains("unable to execute command: Killed");
    let reason = match status.signal() {
        Some(24) => Some(format!("{AT_LIMIT} processor time")), // SIGXCPU, only for this
        Some(25) => Some(format!("{AT_LIMIT} the size of a file")), // SIGXFSZ, only for this
        _ if is_killed && used_its_time() => Some(format!("{AT_LIMIT} processor time")),
        _ if is_killed => Some(NO_MEMORY.to_string()),
        _ if !said.contains("LLVM ERROR: out of memory") => None,
        _ if has_memory_limit() => Some(format!("{AT_LIMIT} memory")),
        _ => Some(NO_MEMORY.to_string()),
    };
    let mut how = match how_stopped(status) {
        Some(how) => format!("was {how}"),
        None if reason.is_some() => "failed".to_string(),
        None if said.is_empty() => format!("failed without a message ({})", out.status),
        None => return None,
    };
    if let Some(reason) = reason {
        how += &format!(", {reason}");
    }
    Some(if said.is_empty() { format!("`{name}` {how}") } else { format!("`{name}` {how}:\n{said}") })
}

/// The limit that this process has, and so also clang. The numbers of the limits are those of the system.
fn limit(what: c_int) -> Option<u64> {
    unsafe extern "C" {
        /// Writes the limit that counts, and the highest one that is allowed.
        fn getrlimit(what: c_int, to: *mut [u64; 2]) -> c_int;
    }
    let mut limit = [u64::MAX; 2];
    // SAFETY: `struct rlimit` is two numbers of 64 bits on all systems that Kraken runs on.
    let known = unsafe { getrlimit(what, &mut limit) } == 0;
    // "No limit" is the largest `u64` on Linux, and the largest `i64` on a Mac.
    (known && limit[0] < i64::MAX as u64).then_some(limit[0])
}

/// Says if the memory of clang has a limit that the system keeps to. A Mac knows the limit, but doesn't keep to it.
fn has_memory_limit() -> bool {
    const MEMORY: c_int = 9;
    cfg!(target_os = "linux") && limit(MEMORY).is_some()
}

/// Says if clang has used up the processor time that it gets. Linux then stops it with signal 9, which can also have
/// other reasons. This counts the time of all clangs together, because the system doesn't know that of the last one.
fn used_its_time() -> bool {
    unsafe extern "C" {
        /// Writes what the processes that this one has started and that have ended used together.
        fn getrusage(who: c_int, to: *mut [i64; 34]) -> c_int;
    }
    const TIME: c_int = 0;
    const CHILDREN: c_int = -1;
    let Some(seconds) = limit(TIME) else { return false };
    let mut used = [0; 34];
    // SAFETY: `struct rusage` is at most 34 numbers of 64 bits: 18, and musl has room for 16 more.
    let known = unsafe { getrusage(CHILDREN, &mut used) } == 0;
    // It starts with the seconds and microseconds of the program, and then those of the system for it. A Mac only
    // writes the lower half of the microseconds.
    let micros = |at: usize| used[at] as f64 * 1e6 + f64::from(used[at + 1] as i32);
    // Linux measures the time for the limit less exactly than this one, so a tenth can be missing.
    known && micros(0) + micros(2) >= seconds as f64 * 1e6 * 0.9
}

/// The clang that belongs to the developer tools of the Mac, and its headers.
struct Real {
    program: PathBuf,
    headers: PathBuf,
}

/// `/usr/bin/clang` reads the first three and sets the others.
const SPECIAL: [&str; 5] = ["DEVELOPER_DIR", "TOOLCHAINS", "SDKROOT", "CPATH", "LIBRARY_PATH"];

impl Real {
    fn find() -> Option<Self> {
        if !cfg!(target_os = "macos") || SPECIAL.iter().any(|name| std::env::var_os(name).is_some()) {
            return None;
        }
        let path = std::env::var_os("PATH")?;
        let first = std::env::split_paths(&path).map(|folder| folder.join("clang")).find(|file| file.is_file())?;
        if first != Path::new("/usr/bin/clang") {
            return None;
        }
        // The tools that `xcode-select` chose: those of Xcode, or the smaller ones for the command line.
        let tools = std::fs::read_link("/var/db/xcode_select_link").ok()?;
        [("Toolchains/XcodeDefault.xctoolchain/usr/bin/clang", "Platforms/MacOSX.platform/Developer/SDKs/MacOSX.sdk"),
            ("usr/bin/clang", "SDKs/MacOSX.sdk")]
        .into_iter()
        .map(|(program, headers)| Self { program: tools.join(program), headers: tools.join(headers) })
        .find(|real| real.program.is_file() && real.headers.is_dir())
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.program);
        command.env("SDKROOT", &self.headers);
        command.env("CPATH", "/usr/local/include").env("LIBRARY_PATH", "/usr/local/lib");
        command
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// If this fails after an update of macOS, the real clang needs something else now.
    #[test]
    fn the_real_clang_does_the_same() {
        let Some(real) = Real::find() else { return };
        let commands = |mut clang: Command| {
            let out = clang.args(["-###", "-O3", "a.c", "b.o", "-o", "program", "-lm"]).output().unwrap();
            let text = String::from_utf8(out.stderr).unwrap();
            // The names of files between two steps are random.
            let words = text.split_whitespace().filter(|word| !word.contains("/T/a-"));
            words.map(str::to_string).collect::<Vec<_>>()
        };
        let wanted = commands(Command::new("/usr/bin/clang"));
        assert!(wanted.len() > 20, "{wanted:?}");
        assert_eq!(commands(real.command()), wanted);
    }
}
