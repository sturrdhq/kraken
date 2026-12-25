# For Rust, Go, and C++ Devs

You already know how memory, error handling, and concurrency work in another systems language. Here is what carries straight over to Kraken, what Kraken leaves behind, and the four mental-model shifts that make it click fast.

(Want a compact one-page syntax lookup? See [Cheat Sheet](cheat-sheet.md).)

---

## 1. Zero-GC ownership and `from` vs Rust `'a`, C++ moves, and Go GC

Kraken has **no garbage collector** and **no `<'a, 'b>` lifetime parameters**. Every heap value (`str`, `[T]`, `[K: V]`, structs, enums) has a single owner and frees deterministically when its scope ends.

- **If you know Rust:** you already know 90% of Kraken's memory model — move by default, explicit `.copy()`, `&T` / `&mut T`, non-lexical borrow locks, independent struct field borrows, and 1-bit conditional drop flags. The big differences:
  - Local borrows use **block-depth lifetimes** instead of `'a` annotations.
  - Cross-function borrows use plain-English **`from` clauses** (`-> &str from xs`, `-> &str from doc.title`, `out: &mut [&str] from s`) instead of generic lifetime parameters.
  - Recursive types (`struct Node { next: Node? }`, `enum Tree { Leaf, Branch(Tree, Tree) }`) work directly without `Box<T>`.
- **If you know C++:** think `std::move` + RAII, except moved-from variables are statically rejected at compile time (no "valid but unspecified state"), references can never dangle, `T?` replaces nullable pointers, and narrowing casts require explicit `as`.
- **If you know Go:** there is no GC pause and no escape-analysis guessing game. Passing an owned value transfers it unless you borrow (`&x` / `&mut x`) or explicitly `.copy()` it.

```kraken
struct Doc {
    title: str
    views: int
}

// Locks only `doc.title`, leaving `doc.views` free to mutate while the slice is alive.
fn headline(doc: &Doc, _fallback: &str) -> &str from doc.title {
    return &doc.title
}

fn main() {
    let mut doc = Doc(title: str("Kraken"), views: 1)
    let h = headline(&doc, "untitled")
    doc.views += 1
    print(h, doc.views)

    // `replace` swaps a value out of a mutable place in one step (like Rust `mem::replace` / C++ `std::exchange`).
    let old_title = replace(&mut doc.title, str("Kraken v0.1"))
    print(old_title, "->", doc.title)
}
//> Kraken 2
//> Kraken -> Kraken v0.1
```

---

## 2. `fails` / `try` / `else` vs Rust `Result`, Go `err`, and C++ exceptions

Recoverable errors in Kraken are part of the function signature (`-> T fails E`), compile to a compact stack tagged union with zero unwinding overhead, and never force you to wrap happy-path returns in `Ok(...)`:

- **If you know Rust:** `-> T fails E` plays the role of `Result<T, E>`, `try call()` works like `?`, `else err { ... }` unwraps the error branch, and `else fallback` works like `.unwrap_or(...)`. Missing values use `T?` and `none` instead of `Option<T>`.
- **If you know Go:** errors are still explicit values in the return signature, not exceptions — except the compiler refuses to let you ignore an error, and `try` replaces repeated `if err != nil { return ..., err }` blocks.
- **If you know C++:** zero exception tables, zero surprise unwind paths through destructors, and `T?` stores `none` as `NULL` inside pointer/boxed types with zero extra tag bytes.

```kraken
fn parse_port(raw: &str) -> int fails str {
    let n = raw.parse_int() else { fail str("not an integer") }
    if n < 1 || n > 65535 { fail str("out of range") }
    return n
}

fn format_addr(host: &str, raw_port: &str) -> str fails str {
    let port = try parse_port(raw_port)
    return f"{host}:{port}"
}

fn main() {
    let fallback = parse_port("bad") else 8080
    let addr = format_addr("127.0.0.1", "9000") else err {
        print("error:", err)
        return
    }
    print(fallback, addr)
}
//> 8080 127.0.0.1:9000
```

---

## 3. M:N `spawn` + send safety vs Go goroutines, Rust `tokio`, and C++ threads

Kraken's [`std/sync`](standard-library.md#sync) pairs Go-style ergonomics with Rust-style compile-time data-race freedom:

