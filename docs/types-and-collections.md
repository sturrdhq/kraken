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

Integer literals support `_` separators, hex (`0xFF`), binary (`0b1010_0101`), octal (`0o755`), and optional type suffixes (`255u8`, `100i32`, `1.5f32`). Untyped integers default to `i64` (`int`), and untyped floats default to `f64` (`float`).

Kraken **never** converts between numeric types silently — `u8 + i32` or `int + float` is a compile error. Use explicit `as` casts instead:

```kraken
fn main() {
    let byte: u8 = 0xFFu8
    let big: i128 = 1_000_000i128
    let widened = (byte as i32) + 1
    let ch: char = 'k'

    print(widened, big, ch, u8.max, i32.min)
}
//> 256 1000000 k 255 -2147483648
```

Built-in numeric constants and helpers:

- `.min` and `.max` on every integer and float type (`u8.max`, `int.min`, `f64.max`)
- `.inf`, `-.inf`, and `.nan` on `f32` and `f64` / `float`
- `.is_nan()`, `.is_inf()`, and `.is_finite()` on floats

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

Useful built-in text methods: `.len()`, `.is_empty()`, `.slice(start, end) -> &str?`, `.trim() -> &str`, `.lines()`, `.copy() -> str`.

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
    let line = f"{name} wrote {n} {(n == 1 ? "file" : "files")}"
    let json = f"{{\"ok\": true, \"count\": {n}}}"

    print(line)
    print(json)
    log(f"done for {name}")    // shortcut for `log(&f"...")`
}
//> Ada wrote 3 files
//> {"ok": true, "count": 3}
//> done for Ada
```

Rules to keep in mind:

- Any single-line expression works inside `{ ... }` (ternaries need parentheses around them because of `:`).
- Numbers, `bool`, `char`, `str`, `&str`, and pointers to them can be formatted. Optionals need `else` first (`{port else 80}`).
- Escape literal braces with `{{` and `}}`. Plain `"..."` strings stay untouched — braces mean nothing in them.
- Values inside `f"..."` are only **read**, left to right, so `name` is still usable afterward. You can't mutate a variable in a later brace while an earlier brace is reading it.
- Passing `f"..."` straight to a `&str` parameter (like `log(f"...")`) works as a shortcut, and the temporary `str` is freed at the end of the statement. You can't bind `let s: &str = f"..."` — write `let s = f"..."`.

---

## Lists, fixed arrays, and maps

### Lists (`[T]`)

Dynamic, growable heap arrays:

```kraken
fn main() {
    let mut nums = [10, 20, 30]
    nums.push(40)
    nums.swap(0, 3)

    let popped = nums.pop() else 0
    let fallback = -1
    let maybe = nums.get(10) else &fallback
    print(nums[0], popped, maybe, nums.len())
}
//> 40 10 -1 3
```

`list[i]` is bounds-checked at runtime (with redundant checks elided on provably safe `0..list.len()` loops). Use `.get(i) -> &T?` when an out-of-bounds index should return `none` instead of aborting.

### Fixed-size arrays (`[T; N]`)

Stack-allocated (or inline inside a struct/enum) with compile-time length `N` and zero heap allocation. No `.push()` or `.pop()`, and constant out-of-bounds indices are caught at compile time:

```kraken
fn sum3(xs: &[int; 3]) -> int {
    return xs[0] + xs[1] + xs[2]
}

fn main() {
    let fixed: [int; 3] = [4, 5, 6]
    let mut zeros = [0u8; 4]
    zeros[2] = 7u8
    print(sum3(&fixed), zeros[2], zeros.len())
}
//> 15 7 4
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

Want to make your own type work in a `for` loop? See [Methods, Iterators, and Automatic Closing](methods-iterators-and-closing.md).
