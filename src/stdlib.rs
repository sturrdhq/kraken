//! Bundled standard library modules (pure-Kraken and C-runtime-backed).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::OnceLock;

mod pure {
    include!(concat!(env!("OUT_DIR"), "/stdlib_files.rs"));
}

static STD_OS_KR: &str = r#"/// Command-line arguments, environment variables, working directory, machine info, standard input, collected output, stderr, random bytes, and process exit.
// The implementations of these functions live in the Kraken runtime; the bodies below are placeholders.

/// Returns the command-line arguments passed to this program, starting with the program name.
pub fn args() -> [str] {
    return []
}

/// Returns the value of an environment variable, or `none` if it is not set.
pub fn env(name: &str) -> str? {
    return none
}

/// A single environment variable name and value.
pub struct EnvVar {
    /// The variable name.
    pub name: str
    /// The variable value.
    pub value: str
}

/// Returns all environment variables sorted by name.
/// Fails if any variable name or value is not valid UTF-8.
pub fn env_all() -> [EnvVar] fails str {
    return []
}

/// Returns the current working directory as an absolute path.
pub fn cwd() -> str fails str {
    return str("")
}

/// Changes the current working directory for the entire process.
/// Avoid calling this while other tasks open files using relative paths.
pub fn chdir(path: &str) fails str {}

/// Returns the operating system process ID of this program.
pub fn pid() -> int {
    return 0
}

/// Returns the number of CPU cores available to this process (at least 1),
/// respecting Linux CPU affinity and cgroup CPU limits (rounded down).
pub fn cpu_count() -> int {
    return 1
}

