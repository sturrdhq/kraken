# Panics

A panic stops the code when the program itself has a mistake, such as an index outside a list.

## What it looks like

```text
kraken panic: list index out of bounds: index 2, len 2
  --> src/main.kr:3:57
     in price
     called by total at src/main.kr:7:28
     called by main at src/main.kr:13:11
```

- **The first place** is the exact index, operator or method.
- **The lines below** are the functions that led there, up to `main` or the first function of the [task](concurrency.md).
- The text goes to the error output, after everything that the program has printed. The exit code isn't 0.

The text says what was wrong, with the values:

| Code | Text |
| :--- | :--- |
| `xs[i]` with an `i` of -1 | `list index out of bounds: index -1, len 3` |
| `xs[1..9]` | `list part out of bounds: 1..9, len 3` |
| `xs[2..1]` | `list part starts at 2, but ends at 1` |
| `text[2..9]` | `text part out of bounds: 2..9, len 6` |
| `text[0..1]` with the text `"é!"` | ``text part 0..1 ends in the middle of `é` (bytes 0..2)`` |
| `assert(a > 3)` | `assertion failed: a > 3` |

For a part of a text with `..=`, a release build leaves the numbers out, because they would make loops slower. With `--debug`, they are there.

You don't have to turn anything on for this. It works with `--debug` and `--release`, and costs no time while nothing panics.

A [`close`](ref-closing.md) that runs by itself has no place in its line, because no call for it stands in the code.

In a release build, the list can have gaps, because `clang` puts functions into each other and leaves calls out:

| You see | Why |
| :--- | :--- |
| A function is missing | Its last step was the call, so nothing had to come back to it |
| Another line without a place, or `...` | Two calls that are the same became one |

The first place is always right. A closure is called `closure 1 in main`. For the whole list, run the program with `--debug`. A call that repeats itself is one line with `(500 times)`, and of more than 32 calls, the ones in the middle are only counted.

## What can panic

| Code | When | Without a panic |
| :--- | :--- | :--- |
| `xs[i]`, `text[a..b]`, `xs[a..b]` | Outside of it, or in the middle of a character | [`get`](ref-lists.md#get), [`slice`](ref-lists.md#slice) |
| `m[key]` | The key isn't there | [`get`](ref-maps.md#get) |
| `xs.insert(i, x)`, `xs.swap(i, j)` | Outside the list | Check `xs.len()` |
| `a / b`, `a % b` | `b` is 0, for integers | Check `b` |
| `a + b`, `a - b`, `a * b`, `-a` | The result doesn't fit, with `--debug` or `--overflow=check` | [`checked_add`](ref-integers.md#checked_add) |
| `x.clamp(low, high)` | `low` is above `high` | |
| `assert(x)` | `x` is false | |
| `sync.spawn(f)` | No more tasks can be open, and each one waits for another one to end | Start fewer at once, or change [`set_task_limit`](std-sync.md#set_task_limit) |
| `print(x)` | The output can't be written, such as on a full disk | [`os.output`](std-os.md#print-a-lot), where `flush` fails instead |

No memory left and a full stack end the program too.

## Go on after a panic

[`sync.catch_panic`](std-sync.md#catch_panic) runs a [closure](ref-closures.md) and gives its result, or `none` after a panic. The closure can read the variables around it, but not change them. Everything that it owned is freed and [closed](ref-closing.md). The exit code of the program isn't 0 after that, also if it goes on to its end. Only a [test](ref-tests.md#test-a-panic) can still pass.

```kraken panic
import "std/sync"

fn main() {
    let xs = [1, 2, 3]
    print(sync.catch_panic(|| xs[2]))
    print(sync.catch_panic(|| xs[3]))
}
//> 3
//> none
```

An error isn't a panic. If the closure can fail, `catch_panic` gives its error, or the value, or `none` after a panic. Handle the error first, and then the `none`:

```kraken
import "std/sync"

fn part(xs: &[int], text: &str) -> int fails str {
    let i = text.parse_int() else { fail f"`{text}` is not a number" }
    return xs[i]
}

fn main() fails str {
    let xs = [10, 20]
    let n = (try sync.catch_panic(|| try part(&xs, "1"))) else {
        print("there was a panic")
        return
    }
    print(n)
}
//> 20
```

A server does this for you: [`std/http`](std-http.md) answers with `500` and goes on. For mistakes that you expect, use [errors](ref-errors.md) instead.

## In a task

A panic in a [task](concurrency.md) ends only that task. What it owns closes, and the others go on. Only who [waits for its result](std-sync.md#wait-for-a-result) gets a panic too, because there is none.

The whole program ends if the panic is in `main`, while the task holds a [`Mutex`](std-sync.md#mutex), or in a `close` that runs by itself.
