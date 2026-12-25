# Ownership and Borrowing

Kraken gives you compile-time memory safety with no garbage collector and no `'a` lifetime syntax.

The whole memory model comes down to two ideas:

1. Every value has **one owner**, and its memory is freed the moment that owner's block ends.
2. You can **borrow** a value with `&` (read-only) or `&mut` (exclusive edit) without giving up ownership.

That's the rule everywhere in Kraken — for local variables, function parameters, struct fields, and collections.

---

## One owner, freed at scope exit

When you create a value that owns heap memory (like a `str`, a list `[T]`, a map `[K: V]`, a struct, or an enum), the variable you bind it to owns it. Once that variable leaves its `{ ... }` block, the compiler frees it automatically.

Passing an owned value to a function **moves** ownership into that function. After a move, the original variable is done — trying to use it again is a compile error, not a runtime crash.

```kraken error
struct User {
    name: str
    age: int
}

fn save(u: User) {
    print("saved", u.name)
}

fn main() {
    let alice = User(name: str("Alice"), age: 25)
    save(alice)
    print(alice.age)
}
```

```text
error: use of moved value `alice`
  --> moved.kr:13:11
   |
13 |     print(alice.age)
   |           ^^^^^

1 error, 0 warnings
```

`save` took ownership of `alice` and freed it when `save` returned, so line 13 would have read freed memory. Kraken stops you before the program ever compiles.

### What copies automatically vs. what moves

Small, cheap values copy automatically on assignment or function calls:

- All integers (`int`, `i8`..`i128`, `u8`..`u128`, `isize`, `usize`) and floats (`float`, `f32`, `f64`)
- `bool` and `char`
- Read-only views and borrows (`&str`, `&T`)
- Function values (`fn(...)`)
- Fixed arrays `[T; N]` and optionals `T?` whose element type auto-copies

Everything that owns dynamic data — `str`, `[T]`, `[K: V]`, structs, enums — **moves** by default. `&mut T` also moves (an exclusive pointer can never be duplicated).

If you actually want a full copy of a struct, string, or list, say so with `.copy()`:

```kraken
struct User {
    name: str
    age: int
}

fn save(u: User) {
    print("saved", u.name)
}

fn main() {
    let alice = User(name: str("Alice"), age: 25)
    save(alice.copy())
    print("still here:", alice.name, alice.age)
}
//> saved Alice
//> still here: Alice 25
```

Because copies are explicit, you never accidentally clone a giant list or struct in a hot loop without noticing.

---

## Look, change, or take (`&T`, `&mut T`, `T`)

You can always tell what a function is going to do with your value right from the call site — you don't have to open its definition to check:

| Parameter type | Call site | What happens |
| :--- | :--- | :--- |
| `u: &User` | `show(&alice)` | **Read-only borrow.** Zero copy. Many callers can read at once. |
| `u: &mut User` | `birthday(&mut alice)` | **Mutable borrow.** Zero copy. Edits your `let mut` value in place. Exclusive. |
| `u: User` | `save(alice)` | **Move.** Gives ownership to `save`. `alice` is gone after the call. |

Here are all three in one program:

```kraken
struct User {
    name: str
    age: int
}

fn show(u: &User) {
    print(u.name, "is", u.age)
}

fn birthday(u: &mut User) {
    u.age += 1
}

fn save(u: User) {
    print("saved", u.name)
}

fn main() {
    let mut alice = User(name: str("Alice"), age: 25)
    show(&alice)           // read-only borrow
    birthday(&mut alice)   // mutable borrow, edits in place
    show(&alice)           // still owned by main
    save(alice)            // moved to save, freed when save ends
}
//> Alice is 25
//> Alice is 26
//> saved Alice
```

Field access through a borrow (`u.name`, `u.age`) auto-dereferences, so you don't have to write `(*u).age`. For primitives or replacing a whole value through a pointer, use `*p`:

```kraken
fn bump(n: &mut int) {
    *n += 10
}

fn main() {
    let mut score = 5
    bump(&mut score)
    print(score)
}
//> 15
```

> **Quick note on `==` with pointers:** `&str == &str` compares text content (and `str == &str` works directly too). For other pointer types (`&User`, `&int`), `pa == pb` compares memory addresses; write `*pa == *pb` to compare the pointed-to values.

---

## Many readers, or one writer

The core aliasing rule is simple: a value can have **as many `&` readers as you want**, OR **one `&mut` writer**, never both at the same time.

- To take `&mut x`, the variable has to be declared `let mut`.
- You can't take `&mut` through an immutable `&` (behind a `&`, everything is read-only).
- You can't pass the same variable twice to a call if either argument is `&mut`:

```kraken error
fn add_both(a: &mut int, b: &mut int) {
    *a += 1
    *b += 1
}

fn main() {
    let mut n = 10
    add_both(&mut n, &mut n)
}
```

```text
error: cannot borrow `n` multiple times in the same call when one borrow is `&mut`
 --> alias.kr:8:22
  |
8 |     add_both(&mut n, &mut n)
  |                      ^^^^^^
  = help: a value being changed with `&mut` can only be passed once

1 error, 0 warnings
```

This rule isn't just for safety — it also helps performance. Because the compiler proves `&mut` pointers never alias, Kraken emits C11 `restrict` pointers so `clang -O3` can optimize and vectorize loops aggressively.

---

## Borrows end at their last use

While a borrow is active, the owner is **locked** so nothing can move it or reallocate its memory out from under the pointer.

For example, `first` borrows an item inside `names`. Pushing to `names` might resize the backing buffer and invalidate `first`, so the compiler refuses it:

```kraken error
fn main() {
    let mut names = [str("Ada"), str("Alan")]
    let first = &names[0]
    names.push(str("Grace"))
    print(first)
}
```

```text
error: cannot push into `names` while it is borrowed
 --> locked.kr:4:5
  |
4 |     names.push(str("Grace"))
  |     ^^^^^^^^^^^^^^^^^^^^^^^^

1 error, 0 warnings
```

The nice part is that locks are **non-lexical**: they end at the borrow's **last use**, not at the end of the `{ ... }` block. Swap lines 4 and 5, and `names` unlocks right after `print(first)`:

```kraken
fn main() {
    let mut names = [str("Ada"), str("Alan")]
    let first = &names[0]
    print(first)                // last use of `first` -> `names` unlocks here
    names.push(str("Grace"))    // totally fine now
    print(names.len())
}
//> Ada
//> 3
```

The same applies to conditions: if a borrow is only used inside an `if`, ternary, or `when` condition, it releases before the body runs:

```kraken
fn main() {
    let mut xs = [1, 2]
    let first = &xs[0]
    if *first == 1 {
        xs.push(3)
    }
    print(xs.len())
}
//> 3
```

Inside a `for` loop over a collection (`for x in &names { ... }`), the collection stays locked until the loop finishes, so you can't push or remove entries mid-iteration.

---

## Separate struct fields borrow independently

Kraken tracks borrows by `(variable, field path)`, not just whole variables. You can borrow one field of a struct while mutating another field of the same struct — directly or through a `&mut` pointer:

```kraken
struct Stats {
    items: [int]
    total: int
}

fn bump_both(a: &mut int, b: &mut int) {
    *a += 1
    *b += 10
}

struct Pair {
    left: int
    right: int
}

fn main() {
    let mut s = Stats(items: [2, 4, 6], total: 0)
    for x in &s.items {
        s.total += x        // `s.items` is locked, `s.total` is free
    }
    print(s.total)

    let mut p = Pair(left: 1, right: 2)
    bump_both(&mut p.left, &mut p.right)
    print(p.left, p.right)
}
//> 12
//> 2 12
```

Paths stop at collections (`[T]`, `[T; N]`, `[K: V]`) and boxed optionals (`T?`), so two elements of the same list count as one place. If you need to swap two slots in a list or array without taking two `&mut` borrows, use `.swap(i, j)`.

---

## Moving out of containers and optional fields

You can't move a non-copy value straight out of a list, map, or behind a pointer with `let x = list[0]` — leaving a half-empty slot behind would cause a double-free when the container drops:

```kraken error
fn main() {
    let names = [str("Ada"), str("Alan")]
    let first = names[0]
    print(first)
}
```

```text
error: cannot move non-copy value of type `str` out of a container (borrow with `&`, copy with `.copy()`, or use `.pop()`, `.remove(...)` or `replace(...)`)
 --> move_out.kr:3:17
  |
3 |     let first = names[0]
  |                 ^^^^^^^^

1 error, 0 warnings
```

Instead, pick whichever one you actually mean:

- **Borrow it:** `let first = &names[0]` (or `names.get(0)`)
- **Copy it:** `let first = names[0].copy()`
- **Remove it:** `names.pop()`, `names.remove(i)`, `map.remove(key)`, or `.take()` on a `T?`
- **Swap a new value in:** `replace(&mut place, new)` puts `new` into a field, list element, map value, or `&mut` parameter and returns the old owned value without locking `place`

For an optional owned field like `node.next: Node?`, `.take()` moves the value out and leaves `none` in its place:

```kraken
struct Node {
    value: int
    next: Node?
}

fn main() {
    let mut head = Node(value: 1, next: Node(value: 2, next: none))

    let peek = head.next else { return }          // borrows `&Node`
    print("peek:", peek.value)

    let mut owned = head.next.take() else { return } // moves `Node` out, leaves `none`
    owned.value = 99
    print("detached:", owned.value, "remaining:", head.next.is_some())
}
//> peek: 2
//> detached: 99 remaining: false
```

For non-optional fields, list items, or `&mut self` state transitions, **`replace(&mut place, new)`** moves the old value out while leaving a valid replacement behind (just like `assert`, a user-defined `replace` shadows the built-in one):

```kraken
enum State {
    Idle
    Busy(job: str)

    fn finish(&mut self) -> str {
        return when replace(self, State.Idle) {
            Idle { str("nothing") }
            Busy(job) { job }
        }
    }
}

fn main() {
    let mut names = [str("old"), str("keep")]
    let prev = replace(&mut names[0], str("fresh"))
    let mut state = State.Busy(job: str("build"))
    print(prev, names[0], state.finish(), state)
}
//> old fresh build Idle
```

### Moving a field out of a struct

You can move a field out of a struct that you own. The other fields can still be used, but the struct as a whole can't, until the field has a new value:

```kraken
struct User {
    name: str
    email: str
}

fn send(user: &User) { print("to", user.email) }

fn main() {
    let mut user = User(name: str("Ada"), email: str("ada@example.com"))
    let name = user.name // moves `name` out
    print(name, user.email) // `email` is still there

    user.name = str("Grace") // gives the field a new value
    send(&user) // so `user` is whole again
}
//> Ada ada@example.com
//> to ada@example.com
```

This doesn't work through a pointer (use `replace`), or for a struct with its own `auto fn close(self)`, because its `close` gets the whole struct.

### Moving and reassigning in a loop

If a loop moves an outer variable, Kraken allows it as long as every path gives the variable a fresh value before the next iteration. Building a linked list in a loop just works:

```kraken
struct Node {
    value: int
    next: Node?
}

fn main() {
    let mut head: Node? = none
    for i in 1..4 {
        head = Node(value: i, next: head)
    }
    let top = head else { return }
    print(top.value)
}
//> 3
```

---

## Block-depth lifetimes (no `'a` syntax)

Instead of making you annotate lifetimes with `<'a, 'b>`, Kraken tracks the **lexical block depth** of every variable and borrow:

- **Depth `0`:** static data (like string literals `"hello"`) and caller parameters inside a function body.
- **Depth `1, 2, 3, ...`:** each nested `{ ... }` block (`fn`, `if`, `while`, `for`, `{ ... }`).

A borrow can never be stored into a variable at a shallower depth, and a function can never return a borrow of one of its own local variables:

```kraken error
fn bad_ref() -> &str {
    let s = str("temporary")
    return &s
}

fn main() {
    print(bad_ref())
}
```

```text
error: cannot return a value that borrows a local variable (use `.copy()` to return an owned copy)
 --> escape.kr:3:12
  |
3 |     return &s
  |            ^^

1 error, 0 warnings
```

String literals like `"hello"` live in static read-only memory at depth `0`, so returning `"ok"` as a `&str` always works with zero allocation.

When a function returns a borrow derived from its parameters (or stores a borrow into an `&mut` parameter), Kraken propagates the caller's depths and locks automatically — and when you want to narrow which input a borrow came from, you write a plain-English `from` clause. That is covered in full on the next page: [Where Borrows Come From (`from`)](from-clauses.md).

---

## Coming from Rust?

If you already know Rust, almost all of your intuition transfers straight over:

- **Same core model:** single owner, moves by default, `&T` shared borrows, `&mut T` exclusive borrows, non-lexical borrow release at last use, 1-bit drop flags for conditional moves, null-pointer optimization on `&T?` and boxed `T?`.
- **No `'a` annotations:** block-depth tracking + optional `from` clauses replace named lifetimes.
- **No `Copy` / `Clone` trait boilerplate:** small primitives auto-copy; everything else moves unless you call `.copy()` (which is built in for every type that doesn't hold `&mut` or an `auto fn close`).
- **No `Box<T>` for recursive types:** `Node?` and recursive enum payloads are boxed automatically and dropped iteratively (so deep trees don't overflow the stack).

### Mathematically verified in Lean 4

Kraken's borrow and ownership rules aren't just tested by hand — the memory model and its formal checker are proven sound in Lean 4 (`proofs/KrakenProofs/Soundness.lean`) with zero `sorry`s and only Lean's standard axioms. Any program accepted by the proven checker never uses freed or moved memory, never double-frees, and frees everything it allocated before exit, and randomized differential tests (`proofs/compare/`) check the Rust compiler against the proven checker.
