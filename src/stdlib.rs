//! Bundled standard library modules (pure-Kraken and C-runtime-backed).

use std::path::PathBuf;

mod pure {
    include!(concat!(env!("OUT_DIR"), "/stdlib_files.rs"));
}

const STD_OS_KR: &str = r#"/// Command-line arguments, environment variables, standard input, stderr, and process exit.
// The implementations of these functions live in the Kraken runtime; the bodies below are placeholders.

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

/// Flushes buffered standard output immediately.
pub fn flush() {}

/// Returns `len` cryptographically secure random bytes from the operating system.
pub fn random_bytes(len: usize) -> [u8] {
    return []
}

/// Flushes output and exits the process with `code` (0..255; out-of-range values exit with 255).
pub fn exit(code: int) {}
"#;

const STD_CLOCK_KR: &str = r#"/// Wall clock, monotonic timer, sleeping, and UTC date formatting.
// The implementations of these functions live in the Kraken runtime; the bodies below are placeholders.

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
// The implementations of these functions live in the Kraken runtime; the bodies below are placeholders.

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

/// Appends raw `data` bytes to the file at `path`, creating it if it does not exist.
pub fn append_bytes(path: &str, data: &[u8]) fails str {}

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

const STD_NET_KR: &str = r#"/// TCP networking and graceful server shutdown signals.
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

/// A connected TCP stream. Closed automatically when it goes out of scope.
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
    pub fn write_all(&mut self, data: &[u8], timeout_ms: int) fails str {}

    /// Writes all bytes of `text` within `timeout_ms`.
    pub fn write_str(&mut self, text: &str, timeout_ms: int) fails str {}

    /// Half-closes the write side of the TCP connection (reading still works).
    pub fn shutdown_write(&mut self) fails str {}

    /// Drains and closes the connection immediately, waiting up to `timeout_ms`.
    pub fn close_now(&mut self, timeout_ms: int) {}

    /// Closes the connection and frees its resources (also runs automatically at end of scope).
    pub auto fn close(self) {}
}

/// Installs SIGTERM/SIGINT handlers that wake `TcpListener.accept` with a stop error.
pub fn stop_on_signals() fails str {}

/// Signals all waiting `TcpListener.accept` calls in this process to stop.
pub fn stop() fails str {}

/// Returns `true` if a graceful stop has been requested.
pub fn stopping() -> bool {
    return false
}
"#;

const STD_SQLITE_KR: &str = r#"/// Embedded SQLite 3 database with WAL mode, prepared statements, transactions, and FTS5 search.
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

/// Quotes user-typed search words safely for an SQLite FTS5 `MATCH` parameter.
/// Returns an empty string if there are no searchable words.
pub fn fts5_quote(query: &str) -> str {
    return str("")
}
"#;

const STD_SYNC_KR: &str = r#"/// Lightweight M:N tasks, OS threads, channels, mutexes, and shared immutable data.
// The implementations of these functions live in the Kraken runtime; the bodies below are placeholders.

/// Runs `f` in a new lightweight M:N task on the worker pool.
pub fn spawn(f: fn()) {}

/// Runs `f(arg)` in a new lightweight M:N task, moving `arg` into the task.
pub fn spawn1[A](f: fn(A), arg: A) {}

/// Runs `f(a, b)` in a new lightweight M:N task, moving `a` and `b` into the task.
pub fn spawn2[A, B](f: fn(A, B), a: A, b: B) {}

/// Runs `f(a, b, c)` in a new lightweight M:N task, moving `a`, `b`, and `c` into the task.
pub fn spawn3[A, B, C](f: fn(A, B, C), a: A, b: B, c: C) {}

/// Runs `f` on its own dedicated OS thread.
pub fn spawn_os(f: fn()) {}

/// Runs `f(arg)` on its own dedicated OS thread, moving `arg` into the thread.
pub fn spawn_os1[A](f: fn(A), arg: A) {}

/// Runs `f(a, b)` on its own dedicated OS thread, moving `a` and `b` into the thread.
pub fn spawn_os2[A, B](f: fn(A, B), a: A, b: B) {}

/// Runs `f(a, b, c)` on its own dedicated OS thread, moving `a`, `b`, and `c` into the thread.
pub fn spawn_os3[A, B, C](f: fn(A, B, C), a: A, b: B, c: C) {}

/// Cooperatively yields the current task so other ready tasks can run.
pub fn yield_now() {}

/// Sleeps the current task for at least `ms` milliseconds without blocking a worker OS thread.
pub fn sleep_ms(ms: int) {}

/// Waits up to `timeout_ms` (negative for no limit) until all spawned tasks and OS threads finish.
/// Returns `true` if all tasks finished before the timeout.
pub fn wait_all(timeout_ms: int) -> bool {
    return true
}

/// Sets the maximum number of concurrently live M:N tasks (`limit >= 1`).
pub fn set_task_limit(limit: usize) {}

