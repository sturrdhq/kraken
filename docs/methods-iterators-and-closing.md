# Methods, Iterators, and Automatic Closing

Kraken doesn't have separate `impl` blocks or a giant trait hierarchy. Methods live right inside `struct` and `enum` declarations, and three special method names hook cleanly into built-in language features: `equals` (for `==`), `next` (for `for` loops), and `auto fn close` (for deterministic resource cleanup).

---

## Methods inside `struct` and `enum`

Put functions directly inside a `struct` or `enum`, after its fields or variants. The first parameter chooses how the method uses the value — the exact same three choices as any other parameter:

- `&self` — reads the value (read-only borrow)
- `&mut self` — edits the value in place (exclusive borrow; needs `let mut` or `&mut`)
- `self` — takes ownership and consumes the value
- No `self` — a type-level function, called as `Type.name(...)`

```kraken
struct Counter {
    name: str
    count: int

    fn new(name: str) -> Counter {
        return Counter(name: name, count: 0)
    }

    fn is_empty(&self) -> bool {
        return self.count == 0
    }

    fn add(&mut self, by: int) {
        self.count += by
    }

    fn finish(self) {
        print(self.name, "ended at", self.count)
    }
}

fn main() {
    let mut visits = Counter.new(str("visits"))
    visits.add(3)
    print(visits.is_empty(), visits.count)
    visits.finish()
}
//> false 3
//> visits ended at 3
```

A few small details:

- Method calls borrow automatically — write `visits.add(3)`, not `(&mut visits).add(3)`.
- Methods work on variables, struct fields (`app.visits.add(1)`), list items (`all[0].add(1)`), and pointers. A method taking `self` by value is checked just like a standalone function with the same parameters, and cannot be called directly through a pointer (`&T` / `&mut T`) — call `.copy()` first or move the value out with `.take()` or `replace(&mut slot, new_val)`.
- `self` and `from` are ordinary identifiers everywhere else, not reserved keywords.
- A method can share a name with a field, but can't be named `copy` (every type already has built-in `.copy()`) or match one of its enum's variants.

---

## Custom equality (`equals`)

By default, `==` compares every field of a struct or enum. If a type has internal layout details that shouldn't affect equality (like a ring buffer's starting offset or a case-insensitive wrapper), define `fn equals(&self, other: &Type) -> bool`:

```kraken
struct Ring {
    items: [int]
    start: usize

    fn at(&self, i: usize) -> int {
        return self.items[(self.start + i) % self.items.len()]
    }

    fn equals(&self, other: &Ring) -> bool {
        if self.items.len() != other.items.len() { return false }
        for i in 0..self.items.len() {
            if self.at(i) != other.at(i) { return false }
        }
        return true
    }
}

fn main() {
    let a = Ring(items: [1, 2, 3], start: 0)
    let b = Ring(items: [3, 1, 2], start: 1)
    let c = Ring(items: [1, 2, 4], start: 0)
    print(a == b, a != c)
}
//> true true
```

Rules for `equals`:

- `a == b` calls `equals`, and `a != b` returns the opposite. It also propagates automatically into `[Ring]`, `Ring?`, `list.contains(...)`, `[T; N].contains(...)`, structs/enums holding a `Ring`, and generic `*a == *b`.
- The signature is always `fn equals(&self, other: &Type) -> bool` (no `pub` needed, since `==` works everywhere).
- `self` and `other` are pointers to the actual values, so `self == other` compares addresses as a fast-path identity check.
- Writing `*self == *other` inside `equals` is a compile error (it would recurse forever).
- In generic types (like a generic `Ring[T]`), `equals` is only compiled if the program actually compares that instantiation with `==` — so a `Ring[fn(int)]` works fine as long as nothing compares it.

---

## Custom `for` iterators (`next`)

Any type with `fn next(&mut self) -> T?` works directly in a `for` loop:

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
    for x in Countdown(n: 3) {
        print(x)
    }
}
//> 3
//> 2
//> 1
```

Under the hood, `for x in it { ... }` is shorthand for:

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
    {
        let mut it = Countdown(n: 3)
        while true {
            let x = it.next() else { break }
            print(x)
        }
    }
}
//> 3
//> 2
//> 1
```

How ownership works with custom iterators:

