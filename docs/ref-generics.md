# Generics

A function, struct or enum can work with any type. The open types stand in square brackets after the name.

## Syntax

```kraken
struct Pair[A, B] {
    first: A
    second: B
}

fn count[T](xs: &[T], wanted: &T) -> int {
    let mut n = 0
    for x in xs {
        if x == wanted { n += 1 }
    }
    return n
}

fn main() {
    let pair = Pair(first: 1, second: "one")
    print(pair, count(&[1, 2, 1], &1))
}
//> Pair(first: 1, second: "one") 2
```

## Which type it is

The compiler sees it from the arguments, or from the type that the result is expected to have. If that isn't enough, write it in brackets:

```kraken
struct Stack[T] {
    items: [T]

    fn new() -> Stack[T] { return Stack(items: []) }
    fn push(&mut self from item, item: T) { self.items.push(item) }
    fn len(&self) -> usize { return self.items.len() }
}

fn main() {
    let mut a = Stack[int].new()
    let mut b: Stack[str] = Stack.new()
    a.push(1)
    b.push("x")
    print(a.len() + b.len())
}
//> 2
```

| Where | Form |
| :--- | :--- |
| Function | `make[int]()` |
| Function of a type | `Stack[int].new()` |
| Method with its own types | `value.with[str](x)` |
| Variant | `Tree[int].Empty` |

A function can also say which type it is if nothing else decides it:

```kraken
fn empty[T = int]() -> [T] { return [] }

fn main() {
    let names: [str] = empty()
    let mut numbers = empty()
    numbers.push(1)
    print(names.len(), numbers)
}
//> 0 [1]
```

Such a default has to be a type that is always the same, so `[A, B = A]` is an error. A struct or an enum can't have one.

## What a T can do

There are two ways to write it:

| | The code can use | A wrong type is an error |
| :--- | :--- | :--- |
| `fn larger[T]` | Everything, such as `<`, `+`, `.len()` or `T.max` | In the code, with a note about the call |
| `fn total[T: Shape]` | The functions of the [trait](ref-traits.md#in-generic-code) | At the call |

Without a limit, every type that is used has to support what the code does. If one doesn't, the error shows the line, the type and the call:

```kraken error
fn larger[T](a: T, b: T) -> T { return a > b ? a : b }

struct Point { x: int }

fn main() {
    print(larger(1, 2))
    print(larger(Point(x: 1), Point(x: 2)))
}
```

```text
error: cannot compare `Point` and `Point` with `>`
```

The generic code is also checked by itself, even if nothing uses it.

There is no trait for `<` or `+`, so a function that needs them has no limit. `==` works with and without one. If `T` is the key of a map, the limit is [`Hashable`](ref-traits.md#hashable).

## Pointers in generic code

- A loop over a `&[T]` gives a `&T`, also when `T` is `int`. Write `*x` for the value, because a `T` isn't always a number.
- `a == b` compares the values of two `&T`, whatever `T` is.
- `T` can be a pointer, such as `&str`. So a function that stores or returns a `T` needs a [`from`](ref-from.md), as `push` does above. For types without pointers it has no effect.
- `x.copy()` gives a `T`.

## Speed

The compiler makes a version for each type that is used, so generic code is as fast as code written for one type. A function that would need more and more versions of itself forever is an error. Types can be 48 levels inside each other, such as the four in `[[[[int]]]]`.