/// A bounded multi-producer, multi-consumer channel.
///
/// Use `clone_handle` to share the channel across tasks. When the last handle closes,
/// any unread values still in the queue are dropped and the channel is freed.
pub struct Channel[T] {
    raw: usize
    _t: [T; 0]

    /// Creates a new bounded channel with room for `cap` queued values (`cap >= 1`).
    pub fn new(cap: usize) -> Channel[T] {
        while true {}
    }

    /// Sends `val` into the channel, waiting if it is full.
    /// Returns `false` (and drops `val`) if the channel is closed.
    pub fn send(&self, val: T) -> bool {
        return false
    }

    /// Tries to send `val` without waiting.
    /// Returns `false` (and drops `val`) if the channel is full or closed.
    pub fn try_send(&self, val: T) -> bool {
        return false
    }

    /// Sends `val`, waiting up to `timeout_ms` (negative for no limit).
    /// Returns `false` (and drops `val`) if the channel is closed or the timeout expires.
    pub fn send_timeout(&self, val: T, timeout_ms: int) -> bool {
        return false
    }

    /// Waits for and removes the next value from the channel.
    /// Returns `none` once the channel is closed and empty.
    pub fn recv(&self) -> T? {
        return none
    }

    /// Removes the next value if one is immediately available, or returns `none`.
    pub fn try_recv(&self) -> T? {
        return none
    }

    /// Waits up to `timeout_ms` (negative for no limit) for the next value.
    /// Returns `none` if the channel is closed and empty or the timeout expires.
    pub fn recv_timeout(&self, timeout_ms: int) -> T? {
        return none
    }

    /// Marks the channel closed so no more values can be sent and wakes all waiting tasks.
    pub fn close_channel(&self) {}

    /// Creates another handle referring to the same underlying channel.
    pub fn clone_handle(&self) -> Channel[T] {
        while true {}
    }

    /// Releases this handle (also runs automatically at end of scope).
    pub auto fn close(self) {}
}

/// A task-aware mutex protecting an owned value of type `T`.
///
/// Use `clone_handle` to share the mutex across tasks. When the last handle closes,
/// the inner value is dropped and the mutex is freed.
pub struct Mutex[T] {
    raw: usize
    _t: [T; 0]

    /// Creates a new mutex guarding `val`.
    pub fn new(val: T) -> Mutex[T] {
        while true {}
    }

    /// Locks the mutex, runs `f` with mutable access to the guarded value, and unlocks.
    pub fn update(&self, f: fn(&mut T)) {}

    /// Locks the mutex, runs `f` with mutable access to the guarded value and `arg`, and unlocks.
    pub fn update_with[A](&self, arg: A, f: fn(&mut T, A)) {}

    /// Locks the mutex, runs `f` with mutable access to the guarded value, unlocks, and returns its result.
    pub fn with_lock[R](&self, f: fn(&mut T) -> R) -> R {
        while true {}
    }

    /// Locks the mutex, runs `f` with mutable access to the guarded value and `arg`, unlocks, and returns its result.
    pub fn with_lock_with[A, R](&self, arg: A, f: fn(&mut T, A) -> R) -> R {
        while true {}
    }

    /// Replaces the guarded value with `val` and drops the previous value after unlocking.
    pub fn set(&self, val: T) {}

    /// Replaces the guarded value with `val` and returns the previous value.
    pub fn swap(&self, val: T) -> T {
        while true {}
    }

    /// Creates another handle referring to the same underlying mutex.
    pub fn clone_handle(&self) -> Mutex[T] {
        while true {}
    }

    /// Releases this handle (also runs automatically at end of scope).
    pub auto fn close(self) {}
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
    pub fn clone_handle(&self) -> Shared[T] {
        while true {}
    }

    /// Borrows the shared value without copying.
    pub fn get(&self) -> &T {
        while true {}
    }

    /// Releases this handle, dropping the value when the last owner closes (also runs automatically at end of scope).
    pub auto fn close(self) {}
}

/// Creates a new bounded channel with room for `cap` queued values (`cap >= 1`).
pub fn channel[T](cap: usize) -> Channel[T] {
    return Channel[T].new(cap)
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

const RUNTIME_FILES: &[(&str, &str, &str)] = &[
    ("clock", "clock.kr", STD_CLOCK_KR),
    ("exec", "exec.kr", STD_EXEC_KR),
    ("fs", "fs.kr", STD_FS_KR),
    ("net", "net.kr", STD_NET_KR),
    ("os", "os.kr", STD_OS_KR),
    ("sqlite", "sqlite.kr", STD_SQLITE_KR),
    ("sync", "sync.kr", STD_SYNC_KR),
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
            "csv",
            "docs",
            "encoding",
            "exec",
            "fs",
            "hash",
            "http",
            "json",
            "markdown",
            "net",
            "os",
            "path",
            "regex",
            "sqlite",
            "sync",
            "template",
            "toml",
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
