# Panics

A panic stops the code when the program itself has a mistake, such as an index outside a list.

## What it looks like

```text
kraken panic: list index out of bounds: index 5, len 2
  --> src/main.kr:14:9
```

The place is the exact index, operator or method. The text goes to the error output, after everything that the program has printed. The exit code isn't 0.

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

No memory left and a full stack end the program too.

## Go on after a panic

[`sync.catch_panic(f, value)`](std-sync.md#catch_panic) calls `f(value)` and gives its result, or `none` after a panic. Everything that `f` owned is freed and [closed](ref-closing.md). The exit code of the program isn't 0 after that, also if it goes on to its end.

```kraken panic
import "std/sync"

fn third(xs: [int]) -> int { return xs[2] }

fn main() {
    print(sync.catch_panic(third, [1, 2, 3]))
    print(sync.catch_panic(third, [1]))
}
//> 3
//> none
```

A server does this for you: [`std/http`](std-http.md) answers with `500` and goes on. For mistakes that you expect, use [errors](ref-errors.md) instead.

## In a task

A panic in a [task](concurrency.md) ends only that task. What it owns closes, and the others go on.

The whole program ends if the panic is in `main`, while the task holds a [`Mutex`](std-sync.md#mutex), or in a `close` that runs by itself.
