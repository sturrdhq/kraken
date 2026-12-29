# Built-in Functions

These functions are always there, without an import. If you write or import an `assert`, a `replace` or a `same_place` of your own, that one is used.

## print

```api
fn print(values...)
```

Writes all values on one line, with a space between them. It works for every type.

```kraken
struct User { name: str, age: int }

fn main() {
    let user = User(name: "Ada", age: 36)
    let port: int? = none
    print("a", 1, 2.5, 'c', true)
    print(user, [1, 2], ["x"], port)
    print()
    print(1.0, 1e20)
}
//> a 1 2.5 c true
//> User(name: "Ada", age: 36) [1, 2] ["x"] none
//>
//> 1 1e+20
```

- Text inside another value has quotes, so `["a, b"]` and `["a", "b"]` look different.
- A pointer shows what it points at.
- The entries of a map come in a random order.
- A `Set` looks like `{1, 2}`, a `Deque` like `[1, 2]`, and a `BTreeMap` like a map. A `Shared` shows its value. A `Mutex` only shows `Mutex(..)`, because it would have to wait for its lock.
- A type can say itself how it is shown, with [`impl Debug`](ref-traits.md#debug). [`f"{x}"`](ref-formatted-text.md) and `x.string()` give the same text.
- One `print` is one piece, also with line breaks in it, and also if many [tasks](concurrency.md) print at the same time. Which of them comes first can be different in each run.
- If the output can't be written, such as on a full disk, `print` [panics](ref-panics.md) with the reason: `can't write the output: No space left on device`.
- If nobody reads the output any more, as in `./app | head -1`, the program ends without a message.
- For thousands of lines, [`os.output`](std-os.md#print-a-lot) is much faster.
- To write to the error output, use [`os.eprint`](std-os.md#eprint).

## str

```api
fn str(text: &str) -> str
```

Makes a `str` with a copy of the text, as `text.copy()` does. [Where a `str` is needed](ref-text.md#where-a-str-is-needed), text in quotes becomes one by itself.

## assert

```api
fn assert(condition: bool)
fn assert(condition: bool, message: &str)
```

A [panic](ref-panics.md) if the condition is false. Without a message, it shows the condition, as in `assertion failed: xs.len() == 2`. The message is only made if it is needed. [Tests](ref-tests.md) use it, but it works everywhere and in every build.

```kraken body
let xs = [1, 2]
assert(xs.len() == 2)
assert(xs[0] == 1, f"expected 1, got {xs[0]}")
```

## replace

```api
fn replace[T](place: &mut T, value: T) -> T
```

Puts a new value in a place and gives back the old one. This moves a value out of a field, a list or a pointer, where nothing can be left empty.

```kraken
enum State { Idle, Busy(job: str) }

struct Worker {
    state: State

    fn stop(&mut self) -> State { return replace(&mut self.state, State.Idle) }
}

fn main() {
    let mut worker = Worker(state: State.Busy("copy"))
    let old = worker.stop()
    print(old, worker.state)
}
//> Busy("copy") Idle
```

For an optional, [`take`](ref-optionals.md#take) is shorter.

## same_place

```api
fn same_place[T](a: &T, b: &T) -> bool
```

Whether two pointers lead to the same place in memory. `==` compares the values instead, so two values in two places can be equal:

```kraken
struct User { name: str }

fn main() {
    let ada = User(name: "Ada")
    let other = User(name: "Ada")
    print(&ada == &other, same_place(&ada, &other), same_place(&ada, &ada))
}
//> true false true
```

It needs pointers, because a copy of a value has a place of its own. For parts of a list or a text, both have to be equally long too: `same_place(xs[..2], &xs)` is false for a list of three. Two different empty lists or texts can count as the same place.

## read_file

```api
fn read_file(path: &str) -> str fails str
```

The text in a file. It does the same as [`fs.read_file`](std-fs.md#read_file).

## char.from and str.from_utf8

[`char.from`](ref-bool-and-char.md#charfrom) makes a character from a number, and [`str.from_utf8`](ref-text.md#strfrom_utf8) makes text from bytes. It copies them, or takes over a list that you own. [`data.text()`](ref-bytes.md#text-1) looks at them without a copy.

## Your own function with the same name

A function `assert`, `replace` or `same_place` that you declare or import is used instead of the built-in one.
