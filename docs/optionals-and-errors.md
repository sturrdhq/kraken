# Optionals and Error Handling

Kraken doesn't have global `null` and doesn't have hidden exceptions. Instead, missing values use `?` (`T?` and `none`), recoverable errors use `fails` and `fail`, and both unwrap cleanly with `else` (or `try` for errors).

---

## Optionals (`T?` and `none`)

Any type can be made optional with a trailing `?`:

- `int?` — either an `int` or `none`
- `User?` — either an owned `User` or `none`
- `&Node?` — either an immutable borrow `&Node` or `none`
- `&mut Node?` — either a mutable borrow `&mut Node` or `none`
- `&(Node?)` — a borrow pointing to an optional `Node` (parentheses disambiguate)

The compiler refuses to let you read fields or operate on a `T?` until you handle the `none` case with `else`:

```kraken
struct User {
    name: str
    age: int
}

fn find_user(id: int) -> User? {
    if id == 1 {
        return User(name: str("Ada"), age: 36)
    }
    return none
}

fn main() {
    let guest = find_user(99) else User(name: str("Guest"), age: 0)
    print(guest.name)

    let ada = find_user(1) else {
        print("not found")
        return
    }
    print(ada.name, ada.age)
}
//> Guest
//> Ada 36
```

An `else { ... }` block has to leave the current path (`return`, `fail`, `break`, or `continue`). After it, the unwrapped variable has the plain non-optional type (`User`, not `User?`).

### Copy vs owned optionals (`str?`, `.copy()`, `.take()`, and `replace`)

Every `T?` supports `.is_some() -> bool`, `.is_none() -> bool`, and `.take() -> T?` (which moves the inner value out and leaves `none` behind). All three work directly through pointers (`&T?` / `&mut (T?)`), with `.take()` requiring mutable access (`&mut` or `let mut`).

Optionals follow the same move/copy rules as their inner type:

- **Copy optionals (`int?`, `bool?`, `&str?`, `&T?`):** unwrapping with `else` copies the value and leaves the optional intact.
- **Owned optionals (`str?`, `User?`, `[int]?`):** unwrapping with `else` moves the inner value out unless you copy first (`.copy()`) or borrow it. Use `.take()` to move out of a mutable slot leaving `none`, or built-in `replace(&mut slot, new_val)` to swap in a replacement value in one step.
- **Short-circuiting and single evaluation:** in `expr else fallback`, `expr` is evaluated **once** (even when `expr` contains a function call or index expression on a copy optional), and `fallback` only runs when `expr` is `none`.

```kraken
fn grab(slot: &mut (str?)) -> str {
    if slot.is_none() { return str("empty") }
    return slot.take() else str("empty")
}

fn main() {
    let mut name: str? = str("Grace")
    let preview = name.copy() else str("none")   // keeps `name` intact
    let prev = replace(&mut name, str("Ada"))    // swaps in a new `str?` and returns the old one
    print(preview, "|", prev else str("none"), "|", name.is_some())
    print(grab(&mut name), "|", name.is_none())
}
//> Grace | Grace | true
//> Ada | true
```

### Zero-cost layout

Because a valid `&T`, `&mut T`, or boxed recursive `T*` can never be address `0`, Kraken stores `none` as `NULL` inside the same 8-byte pointer — zero extra tag overhead.

---

## Errors (`fails`, `fail`, `else`, `try`)

Functions that can fail say so right in their signature with `fails ErrorType`. On the happy path you just `return` a normal value — no wrapping everything in `Ok(...)`. On the error path you write `fail`:

```kraken
enum Shape {
    Circle(r: float)
    Rect(w: float, h: float)
}

fn area(s: &Shape) -> float fails &str {
    when s {
        Circle(r) {
            if r < 0.0 {
                fail "radius cannot be negative"
            }
            return 3.14159 * r * r
        }
        Rect(w, h) {
            if w < 0.0 || h < 0.0 {
                fail "dimensions cannot be negative"
            }
            return w * h
        }
    }
}

fn total_area(a: &Shape, b: &Shape) -> float fails &str {
    // `try` propagates the error upward to callers of `total_area`
    return (try area(a)) + (try area(b))
}

fn main() {
    let c = Shape.Circle(2.0)
    let r = Shape.Rect(3.0, 4.0)
    let bad = Shape.Circle(-1.0)

    // 1. Fallback value
    let safe = area(&bad) else 0.0
    print("fallback:", safe)

    // 2. Handle the error inline
    let sum = total_area(&c, &r) else err {
        print("failed:", err)
        return
    }
    print("sum:", sum)

    // 3. Catching a propagated error
    let _ = total_area(&c, &bad) else err {
        print("caught:", err)
        return
    }
}
//> fallback: 0
//> sum: 24.56636
//> caught: radius cannot be negative
```

Three ways to call a function that `fails`:

1. **Handle inline:** `let x = call() else err { ...; return }` (block must exit via `return`, `fail`, `break`, or `continue`).
2. **Fallback value:** `let x = call() else 0.0`.
3. **Propagate upward:** `let x = try call()` (inside a function whose own signature `fails` with a matching error type).

### Performance

`fails` is not exception unwinding. Under the hood it compiles to a compact stack tagged union `{ bool ok; union { T value; E error; }; }`, with the same zero-unwinding speed as Rust's `Result<T, E>`.

---

## Combining `T?` with `fails E`

A function can both fail *and* return an optional — for example, looking up a user in a store where the lookup might error or simply find nothing: `fn find_user(id: int) -> User? fails &str`.

When both are present, `fails` always unwraps **first** (`try` or `else err { ... }`), giving you `T?`, and then `else` unwraps `none`. The compiler rejects a bare `else fallback` directly on `T? fails E` so a real error can never be mistaken for `none`:

```kraken
fn parse_positive(n: int) -> int? fails &str {
    if n < 0 { fail "negative input" }
    if n == 0 { return none }
    return n
}

fn read_value(n: int) -> int fails &str {
    let maybe = try parse_positive(n)   // unwraps `fails &str` -> `int?`
    return maybe else 1                 // unwraps `int?` -> `int`
}

fn main() {
    print(read_value(5) else -1)
    print(read_value(0) else -1)
    let _ = read_value(-3) else err {
        print("err:", err)
        return
    }
}
//> 5
//> 1
//> err: negative input
```

Trying to skip straight to a bare fallback on `int? fails &str` is refused at compile time:

```kraken error
fn parse_positive(n: int) -> int? fails &str {
    if n < 0 { fail "negative input" }
    if n == 0 { return none }
    return n
}

fn main() {
    let x = parse_positive(0) else 1
    print(x)
}
```

```text
error: ambiguous `else` on `i64? fails &str`: handle the error first with `try` or `else err { ... }`
```
