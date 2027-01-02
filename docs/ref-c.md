# Calling C

`extern "C"` declares functions, [structs](ref-c-structs.md) and constants of a C library, so that a program can use them.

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

- The header is always named. When the program is built, `clang` compares every declaration with it. A wrong number of parameters is an error, and so is a type that a value may not fit into. The message shows the right one. A larger type is fine, such as `i64` for the result of an `int`. `kraken check` doesn't need the header, so it doesn't compare.
- The header can also be a file of your own, in the folder of the Kraken file.
- A macro that is used like a function can be declared like one, with the types that fit: `fn MAX(a: i32, b: i32) -> i32` from `sys/param.h`. If it is a statement, such as `do { ... } while (0)`, it has no result.
- What a block declares can only be used in the same file, unless it is [`pub`](#use-it-in-other-files).

## Use it in other files

With a `pub` in front, a function, struct, union or constant of C belongs to its module like everything else. So only one file has to declare a library:

```kraken project
// file: kraken.toml
[package]
name = "drawing"
version = "0.1.0"

[c]
sources = ["c/shapes.c"]
include = ["c"]

// file: c/shapes.h
typedef struct { float width, height; } Box;
#define MAX_BOXES 8
float area(const Box *box);

// file: c/shapes.c
#include "shapes.h"

float area(const Box *box) { return box->width * box->height; }

// file: src/shapes.kr
extern "C" from "shapes.h" {
    pub const MAX_BOXES: i32
    pub struct Box { width: f32, height: f32 }
    pub fn area(box: *Box) -> f32
}

// file: src/main.kr
import "shapes"

fn main() {
    let box = shapes.Box(width: 2.0, height: 3.5)
    print(shapes.area(&box), shapes.MAX_BOXES)
}
//> 7 8
```

- **What is `pub` needs `pub` types.** Here, `area` has a `Box` in it, so `Box` is `pub` too. All fields of such a struct can be used everywhere.
- **A pointer to a `pub` struct** can also be in a `pub` function or field of Kraken: `*mut shapes.Box`. No other C pointer can.
- **A block can use a struct of another file:** `fn draw(box: *shapes.Box)`. If the header here has this struct too, `clang` compares the two.
- **One name for a struct and a function**, such as `struct stat` and `stat()`, needs two files. If one of them is `pub`, it needs two modules.

Often a small Kraken module around the library is better than `pub`. It can hide the pointers, [close what C has made](#close-a-c-value), and take a `&str` instead of a C text.

## Types

| C | Kraken |
| :--- | :--- |
| `signed char`, `short`, `int` | `i8`, `i16`, `i32` |
| `unsigned char`, `unsigned short`, `unsigned int` | `u8`, `u16`, `u32` |
| `long`, `long long`, `int64_t` | `i64` |
| `unsigned long`, `uint64_t`, `size_t` | `u64`, `u64`, `usize` |
| `char` | `i8`, but `u8` on Linux with ARM |
| `double`, `float`, `_Bool` | `f64`, `f32`, `bool` |
| an `enum` | `i32`, or `u32` if no value is below 0 |
| `const char *`, `const void *` | `*u8` |
| `char *`, `void *` | `*mut u8` |
| `sqlite3 *` | `*mut sqlite3`, after `struct sqlite3` in the block |
| a pointer that can be null | with a `?`: `*mut sqlite3?` |
| `sqlite3 **` | `*mut (*mut sqlite3?)` |
| `struct timespec` with its fields | [A struct with fields](ref-c-structs.md) |
| `void` as the result | nothing, so no `->` |

- **Not sure about a type?** Write `*u8?` for it and run `kraken build`. If that is wrong, the message shows the right one. Only for a `bool` there is no message, because C takes a pointer there too.
- `struct sqlite3` is declared without fields. Only C knows what is in it, so there can only be pointers to it.
- If C gives null for a type without a `?`, that is a [panic](ref-panics.md).

## Constants

A constant is declared with its type and without a value. The value comes from the header each time the program is built, so you don't have to look it up or copy it:

```kraken
extern "C" from "errno.h" {
    const ENOENT: i32
    const EACCES: i32
}

extern "C" from "limits.h" {
    const INT_MAX: i32
}

fn reason(code: i32) -> &str {
    return when code {
        ENOENT { "not found" }
        EACCES { "not allowed" }
        _ { "something else" }
    }
}

fn main() {
    print(INT_MAX, reason(2))
}
//> 2147483647 not found
```

- It can be a macro (`#define`), a value of an `enum` or a `static const`.
- Its type can be a number, `bool` or `&str`. If the value doesn't fit, the build stops, and the message shows the type that does.
- It works wherever a value does, also as an arm of a [`when`](ref-when.md#constants), and costs nothing while the program runs.
- It can't be the length of a [fixed array](ref-arrays.md) or part of another `const`. `kraken check` needs those values, and it doesn't read the header.
- `errno` and `stdout` are no constants, because their values are only known while the program runs. Write a small C function that gives them.

## Arguments

| Give | For |
| :--- | :--- |
| `&x` | `*T` |
| `&mut x` | `*mut T` |
| `&list` or `&array` | A pointer to the first item |
| `x` | A struct of C [without a pointer](ref-c-structs.md#without-a-pointer). C gets a copy |
| The name of a function, or a closure | A function that [C calls back](ref-c-callbacks.md) |
| [`c.text(s)`](std-c.md#text) | Text for C, which ends with a zero byte |

### How many items

C only gets the address of a list, and Kraken doesn't know how much C reads or writes there. If the number is too large, C writes behind the end, into memory that belongs to something else, and there is no message. So take the number from the list itself:

```kraken
extern "C" from "string.h" {
    fn memset(place: *mut u8, value: i32, count: usize) -> *mut u8
}

fn main() {
    let mut bytes = [1u8, 2, 3]
    memset(&mut bytes, 7, bytes.len())
    print(bytes)
}
//> [7, 7, 7]
```

- The other arguments can read `bytes` next to the `&mut bytes`, because C only gets an address. In a call of a Kraken function, that is an error.
- Some C functions count bytes and not items, so look into the documentation.
- C can't make a list longer. Give it one that already has enough items.

### What C gives back

Kraken can't read through a C pointer. [`std/c`](std-c.md) copies what is there:

| C gives a pointer to | Copy it with |
| :--- | :--- |
| Text that ends with a zero byte | [`c.read_text(p)`](std-c.md#read_text) |
| Some bytes | [`c.read_bytes(p, count)`](std-c.md#read_bytes) |
| A struct with fields, or a number | [`c.read(p)`](std-c.md#structs-and-numbers) |

`==` says if two C pointers lead to the same place.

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
frameworks = ["CoreGraphics"]  # frameworks of macOS
brew = ["sqlite"]              # how to get the libraries on a Mac
apt = ["libsqlite3-dev"]       # and on Debian and Ubuntu
```

## Objective-C

On a Mac, `sources` can also name `.m` files. This program asks macOS whether dark mode is on:

```kraken project mac
// file: kraken.toml
[package]
name = "looks"
version = "0.1.0"

[c]
sources = ["mac/looks.m"]
include = ["mac"]

// file: mac/looks.h
#include <stdbool.h>

bool is_dark(void);

// file: mac/looks.m
#import <Foundation/Foundation.h>
#include "looks.h"

bool is_dark(void) {
    NSUserDefaults *settings = NSUserDefaults.standardUserDefaults;
    NSString *style = [settings stringForKey:@"AppleInterfaceStyle"];
    return [style isEqualToString:@"Dark"];
}

// file: src/main.kr
extern "C" from "looks.h" {
    fn is_dark() -> bool
}

fn main() {
    print(is_dark() ? "dark mode" : "light mode")
}
```

- **Memory:** the files are built with ARC, which frees objects by itself. Older code that calls `release` can't be built.
- **Frameworks** that a `.m` file imports are linked by themselves. If a `.c` file or an `extern "C"` block uses one, name it in `frameworks`.
- **The header** has to be C. Put Objective-C in it between `#ifdef __OBJC__` and `#endif`.
- **Main thread:** `main` always runs in the first thread, which macOS needs for windows on the screen. That stays so after it has waited for a [task](concurrency.md).
- **In a long loop,** put an `@autoreleasepool` into the Objective-C function that the loop calls: `int count(void) { @autoreleasepool { ... } }`. Without one, the objects that it makes on the way can stay in memory until the program ends.
- **Linux** can't build such a project, and the error says so. `kraken check` works there.

C++ and Objective-C++ (`.mm`) can't be in `sources`. Make a library of them, and name it in `link`.

## What the compiler can't check

- that the C code itself is right
- that a pointer from C still leads to something
- that C stays inside of a list that it gets: [the number](#how-many-items) has to be right
- that `read_bytes` doesn't read too far
- when C [calls a function](ref-c-callbacks.md#what-the-compiler-cant-check) that it got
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
