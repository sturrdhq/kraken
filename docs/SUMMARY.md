# Kraken Docs

Sidebar navigation and page map for Kraken v0.1. Every Kraken code block in these docs is verified against the real compiler via `scripts/check-docs.py`.

## Start

- [Getting Started](getting-started.md) — build or install `kraken`, run your first program, and check your setup.
- [A 5-Minute Tour](tour.md) — structs, borrows, errors, trees, and loops in one quick pass.
- [For Rust, Go, and C++ Devs](for-rust-go-cpp-devs.md) — mental-model guide comparing `from`, `fails`/`else`, M:N `spawn`, and `auto fn close` to Rust, Go, and C++.
- [Cheat Sheet](cheat-sheet.md) — quick reference for Rust, Go, and Python developers covering ownership, `from`, `else`, `when`, `auto fn close`, `const`, `test`, `std/sync`, and the CLI.

## Core Language

- [Types, Text, and Collections](types-and-collections.md) — numbers, explicit casts, `str` vs `&str`, `f"..."`, lists, fixed arrays, maps, and `for`/`while` loops.
- [Ownership and Borrowing](ownership-and-borrowing.md) — single ownership, moves, `.copy()`, `&` and `&mut`, non-lexical locks, field borrows, and block-depth lifetimes without `'a`.
- [Where Borrows Come From (`from`)](from-clauses.md) — returning borrows, storing borrows in `&mut` parameters, and locking a single field with `from p.text`.
- [Optionals and Error Handling](optionals-and-errors.md) — `T?`, `none`, `else`, `take()`, `fails`, `fail`, and `try`.
- [Structs, Enums, and Recursive Types](structs-enums-and-recursion.md) — structs, tagged enums, exhaustive `when`, and recursive types without `Box`.

## Structure and Reuse

- [Methods, Iterators, and Automatic Closing](methods-iterators-and-closing.md) — methods inside types, custom `equals`, custom `next` iterators, and `auto fn close(self)`.
- [Generics (`[T]`)](generics.md) — generic structs, enums, functions, and methods with type inference and monomorphization.
- [Modules and Imports](modules-and-imports.md) — folder modules, `pub` visibility, and all import forms.
- [Function Values](function-values.md) — storing and passing functions and methods as values.

## Tools and Libraries

- [CLI and Editor Setup](cli-and-editors.md) — `kraken run`, `build`, `check`, `fmt`, `lint`, `lsp`, and plugins for VS Code, Neovim, and Zed.
- [Testing](testing.md) — `test` blocks, `assert`, `kraken test --filter`, `--debug` overflow checks, testing `fails`, and in-memory HTTP/SQLite tests.
- [Standard Library](standard-library.md) — 18 bundled modules: `std/collections`, `std/path`, `std/json`, `std/markdown`, `std/http`, `std/encoding`, `std/hash`, `std/template`, `std/docs`, `std/toml`, `std/csv`, `std/os`, `std/clock`, `std/fs`, `std/exec`, `std/net`, `std/sqlite`, and `std/sync`.
- [Concurrency Guide](concurrency.md) — worker pools with `Channel[T]`, read-only `Shared[T]`, guarded state with `Mutex[T]`, `spawn` vs `spawn_os`, `wait_all`, and compile-time send safety.
- [Building Web Apps](building-web-apps.md) — routing, JSON APIs, safe templates and static files, and how `stdlib/website` puts it all together.
- [Performance](performance.md) — `--release` vs `--debug`, bounds-check elision, zero-alloc `.lines()`, bounded 512 KB radix sort, borrowing, and contiguous layouts.
- [Safety and Proofs](safety-and-proofs.md) — how Kraken guarantees memory safety without a GC or `'a`, the Lean 4 soundness proofs, and the 21 fuzzers.
- [Status, Proofs, and Roadmap](status-and-roadmap.md) — what works in v0.1, the Lean 4 memory-safety proofs, and what is next.