- **`for x in walk`** moves `walk` into the loop and frees (or closes) it when the loop finishes, including on `break` or `return`.
- **`for x in &mut walk`** borrows `walk`, so you can keep using it after the loop and pick up right where it left off. (`for x in &walk` is an error because `next` needs `&mut self`.)
- **Keeping items from built-in `&mut` loops:** when looping over a list with `for item in &mut xs`, each round yields a distinct mutable borrow, so you can store those `&mut` items in an outer list (`kept.push(item)`) while `xs` stays locked until `kept` is done.
- **Iterating maps lazily with `map.next_key(&mut at)`:** custom iterators over a hash map `[K: V]` can step through keys one at a time using `self.map.next_key(&mut self.at) -> &K?` (with `from self.map` on `next`) — see the `Keys` iterator in [Types, Text, and Collections](types-and-collections.md#maps-k-v).
- **Returning borrows from `next`:** Add `from self.text` (`fn next(&mut self) -> &str? from self.text`) if you want yielded items to borrow from an underlying field and outlive each iteration. Without `from`, each yielded borrow points into `self` and must finish before the next round.
- `next` cannot declare `fails` or take extra parameters (for fallible iteration, write `while true` with `try`). Mark `pub fn next` if other modules should loop over your type.

```kraken
fn main() {
    let mut labels = [str("a"), str("b"), str("c")]
    let mut kept: [&mut str] = []
    for item in &mut labels {
        kept.push(item)
    }
    kept[1].push_str("-updated")
    print(labels)
}
//> ["a", "b-updated", "c"]
```

---

## Automatic closing (`auto fn close`)

Some values represent resources that must be released reliably — files, sockets, locks, or scoped timers. Add `auto fn close(self)` to a struct, and Kraken calls it automatically the moment the value goes out of scope:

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
    b.close()          // close early
    print("working")
}                      // `a` closes automatically here
//> stopped b
//> working
//> stopped a
```

What to know about `auto fn close`:

- **Runs exactly once:** Fires on block exit, `return`, `fail`, `try`, `break`, `continue`, variable reassignment, and when any enclosing struct, enum, optional, list, or map drops. A value moved elsewhere closes at its new owner.
- **Early close:** Calling `b.close()` takes `self` by value, so `b` can't be used afterward.
- **Errors on close:** `auto fn close(self) fails E` is allowed. Calling `f.close()` early surfaces the error so you handle it with `else` or `try`; when `close` runs implicitly on scope exit, there is no caller to handle the error so it is ignored. Call `.close()` explicitly whenever the error matters.
- **Order:** Variables close in reverse declaration order (newest first). A struct closes before its own fields do; fields close in declaration order, and list elements from first to last. Closing order is unspecified for hash-map entries and values inside recursive types.
- **Temporary values:** A bare `Timer(name: str("x"))` closes at the end of its statement, and a temporary created inside an `if` or `while` condition closes before the body runs. Bind it (`let _guard = Timer(...)` or `let _ = Timer(...)`) to keep it alive until the end of the block.
- **No `.copy()` and no self-recursion:** A type with `auto fn close` (or any struct/container holding one) cannot be `.copy()`-ed, because a copy would close the same resource twice. Inside `close`, fields can be used normally and `self` cannot be moved away as a whole. A closing struct cannot contain itself directly (though a recursive type can hold a closing struct).
- **Visibility:** `pub auto fn close(self)` lets other modules call `.close()` early; automatic closing on drop always runs either way.
- **Panics:** A panic aborts the process immediately without running `close`.

### Closing counts as a borrow use

Because `close` can read or mutate any borrows held by the struct, the borrow checker treats scope exit as one more use of the value. Anything it borrows stays locked until it closes, and if `close` stores one borrowed field into another `&mut` field, the enclosing function needs a matching `from`:

```kraken
struct Note {
    lines: &mut [&str]
    text: &str

    auto fn close(self) {
        self.lines.push(self.text)
    }
}

fn add(lines: &mut [&str] from text, text: &str) {
    Note(lines: lines, text: text)   // closes at end of statement, pushing `text` into `lines`
}

fn main() {
    let msg = str("hello")
    let mut log: [&str] = []
    add(&mut log, &msg)
    print(log[0])
}
//> hello
```

Types with `auto fn close` that hold no borrows have none of these borrow constraints.
