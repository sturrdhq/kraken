# Tests of Rust's borrow checker, written in Kraken

The programs in `borrowck.txt` come from `tests/ui/borrowck` in [rust-lang/rust](https://github.com/rust-lang/rust),
commit `4fe83d837d4fb63f0c49e9bf5c74ea07cb8ced25`. They were written again in Kraken, and changed where Kraken has no
equal. Copyright (c) The Rust Project Contributors, under MIT or Apache-2.0: see `LICENSE-MIT` and `LICENSE-APACHE`.

`cargo test --test rust_borrowck` checks them all. `cargo test --test rust_borrowck -- --ignored` also runs the programs
without a mistake and compares what they print.

## How to read a program

`=== name.rs` is the name of the original, and the lines with `#` say what is different from it. Many originals have
several mistakes. The test makes one program for each mistake, in which only this one is wrong, and one program in which
all are repaired. Kraken has to refuse each wrong program with exactly the error of the file, in that line, and accept
the repaired one.

| At the end of a line | Where the line is | What it says |
| :--- | :--- | :--- |
| `//! E0499 text` | only in the wrong program | the error is here |
| `//= E0499 text` | in both | the error is here |
| `//-` | only in the wrong program | |
| `//+` | only in the repaired program | |
| `//? E0499` | in both | Rust refuses this line, and Kraken accepts it: the lines with `#` say why it is safe |

The code is the one that `rustc` 1.93.0 gives for the original, and the text is the error of Kraken. `OK` instead of a
code means that Rust accepts the line. Marks belong together if there is no empty line between them. If there are
several mistakes without an empty line between them, the marks have a number, such as `//!2`.

`[T; n]` stands for an array and `[T]` for a `Vec`. This matters for `OK`: Rust knows more about the items of an array or
a slice than about those of a `Vec`. It accepts `&mut v[0].a` next to `&mut v[0].b` for the first two and refuses it for
a `Vec`. The one program with `OK` compares with an array.

## What is left out

`borrowck_sorted.txt` has the names of all 509 originals, with the reason for those that can't be written in Kraken.
