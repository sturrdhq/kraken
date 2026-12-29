# Errors

A function that can go wrong says so with `fails`. The caller has to handle the error, so none can be forgotten.

## Syntax

```kraken
fn parse_port(text: &str) -> int fails str {
    let port = text.parse_int() else { fail f"`{text}` is not a number" }
    if port < 1 || port > 65535 { fail f"{port} is not a port" }
    return port
}

fn main() {
    let port = parse_port("99999") else err {
        print("error:", err)
        return
    }
    print(port)
}
//> error: 99999 is not a port
```

`fails str` stands after the result. The error can have any type, and `str` is the usual one. A function without a result can fail too: `fn save() fails str`.

## fail

`fail value` ends the function with an error, as `return` ends it with a result. With `fails str`, a text from a variable needs a `.copy()`, as [everywhere else](ref-text.md#where-a-str-is-needed): `fail reason.copy()`.

## try

`try` gives the result, or passes the error on to the caller. The function around it has to have `fails` too, with the same type or [one that fits](#to-another-type-of-error).

```kraken
fn half(n: int) -> int fails str {
    if n % 2 != 0 { fail f"{n} is odd" }
    return n / 2
}

fn quarter(n: int) -> int fails str {
    return try half(try half(n))
}

fn main() {
    print(quarter(12) else 0)
    print(quarter(6) else 0)
}
//> 3
//> 0
```

`try` goes before the call. In a chain, use parentheses: `(try load()).name`.

## else

| Form | For an error |
| :--- | :--- |
| `f() else 0` | Gives another value |
| `f() else err { ... return }` | Runs the block with the error in `err`, and leaves |
| `f() else err { ... 0 }` | Runs the block, and its last line is the value |
| `f() else { return }` | Leaves without looking at the error |
| `f() else _ { ... }` | Goes on without looking at the error |
| [`if let x = f() { ... } else err { ... }`](ref-if.md#if-let-with-a-call-that-can-fail) | Runs one block for the result, and the other one for the error |

A block leaves with `return`, `fail`, `break`, `continue` or [`os.exit`](std-os.md#exit). If it doesn't leave, it goes on after the call. Then it has to give a value of the right type, and to name the error, or to say with `_` that it doesn't matter:

```kraken
fn load(name: &str) -> int fails str {
    if name == "" { fail "no name" }
    return 7
}

fn main() {
    let count = load("") else err {
        print("not loaded:", err)
        0
    }
    print(count)
}
//> not loaded: no name
//> 0
```

For a call without a result, the block needs no value: `save() else err { print(err) }`, or `save() else _ {}`.

In a condition, an error with a name needs parentheses: `if (load("") else err { print(err); 0 }) == 0 { ... }`. Without a name, `if load("") else 0 == 0` compares the `0` with the `0`, so write `(load("") else 0) == 0` there too.

An error that isn't handled doesn't compile:

```kraken error
fn save() fails str { fail "disk full" }

fn main() {
    save()
}
```

```text
error: unhandled error from `save`
  = help: say what happens if it fails:
              save() else err { print(err) }
```

## To another type of error

`try` changes the type of an error by itself in two cases.

**To a text:** a function with `fails str` takes an error that is a `&str`, and every error with an [`impl Debug`](ref-traits.md#debug). All errors of the library have one. The error becomes the text that `print` shows for it, and a `&str` is copied:

```kraken
import "std/json"

fn load(text: &str) -> [int] fails str {
    return try json.parse(text)
}

fn main() {
    let numbers = load("[1, true]") else err {
        print("error:", err)
        return
    }
    print(numbers)
}
//> error: [1]: expected a number, found true (line 1, column 5)
```

**To your own type:** `impl From[X] for ConfigError` says how a `ConfigError` is made out of an `X`. Write one for each type of error that can come:

```kraken
import "std/json"

enum ConfigError {
    Missing(name: str)
    Json(json.ParseError)
}

impl From[json.ParseError] for ConfigError {
    fn from(error: json.ParseError) -> Self { return ConfigError.Json(error) }
}

struct Config { port: int }

fn load(text: &str) -> Config fails ConfigError {
    if text.is_empty() { fail ConfigError.Missing("config") }
    return try json.parse(text)
}

fn main() {
    for text in ["{\"port\": 80}", "", "{"] {
        let config = load(text) else err {
            print(err)
            continue
        }
        print(config.port)
    }
}
//> 80
//> Missing("config")
//> Json(line 1, column 2: expected a name in double quotes, but the text ended)
```

With an enum as the error, the caller can use [`when`](ref-when.md) to do something different for each case.

- An error type of yours without an `impl Debug` doesn't become a text. The compiler says which `impl` is missing.
- `try` makes one step only: if an `A` can become a `B`, and a `B` a `C`, an `A` doesn't become a `C`.
- `X` can also be `&str`, `str` or a number. What `from` gives back can't point into the error, so copy a text with `str(error)`.
- `From` is only for your own structs and enums. You can also call it: `ConfigError.from(error)`.

To say more about an error, handle it yourself:

```kraken
fn number(text: &str) -> int fails str {
    return text.parse_int() else { fail f"`{text}` is not a number" }
}

fn port(text: &str) -> int fails str {
    return number(text) else err { fail f"port: {err}" }
}

fn main() {
    let p = port("x") else err {
        print(err)
        return
    }
    print(p)
}
//> port: `x` is not a number
```

## An error and an optional

`-> User? fails str` has three outcomes: a user, no user, and an error. Handle the error first and `none` afterwards. See [Optionals](ref-optionals.md#an-optional-and-an-error).

## Error, optional or panic?

| Use | When |
| :--- | :--- |
| [`T?`](ref-optionals.md) | There can be no value, and there is nothing to explain |
| `fails` | Something can go wrong, and the caller needs to know what |
| [Panic](ref-panics.md) | The program itself has a mistake |

## Cost

An error is a normal return value. There is no search for a handler, and a call that doesn't fail costs almost nothing extra. Changing the type of an error costs nothing either while nothing fails.
