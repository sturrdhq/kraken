# Optionals

`T?` is either a `T` or `none`. There is no null: a type without a `?` always has a value.

## Syntax

```kraken
fn find(names: &[&str], wanted: &str) -> usize? {
    for i in 0..names.len() {
        if names[i] == wanted { return i }
    }
    return none
}

fn main() {
    let names = ["Ada", "Grace"]
    let at = find(&names, "Grace") else {
        print("not there")
        return
    }
    print(at, find(&names, "Bob"))
}
//> 1 none
```

A value of the type `T` becomes a `T?` by itself, as in `return i`. The compiler doesn't let you use a `T?` as if it were a `T`:

```kraken error
fn main() {
    let port = "8080".parse_int()
    print(port + 1)
}
```

```text
error: cannot apply `+` to `int?` and `int`
```

## else

`else` gets the value out.

| Form | For `none` |
| :--- | :--- |
| `maybe else 80` | Gives another value |
| `maybe else { return }` | Leaves with `return`, `fail`, `break`, `continue` or [`os.exit`](std-os.md#exit) |
| `maybe else { print("not there"); 80 }` | Runs the block, and its last line is the value |

```kraken body
let port = "x".parse_int() else 80
for text in ["1", "x", "3"] {
    let n = text.parse_int() else { continue }
    print(n + port)
}
//> 81
//> 83
```

## if let

[`if let`](ref-if.md#if-let) runs a block only if there is a value.

```kraken body
if let n = "42".parse_int() {
    print(n + 1)
} else {
    print("not a number")
}
//> 43
```

## Pointers and optionals

| Type | What it is |
| :--- | :--- |
| `&User?` | A pointer to a `User`, or `none`. [`xs.get(i)`](ref-lists.md#get) gives one |
| `&mut User?` | The same, to change the `User` |
| `&(User?)` | A pointer to a place where a `User` can be |

Reading an optional field gives a pointer and leaves the value where it is. To get the value itself, use [`take`](#take).

```kraken
struct Node {
    value: int
    next: Node?
}

fn main() {
    let mut list = Node(value: 1, next: Node(value: 2, next: none))
    let second = list.next else { return }
    print(second.value)

    let changed = &mut list.next else { return }
    changed.value = 5

    let owned = list.next.take() else { return }
    print(owned.value, list.next.is_none())
}
//> 2
//> 5 true
```

`else` also works on a `&(T?)` that a function gets. To change the value behind a `&mut (T?)`, write `&mut *place`:

```kraken
struct User { name: str }

fn length(place: &(User?)) -> usize {
    let user = place else { return 0 }
    return user.name.len()
}

fn shout(place: &mut (User?)) {
    let user = &mut *place else { return }
    user.name.push('!')
}

fn main() {
    let mut guest: User? = User(name: "Ada")
    shout(&mut guest)
    print(length(&guest))
}
//> 4
```

## Methods

### is_some

```api
fn is_some(&self) -> bool
```

Whether there is a value.

### is_none

```api
fn is_none(&self) -> bool
```

Whether it is `none`. `maybe == none` asks the same.

### take

```api
fn take(&mut self) -> T?
```

Moves the value out and leaves `none` behind.

### copy

```api
fn copy(&self) -> T?
```

A copy of the value, or `none`. For a `&User?` it gives a `User?`, so `xs.get(i).copy()` is an item of its own.

## An optional and an error

A function can have both: `fn load(id: int) -> User? fails str`. The [error](ref-errors.md) comes first:

```kraken
fn load(id: int) -> int? fails str {
    if id < 0 { fail "a negative id" }
    return id == 0 ? none : id * 10
}

fn main() {
    let found = load(2) else err { print(err); return }
    print(found else 0)
}
//> 20
```

`load(2) else 0` is an error, because it would hide a real error behind a value for `none`. So is `if let x = load(2)`: [handle the error first](ref-if.md#if-let-with-a-call-that-can-fail).

## Size

An optional pointer needs no extra memory. For other types, the optional has a small mark that says if there is a value.