/// Returns the host name of this machine.
pub fn hostname() -> str fails str {
    return str("")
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

/// Reads all remaining standard input as UTF-8 text, up to 16 MiB.
/// Fails if input exceeds 16 MiB (partial input is consumed).
pub fn read_stdin() -> str fails str {
    return str("")
}

/// Reads all remaining standard input as UTF-8 text, up to `max` bytes.
/// Fails if input exceeds `max` bytes (partial input is consumed).
pub fn read_stdin_max(max: usize) -> str fails str {
    return str("")
}

/// Reads all remaining standard input as raw bytes, up to 16 MiB.
/// Fails if input exceeds 16 MiB (partial input is consumed).
pub fn read_stdin_bytes() -> [u8] fails str {
    return []
}

/// Reads all remaining standard input as raw bytes, up to `max` bytes.
/// Fails if input exceeds `max` bytes (partial input is consumed).
pub fn read_stdin_bytes_max(max: usize) -> [u8] fails str {
    return []
}

/// Writes `text` followed by a newline to standard error.
pub fn eprint(text: &str) {}

/// Flushes buffered standard output immediately.
pub fn flush() {}

/// Returns `len` cryptographically secure random bytes from the operating system.
pub fn random_bytes(len: usize) -> [u8] {
    return []
}

/// Flushes output and exits the process with `code` (0..255; out-of-range values exit with 255).
pub fn exit(code: int) {}

/// Returns a writer for standard output that collects what it gets, which is much faster than many calls of `print`.
/// ```
/// let mut out = os.output()
/// for n in 0..400000 { out.write_str(f"{n}\n") }
/// ```
pub fn output() -> Writer {
    return Writer(raw: 0)
}

/// Returns a writer for standard error that collects what it gets, see `output`.
pub fn errors() -> Writer {
    return Writer(raw: 0)
}

/// Collects text and bytes, and writes them in large pieces: when it is full, at `flush`, at the end of its scope, and when
/// the program ends, also through `exit` or a panic. If somebody stops the program from outside, such as with
/// ctrl-C or `kill`, what is still collected is lost.
///
/// When it is full, it only writes whole lines, so lines of several tasks don't mix, unless one is longer than 64 KB.
/// `print`, `eprint` and `read_line` first write what the same task has collected, so everything comes in the right order.
/// C code that writes by itself doesn't do that, so call `flush` before it.
pub struct Writer {
    raw: usize

    /// Adds `text`. It can't tell an error, such as a full disk, but the next `flush` does.
    pub fn write_str(&mut self, text: &str) {}

    /// Adds all bytes of `data`, which don't have to be text. It can't tell an error, but the next `flush` does.
    pub fn write_all(&mut self, data: &[u8]) {}

    /// Writes what is collected now. Fails with the first error since the writer was made. After an error, nothing more
    /// is written, and every `flush` fails.
    pub fn flush(&mut self) fails str {}

    /// Writes what is collected (also runs automatically at end of scope). If that fails, or an earlier write has, and no
    /// `flush` has told it, there is a message on standard error, and the program doesn't end with exit code 0. As for
    /// `print`, it is no reason for a message if nobody reads the output any more, as with `| head`.
    pub auto fn close(self) {}
}

impl Debug for Writer {
    fn string(&self) -> str { return f"Writer(..)" }
}
"#;

static STD_C_KR: &str = r#"/// Texts, bytes and other values for functions that are written in C, which `extern "C"` declares.

/// Returns `s` with the zero byte after it that ends every text in C. Pass it to a `*u8` with `&`.
/// Returns `none` if `s` has a zero byte in it, because the text would end there for C.
pub fn text(s: &str) -> [u8]? {
    if s.contains("\0") { return none }
    let mut bytes: [u8] = []
    bytes.extend(s.bytes())
    bytes.push(0)
    return bytes
}

/// Copies a text that C made. It ends at its first zero byte. Returns `none` if it isn't valid UTF-8.
pub fn read_text(p: *u8) -> str? {
    return none
}

/// Copies `len` bytes that start at `p`.
pub fn read_bytes(p: *u8, len: usize) -> [u8] {
    return []
}

/// Copies the value that `p` points to, such as a struct of C or a number.
pub fn read[T](p: *T) -> T {
    while true {}
}
"#;

static STD_CLOCK_KR: &str = r#"/// Wall clock, monotonic timer, sleeping, and dates as text.
// The implementations of the functions with a placeholder as their body live in the Kraken runtime.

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

/// Reads a date like the ones from `iso_text` and returns its milliseconds since 1970, or `none` if there
/// is no such date, such as 30 February.
///
/// It reads every date of RFC 3339, also with an offset such as `2026-12-24T21:03:00+01:00`. A day alone,
/// such as `2026-12-24`, is its first moment in UTC. A time without `Z` or an offset gives `none`, because
/// nobody knows which part of the world it is for.
///
/// Years go from 0 to 9999. After the point, only the first three digits count. The second 60 is allowed,
/// and it is the first one of the next minute.
pub fn parse_iso(text: &str) -> int? {
    let all = text.bytes()
    let len = all.len()
    if len < 10 || all[4] as char != '-' || all[7] as char != '-' { return none }
    let year = two_digits(all, 0) * 100 + two_digits(all, 2)
    let month = two_digits(all, 5)
    let day = two_digits(all, 8)
    if len == 10 { return from_date(year, month, day, 0, 0, 0) }
    let between = all[10] as char
    if len < 20 || between != 'T' && between != 't' && between != ' ' { return none }
    let mut unix_ms = moment(year, month, day, all, 11) else { return none }
    let mut at = 19usize
    if all[19] as char == '.' {
        at = 20
        let mut worth = 100
        while at < len && all[at] >= 48 && all[at] <= 57 {
            unix_ms += (all[at] - 48) as int * worth
            worth /= 10
            at += 1
        }
        if at == 20 || at == len { return none }
    }
    let zone = all[at] as char
    if zone == 'Z' || zone == 'z' { return at + 1 == len ? unix_ms : none }
    if at + 6 != len || zone != '+' && zone != '-' || all[at + 3] as char != ':' { return none }
    let hours = two_digits(all, at + 1)
    let minutes = two_digits(all, at + 4)
    if hours > 23 || minutes > 59 { return none }
    let offset = (hours * 60 + minutes) * 60000
    return zone == '+' ? unix_ms - offset : unix_ms + offset
}

/// Reads the date of an HTTP header such as `If-Modified-Since` and returns its milliseconds since 1970,
/// or `none` if there is no such date.
///
/// It also reads the two older forms that HTTP still allows: `Sunday, 06-Nov-94 08:49:37 GMT` and
/// `Sun Nov  6 08:49:37 1994`. A year with two digits is never more than 50 years ahead of this one.
///
/// It doesn't check whether the date is on that day of the week. For a date before 1970, the number is
/// negative. The second 60 is allowed, and it is the first one of the next minute.
pub fn parse_http_date(text: &str) -> int? {
    let all = text.bytes()
    let len = all.len()
    if len == 24 {
        // Sun Nov  6 08:49:37 1994
        if !is_weekday(all[..3], false) || !is_space(all, 3) || !is_space(all, 7) { return none }
        if !is_space(all, 10) || !is_space(all, 19) { return none }
        let day = is_space(all, 8) ? two_digits(&[48, all[9]], 0) : two_digits(all, 8)
        let year = two_digits(all, 20) * 100 + two_digits(all, 22)
        return moment(year, month_at(all, 4), day, all, 11)
    }
    // Sun, 06 Nov 1994 08:49:37 GMT, or Sunday, 06-Nov-94 08:49:37 GMT
    if len < 29 { return none }
    let is_old = len > 29
    let comma = is_old ? len - 24 : 3
    if !is_weekday(all[..comma], is_old) || all[comma] as char != ',' { return none }
    if !is_space(all, comma + 1) || !is_space(all, len - 13) || all[len - 4..] != " GMT".bytes() {
        return none
    }
    let between = is_old ? '-' : ' '
    if all[comma + 4] as char != between || all[comma + 8] as char != between { return none }
    let mut year = two_digits(all, comma + 9)
    if !is_old {
        year = year * 100 + two_digits(all, 14)
    } else if year < 100 {
        let latest = this_year() + 50
        year = latest - (latest - year) % 100
    }
    return moment(year, month_at(all, comma + 5), two_digits(all, comma + 2), all, len - 12)
}

/// Adds the time at `at`, such as `20:03:00`, to a day. The second 60 is allowed, because some years have one
/// more second, and it counts as the first one of the next minute.
fn moment(year: int, month: int, day: int, all: &[u8], at: usize) -> int? {
    if all[at + 2] as char != ':' || all[at + 5] as char != ':' { return none }
    let hour = two_digits(all, at)
    let minute = two_digits(all, at + 3)
    let second = two_digits(all, at + 6)
    if second != 60 { return from_date(year, month, day, hour, minute, second) }
    let before = from_date(year, month, day, hour, minute, 59) else { return none }
    return before + 1000
}

/// Returns `none` if there is no such date or time, or if the year isn't from 0 to 9999.
fn from_date(year: int, month: int, day: int, hour: int, minute: int, second: int) -> int? {
    return none
}

/// The year that it is now, in UTC.
fn this_year() -> int {
    return 0
}

/// Whether it is a name such as `Sun`, or `Sunday` if `is_whole`.
fn is_weekday(name: &[u8], is_whole: bool) -> bool {
    let first = three_letters(name, 0)
    let names = "SunMonTueWedThuFriSat".bytes()
    for i in 0usize..7 {
        if first == three_letters(names, i * 3) {
            let rest = ["day", "day", "sday", "nesday", "rsday", "day", "urday"]
            return is_whole ? name[3..] == rest[i].bytes() : name.len() == 3
        }
    }
    return false
}

/// Returns 1 for `Jan` and 12 for `Dec`, or 0 if there is no such month.
fn month_at(all: &[u8], at: usize) -> int {
    let name = three_letters(all, at)
    let names = "JanFebMarAprMayJunJulAugSepOctNovDec".bytes()
    for i in 0usize..12 {
        if name == three_letters(names, i * 3) { return i as int + 1 }
    }
    return 0
}

/// Three letters as one number, so that they can be compared in one step.
fn three_letters(all: &[u8], at: usize) -> int {
    return all[at] as int * 65536 + all[at + 1] as int * 256 + all[at + 2] as int
}

fn is_space(all: &[u8], at: usize) -> bool { return all[at] as char == ' ' }

/// Reads two digits. If they aren't digits, the result is too large for every part of a date.
fn two_digits(all: &[u8], at: usize) -> int {
    let tens = all[at] as int - 48
    let ones = all[at + 1] as int - 48
    return tens >= 0 && tens <= 9 && ones >= 0 && ones <= 9 ? tens * 10 + ones : 1000000
}
"#;

static STD_FS_KR: &str = r#"/// Files and directories on disk.
// The implementations of these functions live in the Kraken runtime; the bodies below are placeholders.

/// The kind of entry at a filesystem path.
pub enum FileKind {
    /// A regular file.
    File
    /// A directory.
    Dir
    /// A symbolic link (only returned when symbolic links are not followed).
    Symlink
    /// Another filesystem entry such as a socket, pipe, or device.
    Other
}

/// Metadata about a file, directory, or symbolic link.
pub struct FileInfo {
    /// The kind of filesystem entry.
    pub kind: FileKind
    /// Size in bytes.
    pub size: int
    /// Last modification time as milliseconds since the Unix epoch (1970-01-01T00:00:00Z).
    pub modified_ms: int
    /// Unix permission bits (for example `0o644` or `0o755`).
    pub mode: u32
    /// True if the path itself is a symbolic link, even when links were followed.
    pub is_symlink: bool
}

/// Reads an entire UTF-8 text file.
/// A file of more than 64 MiB can be at most half as large as the memory of the computer (or container).
/// To read a larger one, use `open`. A pipe or device can have up to 64 MiB.
pub fn read_file(path: &str) -> str fails str {
    return str("")
}

/// Reads an entire file as raw bytes, with the same limits as `read_file`.
pub fn read_bytes(path: &str) -> [u8] fails str {
    return []
}

/// An open file, from `open` (for reading), `create` (for writing) or `open_append` (for both).
/// Closed automatically when it goes out of scope.
pub struct File {
    fd: int
    can_signal: bool

    /// Adds the next bytes of the file to the end of `buf`, at most `max`, and returns how many.
    /// That can be fewer than `max`, also before the end of the file. It returns `0` only at the end.
    /// A piece of a text can end in the middle of a character. Fails if `max` is `0`.
    ///
    /// Reading starts at the beginning of the file. After a write, it goes on at the end, because both share one place.
    pub fn read(&mut self, buf: &mut [u8], max: usize) -> usize fails str {
        return 0
    }

    /// Writes all bytes of `data` to the end of the file. This is always the end that the file has at this moment, also
    /// after `truncate`, or if another program writes to it too.
    /// Each call goes to the system, so for many small pieces it is faster to join some of them first.
    /// After an error, such as a full disk, part of `data` may be in the file. `truncate` can cut that off.
    pub fn write_all(&mut self, data: &[u8]) fails str {}

    /// Writes all bytes of `text` to the end of the file. The same as `write_all` otherwise.
    pub fn write_str(&mut self, text: &str) fails str {}

    /// Cuts off the end, so that the file has `size` bytes. If it has fewer, zeros are added.
    pub fn truncate(&mut self, size: usize) fails str {}

    /// Waits until everything that was written to the file is on the disk. Without this, the system does it a little later:
    /// the data survives if the program ends or crashes, but not if the computer loses its power.
    /// It takes milliseconds, so call it when something is complete and not after each line.
    pub fn sync(&mut self) fails str {}

    /// Closes the file (also runs automatically at end of scope).
    /// An error that the system only reports now is lost. `sync` reports it.
    pub auto fn close(self) {}
}

/// Opens the file at `path` to read it in pieces. This works for files of any size:
///
/// ```kraken
/// import "std/fs"
///
/// fn count_lines(path: &str) -> int fails str {
///     let mut file = try fs.open(path)
///     let mut part: [u8] = []
///     let mut lines = 0
///     while (try file.read(&mut part, 65536)) > 0 {
///         for byte in part {
///             if byte == 10 { lines += 1 }
///         }
///         part.clear()
///     }
///     return lines
/// }
/// ```
pub fn open(path: &str) -> File fails str {
    return File(fd: -1, can_signal: false)
}

/// Creates the file at `path` for writing, and keeps it open. If it exists, everything in it is removed.
/// To write everything at once, use `write_file`.
pub fn create(path: &str) -> File fails str {
    return File(fd: -1, can_signal: false)
}

/// Opens the file at `path` for reading and for adding to its end, and creates it if it does not exist.
/// Nothing in it is removed. If the program may write to the file but not read it, only `read` fails.
///
/// ```kraken
/// import "std/fs"
///
/// /// A log in which a line only counts with its line break. If the computer stopped while the last one was written, its
/// /// first part is cut off here.
/// fn open_log(path: &str) -> fs.File fails str {
///     let mut file = try fs.open_append(path)
///     let mut part: [u8] = []
///     let mut size = 0usize
///     let mut whole = 0usize
///     while (try file.read(&mut part, 65536)) > 0 {
///         for byte in part {
///             size += 1
///             if byte == 10 { whole = size }
///         }
///         part.clear()
///     }
///     if whole < size { try file.truncate(whole) }
///     return file
/// }
///
/// fn main() fails str {
///     let mut log = try open_log("news.log")
///     try log.write_str("started\n")
///     try log.sync()
/// }
/// ```
pub fn open_append(path: &str) -> File fails str {
    return File(fd: -1, can_signal: false)
}

/// Creates or replaces the file at `path` with `text`.
pub fn write_file(path: &str, text: &str) fails str {}

/// Creates or replaces the file at `path` with raw `data` bytes.
pub fn write_bytes(path: &str, data: &[u8]) fails str {}

/// Appends `text` to the file at `path`, creating it if it does not exist.
pub fn append_file(path: &str, text: &str) fails str {}

/// Appends raw `data` bytes to the file at `path`, creating it if it does not exist.
pub fn append_bytes(path: &str, data: &[u8]) fails str {}

/// Makes an empty file that only its owner can read and write, for `http.save`. If there already is something with this
/// name, also a link, it fails.
fn make_private(path: &str) fails str {}

/// Copies the regular file at `from` to `to`, replacing `to` if it exists.
/// Preserves permissions when creating a new file and fails if both paths refer to the same file
/// (including through symbolic links). If copying fails partway through, partial data may remain in `to`.
pub fn copy_file(from: &str, to: &str) fails str {}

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

/// Returns metadata for `path`, following symbolic links.
pub fn metadata(path: &str) -> FileInfo fails str {
    return FileInfo(kind: FileKind.Other, size: 0, modified_ms: 0, mode: 0, is_symlink: false)
}

/// Returns metadata for `path` without following a final symbolic link.
pub fn symlink_metadata(path: &str) -> FileInfo fails str {
    return FileInfo(kind: FileKind.Other, size: 0, modified_ms: 0, mode: 0, is_symlink: false)
}

/// Sets Unix permission bits on `path` (up to `0o7777`, such as `0o755`), following symbolic links.
pub fn chmod(path: &str, mode: u32) fails str {}

/// Returns the sorted entry names in the directory at `path` (excluding `.` and `..`).
pub fn list_dir(path: &str) -> [str] fails str {
    return []
}

/// Creates a single new directory at `path`. Fails if it already exists or its parent is missing.
pub fn mkdir(path: &str) fails str {}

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

/// Creates a symbolic link at `path` pointing to `target` (`target` does not need to exist).
/// Relative `target` paths are resolved relative to the link's parent directory.
pub fn symlink(target: &str, path: &str) fails str {}

/// Returns the target path stored in the symbolic link at `path`.
pub fn read_link(path: &str) -> str fails str {
    return str("")
}

/// Deletes the file or empty directory at `path`.
pub fn remove(path: &str) fails str {}

/// Deletes a file, symbolic link, or directory and all of its contents.
/// Symbolic links are removed without deleting what they point to.
/// Fails if `path` does not exist, or if `path` is `"/"` or ends in `"."` or `".."`.
/// If deletion fails partway through, part of the directory may already be gone.
pub fn remove_all(path: &str) fails str {}

/// Moves or renames `from` to `to`.
pub fn rename(from: &str, to: &str) fails str {}
"#;

static STD_EXEC_KR: &str = r#"/// Running child processes without a shell.
// The implementations of these functions live in the Kraken runtime; the bodies below are placeholders.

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

static STD_NET_KR: &str = r#"/// TCP, UDP, and Unix domain socket networking, idle connection parking, and graceful shutdown signals.
// The implementations of these functions live in the Kraken runtime; the bodies below are placeholders.

/// A listening TCP socket. Closed automatically when it goes out of scope.
pub struct TcpListener {
    fd: int

    /// Binds a TCP listener to `host` and `port` (empty `host` listens on all interfaces; port `0` picks a free port).
    pub fn bind(host: &str, port: u16) -> TcpListener fails str {
        return TcpListener(fd: -1)
    }

    /// Returns the local port this listener is bound to (useful after binding port `0`).
    pub fn port(&self) -> u16 {
        return 0
    }

    /// Waits up to `timeout_ms` (negative for no limit) for the next incoming connection.
    pub fn accept(&self, timeout_ms: int) -> TcpStream fails str {
        return TcpStream(fd: -1, peer_ip: str(""), peer_port: 0)
    }

    /// Closes the listening socket immediately (safe to call more than once).
    pub fn close_now(&mut self) {}

    /// Closes the listening socket (also runs automatically at end of scope).
    pub auto fn close(self) {}
}

/// Why a parked connection resumed.
pub enum WakeReason {
    /// Data arrived, the peer closed the connection, or an error is ready to read. After `park_writing_with`, there is
    /// room to write, or an error that `write_some` returns.
    Ready
    /// None of this happened before `timeout_ms` elapsed.
    TimedOut
    /// Graceful shutdown was requested via `stop()` or `stop_on_signals()`.
    Stopped
    /// The socket was closed before any event arrived, or the system had no room to wait for one, such as with too many
    /// open files. Either way, let go of the connection.
    Closed
}

/// Adds what is there to the end of `buf`, at most `max` bytes, and returns how many. `0` is the end of the connection, and
/// `-1` says that nothing is there yet. It never waits.
fn read_now(stream: &mut TcpStream, buf: &mut [u8], max: usize) -> int fails str { return -1 }

/// `TcpStream.park_with` for a `handler` that first reads without waiting, and parks again if nothing is there. So nobody asks
/// the system before the task starts. A report can come late, when somebody has already read what it was about.
fn park_to_try[A](stream: TcpStream, timeout_ms: int, state: A, handler: fn(TcpStream, A, WakeReason)) {}

/// One more handle of `stream`, as nothing but the number of the connection. `stream_of` has to give it back, or the
/// connection never closes. It is for whoever keeps one for a long time, because a whole stream also has the address.
/// It doesn't count in `readers_of`.
fn number_of(stream: &TcpStream) -> int { return -1 }

/// How many handles of this connection can read. If it is only this one, nobody else can make another.
fn readers_of(stream: &TcpStream) -> int { return 1 }

/// The caller promises that `stream`, which `share` has made, never reads. So `readers_of` doesn't count it.
/// Returns what `reads_again` needs. That has to run before the stream is closed, or a reader is missing in the number.
fn reads_no_more(stream: &TcpStream) -> int { return -1 }

fn reads_again(number: int) {}

/// The handle that `number_of` has made, without the address.
fn stream_of(number: int) -> TcpStream {
    reads_again(number)
    return TcpStream(fd: number, peer_ip: str(""), peer_port: 0)
}

/// A connected TCP stream. Closed automatically when it goes out of scope.
/// Two tasks can share one connection via `share` (one reading and one writing).
pub struct TcpStream {
    fd: int
    /// The remote peer IP address (e.g. `"127.0.0.1"` or `"::1"`).
    pub peer_ip: str
    /// The remote peer TCP port.
    pub peer_port: u16

    /// Connects to `host` and `port` within `timeout_ms` (negative for no limit).
    pub fn connect(host: &str, port: u16, timeout_ms: int) -> TcpStream fails str {
        return TcpStream(fd: -1, peer_ip: str(""), peer_port: 0)
    }

    /// Waits up to `timeout_ms` (negative for no limit) until data is readable, EOF arrives,
    /// or graceful shutdown is requested via `stop()` / `stop_on_signals()`.
    pub fn wait(&self, timeout_ms: int) fails str {}

    /// Reads up to `max` bytes into `buf`, waiting up to `timeout_ms`. Returns `0` on EOF.
    pub fn read(&mut self, buf: &mut [u8], max: usize, timeout_ms: int) -> usize fails str {
        return 0
    }

    /// Writes all bytes of `data` within `timeout_ms`.
    /// If another task is writing on a cloned handle, waits for that write to finish before the timeout starts.
    /// `shutdown` ends both.
    /// After an error, also when the time is over, part of `data` may have been sent. So if there are several handles,
    /// no further writes succeed on any of them.
    pub fn write_all(&mut self, data: &[u8], timeout_ms: int) fails str {}

    /// Writes all bytes of `text` within `timeout_ms`.
    /// Shares the same concurrency and error behavior as `write_all`.
    pub fn write_str(&mut self, text: &str, timeout_ms: int) fails str {}

    /// Sends `first` and then `rest`. The time starts again after every `part` bytes, so a slow reader has
    /// enough time.
    /// `timeout_ms` must be enough for about 500 KB, however small `part` is, because the system of the other side can
    /// report in steps what has been read. Fails if `part` is `0`.
    /// Shares the same concurrency and error behavior as `write_all`.
    pub fn write_parts(&mut self, first: &[u8], rest: &[u8], part: usize, timeout_ms: int) fails str {}

    /// Sends as much of `first` and then of `rest` as there is room for right now, and never waits. Returns how many
    /// bytes of both together that was, or `0` if there is no room. The next write must go on with exactly the bytes
    /// after these.
    ///
    /// It also fails while another handle writes, with the error `Another handle is writing`. That sends nothing, and the
    /// connection is still good. After any other error it is of no more use.
    pub fn write_some(&mut self, first: &[u8], rest: &[u8]) -> usize fails str {
        return 0
    }

    /// Tells how much of what was sent hasn't arrived yet, also later, while the stream is parked.
    pub fn sending(&self) -> Sending { return Sending(fd: self.fd) }

    /// Half-closes the write side of the TCP connection (reading still works).
    /// If another task is writing on a cloned handle, waits for that write to finish.
    pub fn shutdown_write(&mut self) fails str {}

    /// Parks an idle connection without holding a task stack while waiting.
    /// Process any data already read before calling this; the runtime only watches for unread data.
    /// Moves `self` into the runtime, and `handler(stream, reason)` runs exactly once in a new task
    /// (`sync.wait_all` waits for it). Pass a negative `timeout_ms` for no limit.
    pub fn park(self, timeout_ms: int, handler: fn(TcpStream, WakeReason)) {}

    /// Parks an idle connection with one extra owned value `state` (which cannot contain borrows).
    /// Process any data already read before calling this; the runtime only watches for unread data.
    /// Moves `self` and `state` into the runtime, and `handler(stream, state, reason)` runs exactly once
    /// in a new task (`sync.wait_all` waits for it). Pass a negative `timeout_ms` for no limit.
    pub fn park_with[A](
        self,
        timeout_ms: int,
        state: A,
        handler: fn(TcpStream, A, WakeReason),
    ) {}

    /// Parks a connection until there is room to write, without holding a task stack while waiting. Use it when
    /// `write_some` has returned `0`. Moves `self` and `state` (which cannot contain borrows) into the runtime, and
    /// `handler(stream, state, reason)` runs exactly once in a new task (`sync.wait_all` waits for it). Pass a negative
    /// `timeout_ms` for no limit.
    ///
    /// The system only reports room after the other side has read a lot. So after `TimedOut`, try `write_some` once
    /// more before you give up.
    ///
    /// After `stop()` it always resumes at once with `Stopped`, so send the rest with `write_parts` and a short limit
    /// then, instead of parking again.
    pub fn park_writing_with[A](
        self,
        timeout_ms: int,
        state: A,
        handler: fn(TcpStream, A, WakeReason),
    ) {}

    /// Returns another handle to the same TCP connection so one task can read while others write. Two that write at
    /// once wait for each other. Only one of them should read, because whoever reads first gets the next bytes.
    /// The connection stays open until the last handle is closed. `shutdown` ends it for all of them.
    pub fn share(&self) -> TcpStream {
        return TcpStream(fd: -1, peer_ip: str(""), peer_port: 0)
    }

    /// Ends the connection at once for all handles and in both directions. Whoever waits on it, or has parked it, wakes
    /// up as if the other side had left: `read` returns `0` or fails, on Linux after the bytes that were already there.
    /// Writing fails.
    ///
    /// What was written before can get lost: if the other side sends anything after this, Linux resets the connection.
    /// For a clean end, use `shutdown_write`.
    pub fn shutdown(&self) {}

    /// Releases this handle immediately (safe to call more than once).
    /// If this is the last handle, drains and closes the connection, waiting up to `timeout_ms`.
    pub fn close_now(&mut self, timeout_ms: int) {}

    /// Releases this handle (also runs automatically at end of scope). The last one closes the connection.
    pub auto fn close(self) {}
}

/// What a connection still has to send, from `TcpStream.sending`. It doesn't keep the connection open, and is of no use
/// after it has been closed.
pub struct Sending {
    fd: int

    /// How many bytes the other side hasn't confirmed yet, or `none` if the system can't tell. If nothing is being sent and
    /// this gets smaller, the other side reads. The system knows that much sooner than there is room to write again.
    pub fn unconfirmed(&self) -> usize? {
        let left = unconfirmed_bytes(self.fd)
        return left < 0 ? none : left as usize
    }
}

fn unconfirmed_bytes(_fd: int) -> int { return -1 }

/// A listening Unix domain socket for local inter-process connections.
/// Closed automatically when it goes out of scope (the socket file stays on disk).
pub struct UnixListener {
    fd: int

    /// Creates a Unix socket at `path` and starts listening.
    /// Replaces a stale socket file if no server is listening on it.
    /// Path length is limited to 103 bytes on macOS and 107 bytes on Linux.
    pub fn bind(path: &str) -> UnixListener fails str {
        return UnixListener(fd: -1)
    }

    /// Waits up to `timeout_ms` (negative for no limit) for the next incoming connection.
    /// Fails with a stop error if `stop()` or a shutdown signal is triggered.
    pub fn accept(&self, timeout_ms: int) -> UnixStream fails str {
        return UnixStream(fd: -1)
    }

    /// Closes the listening socket immediately (safe to call more than once).
    pub fn close_now(&mut self) {}

    /// Closes the listening socket (also runs automatically at end of scope).
    pub auto fn close(self) {}
}

/// A connected Unix domain stream socket. Closed automatically when it goes out of scope.
pub struct UnixStream {
    fd: int

    /// Connects to the Unix socket at `path` within `timeout_ms` (negative for no limit).
    pub fn connect(path: &str, timeout_ms: int) -> UnixStream fails str {
        return UnixStream(fd: -1)
    }

    /// Waits up to `timeout_ms` (negative for no limit) until data is readable, EOF arrives,
    /// or graceful shutdown is requested via `stop()` / `stop_on_signals()`.
    pub fn wait(&self, timeout_ms: int) fails str {}

    /// Reads up to `max` bytes into `buf`, waiting up to `timeout_ms`. Returns `0` on EOF.
    pub fn read(&mut self, buf: &mut [u8], max: usize, timeout_ms: int) -> usize fails str {
        return 0
    }

    /// Writes all bytes of `data` within `timeout_ms`.
    pub fn write_all(&mut self, data: &[u8], timeout_ms: int) fails str {}

    /// Writes all bytes of `text` within `timeout_ms`.
    pub fn write_str(&mut self, text: &str, timeout_ms: int) fails str {}

    /// Half-closes the write side of the connection (reading still works).
    pub fn shutdown_write(&mut self) fails str {}

    /// Parks an idle connection without holding a task stack while waiting.
    /// Process any data already read before calling this; the runtime only watches for unread data.
    /// Moves `self` into the runtime, and `handler(stream, reason)` runs exactly once in a new task
    /// (`sync.wait_all` waits for it). Pass a negative `timeout_ms` for no limit.
    pub fn park(self, timeout_ms: int, handler: fn(UnixStream, WakeReason)) {}

    /// Parks an idle connection with one extra owned value `state` (which cannot contain borrows).
    /// Process any data already read before calling this; the runtime only watches for unread data.
    /// Moves `self` and `state` into the runtime, and `handler(stream, state, reason)` runs exactly once
    /// in a new task (`sync.wait_all` waits for it). Pass a negative `timeout_ms` for no limit.
    pub fn park_with[A](
        self,
        timeout_ms: int,
        state: A,
        handler: fn(UnixStream, A, WakeReason),
    ) {}

    /// Drains and closes the connection immediately, waiting up to `timeout_ms`.
    pub fn close_now(&mut self, timeout_ms: int) {}

    /// Closes the connection and frees its resources (also runs automatically at end of scope).
    pub auto fn close(self) {}
}

/// A received UDP datagram and the address of its sender.
pub struct Datagram {
    /// The received payload bytes.
    pub data: [u8]
    /// The sender IP address (for example `"127.0.0.1"` or `"::1"`).
    pub peer_ip: str
    /// The sender UDP port.
    pub peer_port: u16
    // Private address fields (such as IPv6 scope ID) used by `UdpSocket.reply`.
    scope: u32
}

/// A UDP socket for sending and receiving datagrams.
/// Closed automatically when it goes out of scope.
pub struct UdpSocket {
    fd: int

    /// Binds a UDP socket to `host` and `port` (empty `host` listens on all interfaces; port `0` picks a free port).
    pub fn bind(host: &str, port: u16) -> UdpSocket fails str {
        return UdpSocket(fd: -1)
    }

    /// Returns the local port this socket is bound to (useful after binding port `0`).
    pub fn port(&self) -> u16 {
        return 0
    }

    /// Waits up to `timeout_ms` (negative for no limit) until a datagram is readable
    /// or graceful shutdown is requested via `stop()` / `stop_on_signals()`.
    pub fn wait(&self, timeout_ms: int) fails str {}

    /// Sends `data` (at most 65,507 bytes) as one UDP datagram to `host` and `port` within `timeout_ms`.
    /// When answering a received datagram (especially from a link-local IPv6 address), use `reply` instead.
    pub fn send_to(&self, data: &[u8], host: &str, port: u16, timeout_ms: int) fails str {}

    /// Sends `text` (at most 65,507 bytes) as one UDP datagram to `host` and `port` within `timeout_ms`.
    /// When answering a received datagram (especially from a link-local IPv6 address), use `reply_str` instead.
    pub fn send_str_to(&self, text: &str, host: &str, port: u16, timeout_ms: int) fails str {}

    /// Sends `data` (at most 65,507 bytes) back to the sender of `to` within `timeout_ms`,
    /// preserving the network scope for link-local IPv6 addresses.
    pub fn reply(&self, to: &Datagram, data: &[u8], timeout_ms: int) fails str {}

    /// Sends `text` (at most 65,507 bytes) back to the sender of `to` within `timeout_ms`,
    /// preserving the network scope for link-local IPv6 addresses.
    pub fn reply_str(&self, to: &Datagram, text: &str, timeout_ms: int) fails str {}

    /// Receives one UDP datagram of at most `max` bytes, waiting up to `timeout_ms`.
    /// If a received datagram is larger than `max` bytes, it is discarded and this call fails.
    pub fn recv_from(&self, max: usize, timeout_ms: int) -> Datagram fails str {
        return Datagram(data: [], peer_ip: str(""), peer_port: 0, scope: 0)
    }

    /// Receives one UDP datagram of at most `max` bytes, waiting up to `timeout_ms`
    /// or until graceful shutdown is requested via `stop()` / `stop_on_signals()`.
    /// If a received datagram is larger than `max` bytes, it is discarded and this call fails.
    pub fn recv_from_or_stop(&self, max: usize, timeout_ms: int) -> Datagram fails str {
        return Datagram(data: [], peer_ip: str(""), peer_port: 0, scope: 0)
    }

    /// Closes the UDP socket immediately (safe to call more than once).
    pub fn close_now(&mut self) {}

    /// Closes the UDP socket (also runs automatically at end of scope).
    pub auto fn close(self) {}
}

/// Installs SIGTERM/SIGINT handlers that wake `TcpListener.accept`, `UnixListener.accept`,
/// `wait`, `UdpSocket.recv_from_or_stop`, and parked connections with a stop event.
pub fn stop_on_signals() fails str {}

/// Signals all waiting `TcpListener.accept`, `UnixListener.accept`, `wait`,
/// `UdpSocket.recv_from_or_stop`, and parked connections in this process to stop.
pub fn stop() fails str {}

/// Returns `true` if a graceful stop has been requested.
pub fn stopping() -> bool {
    return false
}

/// How many milliseconds ago a graceful stop was requested, or `none` as long as `stopping()` is `false`.
/// Only the first request counts, also if others follow. A task that hears of the stop late can use this
/// to count its time limit from the stop itself.
pub fn stopping_ms() -> int? {
    return none
}
"#;

static STD_SQLITE_KR: &str = r#"/// Embedded SQLite 3 database with WAL mode, prepared statements, transactions, and FTS5 search.
// The implementations of these functions live in the Kraken runtime; the bodies below are placeholders.

/// An open SQLite database connection. Closed automatically when it goes out of scope.
pub struct Db {
    raw: usize

    /// Opens or creates a SQLite database at `path` (or `":memory:"`) with WAL mode and a 5s busy timeout.
    pub fn open(path: &str) -> Db fails str {
        return Db(raw: 0)
    }

    /// Opens an existing SQLite database at `path` in read-only mode.
    pub fn open_readonly(path: &str) -> Db fails str {
        return Db(raw: 0)
    }

    /// Executes one or more SQL statements without returning rows.
    pub fn exec(&self, sql: &str) fails str {}

    /// Prepares a single SQL statement for parameter binding and row iteration.
    pub fn prepare(&self, sql: &str) -> Stmt fails str {
        return Stmt(raw: 0)
    }

    /// Begins a deferred transaction (`BEGIN`).
    pub fn begin(&self) fails str {}

    /// Begins an immediate write transaction (`BEGIN IMMEDIATE`).
    pub fn begin_write(&self) fails str {}

    /// Commits the current transaction.
    pub fn commit(&self) fails str {}

    /// Rolls back the current transaction (no-op if no transaction is active).
    pub fn rollback(&self) fails str {}

    /// Returns `true` if this connection is currently inside a transaction.
    pub fn in_transaction(&self) -> bool {
        return false
    }

    /// Returns the number of rows modified by the most recent INSERT, UPDATE, or DELETE.
    pub fn changes(&self) -> int {
        return 0
    }

    /// Returns the rowid of the most recently inserted row, or `0`.
    pub fn last_id(&self) -> int {
        return 0
    }

    /// Closes the database handle (also runs automatically at end of scope).
    pub auto fn close(self) {}
}

impl Debug for Db {
    fn string(&self) -> str { return f"Db(..)" }
}

/// A prepared SQLite statement. Finalized automatically when it goes out of scope.
pub struct Stmt {
    raw: usize

    /// Binds SQL NULL to 1-based parameter `index`.
    pub fn bind_null(&mut self, index: int) fails str {}

    /// Binds an integer to 1-based parameter `index`.
    pub fn bind_int(&mut self, index: int, value: int) fails str {}

    /// Binds a float to 1-based parameter `index` (NaN is rejected).
    pub fn bind_float(&mut self, index: int, value: float) fails str {}

    /// Binds UTF-8 text to 1-based parameter `index`.
    pub fn bind_text(&mut self, index: int, value: &str) fails str {}

    /// Binds raw bytes to 1-based parameter `index`.
    pub fn bind_bytes(&mut self, index: int, value: &[u8]) fails str {}

    /// Resets all bound parameters back to NULL.
    pub fn clear_bindings(&mut self) {}

    /// Resets the statement to the beginning and clears all bound parameters.
    pub fn reset(&mut self) {}

    /// Advances the statement by one step. Returns `true` when a row is ready, `false` when done.
    pub fn step(&mut self) -> bool fails str {
        return false
    }

    /// Returns the number of columns in the result set.
    pub fn column_count(&self) -> int {
        return 0
    }

    /// Returns `true` if 0-based column `col` in the current row is NULL.
    pub fn column_is_null(&self, col: int) -> bool {
        return true
    }

    /// Reads 0-based column `col` as an integer. Fails if not at a row or wrong type.
    pub fn column_int(&self, col: int) -> int fails str {
        return 0
    }

    /// Reads 0-based column `col` as a float. Fails if not at a row or wrong type.
    pub fn column_float(&self, col: int) -> float fails str {
        return 0.0
    }

    /// Reads 0-based column `col` as UTF-8 text. Fails if not at a row or wrong type.
    pub fn column_text(&self, col: int) -> str fails str {
        return str("")
    }

    /// Reads 0-based column `col` as raw bytes. Fails if not at a row or wrong type.
    pub fn column_bytes(&self, col: int) -> [u8] fails str {
        return []
    }

    /// Finalizes the statement (also runs automatically at end of scope).
    pub auto fn close(self) {}
}

impl Debug for Stmt {
    fn string(&self) -> str { return f"Stmt(..)" }
}

/// Quotes user-typed search words safely for an SQLite FTS5 `MATCH` parameter.
/// Returns an empty string if there are no searchable words.
pub fn fts5_quote(query: &str) -> str {
    return str("")
}
"#;

static STD_SYNC_KR: &str = r#"/// Lightweight M:N tasks, OS threads, channels, mutexes, and shared immutable data.
// The implementations of these functions live in the Kraken runtime; the bodies below are placeholders.
import { show_item, shown } from "std/traits"

/// Runs `f` in a new lightweight M:N task on the worker pool. `wait` on the task gives its result:
///
/// ```
/// let task = sync.spawn(|| count_words(&text))
/// print(task.wait())
/// ```
///
/// What the closure uses moves into the task, and numbers are copied. For anything that is still needed outside, give it
/// a `.copy()` or a `sync.shared(..)`.
///
/// Without `wait`, the task still runs to its end.
pub fn spawn[R](f: fn() -> R) -> Task[R] {
    while true {}
}

/// `spawn` for a function without a result, if nobody keeps the task.
fn spawn_only(f: fn()) {}

/// A started task that gives a `T`. For a function without a result, that is `Task[void]`, and for one that can fail
/// `Task[int fails str]`.
pub struct Task[T] {
    raw: usize

    /// Waits until the task has ended, and returns its result. If the function of the task can fail, so does this:
    /// `try task.wait()`. If the task had a panic, there is no result, so this is a panic too.
    pub fn wait(self) -> T {
        while true {}
    }

    /// Stops caring about the result. The task still runs to its end. This also happens by itself when the task goes
    /// out of scope.
    pub auto fn close(self) {}
}

/// Shows `Task(..)`, because the result can still be on its way.
impl Debug for Task[T] {
    fn string(&self) -> str { return f"Task(..)" }
}

/// Runs `f(arg)` in a new lightweight M:N task, moving `arg` into the task.
pub fn spawn1[A](f: fn(A), arg: A) {}

/// Runs `f(a, b)` in a new lightweight M:N task, moving `a` and `b` into the task.
pub fn spawn2[A, B](f: fn(A, B), a: A, b: B) {}

/// Runs `f(a, b, c)` in a new lightweight M:N task, moving `a`, `b`, and `c` into the task.
pub fn spawn3[A, B, C](f: fn(A, B, C), a: A, b: B, c: C) {}

/// Runs `f` on its own dedicated OS thread. Its result is a task, as with `spawn`.
pub fn spawn_os[R](f: fn() -> R) -> Task[R] {
    while true {}
}

/// `spawn_os` for a function without a result, if nobody keeps the task.
fn spawn_os_only(f: fn()) {}

/// Runs `f(arg)` on its own dedicated OS thread, moving `arg` into the thread.
pub fn spawn_os1[A](f: fn(A), arg: A) {}

/// Runs `f(a, b)` on its own dedicated OS thread, moving `a` and `b` into the thread.
pub fn spawn_os2[A, B](f: fn(A, B), a: A, b: B) {}

/// Runs `f(a, b, c)` on its own dedicated OS thread, moving `a`, `b`, and `c` into the thread.
pub fn spawn_os3[A, B, C](f: fn(A, B, C), a: A, b: B, c: C) {}

/// Runs a function and returns its result, or `none` if it had a panic, such as for an index that is too large. If it has
/// no result, this returns a `bool` instead: `true` if there was no panic.
///
/// ```kraken
/// let answer = sync.catch_panic(|| answer_to(&request)) else { return }
/// ```
///
/// An error isn't a panic: if the closure can fail, so can this call, with the same error. Handle that first, and then the
/// `none`: `(try sync.catch_panic(|| try answer_to(&request))) else { return }`.
///
/// The closure can use what is around it, but not change it, because that could be half changed after a panic. A
/// function with one parameter gets its value after it: `sync.catch_panic(f, value)`.
///
/// The message of the panic is still written. Everything that the function owned is closed, and then the program goes on
/// after this call. In the end, its exit code is 1. A panic while a `Mutex` is locked still ends the program,
/// because the value in it can be half changed.
///
/// In a `test`, a panic on purpose doesn't make the test fail: `assert(!sync.catch_panic(|| check(-1)))`.
pub fn catch_panic[T, R, E](f: fn(T) -> R fails E, value: T) -> R? fails E {
    return none
}

/// `catch_panic` for a function without a result.
fn catch_panic_only[T, E](f: fn(T) fails E, value: T) -> bool fails E {
    return false
}

/// Cooperatively yields the current task so other ready tasks can run.
pub fn yield_now() {}

/// Sleeps the current task for at least `ms` milliseconds without blocking a worker OS thread.
pub fn sleep_ms(ms: int) {}

/// Waits up to `timeout_ms` (negative for no limit) until all spawned tasks and OS threads finish.
/// Returns `true` if all tasks finished before the timeout.
pub fn wait_all(timeout_ms: int) -> bool {
    return true
}

/// From now on, this task belongs to the visitors of a server, and so does every task that it starts, and every one that comes
/// from those.
fn serve_visitors() {}

/// `wait_all` only for the tasks that belong to the visitors of a server.
fn wait_for_visitors(timeout_ms: int) -> bool {
    return true
}

/// Waits for all these tasks, and returns their results in the same order. If some of them fail, this still waits for
/// all, and then fails with the first error in the list. If one had a panic, this is a panic too.
pub fn wait_each[T](tasks: [Task[T]]) -> [T] {
    let mut left = tasks
    left.reverse()
    let mut results: [T] = []
    while true {
        let task = left.pop() else { return results }
        results.push(task.wait())
    }
}

/// `wait_each` for tasks that can fail.
fn wait_each_or_fail[T, E](tasks: [Task[T fails E]]) -> [T] fails E {
    let mut left = tasks
    left.reverse()
    let mut results: [T] = []
    let mut first: E? = none
    while true {
        let task = left.pop() else { break }
        let value = task.wait() else err {
            if first == none { first = err }
            continue
        }
        results.push(value)
    }
    let err = first else { return results }
    fail err
}

/// `wait_each` for tasks without a result.
fn wait_each_only(tasks: [Task[void]]) {
    let mut left = tasks
    left.reverse()
    while true {
        let task = left.pop() else { return }
        task.wait()
    }
}

/// `wait_each` for tasks without a result that can fail.
fn wait_each_only_or_fail[E](tasks: [Task[void fails E]]) fails E {
    let mut left = tasks
    left.reverse()
    let mut first: E? = none
    while true {
        let task = left.pop() else { break }
        task.wait() else err {
            if first == none { first = err }
            continue
        }
    }
    let err = first else { return }
    fail err
}

/// Sets how many tasks can be open at the same time, at least 1. One more `spawn` waits until one of them has ended.
/// If each of them waits for another one to end, that `spawn` is a panic.
///
/// Without this, it is 65,536 on macOS. On Linux it is a quarter of `vm.max_map_count`, but at least 16,384 and at
/// most 65,536.
pub fn set_task_limit(limit: usize) {}

/// A queue between tasks with two ends: what one task sends into `sender`, another one takes out of
/// `receiver`, in the same order. Give each task only the end that it needs, because the queue ends when
/// one side is gone:
///
/// ```
/// let jobs = sync.channel[str](8)
/// sync.spawn1(work, jobs.receiver)
/// for name in names {
///     if !jobs.sender.send(str(name)) { return }
/// }
/// jobs.sender.close()
/// ```
///
/// Here, `work` gets `none` from `recv` after the last job. Without the last line, or if `work` had a clone
/// of `sender`, it would wait forever.
pub struct Channel[T] {
    pub sender: Sender[T]
    pub receiver: Receiver[T]

    /// Creates a channel with room for `room` values that nobody has taken yet (`room >= 1`).
    pub fn new(room: usize) -> Channel[T] {
        while true {}
    }
}

/// Why `try_send` or `send_timeout` could not send a value. The value is still in it: `value()` gives it back.
pub enum NotSent[T] {
    /// There was no room. Only `try_send` fails with this.
    Full(value: T)
    /// There was no room before the time was over. Only `send_timeout` fails with this.
    TimedOut(value: T)
    /// All receivers are gone, so nothing can be sent any more.
    NoReceiver(value: T)

    /// The value that was not sent.
    pub fn value(self) -> T {
        when self {
            Full(value) { return value }
            TimedOut(value) { return value }
            NoReceiver(value) { return value }
        }
    }
}

/// The end of a channel that values go into. When the last one is gone, also because its task has crashed,
/// the receivers get what is left and then `none`.
pub struct Sender[T] {
    raw: usize
    _t: [T; 0]

    /// Sends `val`, waiting while there is no room. Returns `false` if all receivers are gone, and then `val` is
    /// dropped. `send_timeout(val, -1)` waits in the same way and gives the value back.
    pub fn send(&self, val: T) -> bool {
        return false
    }

    /// Sends `val` if there is room now. If not, the error has the value: see `NotSent`.
    pub fn try_send(&self, val: T) fails NotSent[T] {
        let mut ended = false
        let value = self.offer(val, 0, &mut ended) else { return }
        if ended { fail NotSent.NoReceiver(value: value) }
        fail NotSent.Full(value: value)
    }

    /// Sends `val`, waiting up to `timeout_ms` for room (negative for no limit). If it can't, the error has the
    /// value: see `NotSent`.
    pub fn send_timeout(&self, val: T, timeout_ms: int) fails NotSent[T] {
        let mut ended = false
        let value = self.offer(val, timeout_ms, &mut ended) else { return }
        if ended { fail NotSent.NoReceiver(value: value) }
        fail NotSent.TimedOut(value: value)
    }

    /// Gives `val` back if it was not sent. `ended` says whether that is because all receivers are gone.
    fn offer(&self, val: T, timeout_ms: int, ended: &mut bool) -> T? {
        return none
    }

    /// Returns another sender for the same channel, for another task. The receivers only get `none` when all
    /// senders are gone, so close the ones that you don't need any more.
    pub fn share(&self) -> Sender[T] {
        while true {}
    }

    /// Closes this sender. This also happens by itself when it goes out of scope.
    pub auto fn close(self) {}
}

impl Debug for Sender[T] {
    fn string(&self) -> str { return f"Sender(..)" }
}

/// Why `try_recv` or `recv_timeout` got no value.
pub enum NotReceived {
    /// There is nothing now. Only `try_recv` fails with this.
    Empty
    /// Nothing came before the time was over. Only `recv_timeout` fails with this.
    TimedOut
    /// All senders are gone and nothing is left, so nothing can come any more.
    NoSender
}

/// The end of a channel that values come out of. A loop `for x in c.receiver` reads all of them. Several tasks can
/// have one, and each value goes to one of them. When the last one is gone, nothing can be sent any more, and the
/// values that are left are dropped.
pub struct Receiver[T] {
    raw: usize
    _t: [T; 0]

    /// Takes the next value, waiting if there is none. Returns `none` when all senders are gone and nothing is left.
    /// To read everything, write `for x in c.receiver`.
    pub fn recv(&self) -> T? {
        return none
    }

    /// Takes the next value if there is one now. If not, the error says why: see `NotReceived`. To do nothing then, write
    /// `if let x = c.receiver.try_recv() { ... } else _ {}`.
    pub fn try_recv(&self) -> T fails NotReceived {
        while true {}
    }

    /// Takes the next value, waiting up to `timeout_ms` (negative for no limit). If none comes, the error says
    /// why: see `NotReceived`.
    pub fn recv_timeout(&self, timeout_ms: int) -> T fails NotReceived {
        while true {}
    }

    /// Whether all senders are gone and nothing is left. Once this is true, it stays true.
    pub fn has_ended(&self) -> bool {
        return false
    }

    /// Returns another receiver for the same channel, for another task.
    pub fn share(&self) -> Receiver[T] {
        while true {}
    }

    /// Closes this receiver. This also happens by itself when it goes out of scope.
    pub auto fn close(self) {}
}

impl Debug for Receiver[T] {
    fn string(&self) -> str { return f"Receiver(..)" }
}

/// A task-aware mutex protecting an owned value of type `T`.
///
/// Use `share` to share the mutex across tasks. When the last handle closes,
/// the inner value is dropped and the mutex is freed.
pub struct Mutex[T] {
    raw: usize
    _t: [T; 0]

    /// Creates a new mutex guarding `val`.
    pub fn new(val: T) -> Mutex[T] {
        while true {}
    }

    /// Locks the mutex, runs `f` with mutable access to the guarded value, and unlocks: `users.update(|all| all.push(user))`.
    ///
    /// If `f` can fail, so can this: `try users.update(|all| { all.push(try read_user()) })`. An error frees the lock too,
    /// and what `f` has changed by then stays changed.
    pub fn update[E](&self, f: &mut fn(&mut T) fails E) fails E from f, self {
        f(self.enter()) else err {
            self.leave()
            fail err
        }
        self.leave()
    }

    /// Locks the mutex, runs `f` with mutable access to the guarded value and `arg`, and unlocks. If `f` can fail, so can
    /// this, as with `update`.
    pub fn update_with[A, E](&self, arg: A, f: &mut fn(&mut T, A) fails E) fails E from f, arg, self {
        f(self.enter(), arg) else err {
            self.leave()
            fail err
        }
        self.leave()
    }

    /// Locks the mutex, runs `f` with mutable access to the guarded value, unlocks, and returns its result:
    /// `users.with_lock(|all| all.len())`. The result can't point into the value.
    ///
    /// If `f` can fail, so can this: `let id = try db.with_lock(|db| try add_user(db, name))`. An error frees the lock too,
    /// and what `f` has changed by then stays changed.
    pub fn with_lock[R, E](&self, f: &mut fn(&mut T) -> R fails E) -> R from f, self fails E from f, self {
        let result = f(self.enter()) else err {
            self.leave()
            fail err
        }
        self.leave()
        return result
    }

    /// Locks the mutex, runs `f` with mutable access to the guarded value and `arg`, unlocks, and returns its result. If
    /// `f` can fail, so can this, as with `with_lock`.
    pub fn with_lock_with[A, R, E](
        &self,
        arg: A,
        f: &mut fn(&mut T, A) -> R fails E,
    ) -> R from f, arg, self fails E from f, arg, self {
        let result = f(self.enter(), arg) else err {
            self.leave()
            fail err
        }
        self.leave()
        return result
    }

    /// Waits for the lock, and gives the value that it guards.
    fn enter(&self) -> &mut T {
        while true {}
    }

    /// Gives the lock back.
    fn leave(&self) {}

    /// Replaces the guarded value with `val` and drops the previous value after unlocking.
    pub fn set(&self, val: T) {}

    /// Replaces the guarded value with `val` and returns the previous value.
    pub fn swap(&self, val: T) -> T {
        while true {}
    }

    /// Creates another handle referring to the same underlying mutex.
    pub fn share(&self) -> Mutex[T] {
        while true {}
    }

    /// Releases this handle (also runs automatically at end of scope).
    pub auto fn close(self) {}
}

/// Shows `Mutex(..)`, because the value would need the lock.
impl Debug for Mutex[T] {
    fn string(&self) -> str { return f"Mutex(..)" }
}

/// An atomically reference-counted immutable value shared across tasks without copying.
pub struct Shared[T] {
    raw: usize
    _t: [T; 0]

    /// Moves `val` into a new shared allocation.
    pub fn new(val: T) -> Shared[T] {
        while true {}
    }

    /// Creates another handle referring to the same underlying shared value.
    pub fn share(&self) -> Shared[T] {
        while true {}
    }

    /// Borrows the shared value without copying.
    pub fn get(&self) -> &T {
        while true {}
    }

    /// Releases this handle, dropping the value when the last owner closes (also runs automatically at end of scope).
    pub auto fn close(self) {}
}

/// Shows the value.
impl Debug for Shared[T] {
    fn string(&self) -> str {
        show_item(self.get())
        return shown()
    }
}

/// Creates a channel with room for `room` values that nobody has taken yet (`room >= 1`).
pub fn channel[T](room: usize) -> Channel[T] {
    return Channel[T].new(room)
}

/// Creates a new mutex guarding `val` (inferring `T` from `val`).
pub fn mutex[T](val: T) -> Mutex[T] {
    return Mutex[T].new(val)
}

/// Creates a new shared immutable value (inferring `T` from `val`).
pub fn shared[T](val: T) -> Shared[T] {
    return Shared[T].new(val)
}
"#;

static STD_MATH_KR: &str = r#"/// Trigonometry, exponentials, logarithms, and floating-point math constants.
// Functions backed by C11 `<math.h>` have placeholder bodies below; pure helpers run directly.

/// Archimedes' constant (pi).
pub const PI: float = 3.14159265358979323846

/// Full circle constant (2 * pi).
pub const TAU: float = 6.28318530717958647692

/// Euler's number (e).
pub const E: float = 2.71828182845904523536

/// Square root of 2.
pub const SQRT_2: float = 1.41421356237309504880

/// Natural logarithm of 2.
pub const LN_2: float = 0.69314718055994530942

/// Natural logarithm of 10.
pub const LN_10: float = 2.30258509299404568402

/// Computes the sine of `x` (in radians).
pub fn sin(x: float) -> float { return 0.0 }

/// Computes the cosine of `x` (in radians).
pub fn cos(x: float) -> float { return 0.0 }

/// Computes the tangent of `x` (in radians).
pub fn tan(x: float) -> float { return 0.0 }

/// Computes the arcsine of `x` (result in radians).
pub fn asin(x: float) -> float { return 0.0 }

/// Computes the arccosine of `x` (result in radians).
pub fn acos(x: float) -> float { return 0.0 }

/// Computes the arctangent of `x` (result in radians).
pub fn atan(x: float) -> float { return 0.0 }

/// Computes the four-quadrant arctangent of `y` and `x` (result in radians).
pub fn atan2(y: float, x: float) -> float { return 0.0 }

/// Computes the hyperbolic sine of `x`.
pub fn sinh(x: float) -> float { return 0.0 }

/// Computes the hyperbolic cosine of `x`.
pub fn cosh(x: float) -> float { return 0.0 }

/// Computes the hyperbolic tangent of `x`.
pub fn tanh(x: float) -> float { return 0.0 }

/// Computes `e^x`.
pub fn exp(x: float) -> float { return 0.0 }

/// Computes `2^x`.
pub fn exp2(x: float) -> float { return 0.0 }

/// Computes the natural logarithm of `x`.
pub fn ln(x: float) -> float { return 0.0 }

/// Computes the base-2 logarithm of `x`.
pub fn log2(x: float) -> float { return 0.0 }

/// Computes the base-10 logarithm of `x`.
pub fn log10(x: float) -> float { return 0.0 }

/// Computes `base^exp`.
pub fn pow(base: float, exp: float) -> float { return 0.0 }

/// Computes the cube root of `x`.
pub fn cbrt(x: float) -> float { return 0.0 }

/// Computes `sqrt(x*x + y*y)` without undue overflow or underflow.
pub fn hypot(x: float, y: float) -> float { return 0.0 }

/// Returns the integer part of `x`, truncating toward zero.
pub fn trunc(x: float) -> float { return 0.0 }

/// Computes the floating-point remainder of `x / y`.
pub fn fmod(x: float, y: float) -> float { return 0.0 }

/// Computes the 32-bit sine of `x` (in radians).
pub fn sin_f32(x: f32) -> f32 { return 0.0f32 }

/// Computes the 32-bit cosine of `x` (in radians).
pub fn cos_f32(x: f32) -> f32 { return 0.0f32 }

/// Computes the 32-bit tangent of `x` (in radians).
pub fn tan_f32(x: f32) -> f32 { return 0.0f32 }

/// Computes the 32-bit four-quadrant arctangent of `y` and `x` (in radians).
pub fn atan2_f32(y: f32, x: f32) -> f32 { return 0.0f32 }

/// Computes 32-bit `base^exp`.
pub fn pow_f32(base: f32, exp: f32) -> f32 { return 0.0f32 }

/// Computes 32-bit `e^x`.
pub fn exp_f32(x: f32) -> f32 { return 0.0f32 }

/// Computes 32-bit natural logarithm of `x`.
pub fn ln_f32(x: f32) -> f32 { return 0.0f32 }

/// Computes 32-bit `sqrt(x*x + y*y)`.
pub fn hypot_f32(x: f32, y: f32) -> f32 { return 0.0f32 }

/// Converts degrees to radians.
pub fn to_radians(deg: float) -> float {
    return deg * (PI / 180.0)
}

/// Converts radians to degrees.
pub fn to_degrees(rad: float) -> float {
    return rad * (180.0 / PI)
}

/// Returns the fractional part of `x` (`x - trunc(x)`).
pub fn fract(x: float) -> float {
    return x - trunc(x)
}

/// Clamps `x` to the range `[lo, hi]`.
pub fn clamp(x: float, lo: float, hi: float) -> float {
    if x < lo { return lo }
    if x > hi { return hi }
    return x
}

/// Linearly interpolates between `a` and `b` by factor `t`.
pub fn lerp(a: float, b: float, t: float) -> float {
    return a + (b - a) * t
}

/// Returns `-1.0` if `x < 0.0`, `1.0` if `x > 0.0`, or `x` (`0.0`, `-0.0`, or `NaN`).
pub fn signum(x: float) -> float {
    if x < 0.0 { return -1.0 }
    if x > 0.0 { return 1.0 }
    return x
}
"#;

static STD_TLS_KR: &str = r#"/// Encrypted TCP connections using TLS 1.2 and 1.3.
/// Clients always verify the server certificate against the system trust store or a custom `Trust` list;
/// certificate verification cannot be disabled.
// The implementations of these functions live in the Kraken runtime; the bodies below are placeholders.

import { TcpStream, WakeReason } from "std/net"

/// A PEM-encoded certificate chain and matching unencrypted private key for a TLS server.
pub struct TlsCert {
    /// PEM-encoded certificate chain, starting with the server certificate followed by any intermediate
    /// certificates (the root certificate is not needed).
    pub chain: str
    /// PEM-encoded private key matching the first certificate in `chain` (must not be password-protected).
    pub key: str
}

/// A set of trusted certificate authorities used by TLS clients to verify servers.
/// Multiple tasks and connections can share one `Trust` via `share`.
/// Freed automatically when the last handle goes out of scope.
pub struct Trust {
    raw: usize

    /// Returns the operating system's trusted certificate authorities (the default used by `TlsStream.connect`).
    /// On macOS, certificates are verified by the system; on Linux, the system CA bundle (or `SSL_CERT_FILE` /
    /// `SSL_CERT_DIR`) is loaded once and cached.
    pub fn system() -> Trust fails str {
        return Trust(raw: 0)
    }

    /// Trusts only the PEM-encoded certificates in `pem` and certificates signed by them
    /// (including self-signed or leaf certificates directly). Useful for private or internal servers.
    pub fn from_pem(pem: &str) -> Trust fails str {
        return Trust(raw: 0)
    }

    /// Returns another handle to the same trust store so multiple tasks can share it.
    pub fn share(&self) -> Trust {
        return Trust(raw: 0)
    }

    /// Whether both are handles of the same list. Two lists with the same certificates in them are not the same.
    pub fn is_same(&self, other: &Trust) -> bool { return self.raw == other.raw }

    /// Releases this handle (also runs automatically at end of scope).
    /// Existing connections keep their own reference until they close.
    pub auto fn close(self) {}
}

impl Debug for Trust {
    fn string(&self) -> str { return f"Trust(..)" }
}

/// Server-side TLS configuration holding one or more certificates and an optional ALPN protocol.
/// Multiple tasks can call `accept` concurrently on cloned handles; certificates can be rotated live with `set_certs`.
pub struct TlsServer {
    raw: usize

    /// Creates a TLS server from one or more certificates and an optional ALPN `protocol`
    /// (such as `"http/1.1"`, or `""` to skip ALPN).
    /// Clients receive the certificate matching the requested SNI hostname (exact or wildcard `*.example.com`),
    /// falling back to the first certificate. If `protocol` is non-empty, clients that do not offer it are refused.
    pub fn new(certs: &[TlsCert], protocol: &str) -> TlsServer fails str {
        return TlsServer(raw: 0)
    }

    /// Replaces all certificates atomically (for example, during certificate renewal).
    /// Existing connections keep their previous certificates. If any new certificate or key is invalid,
    /// nothing changes and this call fails.
    pub fn set_certs(&self, certs: &[TlsCert]) fails str {}

    /// Completes a server-side TLS handshake on an accepted `TcpStream` within `timeout_ms`
    /// (negative for no limit). Moves `stream`; closes it if the handshake fails.
    /// Call this inside the per-connection task rather than the accept loop so slow handshakes do not stall
    /// other connections. Fails with a stop error if `net.stop()` or a shutdown signal is triggered.
    pub fn accept(&self, stream: TcpStream, timeout_ms: int) -> TlsStream fails str {
        return TlsStream(raw: 0, peer_ip: str(""), peer_port: 0)
    }

    /// Returns another handle to the same TLS server so multiple tasks can accept connections concurrently.
    pub fn share(&self) -> TlsServer {
        return TlsServer(raw: 0)
    }

    /// Releases this handle (also runs automatically at end of scope).
    /// Already-open connections continue running.
    pub auto fn close(self) {}
}

impl Debug for TlsServer {
    fn string(&self) -> str { return f"TlsServer(..)" }
}

/// An encrypted TLS 1.2 or 1.3 connection over TCP.
/// Two tasks can share one connection via `share` (one reading and one writing).
/// When the last handle closes, a TLS `close_notify` alert is sent and the TCP connection is closed.
pub struct TlsStream {
    raw: usize
    /// The remote peer IP address (for example `"127.0.0.1"` or `"::1"`).
    pub peer_ip: str
    /// The remote peer TCP port.
    pub peer_port: u16

    /// Connects to `host` and `port` over TCP and completes a client TLS handshake using `Trust.system()`.
    /// `timeout_ms` covers both TCP connection and TLS handshake together (negative for no limit).
    /// Always verifies the server certificate against `host` (DNS name or IP address).
    pub fn connect(host: &str, port: u16, timeout_ms: int) -> TlsStream fails str {
        return TlsStream(raw: 0, peer_ip: str(""), peer_port: 0)
    }

    /// Connects to `host` and `port` over TCP and completes a client TLS handshake using `trust`
    /// and optional ALPN `protocol` (such as `"http/1.1"`, or `""` for none).
    /// `timeout_ms` covers both TCP connection and TLS handshake together (negative for no limit).
    pub fn connect_with(
        host: &str,
        port: u16,
        protocol: &str,
        trust: &Trust,
        timeout_ms: int,
    ) -> TlsStream fails str {
        return TlsStream(raw: 0, peer_ip: str(""), peer_port: 0)
    }

    /// Upgrades an already-open `TcpStream` to client TLS (for protocols such as PostgreSQL or SMTP STARTTLS).
    /// Verifies the server certificate for `host` using `trust`, offering optional ALPN `protocol` (or `""`).
    /// Moves `stream`; closes it if the handshake fails. Pass a negative `timeout_ms` for no limit.
    pub fn upgrade(
        stream: TcpStream,
        host: &str,
        protocol: &str,
        trust: &Trust,
        timeout_ms: int,
    ) -> TlsStream fails str {
        return TlsStream(raw: 0, peer_ip: str(""), peer_port: 0)
    }

    /// Returns the ALPN protocol negotiated during the handshake, or `""` if none was chosen.
    pub fn protocol(&self) -> str {
        return str("")
    }

    /// Waits up to `timeout_ms` (negative for no limit) until `read` has something to give, or the other side has ended the
    /// connection. Part of a message is not enough. Fails after the time, and when the program should stop, see
    /// `net.TcpStream.wait`.
    pub fn wait(&self, timeout_ms: int) fails str {}

    /// Reads up to `max` decrypted bytes into `buf`, waiting up to `timeout_ms` (negative for no limit).
    /// Returns `0` when the peer cleanly closes the TLS stream with `close_notify`.
    /// Fails if `max` is `0`, or if the peer drops the connection without `close_notify` (possible truncation).
    pub fn read(&mut self, buf: &mut [u8], max: usize, timeout_ms: int) -> usize fails str {
        return 0
    }

    /// Encrypts and writes all bytes of `data` within `timeout_ms` (negative for no limit).
    /// If another task is writing on a cloned handle, waits for that write to finish before the timeout starts.
    /// After a write error, no further writes succeed on this connection (remaining incoming data may still be read).
    pub fn write_all(&mut self, data: &[u8], timeout_ms: int) fails str {}

    /// Encrypts and writes all bytes of `text` within `timeout_ms` (negative for no limit).
    /// Shares the same concurrency and error behavior as `write_all`.
    pub fn write_str(&mut self, text: &str, timeout_ms: int) fails str {}

    /// Encrypts and sends `first` and then `rest`. The time starts again after every `part` bytes, so a slow reader has
    /// enough time.
    /// `timeout_ms` must be enough for about 500 KB, however small `part` is, because the system of the other side can
    /// report in steps what has been read. Fails if `part` is `0`.
    /// Shares the same concurrency and error behavior as `write_all`.
    pub fn write_parts(&mut self, first: &[u8], rest: &[u8], part: usize, timeout_ms: int) fails str {}

    /// Encrypts and sends as much of `first` and then of `rest` as there is room for right now, and never waits.
    /// Returns how many bytes of both together that was, or `0` if there is no room. The next write must go on with
    /// exactly the bytes after these, and with at least 32768 of them, or all that are left. So many can be encrypted
    /// already, and with fewer it fails.
    ///
    /// It also fails while another handle writes, with the error `Another handle is writing`. That sends nothing, and the
    /// connection is still good. After any other error it is of no more use.
    pub fn write_some(&mut self, first: &[u8], rest: &[u8]) -> usize fails str {
        return 0
    }

    /// Sends a TLS `close_notify` alert within `timeout_ms` so the peer knows no more data will be sent.
    /// Reading from the connection still works afterward.
    /// If another task is writing on a cloned handle, waits for that write to finish, which can take longer than
    /// `timeout_ms`.
    pub fn shutdown_write(&mut self, timeout_ms: int) fails str {}

    /// Parks an idle TLS connection without holding a task stack while waiting.
    /// Process any data already read before calling this; buffered decrypted bytes inside TLS wake immediately.
    /// Moves `self` into the runtime, and `handler(stream, reason)` runs exactly once in a new task
    /// (`sync.wait_all` waits for it). Pass a negative `timeout_ms` for no limit.
    pub fn park(self, timeout_ms: int, handler: fn(TlsStream, WakeReason)) {}

    /// Parks an idle TLS connection with one extra owned value `state` (which cannot contain borrows).
    /// Process any data already read before calling this; buffered decrypted bytes inside TLS wake immediately.
    /// Moves `self` and `state` into the runtime, and `handler(stream, state, reason)` runs exactly once
    /// in a new task (`sync.wait_all` waits for it). Pass a negative `timeout_ms` for no limit.
    pub fn park_with[A](
        self,
        timeout_ms: int,
        state: A,
        handler: fn(TlsStream, A, WakeReason),
    ) {}

    /// Parks a connection until there is room to write, without holding a task stack while waiting. Use it when
    /// `write_some` has returned `0`. Moves `self` and `state` (which cannot contain borrows) into the runtime, and
    /// `handler(stream, state, reason)` runs exactly once in a new task (`sync.wait_all` waits for it). Pass a negative
    /// `timeout_ms` for no limit.
    ///
    /// The system only reports room after the other side has read a lot. So after `TimedOut`, try `write_some` once
    /// more before you give up.
    ///
    /// After `stop()` it always resumes at once with `Stopped`, so send the rest with `write_parts` and a short limit
    /// then, instead of parking again.
    pub fn park_writing_with[A](
        self,
        timeout_ms: int,
        state: A,
        handler: fn(TlsStream, A, WakeReason),
    ) {}

    /// Returns another handle to the same TLS connection so one task can read while another writes.
    /// The connection stays open until the last handle is closed. `shutdown` ends it for all of them.
    pub fn share(&self) -> TlsStream {
        return TlsStream(raw: 0, peer_ip: str(""), peer_port: 0)
    }

    /// Ends the connection at once for all handles and in both directions, without a `close_notify`. Whoever waits on it,
    /// or has parked it, wakes up as if the connection had been cut: `read` fails after what was already there, and
    /// writing fails.
    ///
    /// What was written before can get lost, as with `net.TcpStream.shutdown`. For a clean end, use `shutdown_write`.
    pub fn shutdown(&self) {}

    /// Releases this handle immediately (safe to call more than once).
    /// If this is the last handle, sends TLS `close_notify` and drains/closes the TCP socket within `timeout_ms`;
    /// otherwise leaves the connection open for remaining handles.
    pub fn close_now(&mut self, timeout_ms: int) {}

    /// Releases this handle (also runs automatically at end of scope).
    /// When the last handle closes, sends TLS `close_notify` and closes the underlying TCP connection.
    pub auto fn close(self) {}
}

impl Debug for TlsStream {
    fn string(&self) -> str { return f"TlsStream({self.peer_ip}, port {self.peer_port})" }
}
"#;

static STD_COMPRESS_KR: &str = r#"/// Whole-buffer compression and decompression for gzip (RFC 1952), zlib (RFC 1950),
/// and raw deflate (RFC 1951).
///
/// Works on complete buffers in memory (not streams). Decompression always requires an explicit
/// `max_bytes` limit, because a few kilobytes of compressed data can expand up to about 1,000 times
/// in memory.
///
/// Security note: do not compress a response that combines a secret with user-controlled input;
/// the compressed size can leak the secret even over TLS.
// The implementations of these functions live in the Kraken runtime; the bodies below are placeholders.

/// Default compression level (6), balancing speed and compressed size.
pub const DEFAULT_LEVEL: int = 6

/// Fastest compression level (1).
pub const MIN_LEVEL: int = 1

/// Smallest output compression level (12).
pub const MAX_LEVEL: int = 12

/// Compresses `data` into gzip format (RFC 1952) at the default level (`DEFAULT_LEVEL`, 6).
pub fn gzip(data: &[u8]) -> [u8] {
    return []
}

/// Compresses `data` into gzip format (RFC 1952) at `level` (from `1` fastest to `12` smallest).
/// Fails if `level` is outside `1` to `12`.
pub fn gzip_level(data: &[u8], level: int) -> [u8] fails str {
    return []
}

/// Decompresses gzip data (RFC 1952), returning at most `max_bytes` bytes.
/// Concatenated multi-member gzip streams are all unpacked and count together toward `max_bytes`.
/// Fails if the input is damaged, truncated, has trailing non-gzip bytes, or expands beyond `max_bytes`.
pub fn gunzip(data: &[u8], max_bytes: usize) -> [u8] fails str {
    return []
}

/// Compresses `data` into zlib format (RFC 1950, what HTTP calls `"deflate"`) at the default level (`DEFAULT_LEVEL`, 6).
pub fn zlib(data: &[u8]) -> [u8] {
    return []
}

/// Compresses `data` into zlib format (RFC 1950, what HTTP calls `"deflate"`) at `level` (from `1` fastest to `12` smallest).
/// Fails if `level` is outside `1` to `12`.
pub fn zlib_level(data: &[u8], level: int) -> [u8] fails str {
    return []
}

/// Decompresses zlib data (RFC 1950, what HTTP calls `"deflate"`), returning at most `max_bytes` bytes.
/// Rejects trailing bytes after the zlib stream.
/// Fails if the input is damaged, truncated, has a bad checksum, or expands beyond `max_bytes`.
pub fn unzlib(data: &[u8], max_bytes: usize) -> [u8] fails str {
    return []
}

/// Compresses `data` into raw deflate format (RFC 1951, no header or checksum, as inside ZIP files)
/// at the default level (`DEFAULT_LEVEL`, 6).
pub fn deflate(data: &[u8]) -> [u8] {
    return []
}

/// Compresses `data` into raw deflate format (RFC 1951, no header or checksum, as inside ZIP files)
/// at `level` (from `1` fastest to `12` smallest).
/// Fails if `level` is outside `1` to `12`.
pub fn deflate_level(data: &[u8], level: int) -> [u8] fails str {
    return []
}

/// Decompresses raw deflate data (RFC 1951, no header or checksum), returning at most `max_bytes` bytes.
/// Rejects trailing bytes after the deflate stream.
/// Fails if the input is damaged, truncated, or expands beyond `max_bytes`.
pub fn inflate(data: &[u8], max_bytes: usize) -> [u8] fails str {
    return []
}
"#;

static STD_ENCODING_KR: &str = r#"/// Bytes as text: hexadecimal digits and base64.
// The implementations of these functions live in the Kraken runtime; the bodies below are placeholders.

/// Returns two hexadecimal digits for each byte, with small letters.
pub fn encode_hex(bytes: &[u8]) -> str {
    return str("")
}

/// Returns the bytes that these hexadecimal digits stand for. Small and capital letters are both fine.
/// It is `none` if there is a digit without a second one, or anything else in the text, also a space.
pub fn decode_hex(text: &str) -> [u8]? {
    return none
}

/// Returns the bytes as base64 text, with `=` at the end if it is needed. This is the usual kind, for
/// example for an `Authorization` header or a picture in a page.
pub fn encode_base64(bytes: &[u8]) -> str {
    return str("")
}

/// Returns the bytes as base64 text for addresses and names of files. It has `-` and `_` in the place of
/// `+` and `/`, and no `=`.
pub fn encode_base64_url(bytes: &[u8]) -> str {
    return str("")
}

/// Returns the bytes that a text from `encode_base64` stands for.
///
/// Each list of bytes has exactly one text, and everything else is `none`: spaces and line ends, a
/// missing `=`, the signs `-` and `_`, and a last letter with bits that are in no byte. So nobody can
/// write a signature or a token in a second way.
pub fn decode_base64(text: &str) -> [u8]? {
    return none
}

/// Returns the bytes that a text from `encode_base64_url` stands for. It is as strict as
/// `decode_base64`, and a `=` at the end is `none` too.
pub fn decode_base64_url(text: &str) -> [u8]? {
    return none
}
"#;

static STD_HASH_KR: &str = r#"/// SHA-256 and HMAC-SHA256. They use the processor's own instructions for SHA-256, if it has them.
// The implementations of the functions with a placeholder as their body live in the Kraken runtime.

/// Returns the SHA-256 hash of the bytes. The same bytes always have the same hash, and nobody can find
/// other bytes with that hash.
///
/// Don't use it for passwords. It is so fast that somebody who has the hash can try billions of them.
pub fn sha256(data: &[u8]) -> [u8; 32] {
    return [0; 32]
}

/// Returns the SHA-256 hash as 64 hexadecimal digits with small letters, as other programs show it.
pub fn sha256_hex(data: &[u8]) -> str {
    return str("")
}

/// Works out the SHA-256 hash of bytes that come in pieces, such as a long file. It doesn't matter how
/// the bytes are cut into pieces, and it doesn't keep them.
///
/// ```
/// let mut hash = Sha256.new()
/// hash.update(&first)
/// hash.update(&second)
/// let bytes = hash.finish()
/// ```
pub struct Sha256 {
    state: [u32; 8]
    /// The bytes after the last full block of 64.
    block: [u8; 64]
    /// How many bytes there were until now.
    size: u64

    pub fn new() -> Sha256 {
        return Sha256(
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
            block: [0; 64],
            size: 0,
        )
    }

    /// Adds these bytes after the ones that came before.
    pub fn update(&mut self, data: &[u8]) {}

    /// Returns the hash of all bytes until now. The hasher itself doesn't change, so more bytes can come
    /// after them.
    pub fn finish(&self) -> [u8; 32] {
        return [0; 32]
    }
}

/// Returns the HMAC-SHA256 of the data: a signature that only somebody with the key can make or check.
/// The key can have any length, and a good one has 32 random bytes.
///
/// Compare a signature from somebody else only with `constant_time_eq`, never with `==`.
pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    return [0; 32]
}

