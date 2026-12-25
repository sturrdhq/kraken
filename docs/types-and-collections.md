# Types, Text, and Collections

Kraken is statically typed with no implicit conversions and no hidden allocations. Only 23 keywords exist in the whole language, so there aren't many surprises to memorize.

---

## Variables, statements, and comments

- `let` creates an immutable variable; `let mut` creates a mutable one.
- Every variable has to be initialized when you declare it (there is no `undefined`).
- Statements end at newlines or optional `;`. You can also put multiple short statements on one line with `;`, and a new line starting with `.` continues a method or field chain.
- Line comments use `//`, and block comments use `/* ... */` (nesting works: `/* outer /* inner */ still outer */`).

```kraken
fn main() {
    let max_retries = 3
    let mut count = 0; count += 1
    let ratio: f64 = 0.5
    print(max_retries, count, ratio)
}
//> 3 1 0.5
```

### Top-level constants (`const`)

Define compile-time constants at the top level with `const` (or `pub const` to export across modules):

- `const` is a **contextual** keyword — Kraken stays at 23 reserved keywords, so local variables can still be named `const`.
- Supported types: scalars (integers, floats, `bool`, `char`), `&str`, and fixed arrays of const types (including nested tables like `[u32; 64]` or `[&str; 2]`).
- Evaluated at compile time — arithmetic, bitwise/shift ops, comparisons, logic, ternaries, `as` casts, `.min`/`.max`, const array indexing, and forward references to other constants all work (cycles are rejected).
- Stored in read-only static memory, so borrowing a `const` (`&LIMIT`, `&TABLE`, `&TABLE[i]`, or a `&str` const) has static lifetime depth `0` and can be returned from functions without `from`.
- Fixed-array lengths `[T; N]` still require an integer literal `N` for now.

```kraken
const BASE = 10
const DERIVED = BASE * 3 + 1
const TAG: &str = "v0.1"
const PRIMES: [u32; 4] = [2, 3, 5, 7]

fn get_primes() -> &[u32; 4] { return &PRIMES }

fn main() {
    let p = get_primes()
    print(DERIVED, TAG, p[3])
}
//> 31 v0.1 7
```

---

## Primitive types

| Category | Types | Notes |
| :--- | :--- | :--- |
| Signed integers | `i8`, `i16`, `i32`, `i64`, `i128`, `isize` | `int` aliases `i64` |
| Unsigned integers | `u8`, `u16`, `u32`, `u64`, `u128`, `usize` | `usize` is used for lengths and indices |
| Floating point | `f32`, `f64` | `float` aliases `f64` |
| Character | `char` | 32-bit Unicode scalar value (distinct from `u8`) |
| Boolean | `bool` | `true` or `false` |
| Owned string | `str` | Owns its UTF-8 bytes on the heap |
| String view | `&str` | Zero-copy read-only slice into UTF-8 bytes |
| Unit | `void` | No value (omitted on `fn` return signatures) |

### Literals, casts, and numeric constants

Integer literals support `_` separators, hex (`0xFF`), binary (`0b1010_0101`), octal (`0o755`), and optional type suffixes (`255u8`, `100i32`, `1.5f32`). Untyped integers adapt to the expected type (`let b: u8 = 255`) or default to `i64` (`int`), and untyped floats default to `f64` (`float`).

In ranges and binary operations — including ternaries — untyped literals pick up their type from the other side, so expressions like `2..name.len()` or `(hex ? 3 : 2) + n` work without extra casts on the literals.

Kraken **never** converts between two different typed values silently — `u8 + i32` or `int + float` is a compile error. Use explicit `as` casts instead:

```kraken
fn main() {
    let byte: u8 = 0xFFu8
    let big: i128 = 1_000_000i128
    let widened = (byte as i32) + 1
    let ch: char = 'k'

    // Untyped literals infer their type from the other side:
    let n: u8 = 10
    let hex = true
    let total = (hex ? 3 : 2) + n
    let name = str("kraken")
    let mut sum = 0 as usize
    for i in 2..name.len() { sum += i }

    print(widened, big, ch, u8.max, i32.min)
    print(total, sum)
}
//> 256 1000000 k 255 -2147483648
//> 13 14
```

