//! Bundled standard library modules (pure-Kraken and C-runtime-backed).

use std::path::PathBuf;

mod pure {
    include!(concat!(env!("OUT_DIR"), "/stdlib_files.rs"));
}

const STD_OS_KR: &str = r#"/// Command-line arguments, environment variables, standard input, stderr, and process exit.

/// Returns the command-line arguments passed to this program, starting with the program name.
pub fn args() -> [str] {
    return []
}

/// Returns the value of an environment variable, or `none` if it is not set.
pub fn env(name: &str) -> str? {
    return none
}

/// Reads one line from standard input (without its trailing newline), up to 16 MiB.
/// Returns `none` at end of input.
pub fn read_line() -> str? fails str {
    return none
}

/// Reads one line from standard input (without its trailing newline), up to `max` bytes.
/// Returns `none` at end of input.
pub fn read_line_max(max: usize) -> str? fails str {
    return none
}

/// Writes `text` followed by a newline to standard error.
pub fn eprint(text: &str) {}

/// Flushes output and exits the process with `code` (0..255; out-of-range values exit with 255).
pub fn exit(code: int) {}
"#;

const STD_CLOCK_KR: &str = r#"/// Wall clock, monotonic timer, sleeping, and UTC date formatting.

/// Returns the current wall-clock time as milliseconds since the Unix epoch (1970-01-01T00:00:00Z).
pub fn now_ms() -> int {
    return 0
}

/// Returns a monotonic timestamp in nanoseconds for measuring elapsed time.
pub fn monotonic_ns() -> int {
    return 0
}

/// Pauses the current thread for at least `ms` milliseconds.
pub fn sleep_ms(ms: int) {}

/// Formats `unix_ms` as an RFC 3339 UTC timestamp (`YYYY-MM-DDTHH:MM:SS.sssZ`).
pub fn iso_text(unix_ms: int) -> str {
    return str("")
}

/// Formats `unix_ms` as an HTTP GMT date header (`Thu, 01 Jan 1970 00:00:00 GMT`).
pub fn http_date(unix_ms: int) -> str {
    return str("")
}
"#;

const STD_FS_KR: &str = r#"/// Files and directories on disk.

/// Reads an entire UTF-8 text file (up to 64 MiB).
pub fn read_file(path: &str) -> str fails str {
    return str("")
}

/// Reads an entire file as raw bytes (up to 64 MiB).
pub fn read_bytes(path: &str) -> [u8] fails str {
    return []
}

/// Creates or replaces the file at `path` with `text`.
pub fn write_file(path: &str, text: &str) fails str {}

/// Creates or replaces the file at `path` with raw `data` bytes.
pub fn write_bytes(path: &str, data: &[u8]) fails str {}

/// Appends `text` to the file at `path`, creating it if it does not exist.
pub fn append_file(path: &str, text: &str) fails str {}

/// Returns `true` if `path` exists (following symbolic links).
pub fn exists(path: &str) -> bool {
    return false
}

/// Returns `true` if `path` exists and is a regular file.
pub fn is_file(path: &str) -> bool {
    return false
}

/// Returns `true` if `path` exists and is a directory.
pub fn is_dir(path: &str) -> bool {
    return false
}

/// Returns the sorted entry names in the directory at `path` (excluding `.` and `..`).
pub fn list_dir(path: &str) -> [str] fails str {
    return []
}

/// Creates the directory at `path` and any missing parent directories.
pub fn mkdir_all(path: &str) fails str {}

/// Creates a new temporary directory and returns its path.
pub fn make_temp_dir() -> str fails str {
    return str("")
}

/// Returns the canonical absolute path of `path`, resolving symbolic links.
pub fn real_path(path: &str) -> str fails str {
    return str("")
}

/// Deletes the file or empty directory at `path`.
pub fn remove(path: &str) fails str {}

/// Moves or renames `from` to `to`.
pub fn rename(from: &str, to: &str) fails str {}
"#;

const STD_EXEC_KR: &str = r#"/// Running child processes without a shell.

