# Standard Library

Kraken's first pure-Kraken standard library modules live in `stdlib/`: **`collections`** and **`path`**. Both are written entirely in Kraken with zero special compiler hooks.

> **Import paths in v0.1:** Until `kraken.toml` and `import "std/..."` land, these modules are imported relative to your project's top folder (for example `import { Set, Deque, Pool, BTreeMap, sort, sort_by } from "collections"` and `import "path"` inside `stdlib/`).

---

## `collections`

### `sort`, `sort_by`, `is_sorted`, and `binary_search`

`sort` is an in-place introsort (quicksort + insertion sort + heapsort fallback) with guaranteed O(n log n) worst-case steps. It works on any type supporting `<` (`int`, floats, `char`, `str`, `&str`), and places `nan` floats at the end:

```kraken stdlib
import { sort, is_sorted, binary_search } from "collections"

fn main() {
    let mut names = [str("Grace"), str("Ada"), str("Alan")]
    sort(&mut names)

    let pos = binary_search(&names, &str("Alan")) else 999
    print(is_sorted(&names), names[0], names[1], names[2], pos)
}
//> true Ada Alan Grace 1
```

Need a custom order (or sorting a struct)? Use `sort_by(&mut list, before)`, where `before(a, b)` returns `true` when `a` belongs before `b`. It uses a stable O(n log n) merge sort, so tied elements keep their original relative order:

```kraken stdlib
import sort_by from "collections"

struct Person {
    name: str
    age: int
}

fn older(a: &Person, b: &Person) -> bool {
    return a.age > b.age
}

fn main() {
    let mut people = [
        Person(name: str("Ada"), age: 36),
        Person(name: str("Grace"), age: 85),
        Person(name: str("Ken"), age: 85),
    ]
    sort_by(&mut people, older)
    print(people[0].name, people[1].name, people[2].name)
}
//> Grace Ken Ada
```

---

### `Set[T]`

A hash set storing unique values of any map-key type (integers, `bool`, `char`, `str`, `&str`) with O(1) average insert, remove, and lookup.

- Loop lazily with `for x in set.iter()`. Order is randomized per run, just like hash maps.
- `a == b` compares by contents regardless of order (and `same_as` is an alias for `==`).

```kraken stdlib
import Set from "collections"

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

Full API: `Set.new()`, `Set.of(&[T])`, `.len()`, `.is_empty()`, `.contains(&T)`, `.iter()`, `.insert(T) -> bool`, `.remove(&T) -> bool`, `.clear()`, `.union(&Set[T])`, `.intersection(&Set[T])`, `.difference(&Set[T])`, `.is_subset(&Set[T])`, `.same_as(&Set[T])`.

---

### `Deque[T]`

A ring-buffer double-ended queue with O(1) amortized push and pop at both ends.

- Loop lazily from front to back with `for x in q.iter()` (returns a `DequeIter[T]`).
- `a == b` compares logical elements in order, regardless of internal ring-buffer offset.

```kraken stdlib
import Deque from "collections"

fn main() {
    let mut q = Deque[str].new()
    q.push_back(str("second"))
    q.push_front(str("first"))
    q.push_back(str("third"))

    for item in q.iter() {
        print(item)
    }

    let head = q.pop_front() else str("empty")
    let tail = q.pop_back() else str("empty")

    let mut expected = Deque[str].new()
    expected.push_back(str("second"))
    print(head, tail, q == expected)
}
//> first
//> second
//> third
//> first third true
```

Full API: `Deque.new()`, `.len()`, `.is_empty()`, `.push_front(T)`, `.push_back(T)`, `.pop_front() -> T?`, `.pop_back() -> T?`, `.front() -> &T?`, `.back() -> &T?`, `.get(usize) -> &T?`, `.front_mut() -> &mut T?`, `.back_mut() -> &mut T?`, `.get_mut(usize) -> &mut T?`, `.iter() -> DequeIter[T]`, `.clear()`.

---

### `Pool[T]`, `Handle`, and `PoolEntry[T]`

A generational slot pool stored in one contiguous list. `insert` hands back a `Handle` (index + generation counter). Because handles are plain values — not borrows — objects inside a `Pool` can reference each other freely (great for graphs, game entities, and caches), and stale handles return `none` after removal even if the slot is reused.

Loop lazily over live entries with `for e in pool.iter()` — each `PoolEntry[T]` gives you `e.handle` and `e.value` (in no guaranteed order):

```kraken stdlib
import Pool from "collections"