Built-in numeric constants and helpers:

- `.min` and `.max` on every integer and float type (`u8.max`, `int.min`, `f64.max`)
- `.inf`, `-.inf`, and `.nan` on `f32` and `f64` / `float`
- `.is_nan()`, `.is_inf()`, and `.is_finite()` on floats

### Integer overflow (`--overflow`)

Kraken uses Rust-style integer overflow rules for `+`, `-`, `*`, unary `-`, and compound `+=`, `-=`, `*=`:

- **`--overflow=auto` (default):** panics with `integer overflow` in `--debug` builds and wraps with two's-complement arithmetic in `--release` builds.
- **`--overflow=check`:** panics on integer overflow even in `--release`.
- **`--overflow=wrap`:** wraps on integer overflow even in `--debug`.

Division or remainder by zero (`x / 0`, `x % 0`) and signed `MIN / -1` or `MIN % -1` **always** panic in every mode, even with `--overflow=wrap`. Pass `--overflow=...` to `kraken run` or `kraken build` (see [CLI and Editor Setup](cli-and-editors.md)).

### Math, explicit overflow methods, and `assert`

Numbers come with built-in math and explicit overflow methods (independent of `--overflow`):

| Group | Methods | Notes |
| :--- | :--- | :--- |
| Float math (`f32`, `f64`) | `.abs()`, `.sqrt()`, `.floor()`, `.ceil()`, `.round()`, `.min(other)`, `.max(other)` | Returns same float type |
| Integer math | `.abs()` (signed only), `.min(other)`, `.max(other)` | Returns same integer type |
| Explicit wrapping | `.wrapping_add(y)`, `.wrapping_sub(y)`, `.wrapping_mul(y)` | Always two's-complement wraps -> `T` |
| Explicit checked | `.checked_add(y)`, `.checked_sub(y)`, `.checked_mul(y)` | Returns `T?` (`none` on overflow) |
| Explicit saturating | `.saturating_add(y)`, `.saturating_sub(y)`, `.saturating_mul(y)` | Clamps at `T.min` / `T.max` -> `T` |

Built-in **`assert(cond)`** and **`assert(cond, msg)`** check invariants at runtime and abort if `cond` is `false`. The optional message (`&str` or `str`, including `f"..."`) is **short-circuited** — it is only evaluated when `cond` fails, so passing `f"..."` allocates nothing on the happy path:

```kraken
fn main() {
    let x: f64 = -9.0
    print(x.abs().sqrt(), 2.3.ceil(), 2.7.floor(), 2.5.round(), 1.5.min(4.0))

    let max_u8: u8 = u8.max
    let wrapped = max_u8.wrapping_add(2u8)
    let checked = max_u8.checked_add(1u8)
    let clamped = max_u8.saturating_add(10u8)
    let signed_abs = (-12i32).abs()
    assert(clamped == 255u8, f"expected 255, got {clamped}")
    print(wrapped, checked, clamped, signed_abs, 3.max(9))
}
//> 3 3 2 3 1.5
//> 1 none 255 12 9
```

---

## Strings: `str` vs. `&str`

Kraken separates owned text from borrowed views:

- **String literals** like `"hello"` always have type `&str`. They live in static read-only memory, allocate zero bytes, and have lifetime depth `0`.
- **Owned strings** have type `str`. Create one with `str("hello")` or `"hello".copy()`. It owns its UTF-8 buffer and frees it automatically when its scope ends.
- Borrowing an owned `str` with `&s` gives a zero-copy `&str`.
- Comparing a `str` directly with a `&str` works with `==`, `!=`, `<`, `<=`, `>`, and `>=` (no extra `&` needed on `name == "Ada"`).

```kraken
fn main() {
    let name = str("Ada")
    let part = name[0..3]                // `&str` view (bounds & UTF-8 checked)
    let safe = name.slice(0, 10) else "" // checked slice -> `&str?`

    print(name == "Ada", part, safe == "", "  hi  ".trim())
}
//> true Ada true hi
```

### Text methods and `char.from`

Every text method works on `str`, `&str`, and pointers to them. Only `push` and `push_str` modify text in place, so they require a mutable `str` (or `&mut str`):