/// Returns whether the bytes are the same. It always looks at all of them, so the time it takes doesn't
/// tell how many of the first bytes are right. With `==`, somebody could find out a signature byte by
/// byte. Lists with different lengths are `false` at once, so the length isn't a secret.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() { return false }
    let mut difference = 0u8
    for i in 0..a.len() { difference |= a[i] ^ b[i] }
    return hidden(difference as u64) == 0
}

/// The same number, but clang doesn't know that. Without this, it could stop at the first byte that is different. The
/// compiler writes the body, see `HIDDEN` in `codegen_c.rs`.
fn hidden(n: u64) -> u64 { return n }
"#;

static RUNTIME_FILES: &[(&str, &str, &str)] = &[
    ("c", "c.kr", STD_C_KR),
    ("clock", "clock.kr", STD_CLOCK_KR),
    ("compress", "compress.kr", STD_COMPRESS_KR),
    ("encoding", "encoding.kr", STD_ENCODING_KR),
    ("exec", "exec.kr", STD_EXEC_KR),
    ("fs", "fs.kr", STD_FS_KR),
    ("hash", "hash.kr", STD_HASH_KR),
    ("math", "math.kr", STD_MATH_KR),
    ("net", "net.kr", STD_NET_KR),
    ("os", "os.kr", STD_OS_KR),
    ("sqlite", "sqlite.kr", STD_SQLITE_KR),
    ("sync", "sync.kr", STD_SYNC_KR),
    ("tls", "tls.kr", STD_TLS_KR),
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

/// The bundled modules with a function `name` that others can call as `module.name(...)`. The text of the modules is only
/// read once, because a program can have many unknown names.
pub fn modules_with(name: &str) -> &'static [&'static str] {
    static ALL: OnceLock<HashMap<&'static str, Vec<&'static str>>> = OnceLock::new();
    let all = ALL.get_or_init(|| {
        let mut all: HashMap<&'static str, Vec<&'static str>> = HashMap::new();
        for module in module_names() {
            for rest in files(module).flat_map(|(_, source)| source.lines()).filter_map(|line| line.strip_prefix("pub fn ")) {
                let modules = all.entry(rest.split(['(', '[']).next().unwrap_or_default()).or_default();
                if modules.last() != Some(&module) {
                    modules.push(module);
                }
            }
        }
        all
    });
    all.get(name).map_or(&[], Vec::as_slice)
}

