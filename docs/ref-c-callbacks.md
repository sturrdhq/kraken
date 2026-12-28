# C Calls Kraken

Some C functions take a function and call it, such as `qsort`, which asks it how to sort. That can be a function of Kraken.

## Syntax

```kraken
extern "C" from "stdlib.h" {
    fn qsort(items: *mut i32, count: usize, size: usize, f: &fn(&i32, &i32) -> i32)
}

fn largest_first(a: &i32, b: &i32) -> i32 { return *b - *a }

fn main() {
    let mut numbers: [i32] = [3, 1, 2]
    qsort(&mut numbers, numbers.len(), 4, |a, b| *a - *b)
    print(numbers)
    qsort(&mut numbers, numbers.len(), 4, largest_first)
    print(numbers)
}
//> [1, 2, 3]
//> [3, 2, 1]
```

The `4` is the size of an `i32` in bytes. Take the [number of items](ref-c.md#how-many-items) from the list, because Kraken can't check it.

In the declaration, the parameter gets the [type of a function](ref-function-types.md). When the program is built, `clang` compares it with the header, like every other type.

## During the call, or later

| Declare it as | If C |
| :--- | :--- |
| `&fn(..)` | Calls it only while the C function runs, and on the same thread, as `qsort` does |
| `&mut fn(..)` | The same, for a [closure that changes variables](#a-closure-with-variables) |
| `fn(..)` | Keeps it, and calls it later or from another thread, as `atexit` does |

The header doesn't say which one it is, so look into the documentation of the C library. If you aren't sure, take `fn(..)`. Kraken can't check it, and with a wrong `&` the program can crash, hang or compute wrong values.

```kraken
extern "C" from "stdlib.h" {
    fn atexit(f: fn()) -> i32
}

fn goodbye() { print("goodbye") }

fn main() {
    atexit(goodbye)
    print("hello")
}
//> hello
//> goodbye
```

### If C can do without it

Some C functions also take a null instead of a function. Put the type in brackets with a `?` after it, and a call can give `none`:

```kraken
import "std/c"

extern "C" from "glob.h" {
    struct glob_t { gl_pathc: usize, .. }
    fn glob(
        pattern: *u8,
        flags: i32,
        failed: (fn(*u8, i32) -> i32)?,
        found: *mut glob_t,
    ) -> i32
    fn globfree(found: *mut glob_t)
}

fn main() {
    let pattern = c.text("/et[c]") else { return }
    let mut found = glob_t(..)
    print(glob(&pattern, 0, none, &mut found), found.gl_pathc)
    globfree(&mut found)
}
//> 0 1
```

Whether null is allowed is in the documentation of the C library. Most headers don't say it. A few do, such as Apple's for `atexit`, but Kraken doesn't check that.

## What C can get

- the name of a function
- a [closure](ref-closures.md) that uses nothing from outside
- a [closure with variables](#a-closure-with-variables), if C has a `void *` for them

Without that `void *`, C only gets an address, and nothing else can come along. So this closure is an error, and a function in a variable or a field is one too:

```kraken error
extern "C" from "stdlib.h" {
    fn qsort(items: *mut i32, count: usize, size: usize, f: &fn(&i32, &i32) -> i32)
}

fn main() {
    let mut numbers: [i32] = [3, 1, 2]
    let sign: i32 = -1
    qsort(&mut numbers, numbers.len(), 4, |a, b| (*a - *b) * sign)
}
```

```text
error: this closure can't use `sign`
  = help: if C has a `void *` for it, declare that: `f: &fn(f.data), f.data`
```

The address of a function is always the same one. Some C libraries need that, because they compare addresses to forget a function that they got before.

## A closure with variables

Many C functions take a `void *` together with the function, and give it back with each call. Declare it as the `.data` of the function. Then a closure can use the variables around it:

```kraken project
// file: kraken.toml
[package]
name = "steps"
version = "0.1.0"

[c]
sources = ["c/steps.c"]
include = ["c"]

// file: c/steps.h
void count_to(int last, void (*step)(void *data, int number), void *data);

// file: c/steps.c
#include "steps.h"

void count_to(int last, void (*step)(void *data, int number), void *data) {
    for (int i = 1; i <= last; i++) step(data, i);
}

// file: src/main.kr
extern "C" from "steps.h" {
    fn count_to(last: i32, step: &mut fn(step.data, i32), step.data)
}

fn main() {
    let mut sum = 0
    count_to(4, |number| { sum += number as int })
    print(sum)
}
//> 10
```

- **`step.data`** stands in both places where C has the `void *`: in the type of the function, and as a parameter of the C function. The call leaves it out.
- **`&mut fn(..)`** lets the closure change variables. With `&fn(..)` it can only read them.
- **While it runs,** C can't call a closure that changes variables a second time. That is a [panic](ref-panics.md).
- **During the call** is the only time when C can use it, because of the `&`. For later, see [If C keeps the closure](#if-c-keeps-the-closure).

### Two functions with one `void *`

Some C functions take two functions, but only one `void *` for both. Then one of them can be a closure with variables. The other one gets the pointer as `*mut u8` and doesn't use it:

```kraken project
// file: kraken.toml
[package]
name = "walk"
version = "0.1.0"

[c]
sources = ["c/walk.c"]
include = ["c"]

// file: c/walk.h
void walk(void (*each)(void *data, int number), void (*done)(void *data, int count),
          void *data);

// file: c/walk.c
#include "walk.h"

void walk(void (*each)(void *data, int number), void (*done)(void *data, int count),
          void *data) {
    for (int i = 1; i <= 3; i++) each(data, i);
    done(data, 3);
}

// file: src/main.kr
extern "C" from "walk.h" {
    fn walk(each: &mut fn(each.data, i32), done: &fn(*mut u8, i32), each.data)
}

fn main() {
    let mut sum = 0
    walk(|number| { sum += number as int }, |_data, count| { print("numbers:", count) })
    print("sum:", sum)
}
//> numbers: 3
//> sum: 6
```

### Buttons and other events

A window usually has one C function that runs until somebody closes it, and calls back at every click. One closure is enough for all buttons. It can change plain variables, because C only calls it while `run` runs:

```kraken project
// file: kraken.toml
[package]
name = "score"
version = "0.1.0"

[c]
sources = ["c/panel.c"]
include = ["c"]

// file: c/panel.h
// Calls `pressed` with the number of the button at every press.
void panel_run(void (*pressed)(void *data, int button), void *data);

// file: c/panel.c
#include "panel.h"

// Stands for a real window: somebody presses 1, 1, 2 and 1.
void panel_run(void (*pressed)(void *data, int button), void *data) {
    int presses[] = {1, 1, 2, 1};
    for (int i = 0; i < 4; i++) pressed(data, presses[i]);
}

// file: src/panel.kr
extern "C" from "panel.h" {
    fn panel_run(pressed: &mut fn(pressed.data, i32), pressed.data)
}

pub const PLUS: i32 = 1
pub const RESET: i32 = 2

/// Runs until the window is closed. `pressed` gets the number of the button.
pub fn run(pressed: &mut fn(i32)) { panel_run(pressed) }

// file: src/main.kr
import "panel"

fn main() {
    let mut score = 0
    panel.run(|button| {
        if button == panel.PLUS { score += 1 }
        if button == panel.RESET { score = 0 }
        print("score:", score)
    })
    print("closed with", score)
}
//> score: 1
//> score: 2
//> score: 0
//> score: 1
//> closed with 1
```

`panel.kr` keeps everything about C in one file. Its `run` takes a normal closure and passes it on, so the rest of the program sees nothing of C.

### If C keeps the closure

A button often keeps its function until it is gone. Then write the type without a `&`. Many C libraries also take a function that frees the `void *`. That is the `.free`:

```kraken project
// file: kraken.toml
[package]
name = "button"
version = "0.1.0"

[c]
sources = ["c/button.c"]
include = ["c"]

// file: c/button.h
// Calls `clicked` at every press. `done` frees the data when the button is gone.
void button_new(void (*clicked)(void *data), void *data, void (*done)(void *data));
void button_press(void);
void button_close(void);

// file: c/button.c
#include "button.h"

static void (*on_click)(void *data);
static void (*on_done)(void *data);
static void *on_data;

void button_new(void (*clicked)(void *data), void *data, void (*done)(void *data)) {
    on_click = clicked;
    on_data = data;
    on_done = done;
}

void button_press(void) { on_click(on_data); }

void button_close(void) { on_done(on_data); }

// file: src/main.kr
import "std/sync"

extern "C" from "button.h" {
    fn button_new(clicked: fn(clicked.data), clicked.data, clicked.free)
    fn button_press()
    fn button_close()
}

fn add_button(name: str) {
    let clicks = sync.mutex(0)
    button_new(|| {
        let count = clicks.with_lock(|n| { *n += 1; return *n })
        print(name, count)
    })
}

fn main() {
    add_button(str("save"))
    button_press()
    button_press()
    button_close()
}
//> save 1
//> save 2
```

- **It owns what it uses,** like every closure that is [kept](ref-closures.md#keep-a-closure). So `name` is still there after `add_button` is done. To change something, use a [`Mutex`](std-sync.md#mutex-1).
- **`clicked.free`** stands where C takes the function that frees the `void *`. The call leaves it out. When C calls it, the closure and everything in it is closed.
- **C can free it on any thread,** and also inside of its own call, for example if a button removes itself. Then it is closed right after that call.
- **Without a `.free`** it is never closed, because only C knows when it is done with it.
- **With a `?`,** as in `clicked: (fn(clicked.data))?`, a call can give [`none`](#if-c-can-do-without-it). Then C gets a null for all three.

### Take a closure back

Some C libraries have a second function that removes what the first one added. They find it by its address, so give both the same variable:

```kraken project
// file: kraken.toml
[package]
name = "keys"
version = "0.1.0"

[c]
sources = ["c/keys.c"]
include = ["c"]

// file: c/keys.h
void keys_add(void (*pressed)(void *data, int key), void *data);
void keys_remove(void (*pressed)(void *data, int key), void *data);
void keys_send(int key);

// file: c/keys.c
#include "keys.h"

static struct { void (*pressed)(void *data, int key); void *data; } all[8];
static int count;

void keys_add(void (*pressed)(void *data, int key), void *data) {
    all[count].pressed = pressed;
    all[count++].data = data;
}

void keys_remove(void (*pressed)(void *data, int key), void *data) {
    for (int i = 0; i < count; i++) {
        if (all[i].pressed == pressed && all[i].data == data) all[i--] = all[--count];
    }
}

void keys_send(int key) {
    for (int i = 0; i < count; i++) all[i].pressed(all[i].data, key);
}

// file: src/main.kr
extern "C" from "keys.h" {
    fn keys_add(pressed: fn(pressed.data, i32), pressed.data)
    fn keys_remove(pressed: fn(pressed.data, i32), pressed.data)
    fn keys_send(key: i32)
}

fn main() {
    let name = str("editor")
    let pressed = |key: i32| print(name, "got", key)
    keys_add(pressed)
    keys_send(65)
    keys_remove(pressed)
    keys_send(66)
}
//> editor got 65
```

- **The same closure written twice** is two closures. Then C doesn't find the first one.
- **The name of a function** has another address than a variable with this function in it. Use the same one of the two for both calls.
- **It is only closed** if C frees it as often as it got it, and the variable is gone too. Here, C has no `.free`, so the memory of the closure stays until the program ends. That is fine for a few closures, but not for new ones all the time.

## What C can give to it

| C gives | Write |
| :--- | :--- |
| a number, `bool` or `enum` | The type from the [table](ref-c.md#types) |
| `const int *`, `int *` | `&i32` to read it, `&mut i32` to change it. It ends with the call |
| a pointer to a struct or a union | [`&Event`, `&mut Event`](#structs-and-unions) |
| any other pointer of C | `*mut sqlite3`, `*u8` |
| a pointer that can be null | with a `?`: `&i32?` |

Two things are a [panic](ref-panics.md):

- C gives null for a type without a `?`.
- C gives the same address for two parameters, and one of them is a `&mut`. That also counts for a struct and one of its own fields.

### Structs and unions

Many C libraries show each event to a function of yours. Declare the [struct](ref-c-structs.md) or the [union](ref-c-structs.md#unions) with its fields, and take it with a `&mut` or a `&`:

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

// Shows each event to `filter` first, which can change it. Returns the last key.
int run_events(void (*filter)(void *data, Event *event), void *data);

// file: c/events.c
#include "events.h"

int run_events(void (*filter)(void *data, Event *event), void *data) {
    Event key = {.key = {KEY, 'a'}};
    Event click = {.click = {CLICK, 10, 20.5}};
    filter(data, &key);
    filter(data, &click);
    return key.key.key;
}

// file: src/main.kr
extern "C" from "events.h" {
    const KEY: i32
    const CLICK: i32
    struct KeyEvent { key: i32, .. }
    struct ClickEvent { x: f32, y: f32, .. }
    union Event { type: i32, key: KeyEvent, click: ClickEvent }
    fn run_events(filter: &mut fn(filter.data, &mut Event), filter.data) -> i32
}

fn main() {
    let mut clicks: [ClickEvent] = []
    let key = run_events(|event| {
        when event.type {
            KEY { event.key.key = 'b' as i32 }
            CLICK { clicks.push(event.click.copy()) }
            _ {}
        }
    })
    print("key", key, "clicks", clicks.len(), clicks[0].x, clicks[0].y)
}
//> key 98 clicks 1 10 20.5
```

- **It is the one of C itself.** Nothing is copied. What the function changes through a `&mut` is changed in C too, such as the key here.
- **With a `&`** the function can only read it. For a `const Event *`, `&` is the only one that is allowed.
- **It ends with the call.** To keep something, copy it: `event.click.copy()`, or all of it with `(*event).copy()`.
- **A struct without fields,** such as `struct sqlite3`, stays a C pointer: `*mut sqlite3`.

The same works for a function of the C library, such as `qsort` with a list of structs: `compare: &fn(&div_t, &div_t) -> i32`.

## Panics and errors

A panic in such a function ends the whole program, also in a [task](concurrency.md), because it can't go through C code. To go on, catch it inside:

```kraken check
import "std/sync"

fn compare(a: &i32, b: &i32) -> i32 {
    return sync.catch_panic(|| *a / *b) else 0
}
```

The text of the panic is still printed, and the exit code of the program [isn't 0](ref-panics.md#go-on-after-a-panic) at its end.

The function can't have `fails`. Handle the error in it, and give C a number that says so.

## Tasks

The function can do what every other one can, also start [tasks](concurrency.md) and wait for them, even if C calls it on a thread of its own.

If a task calls C and the function waits, the task keeps its thread, because C has to go on in the same one. At most 255 tasks should wait like that at the same time. At 256, no other task can run. If they wait for one of those, the program stands still forever. After a second, it prints a line that says so.

## What the compiler can't check

- **`&fn(..)` and `&mut fn(..)`:** that C calls it [only during the call](#during-the-call-or-later) and on the same thread.
- **`.free`:** that C doesn't call a closure after it has freed it, and doesn't free it on one thread while another one calls it.
- **`longjmp`:** with it, a C function can jump back out of several functions at once. If a Kraken function is one of them, nothing in it is closed or freed, and the program goes on.
- **The stack of a thread that C starts:** if it is too small, the program ends without a message. In a [task](concurrency.md), there is one. Most functions need little, but one that calls itself many times can need a lot.
- **A function behind a `...`,** such as in `curl_easy_setopt`: its type, because the header doesn't say it.

## Signals

A function for `signal` or `sigaction` is an error, because almost nothing is allowed in there. To stop a server, use [`net.stop_on_signals`](std-net.md#stop_on_signals).

## Not there yet

- A struct itself, without a pointer, as a parameter or as the result: `fn(div_t)`. Write a small C function that gives a pointer to it.
- A function in a [struct of C](ref-c-structs.md), and one that C gives back. Write a small C function for it.
- A `?` after a function with a `&`. Leave out the `&`: `(fn(i32))?`. But with `.data` and no `.free`, each call then keeps its closure for good, because Kraken can't know when C is done with it. So only do that for a few calls, or write a small C function.
