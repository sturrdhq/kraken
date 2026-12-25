# Safety and Proofs

Most languages ask you to pick a trade-off: pay for a garbage collector, hunt down use-after-free bugs in production, or spend hours fighting `'a` lifetime syntax. Kraken gives you deterministic memory safety at compile time with **no garbage collector** and **no lifetime annotations** — backed by a machine-checked Lean 4 soundness proof and 21 automated fuzzers.

---

## 1. Local borrow analysis (no GC, no `'a`)

Inside every function, Kraken enforces four simple rules that rule out use-after-free, double-free, dangling pointers, and iterator/aliasing bugs before any code runs:

- **Single owner, deterministic cleanup:** every heap value (`str`, `[T]`, `[K: V]`, structs, enums) has one owner. Passing or assigning it moves ownership and marks the old binding unusable; call `.copy()` when you want a second copy. When a scope ends (normally or via `return`, `break`, `continue`, or `fail`), owned values run `auto fn close(self)` and free automatically in reverse declaration order.
- **Non-lexical locks and independent fields:** you can hold many `&x` read borrows at once, or one exclusive `&mut x` borrow — never both while a borrow is still in use. Locks release right after a borrow's **last use** (not at `}`), and separate struct fields (`&mut p.a` and `&mut p.b`) borrow independently.
- **Block-depth lifetimes instead of `'a`:** a borrow can never be stored in a variable declared in an outer scope than what it points at, and a function can never return or `fail` a borrow pointing to its own local data. Because lexical scopes already tell the compiler which variable dies first, local borrows need zero lifetime syntax.
- **Exact evaluation order and single evaluation:** short-circuit `&&`/`||`/`else`, assignment and method-call evaluation order, scoped statement locks across inner blocks (`memory-fix-2`), guaranteed single evaluation of calls in assignment targets and before `else` (`call-once`), pinned pointers, and temporary values with `auto fn close` are checked in execution order so a borrow can never point into data that just moved, resized, or closed.

Independent field borrows, non-lexical lock release, and automatic `auto fn close` all work cleanly together:

```kraken
struct Session {
    user: str
    hits: int

    auto fn close(self) {
        print("closed:", self.user, "hits:", self.hits)
    }
}

fn main() {
    let mut s = Session(user: str("ada"), hits: 0)

    // Borrow two fields independently: read `user` while mutating `hits`
    let name = &s.user
    let count = &mut s.hits
    *count += 1
    print(name, *count)

    // Both borrows are done (`name` and `count` are never used again), so `s` is free
    s.hits += 1
}
//> ada 1
//> closed: ada hits: 2
```

Try to smuggle a borrow to a shorter-lived variable out into an outer scope, and the compiler stops you before generating C:

```kraken error
fn main() {
    let mut saved = "init"
    {
        let temp = str("short-lived")
        saved = &temp
    }
    print(saved)
}
```

```text
error: cannot assign value with shorter lifetime into outer variable `saved` (use `.copy()` to store an owned copy)
```

---

## 2. Cross-function safety with `from`

Kraken checks every function **once, from its signature alone** — there is no fragile whole-program lifetime inference, and changing a function's body can never silently break callers in another file.

- When a function has one borrowed parameter and returns a borrow, Kraken already knows where the borrow comes from.
- When a function has multiple borrowed inputs, returns a borrow into one specific struct field, or stores a borrow into a `&mut` parameter, you write an explicit `from` clause (see [Where Borrows Come From (`from`)](from-clauses.md)):
  - `-> &str from a` — the returned borrow comes only from `a`, leaving other arguments unlocked.
  - `-> &str from doc.title` — locks only `doc.title`, leaving other fields like `doc.views` free to mutate.
  - `out: &mut [&str] from label` — tells callers that `label` may be stored inside `out`.
