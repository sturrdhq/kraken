# Generics (`[T]`)

Kraken uses square brackets `[T]` for generic structs, enums, functions, and methods — the same brackets used for lists (`[int]`) and maps (`[str: int]`), so you never have to squint at nested angle brackets `<<<>>>`.

---

## Generic structs, enums, functions, and methods

Put type parameters right after the name. Methods on a generic type automatically have access to the type's parameters and can add their own (like `fn with[U](...)`):

```kraken
struct Stack[T] {
    items: [T]

    fn new() -> Stack[T] {
        return Stack(items: [])
    }

    fn push(&mut self from v, v: T) {
        self.items.push(v)
    }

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
//> Alan 2
```

---

## Type inference vs. explicit `[T]`

Kraken infers type arguments in order from:

1. Call arguments (`Stack(items: [1, 2])`, `count(&[1, 2, 1], &1)`)
2. The expected result type (`let s: Stack[str] = Stack.new()`)
3. Literal defaults (`int` for untyped integers, `float` for untyped floats)

When none of those fix the type, write it explicitly in brackets:

- `Stack[int].new()`
- `make[int]()`
- `box.with[str](x)`
- `Tree[int].Empty`

Type parameter names can't shadow an existing type name or repeat a type parameter from an enclosing struct/enum.

---

## No trait bounds to write

In v0.1, you don't write constraint syntax on `T`. Just use whatever operations your generic body needs (`<`, `+`, `==`, `T.max`, `.copy()`, fields, or methods), and the compiler checks every concrete instantiation:

```kraken
fn max_of[T](a: &T, b: &T) -> &T {
    return *a < *b ? b : a
}

fn main() {
    let x = 10
    let y = 25
    let s1 = str("ada")
    let s2 = str("grace")
    print(max_of(&x, &y), max_of(&s1, &s2))
}
//> 25 grace
```

If someone calls `max_of` with a type that doesn't support `<`, the compiler reports the exact line inside `max_of` along with the concrete type and the call site that triggered it.

Even unused generic functions and structs are checked on their own, so mistakes that are wrong for *every* type show up right away instead of hiding until someone calls them.

---

## Two rules that keep generic code consistent

### 1. Write `from` as if `T` could be a borrow

Because a caller might instantiate `Stack[&str]`, any generic function or method that stores or returns a `T` needs the same `from` clause as one working with `&str` (like `fn push(&mut self from v, v: T)` above).

For non-borrow types like `int` or `str`, that `from` has zero effect — pushing an `int` doesn't lock anything.

### 2. Borrowed items in generic code come as `&T`

Outside generic code, `for x in &[1, 2, 3]` gives you `int` directly. Inside generic code, a `for` loop, `when`, or `else` reading borrowed data always gives `&T` whenever the item's type depends on a type parameter — even if `T` happens to be `int`. Write `*x` to read the value:

```kraken
fn contains[T](xs: &[T], wanted: &T) -> bool {
    for x in xs {
        if *x == *wanted { return true }
    }
    return false
}

fn main() {
    let nums = [1, 2, 3]
    let words = [str("ada"), str("grace")]
    print(contains(&nums, &2), contains(&words, &str("grace")))
}
//> true true
```

`*x` also works on `&str` (reading it as text), so `*a == *b` and `*a < *b` work identically whether `T` is `int`, `str`, or `&str`. When you need a value of type `T` from a borrowed or owned `T` inside generic code, write `x.copy()` — for owned types like `str` it clones the value, and for auto-copy or borrowed types like `int` or `&str` it produces that same `T` (keeping whatever borrows it holds, so functions returning `xs[i].copy()` still carry `from xs`):

```kraken
fn from_list[T](xs: &[T], i: usize) -> T from xs {
    return xs[i].copy()
}

fn main() {
    print(from_list(&["a", "b"], 1), from_list(&[str("c")], 0), from_list(&[1.5], 0))
}
//> b c 1.5
```

---

## Performance and safety guarantees

- **Monomorphization:** Each concrete instantiation (`Stack[int]`, `Stack[str]`) compiles to specialized native C11 code with zero boxing and zero virtual-dispatch overhead.
- **Full per-version checking:** `Stack[&str]` goes through the exact same move, borrow, `.copy()`, and block-depth lifetime checks as hand-written code.
- **Copy propagation:** A generic struct supports `.copy()` if all of its fields do (so `Stack[int]` can `.copy()`, while `Stack[&mut int]` cannot).
- **No infinite expansion:** Recursive generic instantiations that would expand forever — like `fn grow[T](x: T) { grow([x]) }` — are rejected at compile time (caps: 48 nested type layers and 2,000 instantiations per declaration):

```kraken error
fn grow[T](x: T) {
    grow([x])
}

fn main() {
    grow(1)
}
```

```text
error: `grow` would need endless versions, because each one uses another one with a new type
```
