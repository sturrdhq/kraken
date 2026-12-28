# std/collections

Sorting and searching lists, and more ways to keep values: sets, queues, sorted maps and pools.

## Which one?

| Need | Use |
| :--- | :--- |
| Values in order, one after the other | A [list](ref-lists.md), without an import |
| Find a value by its key | A [map](ref-maps.md), without an import |
| Each value only once | [`Set`](#set) |
| Add and take at both ends | [`Deque`](#deque) |
| Keys in order, or a range of keys | [`BTreeMap`](#btreemap) |
| Values that point at each other, as in a graph | [`Pool`](#pool) |

A `Set`, `Deque` or `BTreeMap` can also be read and written as [JSON](std-json.md#which-types).

## Sort and search

```kraken
import { sort, is_sorted, binary_search } from "std/collections"

fn main() {
    let mut names: [str] = ["Grace", "Ada", "Alan"]
    sort(&mut names)

    let pos = binary_search(&names, &str("Alan")) else 999
    print(is_sorted(&names), names[0], names[1], names[2], pos)
}
//> true Ada Alan Grace 1
```

To sort by something else, a list has its own [`sort_by`](ref-lists.md#sort_by). It takes a [closure](ref-closures.md) that says if one item comes before another:

```kraken
struct Person {
    name: str
    age: int
}

fn main() {
    let mut people = [
        Person(name: "Ada", age: 36),
        Person(name: "Grace", age: 85),
        Person(name: "Ken", age: 85),
    ]
    people.sort_by(|a, b| a.age > b.age)
    print(people[0].name, people[1].name, people[2].name)
}
//> Grace Ken Ada
```

## Sets

```kraken
import Set from "std/collections"

fn main() {
    let a = Set.of(&[3, 1, 3, 2])
    let mut b = Set.of(&[2, 4])
    b.insert(5)

    let both = a.intersection(&b)
    let all = a.union(&b)
    let only_a = a.difference(&b)

    let mut sum = 0
    for x in a.iter() { sum += x }

    print(a.len(), both.contains(&2), all.len(), only_a.len(), sum)
    print(both.is_subset(&a), a == Set.of(&[1, 2, 3]))
}
//> 3 true 5 2 6
//> true true
```

## Queues

```kraken
import Deque from "std/collections"

fn main() {
    let mut q = Deque[str].new()
    q.push_back("second")
    q.push_front("first")
    q.push_back("third")

    for item in q.iter() {
        print(item)
    }

    let head = q.pop_front() else "empty"
    let tail = q.pop_back() else "empty"

    let mut expected = Deque[str].new()
    expected.push_back("second")
    print(head, tail, q == expected)
}
//> first
//> second
//> third
//> first third true
```

## Sorted maps

```kraken
import BTreeMap from "std/collections"

fn main() {
    let mut ages = BTreeMap[str, int].new()
    ages.insert("Grace", 85)
    ages.insert("Ada", 36)
    ages.insert("Alan", 41)

    for e in ages.iter() {
        print(e.key, e.value)
    }

    let low = str("Ada")
    let high = str("Grace")
    let mut in_range = 0
    for _ in ages.range_iter(&low, &high) { in_range += 1 }

    let mut same = BTreeMap[str, int].new()
    same.insert("Alan", 41)
    same.insert("Ada", 36)
    same.insert("Grace", 85)
    print("range:", in_range, "equal:", ages == same)
}
//> Ada 36
//> Alan 41
//> Grace 85
//> range: 2 equal: true
```

## Pools

A [`Handle`](#handle) is a number that stands for a value. It isn't a pointer, so values can lead to each other in any way without borrowing.

```kraken
import Pool from "std/collections"

fn main() {
    let mut pool = Pool[str].new()
    let h1 = pool.insert("alpha")
    let h2 = pool.insert("beta")

    pool.remove(&h1)
    let h3 = pool.insert("gamma")   // reuses h1's slot with a bumped generation

    print(pool.get(&h1) else "stale")
    print(pool.get(&h2) else "stale")
    print(pool.get(&h3) else "stale")

    let mut live = 0
    for e in pool.iter() {
        if pool.contains(&e.handle) { live += 1 }
    }
    print("live:", live)
}
//> stale
//> beta
//> gamma
//> live: 2
```

## Reference

Everything in `std/collections`:

| Name | What it is |
| :--- | :--- |
| [`sort`](#sort) | Sorts a list in place, from small to large. |
| [`sort_by`](#sort_by) | Sorts a list in place in an order of your own. |
| [`is_sorted`](#is_sorted) | True if no value is smaller than the one before it. |
| [`binary_search`](#binary_search) | Finds a value in a sorted list. |
| [`BTreeMap`](#btreemap) | A map that keeps its keys in order, from small to large. |
| [`Entry`](#entry) | A key of a `BTreeMap` and its value. |
| [`BTreeIter`](#btreeiter) | What `BTreeMap.iter` and `BTreeMap.range_iter` return. |
| [`Deque`](#deque) | A queue with two ends: values can be added and taken at the front and at the back. |
| [`DequeIter`](#dequeiter-1) | What `Deque.iter` returns. |
| [`Handle`](#handle) | Points to a value in a `Pool`. |
| [`Pool`](#pool) | Keeps values in one list and gives out a `Handle` for each. |
| [`PoolEntry`](#poolentry) | A value in a `Pool` and its handle. |
| [`PoolIter`](#pooliter-1) | What `Pool.iter` returns. |
| [`Set`](#set) | A set: a group of values with no value in it twice. |
| [`Nothing`](#nothing) | A value that has nothing in it. |

## Functions

### sort

```api
fn sort[T](values: &mut [T])
```

Sorts a list in place, from small to large. Works for every type that has `<`: numbers, `char`,
`str` and `&str`. `nan` goes to the end.

It never needs more than about n log n steps, whatever the order of the values. Numbers and `char`
are sorted by their digits (radix sort) where that is faster, which needs at most 512 KB more
memory. Everything else is quicksort, and needs no more.

### sort_by

```api
fn sort_by[T](values: &mut [T], before: fn(&T, &T) -> bool)
```

Sorts a list in place in an order of your own. `before(a, b)` says if `a` has to come before `b`:
`sort_by(&mut people, older)` with `fn older(a: &Person, b: &Person) -> bool { return a.age > b.age }`.

Values keep the order they had if neither has to come before the other. So sorting by name first and
then by age gives people of the same age in the order of their names.

This is merge sort. It needs about n log n steps.

### is_sorted

```api
fn is_sorted[T](values: &[T]) -> bool
```

True if no value is smaller than the one before it.

### binary_search

```api
fn binary_search[T](values: &[T], wanted: &T) -> usize?
```

Finds a value in a sorted list. Returns the position of the first one if there are several.

## BTreeMap

```api
struct BTreeMap[K, V]
```

A map that keeps its keys in order, from small to large.

Keys can be of any type that has `<`: numbers, `char`, `str` and `&str`. A `nan` key comes last.
Adding, removing and looking up a key take about log n steps.

`a == b` is true if both have the same keys with the same values.

### BTreeMap.new

```api
fn new() -> BTreeMap[K, V]
```

Makes an empty map.

### BTreeMap.len

```api
fn len(&self) -> usize
```

How many entries there are.

### BTreeMap.is_empty

```api
fn is_empty(&self) -> bool
```

Whether there is nothing in it.

### BTreeMap.contains

```api
fn contains(&self, key: &K) -> bool
```

Whether there is an entry with this key.

### BTreeMap.get

```api
fn get(&self, key: &K) -> &V?
```

The value for a key, or `none`.

### BTreeMap.get_mut

```api
fn get_mut(&mut self, key: &K) -> &mut V?
```

The same as `get`, to change the value in place.

### BTreeMap.insert

```api
fn insert(&mut self from key, value, key: K, value: V) -> V?
```

Sets the value of a key, and returns the value it had before.

### BTreeMap.remove

```api
fn remove(&mut self, key: &K) -> V?
```

Takes a key out, and returns its value.

### BTreeMap.clear

```api
fn clear(&mut self)
```

Removes everything.

### BTreeMap.min

```api
fn min(&self) -> Entry[K, V]?
```

The smallest key and its value.

### BTreeMap.max

```api
fn max(&self) -> Entry[K, V]?
```

The largest key and its value.

### BTreeMap.iter

```api
fn iter(&self) -> BTreeIter[K, V]
```

Goes over all keys and values in order: `for e in map.iter() { print(e.key, e.value) }`.

### BTreeMap.range_iter

```api
fn range_iter(&self, low: &K?, high: &K?) -> BTreeIter[K, V] from self
```

Goes over the keys from `low` up to `high`, without `high` itself, and their values. `none` means
that there is no limit on that side.

### BTreeMap.entries

```api
fn entries(&self) -> [Entry[K, V]]
```

A list with what `iter` gives.

### BTreeMap.range

```api
fn range(&self, low: &K?, high: &K?) -> [Entry[K, V]] from self
```

A list with what `range_iter` gives.

## Entry

```api
struct Entry[K, V]
```

A key of a `BTreeMap` and its value.

| Field | Meaning |
| :--- | :--- |
| `key: &K` | The key. |
| `value: &V` | The value. |

## BTreeIter

```api
struct BTreeIter[K, V]
```

What `BTreeMap.iter` and `BTreeMap.range_iter` return.

### BTreeIter.next

```api
fn next(&mut self) -> Entry[K, V]? from self.nodes
```

The next entry, or `none` at the end. A `for` loop calls this.

## Deque

```api
struct Deque[T]
```

A queue with two ends: values can be added and taken at the front and at the back.

Both ends take the same short time on average, however many values there are.

`a == b` is true if both have the same values in the same order.

### Deque.new

```api
fn new() -> Deque[T]
```

Makes an empty queue.

### Deque.len

```api
fn len(&self) -> usize
```

How many values there are.

### Deque.is_empty

```api
fn is_empty(&self) -> bool
```

Whether there is nothing in it.

### Deque.push_back

```api
fn push_back(&mut self from value, value: T)
```

Adds a value at the back.

### Deque.push_front

```api
fn push_front(&mut self from value, value: T)
```

Adds a value at the front.

### Deque.pop_front

```api
fn pop_front(&mut self) -> T?
```

Takes the first value out.

### Deque.pop_back

```api
fn pop_back(&mut self) -> T?
```

Takes the last value out.

### Deque.front

```api
fn front(&self) -> &T?
```

The first value, without taking it out. `none` if the queue is empty.

### Deque.back

```api
fn back(&self) -> &T?
```

The last value, without taking it out. `none` if the queue is empty.

### Deque.get

```api
fn get(&self, position: usize) -> &T?
```

The value at a position, counted from the front.

### Deque.iter

```api
fn iter(&self) -> DequeIter[T]
```

Goes over the values from front to back: `for x in queue.iter() { ... }`.

### Deque.front_mut

```api
fn front_mut(&mut self) -> &mut T?
```

The same as `front`, to change the value in place.

### Deque.back_mut

```api
fn back_mut(&mut self) -> &mut T?
```

The same as `back`, to change the value in place.

### Deque.get_mut

```api
fn get_mut(&mut self, position: usize) -> &mut T?
```

The same as `get`, to change the value in place.

### Deque.clear

```api
fn clear(&mut self)
```

Removes everything.

## DequeIter

```api
struct DequeIter[T]
```

What `Deque.iter` returns.

### DequeIter.next

```api
fn next(&mut self) -> &T? from self.queue
```

The next value, or `none` at the end. A `for` loop calls this.

## Handle

```api
struct Handle
```

Points to a value in a `Pool`. It stops working when that value is removed, even if another value
takes its place.

## Pool

```api
struct Pool[T]
```

Keeps values in one list and gives out a `Handle` for each. A handle isn't a borrow, so values can
point to each other with handles, as in a graph.

Adding, removing and looking up a value take the same time however many there are, and the place
of a removed value is used again. Use a handle only with the pool that made it: another pool
can't tell it apart from its own.

### Pool.new

```api
fn new() -> Pool[T]
```

Makes an empty pool.

### Pool.len

```api
fn len(&self) -> usize
```

How many values there are.

### Pool.is_empty

```api
fn is_empty(&self) -> bool
```

Whether there is nothing in it.

### Pool.insert

```api
fn insert(&mut self from value, value: T) -> Handle
```

Puts a value in the pool and returns the handle for it.

### Pool.contains

```api
fn contains(&self, handle: &Handle) -> bool
```

Whether the value of this handle is still there.

### Pool.get

```api
fn get(&self, handle: &Handle) -> &T?
```

The value of a handle, or `none` if it was removed.

### Pool.get_mut

```api
fn get_mut(&mut self, handle: &Handle) -> &mut T?
```

The same as `get`, to change the value in place.

### Pool.iter

```api
fn iter(&self) -> PoolIter[T]
```

Goes over the values and their handles, in no special order:
`for e in pool.iter() { print(e.value) }`.

### Pool.remove

```api
fn remove(&mut self, handle: &Handle) -> T?
```

Takes a value out. Every handle to it stops working.

### Pool.clear

```api
fn clear(&mut self)
```

Removes every value. No old handle works afterwards, also when the places are used again.

## PoolEntry

```api
struct PoolEntry[T]
```

A value in a `Pool` and its handle.

| Field | Meaning |
| :--- | :--- |
| `handle: Handle` | The handle of the value. |
| `value: &T` | The value. |

## PoolIter

```api
struct PoolIter[T]
```

What `Pool.iter` returns.

### PoolIter.next

```api
fn next(&mut self) -> PoolEntry[T]? from self.pool
```

The next value with its handle, or `none` at the end. A `for` loop calls this.

## Set

```api
struct Set[T]
```

A set: a group of values with no value in it twice.

Values can be of any type that works as a map key: integers, `bool`, `char`, `str` and `&str`, and structs, enums,
optionals and arrays made of these.
Adding, removing and looking up a value take the same time however large the set is.

A loop gives the values in a random order that changes from run to run. `a == b` is true if both
sets have the same values.

Two values can be equal and still differ, if their type says with `Hashable` what counts. A set keeps the one that was
there first.

### Set.new

```api
fn new() -> Set[T]
```

Makes an empty set.

### Set.of

```api
fn of(values: &[T]) -> Set[T]
```

Makes a set with a copy of each value in a list. Of equal values, the first one is kept.

### Set.len

```api
fn len(&self) -> usize
```

How many values there are.

### Set.is_empty

```api
fn is_empty(&self) -> bool
```

Whether there is nothing in it.

### Set.contains

```api
fn contains(&self, value: &T) -> bool
```

Whether this value is in the set.

### Set.iter

```api
fn iter(&self) -> &[T: Nothing]
```

Goes over all values: `for x in set.iter() { ... }`.

### Set.insert

```api
fn insert(&mut self from value, value: T) -> bool
```

Adds a value. If an equal one is already there, that one stays, and this returns false.

### Set.remove

```api
fn remove(&mut self, value: &T) -> bool
```

Removes a value. Returns false if it wasn't there.

### Set.clear

```api
fn clear(&mut self)
```

Removes everything.

### Set.union

```api
fn union(&self, other: &Set[T]) -> Set[T] from self, other
```

The values that are in either set. Of two equal values, the one of this set is kept.

### Set.intersection

```api
fn intersection(&self, other: &Set[T]) -> Set[T]
```

The values that are in both sets, as this set has them. This looks at every value of this set, so it is faster to
start from the smaller one.

### Set.difference

```api
fn difference(&self, other: &Set[T]) -> Set[T]
```

The values that are in this set and not in the other one.

### Set.is_subset

```api
fn is_subset(&self, other: &Set[T]) -> bool
```

True if every value of this set is also in the other one.

### Set.same_as

```api
fn same_as(&self, other: &Set[T]) -> bool
```

The same as `==`.

## Nothing

```api
struct Nothing
```

A value that has nothing in it. A loop over a set only gives the values of the set.
