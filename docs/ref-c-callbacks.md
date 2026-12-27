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
    let count = numbers.len()
    qsort(&mut numbers, count, 4, |a, b| *a - *b)
    print(numbers)
    qsort(&mut numbers, count, 4, largest_first)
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

## What C can get

- the name of a function
- a [closure](ref-closures.md) that uses nothing from outside

C only gets an address, and nothing else can come along. So this closure is an error, and a function in a variable or a field is one too:

```kraken error
extern "C" from "stdlib.h" {
    fn qsort(items: *mut i32, count: usize, size: usize, f: &fn(&i32, &i32) -> i32)
}

fn main() {
    let mut numbers: [i32] = [3, 1, 2]
    let count = numbers.len()
    let sign: i32 = -1
    qsort(&mut numbers, count, 4, |a, b| (*a - *b) * sign)
}
```

```text
error: this closure can't use `sign`
```

The address of a function is always the same one. Some C libraries need that, because they compare addresses to forget a function that they got before.

## What C can give to it

| C gives | Write |
| :--- | :--- |
| a number, `bool` or `enum` | The type from the [table](ref-c.md#types) |
| `const int *`, `int *` | `&i32` to read it, `&mut i32` to change it. It ends with the call |
| a pointer to something of C | `*mut sqlite3`, `*u8` |
| a pointer that can be null | with a `?`: `&i32?` |

Two things are a [panic](ref-panics.md):

- C gives null for a type without a `?`.
- C gives the same address for two parameters, and one of them is a `&mut`.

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

- **`&fn(..)`:** that C calls it [only during the call](#during-the-call-or-later) and on the same thread.
- **`longjmp`:** with it, a C function can jump back out of several functions at once. If a Kraken function is one of them, nothing in it is closed or freed, and the program goes on.
- **The stack of a thread that C starts:** if it is too small, the program ends without a message. In a [task](concurrency.md), there is one. Most functions need little, but one that calls itself many times can need a lot.
- **A function behind a `...`,** such as in `curl_easy_setopt`: its type, because the header doesn't say it.

## Signals

A function for `signal` or `sigaction` is an error, because almost nothing is allowed in there. To stop a server, use [`net.stop_on_signals`](std-net.md#stop_on_signals).

## Not there yet

A closure that uses variables, and C functions that take a function together with a `void *` for them. A small C file in [`sources`](ref-c.md#libraries-and-c-files) can cover them.
