# Kraken Language Design Document (v0.1)

**Kraken** (`.kr`) is a statically typed, compiled systems programming language built around three goals:

1. **Simple and readable** — plain structure, 23 keywords, balanced words and symbols, one consistent syntax pattern reused across the language.
2. **Compile-time memory safe** — no garbage collector, no `null` pointer crashes, no use-after-free, no data races, and no Rust `'a` lifetime annotations.
3. **Rust-level native speed (and faster defaults for real workloads)** — compiles through a clean middle representation (IR) to optimized native code (`clang -O3` first, with room for a direct LLVM backend later). Matches Rust on tight CPU math, and targets beating idiomatic Rust on allocation-heavy and data-heavy workloads through a fast built-in size-class runtime allocator, compact value layouts, compile-time bounds-check elimination, `restrict` non-aliasing pointers, cleaning code for crashes only in programs that start tasks, and planned `soa [T]` layouts.

---

## 1. Core Design Principles

- **No hidden behavior**: No garbage collection pauses, no implicit type conversions, no silent copies of large structs or lists, and no hidden exceptions.
- **One ownership and borrow system everywhere**: `T` is an owned value, `&T` is a read-only borrow/pointer, and `&mut T` is an exclusive mutable borrow/pointer — the exact same rule for variables, struct fields, and function parameters.
- **Visible effects at call sites**: `show(&alice)` borrows read-only, `birthday(&mut alice)` edits in place, and `store(alice)` moves ownership (for non-primitives).
- **Compile-time enforcement without `'a` lifetimes**: Lexical block-depth lifetime tracking checks local borrows, returned borrows, and container locks before any code runs.

---

## 2. Syntax Overview

### Comments and Statements
- Statements end at newlines or optional semicolons (`;`). Semicolons are never required, and also let you put multiple short statements on one line (`let a = 1; let b = 2`). Newlines are ignored inside `(...)` and `[...]`, and a new line starting with `.` continues the preceding field or method chain.
- Line comments: `// ...`
- Block comments: `/* ... */` (nesting supported).
- Characters that nobody can see, such as a no-break space, are only allowed in comments and texts. Marks that turn the direction of the text after them, such as U+202E, are an error there too, because a program could look different from what it does. In a text, write `\u{202E}`. Rust refuses the same marks.

### Variables
- `let` declares an immutable binding (default).
- `let mut` declares a mutable binding.
- Every variable must be initialized before use. There is no `undefined`.

```kraken
let max_retries = 3
let mut count = 0
let ratio: f64 = 0.5
```

### Primitive Types and Numeric Constants

| Category | Types | Native C representation |
| :--- | :--- | :--- |
| Signed integers | `i8`, `i16`, `i32`, `i64`, `i128`, `isize` (`int` aliases `i64`) | `int8_t` .. `__int128`, `ptrdiff_t` |
| Unsigned integers | `u8`, `u16`, `u32`, `u64`, `u128`, `usize` | `uint8_t` .. `unsigned __int128`, `size_t` |
| Floating point | `f32`, `f64` (`float` aliases `f64`) | `float`, `double` |
| Character | `char` (32-bit Unicode scalar value, distinct from `u8` byte) | `uint32_t` |
| Boolean | `bool` (`true` or `false`) | `bool` |
| Owned string | `str` (owns its UTF-8 bytes) | `{ uint8_t* ptr; size_t len; size_t cap; }` |
| String view | `&str` (read-only zero-copy slice into existing UTF-8 bytes) | `{ const uint8_t* ptr; size_t len; }` |
| List view | `&[T]` (read-only, all or a part of a list or fixed array) | `{ const T* data; size_t len; }` |
| Unit | `void` (no value) | `void` |

- **Literals**:
  - Integers: decimal (`1_000_000`), hex (`0xFF`), binary (`0b1010_0101`), octal (`0o755`), with optional type suffix (`255u8`, `100i32`). Untyped integer literals adapt to the expected integer type (`let b: u8 = 255`) or default to `i64` (`int`). In `2..name.len()` and `(hex ? 3 : 2) + n` the other side gives the type.
  - Floats: `3.14`, `1e-5`, optional suffix (`1.0f32`). Untyped floats default to `f64` (`float`).
  - Characters: `'a'`, `'\n'`, `'🦀'` (single quotes, distinct from `"str"`). A letter that is one byte is a `u8` where one is needed, as a
    number is: `b == '0'`, `b - '0'`, `out.push('\n')`, `let sep: u8 = ','`, `when b { '+' | '-' { .. } _ { .. } }`. That only counts for a letter
    that is written there. `let c = 'a'` is a `char`, and `c as u8` still says that it becomes a number. `'é'` has 2 bytes, so it is an
    error there. It costs nothing: the C code has the number. `kraken lint` takes an `as u8` away that isn't needed any more.
  - **String literals**: `"hello"` is a `&str` (stored in static read-only memory, zero allocation, lifetime depth `0`). Where a `str` is needed, it is a `str` of its own: `User(name: "Ada")`. See [A `&str` where a `str` is needed](#a-str-where-a-str-is-needed).
    Where a `&[u8]` is needed, it is the bytes of the text: `line.starts_with("GET")`, `line[..3] == "GET"`, `out.extend("\r\n")`,
    `when method { "GET" { .. } _ { .. } }`. Like a letter for a `u8`, that only counts for text that is written there. The bytes of a
    variable `name` are `name.bytes()`. It costs nothing: the bytes are already in the program.
  - A letter can be asked what it is, as a `char` and as a `u8`: `c.is_digit()` (0 to 9), `c.is_letter()` and `c.is_space()`. For a `char`,
    letters are the ones of all languages (what Unicode calls alphabetic, as in Rust), and white space is what `trim` takes away. For a `u8`,
    only the ones of ASCII count, because `é` has two bytes. `is_letter()` looks at one `char`, and words in some languages also have signs
    that aren't letters. If the program has a trait with a function of the same name for `char` or `u8`, that one is used. Only a program
    that calls `is_letter()` for a `char` has the table of all letters, which takes 3.9 KB.
- **No implicit conversions**: Different widths, signed/unsigned types, and floats never mix silently (`u8 + i32` is a compile error). Use explicit `as` casts (`b as i32`, `count as f64`). Optional `?` types are disallowed directly after `as` so `x as int ? a : b` always parses unambiguously as `(x as int) ? a : b`. From a decimal number to a whole one, `as` cuts off the decimals, NaN gives 0, and a number that doesn't fit gives the nearest limit, as in Rust. On ARM that is a single instruction: clang promises this result from version 14 on (Apple's from 15 on), with `-fno-strict-float-cast-overflow`. With an older clang and on x86-64, the program checks the limits itself. There, clang can then do several numbers of a list at once, which it can't with that flag.
- **Built-in numeric constants**:
  - `.min`, `.max` on every integer and float type (`u8.max`, `i32.min`, `i128.max`, `int.max`, `f32.max`)
  - `.inf`, `-.inf`, `.nan` on `f32` and `f64` / `float`
  - Float helpers: `x.is_nan()`, `x.is_inf()`, `x.is_finite()`
- **Number methods**, which give the type of the number itself:
  - Every number: `x.min(other)`, `x.max(other)`, `x.clamp(low, high)`. `clamp` panics if `low` is above `high`. A `nan` stays a `nan`.
  - Floats and signed integers: `x.abs()`
  - Floats: `x.sqrt()`, `x.floor()`, `x.ceil()`, `x.round()`, `x.trunc()`
- **Constants**: `const SIZE: int = 4 * 1024` is worked out by the compiler. If the result of an integer `+`, `-`, `*`, `/`, `%` or `-x` doesn't fit in the type, that is an error, and so is a shift by a negative number or by as many bits as the type has. This is the same in every build. `200u8 << 1` and `300 as u8` just lose bits. In `N > 5 ? N - 5 : 0`, and with `&&` and `||`, only the part that counts has to fit. Rust has the same rules.
- **The same result everywhere**: `+`, `-`, `*`, `/`, `%` and the number methods give the same result on every processor and in every build. `a * b + c` is always rounded twice, and `-0.0` is smaller than `0.0` in `min` and `max`. One exception is known: on Linux with ARM and clang 14 to 18, in a release build, a loop whose numbers are all known when the program is built can give the other zero. The functions of `std/math` that the system calculates, such as `sin`, `cos`, `exp`, `ln` and `pow`, can differ in the last digit from one system to another, and between a debug and a release build. The same is true in Rust.

### Operators
- Arithmetic: `+`, `-`, `*`, `/`, `%`
  - `%` gives what is left after a division, with the sign of the left side: `-7 % 3` is `-1`, and `-7.5 % 2.0` is `-1.5`. For floats it is always exact, and `x % 0.0` is a `nan`.
- Bitwise: `&`, `|`, `^`, `~` (bitwise NOT), `<<`, `>>`
- Pointers: `&x` (immutable pointer/borrow), `&mut x` (mutable pointer/borrow), `*p` (dereference)
- Assignment: `=`, `+=`, `-=`, `*=`, `/=`, `%=`, `&=`, `|=`, `^=`, `<<=`, `>>=`
- Comparison: `==`, `!=`, `<`, `<=`, `>`, `>=`
  - Value equality (`a == b`, `*pa == *pb`) compares contents. A type can say itself what counts as equal, with `equals` (Section 4).
  - Text compares by its content, and a `str` can be compared with a `&str`: `name == "Ada"`. The same goes for `<`, `<=`, `>` and `>=`.
  - Two `&[T]` compare their items: `xs[..2] == ys[..2]`, and also `&xs == &ys`.
  - Two pointers compare the values that they point at, as in Rust: `&a == &b` gives the same as `a == b`, also for pointers inside a struct, an enum, a list or a map, and in code for many types. `same_place(pa, pb)` asks whether both lead to the same place in memory.
- Boolean: `&&`, `||`, `!`
- Ternary: `cond ? then_expr : else_expr` (right-associative; both branches must match type; short-circuiting)
- Range: `0..5` leaves out its end (`0, 1, 2, 3, 4`), and `0..=5` has it. Both work in a `for`, in an index such as `xs[1..=3]` and in an arm of a `when`. Between two letters only `..=` is allowed, because in `'0'..'9'` the `9` would be missing without a word.

---

## 3. Data Types

### Structs
Plain value types constructed with `Name(...)`, so `{ ... }` is reserved for blocks.

```kraken
struct User {
    name: str
    age: int
}

let alice = User(name: str("Alice"), age: 25)
```

### Tagged Enums and Exhaustive `when`
Enums attach typed fields to each variant. `when` checks at compile time that every variant is handled.

```kraken
enum Shape {
    Circle(r: float)
    Rect(w: float, h: float)
}

fn describe(s: &Shape) -> &str {
    when s {
        Circle(r) {
            return "circle"
        }
        Rect(w, h) {
            return "rectangle"
        }
    }
}
```

An arm can have several values, with `|` between them:

```kraken
let size = when n {
    0 { "none" }
    1 | 2 | 3 { "few" }
    _ { "many" }
}
let id = when event {
    Opened(n) | Closed(n) { n }
    Idle { 0 }
}
```

An arm can also be a constant, or one of another file such as `keys.LEFT`:

```kraken
const LEFT: i32 = 80

when key {
    LEFT { move(-1) }
    keys.SPACE | 13 { drop() }
    _ {}
}
```

An arm can be a range, for whole numbers and letters:

```kraken
let kind = when byte {
    '0'..='9' { "digit" }
    'a'..='z' | 'A'..='Z' | '_' { "letter" }
    _ { "something else" }
}
let what = when status {
    200..300 { "fine" }
    404 { "not found" }
    400..=499 { "their mistake" }
    _ { "our mistake" }
}
```

- The first arm that fits counts, so `404` can come before `400..=499`. An arm that never runs, because the ones before it have all of its values, is an error. So is a range without a value in it, such as `9..=0`.
- Each end is a value or a constant, but not one of C, whose value the compiler doesn't have here.
- If the arms have every value of the type, there is no `_` to write: `0..=127 { .. } 128..=255 { .. }` for a `u8`. If only a few are missing, the message names them.
- In C, a range is two comparisons in the order of the arms, and single values that follow each other are a `switch`. `case 48 ... 57` was up to 7 times slower: with comparisons, clang can look at many bytes of a list at once.

The name has to be a constant that exists. A wrong name is an error, and never a new variable that takes every value. Over an enum, a name is a variant of it.

A `when` over text takes a `str` as well as a `&str`. It only reads the text, so there is no `&` to write, and the variable can be used afterwards:

```kraken
when args[1] {
    "show" { show() }
    "add" | "new" { add() }
    _ { help() }
}
```

- It works for numbers, text, characters, `bool` and enums, also with a line break around the `|`.
- **Pointers and optionals make no difference to the arms.** They are compared with the value itself, so `5 { .. }` works for an `int`, a `&int`, an `int?` and a `&int?`, and `"Ada" { .. }` for a `str?`. `none { .. }` is there if the value is `none`. `true`, `false` and `none` are all there is for a `bool?`.
- If one side names a field, every side needs the same names with the same types.
- The same value can't be there twice, and `_` stands alone, because it matches everything.

### Automatic Recursive Types (No `Box[T]` Needed)
Recursive structs and enums work directly without manual pointer wrappers:

```kraken
struct Node {
    value: int
    next: Node?
}

enum Expr {
    Num(int)
    Add(Expr, Expr)
}

struct Tree {
    value: int
    kids: [Tree]
}
```

- **Uniform boxing by type**:
  - Whenever a type `T` is part of an inline recursive cycle (such as `Node` via `Node?`, `MutA`/`MutB` via `MutA?`, or `PairArr` via `[PairArr?; 2]`), `T?` is stored everywhere as a single nullable owned heap pointer (`T*`, where `NULL` means `none`) — in locals, fields, lists, maps, arrays, and behind `&`.
  - When a type only recurses through a heap container (`Tree { kids: [Tree] }` or `MNode { next: [int: MNode] }`), `Tree?` stays inline with no extra pointer indirection. `&Node?` also stays a plain non-owning nullable reference.
  - Recursive enum payloads (such as `Add(Expr, Expr)` or a mutual `Wrapper` payload reaching the enum's inline cycle) are stored behind owned heap pointers automatically.
- **Compile-time validity checks**:
  - Direct unboxed inline cycles with no optional or enum boundary (`struct Bad { x: Bad }`, `struct A { b: B }; struct B { a: A }`, `struct N { xs: [N; 2] }`) are rejected as infinite size.
  - Recursive types with no constructible base case (`enum Loop { Wrap(Loop) }`, `struct A { e: E }; enum E { X(A) }`) are rejected at compile time.
- **Stack-safe operations**: Dropping, `.copy()`, and `==` on recursive types run iteratively (never exhausting the C call stack, even on structures nested 1,000,000+ levels deep across `T?`, enum payloads, `[T]`, `[K: T]`, or mixed mutual cycles). `==` short-circuits at the first mismatch.

### Collections and Data-Oriented Layout
- **Lists**: Type is `[T]`. Dynamic, growable sequence stored on the heap (`{ T* data; size_t len; size_t cap; }`).
  ```kraken
  let mut nums = [1, 2, 3]
  let mut users: [User] = []
  ```

  | Method | What it does |
  | --- | --- |
  | `xs.push(item)`, `xs.pop() -> T?` | Adds an item at the end, or takes the last one. |
  | `xs.insert(i, item)` | Puts an item at position `i` and moves the ones after it up. `i` can be `xs.len()`. A bigger one stops the program, like `xs[i]`. |
  | `xs.remove(i) -> T?` | Takes the item at position `i` out and moves the ones after it down. `none` if there is no such item. |
  | `xs.append(others)` | Moves all items of the list `others` to the end of `xs`. |
  | `xs.extend(&others)` | Adds a copy of each item of a `&[T]`, so it also takes a part, such as `others[1..]`. |
  | `xs.truncate(n)` | Keeps the first `n` items. |
  | `xs.remove_range(a, b)` | Removes the items from `a` to just before `b`, and moves the ones after them in one go. A range outside of the list stops the program, as in `xs[a..b]`. |
  | `xs.clear()` | Removes all items. |
  | `xs.reserve(n)` | Gets memory for `n` more items at once, so that adding them doesn't move the list again. This is only for speed: the list and its length stay the same. `n` can have any integer type, and 0 or less does nothing. Texts have it too, for `n` more bytes, and maps for `n` more entries. |
  | `xs.reverse()`, `xs.swap(i, j)` | Turns the order around, or swaps two items. |
  | `xs.contains(item)`, `xs.index_of(item) -> usize?` | Whether an item is there, and the position of the first one. They also work on a `[T; N]` and a `&[T]`. |

  Bytes, so a `[u8]`, a `[u8; N]` and a `&[u8]`, have some methods of text too. They work the same as there, but give bytes:

  | Method | What it gives |
  | :--- | :--- |
  | `b.contains("GET")`, `b.index_of("\r\n") -> usize?` | The same as above for several bytes. The argument decides: `b.index_of(',')` looks for one byte. |
  | `b.starts_with(bytes)`, `b.ends_with(bytes)` | `bool` |
  | `b.split(separator) -> [&[u8]]`, `b.lines() -> [&[u8]]` | All parts, without copying the bytes. A loop over them, `.len()` and `[i]` make no list. |
  | `b.trim() -> &[u8]` | The bytes without white space at both ends. Only that of ASCII counts, because the bytes don't have to be text. |

  Two `&[u8]` can also be compared with `<`, as two texts can.

  - `extend` is checked like `fn extend[T](xs: &mut [T] from others, others: &[T])`, so a list can't be added to itself: write `xs.extend(&xs.copy())`. Items that close by themselves can't be copied, so for those there is only `append`.
  - For items without memory of their own, `extend` and `copy` copy all of them at once. For a list of bytes, `index_of` and `contains` use the fast search of the C library.

- **Fixed-size arrays**: Type is `[T; N]`. Stack-allocated (or stored inline inside structs/enums) with compile-time length `N`, zero heap allocation, and no `.push()` or `.pop()`.
  ```kraken
  let fixed: [int; 3] = [1, 2, 3]
  let mut buf = [0u8; 256]
  ```
  - `[val; N]` repeats a copyable value `N` times (evaluating `val` once). `[a, b, c]` creates `[T; N]` when the expected type is `[T; N]` and stays a dynamic list `[T]` otherwise.
  - The length is a number, or a calculation with constants: `[0; SIZE]`, `[int; SIZE * 2]`, `[u8; sizes.LINE]`. It can use the same things as a `const`, so no function and no `.len()`. Every integer type is allowed, so `const SIZE: int = 16` works. In Rust only `usize` does. `[int; SIZE]` and `[int; 16]` are the same type. A variable can't be a length, and neither can a type parameter, as in `fn f[N](xs: [int; N])`.
  - Auto-copy when `T` is auto-copy (such as `[u8; 16]`), move-only when `T` owns dynamic memory (such as `[str; 2]`). Supports `a[i]`, `a[i] = v`, `.len()`, `.is_empty()`, `.get(i) -> &T?`, `.swap(i, j)`, `.copy()`, `for` loops, `==` / `!=`, and `print(a)`.
  - Because items live inline in the variable's stack slot (not a separate buffer), borrows like `&a[0]` and `a.get(i)` are always bounded by `a`'s own lexical scope. Constant out-of-bounds indices (`a[3]` on `[int; 3]`) and oversized stack arrays are rejected at compile time.
  - A function that only reads takes a `&[T]`, and `&fixed` works for it too. `&mut [T]` always points to a dynamic list, because it can `push`. To change a fixed array, take a `&mut [T; N]`.
- **Parts of lists**: `xs[a..b]` is a `&[T]` with the items from `a` up to `b`, without copying them. `xs[a..]`, `xs[..b]` and `xs[..]` leave out an end.
  ```kraken
  fn sum(xs: &[int]) -> int {
      let mut total = 0
      for x in xs { total += x }
      return total
  }

  let all = [1, 2, 3, 4]
  print(sum(&all), sum(all[1..3]), all[2..])  // 10 5 [3, 4]
  ```
  - It works for a `[T]`, a `[T; N]` and another `&[T]`. The ends can have any integer type. The result is already a pointer, so there is no `&` before it.
  - A `&[T]` is a pointer to the first item and a length. Making one costs nothing, and a loop over it is as fast as over the list.
  - The list stays borrowed for as long as the part is in use, so it can't grow or change in between.
  - The branches of `?`, `if` and `when` can point at different things, if one type fits all of them: `let w: &[int] = found ? &fixed : list[1..]`, or a `&mut T` in one branch and a `&T` in the other.
  - A part can only be read. There is no `&mut xs[a..b]` for now.
  - A range outside the list stops the program: `kraken panic: list part out of bounds: 2..9, len 4`. `xs.slice(a, b) -> &[T]?` gives `none` instead.
- **Maps**: Type is `[K: V]`. Open-addressed hash table (`{ Entry* entries; size_t len; size_t cap; size_t left; }`). `src/runtime/map.h` says how it works.
  ```kraken
  let mut ages = ["alice": 30, "bob": 25]
  let mut scores: [&str: int] = [:]
  ```
  - `map.get(key) -> &V?` (or `&str?` when `V` is `str`) returns an optional reference, matching Rust's `HashMap::get`. `print` prints the pointed-to value when given `&T` or `&mut T`.
  - `map.get_or_insert(key, value) -> &mut V` borrows the value of a key, and puts `value` in first if the map doesn't have the key. It searches only once:
    ```kraken
    *counts.get_or_insert(word.copy(), 0) += 1
    groups.get_or_insert(name.copy(), []).push(user)
    ```
    With `str` keys, the copy in `word.copy()` is only made if the key is new. That needs `word` to stay the same until then: in `m.get_or_insert(word.copy(), grow(&mut word))`, the copy comes first, also for a key that is there. So it does in a key with branches, unless every branch only points to a text: `known ? name.copy() : "none"` with `name: str`. A `str` is given away, as in every call: `m.get_or_insert(name, 0)` with `name: str` copies nothing, and `name` is gone afterwards. `value` is always worked out, and it is dropped if the map has the key already. As with every `&mut`, the map can't change while the result is in use.
  - Keys are hashed with random numbers that each run reads from the operating system before `main` starts, so nobody can choose keys that clash. Strings and 128-bit integers use SipHash-1-3. Smaller integers use a cheaper keyed multiply.
  - **Structs, enums, optionals and fixed arrays** are keys by themselves if all of their parts can be one, and compare like `==`. There is nothing to write for it. A `float` can't be a part (NaN isn't equal to itself, and `0.0` and `-0.0` are equal but have different bits), nor can a list, a map, a pointer, a closure, a type that contains itself, or a type with its own `equals`: the map can't know which fields that one looks at, and two equal keys with different hashes would both be in the map. The error names the field.
    - Looking for such a key (`m[key]`, `get`, `contains`, `remove`) gives the map a pointer to it, so nothing is copied or moved, and a `&Point` is enough. The key stays borrowed for the whole statement. `m[key] = value` and `get_or_insert` take the key. If the map already has an equal one, `m[key] = value` keeps the new one and `get_or_insert` the old one, which can only be seen in how much memory a text has reserved.
    - The hash is made of 64-bit words: small fields share a word, and the gaps between fields are never read. One word is hashed like an integer. With 2 to 16 words, each one is multiplied by its own random number of 128 bits, and the upper half of the sum goes on as for an integer (`src/codegen_c/made_keys.rs`). With more, SipHash takes the words. A text is one word, its SipHash. The random numbers are only in programs that have such a key.
  - A loop goes over a map with `for key, value in &map` (Section 6). It reads the hash table from start to end, so **the order is random and changes from run to run**. For entries in order of their keys, use `BTreeMap` from `std/collections`.
  - `map.next_key(&mut at) -> &K?` gives the keys one by one, for an iterator over a map of your own. `at` is a `usize` that starts at 0 and says how far it got. The map is only locked by the keys that are still in use, but if it changes in between, keys can come twice or not at all.
  - For `[str: V]` maps with owned string keys, `contains`, `get`, `remove`, and read/compound-update `m[key]` accept `&str` directly with zero allocation (inserting with `m[key] = val` still takes an owned `str`). When indexing with an owned key variable `m[k]`, `k` is borrowed for the whole statement, so moving `k` on the same line (such as `m[k].push(k)` or `m[k][0] = k`) is rejected — pass `k.copy()` instead.
