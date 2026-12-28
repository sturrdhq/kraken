# Tests of Rust's borrow checker, written in Kraken

The programs in `borrowck.txt`, `moves.txt`, `nll.txt` and `regions.txt` come from the folders with these names in
`tests/ui` of [rust-lang/rust](https://github.com/rust-lang/rust), commit `4fe83d837d4fb63f0c49e9bf5c74ea07cb8ced25`.
They were written again in Kraken, and changed where Kraken has no equal. Copyright (c) The Rust Project Contributors,
under MIT or Apache-2.0: see `LICENSE-MIT` and `LICENSE-APACHE`.

`changed.txt` has programs from all four folders. Their originals use something that Kraken doesn't have, and the program
has something else in its place that asks the same of the borrow checker:

| In the original | In Kraken |
| :--- | :--- |
| a variable without a first value | a variable that was moved away |
| an own operator, `Deref`, a value that can be called | a method |
| a trait object, `impl Trait` | a struct |
| an arm of `match` with a condition | an `if` with the same condition |
| `..start` | each field written out |

`traits.txt` has programs about traits, from the folders `traits`, `coherence`, `methods`, `privacy` and others next to
them. Their names have the folder in front. It asks which `impl` fits a trait, which function a call means, what is
private, and what a call through a trait borrows and moves.

`let_else.txt` has the programs of the folder `let-else` that fit, and those of the other folders with a `match` in which
one way goes on with another value. In Kraken, that is a block after `else`: `load() else err { print(err); 0 }`.

`cargo test --test rust_borrowck` checks them all. `cargo test --test rust_borrowck -- --ignored` also runs the programs
without a mistake and compares what they print.

## How to read a program

`=== name.rs` is the name of the original, and the lines with `#` say what is different from it. If a program has several
files, `--- name.kr` stands before each of them. Many originals have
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

The code is the one that `rustc` 1.93.0 gives with edition 2021, and the text is the error of Kraken. `OK` instead of a
code means that Rust accepts the line, and `-` that Rust refuses it with an error that has no code ("lifetime may not
live long enough"). If Kraken has two errors in one line, ` | ` stands between them.

Marks belong together if there is no empty line between them. If there are several mistakes without an empty line
between them, the marks have a number, such as `//!2`. One mistake can have errors in several lines, mostly in a loop:
then each of these lines has a mark.

`[T; n]` stands for an array and `[T]` for a `Vec`. This matters for `OK`: Rust knows more about the items of an array
or a slice than about those of a `Vec`. It accepts `&mut v[0].a` next to `&mut v[0].b` for the first two and refuses it
for a `Vec`. The programs with two parts of one item in `borrowck.txt` compare with an array or a slice.

## Where Rust and Kraken differ

Rust refuses, and Kraken accepts (`//?`). All of these programs ran with AddressSanitizer without an error.

- Most in `nll.txt`: a function borrows something, returns the pointer on one way, and uses the thing itself on the
  other. Rust counts it as borrowed on both ways. The tests of Rust call that a known bug, and Polonius, its newer
  checker, accepts most of these programs.
- In `let_else.txt`, a block after `else` that goes on. Its last line is the value then. Rust wants a `match` for that.
- `v[v.len() - 1] = 1`: Kraken reads the index before the list changes. Rust accepts that for an array and refuses it
  for a `Vec`.
- A `&mut` given to a generic function, or to a `for`: Kraken borrows it only for the call or the loop, and Rust moves
  it.
- A new value in the last line of a block or a function, such as `{ let t = thing(); look(&t).end() }`: Kraken closes it
  before the variables of the block. Rust does the same from edition 2024 on, and closes it after them in edition 2021.

Rust accepts, and Kraken refuses (`OK`). These programs are safe, and the repaired program shows the way that Kraken
accepts.

- A loop that goes from one linked item to the next and keeps a pointer into each. It needs a new variable for each
  item.
- The value that is stored needs the old one for the last time: `x = next(p)`, `v.push(p.len())` or `foo(x, *x)`, where
  `p` points into `x` or `v`. The new value needs a line of its own.
- Two parts of one item in an array or a slice, borrowed at the same time.
- A pointer to a value in a block is stored in a variable outside, and nobody reads that variable after the block.
  Kraken wants the value to live as long as the variable.

`OK` also stands at a line that Kraken names in addition to the one that Rust names.

## What is left out

The files with `_sorted` in their names have the names of all originals (509, 65, 375 and 222), with the reason for
those that can't be written in Kraken. The largest group is about traits themselves, such as their bounds. The next one is about
closures that use variables from outside. For the borrow checker, such a closure is a struct with pointers to these variables, and
there are many programs with such structs here. Many in `regions` are about names of lifetimes, such as `'a`. Kraken has `from`
instead: it says which parameter a pointer comes from.
