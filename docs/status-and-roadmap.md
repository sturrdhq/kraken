# Status, Proofs, and Roadmap

Kraken is currently at **v0.1**. The core language, native compiler, editor tooling, Lean 4 memory proofs, 18 bundled `std/*` modules, M:N task scheduler, and edge-triggered `kqueue`/`epoll` I/O reactor are live and tested.

---

## Honest v0.1 scorecard

| Area | Status | Notes |
| :--- | :--- | :--- |
| Core language | **Live** | 23 keywords (+ contextual top-level `[pub] const` and `test "..."` blocks), structs, enums, `when` (including `when &mut`), recursive types, `T?`, `fails`/`try`/`else`, `f"..."` (with `:.N`, `:x`, `:X`, `:0W`, `:0Wx`, `:0WX` format specifiers and bare ternaries), `assert`, `replace`, list `insert`/`remove`/`append`/`truncate`/`clear`/`reverse`/`contains`/`join`, `[T; N].contains`, `map.next_key`, keeping items from `&mut` loops, generic `.copy()` on `T`, numeric math & explicit wrapping/checked/saturating overflow methods, methods, `equals`, custom `next` iterators, `auto fn close`, generics `[T]`, folder modules/`pub`/`import`, function values |
| Ownership & borrow checker | **Live** | `&` / `&mut`, non-lexical locks, per-field borrows, block-depth lifetimes (no `'a`), optional `from`, plus evaluation-order, short-circuit (`&&`/`\|\|`/`else`), scoped statement-lock (`memory-fix-2`), single-evaluation (`call-once`), pinned-pointer, and closing-temporary checks |
| Native compiler & runtime | **Live** | Parser depth guard (128 syntactic nesting / 3,500 AST expression height), Typed Middle IR (`kIR`) -> C11 (`restrict`, stack unions, iterative recursive drop/copy/`==`, zero-alloc streaming `.lines()`, bounds-check elision on `0..xs.len()` / `1..xs.len()` / `let n = xs.len()`, O(n) bounded-memory `<= 512 KB` in-place IPS2Ra MSD radix sort specialization for primitive `std/collections::sort`, readable `print(...)` for lists/maps/structs/enums/optionals, customizable `--overflow=auto\|check\|wrap`, 64 MB compiler stack, abort-on-panic) -> `clang -O3`, headerless per-thread size-class allocator, and OS CSPRNG `kr_sys_random_bytes` (`arc4random_buf` / `getrandom` / `/dev/urandom`) |
| CLI & editor tooling | **Live** | `new`, `run`, `build` (`--overflow=auto\|check\|wrap`), `check`, `test` (`--filter`/`-f`, `--debug`/`--release`), `fmt` (including adjacent `const` grouping), `lint --fix` (including `split-character`, `list.*`, `next_key`, `replace`), `doctor`, `--version`/`-V`, `--error-format=human\|json` (`check`/`build`/`lint`), `scripts/install.sh`, and `lsp` (17 features: hover including unfinished calls, inlay hints, folding, outline, rename with stdlib refusal, completion including after comments, go to type, call hierarchy, step-by-step selection, organize imports, missing `mut` / `when`-arm quick fixes, read-only cached `"std/..."` navigation, plus `const`/`test` syntax highlighting) for VS Code, Neovim, and Zed |
| Standard library (18 bundled `std/*` + `server/`) | **Live** | 11 pure-Kraken modules (`std/collections`, `std/path`, `std/json`, `std/markdown`, `std/http` with cookies & multipart forms, `std/encoding`, `std/hash` — `wrapping_add` + `const` round table tested under `--debug` overflow checks, `std/template`, `std/docs`, `std/toml` — 708/708 TOML 1.0 tests, `std/csv`) + 7 C-runtime-backed modules (`std/os`, `std/clock`, `std/fs`, `std/exec`, `std/net`, `std/sqlite`, `std/sync` with M:N `spawn*`, `spawn_os*`, `Channel[T]`, `Mutex[T]`, `Shared[T]`, and compile-time send safety) embedded in `kraken`, plus `server/` and `site/` |
| Formal proofs (`proofs/`) | **Proven** | 17 top-level theorems proven in Lean 4 across 18 `KrakenProofs/*` modules (56-job `lake build`, zero `sorry`s, standard axioms only — covering `auto fn close`, moved-out values, two-pointer structs in `TwoParts.lean`, kept `&mut` loop items / `replace` / list methods in `Lists.lean`, function values / `fits`, and `spawn`/`Mutex`/`Shared`); 21 fuzzers (`tests/fuzz/run_all.py`, including `orderfuzz.py`, `camefuzz.py`, `listfuzz.py`, and `fnfits` vs `fits` checks) test the Rust compiler against the proven checker |
| M:N concurrency & `kqueue`/`epoll` I/O reactor | **Live** | M:N scheduler (`src/runtime/tasks.h`), edge-triggered `kqueue`/`epoll` socket reactor (`src/runtime/events.h`) with macOS `kevent.data` / short-read read-skip and idle-worker polling, non-blocking DNS and SQLite `begin_write()` write-wait, 16,384 default live task limit, automatic macOS/Linux `RLIMIT_NOFILE` raise for `std/net` and `std/sqlite`, fiber-owned `KrMutex`, fiber-parking `KrChannel` + `kr_select`, and `std/sync` |
| `select` language syntax | **In progress** | Runtime `kr_select` primitive is merged and tested; exposing `select` syntax in the language is next |
| Package manager & manifest (`kraken.toml`) | **Later** | `kraken new` scaffolding is live; dependency resolution (`kraken add`, `kraken publish`, `kraken.lock`) is later |