- **Struct-of-Arrays (`soa [T]`)** *(planned optimization layout)*: Stores struct fields in separate contiguous arrays (`[name, name, ...]`, `[age, age, ...]`) so hot loops over one field maximize CPU cache density and SIMD auto-vectorization. Because fields are stored apart, `soa [User]` cannot produce a normal `&User` pointer; instead it exposes per-field arrays (`users.ages[i]`, `users.names[i]`) and copy-out access (`users.get_copy(i) -> User`).
- **Standard library structures** *(post-core stdlib)*: `Pool[T]`, `Graph[T]`, `Deque[T]`, and `Set[T]`, backed internally by compact index-based contiguous storage (safe, cache-friendly, ideal for cyclic graphs).
- **Bounds checking**:
  - `list[i]`, `arr[i]`, and `s[a..b]` are bounds-checked at runtime and abort cleanly with index and length if out of range (and UTF-8 boundary checked for strings). The compiler eliminates redundant checks when loop bounds are provably safe (for example `for i in 0..list.len()`).
  - Non-panicking checked access: `list.get(i) -> &T?`, `arr.get(i) -> &T?`, `list.slice(a, b) -> &[T]?`, and `s.slice(a, b) -> &str?` return `none` when out of bounds.

### Owned `str` vs Zero-Copy `&str` View
- **`str`**: Owns its UTF-8 bytes and frees them automatically when the owning variable's block ends. Borrows cleanly as `&str` via `&s`.
- **`&str`**: Read-only zero-copy pointer + length into existing UTF-8 bytes (string literals, parts such as `s[0..5]`, `s[0..=4]`, `s[5..]` and `s[..5]`, or `&owned_str`).
- **Safety**: Protected by lexical block-depth tracking (Section 5.3) — a `&str` can never outlive the `str` whose bytes it points into.

### A Text in Quotes Where a `str` Is Needed
A text in quotes works wherever a `str` is needed. There, `"Ada"` means `str("Ada")`, a text of its own. Every other `&str` needs a `.copy()`, so the program shows where it copies and where it gives something away.

```kraken
struct User { name: str, nick: str?, tags: [str] }

fn title(user: &User) -> str {
    if user.tags.is_empty() { return "guest" }
    return user.tags[0].copy()
}

fn main() {
    let line = str("Ada admin editor")
    let mut user = User(name: "Ada", nick: "A", tags: [])
    for word in line.split(" ") { user.tags.push(word.copy()) }
    user.name = user.name[1..].copy()
    let shown = user.nick else "no nickname"
    let ages: [str: int] = ["Ada": 36]
    print(user.name, user.tags, shown, ages) // da ["Ada", "admin", "editor"] A {"Ada": 36}
    print(title(&User(name: "Bo", nick: none, tags: []))) // guest
}
```

- **Where:** arguments, fields, enum values, `let x: str = ..` and other assignments, `return`, `fail`, `push`, the items of a list, the keys and values of a map, the value after `else`, and every branch of `? :`, `if` and `when`. A `str?` and a `T!E` work too, and so does text over several lines (`"""`).
- **Any other `&str` is an error there:** a variable, a parameter, a field, a constant, a part such as `line[1..]`, the result of a call, and `&name`. The error shows the line with `.copy()`, and `kraken lint --fix` writes it. Until 0.6.0, the compiler made this copy without saying so.
- **`.copy()` gives a `str` there** however many pointers lead to the text: `word` can be a `&str`, a `&&str` or a `&mut str`. Where no `str` is needed, a copy of a `&&str` is a `&str`.
- **A `str` is never copied.** `greet(name)` with a `str` gives it away, so using `name` later is an error. `greet(name.copy())` keeps it. `kraken lint` says where a copy isn't needed.
- **Without a type, it stays a `&str`:** `let x = "a"`, `["a", "b"]`, and `id("a")` in `fn id[T](x: T)`. So to change a text later, write `let mut out = str("")` or `let mut out: str = ""`.
- **The other branch or item can decide too.** `known ? "none" : name` is a `str` if `name` is one, and so is `["none", name]` a `[str]`. Formatted text next to one is a new `str` and needs no copy, wherever it stands.
- **Where the text is only read, it needs no copy:** `name == "Ada"`, `ages[word]`, `ages[word] += 1`, `names.contains(word)` and `when &name { "Ada" { .. } }` use the text where it is. Only `names == ["Ada"]` makes the list first. `ages[word.copy()] = 1` needs one, because the key can be new.
- **A text in quotes works as a `&&str` too, and copies nothing:** `line.split(" ").get(0) else "none"`. The text lasts as long as the program.

### A Pointer to a Number Where a Number Is Needed
Where a number, a `bool` or a `char` is needed, a pointer to one is enough. There, `r` means `*r`, and the program is the same as the one with the `*`: reading a number costs no more than reading the pointer.

```kraken
fn next(r: &int) -> int { return r + 1 }

fn above(low: &int) -> fn(int) -> bool { return |x| x > low }

fn main() {
    let ages = ["ada": 36]
    let mut age = ages.get("ada") else 0
    let is_older = above(&age)
    age += 1
    print(age, next(&age), is_older(37), is_older(36)) // 37 38 true false
}
```

- **Where:** arguments, fields, enum values, `let x: int = r` and other assignments, `if let x: int = xs.get(0)`, `return`, the items of a list, the keys and values of a map; both sides of an operator, `-r` and `!r`; the condition of `if`, `while` and `? :`; an index, a range and `r as float`. An `int?` works too. A `&mut int` is only read there, and it stays usable.
- **Next to a number, a pointer to one is a number:** `ages.get("ada") else 0`, `known ? r : 0`, `[r, 0]` and `first(r, 0)` with `fn first[T](a: T, b: T)`. Only a `&mut int` in front of the number needs its `*`, as in `[*n, 0]`: it could be meant to go into the list itself. `[0, n]` works.
- **Where nothing needs a number, it stays a pointer:** `let a = r`, `[r, s]`, `known ? r : s` and `first(r, s)`.
- **`a == b` compares the values** of two pointers anyway. For the place, there is `same_place(a, b)`.
- **To change the number, the `*` has to be written:** `*n += 1` with `n: &mut int`. It shows that something changes which belongs to somebody else.
- **A closure that is kept takes the number along,** as with `*low`. If the number changes later, the closure has the old one.
- **What stays an error:** a `&int?` where an `int?` is needed (write `.copy()`), a `[&int]` for a `[int]`, another type of number (write `r as float`), and a `&` in front of a number: with `fn half(x: int)`, `half(&count)` has one sign too many.
- In generic code, `return a` with `a: &T` and the result `T` is right for a number, and for all other types an error that names the type.

### Text Over Several Lines (`"""`)
```kraken
let page = """
    <p>
      Hello "you"
    </p>
    """                                   // "<p>\n  Hello \"you\"\n</p>"
```

- The text starts on the line after the first `"""`. The closing `"""` is on a line of its own.
- **The spaces and tabs before the closing `"""` are taken off every line.** A line that doesn't start with the same ones is an error, except an empty line.
- The last line break isn't part of the text. For one at the end, leave an empty line there. A line break is always `\n`, also in a file with Windows line ends.
- `"` needs no `\`. All the escapes of short text work, and `\"""` writes three quotes.
- `f"""` works the same way, with values between braces.

### Text Methods
Every method works on a `str`, a `&str`, and pointers to them. Only `push`, `push_str` and `reserve` need a `str` that can change.

| Method | What it gives |
| :--- | :--- |
| `out.push(c: char)`, `out.push_str(text: &str)` | Nothing. They add to the end of `out`. |
| `out.reserve(n)` | Nothing. It gets memory for `n` more bytes at once, which is only for speed. |
| `s.len() -> usize`, `s.is_empty() -> bool` | The length in bytes, and whether that is 0. |
| `s.byte(i) -> u8?` | One byte, or `none` after the end. `i` can have any integer type. |
| `s.slice(a, b) -> &str?` | A part of the text, without copying. |
| `s.trim() -> &str` | The text without the white space at both ends, without copying. White space is what Unicode says, as in Rust, so also a no-break space. |
| `s.lines() -> [&str]`, `s.split(separator: &str) -> [&str]` | All parts, without copying the text. `lines` leaves out each `\n` and one `\r` before it. It also leaves out one `\r` at the very end of the text, where no `\n` follows. |
| `s.contains(text: &str)`, `s.starts_with(text: &str)`, `s.ends_with(text: &str)` | `bool` |
| `s.strip_prefix(text: &str)`, `s.strip_suffix(text: &str)` | `&str?` with the rest of `s`, without copying it. `none` if `s` does not start or end with it |
| `s.find(text: &str) -> usize?` | The byte where `text` first starts, or `none`. It is always safe to cut there. |
| `s.replace(from: &str, to: &str) -> str`, `s.to_lower() -> str`, `s.to_upper() -> str` | New text. The last two only change `a` to `z` and `A` to `Z`. |
| `s.parse_int() -> int?`, `s.parse_float() -> float?` | The number, or `none`. All of the text has to be the number: no spaces, no `_`. `parse_float` also gives `none` for `inf`, for `nan` and for a number that is too large, such as `1e400`, so a number from outside never becomes NaN or infinity unnoticed. |
| `s.bytes() -> &[u8]` | The bytes of the text, without copying them. |
| `str.from_utf8(bytes: &[u8]) -> str?` | New text with a copy of these bytes, or `none` if they aren't valid UTF-8. |
| `str.from_utf8(bytes: [u8]) -> str fails [u8]` | The same for a list that is given away. Its memory becomes the text, without a copy, and if the bytes aren't valid UTF-8, the error is the list. The type of the argument decides which of the two it is. The text can keep room that the list had for more, but less than 1 KB, never more than the text is long, and none if its block had at most 512 bytes. |
| `char.from(n: u32) -> char?` | The character with that number, or `none` if there isn't one (0xD800 to 0xDFFF, and above 0x10FFFF). |

```kraken
let mut out = str("")
for name in "ada,grace".split(",") {
    out.push_str(&name[0..1].to_upper())
    out.push_str(name[1..name.len()])
    out.push('.')
}
print(out)                                // Ada.Grace.
let port = "8080".parse_int() else 80     // 8080
let at = "a=1".find("=") else 0           // 1
```

- **The check for valid UTF-8** first looks whether a text is ASCII, 8 to 64 bytes at a time. If it isn't, it checks 16 bytes at a time with the tables of Keiser and Lemire (2020). Up to 64 bytes it does that without a loop: most texts are short and each has another length, and a loop that ends after another number of turns each time costs more than the check itself. It only answers yes or no, not where the mistake is. On ARM and x86-64, the processor has an instruction for the tables. An x86-64 processor without it, from before about 2006, checks one character after the other.
- **They follow the rules for declared functions.** `s.split(",")` is checked like `fn split(&self, separator: &str) -> [&str]`, so the parts keep `s` locked, but not the separator.
- **`split` and `lines` only make a list if somebody needs it.** `for part in s.split(",")`, `s.split(",").len()`, `s.split(",")[1]` and a variable that is only used in one `for` go from part to part and take no memory. For `parts[1]` and `parts[2]`, keep the list in a variable: each `s.split(",")[i]` starts at the front.
- **Bytes point into the text:** `s.bytes()` keeps `s` locked, like any other pointer to it. So wherever a rule asks what a `&[u8]` or a `&u8` can point at, the answer includes text: `fn tail(s: &str) -> &[u8]` borrows from `s`.
- **Text can point into bytes:** `bytes.text() -> &str?` is the other way round, for a `[u8]`, a `[u8; N]` or a part of one. It copies nothing, keeps the bytes locked, and gives `none` if they aren't valid UTF-8. So a `&str` can point into a list of bytes: `fn pick(a: &[u8], b: &str) -> &str` borrows from both, and a method that gives a `&str` borrows from the `[u8]` in its struct, too. If the result only comes from one of them, the signature says so with `from b` or `from self.text`. When a borrow like that is in the way, the error message names the `from` that would help.
- **Text can't be added to itself:** `out.push_str(&out)` and `out.push_str(out[0..3])` are errors, because `out` can move to a larger place in memory while it grows. Write `out.push_str(&out.copy())`.
- **Empty text is found at once:** `"abc".contains("")` is `true`, and `"abc".find("")` is 0. `split("")` gives the whole text as one part, and `replace("", x)` changes nothing.

### Formatted Text (`f"..."`)
Text that starts with `f"` holds values between braces. It makes a new `str`:

```kraken
let name = str("Ada")
let line = f"{name} is {36 + 1}"          // "Ada is 37"
let json = f"{{\"port\": {port}}}"        // `{{` and `}}` are the braces themselves
log(f"listening on {port}")               // for a parameter that is a `&str`
```

- **Any expression** can go between the braces, on the same line: `{user.name}`, `{total(&xs)}`, `{try read()}`. A ternary too: `{n == 1 ? "file" : "files"}`.
- **Every value can be shown,** and a pointer to it, exactly as `print` writes it: `User(name: "Ada", age: 36)`, `[1, 2]`. Texts and characters have quotes when they are inside of something else. A type can have a text of its own (Section "An own text for a type"). Only an optional is an error, because it needs its `else` first: `{port else 80}`.
- **The values are only read,** from left to right, so `name` still has its value afterwards. As in `print`, a later value can't change an earlier one: `f"{s} {change(&mut s)}"` is refused.
- **As an argument for a `&str`,** `log(f"...")` is short for `log(&f"...")`. The text is freed at the end of the statement, so a function can't return it as a `&str`, and `let s: &str = f"..."` is an error. Write `let s = f"..."`.
- **Behind a text that is there already,** use `out.push_str(f"{name},")`. That writes the values right into `out` and makes no text in between.
- Plain `"..."` stays plain: braces mean nothing in it.

### Optionals (`T?` and `none`)
There is no global `null`. Optionality is always explicit with a trailing `?`:
- `User?` — either a `User` or `none`
- `&Node?` — either an immutable pointer to `Node` or `none`
- `&mut Node?` — either a mutable pointer to `Node` or `none`
- `&(Node?)` — an immutable pointer to an optional `Node` (parentheses disambiguate)

The compiler rejects accessing fields or values on `T?` until `none` is handled via `else`:

```kraken
let maybe: User? = find_user(42)

// maybe.name               <-- compile error: `maybe` could be `none`

let user = maybe else {
    return
}
print(user.name)            // safe: `user` has type `User`

let label = find_name(42) else "anonymous"
```

`else` and `when` also work on a pointer to an optional. With `o: &(User?)`, `o else { return }` gives a `&User`, and a copy for types such as `int`. A `&mut (User?)` gives a `&User` too. For a `&mut User`, write `&mut *o else { return }`.

`o.is_some()` and `o.is_none()` read an optional, and `o.take()` moves the value out and leaves `none` behind. They also work through pointers: with `p: &mut (User?)`, write `p.take()`. A `take()` through a `&` is an error.

