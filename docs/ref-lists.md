# Lists

`[T]` is a list of values of the same type. It grows as needed.

## Make a list

```kraken body
let mut names = ["Ada", "Grace"]
let mut empty: [int] = []
empty.push(1)
names.push("Alan")
print(names, empty, names.len())
//> ["Ada", "Grace", "Alan"] [1] 3
```

A variable with an empty `[]` needs a type. In a field or as an argument, the type is already known.

A list owns its items: they are freed together with it. The items are next to each other in memory.

## Read and change an item

`xs[i]` is the item at position `i`. The first one is 0. A position outside the list is a [panic](ref-panics.md). [`get`](#get) gives `none` instead.

```kraken body
let mut xs = [10, 20, 30]
xs[0] = 11
xs[1] += 1
print(xs[0], xs[1], xs.get(9))
//> 11 21 none
```

An item that owns memory, such as a `str`, can't be [moved](ref-ownership.md) out of a list with `xs[i]`. Use `&xs[i]` to look at it, `xs[i].copy()` for a copy, or [`remove`](#remove), [`pop`](#pop) or [`replace`](ref-built-in-functions.md#replace) to take it out.

```kraken error
fn main() {
    let names = [str("Ada")]
    let first = names[0]
    print(first)
}
```

```text
error: cannot move `str` out of a container
  = help: borrow it with `&`, copy it with `.copy()`, or use `.pop()`, `.remove(...)`, or `replace(...)`
```

## Go over a list

```kraken body
let mut xs = [1, 2, 3]
for x in &mut xs { *x *= 10 }
for x in &xs { print(x) }
for i in 0..xs.len() { print(i, xs[i]) }
//> 10
//> 20
//> 30
//> 0 10
//> 1 20
//> 2 30
```

The list can't grow or shrink during its own loop. See [Loops](ref-loops.md#collections).

## Read

### len

```api
fn len(&self) -> usize
```

How many items there are.

### is_empty

```api
fn is_empty(&self) -> bool
```

Whether there are no items.

### get

```api
fn get(&self, index: int) -> &T?
```

A pointer to the item at a position, or `none` if there is no such item.

### slice

```api
fn slice(&self, start: int, end: int) -> &[T]?
```

The same as [`xs[start..end]`](ref-list-parts.md), but `none` instead of a panic if a position is wrong.

### contains

```api
fn contains(&self, item: &T) -> bool
```

Whether an equal item is in the list. It takes a `T` or a `&T`, and a `[str]` can be searched with a `&str`.

### index_of

```api
fn index_of(&self, item: &T) -> usize?
```

The position of the first equal item, or `none`.

```kraken body
let names = [str("Ada"), str("Grace"), str("Alan")]
print(names.contains("Grace"), names.index_of("Alan"), names.get(5), names.slice(0, 2))
//> true 2 none ["Ada", "Grace"]
```

### join

```api
fn join(&self, separator: &str) -> str
```

All items in one text, with `separator` between them. Only for `[str]` and `[&str]`.

```kraken body
print(["a", "b", "c"].join(", "))
//> a, b, c
```

### copy

```api
fn copy(&self) -> [T]
```

A second list with a copy of every item.

## Add

### push

```api
fn push(&mut self, item: T)
```

Adds an item at the end.

### insert

```api
fn insert(&mut self, index: int, item: T)
```

Puts an item at a position and moves the ones after it up. `index` can be `xs.len()`. A larger one is a panic.

### append

```api
fn append(&mut self, list: [T])
```

Moves all items of another list to the end of this one.

### extend

```api
fn extend(&mut self, items: &[T])
```

Adds a copy of each item. It also takes a [part of a list](ref-list-parts.md). To add a list to itself, write `xs.extend(&xs.copy())`.

### reserve

```api
fn reserve(&mut self, more: usize)
```

Gets memory for `more` items at once. This is only for speed, when you know how many will be added.

```kraken body
let mut xs = [1, 2]
xs.insert(0, 0)
xs.append([3, 4])
xs.extend(&xs[0..2].copy())
print(xs)
//> [0, 1, 2, 3, 4, 0, 1]
```

## Take out

### pop

```api
fn pop(&mut self) -> T?
```

Takes out the last item. `none` if the list is empty.

### remove

```api
fn remove(&mut self, index: int) -> T?
```

Takes out the item at a position and moves the ones after it down. `none` if there is no such item.

### truncate

```api
fn truncate(&mut self, len: int)
```

Keeps the first `len` items and frees the others.

### clear

```api
fn clear(&mut self)
```

Removes all items. The memory stays for new ones.

```kraken body
let mut xs = [1, 2, 3, 4, 5]
let last = xs.pop() else 0
let first = xs.remove(0) else 0
xs.truncate(2)
print(last, first, xs)
//> 5 1 [2, 3]
```

## Order

### reverse

```api
fn reverse(&mut self)
```

Turns the order around.

### swap

```api
fn swap(&mut self, a: int, b: int)
```

Swaps two items. A position outside the list is a panic.

```kraken body
let mut xs = [1, 2, 3]
xs.reverse()
xs.swap(0, 1)
print(xs)
//> [2, 3, 1]
```

`std/collections` can sort and search a list: [`sort`](std-collections.md#sort), [`sort_by`](std-collections.md#sort_by) and [`binary_search`](std-collections.md#binary_search).

```kraken
import { sort, sort_by } from "std/collections"

struct User { name: str, age: int }

fn is_younger(a: &User, b: &User) -> bool { return a.age < b.age }

fn main() {
    let mut xs = [3, 1, 2]
    sort(&mut xs)
    print(xs)
    let mut users = [User(name: str("Ada"), age: 36), User(name: str("Bo"), age: 9)]
    sort_by(&mut users, is_younger)
    print(users[0].name)
}
//> [1, 2, 3]
//> Bo
```

## See also

- [Parts of Lists](ref-list-parts.md) for `xs[1..3]` and functions that take a `&[T]`
- [Fixed Arrays](ref-arrays.md) for a length that never changes
- [`Deque`](std-collections.md#deque) to add and take at both ends
- [`Set`](std-collections.md#set) to have each value once
