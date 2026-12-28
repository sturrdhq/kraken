# Language Reference

Every feature of Kraken, one short page each. Use it to look something up. To learn the language from the start, begin with [Getting Started](getting-started.md).

Each page has the syntax, the rules, examples and the mistakes that the compiler reports. All examples are compiled and run by a script, so they work with this version of Kraken.

## Find something

- **You know its name:** press `/` and type it, or open [A to Z](ref-a-to-z.md).
- **You see a word in an example:** click it. Keywords, types, methods and library functions in the examples lead to their page.
- **You have an error message:** open [Compiler Errors](ref-compiler-errors.md).
- **You look for a library function:** open the [Library](std-overview.md).

## Basics

| Page | What is in it |
| :--- | :--- |
| [Syntax](ref-syntax.md) | Comments, statements, line breaks and names |
| [Keywords](ref-keywords.md) | All 23 keywords, and the words that are only special in some places |
| [Operators](ref-operators.md) | Every operator, and which one goes first |
| [Variables and Constants](ref-variables.md) | `let`, `let mut` and `const` |

## Types

| Page | Type |
| :--- | :--- |
| [Integers](ref-integers.md) | `int`, `i8` to `i128`, `u8` to `u128`, `usize`, `isize` |
| [Floats](ref-floats.md) | `float`, `f64`, `f32` |
| [Booleans and Characters](ref-bool-and-char.md) | `bool`, `char` |
| [Conversions](ref-conversions.md) | `x as int` |
| [Text](ref-text.md) | `str` and `&str` |
| [Formatted Text](ref-formatted-text.md) | `f"{name} is {age}"` |
| [Lists](ref-lists.md) | `[T]` |
| [Fixed Arrays](ref-arrays.md) | `[T; 4]` |
| [Parts of Lists](ref-list-parts.md) | `&[T]`, `xs[1..3]` |
| [Bytes](ref-bytes.md) | `[u8]`, and the text and numbers in it |
| [Maps](ref-maps.md) | `[K: V]` |
| [Optionals](ref-optionals.md) | `T?` and `none` |
| [Structs](ref-structs.md) | `struct User { name: str }` |
| [Enums](ref-enums.md) | `enum Shape { Circle(r: float), Dot }` |
| [Function Types](ref-function-types.md) | `fn(int) -> int` |
| [Closures](ref-closures.md) | `\|x\| x + n`, a function without a name |

## Control flow

| Page | What is in it |
| :--- | :--- |
| [If](ref-if.md) | `if`, `else`, `if let` and `a ? b : c` |
| [When](ref-when.md) | Matching values and enums |
| [Loops](ref-loops.md) | `for`, `while`, `break` and `continue` |
| [Iterators](ref-iterators.md) | Types that work in a `for` loop |

## Functions and errors

| Page | What is in it |
| :--- | :--- |
| [Functions](ref-functions.md) | `fn`, parameters and results |
| [Methods](ref-methods.md) | Functions inside a type, and `equals` |
| [Traits](ref-traits.md) | `trait` and `impl`: the same functions for different types |
| [Generics](ref-generics.md) | Functions and types that work with any type |
| [Errors](ref-errors.md) | `fails`, `fail`, `try` and `else` |
| [Panics](ref-panics.md) | What stops a program |
| [Built-in Functions](ref-built-in-functions.md) | `print`, `str`, `assert`, `replace`, `read_file` |

## Memory

| Page | What is in it |
| :--- | :--- |
| [Ownership](ref-ownership.md) | Who frees a value, moves and `.copy()` |
| [Borrowing](ref-borrowing.md) | `&T` and `&mut T` |
| [From](ref-from.md) | Saying where a borrow comes from |
| [Automatic Closing](ref-closing.md) | `auto fn close(self)` |

## Whole programs

| Page | What is in it |
| :--- | :--- |
| [Modules](ref-modules.md) | `import` and `pub` |
| [Tests](ref-tests.md) | `test "name" { ... }` |
| [Calling C](ref-c.md) | `extern "C"` |
| [Structs and unions of C](ref-c-structs.md) | `struct point { x: f32, y: f32 }` in `extern "C"` |
| [C Calls Kraken](ref-c-callbacks.md) | A function or a closure as an argument for C |
| [Grammar](ref-grammar.md) | The exact syntax on one page |
| [Compiler Errors](ref-compiler-errors.md) | What each error means and how to fix it |