| Method | Returns / behavior |
| :--- | :--- |
| `out.push(c: char)`, `out.push_str(text: &str)` | Appends to `out` in place (returns nothing). |
| `s.len() -> usize`, `s.is_empty() -> bool` | Byte length and whether it is `0`. |
| `s.byte(i) -> u8?` | Single raw byte, or `none` if out of range (`i` can be any integer type, including signed). |
| `s.slice(a, b) -> &str?`, `s.trim() -> &str` | Zero-copy slices into `s`. |
| `s.lines() -> [&str]`, `s.split(separator: &str) -> [&str]` | Zero-copy list of parts borrowing `s`. |
| `s.contains(text: &str)`, `s.starts_with(text: &str)`, `s.ends_with(text: &str)` | `bool` |
| `s.find(text: &str) -> usize?` | Byte offset where `text` first starts, or `none`. Always a valid UTF-8 boundary, so slicing at it is safe. |
| `s.replace(from: &str, to: &str) -> str`, `s.to_lower() -> str`, `s.to_upper() -> str` | New owned `str`. `to_lower` and `to_upper` are ASCII-only (`a`–`z` and `A`–`Z`). |
| `s.parse_int() -> int?`, `s.parse_float() -> float?` | Parsed number, or `none`. The whole string must be the number (no spaces, no `_`). |
| `char.from(n: u32) -> char?` | Unicode scalar value for `n`, or `none` for surrogates (`0xD800`–`0xDFFF`) and values above `0x10FFFF`. |

Building, splitting, searching, replacing, and changing case:

```kraken
fn main() {
    let mut out = str("")
    for name in "ada,grace".split(",") {
        out.push_str(&name[0..1].to_upper())
        out.push_str(name[1..name.len()])
        out.push('.')
    }
    print(out)

    let line = "host=localhost:8080"
    let at = line.find("=") else 0
    let val = line[at + 1..line.len()]
    print(line.starts_with("host"), val.contains("8080"), val.ends_with("8080"))
    print(val.replace("localhost", "127.0.0.1"), "Kraken".to_lower())
}
//> Ada.Grace.
//> true true true
//> 127.0.0.1:8080 kraken
```

Parsing numbers, reading bytes, and converting code points with `char.from`:

```kraken
fn main() {
    let port = "8080".parse_int() else 80
    let bad_int = " 8080".parse_int().is_none()
    let pi = "3.14".parse_float() else 0.0

    let first_byte = "A".byte(0) else 0u8
    let neg = -1
    let out_of_range = "A".byte(neg).is_none() && "A".byte(5).is_none()

    let letter = char.from(65u32) else '?'
    let bad_scalar = char.from(0xD800u32).is_none()

    print(port, bad_int, pi)
    print(first_byte, out_of_range, letter, bad_scalar)
}
//> 8080 true 3.14
//> 65 true A true
```

Three rules to know:

- **Borrow locking follows normal function rules:** `s.split(",")` checks just like `fn split(&self, separator: &str) -> [&str]`, so the returned parts keep `s` locked while they're in use, not the separator.
- **Empty search strings:** `"abc".contains("")` is `true`, and `"abc".find("")` returns `0`. `"abc".split("")` returns the whole string as one part, and `"abc".replace("", "x")` leaves the string unchanged.
- **You can't append a string to itself:** `out.push_str(&out)` or `out.push_str(out[0..2])` is rejected at compile time because growing `out` can reallocate its buffer. Make a copy first (`out.push_str(&out.copy())`):

```kraken error
fn main() {
    let mut s = str("ab")
    s.push_str(&s)
    print(s)
}
```

```text
error: cannot borrow `s` here: `.push_str()` can change it during the call
```

---

## Formatted text (`f"..."`)

Prefix a string with `f"` to interpolate expressions inside `{ ... }`. An `f"..."` expression allocates and returns a new owned `str`:

```kraken
fn log(msg: &str) {
    print(msg)
}

fn main() {
    let name = str("Ada")
    let n = 3
    let line = f"{name} wrote {n} {n == 1 ? "file" : "files"}"
    let json = f"{{\"ok\": true, \"count\": {n}}}"

    print(line)
    print(json)
    log(f"done for {name}")    // shortcut for `log(&f"...")`
}
//> Ada wrote 3 files
//> {"ok": true, "count": 3}
//> done for Ada
```

