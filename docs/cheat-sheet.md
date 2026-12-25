# Cheat Sheet

Coming from Rust, Go, or Python? Here is Kraken v0.1 on one page — ownership, `from`, `else`, `when`, `auto fn close`, `const`, `test`, `std/sync`, and the CLI.

---

## Side-by-side map (Rust / Go / Python -> Kraken)

| Concept | Rust / Go / Python | Kraken |
| :--- | :--- | :--- |
| Bindings | `let` / `let mut` (Rust), `:=` (Go), `x = 1` (Python) | `let x = 1`, `let mut x = 1` |
| Constants | `const N: i64 = 64;` (Rust), `const N = 64` (Go) | `const N = 64` / `pub const N = 64` (top-level, contextual) |
| Strings & formatting | `&str` vs `String` + `format!` (Rust), `f"..."` (Python) | `"hi"` is `&str`, `str("hi")` is owned `str`; `f"{pi:.2} {n:04x} {ok ? 1 : 2}"` allocates owned `str` |
| Lists, arrays, maps | `Vec<T>`, `[T; N]`, `HashMap<K, V>` | `[T]` (`.contains`, `.join`), `[T; N]` (`.contains`), `[K: V]` (random OS-seeded hash) |
| Ownership & moves | Move by default, `.clone()` (Rust); GC (Go/Python) | Single owner, move by default, explicit `.copy()`, zero GC |
| Borrowing & lifetimes | `&T` / `&mut T` + `'a` lifetimes (Rust) | `&T` / `&mut T`, non-lexical locks, per-field borrows, block-depth lifetimes (no `'a`) |
| Returning / storing borrows | `fn pick<'a>(xs: &'a [String], k: &str) -> &'a str` | `fn pick(xs: &[str], k: &str) -> &str from xs` (and `out: &mut [&str] from s`) |
| Optionals | `Option<T>` / `unwrap_or` (Rust), `nil` (Go), `None` (Python) | `T?`, `none`, `val else fallback`, `val else { return }`, `opt.take()` |
| Error handling | `Result<T, E>` + `?` (Rust), `(T, error)` (Go), `try`/`except` (Python) | `-> T fails E`, `fail err`, `try call()`, `call() else err { ... }` |
| Pattern matching | `match x { ... }` (Rust), `switch` (Go) | `when x { ... }` (exhaustive; `when &mut x` mutates payloads in place) |
| Recursive types | `Option<Box<Node>>` (Rust), `*Node` (Go) | `struct Node { next: Node? }`, `enum Tree { Leaf, Branch(Tree, Tree) }` (no `Box`) |
| Cleanup / RAII | `impl Drop` (Rust), `defer` (Go), `with` (Python) | `auto fn close(self)` inside the struct — runs automatically at scope exit (or early via `x.close()`) |
| Generics | `struct Box<T>` (Rust), `type Box[T any]` (Go) | `struct Box[T]`, `fn first[T](xs: &[T]) -> &T?` (monomorphized) |
| Modules | `mod` / `use` (Rust), packages (Go), `import` (Python) | Folder = module, `pub`, `import "std/json"`, `import { Set } from "std/collections"` |
| Concurrency | `tokio::spawn` + `async`/`await` (Rust), `go f()` + `chan` (Go) | `std/sync`: `sync.spawn*` (M:N + `kqueue`/`epoll`), `sync.spawn_os*`, `Channel[T]`, `Mutex[T]`, `Shared[T]`, `sync.wait_all` — no `async`/`await`, no borrows across tasks |
| Tests | `#[test]` + `cargo test` (Rust), `func TestX` (Go), `pytest` (Python) | `test "name" { assert(...) }` (contextual) + `kraken test` |

---

## Everyday Kraken in one snippet

`const`, `auto fn close`, `from`, `T?`, `fails`/`try`/`else`, `when`, f-string format specifiers, `.contains()`, `.join()`, and `test`:

