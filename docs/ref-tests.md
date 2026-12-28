# Tests

A `test` block holds code that checks other code. `kraken test` runs all of them.

## Syntax

```kraken
fn add(a: int, b: int) -> int { return a + b }

test "adds two numbers" {
    assert(add(1, 2) == 3)
    assert(add(-1, 1) == 0, "a negative number")
}

fn main() { print(add(1, 2)) }
//> 3
```

- A test stands at the top level of any file, next to the code or in a file of its own. A file with only tests needs no `main`.
- It passes if it reaches its end without a [panic](ref-panics.md). [`assert`](ref-built-in-functions.md#assert) panics if its condition is false.
- It can see everything in its module, also private items.
- Two tests in a file can't have the same name.
- `test` is only a special word here, so a function can still be called `test`.

## Run them

```sh
kraken test                     # all tests in the current folder and below
kraken test math.kr             # one file
kraken test --filter "adds"     # only tests with this text in their name
```

Every test runs in a process of its own, so a panic in one doesn't stop the others. Tests run in a debug build, where an [overflow](ref-integers.md#overflow) panics. See [`kraken test`](tool-cli.md#kraken-test) for all options.

Tests aren't part of the program that `kraken build` makes.

## Test an error

```kraken
fn port(text: &str) -> int fails str {
    return text.parse_int() else { fail f"`{text}` is not a number" }
}

fn error_of(text: &str) -> str? {
    let _ = port(text) else err { return err }
    return none
}

test "a wrong port is an error" {
    assert(error_of("80").is_none())
    assert((error_of("x") else "").contains("not a number"))
}
```

## Test a panic

To test that a function panics, catch the panic with [`sync.catch_panic`](std-sync.md#catch_panic). It gives `none` after a panic:

```kraken
import "std/sync"

fn half(n: int) -> int {
    assert(n % 2 == 0, "only for even numbers")
    return n / 2
}

test "an odd number panics" {
    assert(sync.catch_panic(|| half(3)).is_none())
}
```

For a function without a result, it gives `false` after a panic: `assert(!sync.catch_panic(|| check(-1)))`.

You only see the message of the caught panic if the test fails for another reason. These panics still make the test fail:

- one in a [task](concurrency.md), if the task doesn't catch it itself
- one while a [`Mutex`](std-sync.md#mutex) is locked
- one in a function of a running [web server](std-http.md), although the server answers with `500` and goes on

[Testing](testing.md) in the guide has more, such as testing a web server and a database.
