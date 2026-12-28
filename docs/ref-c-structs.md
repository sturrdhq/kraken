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

- **The fields** can be in any order. When the program is built, `clang` compares them with the header. If something is wrong or missing, the message says what C has.
- **If C has more fields** than the program needs, write [`..`](#only-some-fields) after the last one.
- **The places** of the fields in memory come from the header too. So C and Kraken use the same memory, nothing is copied, and it costs nothing.
- **Names** can be words of Kraken, such as `in` or `when`.
- A struct of which only C knows the fields is declared without them: [`struct sqlite3`](ref-c.md#types).

This needs `clang` 16 or newer. With an older one, a struct needs a `..`, and the message says so. Everything else on these pages works with older ones too.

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

## Only some fields

`..` means that C has more fields. In a new value, a `..` makes all others zero:

```kraken
extern "C" from "time.h" {
    struct tm { tm_year: i32, tm_mon: i32, tm_mday: i32, .. }
    fn timegm(date: *mut tm) -> i64
}

fn main() {
    let mut date = tm(tm_year: 100, tm_mday: 1, ..)
    print(timegm(&mut date))
    print(date)
}
//> 946684800
//> tm(tm_year: 100, tm_mon: 0, tm_mday: 1, ..)
```

The compiler can't know what is in the other fields. So such a value can't be compared with `==`, and can't go to another [task](concurrency.md). Its fields can do both.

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

Like all of C, it can only be used in the file that declares it, unless it is [`pub`](ref-c.md#use-it-in-other-files). A [trait](ref-traits.md) can give it functions.

## Without a pointer

Some C functions take a struct itself, or give one back. Then there is no `*` in the declaration:

```kraken
extern "C" from "stdlib.h" {
    struct div_t { quot: i32, rem: i32 }
    fn div(a: i32, b: i32) -> div_t
}

fn main() {
    let parts = div(17, 5)
    print(parts.quot, parts.rem)
}
//> 3 2
```

C gets a copy, so the value can be used again after the call, without a `.copy()`. Libraries for games do this for places and colours. This program draws a circle with [raylib](https://www.raylib.com), where the mouse is:

```kraken check
import "std/c"

extern "C" from "raylib.h" {
    struct Vector2 { x: f32, y: f32 }
    struct Color { r: u8, g: u8, b: u8, a: u8 }
    fn InitWindow(width: i32, height: i32, title: *u8)
    fn SetTargetFPS(frames: i32)
    fn WindowShouldClose() -> bool
    fn GetMousePosition() -> Vector2
    fn BeginDrawing()
    fn ClearBackground(color: Color)
    fn DrawCircleV(center: Vector2, radius: f32, color: Color)
    fn EndDrawing()
    fn CloseWindow()
}

fn main() {
    let title = c.text("Follow the mouse") else { return }
    let white = Color(r: 255, g: 255, b: 255, a: 255)
    let red = Color(r: 230, g: 60, b: 50, a: 255)
    InitWindow(800, 450, &title)
    SetTargetFPS(60)
    while !WindowShouldClose() {
        let mouse = GetMousePosition()
        BeginDrawing()
        ClearBackground(white)
        DrawCircleV(mouse, 20.0, red)
        EndDrawing()
    }
    CloseWindow()
}
```

In `kraken.toml`, it needs `link = ["raylib"]` under [`[c]`](ref-c.md#libraries-and-c-files), and the folders of the library if `clang` doesn't find them.

- **To let C change your value**, give it a pointer with `&mut`, as in [Use it](#use-it).
- **If C gives a pointer to a struct**, copy the struct with [`c.read`](std-c.md#structs-and-numbers).

## Unions

A `union` has all of its fields in the same place in memory. Libraries use it for events: the first number says which kind it is, and so which field is in use:

```kraken project
// file: kraken.toml
[package]
name = "events"
version = "0.1.0"

[c]
sources = ["c/events.c"]
include = ["c"]

// file: c/events.h
#include <stdbool.h>

enum { KEY = 1, CLICK = 2 };

typedef struct { int type; int key; } KeyEvent;
typedef struct { int type; float x, y; } ClickEvent;
typedef union { int type; KeyEvent key; ClickEvent click; } Event;

bool next_event(Event *event);

// file: c/events.c
#include "events.h"

bool next_event(Event *event) {
    static int round = 0;
    round++;
    if (round == 1) event->key = (KeyEvent){KEY, 32};
    if (round == 2) event->click = (ClickEvent){CLICK, 10, 20.5};
    return round <= 2;
}

// file: src/main.kr
extern "C" from "events.h" {
    const KEY: i32
    const CLICK: i32
    struct KeyEvent { key: i32, .. }
    struct ClickEvent { x: f32, y: f32, .. }
    union Event { type: i32, key: KeyEvent, click: ClickEvent }
    fn next_event(event: *mut Event) -> bool
}

fn main() {
    let mut event = Event(..)
    while next_event(&mut event) {
        when event.type {
            KEY { print("key", event.key.key) }
            CLICK { print("click", event.click.x, event.click.y) }
            _ {}
        }
    }
}
//> key 32
//> click 10 20.5
```

- **A new one** is all zero, `Event(..)`, or gets one field, `Event(type: 1)`.
- **Reading a field** takes the bytes as they are, as in C. Only the program can know which field is in use.
- **`..` after the last field** means that C has more of them, as in a struct.
- **With a pointer** in one of its fields, only C can change the fields that are in the same place, and a new value can't have them either. Reading them always works.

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

- a function in a field
- fields with only some bits, `int a : 3`, and packed structs
- an array without a length, or one of `bool`
