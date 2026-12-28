# Variables and Constants

A name for a value: `let` for one that stays the same, `let mut` for one that changes, and `const` for one that the compiler already knows.

## let

`let name = value` makes a variable. It can't get another value later.

```kraken body
let name = "Ada"
let age: int = 36
print(name, age)
//> Ada 36
```

- The type can be left out, because the compiler sees it from the value. Write it after a `:` to choose another one: `let small: u8 = 5`.
- Every variable needs a value from the start.
- A second `let` with the same name makes a new variable that hides the first one.
- The compiler warns about a variable that is never used. Start its name with `_` if that is on purpose.

## let mut

`let mut` makes a variable that can change. Without it, the variable can't get a new value, none of its fields can change, and no `&mut` can point to it.

```kraken body
let mut count = 0
count += 1
let mut names = ["Ada"]
names.push("Grace")
print(count, names)
//> 1 ["Ada", "Grace"]
```

```kraken error
fn main() {
    let count = 0
    count += 1
}
```

```text
error: cannot change `count`, because it was made without `mut`
  = help: write `let mut`:
              let mut count = 0
```

## Where a variable exists

From its `let` to the end of the block around it. At that point its value is [freed](ref-ownership.md), unless it has moved somewhere else.

```kraken error
fn main() {
    if true {
        let inside = 1
    }
    print(inside)
}
```

```text
error: cannot find variable `inside`
```

To have a variable only for an `if`, use [`if let`](ref-if.md#if-let-with-a-condition).

## const

A constant is a value that the compiler works out while it builds the program. Constants stand at the top level.

```kraken
const KB = 1024
const LIMIT = 4 * KB
const NAME: &str = "kraken"
const PRIMES: [u32; 4] = [2, 3, 5, 7]

fn main() {
    let buffer = [0u8; KB]
    print(LIMIT, NAME, PRIMES[3], buffer.len())
}
//> 4096 kraken 7 1024
```

- **Types:** numbers, `bool`, `char`, `&str`, and fixed arrays of these.
- **What the value can use:** other constants in any order, every operator, `? :`, `as`, `u8.max` and the like, and an index into a constant array. No functions.
- **It has to fit.** If the result of `+`, `-`, `*`, `/`, `%` or a shift doesn't fit in the type, that is an error in every build.
- **A pointer to it lives forever,** so a function can return `&PRIMES` or a constant text without [`from`](ref-from.md).
- **`pub const`** lets [other modules](ref-modules.md) use it.
- A constant can be the length of a [fixed array](ref-arrays.md): `[0; SIZE * 2]`.
- It can be an arm of a [`when`](ref-when.md#constants).
- A constant of a C library gets its value [from the header](ref-c.md#constants).

```kraken error
const SMALL: u8 = 200 + 100

fn main() {
    print(SMALL)
}
```

```text
error: integer overflow in a constant: `200 + 100` does not fit in `u8`
```
