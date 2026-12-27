# Safety and Proofs

A Kraken program that compiles never uses memory that is already freed, never frees memory twice, and never changes the same value from two tasks at once. This page says how that is made sure, and what isn't covered.

## What the compiler checks

| Mistake | Why it can't happen |
| :--- | :--- |
| Using freed memory | A borrow can't live longer than its owner |
| Freeing twice | Every value has one owner, and a moved one can't be used |
| Changing a list while something points into it | A value has many readers or one writer |
| Two tasks with the same memory | A borrow can't go to another task |
| Reading outside a list | Every index is checked, and a wrong one is a panic |
| Reading a value that was never set | Every variable has a value from the start |
| Using `none` as a value | You have to say what happens in that case |

For example, `temp` is gone after its block, so nothing outside may point to it:

```kraken error
fn main() {
    let mut saved = "init"
    {
        let temp = str("short")
        saved = &temp
    }
    print(saved)
}
```

```text
error: cannot assign a shorter-lived borrow into `saved`
 --> main.kr:5:17
  |
2 |     let mut saved = "init"
  |             ----- `saved` outlives the borrowed value
3 |     {
4 |         let temp = str("short")
  |             ---- dropped before `saved`
5 |         saved = &temp
  |                 ^^^^^
  = help: store owned data in `saved` instead of borrows
```

The compiler looks at each function alone, and only needs the signatures of the others. So a change inside one function never breaks another one.

## What it doesn't check

- **C code.** `clang` compares each [`extern "C"`](ref-c.md) block with the header, but nobody checks what the C code [does](ref-c.md#what-the-compiler-cant-check).
- **Panics.** A wrong index or a division by zero still stops the program. It is safe, but it stops.
- **Deadlocks and leaks of tasks.** Two tasks can wait for each other forever.
- **Your logic.** A wrong result is still wrong.

## The proof

The rules for ownership and borrowing are written down a second time in [Lean](https://lean-lang.org), a language for mathematical proofs. There, a small version of Kraken has a checker with the same rules. It is proven that a program which this checker accepts

- never uses memory that was freed or moved, and never frees twice (`accepted_never_faults`)
- has freed everything when it finishes (`accepted_never_leaks`)
- closes every value with an `auto fn close` exactly once (`auto_never_faults`, `auto_never_leaks`)
- keeps all of that with several tasks, in whatever order they run (`tasks_never_fault`, `tasks_never_leak`)
- never sends a pointer to another task (`sent_without_pointers`).

The proofs have no gaps (`sorry`), and only use the three standard axioms of Lean. They are in the folder `proofs/`.

## From the proof to the compiler

The proof is about the rules, and not about the code of the compiler. A mistake in the compiler could still let a wrong program through. That is why other programs look for such mistakes:

- **Comparing.** Random programs go to the real compiler and to the proven checker. If only one of them accepts a program, that is a mistake.
- **Running.** Random programs that were accepted run with tools that notice every wrong use of memory and every leak.
- **Two builds.** The debug build and the release build have to give the same result.

You can run all of it from the source code:

```sh
cd proofs && lake build && cd ..
python3 tests/fuzz/run_all.py --quick
```

## See also

- [Ownership and Borrowing](ownership-and-borrowing.md): the rules, step by step.
- [Borrowing](ref-borrowing.md) and [From](ref-from.md): the exact rules.
- [Concurrency](concurrency.md#what-a-task-may-get): what a task may get.