---

## How Kraken compiles to fast native code

```text
.kr source
  -> Lexer & Parser (AST)
  -> Modules & Name Resolution (`pub` + full names)
  -> Type, Ownership & Block-Depth Borrow Checker
  -> Middle IR (kIR) — explicit drops, 1-bit drop flags, bounds-check elision
  -> C11 Codegen (`restrict` pointers, stack tagged unions, iterative drop/copy/==)
  -> clang -O3 + headerless per-thread size-class allocator
  -> Native binary
```

A few performance details built in from day one:

- **Zero garbage collector:** memory frees deterministically when scopes end.
- **Fast small-object allocator:** every allocation has a statically known byte size at `free`/`realloc` time, so small objects (up to 512 bytes) come from 16-byte-aligned thread-local slabs and free lists with zero per-object header overhead (and cross-thread frees recycle cleanly through shared batch lists). Diagnostic flags `-DKR_PLAIN_MALLOC` and `-DKR_CHECK_ALLOC_SIZE` exist for sanitizers and allocator testing.
- **`restrict` non-aliasing pointers:** compile-time `&mut` exclusivity lets C11 emit `restrict`, giving LLVM's optimizer full aliasing guarantees.
- **Abort on panic + bounds-check elision:** no stack-unwinding tables, zero-allocation streaming `for line in text.lines()`, and redundant bounds checks are elided on provably safe `0..list.len()`, `1..list.len()`, and `let n = list.len()` loops (see [Performance](performance.md)).

---

## The Lean 4 memory-safety proofs

Inside `proofs/`, Kraken has a formal model of the language, a checker for its borrow and ownership rules, and 17 machine-checked Lean 4 theorems across 18 `KrakenProofs/*` modules (`Soundness.lean`, `Auto.lean`, `MovedOut.lean`, `FnValues.lean`, `Tasks.lean`, `TwoParts.lean`, `Lists.lean`, and supporting modules — a 56-job `lake build`) using **zero `sorry`s** and only Lean's three standard axioms (see [Safety and Proofs](safety-and-proofs.md) for the full plain-English walkthrough).

### What is proven

If the formal checker accepts a program, then however long it runs:

- It never uses memory that was freed or moved, never double-frees, never follows a dangling pointer, never mutates through `&`, and never copies `&mut` (`accepted_never_faults`), and every usable pointer leads only to places tracked by the checker (`pointers_known`).
- When it finishes, it has freed every single allocation (`accepted_never_leaks`), and values with `auto fn close(self)` close once and never leak (`auto_never_faults`, `auto_never_leaks`).
- Function values always hold a real function whose signature satisfies the function value's type (`value_has_function`, `runs_fits`, `runs_value`), so indirect calls are as safe as direct calls.
- Kept `&mut` loop items (`for x in &mut xs`), `replace(&mut p, v)`, and mutating list methods (`insert`, `remove`, `append`, `truncate`, `clear`, `reverse`) are modeled and covered in `Lists.lean`.
- Across concurrent `spawn` tasks (modeled and proven in `Tasks.lean`), tasks never fault, never leak, and never send raw pointers across threads (`tasks_never_fault`, `tasks_never_leak`, `sent_without_pointers`, `cells_have_no_pointers`).

### What is *not* proven (being upfront)

The Lean proof proves the **formal rules and Lean checker**, not the Rust compiler implementation or the generated C11 code. To bridge that gap, `proofs/compare/compare.py` and the 21-fuzzer suite in `tests/fuzz/run_all.py` (including `orderfuzz.py`, `camefuzz.py`, `listfuzz.py`, and `fnfits` checking the Rust compiler's `fn_fits` against Lean's `fits` via `compare.py -t`) generate thousands of randomized Kraken programs — structs, enums, `T?`, recursive types, `from` clauses, `auto fn close`, evaluation order and short-circuiting, kept loop items, `replace`, list methods, nested pointers, and function values — and verify that the real Rust compiler agrees with the proven Lean checker.

---

## What's coming next

The big near-term target is building **Kraken's own HTTP server, web framework, docs site, and browser playground in Kraken itself** (hosted on Pier):

1. **`select` syntax:** expose multi-channel `select` language syntax on top of the merged `kr_select` runtime primitive (the M:N scheduler, edge-triggered `kqueue`/`epoll` I/O reactor, non-blocking DNS and SQLite write-wait, and `std/sync` are all live).
2. **Production deploy & CI:** deploy the pure-Kraken `server/` (live docs, FTS5 search, and sandboxed playground) on Pier, finish Linux CI testing, and wire `kraken.toml` dependency resolution.
3. **Scale & ergonomics:** `soa [T]` struct-of-arrays layout for SIMD loops, interfaces/constraints on generics, closures, direct LLVM/Cranelift backend from `kIR`, and package registry.
