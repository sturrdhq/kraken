# Functions

A function has a name, parameters and a result.

## Syntax

```kraken
fn add(a: int, b: int) -> int {
    return a + b
}

fn log(text: &str) {
    print("log:", text)
}

fn main() {
    log(f"{add(1, 2)}")
}
//> log: 3
```

- Every parameter has a type, and can have a [default value](#default-values). No function takes any number of arguments, except for the built-in [`print`](ref-built-in-functions.md#print).
- The type of the result stands after `->`. Without it, the function gives nothing.
- Arguments go in the order of the parameters. A call can also name them, as in `area(width: 2, height: 3)`. The compiler checks the names, but the order stays the same.
- A `_` before a parameter says that the code doesn't use it, as in `_width: int`. A call still names it without the `_`.
- Two functions in a module can't have the same name.
- Functions can only stand at the top level or in a type, not in another function.

## Parameters

The type says what the function may do with the value. The call shows it too.

| Parameter | Call | Meaning |
| :--- | :--- | :--- |
| `user: &User` | `show(&user)` | Reads it |
| `user: &mut User` | `rename(&mut user)` | Changes it |
| `user: User` | `save(user)` | Takes it. The caller can't use it any more, unless it passes `user.copy()` |

```kraken
struct User { name: str }

fn show(user: &User) { print(user.name) }
fn rename(user: &mut User, name: str) { user.name = name }
fn into_name(user: User) -> str { return user.name }

fn main() {
    let mut user = User(name: "Ada")
    rename(&mut user, "Grace")
    show(&user)
    print(into_name(user))
}
//> Grace
//> Grace
```

Numbers and other small values are simply copied. See [Ownership](ref-ownership.md) and [Borrowing](ref-borrowing.md).

A parameter can't be changed itself. For a copy that can change, write `let mut n = n`.

## Default values

`= value` after the type says what the parameter is if a call leaves it out:

```kraken
fn address(host: &str, port: int = 8080, tls: bool = false) -> str {
    return f"{tls ? "https" : "http"}://{host}:{port}"
}

fn main() {
    print(address("a.org"))
    print(address("a.org", 443))
    print(address("a.org", tls: true))
}
//> http://a.org:8080
//> http://a.org:443
//> https://a.org:8080
```

- It costs nothing: the program is the same as with the value written in the call.
- The parameters with a default value come last.
- After one that is left out, the others need their names, as `tls: true` above.
- Each call gets a new value. So a function can change the list from `tags: [str] = []`, and the next call still starts with an empty one.

The value can be a number, a text, a `bool`, a `char`, `none` or a [constant](ref-variables.md#const), and a list, a map, a struct or a variant made of these. It can't use another parameter, and it can't call a function. The one exception is the copy of a constant text for a `str`: `host: str = HOST.copy()`. For everything else, use `none`, and calculate the value in the function:

```kraken
fn read(size: int, limit: int? = none) -> int {
    let limit = limit else size * 2
    return limit
}

fn main() {
    print(read(10), read(10, limit: 5))
}
//> 20 5
```

Some places have no default values:

- A parameter that the function changes, such as `out: &mut [int]`.
- [Closures](ref-closures.md), and functions [of C](ref-c.md).
- The functions of an `impl`. There, the value [stands in the trait](ref-traits.md#the-signature-has-to-fit).
- A function that is used as a value: after `let f = address`, `f` needs all three arguments. For fewer, write a closure: `|host: &str| address(host)`.

## return

`return value` ends the function with a result, and `return` ends one without. A function with a result has to return on every path:

```kraken error
fn sign(n: int) -> int {
    if n > 0 { return 1 }
    if n < 0 { return -1 }
}

fn main() { print(sign(0)) }
```

```text
error: `sign` can finish without returning a value
  = help: add a `return` with a value of type `int` after the `if`
```

**A function never gives back its last line by itself.** Without the word `return`, that is an error:

```kraken error
fn next(n: int) -> int { n + 1 }

fn main() { print(next(1)) }
```

```text
error: `next` can finish without returning a value
  = help: a function only gives back a value with `return`, so write it before the value:
              fn next(n: int) -> int { return n + 1 }
```

A [closure](ref-closures.md) with `{ }` needs `return` too. A short one such as `|x| x * 2` doesn't. A block that gives a value, such as in an [`if`](ref-if.md), ends with the value itself.

A result that isn't used is no error. For a function that can [fail](ref-errors.md), the error has to be handled.

## main

The program starts in `fn main()`. It has no parameters. The arguments of the program come from [`os.args`](std-os.md#args).

`fn main() fails str` can use `try`. For an error, the program writes `error: ` and the text to the error output, and ends with code 1.

```kraken
fn load() -> int fails str { return 5 }

fn main() fails str {
    print(try load())
}
//> 5
```

To end with another code, call [`os.exit`](std-os.md#exit).

## More

| In a signature | Page |
| :--- | :--- |
| `fails str` | [Errors](ref-errors.md) |
| `-> &str from text` | [From](ref-from.md) |
| `fn first[T](...)` | [Generics](ref-generics.md) |
| `pub fn` | [Modules](ref-modules.md#pub) |
| a function inside a type | [Methods](ref-methods.md) |
| a function as a value | [Function Types](ref-function-types.md) |
