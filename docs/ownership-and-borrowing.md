# Ownership and Borrowing

Kraken frees memory by itself, without a garbage collector. This works with two ideas:

1. Every value has one **owner**. When the owner goes away, the value is freed.
2. Others can **borrow** a value to use it, without becoming its owner.

The compiler checks both. So a program never reads memory that is already freed, and never frees it twice.

## One owner

Giving a value to a function makes the function its new owner. The value **moves**. After that, the old variable can't be used:

```kraken error
struct User { name: str, age: int }

fn save(user: User) { print("saved", user.name) }

fn main() {
    let ada = User(name: "Ada", age: 36)
    save(ada)
    print(ada.age)
}
```

```text
error: `ada` was already moved
 --> main.kr:8:11
  |
7 |     save(ada)
  |          --- moved here
8 |     print(ada.age)
  |           ^^^ used here after move
  = note: each `User` has one owner at a time, and since then that isn't `ada` any more
  = help: write `&ada` there if it only has to be read, or give a copy away:
              save(ada.copy())
```

`save` was the owner, so `ada` was freed at its end. Line 8 would read memory that isn't there any more.

There are two ways out. Most often, `save` should only borrow the user, as in the next part. If it really needs one of its own, give it a copy with `save(ada.copy())`.

Small values, such as numbers, `bool`, `char` and `&str`, are copied by themselves. They never move. Values that own memory, such as texts, lists and maps, are only copied where you write `.copy()`.

Text in quotes needs no `.copy()`: `User(name: "Ada", age: 36)` just works. Text from a variable does: `User(name: word.copy(), age: 36)`. See [Text](ref-text.md#where-a-str-is-needed).

All details: [Ownership](ref-ownership.md)

## Look, change or take

The type of a parameter says what a function does with a value:

| Parameter | Call | What happens |
| :--- | :--- | :--- |
| `user: &User` | `show(&ada)` | The function looks at it |
| `user: &mut User` | `birthday(&mut ada)` | The function can change it |
| `user: User` | `save(ada)` | The function keeps it, and you can't use it any more |
| `user: User` | `save(ada.copy())` | The function keeps a copy, and you keep yours |
| `user: Shared[User]` | `greet(ada.share())` | Both use the same one. [This needs a `Shared`](#share-a-struct) |

```kraken
struct User { name: str, age: int }

fn show(user: &User) { print(user.name, user.age) }
fn birthday(user: &mut User) { user.age += 1 }
fn save(user: User) { print("saved", user.name) }

fn main() {
    let mut ada = User(name: "Ada", age: 36)
    show(&ada)
    birthday(&mut ada)
    show(&ada)
    save(ada)
}
//> Ada 36
//> Ada 37
//> saved Ada
```

When in doubt, start with `&`. Neither `&` nor `&mut` copies anything.

A pointer to a number can be [used like the number](ref-borrowing.md#a-pointer-to-a-number): with `n: &int`, `n + 1` works. To change a number behind a `&mut`, write a `*`:

```kraken
fn add_one(n: &mut int) { *n += 1 }

fn main() {
    let mut count = 1
    add_one(&mut count)
    print(count)
}
//> 2
```

## Share a struct

`share()` gives somebody else the same thing, without a copy. Only things that are made for it have it, such as a [`Mutex`](std-sync.md#mutex-1), a connection or the end of a channel. A struct of your own doesn't, so put it into a [`Shared`](std-sync.md#shared-1) first:

```kraken
import "std/sync"
import { Shared, shared } from "std/sync"

struct User { name: str, age: int }

fn greet(user: Shared[User]) { print("hello", user.get().name) }

fn main() {
    let ada = shared(User(name: "Ada", age: 36))
    let other = ada.share()
    sync.spawn(|| greet(other)).wait()
    print(ada.get().age)
}
//> hello Ada
//> 36
```

`get()` lets you look at the user, and nobody can change it. If tasks have to change it, use a [`Mutex`](concurrency.md#change-the-same-value). If each one needs its own, use `.copy()`.

## Many readers, or one writer

At any moment, a value can have many `&` borrows, or a single `&mut`. Never both.

Why? `first` points into the list. `push` may have to move the whole list to a larger place in memory, and then `first` would point to nothing:

```kraken error
fn main() {
    let mut names: [str] = ["Ada"]
    let first = &names[0]
    names.push("Grace")
    print(first)
}
```

```text
error: cannot push into `names` while it is borrowed
 --> main.kr:4:5
  |
3 |     let first = &names[0]
  |                 --------- borrow starts here
4 |     names.push("Grace")
  |     ^^^^^^^^^^^^^^^^^^^ modified here
5 |     print(first)
  |           ----- borrow is still used here
  = help: finish using `first` before calling `names.push`
```

A borrow ends when it is used for the last time, and not at the end of the block. So it is enough to swap two lines:

```kraken
fn main() {
    let mut names: [str] = ["Ada"]
    let first = &names[0]
    print(first)
    names.push("Grace")
    print(names.len())
}
//> Ada
//> 2
```

Two fields of a struct count as two values. You can change one while something borrows the other.

All details: [Borrowing](ref-borrowing.md)

## Get a value out of a list

A list owns its items. You can't take one out and leave a hole:

```kraken error
fn main() {
    let names: [str] = ["Ada", "Grace"]
    let first = names[0]
    print(first)
}
```

```text
error: cannot move `str` out of a container
 --> main.kr:3:17
  |
3 |     let first = names[0]
  |                 ^^^^^^^^
  = help: borrow it with `&`, copy it with `.copy()`, or use `.pop()`, `.remove(...)`, or `replace(...)`
```

Say what you want instead:

| Want to | Write |
| :--- | :--- |
| Look at it | `&names[0]` |
| Have a copy | `names[0].copy()` |
| Take it out of the list | `names.remove(0)`, or `names.pop()` for the last one |
| Put something else there | `replace(&mut names[0], "Alan")`, which gives the old one |

## A borrow can't live longer than its owner

`text` is freed when `make` ends, so nothing may point to it after that:

```kraken error
fn make() -> &str {
    let text = str("hello")
    return &text
}

fn main() { print(make()) }
```

```text
error: cannot return a borrow of local variable `text`
 --> main.kr:3:12
  |
2 |     let text = str("hello")
  |         ---- dropped when `make` returns
3 |     return &text
  |            ^^^^^ returns a borrow of `text`
  = help: give back the `str` itself, and not a pointer to it:
              fn make() -> str {
                  let text = str("hello")
                  return text
```

Return the value itself: `-> str` and `return text`. It moves to the caller, and nothing is copied.

## Clean up more than memory

Files and sockets have to be closed. That happens in the same way: when the owner goes away. See [Automatic closing](methods-iterators-and-closing.md#clean-up-at-the-end).

## Next

[Where Borrows Come From](from-clauses.md): functions that return a borrow.
