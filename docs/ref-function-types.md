# Function Types

A function can be stored in a variable, a field or a list, and passed to another function.

## Syntax

The type is written like the signature, without the name: `fn(int, &str) -> bool`.

```kraken
fn double(n: int) -> int { return n * 2 }
fn square(n: int) -> int { return n * n }

fn apply(f: fn(int) -> int, n: int) -> int { return f(n) }

fn main() {
    let all = [double, square]
    print(apply(double, 4), all[1](5))
}
//> 8 25
```

- Names of parameters are allowed and don't change the type: `fn(name: &str)`.
- With an error: `fn(&str) -> int fails str`.
- An optional one needs parentheses: `(fn(int) -> int)?`.

## What can be a value

| Kind | Example |
| :--- | :--- |
| A function | `double`, `shapes.area` |
| A function of a type | `User.new` |
| A method | `User.greet` is a `fn(&User)` |
| A generic function, with its types | `first[int]` |
| A [closure](ref-closures.md#keep-a-closure) | `\|x\| x + n` |

Built-in functions, enum variants and `main` can only be called.

In an `extern "C"` block, a function type is for a function that [C calls](ref-c-callbacks.md).

A parameter with the type `&fn(int) -> int` or `&mut fn(int)` is for a [closure that is used during the call](ref-closures.md#what-it-may-do). A [pointer to a variable that holds a function](ref-closures.md#a-pointer-to-a-function-variable) has parentheses: `&(fn(int) -> int)`.

## In a field

```kraken
struct Route {
    path: str
    handler: fn(&str) -> str
}

fn hello(name: &str) -> str { return f"hello {name}" }

fn main() {
    let route = Route(path: "/", handler: hello)
    print(route.handler("Ada"))
}
//> hello Ada
```

If the type has a method and a field with the same name, `route.handler(...)` calls the method, and `let f = route.handler` reads the field.

## Copy and compare

A function value is copied like a number, and holds no borrow. Two of them can't be compared with `==`. `print` shows `<fn>`.

## Borrows

Without a `from`, the result can point into every parameter, as in a [signature](ref-from.md). To say less, name the parameters: `fn(names: &[str], key: &str) -> &str from names`. A function fits a type if it borrows and stores no more than the type says. This only goes for the function itself: a list of functions or a `&mut (fn(...))` needs exactly the same type.
