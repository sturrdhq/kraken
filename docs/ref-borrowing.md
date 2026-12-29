# Borrowing

A borrow is a pointer to a value that somebody else owns. `&T` can read it, and `&mut T` can change it.

## Syntax

```kraken
struct User { name: str, age: int }

fn show(user: &User) { print(user.name, user.age) }
fn birthday(user: &mut User) { user.age += 1 }

fn main() {
    let mut user = User(name: "Ada", age: 36)
    birthday(&mut user)
    show(&user)
}
//> Ada 37
```

`.` goes through a pointer by itself. For the whole value behind it, write `*p`:

```kraken body
let mut n = 1
let p = &mut n
*p += 1
print(n)
//> 2
```

### A pointer to a number

Where a number is needed, a pointer to one is enough. Kraken reads the number:

```kraken
fn next(n: &int) -> int { return n + 1 }

fn main() {
    let ages = ["Ada": 36]
    let age = ages.get("Ada") else 0
    print(next(&age), age * 2)
}
//> 37 72
```

- It works for all numbers, `bool` and `char`: when you calculate or compare, as an index, in an `if`, as an argument, for a field, and as a result.
- `*n + 1` means the same, and costs the same.
- To change the number, write the `*`: `*n += 1`. So everybody sees that something outside changes.
- An `&` that you write yourself is one too many: `next(age)` fits an `int`, and `next(&age)` a `&int`.
- Without a type, a variable keeps the pointer: `let a = n`. For a number of its own, write `let a: int = n`. It's the same with [`if let`](ref-if.md#if-let): `if let best: int = xs.get(0) { ... }`.
- The type of the number has to fit. For another one, write `n as float`.
- A `&int?` that can be `none` isn't read by itself. Give it another value with `else`, or write [`.copy()`](ref-optionals.md) for an `int?`.
- Everything else, such as a text, a list or a struct, needs a written `.copy()`, because that costs time and memory.

## &T

A pointer to read. There can be many at the same time. It is copied like a number. A `&str` and a [`&[T]`](ref-list-parts.md) also know their length.

A function that only looks at something should take a `&T`.

## &mut T

A pointer to change. The variable has to be [`let mut`](ref-variables.md#let-mut). While it is in use, nothing else can read or change the value.

## The rules

**Many readers or one writer.** A value can have any number of `&`, or one `&mut`, but never both at once.

```kraken error
fn main() {
    let mut xs = [1, 2, 3]
    let first = &xs[0]
    xs.push(4)
    print(first)
}
```

```text
error: cannot push into `xs` while it is borrowed
  = help: finish using `first` before calling `xs.push`, or copy the element with `let first = xs[0]`
```

`push` could move the list to another place in memory, and then `first` would point at nothing.

**A borrow ends at its last use,** not at the end of the block. So this is fine:

```kraken body
let mut xs = [1, 2, 3]
let first = &xs[0]
print(first)            // the last use of `first`
xs.push(4)
print(xs)
//> 1
//> [1, 2, 3, 4]
```

**A borrow can't live longer than its value:**

```kraken error
fn main() {
    let mut longest = ""
    {
        let name = str("Ada")
        longest = &name
    }
    print(longest)
}
```

```text
error: cannot assign a shorter-lived borrow into `longest`
  = help: store owned data in `longest` instead of borrows
```

**Fields count one by one.** Two fields of the same struct can be borrowed at the same time, also with `&mut`. Items of a list can't, because the compiler doesn't know if two positions are the same.

```kraken
struct Game { score: int, log: [str] }

fn main() {
    let mut game = Game(score: 0, log: ["start"])
    let score = &mut game.score
    for line in &game.log { *score += line.len() as int }
    print(game.score)
}
//> 5
```

**A value can't point into itself.** Moving or freeing it would leave the pointer behind:

```kraken error
struct Page { lines: [str], first: &str }

fn main() {
    let mut page = Page(lines: ["one"], first: "")
    page.first = &page.lines[0]
    print(page.first)
}
```

```text
error: cannot store a borrow of `page` into `page` itself
```

Keep the position instead, such as `first: usize`. The same goes for a function that gets a `&mut Page`: it can't store a pointer to one part of the page in another part.

## Structs with several pointers

A struct can hold several pointers, also with `&mut`. A function can take it, change what is behind it, lend it to others and give it back:

```kraken
struct Out { lines: &mut [str], count: &mut int }

fn add(out: &mut Out, line: &str) {
    out.lines.push(line.copy())
    *out.count += 1
}

fn header(out: Out) -> Out {
    let mut out = out
    add(&mut out, "name")
    add(&mut out, "----")
    return out
}

fn main() {
    let mut lines: [str] = []
    let mut count = 0
    let mut out = header(Out(lines: &mut lines, count: &mut count))
    add(&mut out, "Ada")
    print(lines, count)
}
//> ["name", "----", "Ada"] 3
```

The compiler counts each pointer on its own. In a call with `&mut out`, take a field out before: `let title = out.title`, then `add(&mut out, title)`.

## Solve a borrow error

| Situation | Try |
| :--- | :--- |
| A list has to change while a pointer into it is in use | Use the pointer first, then change the list |
| The pointer is still needed afterwards | Keep the position, or a copy: `let first = xs[0].copy()` |
| Changing a list in its own loop | Collect the changes in a second list, and add them after the loop |
| Two items of a list at once | [`swap`](ref-lists.md#swap), or take one out with [`remove`](ref-lists.md#remove) |
| Returning a pointer to a local value | Return the value itself |
| Values that point at each other | [`Pool`](std-collections.md#pool), where each has a number |

## Borrows in structs, lists and results

A struct, list or optional that holds a pointer follows the same rules as the pointer. It can't live longer than the value, and the value stays borrowed while it is in use.

When a function returns a pointer, the compiler has to know what it points into. That is what [`from`](ref-from.md) is for. There are no names for lifetimes.

## Pointers to pointers and optionals

`&User?` is a pointer or `none`, and `&(User?)` is a pointer to an optional. See [Optionals](ref-optionals.md#pointers-and-optionals).

## Is it always safe?

Yes. A program that compiles can't use a value after it is freed, free it twice, or change it from two [tasks](concurrency.md) at once. The only exception is code in [C](ref-c.md), which the compiler can't check.