**Zero-cost layout**: Because a valid `&T`, `&mut T`, or boxed recursive `T*` can never be memory address `0`, the compiler stores `none` as `NULL` inside the same 8-byte pointer (null-pointer optimization, identical to Rust's `Option<&T>` / `Option<Box<T>>`).

---

## 4. Functions and Error Handling

### Function Signatures
Return types follow `->`. Functions returning `void` omit `->`. The built-in types come with methods of their own: `.copy()`, `.len()`, `.is_empty()`, `.get()`, `.contains()`, `.take()`, and those of lists, maps and text (Section 3).

The built-in functions are `print`, `str`, `read_file`, `char.from`, `str.from_utf8`, `assert` and `replace` (Section 5.1). An `assert` or `replace` that you declare or import yourself is used instead of the built-in one.

```kraken
fn add(a: int, b: int) -> int {
    return a + b
}

fn log(msg: &str) {
    print(msg)
}
```

### Default Values (`port: int = 8080`)
A parameter and a field of a struct can have a default value. Who leaves it out gets it, as if it had been written there:

```kraken
struct Options {
    port: int = 8080
    host: str
    tags: [str] = []
}

fn connect(host: &str, port: int = 8080, tls: bool = false) -> str {
    return f"{host}:{port} {tls}"
}

fn main() {
    print(connect("a.org"), connect("a.org", 443), connect("a.org", tls: true))
    print(Options(host: "a.org"), Options(1, "b.org"))
}
```

- **It costs nothing.** The compiler writes the value into the call, so the program is the same as with all values written.
- **What it can be:** a number, a text, a `bool`, a `char`, `none`, a named constant, `-` and sums of these; a list, a map, a variant of an enum and a struct made of them, also with a `&` in front for a parameter. The only call is `HOST.copy()`, for a constant text where a `str` is needed. Another one, such as `= now()`, would hide work and errors. Neither can another parameter: use `limit: int? = none`, and `let limit = limit else size * 2` in the function.
- **A new one each time:** `tags: [str] = ["new"]` makes a list for every call and every struct. Changing one changes no other.
- **The order:** in a function, the parameters with a default stand at the end, and in a struct they can stand anywhere. Names never change the order of the arguments, so who leaves one out names all after it: `connect("a.org", true)` stays an error.
- **Names in a default value** belong to the module of the function or the struct, so a private constant works for every caller. A private field with a default can still only be set by its own module, so nobody else can make the struct.
- **The value is checked where it is written,** also if nobody uses it. A default decides no type: `x: T = 1` is an error, and `other: T? = none` and `all: [T] = []` are right.
- **None for** a `&mut` parameter, because nobody could see what changes, and for closures, `main`, functions and structs of C, and the values of a variant.
- **A trait has the default,** and an `impl` can't write another one. Otherwise the meaning of a call would depend on the type.
- **A function as a value has none:** `let f = connect` is a `fn(&str, int, bool) -> str`, and `f("a.org")` is an error.
- **JSON:** a value in the text always wins, and a missing field gets its default. If `fields()` says something else about a missing field, that counts: with `OmitEmpty` it is empty, and with `OmitNone` it is `none`. With `limit: int? = 10`, a `null` in the text is `none`, and only a missing one is 10. Writing doesn't look at default values: every field is written.

### Methods
Functions can be written inside a `struct` or `enum`, after its fields or variants. Only the functions of a trait can also go into an `impl`, outside of the type (see Traits below).

```kraken
struct Counter {
    name: str
    count: int

    fn new(name: str) -> Counter { return Counter(name: name, count: 0) }

    fn is_empty(&self) -> bool { return self.count == 0 }

    fn add(&mut self, by: int) { self.count += by }

    fn finish(self) { print(self.name, "ended at", self.count) }
}

fn main() {
    let mut visits = Counter.new(str("visits"))
    visits.add(3)
    print(visits.is_empty(), visits.count)
    visits.finish()
}
```

- The first parameter says how the method uses the value: `&self` reads it, `&mut self` changes it, and `self` takes ownership of it. These are the same three choices as for any other parameter (Section 5.2).
- `visits.add(3)` borrows `visits` by itself, so there is no `(&mut visits).add(3)`. A `&mut self` method needs a `let mut` variable or a `&mut` pointer.
- A function without `self` belongs to the type and is called on its name: `Counter.new(...)`.
- Methods work on any place of that type: a variable, a field (`app.visits.add(1)`), a list item (`all[0].add(1)`), or a pointer.
- `self` and `from` are ordinary names everywhere else, so they are not keywords.
- A method can have the same name as a field. It can't be called `copy`, because every type has a built-in `.copy()`. A function in an enum can't have the same name as one of its variants.

### Equality for Your Own Types (`equals`)

`==` compares every field. A type can have its own rule instead:

```kraken
struct Deque[T] {
    items: [T]
    start: usize

    fn equals(&self, other: &Deque[T]) -> bool {
        if self.len() != other.len() { return false }
        for i in 0..self.len() {
            if self.at(i) != other.at(i) { return false }
        }
        return true
    }
}
```

- **`a == b` calls `equals`, and `a != b` gives the opposite.** So does every comparison with such a value inside: `[Deque[int]]`, `Deque[int]?`, maps, arrays, structs, enums, and `*a == *b` in generic code.
- **The signature is always `fn equals(&self, other: &Type) -> bool`.** It doesn't need a `pub`, because `==` works everywhere.
- **`equals` gets pointers to the two values themselves,** not to copies. So `same_place(self, other)` is a quick way to see that both are the same value. `self == other` would call `equals` again, so it is an error there.
- **`*self == *other` inside `equals` is an error,** because it would call `equals` again and never end.
- **It is only compiled if the program uses it.** A `Deque[fn(int)]` is fine as long as nothing compares it.

### Traits (`trait` and `impl`)

A trait is a list of functions that different types can have, each with its own code:

```kraken
trait Shape {
    fn area(&self) -> float
    fn grow(&mut self, by: float)
}

struct Circle { r: float }

impl Shape for Circle {
    fn area(&self) -> float { return 3.14 * self.r * self.r }

    fn grow(&mut self, by: float) { self.r *= by }
}

impl Shape for float {
    fn area(&self) -> float { return *self * *self }

    fn grow(&mut self, by: float) { *self *= by }
}

fn main() {
    let mut c = Circle(r: 2.0)
    c.grow(2.0)
    print(c.area(), 3.0.area(), Shape.area(&c))
}
```

- **A call costs the same as any other method call.** Which `area` it is, is known when the program is built.
- **An `impl` always stands outside of the type**, in any file. The type can be from another module or built in: a struct, an enum, a number, `bool`, `char` or `str`. For a generic type it is for all versions: `impl Shape for Pair[T]`, and not for `Pair[int]` alone. Lists, maps, optionals and pointers can't have one.
- **Only one for each pair.** Two `impl Shape for Circle` are an error, wherever they are in the program. `int` and `i64` are the same type, and so are `float` and `f64`.
- **What the type already has counts.** If `Circle` has a function `area` with the same signature, `impl Shape for Circle {}` is enough. Writing `area` again in the `impl` is an error then.
- **The parameters have the names from the trait,** because a call can use them: `shape.grow(by: 3)`. If the `impl` calls it `m`, or has two of them the other way round, that is an error at the `impl`. A parameter that nothing uses can be called `_by`, and the call still says `by: 3`. This is so for every function.
- **The signature has to be the same:** `&self`, `&mut self` or `self`, the types, `fails`, and what a result can point into. An `impl` can borrow or store less than the trait says, but not more, because whoever calls it only sees the trait: with `fn put(&mut self, x: &str)` in the trait, no `impl` can keep `x`. If one should, the trait says so with `fn put(&mut self from x, x: &str)`.
- **The trait has to be in the file of the call**, declared in the module or imported. Otherwise the error says which import is missing. So a new `impl` somewhere else never changes what a call means. Importing its whole module is enough too: after `import "shapes"`, the functions of all traits in it can be called. If that module gets another trait later, a call can become ambiguous, which is an error, but it never means another function without one.
- **An `impl` sees what its own module sees.** It can't use the private fields of a type from another module. Its functions are as public as the trait, so they are written without `pub`.
- **If two traits give a type the same function**, `value.area()` is an error. `Shape.area(&value)` says which one is meant. This also works if the type has another function with that name: a function that is written in the type itself always comes first, and so does everything that the language gives to its own types: methods such as `len` on a `str`, constants such as `int.max`, and `char.from`. `Way.Near(3)` is always the variant `Near`, and `way.Near()` is the function of the trait.
- `trait` and `impl` are only words of the language where a declaration can start. Everywhere else, they are ordinary names.

#### `Self`, and functions with a body

`Self` is the type that an `impl` is for. A trait can take or give one, and a function without `self` is called on the type:

```kraken
trait Record {
    fn parse(line: &str) -> Self fails str

    fn is_before(&self, other: &Self) -> bool

    fn later(self, other: Self) -> Self {
        if self.is_before(&other) { return other }
        return self
    }
}

struct Entry { day: int }

impl Record for Entry {
    fn parse(line: &str) -> Self fails str {
        let day = line.parse_int() else { fail f"not a day: {line}" }
        return Self(day: day)
    }

    fn is_before(&self, other: &Self) -> bool { return self.day < other.day }
}

fn latest[T: Record](first: T, lines: &[str]) -> T fails str {
    let mut found = first
    for line in lines { found = found.later(try T.parse(line)) }
    return found
}
```

- **A function with a body in the trait is there for every type that doesn't write its own.** The rules for what a type already has stay the same: a function in the `impl` counts first, then one with the same signature in the type itself, then the one in the trait.
- **It can only use what the trait has,** like generic code with the limit `[Self: Record]`. A field, `+`, or `Self(..)` is an error in the trait, also if no type has it. It is compiled only for the types that use it, and calls the functions of that type directly.
- **In an `impl`, `Self` is just a short name for its type.** `Self(day: 1)`, `Self.parse(..)` and `Self.Red` work too. Outside of a trait and an `impl` it stands for nothing.
- **A `Self` that a function gives holds no pointer to what it was made from,** unless the trait says so. With `fn parse(line: &str) -> Self`, the line can go away afterwards, whatever type it is. So an `impl` for a type that keeps a part of the line is an error. If types should be able to do that, the trait says `-> Self from line`. Pointers that were in another `Self` before, as in `fn merge(self, other: Self) -> Self`, need no `from`.
- **`T.fields()` with `T: Codable` is an error,** because a type also has `Codable` without an `impl`, and then it has no such function.
- **Functions in a trait can have type parameters:** `fn write_to[W: Sink](&self, out: &mut W)`. In an `impl` they can have other names, and fewer limits, but no other ones. The limits of the trait also count for a function of an `impl` that doesn't repeat them, so a call that doesn't fit them is an error (E0277 in Rust).

#### Limits (`[T: Shape]`)

A limit says which trait a type parameter must have, and then generic code can use its functions:

```kraken
fn total[T: Shape](shapes: &[T]) -> float {
    let mut sum = 0.0
    for shape in shapes { sum += shape.area() }
    return sum
}

struct Sorted[T: Shape + Named] { items: [T] }

impl Shape for Pair[T: Shape] {
    fn area(&self) -> float { return self.a.area() + self.b.area() }

    fn grow(&mut self, by: float) { self.a.grow(by) }
}
```

- **A limit costs nothing at run time.** Each version of `total` calls the function of its type directly, as without a limit.
- **The error is at the call.** `total(&["a"])` says that `&str` doesn't have the trait `Shape`, and points to the limit. Nobody has to read the code of `total`.
- **With a limit, `T` has the functions of its traits and nothing else.** A field, `+` or a function that no trait has is an error in the generic code itself, also if nobody calls it. What works for every type still works: moving, borrowing, storing, `==`, `.copy()` and printing. Such a `T` can't be the key of a map yet, because no trait says that.
- **The limit goes along into functions without one.** `fn plus[U](u: U) -> U { return u + u }` can be called with a number. In `fn f[T: Shape](x: T) -> T`, the call `plus(x)` is an error, because `Shape` has no `+`. `area_of(x)` is right if `area_of` only uses `area`. So a `T: Shape` can go into a `Deque` and through `sort_by`, but not into a `Set` or through `sort`.
- **`T: Codable`** is for every type that JSON can read and write, also without an `impl`. Only with this limit can `json.stringify` and `json.parse` be used for a `T` that has limits.
- **Without a limit nothing changes.** `fn larger[T](a: T, b: T) -> T` can use anything, and each type that it is called with has to have it. If a type has its own `name` and another one from an `impl`, `x.name()` is the own one there. A function with `T: Named` can't lead such a type into it, because the same `x.name()` would mean two things then: that call is an error, and `Named.name(x)` or a limit in the helper says which one is meant. The same goes for a field `name` that holds a function, for a `name` of another trait, and for `string`, which every type has.
- **The function always comes from the trait.** If `T` has the limit `Shape`, then `x.area()` is the one from `impl Shape`, even if the type has another function `area`, and `x.len()` is the one from the trait for a `str` too.
- **Several traits** go with a `+`. If two of them have the same function, `Shape.area(x)` says which one is meant.
- **As a function value,** `T.area` or `Circle.area` is the one of that type. `Shape.area` works too, where the type of the function is known: with `f: fn(&Circle) -> float`, `apply(Shape.area)` means the one of `Circle`. So both functions can be written if a type has its own `area` as well.
- **A pointer doesn't have the traits of its value.** `total(&[&circle])` is an error, because its `T` would be `&Circle`.
- **`impl Shape for Pair[T: Shape]`** gives the trait only to a `Pair` of types that have it. A `Pair[str]` can still be used for everything else.

#### An own text for a type (`impl Debug`)

`print(x)` and `f"{x}"` show the name of a type and its fields. An `impl Debug` changes that, and every file knows this trait without an import:

```kraken
struct Point { x: int, y: int }

impl Debug for Point {
    fn string(&self) -> str { return f"{self.x}/{self.y}" }
}

struct Line { from_: Point, to: Point }

fn main() {
    let p = Point(x: 1, y: 2)
    print(p, f"at {p}", [p.copy()])                       // 1/2 at 1/2 [1/2]
    print(Line(from_: p.copy(), to: Point(x: 3, y: 4)))   // Line(from_: 1/2, to: 3/4)
    print(p.string().len(), 5.string())                   // 3 5
}
```

- **It counts wherever the value is shown:** in a list, a map, an optional, a field of another type, and in generic code.
- **No text is made in between.** The parts of `return f"..."` go right into the text that `print` or `f"..."` is making. This also works behind an `if`, `when`, or a ternary. If a `string` makes its text in another way, such as with `push_str`, that text is made first and then copied. Large values are printed in pieces, so a list with a million values is never in memory as a text. If a `string` crashes in the middle of a `print`, everything before it is printed, and then a line break. A line below that size isn't shown at all.
- **Every type has `string()`,** also without an `impl`: `x.string()` is the same text as `f"{x}"`. An optional doesn't, like in `f"..."`. A function `string` that a type has without an `impl` has nothing to do with `print`.
- **`T: Debug`** is for every type. A `T` with other limits can be printed too, as every value can.
- **Numbers, `bool`, `char`, texts, lists and maps** can't have an own `impl Debug`: `` `int` already has the trait `Debug` ``.
- **Showing `self` in its own `string` is an error,** because it would call itself forever. A tree that shows its kids is fine. One that is deeper than the stack ends with the message `stack overflow`, like every function that calls itself too often.
- **`Set` shows `{1, 2}`,** `Deque` shows `[1, 2]`, and `BTreeMap` shows `{1: "a", 2: "b"}`. A `Mutex` shows `Mutex(..)` and doesn't wait for its lock, and a `Shared` shows its value.

Left for later: type parameters on a trait, and traits for `==`, `<`, map keys and loops.

### Where a Borrow Comes From (`from`)
When a function returns a borrow, the caller has to know what it points into, so that those values stay locked and alive. Kraken assumes the safest answer unless the signature says more:

| Function | The result may borrow from |
| :--- | :--- |
| A function without `self` | every parameter that could hold such a borrow |
| A method | `self` |
| Either one with `from a, b` | only `a` and `b` |

```kraken
// Without `from names`, `key` would stay locked for as long as the result is used.
fn pick(names: &[str], key: &str) -> &str from names {
    for name in names {
        if name == key { return name }
    }
    return "none"
}

fn main() {
    let names = [str("Ada"), str("Alan")]
    let mut key = str("Alan")
    let found = pick(&names, &key)
    key = str("someone else")
    print(found, key)
}
```

- `from` works after `->` and after `fails`: `-> &str from text fails &str from path`.
- It can name one field: `-> &str from p.text`. Only that field stays locked. This is what lets a token outlive the parser that made it, if `p.text` is itself a `&str`.
- The compiler checks the function body, so a `from` that leaves something out is an error, with the full list to write.
- String literals and other constants never need a `from`.

**Values moved out of a `&mut`.** A function with a `&mut` can move values out of the data behind it. Such a value doesn't point into that data, so the data isn't locked:

```kraken
struct Pair { view: &str, owned: str }

struct Queue {
    items: [Pair]
    name: str

    fn next(&mut self) -> Pair? { return self.items.pop() }

    fn header(&mut self) -> Pair from self.name { return Pair(view: &self.name, owned: str("new")) }
}

fn main() {
    let text = str("text")
    let mut queue = Queue(items: [Pair(view: &text, owned: str("x"))], name: str("q"))
    let first = queue.next() else { return }
    queue.items.push(Pair(view: "b", owned: str("y")))     // `queue` is free, though `first` is still in use
    print(first.view, first.owned)
}
```

- The signature decides this. `&mut self` leads to a list of `Pair`s, so a `Pair` in the result was moved out of it. That goes for a type inside the data: in a field, a list, a map, an optional or an enum. It also goes for `fails`, and for what a function stores in another `&mut` parameter.
- The value still has the pointers it already had. Here `text` stays locked while `first` is in use.
- The function can't break this. If it returns a new `Pair` that points into `self`, that is an error. A `from` with the exact field allows it, as in `header`, and then that field stays locked.
- Any other pointer can point into the data, so `-> &str` and `-> &Pair` lock it as before. With a `&` parameter nothing can be moved out, so there nothing changes.
- In a generic function, a type parameter counts as a type of its own. `fn remove(&mut self) -> V?` in a `Map[K, V]` that holds `V`s moves it out, whatever `V` is.

**Storing a borrow.** A function that saves a borrow in one of its `&mut` parameters must say so on that parameter:

```kraken
struct Words {
    all: [&str]

    fn add(&mut self from text, text: &str) { self.all.push(text) }
}

fn collect(out: &mut [&str] from text, text: &str) {
    for line in text.lines() { out.push(line) }
}

fn main() {
    let text = str("one\ntwo")
    let mut lines: [&str] = []
    collect(&mut lines, &text)
    let mut words = Words(all: [])
    words.add(&text)
    print(lines.len(), words.all.len())
}
```

After `collect(&mut lines, &text)`, `text` is locked for as long as `lines` is used. Without `from text`, `out.push(line)` is a compile error. A function that only stores copies (`out.push(line.copy())` into a `[str]`) needs no `from`.

### Generics (`[T]`)
A struct, enum or function can leave a type open. The open types go in square brackets after the name, and the same brackets fill them in.

```kraken
struct Stack[T] {
    items: [T]

    fn new() -> Stack[T] { return Stack(items: []) }

    fn push(&mut self from v, v: T) { self.items.push(v) }

    fn top(&self) -> &T? {
        if self.items.is_empty() { return none }
        return &self.items[self.items.len() - 1]
    }
}

fn count[T](xs: &[T], wanted: &T) -> int {
    let mut n = 0
    for x in xs {
        if *x == *wanted { n += 1 }
    }
    return n
}

fn main() {
    let mut names = Stack[str].new()
    names.push(str("Ada"))
    names.push(str("Alan"))
    let top = names.top() else { return }
    print(top, count(&[1, 2, 1], &1))
}
```

- **Working out the types.** Kraken uses the arguments first, then the type the result is expected to have, then literals: `Stack(items: [1, 2])`, `let s: Stack[str] = Stack.new()`. When none of these decide it, write the type: `Stack[int].new()`, `make[int]()`, `box.with[str](x)`, `Tree[int].Empty`. The expected type also counts for a call before `try` or `else`: `let xs: [int] = load(path) else { return }`.
- **Defaults.** A function can say what a type parameter is if nothing else decides it: `fn parse[T = Json](text: &str) -> T fails ParseError`. A default can't use another type parameter, and a struct or an enum has none.
- **Methods** can use the type's own `T`, and can add type parameters of their own: `fn with[U](self, u: U) -> Pair[T, U] from self, u`.
- **Names.** A type parameter can't have the name of a type, or repeat one from the type around it.
- **What `T` can do.** Without a limit such as `[T: Shape]` (see Traits), the body can use anything on a `T`, such as `<`, `+` or `T.max`, and each type that is used has to support it. If one doesn't, the error points at that line and says which type and which call led there.
- **Unused code is checked too.** Mistakes that are wrong for every type show up even if nobody calls the function.

**`from` in generic code.** `T` could be a borrow, such as `&str`. So a function that stores or returns a `T` needs the same `from` as one that stores or returns a `&str`. For types that hold no borrow, the `from` has no effect: pushing an `int` doesn't lock anything.

**Items come as pointers.** In generic code, a `for` loop, `when` or `else` that reads borrowed data gives a `&T` when the item's type depends on a type parameter, even for `int`. Write `*x` to use the value. This way the code means the same thing for every type. Outside generic code nothing changes: a loop over a `&[int]` still gives an `int`.

**Text.** `*x` works on a `&str` as well, and reads it as a `str`. So `*a == *b` and `*a < *b` work when `T` is `str` or `&str`. For an owned copy, write `x.copy()`.

### Function Values
A function can be stored and passed like any other value. Its type is written like its signature, without the name:

```kraken
struct Route {
    path: str
    handler: fn(&Request) -> str
}

fn home(r: &Request) -> str { return f"home {r.path}" }

fn apply(f: fn(int) -> int, n: int) -> int { return f(n) }

fn double(n: int) -> int { return n * 2 }

fn main() {
    let route = Route(path: str("/"), handler: home)
    print(route.handler(&Request(path: str("/"))))

    let all = [double, double]
    print(apply(double, 4), all[1](5))
}
```

- **The type.** `fn(int, &str) -> bool fails str`. The parameters can have names, which don't change the type. `?`, `fails` and `from` belong to the nearest function type, so an optional function is `(fn(int) -> int)?`.
- **What can be a value:** a function, `shapes.area` from another module, `User.new`, and a method. `User.is_empty` is a `fn(&User) -> bool`. A generic function needs its types: `first[int]`, or just `first` where the expected type decides. Built-in functions, enum variants and `main` can only be called. One that brings variables along is a [closure](#closures-that-are-kept).
- **It is copied like a number** and holds no borrow. Functions can't be compared with `==`. `print` and formatted text show `<fn>`.
- **Calling.** Every expression that gives a function can be called: `f(2)`, `handlers[i](&req)`, `route.handler(&req)`, `pick("x")(2)`. The arguments have no names. The function is read before the arguments. An optional one has to be unwrapped first.
- **Names.** If a type has a method and a field with the same name, `r.name(...)` calls the method and `let f = r.name` reads the field. A variable hides a function with the same name, also in a call.

**`from` in a function type.** Without `from`, the result can borrow from every parameter, as in a signature. To say less, name the parameters: `fn(names: &[str], key: &str) -> &str from names`. What a function stores in a `&mut` parameter has to be written too: `fn(out: &mut [&str] from s, s: &str)`.

The rule for values moved out of a `&mut` goes for function types as well, so a function that returns `-> Pair from q.name` doesn't fit in a `fn(&mut Queue) -> Pair`.

A function can be used where its parameters and results are the same, and it borrows and stores no more than the type says. This only goes for the function itself. A `[fn(...)]` or a `&mut (fn(...))` needs exactly the same type, because a list that is filled through one type could otherwise be called through another.

### Closures (`|x| x + n`)
A closure is a function without a name, written right where it is needed. It can use the variables around it.

```kraken
fn sum(xs: &[int], f: &fn(int) -> int) -> int {
    let mut total = 0
    for x in xs { total += f(x) }
    return total
}

fn each(xs: &[int], f: &mut fn(int)) { for x in xs { f(x) } }

fn main() {
    let xs = [1, 2, 3]
    let k = 10
    print(sum(&xs, |x| x * k))

    let mut large: [int] = []
    each(&xs, |x| {
        if x < 2 { return }
        large.push(x * k)
    })
    print(large)
}
```

- **The form.** `|x| x * 2`, `|a, b| a + b`, `|| count(&text)`, or a block: `|x| { ... return x }`. A block gives its value with `return`, or as its last line. `return` only ends this one call of the closure. `break` and `continue` can't leave it.
- **The types** come from the function that is called. `|x: int|` is allowed, and has to be the same type. In a call of a generic function, the other arguments are read first, and what the closure gives can decide the rest: `conv(&names, |n| n.len())` with `f: &fn(&T) -> R` finds `R`.
- **The function that takes the closure says what it may do**, in its signature:

| Parameter | What it is |
| --- | --- |
| `f: &fn(int) -> bool` | A closure that is used during the call. It can only read the variables around it. |
| `f: &mut fn(int)` | The same, and it can change them. |
| `f: fn(int) -> bool` | A function value that can be kept: a function with a name, or a closure that owns what it uses (next part). |

  There is no word like `move`, and no list of the variables.
- **Borrows.** A closure points at the variables that it uses, for as long as the call takes, as if they were arguments: `&x` for what it only reads, `&mut x` for what it changes. So `each(&xs, |x| xs.push(x))` is refused. After the call, they are free again. Only the field that is used is borrowed, not the whole struct.
- **Everything outside has to be there when the closure is made.** A closure can't give a variable from outside away, because it can run more than once. It can't fill one that was given away before, either. A closure in a lock can (see below).
- **What it gives** can point at the variables outside, and these stay borrowed for as long as the result is used. It can't point at the closure's own variables. What the parameters point at can only be put outside if the signature says so.
- **A function with a name fits, too:** `sum(&xs, double)`. So does a `&f` of a variable that holds a function. `&fn` fits where a `&mut fn` is needed, but not the other way round. A pointer to a variable that holds a function is written with parentheses: `&(fn(int) -> int)`, or `&mut (fn(int) -> int)` to put another function in there.
- **Errors.** `try` and `fail` work if the type says so: `f: &fn(&str) -> int fails str`.
- **Closures in closures** work. What the inner one changes, the outer one changes as well, so it needs a `&mut fn`, too.
- **Passing it on.** A function can give its `f` to another function. It can't be put into a field or a list: that takes a `fn(..)` without the `&`.
- **In a lock.** `update`, `update_with`, `with_lock` and `with_lock_with` of a `Mutex` take a `&mut fn(&mut T)`, and run it exactly once. So a closure that is written right into the call can also give away what is outside: `m.update(|users| users.push(user))`. `user` moves into the closure, and is gone after the call, also if the closure only gives it away in one of its branches. Nothing that points into the locked value can get out, because another task can change that value after the lock: not as the result, and not in a variable outside.

**What it costs.** Nothing is copied, and no memory is requested. A closure is a small struct on the stack with one pointer for each variable that it uses. The compiler writes a version of the called function for each closure that it gets, so the calls in there are direct and often disappear. This stops if the versions of one function get too large, or are nested more than four deep. Then the closure is called through a pointer.

### Closures that are kept
Where a `fn(int) -> int` is wanted, without a `&`, a closure is a function value like any other. It can be in a variable, a field, a list or a map, be given back by a function, and go to another task.

```kraken
struct Button { name: str, pressed: fn(&str) -> str }

fn adder(n: int) -> (fn(int) -> int) { return |x| x + n }

fn main() {
    let add = adder(3)
    let twice = |x: int| x * 2
    print(add(1), twice(4))                          // 4 8

    let title = f"Notes {1}"
    let button = Button(name: "save", pressed: |by| f"{title}, saved by {by}")
    print(button.pressed("Ada"))                     // Notes 1, saved by Ada
}
```

- **It owns what it uses.** `title` moves into the closure, as into a function that takes a `str`. Using it afterwards is an error that shows both lines. If only `user.name` is used, only that field moves. The whole value moves if its type has a `close`. Numbers, `bool`, functions and texts of the program are copied.
- **It can't take a pointer along,** because it can be there longer than what the pointer points at. `str(text)` or a `.copy()` before the closure makes a value of its own. C pointers can't go in either: a function value can go to another task. This is the same rule as for `sync.shared(x)`.
- **It can only read what it owns,** because all copies of the closure share that. A closure that counts takes a `Mutex`: `let count = sync.mutex(0)`. It can't give anything away, and its result can't point into what it owns.
- **Types.** They come from the place that the closure goes into. In `let twice = |x: int| x * 2` nothing says them, so the parameters need theirs. The result never does.
- **It can't call itself.** That takes a function with a name.
- **It closes what it owns** when the last copy is gone. If it owns a `Shared` or a `Mutex` that it is in itself, that never happens, as with an `Arc` in Rust.

**What it costs.** A closure without variables is an ordinary function. One with variables is a block of memory with a counter, its code and the variables, and the function value is the address of that block. A copy adds one to the counter. The counter only has to work for several tasks at once if the program starts some.

A `fn(int) -> int` always has 8 bytes. The compiler sees the whole program, so it knows which function types a closure with variables goes into. Values of these types say in their top bit whether they are a function or a closure: a call looks at that bit first, which is one instruction. No address of a program has this bit, because x86-64 and arm64 keep the upper half of all addresses for the kernel. All other function types are plain addresses, and cost nothing more.

A closure that never leaves its function has no block and no counter. In `let large = |u: &User| u.age > least; users.filter(large)`, `large` is only passed to something that calls it, so it costs the same as `users.filter(|u| u.age > least)`, as in Rust. It gets a block if it goes into a list, a field, a result, a task or a parameter `fn(..)`, if its variable gets another value, or if it owns two or more values that have to be closed. And where a function always gives the same closure, as `adder` does, `add(1)` calls it directly.

While a closure runs, something else could take it out of its place: `app.handler(&mut app)` can put another function into `app.handler`. Where an argument makes that possible, the call is an owner of its own, so the closure is there until it ends.

### Lists with closures (`filter`, `map`, `find`, `any`, `all`, `count`, `retain`, `sort_by`)
```kraken
struct User { name: str, age: int }

fn main() {
    let users = [User(name: "Ada", age: 36), User(name: "Bo", age: 9), User(name: "Cy", age: 51)]
    let adults = users.filter(|u| u.age > 17)
    print(adults.len(), adults[0].name)
    print(users.map(|u| u.name.len()))
    if let first = users.find(|u| u.name.starts_with("C")) { print(first.name) }
    print(users.any(|u| u.age > 50), users.all(|u| u.age > 17), users.count(|u| u.age > 17))
    for name in users.filter(|u| u.age > 17).map(|u| &u.name) { print(name) }

    let mut team = users
    team.sort_by(|a, b| a.age < b.age)
    team.retain(|u| u.age > 17)
    print(team.len(), team[0].name)
}
```

| Method | What it gives |
| --- | --- |
| `xs.filter(f)` | A list with the items that `f` says yes to: `[&User]`, or `[int]` for types that are copied. |
| `xs.map(f)` | A list with what `f` gives for each item. |
| `xs.find(f)` | The first item that `f` says yes to, or `none`. |
| `xs.any(f)`, `xs.all(f)` | A `bool`. They stop as soon as it is clear. |
| `xs.count(f)` | How many items `f` says yes to. |
| `xs.retain(f)` | Nothing. The list itself keeps the items that `f` says yes to, and the others close at once. |
| `xs.sort_by(f)` | Nothing. The list or array itself is sorted: `f` says whether its first item comes before its second one. |

- They work with `[T]`, `&[T]`, a part of a list and `[T; N]`. The closure gets what a `for` loop would get: a copy of a number, and a `&User` of a struct.
- **One after the other.** In `users.filter(..).map(..)`, each item goes through both closures before the next one starts, as in Rust. This makes one list. With a `for` loop, `.len()`, `any`, `all`, `count` or `find` at the end, it makes none.
- **Borrows.** The list, and everything that the closures use, stays borrowed until the last item. What `filter` and `find` give points into the list. So `load().filter(..)` is refused if the list from `load()` would be gone by then, but `load().map(|u| u.age)` works: it gives new values.
- **`sort_by` keeps the order of equal items**, as in Rust. If `f` contradicts itself, such as `|a, b| true`, the order can be any, but each item stays in the list once.
- The closures can change variables outside, such as a counter.
- **`try` doesn't work in these closures yet.** Write the loop for that.
- They are a loop in the compiled program, and cost the same as one written by hand. `retain` and `sort_by` are written out for each closure, so no call goes through a pointer.

### Errors (`fails`, `fail`, `else`, `try`)
Functions that can fail declare `fails ErrorType`. Success paths use plain `return` (no `Ok(...)` wrapper). Error paths use `fail`.

```kraken
fn area(s: &Shape) -> float fails &str {
    when s {
        Circle(r) {
            if r < 0.0 || r > 1000.0 {
                fail "invalid radius"
            }
            return 3.14159 * r * r
        }
        Rect(w, h) {
            return w * h
        }
    }
}
```

Three ways to handle a call that can fail:
1. **Handle inline.** The block leaves with `return`, `fail`, `break` or `continue`, or its last line is the value:
   ```kraken
   let a = area(&s) else err {
       print("error:", err)
       return
   }
   let b = area(&s) else err {
       print("error:", err)
       0.0
   }
   save(&s) else err { print("not saved:", err) }
   ```
2. **Fallback value**:
   ```kraken
   let c = area(&s) else 0.0
   ```
3. **Propagate upward** (inside a function whose signature also `fails`):
   ```kraken
   let d = try area(&s)
   ```

**A block after `else` that goes on:**

- **It is like an `if` with two branches.** The last line is the value, with the same type as the call gives. If nobody needs a value,
  as in `save(&s) else err { .. }` alone on a line, or at the end of a closure, the block doesn't have to give one.
- **It has to name the error.** `save() else { }` is refused: write `else err { .. }`, or `else _ {}` if the error doesn't matter. So a
  program shows each place that drops an error, and nobody has to search for them. This is only for `fails`. After a `T?` there is
  no error to name, and `else 0.0` needs no name either, because the value that comes in its place stands right there.
- **The error ends with the block.** `else err { err }` moves it out, for a `fails str`. A pointer to it can't get out.
- **After it, both ways count.** The value can point at everything that one of the two ways points at. What the block or the call moved
  is gone, unless it got a new value on the way.
- **`T? fails E`** can do both in one line: `let n = find() else err { print(err); none } else 5`.
- **In front of a block,** `if load() else { 0 } == 0 { .. }` compares the result, as `let` does. `if a else b { .. }` is the value `b`, so
  an error with a name needs parentheses there: `if (load() else err { print(err); 0 }) == 0 { .. }`. They can be left out if the
  block comes right after the first one: `for x in load() else err { print(err); [] } { .. }`.
- `kraken lint` suggests `else 0` for `else _ { 0 }`.

It costs no more than an `if` with a value: the C code is the one of a `match` in Rust. Only a large struct as the value, such as one of 4 KB, takes longer than there, as in an `if`, because a function first fills its large variables with zeros.

#### `try` with another type of error

If the function fails with the same type, `try` gives the error on as it is. Otherwise there are two ways, and nothing has to be written at the `try`:

```kraken
import "std/json"
import "std/toml"

fn load(text: &str) -> [int] fails str {
    return try json.parse(text)              // fails with: [1]: expected a number, found true (line 1, column 5)
}

enum AppError {
    Json(json.ParseError)
    Toml(toml.ParseError)
}

impl From[json.ParseError] for AppError {
    fn from(error: json.ParseError) -> Self { return AppError.Json(error) }
}

impl From[toml.ParseError] for AppError {
    fn from(error: toml.ParseError) -> Self { return AppError.Toml(error) }
}

fn start(data: &str, settings: &str) -> [int] fails AppError {
    let _ = try toml.parse(settings)         // AppError.Toml
    return try json.parse(data)              // AppError.Json
}
```

- **In a function with `fails str`, `try` takes a `&str` and every error whose type has an `impl Debug`,** and fails with the text that `print` shows for it. All errors of the library have one. A type without one is refused, because its text would be something like `Late(minutes: 5)`: the message says which `impl` to write, and `else err { fail f"{err}" }` takes that text anyway.
- **In a function with an own type of error, `impl From[X] for AppError` says how it is made out of an `X`.** This is the only trait that a type can have several times, once for each type in the brackets. `X` can also be `&str`, `str` or `int`. An `int` and an `i64` are the same type.
- **There is no chain.** An error that can become a `B`, which can become a `C`, doesn't become a `C`.
- **It costs nothing while nothing fails.** The code for the good way is the same as with one type of error. The code that turns an error into its text is there once for each type, and not at each `try`.
- **`AppError.from(error)` can be called too,** such as in an `else err { ... }` that also prints the error. The type of the argument says which one it is.
- **In generic code,** `fn load[E: From[ParseError]](..) -> int fails E` lets the caller say what the error becomes. With a limit such as `E: Debug`, a `try` in a function with `fails str` is an error, because every type has that one.
- **What `from` gives back can't point into the error.** An `impl From[&str]` has to make a text of its own with `str(error)`.
- `From` can't be written for `str`, numbers, lists and so on, and not for the type itself. An own trait can't have type parameters yet.

**`main` can fail with text:** `fn main() fails str`. The program then writes `error: ` and the text to the error output, and ends with code 1. So `main` can use `try`, too.

**`os.exit(code)` ends the program,** so it can stand where a `return` would: `let n = load() else err { os.eprint(&err); os.exit(2) }`.

**Combining `T?` with `fails E`**: When a function returns both (`fn find_user(id: int) -> User? fails &str`), `fails` always unwraps first (`try` or `else err { ... }`), producing `User?`, and then `else` unwraps `none`. The compiler rejects a bare `else fallback` directly on `T? fails E` so a real error cannot be mistaken for `none`:

```kraken
let maybe = try find_user(42)          // unwraps `fails &str` -> `User?`
let user = maybe else default_user     // unwraps `User?` -> `User`
```

**Performance**: `fails` is not exception unwinding. It compiles to a compact stack tagged union `{ bool ok; union { T value; E error; }; }`, matching the speed and layout of Rust's `Result<T, E>`.

### Panics

Some mistakes can't be handled in a sensible way where they happen. The code stops there, and this is a panic. The message says what went wrong, where, and which functions led there:

```
kraken panic: list index out of bounds: index 5, len 2
  --> src/main.kr:14:9
     in total
     called by receipt at src/main.kr:21:12
     called by main at src/main.kr:30:5
```

- **What can panic:** an index or a range outside its list, array or text, `m[key]` with a key that isn't in the map, `insert` and `swap` outside the list, a division by zero, `clamp` with `low` above `high`, and a failed `assert`. With `--debug`, an integer `+`, `-`, `*` or `-x` whose result doesn't fit panics too, and so does a shift by a negative number or by as many bits as the type has. With `--release` the result wraps, and `x << 8` is `x << 0` for a `u8`.
- **The place** is the index, the operator, the range, the condition of the `assert` or the name of the method, so it is clear which one it was on a line with several. In a project, the name of the file starts from the folder of the project. A file of the standard library starts with `std/`.
- **The functions** are listed in debug and in release, without a flag or a variable to set. The list ends with `main`, or with the function that the task began with. If more than 32 calls led there, the ones in the middle are only counted, and a call that repeats itself is one line with `(500 times)`.
  - In release, a function can be missing if the call was the last thing that it did. `clang` can then jump to the other function, and nothing remembers the way. That never happens to a call of a function in the standard library that is written in C, such as `task.wait()`, unless it is called through a variable: a panic in there has no place of its own, so the first line is the one of the call.
  - A `close` that runs by itself at the end of a block is not a call in the source, so that line has no place.
  - The list needs no memory, so it also works if there is none left or if the stack is full.
  - In release, a line can have no place, or it is only `...`. `clang` can make one call out of two that are the same, and then nobody knows which of them it was. With `...`, they were in different functions, and one or more can be missing there. `...` also stands where the program doesn't know a call at all. Two panics never become one, so the first line always has its function and its place.
  - While nothing panics, it costs no time. The program has a table with the places of the calls and about 3 KB of code to read it.
- **Before the message**, everything that the program has printed comes out.
- **In a task** (`sync.spawn`, `sync.spawn_os` or `park`), only that task ends. Everything it owns closes, from the innermost function outwards. All other tasks go on. This is safe, because no other task can reach what the task owns. `wait_all` counts the task as ended. If another task waits for its result with `task.wait()`, there is none, so that is a panic too.
- **The whole program ends**, and nothing closes, if the panic is in `main` outside of any task and of `catch_panic`, while the task holds a `Mutex`, or in a `close` that runs by itself. The same happens if there is no memory left or the stack is full. The value in a `Mutex` could be half changed, and a list could be half closed.
- **To go on after a panic**, run it with `sync.catch_panic(|| ..) -> R?`, or with `sync.catch_panic(f, value)`. It gives the result, or `none` after a panic. Without a result, it gives a `bool` instead: `true` if there was no panic. Everything that the function owned closes, as in a task. A closure can use what is around it but not change it, and the value can't have a `&mut` in it, because what is behind it could be half changed. `std/http` answers with `500` in this way.
- **The exit code** isn't 0 if there was any panic, also if the program went on to its end. In a `test`, a panic that `sync.catch_panic` catches doesn't count, so `assert(!sync.catch_panic(|| check(-1)))` tests that `check` has one. It counts if only the library catches it, such as `std/http` in the function of a visitor, or if it is in a task that the test started.
- **It costs almost nothing.** A check has only the address of its place, and only a check that fails uses it. In a program that starts tasks, the code that closes everything after a panic is beside the normal code and only runs then.
- Where the mistake is expected, use a form that gives `none` instead: `xs.get(i)`, `m.get(key)`, `s.slice(a, b)`, `xs.slice(a, b)` or `a.checked_add(b)`.

### JSON (`std/json`)

`json.parse` reads text into the type that is expected, and `json.stringify` writes a value. A struct needs no code for it:

```kraken
import "std/json"

struct Team { name: str, users: [User] }

struct User { user_id: int, name: str, role: str? }

fn main() {
    let text = "{\"name\": \"Core\", \"users\": [{\"user_id\": 7, \"name\": \"Ada\"}]}"
    let team: Team = json.parse(text) else err {
        print(err.to_text())
        return
    }
    print(team.users[0].role else "guest")
    print(json.stringify(&team))
}
```

- **Which types.** Structs, enums, lists, maps, arrays, optionals, text, `char`, `bool`, every number and `Json`, in any combination, and `Set`, `Deque` and `BTreeMap` from `std/collections`. The key of a map is a `str` or a whole number. A type that has no JSON is an error when compiling, and the error names the field: functions, `Mutex`, C pointers and `T??`. A `&str` or another pointer can be written, but not read.
- **Without a type**, as in `let value = json.parse(text) else { return }`, the result is a `Json`, which can hold everything.
- **`none` for any mistake.** In a function that gives a `User?`, that is `return json.parse(text) else { return none }`. A plain `else` never comes after an optional of a call that can fail, so the type here is `User`, and `null` is a mistake too. After `try` or `else err`, the type is `User?`, and `null` gives `none`. That is also so for a `Json?`; it used to be a `Json` with `null` in it.
- **Reading is strict.** Names have to be the same to the letter. A field that is missing is an error, unless it has a default value or its type is a `T?`. Without a default, that one is `none` then, and so is `null`. The same name twice is an error, also in a map. Members that the struct doesn't have are skipped, but they have to be right JSON too. `7.0` is a whole number, and `7.5` isn't. A number that doesn't fit in the type is an error.
- **A mistake** gives a `ParseError` with the place: `users[3].age: expected a number, found "x" (line 1, column 84)`. What a stranger wrote is cut after 40 characters, and control characters are shown as `\u000a`.
- **Writing** puts the fields in the order of the struct. An empty optional is `null`, and so are `nan` and infinite numbers. The members of a map can come in another order in each run. Sorting them would cost two to three times the work. A `BTreeMap` is the way to a fixed order: its members are written in the order of the keys. `json.pretty` writes the same over several lines.
- **Private fields.** JSON shows and sets every field. So it only works where the program could also write `User(..)` itself, or in a generic function that is called from there. A private field that `fields()` names is open to every module (see below).
- **Levels.** Text can have at most 128 arrays and objects inside each other. A struct that contains itself can be written up to 5,000 levels deep; more is a panic.
- **What it costs.** The compiler writes a function for each type that is read or written, so nothing about the type has to be found out while the program runs. Types that never become JSON add nothing.

**Enums.** If none of the variants has values, the enum is a text. As soon as one has values, every variant is an object with `type`:

```kraken
import "std/json"

enum Light { Red, Green }

enum Shape {
    Circle(r: float)
    Num(int)
    Pair(int, str)
    Empty
}

fn main() {
    let all = [Shape.Circle(r: 1.5), Shape.Num(5), Shape.Pair(1, str("a")), Shape.Empty]
    print(json.stringify(&all), json.stringify(&Light.Red))
}
```

| In the program | In JSON |
|---|---|
| `Light.Red` | `"Red"` |
| `Shape.Circle(r: 1.5)` | `{"type":"Circle","r":1.5}` |
| `Shape.Num(5)` | `{"type":"Num","value":5}` |
| `Shape.Pair(1, str("a"))` | `{"type":"Pair","value":[1,"a"]}` |
| `Shape.Empty` | `{"type":"Empty"}` |

- **Reading takes both forms for every enum.** `"Red"` is the same as `{"type":"Red"}`. So a program can still read what it stored before a variant got its first value.
- **`type` can stand anywhere** in the object. `stringify` writes it first, and then it is read in one go. Anywhere else, reading looks for it first, which takes about half as long again.
- **Everything else is as in a struct**: a missing value is only right for a `T?`, other members are skipped, and the same name twice is an error. So is a name that no variant has: `shapes[2].type: expected `Circle`, `Num`, `Pair` or `Empty`, found "Line"`.
- **Another name for a variant** goes into `fields()`, as for a struct (see below): `"Circle": [Field.Name("circle")]`. A variant can't have the other flags, and the values inside of one always have their own names.
- **A value called `type`** can't be in a variant, because that name is taken. The error comes when the program is compiled. For any other form, such as `kind` instead of `type`, an enum can have its own `encode` and `decode`.

**Other names, and fields that aren't always written.** An `impl Codable` says what is different, and only for the fields that need it:

```kraken
import { Codable, Field } from "std/json"

struct Member { id: int, name: str, password: str?, nick: str?, tags: [str] }

impl Codable for Member {
    fn fields() -> [&str: [Field]] {
        return [
            "id": [Field.Name("user_id")],
            "password": [Field.Omit],
            "nick": [Field.OmitNone],
            "tags": [Field.OmitEmpty],
        ]
    }
}
```

A new `Member` with a password, but without a nick and tags, is written as `{"user_id":7,"name":"Ada"}`.

| Flag | Writing | Reading |
|---|---|---|
| `Name("user_id")` | The name in JSON | The same name, and not the one of the field |
| `Omit` | Never written | As every other field |
| `OmitNone` | Left out if it is `none` | As every other field |
| `OmitEmpty` | Left out if it is `none`, or an empty text, list, map, `Set`, `Deque` or `BTreeMap` | If it is missing, it is empty |

- **The compiler reads the list**, so it has to be written out in one `return`, without variables and function calls. The program never looks into it: it is as fast as without a list, and `fields()` itself is only in the program if something calls it.
- **0 and `false` are always written.** `OmitEmpty` on a number, a `bool`, an array or another struct is an error, because it would do nothing. So is every other flag without an effect, such as `OmitNone` for a field that isn't optional. Only a `Name` can be the name that the field has already: then the name in JSON stays when somebody renames the field. For a `Json`, `null`, `""`, `[]` and `{}` are empty. A struct of your own can be empty if it has `fn new()` without parameters, which makes an empty one, and `fn is_empty(&self) -> bool`. For a struct of another module, both have to be `pub`.
- **A field with `Omit` can be read**, for example a password that comes from a form. If it isn't optional, it has to be there, so a program can't read its own text again without it. When its value is wrong, the message only says what kind of value was there, never the value: `password: expected text, found a number`.
- **Names.** Two fields can't have the same name in JSON, but they can swap their names. In the editor, a name in the list is the field: renaming the field changes it too, and the name in JSON only changes if there is no `Name`.
- **Private fields.** `fields()` opens the private fields that it names for JSON in every module. `"email": []` is enough for that. A private field that it doesn't name is an error in other modules, so a new field can't get into JSON by accident. Only an `impl` in the module of the struct can name its private fields.

**A type that is something else in JSON** has `encode` and `decode` instead of `fields`. This date is a text such as `"2026-12-26"`:

```kraken
import { Codable } from "std/json"

struct Date { year: int, month: int, day: int }

impl Codable for Date {
    fn encode(&self) -> str { return f"{self.year}-{self.month:02}-{self.day:02}" }

    fn decode(text: &str) -> Date fails str {
        let parts = text.split("-")
        if parts.len() != 3 { fail f"expected a date such as 2026-12-26, found `{text}`" }
        let year = parts[0].parse_int() else { fail str("the year is no number") }
        let month = parts[1].parse_int() else { fail str("the month is no number") }
        let day = parts[2].parse_int() else { fail str("the day is no number") }
        return Date(year: year, month: month, day: day)
    }
}
```

- **They count everywhere**: in a field, a list, a map or an optional. `null` for a `Date?` is `none`, and `decode` isn't called.
- **What `encode` gives** can be anything that has JSON: a text, a number, a list, another struct or a `Json`. It can be a pointer to something in the value, so nothing has to be copied. `decode` takes the value itself, or a `&str` for a text.
- **When `decode` fails**, `json.parse` fails with the place in front: `users[3].born: expected a date such as 2026-12-26, found `soon` (line 1, column 84)`. A `decode` that can't go wrong has no `fails str`. For a field with `Omit`, the message of `decode` isn't shown, because it could have the value in it.
- **Only one direction.** `impl Encodable for Row` with only `encode` is for a type that is never read, and `impl Decodable for Row` with only `decode` for one that is never written. `Codable` is both. As a limit, `T: Encodable` is enough for `json.stringify`, and `T: Decodable` for `json.parse`.
- **A missing field** is only right if the type of the field is a `T?`, also if `decode` could take `none`.
- **No circles.** A type can't be encoded as itself, or as a type that is encoded as the first one or always has one inside, in an array or in a field. Such a text would have no end. A tree whose `encode` gives a list of trees works.
- **Private fields.** An `encode` can give other types of its module with private fields, and JSON writes them in every module. That is only for the types that the module names itself: with `fn encode(&self) -> &T`, the private fields of the type that stands for `T` stay private.
- **`none` in a type that can be `null`.** JSON has one `null`. If `Maybe` gives an `int?`, a `Maybe?` with `none` and one with a `Maybe` of `none` are both `null`, and both are read as `none`.
- **What it costs** is the call of the function, and what the function does. There is no value of a general type in between.

**A type with many values** doesn't need a list only for JSON. `encode` can give a `ListOf` anything that a loop can go over, and `decode` can take `Items`, and put each one in its place as soon as it is read:

```kraken
import { Codable, Items, ListOf } from "std/json"

/// Many words in one text, so they need little memory.
struct Words { text: str, ends: [usize] }

struct WordsIter {
    words: &Words
    at: usize

    fn next(&mut self) -> &str? {
        let end = self.words.ends.get(self.at) else { return none }
        let start = self.at == 0 ? 0usize : self.words.ends[self.at - 1]
        self.at += 1
        return self.words.text[start..*end]
    }
}

impl Codable for Words {
    fn encode(&self) -> ListOf[WordsIter] { return ListOf(WordsIter(words: self, at: 0)) }

    fn decode(items: Items[str]) -> Words {
        let mut words = Words(text: str(""), ends: [])
        for word in items {
            words.text.push_str(&word)
            words.ends.push(words.text.len())
        }
        return words
    }
}
```

- **For an object**, `encode` gives an `ObjectOf` a map, or of something whose `next` gives a struct with a `key` and a `value`. `decode` takes `Members[K, V]`, and each member has a `key` and a `value` too. `members.refuse_twice()` is for a type in which the last name was there before. The key is a text, a whole number, or a type that is a text in JSON, such as the `Date` above.
- **After a mistake in the text**, the loop ends, and `json.parse` fails. What `decode` returns then isn't used. A `decode` that ends before the loop does is right too: the rest of the values only has to be right JSON.
- `Set`, `Deque` and `BTreeMap` do it in the same way. A value that is there twice counts once in a `Set`. The same name twice in a `BTreeMap` is an error, as in every map.

### Channels (`std/sync`)

A channel is a queue between tasks with two ends. What goes into a `Sender[T]` comes out of a `Receiver[T]`, in the same order:

```kraken
import "std/sync"
import { Receiver, Sender } from "std/sync"

fn measure(words: Receiver[str], sizes: Sender[usize]) {
    for word in words { if !sizes.send(word.len()) { return } }
}

fn main() {
    let words = sync.channel[str](8)
    let sizes = sync.channel[usize](8)
    sync.spawn2(measure, words.receiver, sizes.sender)
    for word in ["one", "three"] {
        if !words.sender.send(str(word)) { return }
    }
    words.sender.close()
    for size in sizes.receiver { print(size) }
}
```

- **`sync.channel[T](room)`** gives a `Channel[T]` with the fields `sender` and `receiver`. Each end moves on its own, so a task gets only the one it needs. `share()` makes another end of the same kind. Several tasks can receive from one channel, and each value goes to one of them.
- **`for x in receiver`** is the loop `while true { let x = receiver.recv() else { break } .. }`. It reads the receiver and doesn't take it, so what a `break` leaves is still there, and the receiver can be used after the loop. As a loop over a list, it keeps the receiver borrowed until it ends. A receiver that has no name, as in `for x in work().lines`, belongs to the loop.
- **When the last sender is gone**, also because its task had a panic, the receivers get what is left, and then `recv()` gives `none`. That is how a loop over a channel ends. So close the sender that you don't need any more: a task that waits for the end and has a sender itself waits forever.
- **When the last receiver is gone**, nothing can be sent any more, also by a task that already waits for room. What is still inside closes at once.
- **`send`** waits while there is no room. It gives `false`, and drops the value, if nobody receives any more.
- **`try_send`** doesn't wait, and **`send_timeout`** waits only for some time. Both `fails NotSent[T]`, which is `Full`, `TimedOut` or `NoReceiver`, and `value()` gives the value back. `send_timeout(value, -1)` waits like `send`, and gives the value back too.
- **`recv`** waits for a value and gives a `T?`: its `none` means that nothing can come any more.
- **`try_recv`** doesn't wait, and **`recv_timeout`** waits only for some time. Both `fails NotReceived`, which is `Empty` (only `try_recv`), `TimedOut` (only `recv_timeout`) or `NoSender`. So a loop can go on after a pause and still end. `NoSender` comes only when everything that was sent has been taken out. The reason comes from the same look at the channel as the value, so nothing can come in between.
- `has_ended()` says whether nothing more can come, without taking a value. Once it is `true`, it stays `true`.
- A value in a channel can't have a pointer to something else, as for every value that goes to another task.

### Who loses something when the web server is full (`std/http`)

Answers that visitors read too slowly wait in memory, up to `max_waiting_bytes` for all together. If a new one needs room, somebody who has shown no progress loses theirs, and their connection ends. If that isn't enough, nobody loses anything, and the new one gets a `503`.

The server can't see for sure who reads. The system reports only in steps of up to 1 to 2 MB that there is room for more, so somebody with 40 KB/s can look silent for more than 20 seconds. So before somebody loses an answer, the server asks the system how much of it has arrived (`TcpStream.sending` in `std/net`). If that is 64 KB more than at the last look, their time starts again. This is one question for each visitor who would lose something, and only while the memory is full. It also comes in steps, of up to 100 KB on Linux and 260 KB on a Mac, so somebody who reads much more slowly can still look silent for 10 seconds.

The rule therefore also looks at who fills the memory. Those who do it on purpose, or who leave and come again and again, are new each time and never read. What waits is in 16 groups, each for sizes up to twice as large as the one before. For a new answer:

1. Whoever has shown no progress for 10 seconds can lose something.
2. After 2 seconds, somebody in the group of the new answer can, too.
3. After 2 seconds, somebody in any other group only can if all who are that silent need at least as much memory together as the new ones. New ones are those in the group of the new answer who came less than 2 seconds ago and have never read, and what is missing for the new answer. If silent ones in other groups have lost something for a new one, that part of the new one doesn't count. What silent ones in the group of the new answer have lost does count: otherwise those who come all the time and never read would soon count as nothing.

Those who have been silent for 10 seconds go first, then those who have never read, and then the others. In each step, the group that needs the most is first. The server doesn't look at each visitor for this. It keeps the sums for each group up to date.

So those who fill the memory with many answers of one size don't push out a slow download that needs less than they do together, whether they stay or come again and again. This was measured with a limit of 20 MB, a download of 8 MB, and others with 241 KB who came every 5 to 50 ms and never read: the download stayed with 20 KB a second and more on Linux, and with 45 KB a second and more on a Mac. And silent visitors don't keep others out who read.

**What this can't prevent.**

- Visitors who read less than about 20 KB a second on Linux, or 45 KB a second on a Mac, can look for 10 seconds as if they read nothing. If the memory is full, they can lose an answer then.
- Somebody who fills the memory on purpose can still cut off slow downloads: with several sizes, so that the new ones in each group need less than the download, or by reading 64 KB on each connection, or in one size, while anybody else asks for an answer of another size. Then the 2 seconds count, and in this time the system must show that the download goes on.
- While somebody holds the memory full all the time, more new visitors get a `503` than without this rule. In the measurement for this, 8 to 11 % fewer got their answer.

What `Response.shared_file` sends doesn't count for the limit and can't be lost like this, so it is the right way for large downloads.

### Modules (`import` and `pub`)

A program can be split over files and folders. Each part is a module, and nothing in it is visible outside until it is marked `pub`.

```text
src/
├── main.kr           the program: kraken run src/main.kr
├── shapes.kr         module "shapes"
└── app/users/        module "app/users"
    ├── user.kr
    └── find.kr
```

```kraken
// main.kr
import "shapes"
import { User, find as find_user } from "app/users"

fn main() {
    let c = shapes.Circle(radius: 2.0)
    print(shapes.area(&c))

    let u = User.new(str("Ada"))
    print(u.name, find_user(&[u.copy()], "Ada"))
}
```

```kraken
// app/users/user.kr
pub struct User {
    pub name: str
    visits: int

    pub fn new(name: str) -> User { return User(name: name, visits: 0) }
}
```

**What a module is**
- The folder of the file you run is the top folder. A path in an `import` starts there, wherever the import is written.
- A file directly in the top folder is a module by itself. In every folder below it, all `.kr` files directly inside form one module and see each other's items without an import.
- `math.kr` and a folder `math/` with `.kr` files can't both be there.
- Names of files and folders in a path use letters, digits and `_`, and upper and lower case must match exactly on every computer. `std` is kept for the standard library.
- `kraken check` and the editor also open files without a `main`. They use the nearest folder above the file that has a `main.kr`, and don't look further than a folder with `.git`. If there is none, the file's own folder is the top folder.

**Imports** come first in a file and count for that file only.

| Import | Use it as |
| --- | --- |
| `import "net/http"` | `http.Client` |
| `import "net/http" as web` | `web.Client` |
| `import Client from "net/http"` | `Client` |
| `import Client as Web from "net/http"` | `Web` |
| `import { Client, get as fetch } from "net/http"` | `Client`, `fetch` |

- Structs, enums, traits and functions can be imported. A method or a variant comes with its type. The functions of an `impl` can be called where its trait is imported.
- An import can't have the name of something else in the module, of another import in the file, or of something built in. `as` gives it another name.
- A local variable hides an import with the same name, as it hides a function or a type.
- Modules can't import each other in a circle.

**`pub`** goes before a `struct`, `enum`, `trait`, `fn`, field or method. The variants of a `pub enum` are always visible.
- Outside its module, a private field can't be read, changed, borrowed or named in a `from`, and a struct that has one can't be made with `User(...)`. `==`, `.copy()` and `print` still work.
- A `pub` item can't show a private type in its parameters, result, `fails`, `pub` fields or variants.
- Generic code follows the rules of the module it is written in. If a library function reads `x.name` and `T` is your `User`, then `name` has to be `pub`.

**The top folder** is the nearest one above with a `main.kr`, or the folder of `entry` in the nearest `kraken.toml`. Two limits:
- In a library with neither of them, every file you check is in the top folder, so it doesn't see the other files in its folder.
- A file with its own `fn main` is always a program by itself, with its own folder as the top folder. In an imported module, `main` is an ordinary private function.

---

### What a module or a library can reach (`kraken reach`)

The compiler lists for each module of a program, and for each library, whether it can use files, the network, other programs, C code or environment variables, and where.

- **It goes by names.** Each function and type that names something from the list has it too, through other modules as well. It counts that the code is there, not that it is called, so code can't hide by never being called in a test.
- **Where it begins**: the parts of `std` whose code is in the runtime (`by_runtime` in `src/reach.rs`), each `extern "C"` block, and `sources`, `link` and `frameworks` in `kraken.toml`. A test compares the first with the functions of the system that the C code of the runtime calls. It fails for a function of the system that nobody has looked at.
- **C code can do everything.** So the list only says that there is some, and where: the header in the module with the `extern` block, and that module's name in every other one that uses its `pub` names of C.
- **What the program gives to a library isn't in the library's list**, if the library's code doesn't name it: a closure that reads a file, or an open database behind a trait. It is in the program's list, because the program decides what it gives. But a library that names `sqlite.Db` as the type of a parameter has files in its own list.
- **It costs programs nothing.** The compiler makes the list, and nothing of it is in the program.
- **When it may grow.** If a later Kraken finds more in a library than the one that wrote `kraken.lock`, each project with this library stops until somebody allows it. So for what is there already, the list only grows in a version such as 0.5.0, and not in 0.4.1, and `CHANGELOG.md` says it. The one exception is a hole through which a library reaches something without the question. That is repaired at once, and `CHANGELOG.md` says that too.

### Calling C (`extern "C"`)

```rust
import "std/c"

extern "C" from "sqlite3.h" {
    struct sqlite3
    fn sqlite3_open(path: *u8, db: *mut (*mut sqlite3?)) -> i32
    fn sqlite3_errmsg(db: *mut sqlite3) -> *u8
    fn sqlite3_close(db: *mut sqlite3) -> i32
}

pub struct Database {
    handle: *mut sqlite3

    auto fn close(self) { sqlite3_close(self.handle) }
}

pub fn open(path: &str) -> Database fails str {
    let name = c.text(path) else { fail str("the path has a zero byte in it") }
    let mut handle: *mut sqlite3? = none
    let code = sqlite3_open(&name, &mut handle)
    let db = Database(handle: handle else { fail str("out of memory") })
    if code != 0 { fail c.read_text(sqlite3_errmsg(db.handle)) else str("unknown error") }
    return db
}
```

An `extern "C"` block declares functions, structs and constants of C. Around them, a program normally has a small file like this one, and the rest of the program only sees `open` and `Database`.

| C | Kraken |
| --- | --- |
| `int`, `unsigned int`, `long`, `size_t`, `double`, `_Bool` | `i32`, `u32`, `i64`, `usize`, `f64`, `bool` |
| an `enum` | `i32` or `u32` |
| `const char *`, `const void *` | `*u8` |
| `char *`, `void *` | `*mut u8` |
| `sqlite3 *` | `*mut sqlite3`, or `*mut sqlite3?` if it can be null, where null is `none` |
| `sqlite3 **` | `*mut (*mut sqlite3?)` |

- **The header is always named.** When the program is built, clang compares every declaration with it. A wrong size, sign, name or number of parameters is an error, and the message shows how to write the declaration. `kraken check` doesn't need the header, so it doesn't compare.
- **What C declares only exists in the file that declares it**, unless it is `pub`: `pub fn SDL_Quit()`, and the same for a `struct`, a `union` and a `const`. Then it belongs to its module like everything else: `import "sdl"`, and `sdl.SDL_Quit()` or `sdl.SDL_Event(..)`. The header is still compared only once, in the file with the block.
  - A block can use a struct of another file: `pub fn stat(path: *u8, out: *mut files.stat) -> i32`. clang then also compares the struct with the headers of this file: the size, the place of each field, also in the structs inside of it, and the type of each number and `bool`, and whether a field is a pointer. It doesn't compare what is behind a pointer, and not the names of the structs inside. An `i32` can also be an `unsigned int` there, because an `enum` often is one. If a header here has only the name of the struct, or doesn't know it, there is nothing to compare. Two files can't use structs of each other, because that is an import in a circle.
  - C can have a struct and a function with one name, such as `struct stat` and `stat()`. In Kraken they need two modules.
  - A `pub` struct of C has no private fields, and what is `pub` needs `pub` types: if `SDL_Event` has a field `key: SDL_KeyboardEvent`, both are `pub`.
  - Two modules can declare the same name. They call the same function of C then, but their structs are two types, also if the header is the same.
  - A function or a field of Kraken that is `pub` can have a pointer to a `pub` struct of C, such as `*mut SDL_Window`, and no other C pointer. Often a struct with the pointer in a private field is better, because then nothing outside of the file can use it in a wrong way.
- **A macro that is used like a function** can be declared like one, with the types that fit. It can also be a statement, such as `do { .. } while (0)`. Then it has no result. If there is also a function with that name, Kraken calls the function.
- **Constants have no value here:** `const SQLITE_BUSY: i32`. It comes from the header in every build, also for a macro and for a value of an `enum`. The type can be a number, `bool` or `&str`, and the build stops if the value doesn't fit. Then it's a constant like any other: it can be an arm of a `when` or a number in an array, and costs nothing at run time. Only the length of an array, `[i32; N]`, and the value of another constant can't use it, because `kraken check` needs those and doesn't read the header.
- **`struct sqlite3` has no fields here.** Only C knows what is in it, so a program can only have a pointer to it.
- **A struct with fields** is a value like any other: `struct SDL_FRect { x: f32, y: f32, w: f32, h: f32 }`. A program can make one, read and change its fields, copy it, keep it in a list, and pass it with `&r` or `&mut r`.
  - The fields can be in any order. Their places come from the header in every build, so C and Kraken use the same memory, and nothing is copied. If a name or a type is wrong or a field is missing, the message says what C has.
  - `..` after the last field means that C has more: `struct stat { st_size: i64, .. }`. Then only the fields that the program needs have to be there. A new value needs a `..` as well, and everything without a value is zero: `stat(..)`. The compiler can't know what is in the other fields, so such a value stays in its task, can't be compared with `==`, and `print` shows `..` for the rest.
  - Only clang 16 or a newer one can say which fields a struct has. With an older one, a struct with fields needs a `..`, and the error says this. Constants, functions and structs without fields work there.
  - A field can be a number, a `bool`, a C pointer, an array such as `[u8; 16]`, or another struct of C. A pointer always has a `?`, because C can write null. An `enum` is an `i32`, and a `char` is a `u8`. The names can also be words of Kraken, such as `in` and `when`.
  - Only a pointer that C gave can go into a field, never `&x`: C could use it for longer than the value lives.
  - Whatever number C writes into a `bool`, it is `true` or `false` when Kraken reads it.
  - A C function can also take and give the struct itself: `fn div(a: i32, b: i32) -> div_t`. C gets a copy, so the value stays usable without `.copy()`: `add(ball.at, ball.at)`. Everywhere else it moves like other structs. A function that C calls can only have pointers to structs.
  - Not possible yet, each with an error that says so: bit fields, fields at odd places in a packed struct, functions in fields, arrays without a length, arrays of `bool`, and structs that have to start at a multiple of more than 16. A small C function can read those.
- **A union** has all of its fields in the same place: `union SDL_Event { type: u32, key: SDL_KeyboardEvent, .. }`. A new one gets one field, `SDL_Event(type: 1)`, or is all zero, `SDL_Event(..)`. Reading a field takes the bytes as they are, as in C, and only the program can know which field is in use. So `print` shows only its name, and a pointer to one field holds the whole union.
  - Kraken code can't make a pointer out of a number. If a field with a pointer is in the same place as another field, only C can change that other one, and `&mut` of it isn't possible either. Reading always works.
- **Arguments:** a `&T` fits a `*T`, a `&mut T` fits a `*mut T`, and a `&[T]` or `&[T; 3]` fits as a pointer to its first item. The same borrow rules hold as for any other call, with one difference: after a `&mut xs`, the other arguments can still read `xs`, because C only gets an address. So `memset(&mut xs, 0, xs.len())` works. They can't change it, and `f(&mut xs, &xs)` is refused, because C could then write to what the other pointer reads. For a `&str`, use `c.text`, because C text ends with a zero byte.
- **Null:** if C gives null for a type without a `?`, that is a panic.
- **A `bool` is always `true` or `false`**, also if C uses another number for `true`. After a call, a `&mut bool` that C got is made one of the two. If C got a `&mut` to a list or an array of `bool`, Kraken looks at all its items after each call, because it can't know which ones C has changed. That takes about 10 ns for 1,000 items, and 12 µs for a million. If C only changes one of them, `&mut xs[i]` costs 1 ns. For a very large list where C changes a few, take a `[u8]`. All other types, and lists that C can only read, cost nothing.
- **Kraken can't read through a C pointer.** `std/c` copies: `c.read_text(p) -> str?` for text that ends with a zero byte, `c.read_bytes(p, len) -> [u8]`, `c.read(p) -> T` for a number or a struct with fields, and `c.text(s) -> [u8]?` for the way to C. `c.read(e).kind` costs what `e->kind` costs in C: clang only reads the fields that are used. Two C pointers are equal if they lead to the same place.
- **A value with a C pointer in it stays in its task**, because many C libraries don't allow anything else.
- **What Kraken can't check:** that the C code itself is right, that a pointer in a union is the field that C has filled, that a pointer still leads to something, that `read`, `read_text` and `read_bytes` don't read too far, and that C doesn't keep a pointer to a Kraken value after the call.

The libraries and C files come from `kraken.toml`:

```toml
[c]
link = ["sqlite3"]             # libraries
sources = ["c/helper.c"]       # C and Objective-C files that are built with the program
include = ["vendor/include"]   # folders with headers
folders = ["vendor/lib"]       # folders with libraries
frameworks = ["CoreGraphics"]  # frameworks of macOS
```

A `.m` file is Objective-C. It is built with ARC and with clang's modules, so clang writes into the object file which frameworks it imports, and the linker takes them from there. `frameworks` is only needed for what a `.c` file or an `extern "C"` block uses. The header that Kraken reads has to be C: Objective-C in it goes between `#ifdef __OBJC__` and `#endif`. `main` always runs in the first thread of the program, also after it has waited for a task, as windows need it. On Linux, building a project with a `.m` file or a framework is an error, and `kraken check` works. C++ and Objective-C++ (`.mm`) aren't supported.

A header can also be in the folder of the Kraken file.

**C can call functions of Kraken.** The parameter gets the type of a function, and clang compares it with the header like everything else:

```rust
extern "C" from "stdlib.h" {
    fn atexit(f: fn()) -> i32
    fn qsort(items: *mut i32, count: usize, size: usize, compare: &fn(&i32, &i32) -> i32)
}

fn bye() { print("bye") }

fn main() {
    atexit(bye)
    let mut xs: [i32] = [3, 1, 2]
    qsort(&mut xs, xs.len(), 4, |a, b| *a - *b)
}
```

- **`&fn(..)`** is for a function that C only calls during this call, and on the same thread. **`fn(..)`** is for one that C can keep, and call later or from another thread. The header doesn't say which one it is, so this has to come from the documentation of the C library.
- **What C can get:** the name of a function, or a closure that uses nothing from outside. C only gets an address, and it is always the same one for the same function, so functions such as `SDL_RemoveEventWatch` find it.
- **No function:** if C also takes null, write `fill: (fn(*mut u8, i32))?`. Then a call can give `none`, or a function as before. C headers don't say whether null is allowed, so this comes from the documentation too. It costs nothing: C gets the same address, or null.
- **A closure that uses something** needs a `void *` in C that comes back with every call. In the declaration, `clicked.data` is the one that belongs to `clicked`, and a call leaves it out:

  ```rust
  extern "C" from "window.h" {   // void window_run(void (*clicked)(void *data, int id), void *data);
      fn window_run(clicked: &mut fn(clicked.data, i32), clicked.data)
  }

  fn count_clicks() -> int {
      let mut count = 0
      window_run(|id| { count += 1 })
      return count
  }
  ```

  The rules are the ones for every closure: with `&mut fn(..)` it can change variables, with `&fn(..)` only read them. If C calls one that changes variables again while it still runs, that is a panic. One that only reads can run again, and what is behind a `Mutex` can be changed by it.

  Many functions of C also take no function at all. With a `?`, a call can give `none`, and then C gets a null for both, as in `row: (&mut fn(row.data, i32, *mut (*mut u8?), *mut (*mut u8?)) -> i32)?, row.data` for `sqlite3_exec`. A variable of the type `(&mut fn(..))?` works too.
- **A closure that C keeps** has a type without a `&`. The rules are the ones for every [closure that is kept](#closures-that-are-kept): it takes along what it uses, and can only read that, or change what is in a `Mutex`. `order.free` stands where C takes a function that frees the `void *`. A call leaves it out too:

  ```rust
  extern "C" from "sqlite3.h" {
      struct sqlite3

      fn sqlite3_create_collation_v2(
          db: *mut sqlite3,
          name: *u8,
          encoding: i32,
          order.data,
          order: (fn(order.data, i32, *u8, i32, *u8) -> i32)?,
          order.free,
      ) -> i32
  }
  ```

  C can free the closure on any thread, and also while it runs, for example if a button takes itself away. Then it closes as soon as it is done. For this, the closure has one more owner during each call. Plain Rust doesn't have it, so there a closure that C frees while it runs is used after that. With an `Arc` that is cloned for each call, Rust is protected too, and costs about the same. A closure that only computes doesn't have this owner. Others can't see how far it is: it only works with its own variables and with what C gives it to read. As soon as it prints, opens a file, waits, takes a lock, sends something, starts a task, calls C or gets a `&mut` from C, it has the owner. The compiler has a list of what is harmless, and everything else counts as visible. So C must not free it on one thread while it runs on another. If C did that, it could just as well free it right before the call, as with every `void *`.

  | One call of a kept closure, processor cycles, Mac / Linux | without the owner | Kraken | Rust | Rust with an `Arc` cloned for each call |
  | --- | --- | --- | --- | --- |
  | only computes | 3.3 / 6.1 | 3.3 / 6.1 | 3.4 / 6.1 | 31 / 43 |
  | calls C | 8.3 / 8.1 | 31 / 45 | 5.4 / 8.1 | 30 / 44 |
  | takes a lock | 31 / 54 | 43 / 94 | 28 / 45 | 42 / 85 |
  | takes a lock, in a program with tasks | 61 / 67 | 63 / 103 | 28 / 45 | 42 / 85 |
  | could take a lock, but doesn't | 5.4 / 8.1 | 31 / 47 | 4.3 / 6.1 | 31 / 44 |
  | the same, in a program with tasks | 13 / 15 | 31 / 49 | 4.3 / 6.1 | 31 / 44 |

  Without an `order.free` it is never closed, because only C knows when it is done with it. With the `?`, a call can also give `none`, and then C gets a null for all three.
- **To take a closure back**, keep it in a variable, and give that to both functions of C: `on_event(k)`, and later `remove_event(k)`. C gets the same two addresses, also if only one of the declarations has a `.free`. Written out twice, it is two closures, and the name of a function has another address than a variable that contains this function. C owns the closure once more each time that it gets it as an `fn(..)`. It is closed when the program has let go of it, and C has freed it as often as it got it. So if `remove_event` has no `.free`, which is common, the closure is never closed after that, and its memory stays until the program ends.
- **What C can give:** numbers, `bool`, C pointers, and `&T` or `&mut T`, with a `?` if it can be null. `T` is a number, a `bool`, or a struct with fields or a union of C, such as `&SDL_Event`. Nothing is copied. If C gives null for a type without a `?`, that is a panic. So is the same memory for two parameters if one of them is a `&mut`.
- **A panic ends the whole program**, also in a task, because C can't clean up. `sync.catch_panic` inside of the function catches it before it gets to C. For the same reason, the function can't have `fails`.
- **The function can do everything that others can**, also start tasks and wait for them, on a thread that Kraken didn't start as well. A task that waits in there keeps its thread, because C has to go on in the same one. Another thread runs the other tasks meanwhile. Such a task needs two stacks, its own and the one of the thread: 200 of them take 11 MB on a Mac, and 200 threads in Rust 5 MB. If 256 tasks do that at the same time, the others have to wait, and the program says so.
- **What Kraken can't check here:** that C really calls a `&fn` or a `&mut fn` only during the call and on the same thread, `longjmp` over a Kraken function, and that a thread of C has enough stack. Where C has a `...`, such as in `curl_easy_setopt`, its header says nothing about the type of the function, so that has to come from the documentation too. Everywhere else, a function that can't be compared is refused. A function for `signal` is refused, because almost nothing is allowed in there.

**How it works:** for each Kraken file with such blocks, the compiler writes a C file that includes the headers and has one small function for each declaration. The rest of the program calls those and never includes a header, so names in C can't be in the way. This C file is only compiled again if a declaration or one of the headers changes. A function that nothing calls is compared, but its library isn't needed. For the constants and the fields of structs, clang compiles another small file with one variable for each constant and struct, and the compiler reads the values and places from the result. The generated C of the program has the fields in the same places, and clang checks that again there. The answers stay in the cache until a file changes that clang has read for them. If a header changes during a build, the build stops and says so, because the program and its C functions must have the same numbers and places.

**Functions that take or give a struct itself** are called by their name in C, without the small function, because a struct would be copied once more for that. The generated C declares them with its own struct, and `__asm__("name")` gives the name for the linker. The small function is still compiled, so a wrong declaration is refused as before. In the same run as for the fields, clang says for each of these functions what its exact type is, whether the linker knows it by this name, and whether its code is in the header. The program only calls it directly if every number has exactly the type in C, every struct has only fields that the program knows, and the result is no `bool`. All others go through the small function: macros, code in the header, an `__asm__` name, other ways of passing arguments, `...`, weak functions, functions that C calls, and structs with `..` or a union. There a struct goes in registers if it fits. Which ones depends on the type of each field, so one with parts that the program doesn't know goes as numbers of 8 bytes, and a large one with a pointer.

C may change the copy of a struct that it gets. On x86-64, that copy is always on the stack. On ARM, the function gets the address of a large struct. So the program gives it a variable itself if nothing reads the old value afterwards, as in `draw(turn(ball))` and `ball = turn(ball)`, and no pointer leads to the variable. Otherwise the program makes a copy.

A result is written right into the variable of `let b = turn(a)`. In `a = turn(a)`, and in `let b = turn(a)` with `a = b` at the end of the loop, clang would copy it once more, also in a C program. On x86-64, the address for the result goes to C like a first argument, so the compiler gives it the address of `a`, under the same conditions. On ARM, only clang can write such a call, so this copy stays there. In exchange, `a` itself is the argument. Clang would also split such a struct into its fields and write them back one by one. So the program copies it in pieces of 16 bytes, up to 1,024 bytes on a Mac and up to 512 on Linux. If the program changes a field between two calls, clang does better by itself up to 128 bytes, so then there are no pieces.

Each variable of a C function keeps its own place on the stack until the function ends. A result that only the next step reads, as in `ball = turn(ball)`, `game.ball = turn(game.ball)` or `draw(turn(ball))`, therefore gets a block of its own in the generated C, and so does the copy of a field for such a call. Many such calls in one function then share one place, as in Rust: with eight calls and 512 bytes, one level of a recursion takes 1,056 bytes on a Mac, and 1,056 in Rust.

Two things only matter on x86-64. An argument has to be at a multiple of 8 there. An item with only `f32` or other small numbers can be anywhere, as far as clang knows, so it would copy the item to a better place first. The memory of a list always starts at a multiple of 16, so the compiler tells clang that the item is at a multiple of 8, if the size of the struct is one too. It doesn't do that for a `&[T]`, which can lead to an array in a struct. And the variables with a struct of more than 256 bytes start at a multiple of 64, because clang copies them up to 30% slower to other places. That takes up to 63 bytes of stack for each variable. A list needs no more memory for it.

**What it costs:** fields, `&x` and constants cost nothing. Calls with a struct itself were measured with structs from 16 to 1,600 bytes, in four forms: `v = f(v)`, the same with a field that changes before each call, `items[i] = f(items[i])`, and `let r = f(v)` where `v` stays and one of its fields changes. For 32 bytes on a Mac with ARM, in cycles, Rust first: 3.3 and 3.3 as an argument, 3.3 and 3.3 as a result, 18.6 and 18.6 for `v = f(v)`. On Linux with x86-64, in nanoseconds: 6.6 and 5.9, 1.5 and 1.0, 12.0 and 9.8. On Linux with ARM, `v = f(v)` takes 7.3 and 7.3.

Rust was more than 5% faster in these cases, Rust first:

- On a Mac with 1,024 bytes: 86 and 92 cycles for `v = f(v)`, 128 and 141 for an item of a list.
- On Linux with x86-64 and 200 bytes, if a field changes between two calls: 14.8 and 16.5 ns, or 11.9 and 12.8, depending on the field. With 128 bytes, Rust takes 10.1 or 11.6 ns from one run to the next, and Kraken 11.6.
- On Linux with ARM, for `let r = f(v)` where `v` stays: 4.6 and 5.3 ns with 96 bytes, 10.9 and 12.0 with eight `f32`, 17.6 and 18.7 with sixteen. With 96 bytes, the loop has no more instructions than in Rust, and in a trial in C, other places on the stack didn't make it faster. The reason isn't known.

Structs with `..` or a union still go through the small function, and every other call does too. That takes about 1 cycle more than in Rust on a Mac, and nothing on Linux. In a loop that takes 100 million events of 128 bytes out of a queue of C and reads their fields, that is 7.1 cycles for each event against 6.9 in Rust.

## 5. Memory Model: Ownership, Borrows, Block-Depth Lifetimes, and Fast Allocation

Kraken provides compile-time memory safety without a garbage collector and without Rust `'a` lifetime annotations.

### 5.1 Single Ownership, Moves, and `.copy()`
- Every value has **one owner**. When the owning variable's block ends, its memory is freed immediately.
- Small primitives (integers, floats, `char`, `bool`, `&str`, immutable `&T`, and fixed arrays/optionals of auto-copy types) copy automatically.
- Structs, enums, `str`, lists, maps, and `&mut T` move on assignment or function call unless borrowed (`&x` / `&mut x`) or explicitly copied with `.copy()`.
- **No moving out of containers or through borrows**: Assigning `let u = users[0]` or `let u = *ptr` for a non-primitive type is a compile error (prevents double-freeing). Borrow with `&users[0]`, copy with `users[0].copy()` or `users.get(0).copy()`, or remove with `.pop()` / `.take()` / `.remove()`.
- **What `.copy()` gives**: a second value of the same type, except that a pointer gives a copy of what it points at:

  | `x` | `x.copy()` | |
  | --- | --- | --- |
  | `&User`, `&str` | `User`, `str` | what is behind the pointer |
  | `&User?`, `&str?`, as from `users.get(1)` or `ages.get("Ada")` | `User?`, `str?` | the same, and `none` stays `none` |
  | `User`, `[User]`, `User?` | the same type | everything in it, and nothing is shared |
  | `[&str]`, `[&str; 2]`, a struct with a `&str`, `(&str?)?` | the same type | the pointers in it are copied, not what they point at |
  | `T` in generic code, also when `T` is `&str` | `T` | the same as for a list with a `T` in it |
  | `&mut User` | an error | write `(*p).copy()` |
  | `&mut User?` | an error | first `let user = p else { .. }`, then `user.copy()` |

  A `&T` and a `&T?` copy by themselves, as in `let b = a`. So a `.copy()` on one of them can only be there to get the data. A list needs its `.copy()` to get a second list, and that has to have the same type, or `let mut b = a.copy()` could not be used in place of `a`. In each case, what still holds pointers after the copy keeps the borrows that come with them. In Rust these are `.clone()` on `&User`, `.cloned()` on `Option<&User>`, and `.clone()` on `Vec<&str>`.
- **A new value that no variable keeps** lives until the end of its statement, so it can be used there like any other: `os.args().get(1).copy()`, `load().users.pop()`, `if [1, 2, 3].get(i) == none { .. }`. In `let x = value else { .. }` it goes away before the block runs. (With `else e { .. }` it goes away after the block, because `e` can point into it.)
  - Methods can also change it, as long as that is good for something: `.pop()`, `.remove()` and `.take()` give what they take out. `.push()` and the others without a result are an error, because the new value is gone before anyone can look at it.
  - A variable can't point into it: `let name = os.args().get(1) else { .. }` is an error, which says which variable is missing.
  - `&mut` of it is an error, and so is an assignment to a part of it. Both say how to write it with a variable.
- **Moving a field out of a struct you own**: `let name = user.name` moves the field, and the other fields of `user` can still be used. `user` itself can't: `&user`, `user.greet()` and `let other = user` are errors until the field has a new value, as in `user.name = str("Ada")`. This works for a variable, a parameter or a `self` that isn't a pointer, fields inside fields (`app.config.name`), and a new value (`load().name`).
  - What is left closes and is freed where the whole struct would have been. If a field only moved in some branches, only what is still there is freed.
  - A struct with its own `auto fn close(self)` keeps all of its fields, because its `close` gets the whole struct. Use `replace`, or make the field an optional and use `.take()`.
  - The new owner has the pointers that can lie in that field (Section 5.3: which field holds which pointer), and the struct keeps them too. So data that a moved field points at stays locked while the rest of the struct is still used.
- **`replace(place, new)`** puts a new value in a place and gives back the old one: `let old = replace(&mut self.state, State.Idle)`. So a value can be moved out of a field, a list item or a `&mut` parameter, because something is always left there. The old value keeps the pointers it had, and the place isn't locked by it.
- **Moving and reassigning in loops**: A loop body may move an outer variable (such as `head = Node(value: i, next: head)` or `t = Tree(n: i, kids: [t])`) as long as the variable is assigned a fresh value on every path before the next iteration.
- **Conditional moves (drop flags)**: If an owned variable is moved inside only one branch of an `if` or `when`, it is unavailable after the branch, and Stage 4 IR emits a 1-bit drop flag so scope exit frees it only if the move branch did not execute (same as Rust).
  - A `when` arm that takes nothing out of the value, and the `else` of `let x = o else { .. }`, `if let x = o` and `o else value`, leave the value in its variable: it can be read, changed and moved there, and it closes where the variable closes. After the `when` or the `if` it can only be used if no other way took something out.

### Closing Automatically (`auto fn close`)
Some values stand for something that has to be given back: a file, a lock, a connection. A struct with an `auto fn close(self)` closes by itself when its value goes away, so nobody has to remember it.

```kraken
struct Timer {
    name: str

    auto fn close(self) {
        print("stopped", self.name)
    }
}

fn main() {
    let a = Timer(name: str("a"))
    let b = Timer(name: str("b"))
    b.close()               // early: prints "stopped b"
    print("working")
}                           // prints "stopped a"
```

- **Exactly once.** A value closes when its block ends, also through `return`, `fail`, `try`, `break` or `continue`. It closes when its variable gets a new value, and when the list, map, optional, struct or enum that holds it goes away. A value that moved somewhere else closes there.
- **Early.** `b.close()` takes the value, like any method with `self`, so `b` can't be used after it.
- **Errors.** `close` returns nothing, but it can declare `fails`. An early `f.close()` gives the error, and it has to be handled like any other. When the value closes by itself nobody is there to handle the error, so it is dropped. Call `f.close()` yourself where the error matters.
- **Order.** The last variable closes first. A value closes before its own fields do. Fields close in the order they are written, and list items from first to last. The order is not fixed for the entries of a map, and for values inside a type that contains itself.
- **A value nobody keeps closes at the end of its statement.** `Timer(name: str("x"))` on a line of its own closes before the next line runs. `let _guard = Timer(...)` keeps it until the block ends, and so does `let _ = ...`: both are normal variables. A value made in the condition of an `if` or a `while` closes before the body runs, and one made for `let x = value else { .. }` closes before the block runs.
- **No `.copy()`** for a type that closes itself, or that holds one, because a copy would close twice. That includes a copy through a pointer to it.
- **Inside `close`** the fields can be used as always, and they are freed afterwards. `self` can't be moved away as a whole.
- `auto` only goes before `fn close(self)` in a struct. A type that closes itself can't contain itself, but a type that contains itself can hold values that close. `fn close` without `auto` is a normal method. `pub auto fn close` lets other modules call it early. It runs by itself either way.
- **After a panic** in a task, everything that the task owns closes too, in the same order as at a `return`. If the panic ends the whole program, nothing closes. See [Panics](#panics).

**Closing is a use.** `close` can read and change whatever the value points at, so the borrow rules count it as one more use, right where the value goes away:

```kraken
fn first(items: &mut [int]) -> &int from items {
    let guard = Guard(items: items)
    return &guard.items[0]      // error: this borrows from `guard`, which closes when the function ends
}

fn main() {
    let mut log: Log? = none
    let text = str("hello")
    log = Log(line: &text)      // error: `log` closes after `text` is gone, but still borrows from it
}
```

- Until a value has closed, what it borrows stays locked, even if the value is never mentioned again.
- A pointer made through a `&mut` that it holds can't be used after it closes.
- A value can't reach its own data through a pointer behind such a `&mut` when it closes, because `close` could change or free that data first.
- `close` can store any pointer of the value behind any `&mut` that the value holds. So closing by itself gets the same check as a call to `close`: what is stored has to live long enough, and a function needs a `from` if it lets a value close that holds pointers from two of its parameters.

```kraken
struct Note {
    lines: &mut [&str]
    text: &str

    auto fn close(self) {
        self.lines.push(self.text)
    }
}

fn add(lines: &mut [&str] from text, text: &str) {
    Note(lines: lines, text: text)      // closes here, and stores `text` in `lines`
}
```

Values that hold no pointers when they close have none of these limits.

### 5.2 One Unified Rule for Parameters and Pointers (`T`, `&T`, `&mut T`)

| Type | Call site / Expression | Meaning |
| :--- | :--- | :--- |
| `u: User` | `store(alice)` or `store(alice.copy())` | **Owned value**. Moves ownership (or copies for primitives). |
| `u: &User` | `show(&alice)` | **Immutable borrow / pointer**. Zero copy, read-only. Many allowed at once. |
| `u: &mut User` | `birthday(&mut alice)` | **Mutable borrow / pointer**. Zero copy, edits caller's `let mut` in place. Exclusive. |

- Dereferencing uses `*p` (`*num_ptr = 42`). Field access (`p.age`) auto-dereferences cleanly.
- **Aliasing rules (many readers OR one writer)**:
  - Taking `&mut x` requires `x` to be declared with `let mut`.
  - Taking `&mut` through an immutable `&` (for example `&mut p.field` when `p` is `&Node`) is a compile error.
  - A variable cannot appear twice in the same call if either use is `&mut` (`swap(&mut a, &mut a)` and `compare(&mut a, &a)` are compile errors; `compare(&a, &a)` is allowed).
  - Because `&mut` pointers are proven non-aliasing at compile time, the C backend emits `restrict` pointers so `clang -O3` can optimize and vectorize loops aggressively.

### 5.3 Block-Depth Lifetime Tracking and Local Borrow Locks (No `'a` Syntax)
Instead of `'a` lifetime annotations, the compiler tracks a **lexical block depth** for every variable and borrow:
- Depth `0`: static data (such as string literals `"hello"`) and caller parameters inside a function body.
- Depth `1, 2, 3, ...`: each nested `{ ... }` block (`fn` body, `if`, `while`, `for`, `{ ... }`).

Four simple compile-time rules enforce full memory safety:
1. **No outliving owner**: A borrow (`&x`, `&mut x`, `&str`, or any struct/list containing borrows) cannot be assigned to a variable at a shallower block depth (`borrow_depth > target_depth`) or returned if it borrows a local variable (`borrow_depth > 0`).
2. **Type-directed call propagation and returned-borrow locks**:
   - **Depth propagation**: At every call, consider the inputs that the result may borrow from (all of them, `self` for a method, or the ones after `from`) and whose type can transitively hold borrows matching the output type. Propagate `max(relevant_input_depths)` to the return value. Do the same for each `&mut` argument, with the parameters listed in its `from`.
   - **Returned-borrow locks**: When a call returns a borrow (such as `let u = oldest(&users)`) or stores a borrow into an `&mut` argument, keep every relevant borrowed input locked (blocking mutation, move, and reassignment) until the result's last use. Inside a callee, any borrow stored through a `&mut` parameter stays locked until the function ends, because the caller can still read it after the function returns.
   - **Values moved out**: If a `&mut` parameter leads to data that holds values of some type, such a value in the result (or in a store) was moved out of there. The result then only gets the borrows that were already in that data, and doesn't lock the data itself. A pointer in the result that isn't part of such a value still locks it. The body is checked for this: it can't return or store such a value with a pointer into that data, unless a `from` names the field (Section 4).
   - **What a body may do**: Inside a function, every parameter has a hidden stand-in for the caller's data behind it. Borrows of that data carry the path to it (`p.text`), so the compiler can tell exactly which parameters a `return`, `fail`, or store passes on, and compares that with the signature. The caller only ever needs the signature.
   - **No value can point into itself**: `n.r = &n.items[0]` is an error, directly, through a call, and for data behind a parameter, because dropping or moving `n` would leave the pointer dangling. So a call can't do it either: after `sum(Items(parser: &mut *parser, count: &mut n))`, `parser` is free again, although a `Parser` has a `text: &str` that could point at its own data. Only what comes from one field of `Items` can end up behind another one.
   - **No hidden links inside one parameter**: `fn f(p: &mut Pair) { p.a.push(&p.b[0]) }` is an error. After the call, `p.a` would point into data that can still change through `p.b`, and the signature doesn't say so. Take the two parts as separate parameters, with `from`. Copying a pointer that `p` already had is fine (`p.last = p.src`), and so is pointing at data behind a `&`, because it can't change.
   - **Two pointers into one value**: with `struct Reader { words: &mut [&str], text: &str }`, `Reader(words: &mut h.words, text: &h.text)` is fine by itself, but a call that could store the one in the other is an error, such as `fn read(r: Reader) { r.words.push(r.text) }`. It would make `h` point into itself. This also holds if a function made the `Reader`, if it is in a list, a map or an optional, and if it closes by itself. A signature only says that the result points into `h`, not at which parts, so the compiler goes by the types: if one pointer in the result fits in what another one points at, they count as separate parts. And if a `&` in the result can go through a `&mut` field of `h`, as in `Counter(n: &mut h.n, name: &h.log.name)`, that field stays locked wherever the `&` is stored.
   - **Everything on the way stays locked**: A borrow reached through `&mut` pointers (`w.r`, `xs[0]`, `h.n.v`) also locks each variable that holds one of those pointers, directly and through calls, because the data can still be changed through them. Pointers behind a `&` don't need this.
   - **No unnecessary locking**: Because propagation is type-directed, `describe(&shape) -> &str` does not lock `shape` (since `Shape` holds only `f64`), and `add_copy(&mut names, &text)` does not lock `text` into `names` (since `[str]` owns copied text rather than storing `&str` borrows).
3. **Local borrow locking (non-lexical end at last use, per struct field)**:
   - Taking `&users[0]` or `&mut users[0]` locks `users` until the **last use** of that pointer in the function, then unlocks `users` automatically. Only what can still run from here counts: after `if stop { eat(users); return }`, `users` was never moved. Giving the variable a new value ends its use too (`tok = next(&mut p)` in a loop, or in every branch of an `if`), unless a `break` or `continue` could skip that.
   - Borrows track `(variable, field path)`, so non-overlapping fields of the same struct can be borrowed and mutated independently (`&u.name` while mutating `u.age`, `both(&mut u.a, &mut u.b)`, `for x in &c.items { c.total += x }`, and through `&mut` pointers `both(&mut q.a, &mut q.b)`). Paths stop at collections (`[T]`, `[T; N]`, `[K: V]`) and boxed optionals (`T?`).
   - **Which field holds which pointer.** For a struct with several pointers, the checker also remembers in which field each one lies. With `let f = Out(lines: &mut list, text: &name)`, `f.lines.push(f.text)` works, and after `let t = f.text`, `list` can change while `t` is in use. The field is known from `Out(...)`, from `f.text = ...` and from a store through a pointer to `f`. It isn't known for what a function returns, and mostly not for what comes out of a list, an optional or an enum. Then only the types of the fields count: an `&int` can't be the pointer to a list. A call that gets `&mut f`, or a `close` that can reach it, can move pointers from one field to another, so after it they count for every field that it could reach and whose type can hold them. If no other field can hold a pointer, it stays where it was. If two fields point at the same data, that data counts for both, and also for the fields next to them in the same struct.
   - **Structs with pointers can be passed on.** The pointer fields of a parameter count one by one, as they do for a struct that the function made itself. So a function can take a struct with several pointers, change it, lend it, put it into another struct and give it away. That also works if the data has pointers itself. Here a `Reader` has a `text` that could point at its own `kept`:
   ```kraken
   struct Reader { text: &str, at: usize, kept: str }

   struct Words { reader: &mut Reader, count: &mut int }

   fn skip(words: &mut Words) {
       words.reader.at += 1
       *words.count += 1
   }

   fn rest(words: Words) -> &str from words.reader { return words.reader.text[words.reader.at..] }

   fn after_two(words: Words) -> &str from words.reader {
       let mut words = words
       skip(&mut words)
       skip(&mut words)
       return rest(words)
   }
   ```
     Three things are refused that can be safe, because a signature doesn't say enough about them. A function that gets `&mut two` could exchange two `&mut` fields of one type. So if their data has pointers, `two` can be given away as a whole after that, but not as a new `Two(a: two.a, b: two.b)`. And a call that gets `Two(a: &mut *x.a, b: &mut *x.b)` could store a pointer to the data of `b` in the data of `a`, if there is a field for it. So `x.a` and `x.b` can't be used after it. The third one is `fn f(p: &mut P)` with `let mut i = One(a: &mut *p, s: &mut s)`, where `P` has a text, a view that could point at it, and an `int` like `s`. After `i.next()`, which takes `&mut self`, `i` can't be given away by value, because the call could have put its pointers into other fields.
   - Reassigning a `&mut` variable (`let next = &mut cur.next else { break }; cur = next`) detaches reborrows made from its old pointer value while keeping the underlying target locked, so walking down a linked list with `&mut` works in a loop.
   - Borrows used only in an `if`, ternary, or `when` condition release before the body runs (`if *first == 1 { xs.push(3) }`), unless the borrow variable is declared outside an enclosing loop and used again on the next iteration.
   ```kraken
   let mut users = [User(name: str("Alice"), age: 25), User(name: str("Bob"), age: 30)]

   users[0].age += 1
   birthday(&mut users[0])

   let u: &mut User = &mut users[0]      // locks `users`
   u.age += 1                            // edits `users[0]` in place
   // users.push(User(name: str("Eve"), age: 40))   <-- compile error: `users` is locked
   print(u.age)                          // last use of `u` -> `users` unlocks here

   users.push(User(name: str("Eve"), age: 40))      // allowed now
   ```
   The same goes while an index or the arguments of a method are worked out: `xs[grow(&mut xs)]` is refused, and so is `view(&a)[grow(&mut a)]`, where no variable holds the view.
4. **Loop container locks**: Inside `for u in &users { ... }`, `users` is locked read-only until the loop ends (`users.push(...)` inside the loop is a compile error).

### 5.4 Working with Optional Owned Fields (`Node?`)
For an optional owned field such as `n1.next: Node?`:
- `let second = n1.next else { return }` borrows `&Node` read-only (locking `n1` until `second`'s last use).
- `let second = &mut n1.next else { return }` borrows `&mut Node` (locking `n1` until `second`'s last use).
- `let owned = n1.next.take() else { return }` moves `Node` out, replacing `n1.next` with `none`.

```kraken
struct Node {
    value: int
    next: Node?
}

fn main() {
    let n2 = Node(value: 2, next: none)
    let mut n1 = Node(value: 1, next: n2)
    n1.value = 10

    let second = n1.next else { return }          // borrows `&Node`
    print(second.value)

    let mut detached = n1.next.take() else { return } // moves `Node` out, leaves `none`
    detached.value = 20

    let view: &Node = &n1
    let other: &Node = view
    print(view.value, other.value, detached.value)
}
```

### 5.5 Built-In Fast Runtime Allocator
Every Kraken allocation has a statically known byte size at `free` and `realloc` time (`str` capacity, list/map buffer capacity, or `sizeof(T)` for boxed recursive nodes). The embedded C runtime uses this to provide a fast **headerless per-thread size-class allocator** by default:
- Small allocations up to 512 bytes are served in 16-byte-aligned size classes from 256 KiB thread-local slabs and free lists with zero per-object header overhead.
- Allocations above 512 bytes go directly to the system allocator.
- **Memory retention note**: Freed small blocks go on the current thread's size-class free lists for immediate reuse rather than back to the operating system.
- **Threads**: A block can be freed on any thread. Each thread keeps at most two batches of free blocks per size (a batch is up to 256 blocks or 16 KiB) and moves older ones to a place of its own. There are 32 places, and with more threads than that, some share one. When a thread has no free block of a size left, it takes a batch from its own place, the newest one first. After that come the blocks of ended threads, then the oldest batch in the place of another thread, and only then new memory. So threads get back the blocks that are still in the cache of their processor, and memory stays flat when one thread allocates and another frees. A lock is only needed when a batch moves. A thread that ends gives the blocks it holds to a list for all threads. The batches in its place stay there, for other threads and for the next one that gets the place.
- **Diagnostic build modes**:
  - `-DKR_PLAIN_MALLOC` (also enabled automatically under the address, thread, memory and leak sanitizers): forwards every allocation directly to system `malloc`/`calloc`/`realloc`/`free` for external leak checkers and sanitizers.
  - `-DKR_CHECK_ALLOC_SIZE`: wraps every allocation with a checked header and aborts immediately if any `free` or `realloc` passes a mismatched size.
  - `-DKR_FAST_ALLOC`: keeps the default allocator under a sanitizer, to test the allocator itself.

### 5.6 Generics and Memory Rules
Built-in containers (`[T]`, `[K: V]`) and user generics (`struct Pair[A, B]`, `fn first[T](...)`) follow the same ownership rules:
1. **Monomorphization**: Each concrete type instantiation (`[int]`, `[User]`) compiles to specialized native code with zero virtual-dispatch overhead.
2. **Depth propagation**: A generic container's lifetime depth is `max(container_depth, element_depth)`. A `[&Node]` or `Pair[int, &str]` automatically inherits the depth of its element type, so borrows can never hide inside a generic container to escape their scope.
3. **Copy propagation**: A struct or container supports `.copy()` if all of its fields do. Exclusive `&mut T` and types that close themselves cannot be `.copy()`-ed. In generic code, `x.copy()` on a `T` gives a `T`: for `&str` that is the same `&str`, with everything it borrows.
4. **Every version is checked**: `Stack[&str]` gets the full borrow, move and copy checks with `&str` in place of `T`, exactly as if it was written by hand. A `from` that can't apply to a type is left out for that version.
5. **The generic code is also checked by itself**, even if nobody uses it. `T` is replaced by a stand-in type that can be copied, once holding a borrow and once not. The first is the strictest case for `from`, so a missing `from` is reported before a caller runs into it. The second finds moves and borrows that are wrong for every type. A `from` that no type could need is refused here.
6. **No endless versions**: A function or type that would need a new version of itself forever, such as `fn grow[T](x: T) { grow([x]) }`, is an error. The limits are 48 types inside each other, and 2,000 bytes for the name of one version, such as `Stack[Pair[i64, str]]`. A program that does have an end can still be too large: 3,000 generic types that each have a field of the next one, or 200 MB of code for all versions together.

---

## 6. Control Flow

- **Conditionals**: Both statement form and expression form (returning a value), plus inline ternary:
  ```kraken
  let label = age >= 18 ? "adult" : "minor"
  let tier = if score >= 90 { "gold" } else { "standard" }
  ```
- **A variable only for an `if`**: `if let x = value; condition { ... }`
  ```kraken
  if let count = words.len(); count > 100 {
      print("long:", count)
  } else if count > 0 {
      print("short:", count)
  }
  ```
  This is exactly `{ let count = words.len(); if count > 100 { ... } else if count > 0 { ... } }`, only shorter. So `count` is there in the condition, in the block, and in everything after `else`. After the last `}` it is gone, and that is also where it closes. The rules for borrows are the same, and so is the C code.
  - It can be `let mut`, it can have a type (`if let n: u8 = 250; n > 100 { ... }`), and it also works after `else` and as a value: `let k = if let x = f(); x < 50 { 1 } else { 2 }`.
  - Only one `let` fits in front of a condition. After the `;`, a new line can follow. A `while` can't have a `let`.
- **An `if` that asks if there is a value**: `if let x = value { ... }`, where `value` is a `T?` or points to one
  ```kraken
  if let user = find_user(7) {
      print(user.name)
  } else {
      print("nobody")
  }
  ```
  If there is a value, the first block runs, and `user` is that value (a `User`, not a `User?`). If it is `none`, the part after `else` runs, and `user` isn't there. After the first block it is gone, and that is also where it closes.
  - `x` is what it is in `let x = value else { ... }`: a new value moves into `x`, `&o` and `&mut o` give a pointer to what is inside `o`, and so does a field like `box.log`. `box.log.take()` moves the value out of the field.
  - `if let x = o` moves out of the variable `o`, but only if there is a value. In `else` it is still there.
  - A new value that `x` points into, as in `if let first = names().get(0) { ... }`, lives until the end of the first block. If there is no value, it closes before the part after `else` runs.
  - It can be `let mut`, it can have a type, and it works after `else` and as a value, also together with the form with a `;`: `if let a = f() { ... } else if let b = g(); b > 3 { ... }`.
  - An error has to be handled first: `if let x = try load() { ... }`, or `if let x = load() else err { return } { ... }`.
- **Loops**: `while cond { ... }`, `for item in &collection { ... }`, `for i in 0..10 { ... }`
  - `while true { ... }` without a `break` never ends by itself. So a function that ends with one needs no `return` after it.
- **Jump controls**: `break`, `continue`, `return`, `fail`
- **Pattern matching**: exhaustive `when expr { Variant(fields) { ... } }`

### What a `for` Loop Can Go Over

| Loop | What each round gives |
| --- | --- |
| `for i in 0..n`, `for i in 1..=n` | the next number. With `..=`, `n` is the last one |
| `for c in 'a'..='z'` | the next letter, as a `char` |
| `for x in &list`, `for x in list` | a `&T`, or a copy if `T` is a small value like `int` |
| `for x in &mut list` | a `&mut T` |
| `for i, x in list` | the number of the item, from 0, and the item |
| `for k in &map` | the key: a `&K`, a `&str` for `str` keys, or a copy |
| `for k, v in &map` | the key and the value |
| `for k, v in &mut map` | the key, and a `&mut V` |
| `for c in &text`, `for c in "abc"` | the next character, as a `char` |
| `for x in walk`, `for x in &mut walk` | what `walk.next()` gives, until that is `none` |

- **`for b in 0u8..=255` ends,** although no `u8` comes after 255: the loop asks after each round whether that was the last one. This costs nothing. `1..=n` is as fast as `1..n + 1`, and in many loops faster than `1..=n` in Rust, which keeps a flag for it. If the end is a number that is written there, the C code is the same as for `1..n + 1`. For `xs[i]`, one check in front of the loop is enough, as with `..`.
- **The collection stays locked while the loop runs.** Nothing can be added to a map or removed from it inside its own loop.
- **The items of a `&mut` loop can be kept.** Each round gives a pointer to another item, so `for x in &mut xs { kept.push(x) }` is fine, and `xs` stays locked for as long as `kept` is used. A part of each item works too: `kept.push(&mut x.name)`. Within one round, `x` or the same part of it can only be kept once.
- **Map entries come in random order,** see Section 3.
- **Keys can't be changed,** so `for k in &mut map` is an error. So is `for c in &mut text`, because characters take up different amounts of space.
- **`_` leaves a name out:** `for _, v in &map`.
- **With two names, the first one is the number of the item**, except for a map, where it is the key. That goes for lists, parts of lists, arrays, `text.lines()`, `text.split(",")` and your own iterators, also with `&` and `&mut`:

  ```kraken
  fn main() {
      let names = [str("Ada"), str("Bo")]
      let points = [7, 9]
      for i, name in names { print(i + 1, name, points[i]) }
  }
  ```

  - `i` is a `usize`, as in `for i in 0..names.len()`, because that is what `len()` gives. So `i < names.len()` and `points[i]` work as they are. For an `int`, write `i as int`.
  - It counts every item, also the ones that `continue` skips.
  - It costs nothing: it is the number that the loop has anyway. `names[i]` isn't checked again, and for other lists, one check in front of the loop is mostly enough.
  - Text has one name, the character. A number could be the number of the character or its place in bytes, and those are different as soon as there is an `é`.
  - An iterator whose items have a `key` and a `value`, such as `tree.iter()` of a `BTreeMap`, has one name too: `for entry in tree.iter()`, and then `entry.key`. Everybody would take the first of two names for the key.

**Your own iterators.** Any type with a `fn next(&mut self) -> T?` works in a `for` loop:

```kraken
struct Countdown {
    n: int

    fn next(&mut self) -> int? {
        if self.n == 0 { return none }
        self.n -= 1
        return self.n + 1
    }
}

fn main() {
    for x in Countdown(n: 3) { print(x) }     // 3, 2, 1
}
```

The loop is short for this:

```kraken
{
    let mut it = Countdown(n: 3)
    while true {
        let x = it.next() else { break }
        print(x)
    }
}
```

- **`for x in walk` moves `walk` into the loop.** It goes away when the loop ends, and closes then if it has an `auto fn close(self)`, also after a `break` or `return`.
- **`for x in &mut walk` borrows it,** so it can be used again after the loop and goes on from there. If `r` already is a `&mut Walk`, `for x in r` does the same. `for x in &walk` is an error, because `next` changes the iterator.
- **An item can outlive the loop if `next` says where it comes from.** With `fn next(&mut self) -> &str? from self.text`, each item borrows the text. Without the `from` it borrows the iterator, and has to be done with before the next round.
- **`next` can't fail or take other parameters.** For one that `fails`, write the `while` loop with a `try`. To use it in other modules, `next` has to be `pub`.

---

## 7. Complete Example

```kraken
struct User {
    name: str
    age: int
}

struct UserView {
    name: &str
    age: int
}

struct Node {
    value: i32
    next: Node?
}

enum Shape {
    Circle(r: float)
    Rect(w: float, h: float)
}

fn birthday(u: &mut User) {
    u.age += 1
}

fn first_word(s: &str) -> &str {
    return s.slice(0, 5) else s
}

fn area(s: &Shape) -> float fails &str {
    when s {
        Circle(r) {
            if r < 0.0 || r > 1000.0 {
                fail "invalid radius"
            }
            return 3.14159 * r * r
        }
        Rect(w, h) {
            return w * h
        }
    }
}

fn parse_users(text: &str) -> [UserView] {
    let mut users: [UserView] = []
    for line in text.lines() {
        let name = first_word(line)
        users.push(UserView(name: name, age: 20))
    }
    return users
}

fn main() {
    let alice = User(name: str("Alice"), age: 25)
    let mut twin = alice.copy()
    birthday(&mut twin)

    let label = twin.age >= 18 ? "adult" : "minor"
    let tag = if twin.age > 25 { "26+" } else { "under 26" }
    print(label, tag)

    let shape = Shape.Circle(3.0)
    let a = area(&shape) else err {
        print("error:", err)
        return
    }
    let bad = Shape.Circle(-1.0)
    let b = area(&bad) else 0.0
    print(a, b)

    let mut head: Node? = none
    for i in 1..4 {
        head = Node(value: i as i32, next: head)
    }
    let top = head else { return }
    print(top.value)

    let mut first_name = str("")
    let mut line_count = 0
    {
        let text = read_file("app.log") else err {
            print("read failed:", err)
            return
        }
        let users = parse_users(&text)
        for u in &users {
            print(u.name)
            line_count += 1
        }
        if users.len() > 0 {
            first_name = users[0].name.copy()
        }
    }
    print(&first_name, line_count)
}
```

---

## 8. Compiler Architecture

```text
  .kr source
      |
      v
  [1. Lexer]         --> Tokens + source spans
      |
      v
  [2. Parser]        --> AST
      |
      v
  [Modules, names]   --> Imported files loaded, every name replaced by its full name
      |
      v
  [3. Checker]       --> Types, `str`/`&str`, exhaustive `when`, automatic recursive types,
      |                  block-depth lifetimes, local borrow locks
      v
  [4. Middle IR]     --> Backend-independent typed IR (kIR), explicit drops & drop flags
      |
      v
  [5. C Codegen]     --> C11 with `restrict`, stack unions, iterative recursive drop/copy/eq,
      |                  crash guards for tasks, fast size-class runtime allocator
      |                  --> clang -O3 --> Native binary
      |
      +--> (Later: direct LLVM / Cranelift backend from Middle IR)
```

**What closes after a panic in a task** is written into the C code as guards. `clang` runs them on the way out of each function (`__attribute__((cleanup))`), and they cost nothing while nothing panics. Usually each value has its own guard, so it can stay in registers. But `clang` writes out the closing for each call that can panic. So with more than 16 parts to close in one function, all values and their flags are in one struct with one guard, and one function closes them, the last one first. The size and the time of `clang` then grow with the length of the function and not with its square. Only lists and maps that change in place keep a guard of their own there, so that a loop that fills a list stays fast. A function that never returns, such as a worker with `while true`, has guards as well, although it has no place where it closes its values.

**The list of functions in a panic** comes from `clang` itself. It writes notes for debuggers into the object files (DWARF), also in release, and they change nothing in the machine code. The functions that end a program with a panic are marked with `nomerge`, or `clang` would make one call out of several, and nobody could say in which function it was. That makes the code of most programs less than 0.3 % larger, and 0.6 % in a very large one. They run no more instructions while nothing panics. `src/objects.rs` reads from them where each call ends, and through which functions `clang` has put into each other. `src/calls.rs` turns that into a small table in the program, and `src/runtime/calls.c` reads it after a crash. Only functions that the program uses are in the table: the C code of each function says which others it uses, so the table has the right size before the linker runs. The notes themselves don't go into the program.

### Version Numbers

`kraken --version` prints `kraken 0.2.0 (d9cdaff0, 2026-12-27)`: the version in `Cargo.toml`, the last commit that changed the compiler, and the day of that commit. `kraken doctor`, the log of the language server and its `serverInfo` show the same. `CHANGELOG.md` says when the number goes up.
- **Which commit.** The last one on this branch that changed `src`, `stdlib`, `build.rs` or the files of cargo. With changes that are in no commit, it is `(d9cdaff0 with changes, 2026-12-27)`. `cargo build` doesn't compile again only because of a new commit, so a compiler that was built just before its commit keeps the words `with changes`.
- **Without git**, in a copy without its git folder, and as a part of another project, it is only `kraken 0.2.0`.
- **What it costs.** A small macro in `src/version` asks git, and cargo runs a macro only when it compiles the compiler anyway: about 0.1 seconds each time. With a build script, one of two things would be wrong: it runs only for some changes and shows an old commit, or it runs after each edit and all of `tests/` is compiled again too. Rust leaves the commit out of its own builds while somebody works on the compiler, for the same reason.

### Concrete Performance Levers
1. **Native code via `clang -O3`**: Full LLVM optimizer pipeline (inlining, DCE, register allocation, SIMD auto-vectorization). A program that never starts a task has no code for cleaning up after a panic, because the panic ends it.
2. **`restrict` pointers on `&mut` borrows**: Compile-time exclusivity proves non-aliasing to the optimizer.
3. **Fast headerless size-class runtime allocator**: Sized frees avoid per-block headers and recycle small objects on thread-local free lists in O(1), matching arena throughput on allocation-heavy workloads with zero special syntax.
4. **Compact value layouts & bounds-check elimination**: Stack values by default, 24-byte `str`/`[T]` headers, null-pointer-optimized `&T?` and boxed recursive `T?`, stack tagged unions for `enum` and `fails`, and elided bounds checks on provably safe ranges (`0..list.len()`).
5. **Planned Struct-of-Arrays (`soa [T]`)**: Cache-packed field arrays for SIMD loops.

### When a program gets the library for TLS

AWS-LC has 2 MB, and closing a `TlsStream` needs it. So a type that could hold one would be enough to get it. But `TlsStream`, `TlsServer` and `Trust` have private fields, and only four functions make the first of them: `TlsStream.connect`, `Trust.system`, `Trust.from_pem` and `TlsServer.new`. They are the ones of `std/tls` that take none of the three types. If none of these can run, `has_tls` in `src/crashes.rs` leaves the library out, and the other functions of `std/tls` only end the program with a message. **A function outside of `std/tls` that makes one of these values in C would break this rule.**

On macOS, the system itself decides about certificates, and that needs two frameworks. Loading them takes longer than the rest of a small program. So only a program where `TlsStream.connect` or `Trust.system` can run is linked with them (`asks_system` in the same file). A new function of `std/tls` that asks the system has to be added there. If it is missing, `clang` refuses the program, because `tls.h` then leaves out the code for it.

A library can have functions that a program doesn't use, so `tls_that_runs` first follows the calls from `main`, or from the tests. A function also counts if something that runs only names it, as a value or in a closure. `close`, `equals` and the function of an `impl Debug` always count, because the C code calls these where the program only drops, compares or shows a value. They count even if the program never has a value of their type. So a `close` that makes a connection is enough to get the library, but one that only closes a `TlsStream` isn't. **New C code that calls a function of the program by its name has to be added there.** If it is missing, the program ends with a message when it gets to the function that was left out.

### Why AWS-LC isn't compiled for size

A program with TLS has about 3.4 MB on Linux with x86-64, and one in Rust with rustls and ring about 3.0. Three ways to make it smaller were measured on 2026-12-28 with a small program, and none of them is used:

| Way | Linux x86-64 | Why not |
| --- | --- | --- |
| as it is, `-O3` | 3.39 MB | |
| `-Os` | 2.98 MB | It can put a key at risk, see below. The time is almost the same. |
| `-Os`, without the tables for unwinding | 2.83 MB | After a stack overflow inside of AWS-LC, the list of functions is empty on Linux. |
| `-O3`, without AVX-512 | 2.66 MB | 1,000 MB take a server 280 ms of processor time instead of 119, and a client 323 instead of 191. |

- **The risk of `-Os`:** code that calculates with a key must not have a branch that depends on it, or somebody can measure the time and find out the key. With `-Os`, clang 15 to 18 once made such a branch out of code that had none (CVE-2024-37880, in the reference code of Kyber). AWS-LC has other code there, and valgrind found no such place in it with clang 18 on x86-64. But users compile it with any clang from 14 on, also for ARM, and its makers only test `-O3` for most of it.
- **`-Os` only for files that never see a key** saves too little. On a Mac with ARM, `-Os` saves 420 KB, and 342 of them are in `crypto/fipsmodule/bcm.c`, which has all ciphers and curves in it. Everything in `ssl` saves 22 KB, `x509` 14, `asn1` 3, `bio`, `err` and `obj` together 3.

### The one value that belongs to the whole program

Kraken has no variables outside of functions. But calls with `std/http` use a connection again that an earlier call has opened, also if another part of the program made that call. So the compiler writes one function of the library itself, `the_pool` in `stdlib/http/pool.kr`: it makes the list of connections with the first call, and gives a handle of the same one each time. No program can reach it, and nothing else in the library works like that.

A connection that waits is also an open file for the system. So at most a quarter of the files that the system allows wait there, and never more than 1,000. Otherwise a program that calls many servers one after another could have none left for anything else.

### A program for one processor (`--cpu`)

`kraken build` makes a program that runs on every processor of its kind, so it can't use what only newer ones have. `kraken build --cpu=native` makes one for the processor in this computer, and `--cpu=<name>` for another, such as `x86-64-v3` or `znver4`. The names are those of clang, and `clang --print-supported-cpus` lists them. It is the same as `-C target-cpu` in Rust.

- **Never on its own**: Such a program doesn't start on an older processor, or stops there in the middle with "illegal instruction". `kraken run` then says that the processor was the reason.
- **The same results**: `a * b + c` is still rounded twice, although newer processors can do it in one step. Only the speed changes, mostly in loops over many numbers.
- **What it is for**: the code of the program, of the library and of the runtime. SQLite, AWS-LC and libdeflate stay as they are. The last two find out what the processor has while they run. C files of the user stay as they are too, because clang would round in another way there.
- **Only in a release build**. `kraken test` and `kraken.toml` don't have it.

---

## 9. Stage 6 Language Design (Approved Roadmap)

These features are agreed on and scheduled in implementation order:

### 9.1 Step 1 (Done): Arena-Free Ownership, Automatic Recursive Types, Fast Allocator
- Built-in `arena`, `arena fn`, `in` placement, `new`, and `.own()` removed.
- Automatic recursive types (`Node?`, recursive enum payloads, `[Tree]`, `[K: MNode]`, mutual cycles) with compile-time constructibility checks and stack-safe iterative drop, `.copy()`, and `==`.
- Loop move-then-reassign (`head = Node(value: i, next: head)`) and fast headerless size-class runtime allocator.

### 9.2 Step 2 (Done): Finer Borrows and Ergonomics
- **Separate struct field borrows**: Borrows track `(variable, field path)` so borrowing `&u.name` allows mutating `u.age`, `for x in &c.items { c.total += x }` works, `both(&mut u.a, &mut u.b)` and `both(&mut q.a, &mut q.b)` work, and `&mut` cursor stepping (`cur = next`) works in loops.
- **Finished `if` conditions**: Borrows used only inside an `if`, ternary, or `when` condition release before the body runs (`if *first == 1 { xs.push(3) }`).
- **Two-element swap**: Built-in `xs.swap(i, j)` on lists and fixed arrays (bounds-checked on both indices).

### 9.3 Step 3 (Done): User-Defined Methods and Optional `from`
- Methods and type-level functions written directly inside `struct` and `enum` declarations, with `&self`, `&mut self` or `self`, and `User.create("Ada", 30)` for functions without `self` (Section 4).
- Optional `from` clause (no `'a` names) on returned borrows, errors, and `&mut` parameters that a borrow is stored in (Section 4).
- The body of every function is checked against its signature, using the exact path of the data behind each parameter (Section 5.3).

### 9.4 Step 4 (Done): User-Defined Generics (`[T]`)
- Generic structs, enums, functions and methods, with types worked out from the arguments and the expected result, or written in brackets (Section 4).
- Each version that is used is compiled separately, with full borrow, move and copy checks (Section 5.6).
- Left for later: constraints on `T`, and `<` for user structs.

### 9.5 Step 5 (Done): Folder Modules and Imports
- Modules made of files and folders, seven forms of `import` with quoted paths, and `pub` for what other modules may use (Section 4).
- Every file of a program is loaded and checked together. An error in any of them shows its own file and line.
- Left for later: `kraken.toml`, the standard library as `import "std/..."`, `import *`, and passing an import on to other modules.

### 9.6 Step 6 (In Progress): Formatted Text, Function Values, Automatic Closing
- Done: `f"{name} is {age}"` (Section 3), also with digits as in `{x:.2}`, with zeros in front as in `{n:05}`, and in hexadecimal as in `{n:x}`. Left for later: a width with spaces.
- Done: functions as values, such as `fn(&str) -> bool`, and closures (Section 4). Left for later: closures that are kept and point at something, with `from`.
- Done: `auto fn close(self)` (Section 5.1). Left for later: closing in a fixed order inside types that contain themselves.
- Done: loops over maps, text and your own iterators (Section 6), your own `equals` (Section 4), `str` compared with `&str`, optional methods through pointers, and `while true` as the end of a function.
- Done: values moved out of a `&mut` parameter don't lock it (Section 4), and a method can get a view that `self` only points at, such as `self.step(self.text[0..1])`.
- Done: methods to search, split, change, build and read text, and `char.from` (Section 3).
- Done: between text and bytes without a loop: `bytes`, `str.from_utf8`, `extend` and `index_of` (Section 3).
- Done: `insert`, `remove`, `append`, `truncate`, `remove_range`, `clear` and `reverse` for lists, `next_key` for maps (Section 3), `replace` (Section 5.1), `.copy()` on a `T` in generic code (Section 5.6), and moving a field out of a struct that you own (Section 5.1).
- Done: `trait`, `impl` and limits on type parameters (Section 4). Left for later: traits for `print`, `==`, the keys of maps and loops.
- Done: text over several lines, several values in one `when` arm, `else` and `when` on a pointer to an optional (Section 3), `fn main() fails str` (Section 4), and keeping a part of every item of a loop (Section 6).
