# A 5-Minute Tour

If you already know Python, TypeScript, Go, Rust, or C, this page gives you the whole vibe of Kraken in five minutes. Every example below is real, runnable Kraken.

---

## 1. Variables, formatted text, and zero magic casts

`let` bindings are immutable by default. Add `mut` when you want to reassign or mutate a value. Semicolons are optional, and `f"..."` builds an owned formatted `str`:

```kraken
fn main() {
    let app = "kraken"
    let mut count = 2
    count += 1

    let ratio = (count as float) / 4.0
    print(f"{app}: {count} items ({ratio:.2})")
}
//> kraken: 3 items (0.75)
```

Notice `count as float`: Kraken never silently mixes integers and floats (or different integer widths). If a conversion happens, you can see it right there.

---

## 2. Structs, methods, and borrows

Methods go right inside the `struct` or `enum` — there is no separate `impl` block. You borrow with `&` (read-only) and `&mut` (mutable), and pass by value to move ownership:

```kraken
struct Counter {
    label: str
    value: int

    fn new(label: &str) -> Counter {
        return Counter(label: label.copy(), value: 0)
    }

    fn add(&mut self, n: int) {
        self.value += n
    }

    fn summary(&self) -> str {
        return f"{self.label}: {self.value}"
    }
}

fn main() {
    let mut hits = Counter.new("requests")
    hits.add(4)
    hits.add(6)
    print(hits.summary())
}
//> requests: 10
```

When `main` ends, `hits` and its `label` string are freed automatically — no garbage collector, no `free()` calls.

---

## 3. Optionals instead of `null`

There is no global `null`. Anything that can be empty puts a `?` on its type (`int?`, `User?`). You unwrap it with `else` before touching the value:

```kraken
fn largest(nums: &[int]) -> int? {
    if nums.is_empty() { return none }
    let mut top = nums[0]
    for n in nums {
        if n > top { top = n }
    }
    return top
}

fn main() {
    let nums = [3, 9, 4]
    let top = largest(&nums) else { return }
    let empty_top = largest(&[]) else 0
    print(top, empty_top)
}
//> 9 0
```

---

## 4. Errors right in the signature

Functions that can fail declare `fails ErrorType`. Success paths use plain `return` (no `Ok(...)` wrapper), error paths use `fail`, and callers handle errors with `else` or propagate them with `try`:

```kraken
fn divide(a: float, b: float) -> float fails &str {
    if b == 0.0 {
        fail "cannot divide by zero"
    }
    return a / b
}

fn ratio_percent(a: float, b: float) -> float fails &str {
    let r = try divide(a, b)
    return r * 100.0
}

fn main() {
    let ok = ratio_percent(3.0, 4.0) else 0.0
    let bad = ratio_percent(1.0, 0.0) else err {
        print("failed:", err)
        return
    }
    print(ok, bad)
}
//> failed: cannot divide by zero
```

---

## 5. Enums, `when`, and recursive types without `Box`

Tagged enums hold typed data on each variant, and `when` makes sure at compile time that you didn't forget a case. Best part: recursive types work directly with no `Box` wrapper, and they drop iteratively so deep trees never blow the call stack:

```kraken
enum Expr {
    Num(int)
    Add(Expr, Expr)
    Times(Expr, Expr)
}

fn eval(e: &Expr) -> int {
    when e {
        Num(n) { return n }
        Add(a, b) { return eval(a) + eval(b) }
        Times(a, b) { return eval(a) * eval(b) }
    }
}

fn main() {
    let sum = Expr.Add(Expr.Num(3), Expr.Num(4))
    let tree = Expr.Times(Expr.Num(2), sum)
    print(&tree, "=", eval(&tree))
}
//> Times(Num(2), Add(Num(3), Num(4))) = 14
```

---

## 6. Collections and loops

Lists are `[T]`, fixed stack arrays are `[T; N]`, and hash maps are `[K: V]`. You can loop over ranges, lists, maps (`for k, v in &map`), text (`for c in &text`), and your own iterators:

```kraken
fn main() {
    let mut scores = ["ada": 10, "grace": 12]
    scores["alan"] = 15

    let mut total = 0
    for _, score in &scores {
        total += score
    }

    let mut letters = 0
    for c in "kraken" {
        if c != ' ' { letters += 1 }
    }

    print(total, letters)
}
//> 37 6
```

---

## Ready to dig deeper?

- [For Rust, Go, and C++ Devs](for-rust-go-cpp-devs.md) & [Cheat Sheet](cheat-sheet.md) — fast mental-model map and one-page syntax lookup.
- [Types, Text, and Collections](types-and-collections.md) — every primitive, `f"..."` specifiers, arrays, maps, and loop forms.
- [Ownership and Borrowing](ownership-and-borrowing.md) & [Where Borrows Come From (`from`)](from-clauses.md) — memory safety with no GC and no `'a`.
- [Standard Library](standard-library.md), [Concurrency Guide](concurrency.md), [Testing](testing.md), [Performance](performance.md), and [Safety and Proofs](safety-and-proofs.md).
