# Ownership

Every value has one owner. When the owner goes away, the value is freed at once. So there is no garbage collector, and nothing to free by hand.

## Who the owner is

The variable, field or list that holds the value. A variable goes away at the end of its block.

```kraken body
let names: [str] = ["Ada"]   // `names` owns the list, and the list owns the text
{
    let city = str("London")
    print(city)
}                            // "London" is freed here
print(names)                 // the list and "Ada" are freed at the end
//> London
//> ["Ada"]
```

## Moves

Giving a value away moves it. After that, the old name can't be used.

```kraken error
fn save(name: str) { print("saved", name) }

fn main() {
    let name = str("Ada")
    save(name)
    print(name)
}
```

```text
error: `name` was already moved
  = note: each `str` has one owner at a time, and since then that isn't `name` any more
  = help: write `&name` there if it only has to be read, or give a copy away:
              save(name.copy())
```

These move a value: `let b = a`, passing it to a function that takes a `T`, putting it in a field or a list, and `return`. There are three ways out:

| Want | Write |
| :--- | :--- |
| Let the function only look at it | `show(&name)`, with a parameter `&str`. See [Borrowing](ref-borrowing.md) |
| Have a second value | `save(name.copy())` |
| Use the name again | `name = "Grace"` gives it a new value |

## What copies by itself

Small values are copied and never move:

- integers, floats, `bool`, `char`
- pointers to read: `&T` and `&str`
- function values
- optionals and fixed arrays of these

Everything else moves: `str`, lists, maps, structs, enums and `&mut T`. A struct moves even if it only holds numbers.

## .copy()

`x.copy()` makes a second value that shares nothing with the first one.

| `x` | `x.copy()` |
| :--- | :--- |
| `str`, `[T]`, `[K: V]`, a struct or enum | The same type, with everything in it copied |
| `&User`, `&str` | A `User`, a `str`: a copy of what is behind the pointer |
| `&User?`, as from [`get`](ref-lists.md#get) | A `User?` |
| `[&str]`, or a struct with a `&str` | The same type. The pointers in it still lead to the same text |

A `&mut T` can't be copied. For a copy of what is behind it, write `(*p).copy()`. A type that [closes itself](ref-closing.md) can't be copied at all. A value that owns memory is never copied without a `.copy()` in the code, so every cost can be seen. Only text in quotes needs none: `save("Ada")` makes [a `str` by itself](ref-text.md#where-a-str-is-needed).

A copy is a second value: a change to one can't be seen in the other. [`share()`](std-sync.md#share) gives another handle for the same value instead, and only things that are made to be shared have it, [not a struct of your own](ownership-and-borrowing.md#share-a-struct).

## Take a value out of something

A value can't simply be moved out of a list, a map or a pointer, because a hole would be left behind. Use one of these:

| From | How |
| :--- | :--- |
| A list | [`pop`](ref-lists.md#pop), [`remove`](ref-lists.md#remove) |
| A map | [`remove`](ref-maps.md#remove) |
| An optional field | [`take`](ref-optionals.md#take), which leaves `none` |
| Any place | [`replace`](ref-built-in-functions.md#replace), which puts a new value there |
| A struct you own | [`let name = user.name`](ref-structs.md#move-a-field-out) |

## Moves in branches and loops

After a move in one branch, the value can't be used after the `if` either. In a loop, a variable from outside can only move if it gets a new value before the next round:

```kraken error
fn save(name: str) { print("saved", name) }

fn main() {
    let name = str("Ada")
    for _ in 0..2 { save(name) }
}
```

```text
error: `name` may have already been moved
  = note: each `str` has one owner at a time, and since then that isn't `name` any more
  = help: write `&name` there if it only has to be read, or give a copy away:
              for _ in 0..2 { save(name.copy()) }
```

```kraken
struct Node { value: int, next: Node? }

fn main() {
    let mut list: Node? = none
    for i in 0..3 { list = Node(value: i, next: list) }
    let first = list else { return }
    print(first.value)
}
//> 2
```

## Values without a name

A new value that no variable holds lives until the end of its statement: `os.args().len()` is fine. A pointer into it can't be kept:

```kraken error
fn names() -> [str] { return ["Ada"] }

fn main() {
    let first = names().get(0) else { return }
    print(first)
}
```

```text
error: this value is gone after this statement, but `first` still needs it
  = help: keep the value in a variable first:
          let list = names()
          let first = list.get(0) else { .. }
```

Write `let all = names()` first, or take a copy with `names().get(0).copy()`.
