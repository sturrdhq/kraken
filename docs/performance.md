# Performance

Kraken compiles `.kr` source straight to C11 and `clang -O3` with no garbage collector, no runtime VM, and no stack-unwinding tables. Most of its speed comes from the compiler and runtime automatically — and a few simple habits keep hot loops close to hand-written C.

---

## 1. Build modes and overflow flags

`kraken run` and `kraken build` default to **`--release`** (`clang -O3`), while `kraken test` defaults to **`--debug`** (`-O0 -g`, with integer overflow checks on):

| Flag | Optimization | Integer overflow (`+`, `-`, `*`, unary `-`) |
| :--- | :--- | :--- |
| `--release` (default for `run`/`build`) | `clang -O3` | Wraps with `--overflow=auto` (default) |
| `--debug` (default for `test`) | `clang -O0 -g` | Panics with `--overflow=auto` (default) |
| `--overflow=check` | Keeps current mode | Panics on overflow even in `--release` |
| `--overflow=wrap` | Keeps current mode | Wraps on overflow even in `--debug` |

Division/remainder by zero and signed `MIN / -1` or `MIN % -1` always panic regardless of `--overflow`. When a hot algorithm intentionally wraps (like hashing or checksums), use `.wrapping_add` / `.wrapping_sub` / `.wrapping_mul` so it stays fast and works identically in `--debug` and `--release`.

To inspect what the compiler actually emits for a hot function, run:

```sh
kraken ir file.kr       # typed Middle IR (kIR) showing explicit drops and /*unchecked*/ indexes
kraken emit-c file.kr   # generated C11 source
```

---

## 2. Write loops that trigger bounds-check elision

Indexing `xs[i]` is bounds-checked by default so out-of-bounds bugs panic cleanly instead of corrupting memory. Inside `for i in start..end`, the compiler automatically elides bounds checks (marked `/*unchecked*/` in `kraken ir`) whenever:

- `start` is a non-negative integer literal (`0..xs.len()`, `1..xs.len()`, `2..n`),
- `end` is either `xs.len()` directly or an immutable local alias `let n = xs.len()` (as long as `xs` is not mutated before the loop), and
- `xs` is either a fixed array `[T; N]` or a dynamic list `[T]` whose length cannot change inside the loop body.

Reading elements, updating elements in place (`xs[i] = ...`), and `xs.swap(i, j)` all preserve elision; calling `.push()`, `.pop()`, `.remove()`, `.clear()`, or reassigning `xs` keeps full bounds checks on automatically.

```kraken
fn prefix_sums(xs: &mut [int]) {
    // `1..xs.len()` elides bounds checks on `xs[i]`
    for i in 1..xs.len() {
        xs[i] += xs[i - 1]
    }
}

fn reverse_pairs(xs: &mut [int]) -> int {
    // Immutable length alias `let n = xs.len()` also elides checks on `xs[i]` (even with `.swap()`)
    let n = xs.len()
    let mut sum = 0
    for i in 0..n {
        sum += xs[i]
        if i % 2 == 1 {
            xs.swap(i - 1, i)
        }
    }
    return sum
}

fn main() {
    let mut vals = [1, 2, 3, 4]
    prefix_sums(&mut vals)
    print("prefix:", vals)

    let sum = reverse_pairs(&mut vals)
    print("swapped:", vals, "sum:", sum)
}
//> prefix: [1, 3, 6, 10]
//> swapped: [3, 1, 10, 6] sum: 20
```

---

## 3. Stream text lines with zero allocation

Writing `for line in text.lines()` (or `for line in &text.lines()`, on `str`, `&str`, `&mut str`, or temporary chains like `raw.trim().lines()`) does **not** allocate a `[&str]` list. The compiler lowers it directly to a streaming byte-cursor loop (`LinesNext`) that yields zero-copy `&str` slices straight out of the existing buffer, handling both `\n` and `\r\n` identically to materialized `let parts = text.lines()`.

Pair it with `.parse_int()`, which uses a fast inline path for integers up to 18 digits (falling back to checked parsing for 19+ digits):

```kraken
fn sum_lines(raw: &str) -> int {
    let mut total = 0
    for line in raw.trim().lines() {
        total += line.trim().parse_int() else 0
    }
    return total
}

fn main() {
    let report = str("  100\n250\r\n-50\n400  ")
    print(sum_lines(&report))
}
//> 700
```

Only bind `let all = text.lines()` when you genuinely need random indexing or the total line count up front.