/// A file that is only part of a module in a program that also uses another module: `(module, file, other module)`.
///
/// It says how the types of the one work with the other. No program has to load a module that it doesn't use for that.
pub const TOGETHER: [(&str, &str, &str); 2] = [("collections", "json.kr", "json"), ("uuid", "json.kr", "json")];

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
            "compress",
            "crypto",
            "csv",
            "docs",
            "encoding",
            "exec",
            "fs",
            "hash",
            "http",
            "json",
            "markdown",
            "math",
            "net",
            "os",
            "path",
            "random",
            "regex",
            "sqlite",
            "sync",
            "template",
            "tls",
            "toml",
            "uuid",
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

    /// Why several tasks can use a library type that keeps an address in `raw`. For the compiler that is only a number, so
    /// it lets every task have such a value, although it refuses a C pointer there. A new type has to get its reason here.
    const FOR_ALL_TASKS: [(&str, &str); 11] = [
        ("os.Writer", "each change needs `&mut`; the end of the program, and a `print` of a task that had it before, take its lock"),
        ("sqlite.Db", "SQLite is open in the mode with a lock for each call, and the owners are counted with an atomic"),
        ("sqlite.Stmt", "a new row needs `&mut`; reading one takes the lock of SQLite, which converts a value only once"),
        ("sync.Mutex", "that is what it is for: the value is only there for the owner of the lock"),
        ("sync.Receiver", "the channel has a lock, and its ends are counted with atomics"),
        ("sync.Sender", "the channel has a lock, and its ends are counted with atomics"),
        ("sync.Shared", "nobody can change the value, and the owners are counted with an atomic"),
        ("sync.Task", "there is one owner, and one atomic decides whether they or the task free the result"),
        ("tls.TlsServer", "a lock is around the certificates of now, and each connection keeps its own"),
        ("tls.TlsStream", "one lock is around AWS-LC and all that changes, another gives the turns for writing; `protocol` reads without \
          it what the handshake has left, so look at that if early data is ever switched on"),
        ("tls.Trust", "it doesn't change, except for the parts that are made ready later, under a lock"),
    ];

    #[test]
    fn each_address_has_a_reason_for_all_tasks() {
        let mut found = Vec::new();
        for &(module, _, src) in pure::FILES.iter().chain(RUNTIME_FILES.iter()) {
            let mut name = "";
            for line in src.lines() {
                if let Some(rest) = line.strip_prefix("pub struct ").or_else(|| line.strip_prefix("struct ")) {
                    name = rest.split([' ', '[', '{']).next().unwrap();
                }
                if line.trim().trim_end_matches(',') == "raw: usize" {
                    found.push(format!("{module}.{name}"));
                }
            }
        }
        found.sort_unstable();
        assert_eq!(found, FOR_ALL_TASKS.map(|(name, _)| name), "why can several tasks use it?");
        // The generated code makes an address of this field only, so no other one can be forgotten above.
        let casts = include_str!("codegen_c.rs").split("(uintptr_t)v").skip(1);
        let values = casts.map(|cast| cast.split(|c: char| !c.is_alphanumeric() && !"_{}->.".contains(c)).next().unwrap());
        let fields: Vec<&str> = values.filter_map(|value| Some(value.split_once("f_")?.1)).collect();
        assert!(fields.len() > 40, "{}", fields.len());
        assert!(fields.iter().all(|field| *field == "raw"), "{fields:?}");
    }
}
