# Calling C

`extern "C"` declares functions of a C library, so that a program can call them.

## Syntax

```kraken check
import "std/c"

extern "C" from "stdlib.h" {
    fn abs(n: i32) -> i32
    fn getenv(name: *u8) -> *u8?
}

/// The value of an environment variable.
fn env(name: &str) -> str? {
    let name = c.text(name) else { return none }
    let value = getenv(&name) else { return none }
    return c.read_text(value)
}

fn main() {
    print(abs(-5), env("NOT_THERE"))
}
```

- The header is always named. When the program is built, `clang` compares every declaration with it. A wrong type or number of parameters is an error, and the message shows the right one. `kraken check` doesn't need the header, so it doesn't compare.
- The header can also be a file of your own, in the folder of the Kraken file.
- A macro that is used like a function can be declared like one, with the types that fit: `fn MAX(a: i32, b: i32) -> i32` from `sys/param.h`.
- The functions can only be used in the file that declares them, and can't be `pub`. So a program usually has one small file around the C library, and the rest of the program uses that.

## Types

| C | Kraken |
| :--- | :--- |
| `int`, `unsigned int` | `i32`, `u32` |
| `long`, `size_t` | `i64`, `usize` |
| `double`, `float`, `_Bool` | `f64`, `f32`, `bool` |
| an `enum` | `i32` or `u32` |
| `const char *`, `const void *` | `*u8` |
| `char *`, `void *` | `*mut u8` |
| `sqlite3 *` | `*mut sqlite3`, after `struct sqlite3` in the block |
| a pointer that can be null | with a `?`: `*mut sqlite3?` |
| `sqlite3 **` | `*mut (*mut sqlite3?)` |

- `struct sqlite3` has no fields. Only C knows what is in it, so there can only be pointers to it.
- If C gives null for a type without a `?`, that is a [panic](ref-panics.md).

## Arguments

| Give | For |
| :--- | :--- |
| `&x` | `*T` |
| `&mut x` | `*mut T` |
| `&list` or `&array` | A pointer to the first item |
| [`c.text(s)`](std-c.md#text) | Text for C, which ends with a zero byte |

Kraken can't read through a C pointer. [`c.read_text`](std-c.md#read_text) and [`c.read_bytes`](std-c.md#read_bytes) copy what is there. `==` says if two C pointers lead to the same place.

## Close a C value

Put the pointer in a struct with an [`auto fn close`](ref-closing.md):

```kraken check
extern "C" from "sqlite3.h" {
    struct sqlite3
    fn sqlite3_close(db: *mut sqlite3) -> i32
}

pub struct Database {
    handle: *mut sqlite3

    auto fn close(self) { sqlite3_close(self.handle) }
}
```

## Libraries and C files

They stand in [`kraken.toml`](tool-project.md#c):

```toml
[c]
link = ["sqlite3"]             # libraries
sources = ["c/helper.c"]       # C files that are built with the program
include = ["vendor/include"]   # folders with headers
folders = ["vendor/lib"]       # folders with libraries
```

## What the compiler can't check

- that the C code itself is right
- that a pointer from C still leads to something
- that `read_bytes` doesn't read too far
- that C doesn't keep a pointer to a Kraken value after the call

The last one is a rule for you: a pointer to a Kraken variable is only good until the C function returns. If C keeps it and writes through it later, the program can miss that change without any message, or the memory can belong to something else by then. For memory that C keeps, let C make it, and hold its pointer in a struct [as above](#close-a-c-value).

The C library has both kinds. `putenv` keeps the pointer that it gets, and `setenv` makes its own copy:

```kraken check
import "std/c"

extern "C" from "stdlib.h" {
    fn putenv(entry: *mut u8) -> i32
    fn setenv(name: *u8, value: *u8, replace: i32) -> i32
}

fn wrong() {
    let mut entry = c.text("COLOR=red") else { return }
    putenv(&mut entry) // C keeps the pointer, but `entry` is freed at the end of this function
}

fn right() {
    let name = c.text("COLOR") else { return }
    let value = c.text("red") else { return }
    setenv(&name, &value, 1) // C has a copy, so nothing here has to stay
}
```

A value with a C pointer in it can't go to another [task](concurrency.md), because many C libraries don't allow that.

## Not there yet

Functions that C calls back, structs with fields, and constants of C. A small C file in `sources` can cover them.
