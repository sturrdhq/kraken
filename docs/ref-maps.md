# Maps

`[K: V]` finds a value by its key. Each key is there once.

## Make a map

```kraken body
let mut ages = ["Ada": 36, "Alan": 41]
let mut empty: [str: int] = [:]
ages["Grace"] = 85
empty["one"] = 1
print(ages.len(), ages["Grace"], empty)
//> 3 85 {"one": 1}
```

An empty map is `[:]`. A variable with one needs a type.

## Which types can be keys

Integers, `bool`, `char`, `str` and `&str`, and everything made of these: structs, enums, optionals such as `int?`, and arrays such as `[u8; 4]`.

```kraken
struct Point { x: int, y: int }

fn main() {
    let mut names: [Point: str] = [:]
    names[Point(x: 1, y: 2)] = "home"

    let here = Point(x: 1, y: 2)
    print(names[here], names.contains(Point(x: 2, y: 1)))
}
//> home false
```

There is nothing to write for that. Two keys are the same if all of their fields are the same.

These can't be a key or a part of one by themselves, and the [error](ref-compiler-errors.md#map-key-type) names the field:

- a `float`, a list, a map or a function
- a pointer, except for `&str`
- a type that can have another one of itself inside
- a type with its own [`equals`](ref-methods.md#equals), because a map can't know which fields that looks at

### Say what counts

A type with such a field can still be a key. An `impl Hashable` says what counts, here only the `id`:

```kraken
struct User { id: int, name: str, score: float }

impl Hashable for User {
    fn key(&self) -> int { return self.id }
}

fn main() {
    let mut visits: [User: int] = [:]
    visits[User(id: 1, name: "Ada", score: 1.5)] = 3

    let later = User(id: 1, name: "Ada L.", score: 9.0)
    print(visits[later], visits.len())
}
//> 3 1
```

`key` can give a number, a text, or a pointer to a field, as in `fn key(&self) -> &str { return &self.email }`. If several fields count, it gives a small struct with them. All rules are at [`Hashable`](ref-traits.md#hashable).

## Read and write an entry

| Form | What it does |
| :--- | :--- |
| `m[key]` | The value. A key that isn't there is a [panic](ref-panics.md) |
| `m[key] = v` | Adds an entry, or gives it a new value |
| `m[key] += 1` | Changes a value that is already there |
| [`m.get(key)`](#get) | The value, or `none` |
| [`*m.get_or_insert(key, 0) += 1`](#get_or_insert) | Changes a value, and adds it first if it isn't there |

```kraken body
let mut count: [&str: int] = [:]
for word in ["a", "b", "a"] {
    *count.get_or_insert(word, 0) += 1
}
print(count["a"], count["b"])
//> 2 1
```

**Looking for a key only reads it.** `names[here]` and `names.get(here)` don't move `here`. `names[here] = "home"` takes the key, so write `names[here.copy()] = "home"` to go on using it.

A map with `str` keys can be searched with a `&str`, which needs no copy. `ages[word] += 1` needs none either, because it only changes a value that is there. Only what can add an entry takes a `str`: `ages[word.copy()] = 36`, or [`get_or_insert`](#get_or_insert).

## Go over a map

```kraken body
let ages = ["Ada": 36, "Alan": 41]
let mut total = 0
for name, age in &ages {
    total += age
}
print(total)
//> 77
```

`for name in &ages` gives only the keys, and `for _, age in &mut ages` gives a `&mut` to each value.

**The order is random** and changes from run to run. For entries in the order of their keys, use [`BTreeMap`](std-collections.md#btreemap).

## Methods

### len

```api
fn len(&self) -> usize
```

How many entries there are.

### is_empty

```api
fn is_empty(&self) -> bool
```

Whether there are no entries.

### contains

```api
fn contains(&self, key: &K) -> bool
```

Whether there is an entry with this key.

### get

```api
fn get(&self, key: &K) -> &V?
```

A pointer to the value, or `none` if the key isn't there. For the value itself, write `m.get(key).copy()`.

### get_or_insert

```api
fn get_or_insert(&mut self, key: K, value: V) -> &mut V
```

A `&mut` to the value of this key. If the key isn't there, it is added with `value` first. It searches only once.

```kraken body
let mut groups: [str: [str]] = [:]
for name in ["Ada", "Alan", "Grace"] {
    groups.get_or_insert(name[0..1].copy(), []).push(name.copy())
}
print(groups["A"], groups["G"])
//> ["Ada", "Alan"] ["Grace"]
```

- It takes the key, as `m[key] = value` does. To go on using a key, or for a `&str`, write `m.get_or_insert(name.copy(), 0)`. For a text, the copy is only made if the key is new.
- `value` is worked out every time, also if the key is there. If that is a lot of work, use [`get`](#get) first.
- The map can't change while the result is in use, as with every [`&mut`](ref-borrowing.md).

### remove

```api
fn remove(&mut self, key: &K) -> V?
```

Takes an entry out and gives its value, or `none`.

### reserve

```api
fn reserve(&mut self, more: usize)
```

Gets memory for `more` entries at once. This is only for speed.

### copy

```api
fn copy(&self) -> [K: V]
```

A second map with a copy of every entry.

### next_key

```api
fn next_key(&self, at: &mut usize) -> &K?
```

The keys one by one, for an [iterator](ref-iterators.md) over a map of your own. `at` starts at 0 and says how far it got. If the map changes in between, keys can come twice or not at all.

```kraken body
let mut stock = ["pen": 3, "cup": 1]
print(stock.contains("pen"), stock.get("hat"))
let pens = stock.remove("pen") else 0
print(pens, stock)
//> true none
//> 3 {"cup": 1}
```

## Safety

The place of each key depends on a random number that every run gets from the system. So nobody can send keys that make a map slow on purpose.