### Format specifiers (`{expr:spec}`)

Append `:spec` inside `{ ... }` to control decimal precision, hexadecimal output, or zero-padding:

| Specifier | Applies to | What it does |
| :--- | :--- | :--- |
| `:.N` (`0`..=`15`) | `float`, `f32`, `f64` (and pointers) | Fixed-point decimal with `N` digits after the dot (`nan`, `inf`, `-inf` print as-is) |
| `:x`, `:X` | Any integer (and pointers) | Lowercase or uppercase hexadecimal (leading `-` for negative signed values) |
| `:0W` (`1`..=`64`) | Any integer (and pointers) | Zero-padded decimal to minimum width `W` (width includes `-` if negative) |
| `:0Wx`, `:0WX` (`1`..=`64`) | Any integer (and pointers) | Zero-padded lowercase or uppercase hexadecimal to minimum width `W` |

```kraken
fn main() {
    let pi = 3.14159265
    let n = 255
    let neg = -42
    let byte: u8 = 10u8
    let ok = true

    print(f"{pi:.2} {pi:.0} {f64.nan:.2} {f64.inf:.2}")
    print(f"{n:x} {n:X} {n:04x} {byte:02X}")
    print(f"{42:05} {neg:05} {neg:x} {neg:05x}")
    print(f"{ok ? 1 : 2} {ok ? 1 : 2:04}")
}
//> 3.14 3 nan inf
//> ff FF 00ff 0A
//> 00042 -0042 -2a -002a
//> 1 0001
```

Rules to keep in mind:

- Any single-line expression works inside `{ ... }`, including ternaries without parentheses (`f"{ok ? 1 : 2}"` or `f"{ok ? 1 : 2:04}"`).
- Numbers, `bool`, `char`, `str`, `&str`, and pointers to them can be formatted. Optionals need `else` first (`{port else 80}`).
- Format specifiers are checked at compile time: using `:.2` on an integer, `:x` on a float, precision above `15`, or width outside `1..=64` is a compile error.
- Escape literal braces with `{{` and `}}`. Plain `"..."` strings stay untouched — braces mean nothing in them.
- Values inside `f"..."` are only **read**, left to right, so `name` is still usable afterward. You can't mutate a variable in a later brace while an earlier brace is reading it.
- Passing `f"..."` straight to a `&str` parameter (like `log(f"...")`) works as a shortcut, and the temporary `str` is freed at the end of the statement. You can't bind `let s: &str = f"..."` — write `let s = f"..."`.

---

## Lists, fixed arrays, and maps

### Lists (`[T]`)

Dynamic, growable heap arrays with built-in editing methods:

| Method | What it does |
| :--- | :--- |
| `xs.push(item)`, `xs.pop() -> T?` | Appends an item, or removes and returns the last item |
| `xs.insert(i, item)` | Inserts at `i` and shifts later items up (`i` may equal `xs.len()`; larger index panics) |
| `xs.remove(i) -> T?` | Removes and returns item at `i`, shifting later items down (`none` if out of range) |
| `xs.append(others)` | Moves all items from list `others` onto the end of `xs` |
| `xs.truncate(n)` | Keeps the first `n` items (no-op if `n >= xs.len()`) |
| `xs.clear()` | Removes all items |
| `xs.reverse()`, `xs.swap(i, j)` | Reverses in place, or swaps two slots |
| `xs.contains(value) -> bool` | Checks whether `xs` contains `value` (borrows `value`; zero-alloc `&str` lookup on `[str]`; honors custom `equals`) |
| `xs.join(sep) -> str` | Joins `[str]` or `[&str]` into a new owned `str` separated by `sep` (borrows `sep`) |

```kraken
fn main() {
    let mut nums = [10, 30]
    nums.insert(1, 20)
    nums.append([40, 50])
    nums.reverse()
    let dropped = nums.remove(0) else 0
    nums.truncate(3)

    let fallback = -1
    let maybe = nums.get(10) else &fallback
    print(dropped, nums, maybe)

    nums.clear()
    print(nums.is_empty())
}
//> 50 [40, 30, 20] -1
//> true
```