/// The captured result of running a child process.
pub struct Output {
    /// Exit status code, or `-1` if terminated by a signal or timeout.
    pub code: int
    /// Captured standard output as UTF-8 text.
    pub stdout: str
    /// Captured standard error as UTF-8 text.
    pub stderr: str
    /// True if the process was killed because it exceeded `timeout_ms`.
    pub timed_out: bool
    /// True if output was truncated after reaching the capture limit.
    pub cut: bool
}

/// Runs `program` with `args` (no shell). Pass a negative `timeout_ms` for no timeout.
pub fn run(program: &str, args: &[str], timeout_ms: int) -> Output fails str {
    return Output(code: 0, stdout: str(""), stderr: str(""), timed_out: false, cut: false)
}

/// Runs `program` with `args`, feeding `input` to its stdin and using `dir` as working directory
/// (empty string keeps the current directory). Pass a negative `timeout_ms` for no timeout.
pub fn run_with_input(
    program: &str,
    args: &[str],
    input: &str,
    dir: &str,
    timeout_ms: int,
) -> Output fails str {
    return Output(code: 0, stdout: str(""), stderr: str(""), timed_out: false, cut: false)
}
"#;

const RUNTIME_FILES: &[(&str, &str, &str)] = &[
    ("clock", "clock.kr", STD_CLOCK_KR),
    ("exec", "exec.kr", STD_EXEC_KR),
    ("fs", "fs.kr", STD_FS_KR),
    ("os", "os.kr", STD_OS_KR),
];

/// All bundled standard library module names in sorted order.
pub fn module_names() -> Vec<&'static str> {
    let mut names: Vec<&'static str> = pure::MODULES.to_vec();
    for &(m, _, _) in RUNTIME_FILES {
        if !names.contains(&m) {
            names.push(m);
        }
    }
    names.sort_unstable();
    names
}

/// True if `name` (such as `"collections"` or `"fs"`) is a bundled standard library module.
pub fn has_module(name: &str) -> bool {
    pure::MODULES.binary_search(&name).is_ok()
        || RUNTIME_FILES.iter().any(|&(m, _, _)| m == name)
}

/// The `(file_name, source_text)` entries for a bundled module, in sorted file-name order.
pub fn files(module: &str) -> impl Iterator<Item = (&'static str, &'static str)> {
    pure::FILES
        .iter()
        .chain(RUNTIME_FILES.iter())
        .filter(move |&&(m, _, _)| m == module)
        .map(|&(_, file, src)| (file, src))
}

/// The virtual path used for a bundled standard library file in `Project::files` and diagnostics.
pub fn virtual_path(module: &str, file_name: &str) -> PathBuf {
    PathBuf::from(format!("<std>/{module}/{file_name}"))
}

/// Comma-separated list of bundled `std/*` module paths for diagnostics.
pub fn available_list() -> String {
    module_names()
        .into_iter()
        .map(|name| format!("\"std/{name}\""))
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expected_modules_are_bundled_and_sorted() {
        for expected in [
            "clock",
            "collections",
            "docs",
            "encoding",
            "exec",
            "fs",
            "hash",
            "http",
            "json",
            "markdown",
            "os",
            "path",
            "template",
        ] {
            assert!(has_module(expected), "missing bundled module {expected}");
            assert!(
                files(expected).next().is_some(),
                "bundled module {expected} has no files"
            );
        }
        assert!(!has_module("website"));
        assert!(!has_module("main"));
        let names = module_names();
        assert!(names.windows(2).all(|w| w[0] < w[1]));
        assert!(pure::MODULES.windows(2).all(|w| w[0] < w[1]));
        assert!(pure::FILES.windows(2).all(|w| (w[0].0, w[0].1) < (w[1].0, w[1].1)));
        assert!(RUNTIME_FILES.windows(2).all(|w| (w[0].0, w[0].1) < (w[1].0, w[1].1)));
        for &(module, file, src) in pure::FILES.iter().chain(RUNTIME_FILES.iter()) {
            assert!(has_module(module));
            assert!(file.ends_with(".kr"));
            assert!(!src.is_empty());
        }
    }
}
