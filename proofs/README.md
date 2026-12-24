# Kraken's memory rules, proven in Lean

This folder has a small version of Kraken, a checker for it, and a proof that the checker is right.

## What is proven

If the checker accepts a program, then however long the program runs:

- it never uses memory that was freed or moved, never frees anything twice, and never follows a bad
  pointer (`accepted_never_faults`)
- when it finishes, it has freed everything it allocated (`accepted_never_leaks`)

Both are in `KrakenProofs/Soundness.lean`. They use no `sorry`, and only Lean's three standard axioms.

The small language has numbers, strings, lists, structs, `&` and `&mut` pointers, moving, copying,
`push`, `pop`, `if`, `while`, nested blocks, and functions, which may call themselves.

## The rules it proves

- **Separate fields.** `&mut p.a` and `&mut p.b` can be used at the same time, also when `p` is a
  `&mut` pointer. Two places overlap if one field path leads through the other. All items of a list
  count as one place, and so does everything inside them.
- **What a pointer remembers.** Only the places it may point at itself, plus the `&mut` pointers it was
  made from. For `&mut p.a` through a pointer `p`, `.a` is added to the places that `p` points at.
- **Unusable variables.** When a variable becomes unusable, so does everything that points into it. The
  exception is a `&mut` pointer that ends: pointers made from it can still be used.
- **Calls.** A call is checked from the function's signature alone, and each function is checked once,
  without knowing who calls it.
- **`from` on a result.** `fn pick(names: &[str], key: &str) -> &str from names`: the caller treats the
  result as pointing into `names`. The body is rejected if it can return anything else.
  `from p.text` names one field, so the other fields stay free.
- **`from` on a `&mut` parameter.** `fn put(out: &mut [&str] from a, a: &str)`: the function may store
  `a` in `out`, and nothing else. The caller counts `a` as stored in `out` before the call.
- **Saving data from behind a `&mut`.** If a function stores `&a[0]` somewhere the caller can see, and
  `a` is a `&mut`, the function can't use `a` again.
- **Moving in a loop** is allowed if the variable gets a new value before the next round.
- **Moving a `&mut` pointer along** is allowed: `let q = &mut *c`, then `c = q`.

## What is not proven

- **The Rust compiler.** The proof is about the checker written here. `compare/` tests that the two agree.
- **How `from` becomes a signature.** In the proof, a signature lists the places that the arguments
  point at (its `ghosts`) and says which of them the result and the stored values may use. Turning
  Kraken's written signatures into that form isn't part of the proof. `compare.py` does it for tests.
- **`return` in the middle of a function.** The result is set at the end of the body.
- Maps, arrays, enums, `T?`, `fails`, recursive types, slices, and the C code that the compiler writes.

## Build it

Install Lean with [elan](https://github.com/leanprover/elan). Then, in this folder:

    lake build

Lean's version is in `lean-toolchain`. No other packages are needed.

## Compare it with the real compiler

    cargo build
    cd proofs && lake build
    python3 compare/compare.py ../target/debug/kraken .lake/build/bin/compare /tmp/compare 1 500 -s

This makes 500 random programs, starting from seed 1. Each one is cut down until the real compiler
accepts it. The proven checker should accept it too.

- `accept` means they agree.
- `reject` means they differ. Either the compiler has a bug, or the proven checker is too strict.
  `-s` prints a short version of the program so you can tell which.
- `fault` or `leak` next to `accept` would mean that the proof is wrong. It should never happen.

One difference is known and safe, because the proven checker is stricter: after storing `&a[0]` for the
caller, where `a` is a `&mut`, the compiler still lets the function read `a`. The proven checker doesn't.

Each `&mut` parameter gets a `from` with every other parameter that fits, and results have no `from`.
Add `-f` to give parameters and results a shorter, random `from` instead.

The programs only use lists and structs whose fields are integers, lists and `&` pointers. A struct that
keeps a `&mut` is not in the proof. The programs in `../tests/programs` cover those.

## Files

| File | What it has |
| --- | --- |
| `Value.lean` | types, values, and paths into values |
| `Lang.lean` | the language, and what running a program does |
| `Check.lean` | the checker |
| `Examples.lean` | programs that must be accepted or rejected |
| `Invariant.lean` | what is always true while an accepted program runs |
| `Frames.lean` | how facts about one function become facts about the whole program |
| `Steps.lean`, `Eval.lean`, `Expr.lean`, `Soundness.lean` | the proof |

## Add something new to the language

1. Add it to `Rhs` or `Stmt` in `Lang.lean`, and say what running it does.
2. Add its rule to `Check.lean`, with good and bad programs in `Examples.lean`.
3. Run `lake build`. Lean stops at each place in the proof that has to cover the new case.
4. Add it to `Compare.lean` and `compare/compare.py`, so it is tested against the real compiler.