`xs.contains(value)` never consumes `value` (you can pass either `T` or `&T`, and search a `[str]` with a `&str` literal without allocating), uses structural `==` or custom `fn equals` (including inside generics), and refuses lists of function values just like `==`. `xs.join(sep)` works on `[str]` and `[&str]` and pairs cleanly with `.split()`:

```kraken
struct Tag {
    id: int
    note: str

    fn equals(&self, other: &Tag) -> bool {
        return self.id == other.id
    }
}

fn main() {
    let words = [str("alpha"), str("beta"), str("gamma")]
    let target = str("beta")
    let sep = str("-")

    // Borrows `target` and `sep` without consuming them; `&str` lookup on `[str]` does zero allocation
    print(words.contains("alpha"), words.contains(target), target)
    print(words.join(sep), sep)
    print("a,b,c".split(",").join(" -> "))

    let tags = [Tag(id: 7, note: str("first")), Tag(id: 9, note: str("second"))]
    print(tags.contains(Tag(id: 7, note: str("ignored"))), tags.contains(Tag(id: 8, note: str("first"))))
}
//> true true beta
//> alpha-beta-gamma -
//> a -> b -> c
//> true false
```

`list[i]` is bounds-checked at runtime (with redundant checks elided on provably safe `0..list.len()` loops). Use `.get(i) -> &T?` when an out-of-bounds index should return `none` instead of aborting.

### Fixed-size arrays (`[T; N]`)

Stack-allocated (or inline inside a struct/enum) with compile-time length `N` and zero heap allocation. No `.push()` or `.pop()`, and constant out-of-bounds indices are caught at compile time. Fixed arrays also support `.contains(value)` with the same borrowing, zero-alloc `&str` lookup on `[str; N]`, and custom `equals` rules as lists:

```kraken
fn sum3(xs: &[int; 3]) -> int {
    return xs[0] + xs[1] + xs[2]
}

fn main() {
    let fixed: [int; 3] = [4, 5, 6]
    let labels: [str; 2] = [str("ok"), str("done")]
    let mut zeros = [0u8; 4]
    zeros[2] = 7u8
    print(sum3(&fixed), zeros[2], zeros.len(), fixed.contains(5), labels.contains("done"))
}
//> 15 7 4 true true
```

Note that `&[T]` borrows a dynamic list `[T]`, not a fixed array — a function taking a fixed array specifies its length (`&[T; N]`).

### Maps (`[K: V]`)

Open-addressed hash tables with per-run randomized OS hashing (SipHash-1-3 for strings and 128-bit ints, keyed multiply for smaller ints) so chosen keys can't force hash collisions:

```kraken
fn main() {
    let mut ages: [str: int] = [:]
    ages[str("ada")] = 36
    ages[str("grace")] = 85

    // Lookups on `[str: V]` take `&str` directly with zero allocation (`get` returns `&int?`):
    let fallback = -1
    let ada = ages.get("ada") else &fallback
    print(ada, ages.contains("grace"))

    let removed = ages.remove("ada") else 0
    print(removed, ages.len())
}
//> 36 true
//> 36 1
```

Because hash tables use a random seed per run, **map iteration order is random and changes between runs**. If you need deterministic sorted key order, use `BTreeMap` from [Standard Library](standard-library.md).

To step through a map's keys lazily inside a custom iterator, use **`map.next_key(&mut at) -> &K?`**, where `at: usize` starts at `0` and tracks cursor progress. The map is only locked while the returned key stays in use (mutating the map between calls may skip or repeat keys):

```kraken
struct Keys[K, V] {
    map: &[K: V]
    at: usize

    fn next(&mut self) -> &K? from self.map {
        return self.map.next_key(&mut self.at)
    }
}

fn main() {
    let counts = [10: "a", 20: "b", 30: "c"]
    let mut sum = 0
    for k in Keys(map: &counts, at: 0) {
        sum += *k
    }
    print(sum)
}
//> 60
```

---

## Printing values (`print`)

`print(...)` formats any Kraken value readably out of the box — primitives, lists, fixed arrays, maps, optionals, structs, enums, pointers, and function values:

- Top-level strings and `char`s print unquoted (`hi`, `a`); inside collections, optionals, structs, and enums they are quoted with escapes (`"hi\n"`, `'a'`).
- Lists and fixed arrays print as `[1, 2, 3]`; maps print as `{"a": 1}` (entry order randomized per run).
- Optionals print `none` when empty or the inner value when present.
- Structs print `Name(field: val, ...)`, enums print `Variant` or `Variant(val, ...)`, pointers (`&T`, `&mut T`) dereference automatically, and function values print `<fn>`.

```kraken
struct Player {
    name: str
    hp: int
}

enum Shape {
    Unit
    Circle(float)
}

fn main() {
    let nums = [1, 2, 3]
    let counts: [str: int] = [str("a"): 1]
    let maybe_hit: int? = none
    let player = Player(name: str("Kai"), hp: 100)
    let shape = Shape.Circle(2.5)

    print(nums)
    print(counts)
    print(maybe_hit, &player, shape)
}
//> [1, 2, 3]
//> {"a": 1}
//> none Player(name: "Kai", hp: 100) Circle(2.5)
```

---

## Control flow and loops

### Conditionals

`if` works as both a statement and an expression, and inline ternary `cond ? a : b` is built in:

```kraken
fn main() {
    let score = 92
    let tier = if score >= 90 { "gold" } else { "standard" }
    let label = score >= 50 ? "pass" : "fail"
    print(tier, label)
}
//> gold pass
```

### `while` and `while true`

`while cond { ... }` works as expected, with `break` and `continue`. One nice ergonomic detail: a `while true { ... }` loop with no `break` is recognized as never falling through, so a function ending in one doesn't need a dummy `return` after it:

```kraken
fn find_even(start: int) -> int {
    let mut n = start
    while true {
        if n % 2 == 0 { return n }
        n += 1
    }
}

fn main() {
    print(find_even(7))
}
//> 8
```

### Everything `for` can loop over

| Loop | What each iteration yields |
| :--- | :--- |
| `for i in 0..n` | Half-open integers `0, 1, ..., n - 1` |
| `for x in &list` / `for x in list` | `&T`, or a copy for small auto-copy types like `int` |
| `for x in &mut list` | `&mut T` (edit elements in place) |
| `for k in &map` | Key (`&K`, `&str` for `str` keys, or a copy) |
| `for k, v in &map` | Key and value (`_` skips a name, e.g. `for _, v in &map`) |
| `for k, v in &mut map` | Key (read-only) and `&mut V` |
| `for c in &text` / `for c in "abc"` | Each Unicode scalar as a `char` |
| `for x in iter` / `for x in &mut iter` | Custom iterator via `fn next(&mut self) -> T?` |

```kraken
fn main() {
    let mut nums = [1, 2, 3]
    for n in &mut nums {
        *n *= 10
    }

    let mut counts = ["a": 1, "b": 2]
    for _, v in &mut counts {
        *v += 5
    }

    let mut chars = 0
    for c in "hi!" {
        if c != '!' { chars += 1 }
    }

    print(nums[0], nums[2], counts["a"], counts["b"], chars)
}
//> 10 30 6 7 2
```

Collections stay locked while you're iterating over them, so you can't push or remove entries mid-loop. Keys in a map (`for k in &mut map`) and characters in UTF-8 text (`for c in &mut text`) can't be mutated in place.

Each iteration of a built-in `&mut` loop (`for x in &mut list` or `for _, v in &mut map`) yields an exclusive pointer to a distinct element, so you can **keep** those pointers across iterations (such as pushing them into a `[&mut T]` or tracking the largest slot). The collection stays locked until the kept pointers finish being used, and within a single round `x` can still only be stored once:

```kraken
fn main() {
    let mut scores = [4, 9, 2]
    let mut start = 0
    let mut top = &mut start
    for n in &mut scores {
        if *n > *top { top = n }
    }
    *top = 0
    print(scores)
}
//> [4, 0, 2]
```

Want to make your own type work in a `for` loop? See [Methods, Iterators, and Automatic Closing](methods-iterators-and-closing.md).