```kraken
const DEFAULT_PORT = 8080

struct Guard {
    label: str

    auto fn close(self) {
        print("closed:", self.label)
    }
}

enum Status {
    Up(int)
    Down(str)
}

fn first_match(items: &[str], needle: &str) -> &str? from items {
    for item in items {
        if item.starts_with(needle) { return item }
    }
    return none
}

fn parse_port(raw: &str) -> int fails str {
    let n = raw.parse_int() else { fail str("not an integer") }
    if n < 1 || n > 65535 { fail str("out of range") }
    return n
}

fn check_host(raw_port: &str) -> Status {
    let port = parse_port(raw_port) else err { return Status.Down(err) }
    return Status.Up(port)
}

test "parse_port validates bounds" {
    let ok = parse_port("443") else -1
    assert(ok == 443)
    let bad = parse_port("99999") else -1
    assert(bad == -1)
}

fn main() {
    let _g = Guard(label: str("session"))
    let tags = [str("api"), str("web"), str("cli")]
    let hit = first_match(&tags, "we") else "none"
    let ratio = 2.0 / 3.0

    let state = check_host("8080")
    when state {
        Up(p) { print(f"up:{p} ({p == DEFAULT_PORT ? "default" : "custom"})") }
        Down(msg) { print("down:", msg) }
    }

    print(f"hit={hit} has_cli={tags.contains("cli")} ratio={ratio:.2} all={tags.join(",")}")
}
//> up:8080 (default)
//> hit=web has_cli=true ratio=0.67 all=api,web,cli
//> closed: session
```

And the one-liner shape for concurrency with [`std/sync`](standard-library.md#sync) (no `async`/`await`; see [Concurrency Guide](concurrency.md) for worker pools, `Shared[T]`, `Mutex[T]`, and `spawn` vs `spawn_os`):

```kraken
import "std/sync"
import { Channel } from "std/sync"

fn double_and_send(n: int, out: Channel[int]) {
    let _ = out.send(n * 2)
}

fn main() {
    let ch = sync.channel[int](4)
    sync.spawn2(double_and_send, 21, ch.clone_handle())
    let answer = ch.recv() else 0
    let done = sync.wait_all(5000)
    print(done, answer)
}
//> true 42
```

---

## Ownership and `from` in 5 rules

1. **Move by default, copy on purpose:** primitives (`int`, `float`, `bool`, `char`) copy; owned values (`str`, `[T]`, `[K: V]`, structs, enums) move. Call `.copy()` to keep the original.
2. **Reads share, writes lock:** many `&x` borrows can overlap, or one `&mut x` — never both while a borrow is still used (locks release after the last use, not at `}`).
3. **Fields stay independent:** `&mut p.a` and `&mut p.b` work at the same time.
4. **Block-depth lifetimes (no `'a`):** a borrow just has to outlive the variable holding it (target declared in the same or outer block).
5. **Use `from` when ambiguous:** add `-> &T from param` (or `from p.field`) when returning a borrow from a multi-parameter function, and `out: &mut [&str] from s` when storing a borrow into a `&mut` parameter.

---

## `kraken` CLI quick reference

| Command | What it does |
| :--- | :--- |
| `kraken new <name>` | Scaffold a new project (`kraken.toml`, `src/main.kr`, `.gitignore`) |
| `kraken run <file.kr>` | Compile (`--release` default; `--debug`, `--overflow=auto\|check\|wrap`) and run |
| `kraken build <file.kr> -o app` | Build a standalone native binary (`--debug`, `--release`, `--overflow=...`, `--error-format=json`) |
| `kraken check <file.kr>` | Type-check and borrow-check without compiling C (`--error-format=human\|json`) |
| `kraken test [paths]` | Run `test "..."` blocks (`--filter <pat>` / `-f`, `--debug` default or `--release`) |
| `kraken fmt [paths]` | Format code to Kraken's single standard style (`--check` for CI, `--stdin`) |
| `kraken lint [paths] [--fix]` | Run checker + warnings; `--fix` applies safe rewrites only (`// lint: allow(rule)`) |
| `kraken doctor` / `kraken -V` | Verify `kraken`, `clang`, bundled `std/*` modules, and smoke-test compile |
| `kraken lsp` | Run the Language Server Protocol server for VS Code, Neovim, and Zed |

---

## Where to go next

- [A 5-Minute Tour](tour.md) — walkthrough of a real mini-program
- [Ownership and Borrowing](ownership-and-borrowing.md) & [Where Borrows Come From (`from`)](from-clauses.md) — the full memory model
- [Standard Library](standard-library.md) — all 18 bundled `"std/..."` modules
- [Concurrency Guide](concurrency.md) — worker pools, `Shared[T]`, `Mutex[T]`, `spawn` vs `spawn_os`
- [Building Web Apps](building-web-apps.md) — HTTP/1.1, JSON, templates, SQLite FTS5, and deploying on Pier
