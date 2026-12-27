# Structs of C

Many C functions fill or read a struct, such as a time or a rectangle. Declare it with its fields, and use it like a struct of Kraken.

## Syntax

```kraken
extern "C" from "time.h" {
    struct timespec { tv_sec: i64, tv_nsec: i64 }
    const TIME_UTC: i32
    fn timespec_get(time: *mut timespec, base: i32) -> i32
}

fn main() {
    let mut now = timespec(tv_sec: 0, tv_nsec: 0)
    timespec_get(&mut now, TIME_UTC)
    print(now.tv_sec > 1_700_000_000)
}
//> true
```

- **All fields** of the struct have to be there, in any order. When the program is built, `clang` compares them with the header. If something is wrong or missing, the message says what C has.
- **The places** of the fields in memory come from the header too. So C and Kraken use the same memory, nothing is copied, and it costs nothing.
- **Names** can be words of Kraken, such as `in` or `when`.
- A struct of which only C knows the fields is declared without them: [`struct sqlite3`](ref-c.md#types).

This needs `clang` 16 or newer. Everything else on these pages works with older ones too.

## Fields

| C | Kraken |
| :--- | :--- |
| `int`, `float`, `bool`, ... | The type from the [table](ref-c.md#types) |
| an `enum` | `i32` |
| `char` | `u8`, also where a [parameter](ref-c.md#types) would be `i8` |
| `char name[16]` | `[u8; 16]` |
| `float m[4][2]` | `[[f32; 2]; 4]` |
| `struct point at` | `at: point`, after `struct point { .. }` in the block |
| `const char *`, `struct node *` | `*u8?`, `*mut node?` |

A pointer always has a `?`, because C can write null there. A `bool` is always `true` or `false`, whatever number C writes.

## Use it

It is a value like any other: it can be copied, compared and printed, and stand in a list or a struct of your own. Give it to C with `&` or `&mut`, and a list of them too:

```kraken project
// file: kraken.toml
[package]
name = "areas"
version = "0.1.0"

[c]
sources = ["c/shapes.c"]
include = ["c"]

// file: c/shapes.h
#include <stddef.h>

typedef struct { float width, height; } Box;

void grow(Box *box, float by);
float total(const Box *all, size_t count);

// file: c/shapes.c
#include "shapes.h"

void grow(Box *box, float by) {
    box->width += by;
    box->height += by;
}

float total(const Box *all, size_t count) {
    float sum = 0;
    for (size_t i = 0; i < count; i++) sum += all[i].width * all[i].height;
    return sum;
}

// file: src/main.kr
extern "C" from "shapes.h" {
    struct Box { width: f32, height: f32 }
    fn grow(box: *mut Box, by: f32)
    fn total(all: *Box, count: usize) -> f32
}

fn main() {
    let mut boxes = [Box(width: 2.0, height: 3.0), Box(width: 1.0, height: 1.0)]
    grow(&mut boxes[1], 0.5)
    print(boxes[1])
    print(total(&boxes, boxes.len()))
}
//> Box(width: 1.5, height: 1.5)
//> 8.25
```

Like all of C, it can only be used in the file that declares it. A [trait](ref-traits.md) can give it functions.

## Pointers in fields

Only a pointer that came from C can go into a field. `&x` is an error, because C could use it for longer than `x` lives:

```kraken error
extern "C" from "sys/uio.h" {
    struct iovec { iov_base: *mut u8?, iov_len: usize }
}

fn main() {
    let mut data = [1u8, 2, 3]
    print(iovec(iov_base: &mut data, iov_len: 3))
}
```

```text
error: type mismatch: expected `*mut u8?`, found `&mut [u8]`
  = help: only a pointer that C gave can be here, because C could use it for longer than the value lives
```

A struct with a pointer in it can't go to another [task](concurrency.md).

## Not there yet

Each of these is an error that says so. A small C function in [`sources`](ref-c.md#libraries-and-c-files) can read them.

- a struct itself as a parameter or result of a C function, and not a pointer to it
- a `union`, and only some of the fields
- a function in a field
- fields with only some bits, `int a : 3`, and packed structs
- an array without a length, or one of `bool`