fn main() {
    let mut pool = Pool[str].new()
    let h1 = pool.insert(str("alpha"))
    let h2 = pool.insert(str("beta"))

    pool.remove(&h1)
    let h3 = pool.insert(str("gamma"))   // reuses h1's slot with a bumped generation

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

Full API: `Pool.new()`, `.len()`, `.is_empty()`, `.insert(T) -> Handle`, `.contains(&Handle) -> bool`, `.get(&Handle) -> &T?`, `.get_mut(&Handle) -> &mut T?`, `.remove(&Handle) -> T?`, `.iter() -> PoolIter[T]`, `.clear()`. Keep handles paired with the pool that created them.

---

### `BTreeMap[K, V]` and `Entry[K, V]`

An ordered map keeping keys sorted from small to large in O(log n) time — use this instead of `[K: V]` whenever you want sorted iteration, min/max, or range queries. Works with any key type that supports `<` (numbers, `char`, `str`, `&str`).

- `map.iter()` and `map.range_iter(low, high)` iterate lazily one `Entry[K, V]` at a time without allocating a list (`entries()` and `range(low, high)` collect the same entries into a `[Entry[K, V]]`).
- `a == b` compares logical keys and values in order, regardless of internal tree layout.

```kraken stdlib
import BTreeMap from "collections"

fn main() {
    let mut ages = BTreeMap[str, int].new()
    ages.insert(str("Grace"), 85)
    ages.insert(str("Ada"), 36)
    ages.insert(str("Alan"), 41)

    for e in ages.iter() {
        print(e.key, e.value)
    }

    let low = str("Ada")
    let high = str("Grace")
    let mut in_range = 0
    for _ in ages.range_iter(&low, &high) { in_range += 1 }

    let mut same = BTreeMap[str, int].new()
    same.insert(str("Alan"), 41)
    same.insert(str("Ada"), 36)
    same.insert(str("Grace"), 85)
    print("range:", in_range, "equal:", ages == same)
}
//> Ada 36
//> Alan 41
//> Grace 85
//> range: 2 equal: true
```

Full API: `BTreeMap.new()`, `.len()`, `.is_empty()`, `.contains(&K)`, `.get(&K) -> &V?`, `.get_mut(&K) -> &mut V?`, `.insert(K, V) -> V?`, `.remove(&K) -> V?`, `.clear()`, `.min() -> Entry[K, V]?`, `.max() -> Entry[K, V]?`, `.iter() -> BTreeIter[K, V]`, `.range_iter(&K?, &K?) -> BTreeIter[K, V]`, `.entries() -> [Entry[K, V]]`, `.range(&K?, &K?) -> [Entry[K, V]]`.

---

## `path`

Pure string-based POSIX path manipulation (`/` separators, touches no filesystem):

| Function | What it returns |
| :--- | :--- |
| `path.is_absolute(p: &str) -> bool` | `true` if `p` starts with `/` |
| `path.join(folder: &str, p: &str) -> str` | Joins `folder` and `p` with a single `/` (strips leading `/` on `p`, but still allows `..`) |
| `path.join_inside(folder: &str, p: &str) -> str?` | Safe join for untrusted paths (like HTTP request paths): returns `none` if `p` starts with `/`, escapes `folder` via `..`, or contains a NUL byte |
| `path.clean(p: &str) -> str` | Shortest equivalent path without `.`, `//`, trailing `/`, or collapsible `..` |
| `path.basename(p: &str) -> &str` | Final component (`c.txt` for `a/b/c.txt`, `/` for `/`, `.` for `""`) |
| `path.dirname(p: &str) -> &str` | Parent path (`a/b` for `a/b/c.txt`, `.` if none, `/` for `/a`) |
| `path.extension(p: &str) -> &str?` | Text after the last dot in the basename (`gz` for `a.tar.gz`, `none` for `.profile`) |
| `path.stem(p: &str) -> &str` | Basename without its extension (`a.tar` for `docs/a.tar.gz`) |

```kraken stdlib
import "path"

fn main() {
    let safe = path.join_inside("site", "docs/../index.html") else str("refused")
    let escape = path.join_inside("site", "../etc/passwd") else str("refused")

    print(safe)
    print(escape)
    print(path.dirname(&safe), path.basename(&safe))
    print(path.stem("docs/a.tar.gz"), path.extension("docs/a.tar.gz") else "none")
}
//> site/index.html
//> refused
//> site index.html
//> a.tar gz
```

> **Security note on `join_inside`:** Decode URL escapes (like `%2e%2e`) *before* calling `join_inside`, and keep in mind that `path` only inspects strings — a symlink inside `folder` can still point outside it on disk.
