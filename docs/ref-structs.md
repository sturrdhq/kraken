# Structs

A struct puts several values together under one name.

## Syntax

```kraken
struct User {
    name: str
    age: int
}

fn main() {
    let mut user = User(name: "Ada", age: 36)
    user.age += 1
    print(user.name, user.age)
    print(user)
}
//> Ada 37
//> User(name: "Ada", age: 37)
```

- Fields stand on lines of their own, or on one line with commas: `struct Point { x: int, y: int }`.
- `User(name: ..., age: ...)` makes a value. Every field needs one, unless it has a [default value](#default-values). With names, the order doesn't matter. Without names, the values stand in the order of the fields: `Point(1, 2)`.
- A field can only change if the variable is [`let mut`](ref-variables.md#let-mut), or through a `&mut User`.
- [Methods](ref-methods.md) stand after the fields.
- A struct can have [type parameters](ref-generics.md): `struct Pair[A, B] { a: A, b: B }`.

## Default values

`= value` after the type says what the field is if nobody gives it a value:

```kraken
struct Options {
    port: int = 8080
    host: str
    tags: [str] = []
}

fn main() {
    print(Options(host: "a.org"))
    print(Options(host: "b.org", tags: ["new"]))
}
//> Options(port: 8080, host: "a.org", tags: [])
//> Options(port: 8080, host: "b.org", tags: ["new"])
```

- A field with a default value can stand anywhere, also before one without.
- If all fields have one, `Options()` is enough.
- What it can be is the same as [for a parameter](ref-functions.md#default-values). Each struct gets a new value, so two of them never share a list. For a value that has to be calculated, write a function such as `Options.new()`.
- In [JSON](std-json.md#reading-is-strict), a field that is missing in the text gets its default value.
- A new public field with a default value breaks no program that makes the struct with names.
- A private field can still only be set in its own module, also if it has a default value. So other modules can't make such a struct, and need a function.
- The values of a [variant](ref-enums.md) and the fields of a [struct of C](ref-c-structs.md) can't have one.

## Compare and copy

`==` compares every field. A type can have [a rule of its own](ref-methods.md#equals). `.copy()` makes a second value with a copy of every field.

```kraken
struct Point { x: int, y: int }

fn main() {
    let a = Point(x: 1, y: 2)
    let mut b = a.copy()
    b.x = 5
    print(a == b, a, b)
}
//> false Point(x: 1, y: 2) Point(x: 5, y: 2)
```

A struct always [moves](ref-ownership.md) when it is given away without a `.copy()`, also if it only has numbers in it.

## Move a field out

`let name = user.name` moves one field out of a struct that you own. The other fields still work, but `user` as a whole doesn't, until the field has a new value.

```kraken
struct User { name: str, city: str }

fn main() {
    let mut user = User(name: "Ada", city: "London")
    let name = user.name
    print(name, user.city)
    user.name = "Grace"
    print(user)
}
//> Ada London
//> User(name: "Grace", city: "London")
```

This doesn't work through a pointer, or for a struct that [closes itself](ref-closing.md). Use [`replace`](ref-built-in-functions.md#replace) there.

## A struct in itself

A struct can contain itself with a `?`, in a list or in a map. The compiler stores the inner one on the heap, so nothing like `Box` is needed.

```kraken
struct Tree {
    value: int
    children: [Tree]
}

fn sum(tree: &Tree) -> int {
    let mut total = tree.value
    for child in &tree.children { total += sum(child) }
    return total
}

fn main() {
    let leaf = Tree(value: 2, children: [])
    print(sum(&Tree(value: 1, children: [leaf])))
}
//> 3
```

Freeing, copying and comparing such a value works for any depth. Directly in itself, a struct would have no end:

```kraken error
struct Node { next: Node }

fn main() {}
```

```text
error: recursive struct `Node` has infinite size
  = help: break the cycle with `Node?`, `[Node]`, or an `enum`
```

## Pointers in a struct

A field can be a pointer, such as `&str`. The struct can't be used longer than what it points at. See [Borrowing](ref-borrowing.md).

```kraken
struct Word { text: &str, line: int }

fn main() {
    let source = str("hello world")
    let word = Word(text: source[0..5], line: 1)
    print(word.text)
}
//> hello
```

## Private fields

In another [module](ref-modules.md#pub), only fields with `pub` can be used, and the struct can only be made there if all of its fields are `pub`.