- Function values follow the same contract: a function fits a function type (`fn_fits`, matching Lean's `fits`) only if the function type admits at least every borrow the function can return or store.

Locking only one field via `from doc.title` keeps `doc.views` mutable while the returned `&str` stays alive:

```kraken
struct Doc {
    title: str
    views: int
}

fn headline(doc: &Doc, _fallback: &str) -> &str from doc.title {
    return &doc.title
}

fn main() {
    let mut doc = Doc(title: str("Safety and Proofs"), views: 1)
    let h = headline(&doc, "untitled")
    doc.views += 1
    print(h, doc.views)
}
//> Safety and Proofs 2
```

Break that `from` promise inside the body — returning a borrow from `b` when the signature promised `from a` — and the compiler rejects the function itself, before any caller even touches it:

```kraken error
fn pick_first(a: &str, b: &str) -> &str from a {
    if a.len() > 10 { return a }
    return b
}

fn main() {
    let x = str("left")
    let y = str("right")
    print(pick_first(&x, &y))
}
```

```text
error: `pick_first` can return a borrow from `b`, but its `from` doesn't list it: write `-> &str from a, b`
```

---

## 3. The Lean 4 formal soundness proof (`proofs/`)

Language rules on paper are easy to get subtly wrong. Inside `proofs/`, Kraken maintains a formal model of the language, a formal checker for its ownership and borrow rules, and **17 top-level theorems** across **18 `KrakenProofs/*` modules** (a **56-job `lake build`**) proven in Lean 4 with **zero `sorry`s** and only Lean's three standard axioms.

| File | Key theorems / scope | What it guarantees |
| :--- | :--- | :--- |
| `Soundness.lean` | `accepted_never_faults`, `accepted_never_leaks` | If the formal checker accepts a program, it never uses freed or moved memory, double-frees, follows a dangling pointer, mutates through `&`, or copies `&mut`, and frees every allocation when it finishes |
| `MovedOut.lean` | `pointers_known` | Every usable pointer always leads only to places tracked by the checker, including values moved out of a `&mut` |
| `Auto.lean`, `Closing.lean` | `auto_never_faults`, `auto_never_leaks`, `unclosed_not_freed`, `closing_twice_faults` | Values with `auto fn close(self)` close once in exact drop order, never double-close, and never leak |
| `FnValues.lean`, `Soundness.lean` | `value_has_function`, `runs_fits`, `runs_value` | Calling through a function value is as safe as a direct call because stored functions always satisfy the type's borrow contract (`fits`) |
| `Lists.lean`, `TwoParts.lean` | Modeled and checked under `Soundness.lean` | Kept `&mut` loop items (`for x in &mut xs`), `replace(&mut p, v)`, mutating list methods (`insert`, `remove`, `append`, `truncate`, `clear`, `reverse`), and structs holding multiple pointers into one value |
| `Tasks.lean`, `World.lean` | `tasks_never_fault`, `tasks_never_leak`, `sent_without_pointers`, `cells_have_no_pointers`, `lock_waits`, `locked_until_unlock` | Under any task scheduling order, concurrent `spawn` tasks never fault, never leak, never send raw pointers across tasks, and enforce mutex exclusivity |

### What the proof does *not* cover (being upfront)

Lean proves the **formal rules and Lean checker** — not the Rust compiler implementation or the generated C11 code. A bug in Rust codegen or a place where the Rust checker accidentally accepts something stricter/looser than Lean would still slip past a standalone proof. That is why Kraken pairs the Lean proof with differential and sanitizer fuzzing.

---

## 4. Bridging the proof to the real compiler: 21 fuzzers

`tests/fuzz/run_all.py` runs **21 automated fuzzers** (20 standard fuzzers plus `fnfits` when given `--proof`) that continuously test the real Rust compiler and C11 backend against both runtime sanitizers and the compiled Lean checker:

- **Differential checks against Lean (`proofs/compare/compare.py`):** generates thousands of randomized programs — structs, enums, `T?`, recursive types, `from` clauses, `auto fn close`, kept loop items, `replace`, list methods, nested pointers, and function values — and compares what the real Rust compiler accepts against the proven Lean checker.
  - `fnfits` (`compare.py -t`) compares the Rust compiler's `fn_fits` directly against Lean's `fits`.
  - `closefuzz.py -l` checks not only that every closing value runs once with zero leaks, but also that its closing order matches the proof.
- **Broad property coverage:** dedicated fuzzers hammer intra-statement evaluation order, short-circuit branches, and mid-statement closing temporaries (`orderfuzz.py`), kept `&mut` loop items (`camefuzz.py`), mutating list operations and `replace` (`listfuzz.py`), function values (`fnfuzz.py`), generics (`genfuzz.py`), iterators (`iterfuzz.py`), custom `equals` (`eqfuzz.py`), `take()` (`takefuzz2.py`), methods (`methodfuzz.py`), control flow (`flowfuzz.py`), recursive types (`recfuzz.py`), maps, and fixed arrays.
- **Sanitizers and optimizer equivalence:** accepted programs are compiled and executed with AddressSanitizer, UndefinedBehaviorSanitizer, leak detection, and `-O3` vs debug comparison so any memory fault, leak, or optimizer mismatch fails the suite immediately.

You can run both the Lean build and the fuzzer suite yourself from the repository root:

```sh
# Rebuild and verify every Lean 4 proof module (56-job build, 0 sorrys)
cd proofs && lake build

# Quick smoke run of all 21 fuzzers (including Lean differential checks)
python3 tests/fuzz/run_all.py --quick --proof proofs/.lake/build/bin/compare
```

---

## 5. Concurrency safety (zero data races)

Concurrent tasks in [`std/sync`](standard-library.md#sync) follow the exact rule proven in `Tasks.lean` (`sent_without_pointers`): **only owned values can cross task boundaries**.

Any `&T`, `&mut T`, `&str`, or struct/list containing a borrow is rejected at compile time if passed to `spawn*`, `spawn_os*`, `Channel[T]`, `Mutex[T]`, or `Shared[T]`, and `Mutex.with_lock` refuses returning borrows into locked data. See [Concurrency Guide](concurrency.md) for runnable patterns and checked error examples.

---

## Where to dig deeper

- [Ownership and Borrowing](ownership-and-borrowing.md) — full walkthrough of moves, borrows, non-lexical locks, and field borrows
- [Where Borrows Come From (`from`)](from-clauses.md) — every `from` pattern for functions, fields, and `&mut` parameters
- [Concurrency Guide](concurrency.md) — M:N tasks, `Channel[T]`, `Mutex[T]`, `Shared[T]`, and send safety
- [Status, Proofs, and Roadmap](status-and-roadmap.md) — full v0.1 scorecard and what is coming next
