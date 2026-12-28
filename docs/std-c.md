# std/c

Text, bytes and structs on their way to C and back. Use it together with [`extern "C"`](ref-c.md).

## Text

Text in C ends with a zero byte. [`text`](#text-1) adds it, and [`read_text`](#read_text) copies a text that C made.

```kraken
import "std/c"

extern "C" from "stdlib.h" {
    fn getenv(name: *u8) -> *u8?
}

fn main() {
    let name = c.text("KRAKEN_NOT_SET") else { return }
    print(getenv(&name) == none)
}
//> true
```

## Structs and numbers

If C gives a pointer to a struct or a number, [`read`](#read) copies what is there:

```kraken
import "std/c"

extern "C" from "time.h" {
    struct tm { tm_year: i32, tm_mon: i32, tm_mday: i32, .. }
    fn gmtime(seconds: *i64) -> *mut tm?
}

fn main() {
    let place = gmtime(&1_000_000_000) else { return }
    let date = c.read(place)
    print(date.tm_year + 1900, date.tm_mon + 1, date.tm_mday)
}
//> 2001 9 9
```

- **The copy stays as it is**, also if C uses the same place again, as `gmtime` does.
- **The struct needs its fields** in the `extern` block, or some of them and a [`..`](ref-c-structs.md#only-some-fields).
- **If the pointer can be null**, use `else` first, as here.
- The compiler can't check that the pointer still leads to something. So read it before C frees it.

## Reference

Everything in `std/c`:

| Name | What it is |
| :--- | :--- |
| [`text`](#text-1) | Returns `s` with the zero byte after it that ends every text in C. |
| [`read_text`](#read_text) | Copies a text that C made. |
| [`read_bytes`](#read_bytes) | Copies `len` bytes that start at `p`. |
| [`read`](#read) | Copies the value that `p` points to, such as a struct of C or a number. |

## Functions

### text

```api
fn text(s: &str) -> [u8]?
```

Returns `s` with the zero byte after it that ends every text in C. Pass it to a `*u8` with `&`.
Returns `none` if `s` has a zero byte in it, because the text would end there for C.

### read_text

```api
fn read_text(p: *u8) -> str?
```

Copies a text that C made. It ends at its first zero byte. Returns `none` if it isn't valid UTF-8.

### read_bytes

```api
fn read_bytes(p: *u8, len: usize) -> [u8]
```

Copies `len` bytes that start at `p`.

### read

```api
fn read[T](p: *T) -> T
```

Copies the value that `p` points to, such as a struct of C or a number.
