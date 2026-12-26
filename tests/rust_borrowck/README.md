# Tests of Rust's borrow checker, written in Kraken

The programs in `borrowck.txt`, `moves.txt`, `nll.txt` and `regions.txt` come from the folders with these names in
`tests/ui` of [rust-lang/rust](https://github.com/rust-lang/rust), commit `4fe83d837d4fb63f0c49e9bf5c74ea07cb8ced25`.
They were written again in Kraken, and changed where Kraken has no equal. Copyright (c) The Rust Project Contributors,
under MIT or Apache-2.0: see `LICENSE-MIT` and `LICENSE-APACHE`.

`cargo test --test rust_borrowck` checks them all. `cargo test --test rust_borrowck -- --ignored` also runs the programs
without a mistake and compares what they print.

## How to read a program

`=== name.rs` is the name of the original, and the lines with `#` say what is different from it. Many originals have
several mistakes. The test makes one program for each mistake, in which only this one is wrong, and one program in which
all are repaired. Kraken has to refuse each wrong program with exactly the errors of the file, in those lines, and
accept the repaired one.

| At the end of a line | Where the line is | What it says |
| :--- | :--- | :--- |
| `//! E0499 text` | only in the wrong program | the error is here |
| `//= E0499 text` | in both | the error is here |
| `//-` | only in the wrong program | |
| `//+` | only in the repaired program | |
| `//? E0499` | in both | Rust refuses this line, and Kraken accepts it: the lines with `#` say why it is safe |

The code is the one that `rustc` 1.93.0 gives, and the text is the error of Kraken. `OK` instead of a code means that
Rust accepts the line, and `-` that Rust refuses it with an error that has no code ("lifetime may not live long
enough"). If Kraken has two errors in one line, ` | ` stands between them.

Marks belong together if there is no empty line between them. If there are several mistakes without an empty line
between them, the marks have a number, such as `//!2`. One mistake can have errors in several lines, mostly in a loop:
then each of these lines has a mark.

`[T; n]` stands for an array and `[T]` for a `Vec`. This matters for `OK`: Rust knows more about the items of an array
or a slice than about those of a `Vec`. It accepts `&mut v[0].a` next to `&mut v[0].b` for the first two and refuses it
for a `Vec`. The one program with `OK` in `borrowck.txt` compares with an array.

## Where Rust and Kraken differ

- `//?` in `nll.txt`: almost always, a function borrows something, returns the pointer on one way, and uses the thing
  itself on the other. Rust counts it as borrowed on both ways. The tests of Rust call that a known bug, and Polonius,
  its newer checker, accepts most of these programs. All of them ran with AddressSanitizer without an error.
- `OK` in `nll.txt`: safe programs that Kraken refuses. Most are a loop that goes from one linked item to the next and
  keeps a pointer into each. The repaired program shows the way that Kraken accepts: a new variable for each item.

- `OK` in `regions.txt`: a pointer to a value in a block is stored in a variable outside, and nobody reads that variable
  after the block. Rust accepts it, and Kraken wants the value to live as long as the variable.

## What is left out

The files with `_sorted` in their names have the names of all originals (509, 65, 375 and 222), with the reason for
those that can't be written in Kraken. Many in `regions` are about names of lifetimes, such as `'a`. Kraken has `from`
instead: it says which parameter a pointer comes from.
