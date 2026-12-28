# std/os

What a program gets from the system: arguments, environment variables, input, fast output, random bytes, and a way to end.

## Arguments and environment

```kraken
import "std/os"

fn main() {
    let args = os.args()                          // the first one is the program itself
    let name = args.get(1).copy() else "you"
    let home = os.env("KRAKEN_NOT_SET") else "not set"
    print(name, home)
}
//> you not set
```

`kraken run main.kr -- Ada` passes `Ada` to the program.

## Input

```kraken
import "std/os"

fn main() fails str {
    let mut count = 0
    while true {
        let _line = try os.read_line() else { break }
        count += 1
    }
    print("lines:", count)
}
//> lines: 0
```

[`read_stdin`](#read_stdin) gives all of the input at once.

## Print a lot

`print` hands every line to the system at once. For thousands of lines, [`output`](#output) is much faster. It collects them, and hands them over in large pieces:

```kraken
import "std/os"

fn main() fails str {
    let mut out = os.output()
    for n in 1..4 { out.write_str(f"line {n}\n") }
    out.write_all(&[111, 107, 10])     // bytes, which don't have to be text
    try out.flush()
}
//> line 1
//> line 2
//> line 3
//> ok
```

- **The end of a line** is up to you: `write_str` doesn't add a `\n`.
- **What is still collected** is written at the end of the scope, at `os.exit` and in a panic. It is only lost if somebody stops the program from outside, such as with Ctrl-C or `kill`.
- **An error**, such as a full disk, comes from `flush`. The writes can't fail, so they need no `try`. Without a `flush`, the program prints the error at the end of the scope, and its exit code isn't 0. If nobody reads the output any more, as in `./app | head -1`, the program ends without a message.
- **In a program that runs for hours**, call `flush` now and then. Without it, the program goes on after an error, and nothing more is written.
- **With `print` in between**, the order stays right: what the same [task](concurrency.md) has collected comes first. Lines of several tasks don't mix, but their order can be different in each run.

Use `print` if somebody waits for the line, such as for a question or the progress. [`errors`](#errors) collects in the same way for the error output.

## End with a code

```kraken check
import "std/os"

fn main() {
    os.eprint("no such file")
    os.exit(2)
}
```

`exit` ends the program at once, so nothing [closes](ref-closing.md) any more. Where that matters, let `main` [fail](ref-functions.md#main) or return.

## Reference

Everything in `std/os`:

| Name | What it is |
| :--- | :--- |
| [`args`](#args) | Returns the command-line arguments passed to this program, starting with the program name. |
| [`env`](#env) | Returns the value of an environment variable, or `none` if it is not set. |
| [`env_all`](#env_all) | Returns all environment variables sorted by name. |
| [`cwd`](#cwd) | Returns the current working directory as an absolute path. |
| [`chdir`](#chdir) | Changes the current working directory for the entire process. |
| [`pid`](#pid) | Returns the operating system process ID of this program. |
| [`cpu_count`](#cpu_count) | Returns the number of CPU cores available to this process (at least 1), respecting Linux CPU affinity and cgroup CPU limits (rounded down). |
| [`hostname`](#hostname) | Returns the host name of this machine. |
| [`read_line`](#read_line) | Reads one line from standard input (without its trailing newline), up to 16 MiB. |
| [`read_line_max`](#read_line_max) | Reads one line from standard input (without its trailing newline), up to `max` bytes. |
| [`read_stdin`](#read_stdin) | Reads all remaining standard input as UTF-8 text, up to 16 MiB. |
| [`read_stdin_max`](#read_stdin_max) | Reads all remaining standard input as UTF-8 text, up to `max` bytes. |
| [`read_stdin_bytes`](#read_stdin_bytes) | Reads all remaining standard input as raw bytes, up to 16 MiB. |
| [`read_stdin_bytes_max`](#read_stdin_bytes_max) | Reads all remaining standard input as raw bytes, up to `max` bytes. |
| [`eprint`](#eprint) | Writes `text` followed by a newline to standard error. |
| [`flush`](#flush) | Flushes buffered standard output immediately. |
| [`random_bytes`](#random_bytes) | Returns `len` cryptographically secure random bytes from the operating system. |
| [`exit`](#exit) | Flushes output and exits the process with `code` (0..255; out-of-range values exit with 255). |
| [`output`](#output) | Returns a writer for standard output that collects what it gets, which is much faster than many calls of `print`. |
| [`errors`](#errors) | Returns a writer for standard error that collects what it gets, see `output`. |
| [`EnvVar`](#envvar) | A single environment variable name and value. |
| [`Writer`](#writer) | Collects text and bytes, and writes them in large pieces: when it is full, at `flush`, at the end of its scope, and when the program ends, also through `exit` or a panic. |

## Functions

### args

```api
fn args() -> [str]
```

Returns the command-line arguments passed to this program, starting with the program name.

### env

```api
fn env(name: &str) -> str?
```

Returns the value of an environment variable, or `none` if it is not set.

### env_all

```api
fn env_all() -> [EnvVar] fails str
```

Returns all environment variables sorted by name.
Fails if any variable name or value is not valid UTF-8.

### cwd

```api
fn cwd() -> str fails str
```

Returns the current working directory as an absolute path.

### chdir

```api
fn chdir(path: &str) fails str
```

Changes the current working directory for the entire process.
Avoid calling this while other tasks open files using relative paths.

### pid

```api
fn pid() -> int
```

Returns the operating system process ID of this program.

### cpu_count

```api
fn cpu_count() -> int
```

Returns the number of CPU cores available to this process (at least 1),
respecting Linux CPU affinity and cgroup CPU limits (rounded down).

### hostname

```api
fn hostname() -> str fails str
```

Returns the host name of this machine.

### read_line

```api
fn read_line() -> str? fails str
```

Reads one line from standard input (without its trailing newline), up to 16 MiB.
Returns `none` at end of input.

### read_line_max

```api
fn read_line_max(max: usize) -> str? fails str
```

Reads one line from standard input (without its trailing newline), up to `max` bytes.
Returns `none` at end of input.

### read_stdin

```api
fn read_stdin() -> str fails str
```

Reads all remaining standard input as UTF-8 text, up to 16 MiB.
Fails if input exceeds 16 MiB (partial input is consumed).

### read_stdin_max

```api
fn read_stdin_max(max: usize) -> str fails str
```

Reads all remaining standard input as UTF-8 text, up to `max` bytes.
Fails if input exceeds `max` bytes (partial input is consumed).

### read_stdin_bytes

```api
fn read_stdin_bytes() -> [u8] fails str
```

Reads all remaining standard input as raw bytes, up to 16 MiB.
Fails if input exceeds 16 MiB (partial input is consumed).

### read_stdin_bytes_max

```api
fn read_stdin_bytes_max(max: usize) -> [u8] fails str
```

Reads all remaining standard input as raw bytes, up to `max` bytes.
Fails if input exceeds `max` bytes (partial input is consumed).

### eprint

```api
fn eprint(text: &str)
```

Writes `text` followed by a newline to standard error.

### flush

```api
fn flush()
```

Flushes buffered standard output immediately.

### random_bytes

```api
fn random_bytes(len: usize) -> [u8]
```

Returns `len` cryptographically secure random bytes from the operating system.

### exit

```api
fn exit(code: int)
```

Flushes output and exits the process with `code` (0..255; out-of-range values exit with 255).

### output

```api
fn output() -> Writer
```

Returns a writer for standard output that collects what it gets, which is much faster than many calls of `print`.
```api
let mut out = os.output()
for n in 0..400000 { out.write_str(f"{n}\n") }
```

### errors

```api
fn errors() -> Writer
```

Returns a writer for standard error that collects what it gets, see `output`.

## EnvVar

```api
struct EnvVar
```

A single environment variable name and value.

| Field | Meaning |
| :--- | :--- |
| `name: str` | The variable name. |
| `value: str` | The variable value. |

## Writer

```api
struct Writer
```

Collects text and bytes, and writes them in large pieces: when it is full, at `flush`, at the end of its scope, and when
the program ends, also through `exit` or a panic. If somebody stops the program from outside, such as with
ctrl-C or `kill`, what is still collected is lost.

When it is full, it only writes whole lines, so lines of several tasks don't mix, unless one is longer than 64 KB.
`print`, `eprint` and `read_line` first write what the same task has collected, so everything comes in the right order.
C code that writes by itself doesn't do that, so call `flush` before it.

### Writer.write_str

```api
fn write_str(&mut self, text: &str)
```

Adds `text`. It can't tell an error, such as a full disk, but the next `flush` does.

### Writer.write_all

```api
fn write_all(&mut self, data: &[u8])
```

Adds all bytes of `data`, which don't have to be text. It can't tell an error, but the next `flush` does.

### Writer.flush

```api
fn flush(&mut self) fails str
```

Writes what is collected now. Fails with the first error since the writer was made. After an error, nothing more
is written, and every `flush` fails.

### Writer.close

```api
auto fn close(self)
```

Writes what is collected (also runs automatically at end of scope). If that fails, or an earlier write has, and no
`flush` has told it, there is a message on standard error, and the program doesn't end with exit code 0. As for
`print`, it is no reason for a message if nobody reads the output any more, as with `| head`.
