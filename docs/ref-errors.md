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

`fail value` ends the function with an error, as `return` ends it with a result.

## try

`try` gives the result, or passes the error on to the caller. The function around it has to `fails` with the same type.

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
| `f() else { return }` | The same without looking at the error |

The block has to end with `return`, `fail`, `break`, `continue` or [`os.exit`](std-os.md#exit).

An error that isn't handled doesn't compile:

```kraken error
fn save() fails str { fail str("disk full") }

fn main() {
    save()
}
```

```text
error: unhandled error from `save`
  = help: handle the error with `else err { ... }`
```

## To another type of error

`try` can't change the type of an error. Use `else` and `fail`:

```kraken
enum ConfigError {
    Missing(name: str)
    Bad(text: str)
}

fn number(text: &str) -> int fails str {
    return text.parse_int() else { fail f"`{text}` is not a number" }
}

fn load(text: &str) -> int fails ConfigError {
    if text.is_empty() { fail ConfigError.Missing(str("port")) }
    return number(text) else err { fail ConfigError.Bad(err) }
}

fn main() {
    for text in ["80", "", "x"] {
        let port = load(text) else err {
            print(err)
            continue
        }
        print(port)
    }
}
//> 80
//> Missing("port")
//> Bad("`x` is not a number")
```

With an enum as the error, the caller can use [`when`](ref-when.md) to do something different for each case.

## An error and an optional

`-> User? fails str` has three outcomes: a user, no user, and an error. Handle the error first and `none` afterwards. See [Optionals](ref-optionals.md#an-optional-and-an-error).

## Error, optional or panic?

| Use | When |
| :--- | :--- |
| [`T?`](ref-optionals.md) | There can be no value, and there is nothing to explain |
| `fails` | Something can go wrong, and the caller needs to know what |
| [Panic](ref-panics.md) | The program itself has a mistake |

## Cost

An error is a normal return value. There is no search for a handler, and a call that doesn't fail costs almost nothing extra.