---

## 4. Bounded-memory `O(n)` radix sort for primitives

Calling `sort(&mut xs)` from [`std/collections`](standard-library.md#collections) automatically gets an `O(n)` compiler specialization for all **12 primitive integer and IEEE-754 float types** (`i8`, `u8`, `i16`, `u16`, `i32`, `u32`, `i64`, `u64`, `isize`, `usize`, `f32`, `f64`) with at least 256 elements (or at least 256 non-`nan` float elements) — in **strictly bounded `O(1)` heap scratch (`<= 512 KB`)**:

- **`i8` / `u8`:** `0` bytes of heap scratch (stack counting sort + `memset`).
- **`i16` / `u16`:** `<= 128 KB` 2-pass LSD up to 65,536 elements; single-pass 16-bit counting sort (`256 KB` / `512 KB`) above.
- **32-bit and 64-bit integers and floats (`i32`, `u32`, `i64`, `u64`, `isize`, `usize`, `f32`, `f64`):** single bounded scratch buffer (`<= 256 KB` for 4-byte types, `<= 512 KB` for 8-byte types) using in-place block-buffered MSD (**IPS2Ra**) above 65,536 elements and L2-resident LSD below. Floats transform in place without any `O(n)` auxiliary buffer, and `nan` values always sort to the end.
- **Shorter lists (`< 256`) and non-primitive types (`str`, `&str`, `char`):** fall through directly to in-place PDQSort with zero scratch allocation.

```kraken
import { binary_search, is_sorted, sort } from "std/collections"

fn main() {
    let mut nums: [int] = []
    for i in 0..300 {
        nums.push((i * 73) % 300)
    }

    sort(&mut nums)
    let pos = binary_search(&nums, &150) else 999
    print(is_sorted(&nums), nums[0], nums[299], pos)
}
//> true 0 299 150
```

---

## 5. Borrow to avoid copies

Every `.copy()` on a `str`, `[T]`, or `[K: V]` allocates. Prefer borrowing wherever a function only reads data:

- Take `&str` and `&T` parameters instead of owned `str` / `T`.
- Use Kraken's built-in zero-allocation `&str` lookups on owned-string collections: `map.get("key")`, `map.contains("key")`, `list.contains("key")`, and `arr.contains("key")` all take `&str` directly without allocating a temporary `str`.
- Across concurrent M:N tasks in [`std/sync`](standard-library.md#sync), wrap read-only tables or config in `Shared[T]` and pass `.clone_handle()` (an atomic refcount increment instead of deep-copying per task).

```kraken
fn count_hits(allowed: &[str], weights: &[str: int], probes: &[&str]) -> int {
    let mut score = 0
    for key in probes {
        if allowed.contains(key) {
            let w = weights.get(key) else { continue }
            score += *w
        }
    }
    return score
}

fn main() {
    let allowed = [str("fast"), str("safe")]
    let weights = [str("fast"): 10, str("safe"): 20, str("ignored"): 99]
    let probes: [&str] = ["fast", "ignored", "safe"]
    print(count_hits(&allowed, &weights, &probes))
}
//> 30
```

---

## 6. Contiguous data, allocator, `restrict`, and I/O

Four lower-level details that pay off automatically when you lay data out cleanly:

- **Keep hot data contiguous:** dynamic lists `[T]` and fixed stack arrays `[T; N]` store elements inline in contiguous memory for CPU cache locality. Recursive structs (`Node?`) and enums (`Tree`) box automatically when needed — great for ASTs and trees, but in tight numeric inner loops prefer flat `[T]` lists, fixed `[T; N]` arrays, or `Pool[T]` from [`std/collections`](standard-library.md#collections).
- **Headerless small-object allocator:** because Kraken statically knows the byte size of every allocation at `free`/`realloc` time, objects up to 512 bytes come from 16-byte-aligned thread-local slabs and free lists with zero per-object header overhead (and cross-thread frees recycle via shared batch lists).
- **`restrict` pointers and zero unwind tables:** compile-time `&mut` exclusivity lets C11 emit `restrict`, giving LLVM aliasing guarantees for hoisting and auto-vectorization, and abort-on-panic avoids unwind tables completely.
- **Low-syscall networking (`std/net`):** the edge-triggered `kqueue`/`epoll` reactor uses `kevent.data` / short-read read-skip (skipping redundant empty `read` syscalls after short reads) and idle-worker polling so small network responses minimize kernel crossings.
