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
    qsort(&mut numbers, 3, 4, |a, b| *a - *b)
    print(numbers)
    qsort(&mut numbers, 3, 4, largest_first)
    print(numbers)
}
//> [1, 2, 3]
//> [3, 2, 1]
```

In the declaration, the parameter gets the [type of a function](ref-function-types.md). When the program is built, `clang` compares it with the header, like every other type.

## During the call, or later

| Declare it as | If C |
| :--- | :--- |
| `&fn(..)` | Calls it only while the C function runs, and on the same thread, as `qsort` does |
| `fn(..)` | Keeps it, and calls it later or from another thread, as `atexit` does |

The header doesn't say which one it is, so look into the documentation of the C library. If you aren't sure, take `fn(..)`.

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
    let sign: i32 = -1
    qsort(&mut numbers, 3, 4, |a, b| (*a - *b) * sign)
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

If C gives null for a type without a `?`, that is a [panic](ref-panics.md).

## Panics and errors

A panic in such a function ends the whole program, also in a [task](concurrency.md), because it can't go through C code. To go on, catch it inside:

```kraken check
import "std/sync"

fn compare(a: &i32, b: &i32) -> i32 {
    return sync.catch_panic(|| *a / *b) else 0
}
```

The function can't have `fails`. Handle the error in it, and give C a number that says so.

## Tasks

The function can do what every other one can, also start [tasks](concurrency.md) and wait for them, even if C calls it on a thread of its own.

If a task calls C and the function waits, the task keeps its thread, because C has to go on in the same one. At most 256 tasks can wait like that at the same time. With more, all others have to wait too, and the program says so.

## What the compiler can't check

- that C calls a `&fn(..)` only during the call and on the same thread
- that C doesn't jump over a Kraken function with `longjmp`
- that a thread of C has enough stack
- the type of a function behind a `...`, such as in `curl_easy_setopt`, because the header doesn't say it

## Signals

A function for `signal` or `sigaction` is an error, because almost nothing is allowed in there. To stop a server, use [`net.stop_on_signals`](std-net.md#stop_on_signals).

## Not there yet

A closure that uses variables, and C functions that take a function together with a `void *` for them. A small C file in [`sources`](ref-c.md#libraries-and-c-files) can cover them.
