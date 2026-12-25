# Where Borrows Come From (`from`)

Most of the time you never think about lifetimes in Kraken — block-depth tracking handles local borrows automatically. The one place the compiler needs to know a bit more is when a function **returns a borrow** or **stores a borrow into a `&mut` parameter**.

Instead of Rust's `<'a, 'b>` annotations, Kraken uses a plain-English `from` clause.

---

## The defaults (when you don't need `from` at all)

When a function returns a borrow (like `&str`, `&User`, or a struct containing borrows), Kraken picks the safest default automatically:

| Function kind | Default: result may borrow from |
| :--- | :--- |
| Standalone `fn` (no `self`) | Every parameter whose type could hold that borrow |
| Method (`&self`, `&mut self`, `self`) | `self` (by-value `self` methods follow the same borrow/store rules as a standalone function with those parameters) |
| Either one with `from a, b` | Only `a` and `b` |

For single-input functions and most methods, the default is already exact — no `from` needed:

```kraken
fn first_word(s: &str) -> &str {
    return s.slice(0, 5) else s
}

fn main() {
    let text = str("hello world")
    print(first_word(&text))
}
//> hello
```

String literals and other static constants live at depth `0`, so returning `"fallback"` never needs a `from`.

---

## Narrowing returned borrows with `from`

Say a function takes two borrowed inputs, `names` and `key`, and only ever returns a slice from `names`.

Without `from names`, the compiler has to assume the return value could point into *either* `names` or `key` — which keeps `key` locked while the result is in use. Adding `from names` tells the caller (and gets verified against the body) that only `names` stays locked:

```kraken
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

    key = str("Grace")     // allowed because `found` only borrows from `names`
    print(found, key)
}
//> Alan Grace
```

The compiler checks the function body against your `from` clause. If the body actually returns a borrow from a parameter you left out, you get a compile error telling you what's missing:

```kraken error
fn pick_or_key(names: &[str], key: &str) -> &str from names {
    for name in names {
        if name == key { return name }
    }
    return key
}

fn main() {
    let names = [str("Ada")]
    print(pick_or_key(&names, "Alan"))
}
```

```text
error: `pick_or_key` can return a borrow from `key`, but its `from` doesn't list it: write `-> &str from names, key`
```

### `from` on `fails` too

If a function returns a borrow *and* can fail with a borrow, both sides can specify their own `from`:

```kraken
fn lookup(text: &str, path: &str) -> &str from text fails &str from path {
    if text.is_empty() { fail path }
    return text.slice(0, 4) else text
}

fn main() {
    let src = str("kraken")
    let mut file = str("app.kr")
    let head = lookup(&src, &file) else err {
        print("empty:", err)
        return
    }
    file = str("other.kr")   // `file` is free because `head` only came from `src`
    print(head, file)
}
//> krak other.kr
```

---

## Borrowing from one specific field (`from p.text`)

You can narrow `from` down to a single field on a parameter, like `from p.text`. Only that field stays locked — the rest of the struct can still be mutated or even dropped!

This is especially handy for parsers and lexers: if `p.text` is itself a `&str`, a token returned `from p.text` can outlive the `Parser` struct itself:

```kraken
struct Parser {
    text: &str
    pos: usize

    fn next_chunk(&mut self) -> &str from self.text {
        let out = self.text.slice(self.pos, self.pos + 3) else self.text
        self.pos += out.len()
        return out
    }
}

fn main() {
    let input = str("abcdef")
    let mut p = Parser(text: &input, pos: 0)
    let a = p.next_chunk()
    let b = p.next_chunk()   // works: `a` borrows `input` via `p.text`, not `p.pos`
    print(a, b)
}
//> abc def
```

---

## Values moved out of a `&mut` (and `replace`)

When a function or method takes `&mut` and **moves an owned value out** of it (using `.pop()`, `.remove()`, `.take()`, or built-in `replace(&mut place, new_val)`), the returned value keeps whatever borrows it already held — and does **not** lock the `&mut` container:

```kraken
struct Pair {
    view: &str
    owned: str
}

struct Queue {
    items: [Pair]
    name: str

    // Moves a `Pair` out of `self.items` -> `self` stays unlocked for callers.
    fn next(&mut self) -> Pair? {
        return self.items.pop()
    }

    // Builds a new `Pair` borrowing `self.name` -> requires `from self.name`.
    fn header(&mut self) -> Pair from self.name {
        return Pair(view: &self.name, owned: str("header"))
    }
}

fn main() {
    let text = str("hello")
    let mut queue = Queue(items: [Pair(view: &text, owned: str("first"))], name: str("jobs"))

    let popped = queue.next() else { return }
    // `queue` is free to mutate even while `popped` is still in use (`text` stays locked).
    queue.items.push(Pair(view: "second", owned: str("next")))
    let old_name = replace(&mut queue.name, str("done"))

    print(popped.view, popped.owned, "|", old_name, "->", queue.name)
    let hdr = queue.header()
    print(hdr.view, hdr.owned)
}
//> hello first | jobs -> done
//> done header
```

Key rules here:

- **The signature decides it:** `&mut self` holds a list of `Pair`s, so returning `Pair` or `Pair?` means a value was moved out of `self`. The body cannot cheat by returning a new `Pair` pointing into `self` unless it adds a field `from` (like `from self.name` on `header`).
- **Existing borrows stay tracked:** `popped` still keeps `text` locked while `popped` is in use, even though `queue` itself is free.
- **`replace(&mut place, new_val) -> T`** swaps `new_val` into any mutable variable, struct field, or list slot and returns the old value — keeping the old value's borrows intact without locking `place`.

---

## Storing a borrow in a `&mut` parameter

When a function saves a borrow inside one of its `&mut` parameters (like pushing `&str` slices into an output list), the parameter has to declare where those stored borrows come from:

```kraken
struct Words {
    all: [&str]

    fn add(&mut self from text, text: &str) {
        self.all.push(text)
    }
}

fn collect(out: &mut [&str] from text, text: &str) {
    for line in text.lines() {
        out.push(line)
    }
}

fn main() {
    let text = str("one\ntwo")
    let mut lines: [&str] = []
    collect(&mut lines, &text)

    let mut words = Words(all: [])
    words.add(&text)
    print(lines.len(), words.all.len())
}
//> 2 1
```

After `collect(&mut lines, &text)`, `text` stays locked for as long as `lines` is used — so you can't mutate or drop `text` while `lines` still holds slices into it.

Without `from text`, trying to push `line` into `out` is a compile error:

```kraken error
fn collect_bad(out: &mut [&str], text: &str) {
    for line in text.lines() {
        out.push(line)
    }
}

fn main() {
    let text = str("one\ntwo")
    let mut lines: [&str] = []
    collect_bad(&mut lines, &text)
}
```

```text
error: this stores a borrow from `text` in `out`, so the signature has to say so: `out: &mut [&str] from text`
```

If a function stores owned **copies** instead (`out.push(line.copy())` into a `&mut [str]`), no borrow is stored, so no `from` is needed.

---

## Two safety rules worth knowing

Kraken's checker also prevents two sneaky dangling-pointer traps automatically:

1. **No self-referential values:** a struct can't store a pointer into its own fields (`n.r = &n.items[0]` is rejected, because moving or dropping `n` would dangle `n.r`).
2. **No hidden cross-field links inside one `&mut` parameter:** `fn f(p: &mut Pair) { p.a.push(&p.b[0]) }` is rejected because the signature wouldn't warn callers that `p.a` now points into `p.b`. Take the two parts as separate parameters with `from` instead.

And remember: propagation is **type-directed**. A function like `fn describe(s: &Shape) -> &str` where `Shape` only holds floats never locks `s`, because a `Shape` can't hold a `&str` to begin with.
