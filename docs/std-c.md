# std/c

Text and bytes on their way to C and back. Use it together with [`extern "C"`](ref-c.md).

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
