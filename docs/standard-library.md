# Standard Library

Kraken's first pure-Kraken standard library modules live in `stdlib/`: **`collections`** and **`path`**. Both are written entirely in Kraken with zero special compiler hooks.

> **Import paths in v0.1:** Until `kraken.toml` and `import "std/..."` land, these modules are imported relative to your project's top folder (for example `import { Set, Deque, Pool, BTreeMap, sort } from "collections"` and `import "path"` inside `stdlib/`).

---

## `collections`

### `sort`, `is_sorted`, and `binary_search`

In-place introsort (quicksort + insertion sort + heapsort fallback) with guaranteed O(n log n) worst-case steps. Works on any type supporting `<` (`int`, floats, `char`, `str`, `&str`), and places `nan` floats at the end:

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

---

### `Set[T]`

A hash set storing unique values of any map-key type (integers, `bool`, `char`, `str`, `&str`) with O(1) average insert, remove, and lookup.

- `items()` exposes values in insertion order (removing swaps the last item into the removed slot, so order stays deterministic across runs).
- Use `a.same_as(&b)` to check set equality ignoring order (`==` compares internal order too).

```kraken stdlib
import Set from "collections"

fn main() {
    let a = Set.of(&[3, 1, 3, 2])
    let mut b = Set.of(&[2, 4])
    b.insert(5)

    let both = a.intersection(&b)
    let all = a.union(&b)
    let only_a = a.difference(&b)

    print(a.len(), both.contains(&2), all.len(), only_a.len())
    print(both.is_subset(&a), a.same_as(&Set.of(&[1, 2, 3])))
}
//> 3 true 5 2
//> true true
```

Full API: `Set.new()`, `Set.of(&[T])`, `.len()`, `.is_empty()`, `.contains(&T)`, `.items() -> &[T]`, `.insert(T) -> bool`, `.remove(&T) -> bool`, `.clear()`, `.union(&Set[T])`, `.intersection(&Set[T])`, `.difference(&Set[T])`, `.is_subset(&Set[T])`, `.same_as(&Set[T])`.

---

### `Deque[T]`

A ring-buffer double-ended queue with O(1) amortized push and pop at both ends:

```kraken stdlib
import Deque from "collections"

fn main() {
    let mut q = Deque[str].new()
    q.push_back(str("second"))
    q.push_front(str("first"))
    q.push_back(str("third"))

    let head = q.pop_front() else str("empty")
    let tail = q.pop_back() else str("empty")
    let left = q.front() else "empty"
    print(head, tail, left, q.len())
}
//> first third second 1
```

Full API: `Deque.new()`, `.len()`, `.is_empty()`, `.push_front(T)`, `.push_back(T)`, `.pop_front() -> T?`, `.pop_back() -> T?`, `.front() -> &T?`, `.back() -> &T?`, `.get(usize) -> &T?`, `.front_mut() -> &mut T?`, `.back_mut() -> &mut T?`, `.get_mut(usize) -> &mut T?`, `.clear()`.

> Note: default `==` on `Deque[T]` compares the underlying ring slots too, so two deques with the same logical order can have different ring offsets.

---

### `Pool[T]` and `Handle`

A generational arena/slot pool stored in a single contiguous list. `insert` hands back a `Handle` (index + generation counter). Because handles are plain values — not borrows — objects inside a `Pool` can reference each other freely (ideal for graphs, game entities, and caches), and stale handles return `none` after removal even if the slot is reused:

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
}
//> stale
//> beta
//> gamma
```

Full API: `Pool.new()`, `.len()`, `.is_empty()`, `.insert(T) -> Handle`, `.contains(&Handle) -> bool`, `.get(&Handle) -> &T?`, `.get_mut(&Handle) -> &mut T?`, `.remove(&Handle) -> T?`, `.clear()`. Keep handles paired with the pool that created them.

---

### `BTreeMap[K, V]` and `Entry[K, V]`

An ordered map keeping keys sorted from small to large in O(log n) time — use this instead of `[K: V]` whenever you want sorted iteration, min/max, or range queries. Works with any key type that supports `<` (numbers, `char`, `str`, `&str`):

```kraken stdlib
import BTreeMap from "collections"

fn main() {
    let mut ages = BTreeMap[str, int].new()
    ages.insert(str("Grace"), 85)
    ages.insert(str("Ada"), 36)
    ages.insert(str("Alan"), 41)

    for e in ages.entries() {
        print(e.key, e.value)
    }

    let low = str("Ada")
    let high = str("Grace")
    print("range count:", ages.range(&low, &high).len())
}
//> Ada 36
//> Alan 41
//> Grace 85
//> range count: 2
```

Full API: `BTreeMap.new()`, `.len()`, `.is_empty()`, `.contains(&K)`, `.get(&K) -> &V?`, `.get_mut(&K) -> &mut V?`, `.insert(K, V) -> V?`, `.remove(&K) -> V?`, `.clear()`, `.min() -> Entry[K, V]?`, `.max() -> Entry[K, V]?`, `.entries() -> [Entry[K, V]]`, `.range(&K?, &K?) -> [Entry[K, V]]`.

> **Current v0.1 limitation:** `BTreeMap[&str, str]` and `BTreeMap[str, &str]` (where one type parameter could borrow into the other) don't compile yet. Also, default `==` compares internal tree structure rather than logical entries.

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