- **If you know Go:** `sync.spawn*` gives you lightweight M:N tasks (default limit 16,384) over an edge-triggered `kqueue`/`epoll` I/O reactor and bounded `Channel[T]` queues — with **no `async`/`await` function coloring**. The crucial upgrade: the compiler rejects sending `&T`, `&mut T`, `&str`, or structs containing borrows across tasks, so data races fail at compile time instead of under `-race` in CI.
- **If you know Rust:** no `async fn` coloring, no `.await`, no `Pin`, and no `Send + Sync` bounds threaded through generic signatures. Regular functions wait transparently on channels, mutexes, TCP sockets, DNS lookups, and SQLite `begin_write()`. Reach for `sync.spawn_os*` when you want a dedicated OS thread for CPU-heavy loops or blocking syscalls.
- **If you know C++:** `Mutex[T]` owns the protected data and scopes every lock to a callback (`.update`, `.with_lock`, `.swap`), so you can never forget to unlock and never return a dangling reference into locked state. Use `Shared[T]` for atomically reference-counted read-only sharing (like `std::shared_ptr<const T>` / `Arc<T>`).

```kraken
import "std/sync"
import { Channel, Shared } from "std/sync"

struct Settings {
    scale: int
}

fn scale_value(cfg: Shared[Settings], x: int, out: Channel[int]) {
    let _ = out.send(x * cfg.get().scale)
}

fn main() {
    let cfg = sync.shared(Settings(scale: 10))
    let out = sync.channel[int](4)

    for n in [1, 2, 3] {
        sync.spawn3(scale_value, cfg.clone_handle(), n, out.clone_handle())
    }

    let mut sum = 0
    for _ in 0..3 {
        let v = out.recv() else { break }
        sum += v
    }

    let done = sync.wait_all(5000)
    print(done, sum)
}
//> true 60
```

See [Concurrency Guide](concurrency.md) for worker pools, `Mutex[T]`, `spawn` vs `spawn_os`, and checked send-safety compile errors.

---

## 4. `auto fn close(self)` vs C++ RAII, Rust `Drop`, and Go `defer`

Put `auto fn close(self)` directly inside a `struct` to get deterministic cleanup on every scope exit — normal exit, `return`, `fail`, `try`, `break`, `continue`, or reassignment:

- **From C++ / Rust:** works like `~T()` / `impl Drop` in reverse declaration order, and the compiler blocks `.copy()` on any type that closes itself (or holds one) so a resource can never double-close. Two nice upgrades: you can call `handle.close()` early (consuming `handle` so it won't close again), and you can declare `auto fn close(self) fails E` so explicit `.close()` calls surface flush/close errors.
- **From Go:** cleanup travels with the *value* instead of relying on every caller to remember `defer`, and triggers at the end of the enclosing block rather than waiting for the function to return.

```kraken
struct Lease {
    id: str

    auto fn close(self) {
        print("released:", self.id)
    }
}

fn main() {
    let first = Lease(id: str("db"))
    let second = Lease(id: str("lock"))
    second.close()       // close early; won't run again at block exit
    print("running with:", first.id)
}
//> released: lock
//> running with: db
//> released: db
```

---

## 5. Quick mental-model checklist by background

### Coming from Rust

- No `impl` blocks or traits/interfaces yet in v0.1: put methods directly inside `struct`/`enum`, use generics `[T]` + `equals`/`next`/`auto fn close`, and pass named functions as function values (`fn(int) -> int`).
- No closures yet in v0.1: pass a named function plus a small struct or extra argument (e.g. `Mutex.update_with(arg, fn)` or `sync.spawn2`).
- `when` replaces `match` (including `when &mut x`), `f"..."` replaces `format!`, and `str` / `&str` map directly to `String` / `&str`.

### Coming from Go

- No GC and no hidden goroutine races: pass owned values, `&T`/`&mut T`, `Shared[T]`, or `Mutex[T]`.
- Folder = module (just like Go packages), `pub` replaces capitalized exports, and `kraken fmt` enforces one canonical format with zero config flags.
- Integer overflow panics in `--debug` (including `kraken test`) and wraps in `--release` (override anytime with `--overflow=auto|check|wrap` or `.wrapping_add` / `.checked_add` / `.saturating_add`).

### Coming from C++

- Zero header/source split and zero undefined-behavior memory model: bounds-checked indexing (elided on safe `0..xs.len()` loops), no raw pointer arithmetic, no implicit integer conversions (use `as`), and no `nullptr`.
- Recursive data structures need no `std::unique_ptr`, and maps use per-run OS-randomized hashing out of the box.
- Everything ships in one binary (`kraken new`, `run`, `build`, `check`, `test`, `fmt`, `lint`, `lsp`, `doctor`) plus 18 bundled `"std/..."` modules.
