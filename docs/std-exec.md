# std/exec

Runs another program and gives back what it wrote.

## Example

```kraken
import "std/exec"

fn main() {
    let r1 = exec.run("/bin/echo", &[str("hello"), str("kraken")], 5000) else err {
        print(err)
        return
    }
    print(r1.code, r1.timed_out, r1.cut, r1.stdout.trim())

    let r2 = exec.run_with_input("/bin/sh", &[str("-c"), str("cat")], "piped text", "", 5000) else err {
        print(err)
        return
    }
    print(r2.code, r2.stdout)
}
//> 0 false false hello kraken
//> 0 piped text
```

- There is no shell in between, so an argument with spaces or `;` in it is just that argument.
- The timeout is in milliseconds. After it, the program is stopped and `timed_out` is `true`. A negative one means no limit.
- A program that ends with a code other than 0 isn't an error here. Look at `code`.

## Reference

Everything in `std/exec`:

| Name | What it is |
| :--- | :--- |
| [`run`](#run) | Runs `program` with `args` (no shell). |
| [`run_with_input`](#run_with_input) | Runs `program` with `args`, feeding `input` to its stdin and using `dir` as working directory (empty string keeps the current directory). |
| [`Output`](#output) | The captured result of running a child process. |

## Functions

### run

```api
fn run(program: &str, args: &[str], timeout_ms: int) -> Output fails str
```

Runs `program` with `args` (no shell). Pass a negative `timeout_ms` for no timeout.

### run_with_input

```api
fn run_with_input(program: &str, args: &[str], input: &str, dir: &str, timeout_ms: int) -> Output fails str
```

Runs `program` with `args`, feeding `input` to its stdin and using `dir` as working directory
(empty string keeps the current directory). Pass a negative `timeout_ms` for no timeout.

## Output

```api
struct Output
```

The captured result of running a child process.

| Field | Meaning |
| :--- | :--- |
| `code: int` | Exit status code, or `-1` if terminated by a signal or timeout. |
| `stdout: str` | Captured standard output as UTF-8 text. |
| `stderr: str` | Captured standard error as UTF-8 text. |
| `timed_out: bool` | True if the process was killed because it exceeded `timeout_ms`. |
| `cut: bool` | True if output was truncated after reaching the capture limit. |
