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

`xs[i]` is the item at position `i`. The first one is 0. A position outside the list is a [panic](ref-panics.md). [`get`](#get) gives `none` instead, and so do [`first`](#first) and [`last`](#last) for an empty list.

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
    let names: [str] = ["Ada"]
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
for i, x in xs { print(i, x) }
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

### first

```api
fn first(&self) -> &T?
```

A pointer to the first item, or `none` if the list is empty.

### last

```api
fn last(&self) -> &T?
```

A pointer to the last item, or `none` if the list is empty.

```kraken body
let xs = [10, 20, 30]
let empty: [int] = []
print(xs.first(), xs.last(), empty.last())
print(xs.last().copy() else 0, empty.last().copy() else 0)
if let newest = xs.last() { print(newest) }
//> 10 30 none
//> 30 0
//> 30
```

With `.copy()`, you get the number itself and not a pointer to it. For a list of texts, `names.last() else "nobody"` is enough. To take the last item out of the list, use [`pop`](#pop).

### sum

```api
fn sum(&self) -> T
```

All items added up, for a list of numbers. An empty list gives 0.

### min

```api
fn min(&self) -> T?
```

The smallest item, or `none` if the list is empty.

### max

```api
fn max(&self) -> T?
```

The largest item, or `none` if the list is empty.

```kraken body
let points = [3, 9, 4]
print(points.sum(), points.min(), points.max())
print(points[1..].sum(), points.max() else 0)

let names = ["Grace", "Ada", "Kai"]
print(names.min() else "nobody")
//> 16 3 9
//> 13 9
//> Ada
```

- `min` and `max` work for numbers, characters and text.
- `first()` lends you the item in the list, so it is an `&int?`. `max()` gives you the number itself, so it is an `int?`. A text is lent by both: `&str?`.
- `sum` gives the type of the items. If the result is too large for it, the same happens as with [`+`](ref-integers.md). The sum of a `[u8]` is a `u8`, so for many bytes write `data.map(|b| *b as int).sum()`.
- `min` and `max` leave out `nan`, unless there is nothing else.
- To put texts together, use [`join`](#join). To compare two values, write `a.max(b)`.

For a list of structs, say which number you mean. No list is made in between:

```kraken
struct User { name: str, age: int }

fn main() {
    let users = [User(name: "Ada", age: 36), User(name: "Kai", age: 7)]
    print(users.map(|u| u.age).max(), users.map(|u| u.age).sum())
}
//> 36 43
```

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
let names: [str] = ["Ada", "Grace", "Alan"]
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

## With a function

These take a [closure](ref-closures.md) or the name of a function. They also work for an [array](ref-arrays.md) and a [part of a list](ref-list-parts.md), except for the two that change the list: `retain` needs a list, and `sort_by` a list or an array.

```kraken
struct User { name: str, age: int }

fn main() {
    let users = [User(name: "Ada", age: 36), User(name: "Bo", age: 9), User(name: "Cy", age: 51)]

    let adults = users.filter(|u| u.age > 17)
    print(adults.len(), adults[0].name)
    print(users.map(|u| u.name.len()))
    print(users.any(|u| u.age > 50), users.all(|u| u.age > 17), users.count(|u| u.age > 17))

    if let first = users.find(|u| u.name.starts_with("C")) { print(first.name) }
    for name in users.filter(|u| u.age > 17).map(|u| &u.name) { print(name) }
}
//> 2 Ada
//> [3, 2, 2]
//> true false 2
//> Cy
//> Ada
//> Cy
```

- **The closure gets what a [`for` loop](ref-loops.md#for) would get:** a `&User`, or a copy for small values such as `int`.
- **`filter` and `find` point into the list,** so it stays borrowed while you use the result. For small values, they copy.
- **A chain goes through the list once.** `users.filter(...).map(...)` makes one list. With a `for` loop, `len`, `any`, `all`, `count` or `find` at the end, it makes none.
- **The closures can change variables outside,** such as a counter.
- **`try` doesn't work in these closures yet.** Write a loop for that.

They cost the same as a loop written by hand.

### filter

```api
fn filter(&self, f: &fn(&T) -> bool) -> [&T]
```

A list with the items that `f` says yes to.

### map

```api
fn map[R](&self, f: &fn(&T) -> R) -> [R]
```

A list with what `f` gives for each item.

### find

```api
fn find(&self, f: &fn(&T) -> bool) -> &T?
```

The first item that `f` says yes to, or `none`.

### any

```api
fn any(&self, f: &fn(&T) -> bool) -> bool
```

Whether `f` says yes to at least one item. It stops at the first one.

### all

```api
fn all(&self, f: &fn(&T) -> bool) -> bool
```

Whether `f` says yes to every item. It stops at the first no.

### count

```api
fn count(&self, f: &fn(&T) -> bool) -> usize
```

How many items `f` says yes to.

### sort_by

```api
fn sort_by(&mut self, before: &fn(&T, &T) -> bool)
```

Sorts the list itself. `before` says whether its first item comes before its second one. Equal items keep their order.

```kraken body
let mut words = ["pear", "fig", "banana"]
words.sort_by(|a, b| a.len() < b.len())
print(words)
//> ["fig", "pear", "banana"]
```

### retain

```api
fn retain(&mut self, f: &fn(&T) -> bool)
```

Keeps the items that `f` says yes to, and removes the others. They [close](ref-closing.md) at once.

```kraken body
let mut ages = [36, 9, 51]
ages.retain(|age| age > 17)
print(ages)
//> [36, 51]
```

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

### remove_range

```api
fn remove_range(&mut self, start: int, end: int)
```

Removes the items from `start` to just before `end`, and moves the ones after them down. A range outside the list is a [panic](ref-panics.md), as with [`xs[start..end]`](ref-list-parts.md).

For several items in a row, this is much faster than a loop with [`remove`](#remove), because the rest moves only once. To drop what you have read from the start of a buffer, write `buffer.remove_range(0, used)`.

```kraken body
let mut xs = [1, 2, 3, 4, 5]
xs.remove_range(1, 3)
print(xs)
//> [1, 4, 5]
```

It takes two positions with a comma, not a range: `xs.remove_range(1..3)` is an error.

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

`std/collections` has more for sorted lists: [`sort`](std-collections.md#sort) from small to large, and [`binary_search`](std-collections.md#binary_search). For an order of your own, use [`sort_by`](#sort_by).

```kraken
import sort from "std/collections"

fn main() {
    let mut xs = [3, 1, 2]
    sort(&mut xs)
    print(xs)
}
//> [1, 2, 3]
```

## See also

- [Parts of Lists](ref-list-parts.md) for `xs[1..3]` and functions that take a `&[T]`
- [Fixed Arrays](ref-arrays.md) for a length that never changes
- [`Deque`](std-collections.md#deque) to add and take at both ends
- [`Set`](std-collections.md#set) to have each value once
