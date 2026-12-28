# Kraken Docs

The groups and pages of the docs, in their order. `std/docs` makes the page list from this file. The start of a file's name says which part it belongs to: `ref-` for the reference, `std-` for the library, `tool-` for the tools, and everything else for the guide.

## Start

- [Getting Started](getting-started.md) — install Kraken and run a first program.
- [Tour](tour.md) — the whole language in a few minutes.
- [Cheat Sheet](cheat-sheet.md) — the language on one page, and what is different from Rust and Go.
- [For Rust, Go and C++ Developers](for-rust-go-cpp-devs.md) — what is the same and what is different.

## Learn the language

- [Types and Collections](types-and-collections.md) — numbers, text, lists, maps and loops.
- [Structs and Enums](structs-enums-and-recursion.md) — types of your own, and `when`.
- [Optionals and Errors](optionals-and-errors.md) — values that can be missing, and calls that can fail.
- [Ownership and Borrowing](ownership-and-borrowing.md) — who frees a value, and how to use it without owning it.
- [Where Borrows Come From](from-clauses.md) — `from` in signatures.
- [Methods, Iterators and Closing](methods-iterators-and-closing.md) — functions of types, traits, and cleaning up.
- [Generics](generics.md) — code that works with any type.
- [Function Values](function-values.md) — passing functions around.
- [Modules and Imports](modules-and-imports.md) — programs with more than one file.
- [Libraries](libraries.md) — code that several programs share.

## Build something

- [Cookbook](cookbook.md) — short programs for common tasks.
- [Testing](testing.md) — tests next to the code.
- [Concurrency](concurrency.md) — tasks, channels, shared values and locks.
- [Web Apps](building-web-apps.md) — routes, JSON, templates and files.
- [Web Services](web-services.md) — load an address, and use the API of another service.
- [Performance](performance.md) — what makes a program fast.

## About Kraken

- [Safety and Proofs](safety-and-proofs.md) — how memory safety is checked and proven.
- [Status and Roadmap](status-and-roadmap.md) — what works today and what comes next.
- [Changelog](changelog.md) — what is new in each version, and what to change in your programs.

## Look it up

- [Overview](ref-overview.md) — all parts of the reference.
- [A to Z](ref-a-to-z.md) — every name, with a link.
- [Compiler Errors](ref-compiler-errors.md) — what each error means and how to fix it.

## Basics

- [Syntax](ref-syntax.md) — comments, statements, line breaks and names.
- [Keywords](ref-keywords.md) — every word with a meaning of its own.
- [Operators](ref-operators.md) — every operator, and which one goes first.
- [Variables and Constants](ref-variables.md) — `let`, `let mut` and `const`.

## Types

- [Integers](ref-integers.md) — whole numbers.
- [Floats](ref-floats.md) — numbers with a fraction.
- [Booleans and Characters](ref-bool-and-char.md) — `bool` and `char`.
- [Conversions](ref-conversions.md) — `as`.
- [Text](ref-text.md) — `str` and `&str`.
- [Formatted Text](ref-formatted-text.md) — `f"..."`.
- [Lists](ref-lists.md) — `[T]`.
- [Fixed Arrays](ref-arrays.md) — `[T; N]`.
- [Parts of Lists](ref-list-parts.md) — `&[T]`.
- [Bytes](ref-bytes.md) — `[u8]`, and the text and numbers in it.
- [Maps](ref-maps.md) — `[K: V]`.
- [Optionals](ref-optionals.md) — `T?` and `none`.
- [Structs](ref-structs.md) — `struct`.
- [Enums](ref-enums.md) — `enum`.
- [Function Types](ref-function-types.md) — `fn(int) -> int`.
- [Closures](ref-closures.md) — `|x| x + n`.
- [All Methods](ref-all-methods.md) — the methods of text, lists, maps, optionals and numbers.

## Control flow

- [If](ref-if.md) — `if`, `else` and `if let`.
- [When](ref-when.md) — matching values.
- [Loops](ref-loops.md) — `for`, `while`, `break` and `continue`.
- [Iterators](ref-iterators.md) — types that work in a loop.

## Functions and errors

- [Functions](ref-functions.md) — `fn`, parameters, results and `main`.
- [Methods](ref-methods.md) — functions inside a type.
- [Traits](ref-traits.md) — the same functions for different types.
- [Generics](ref-generics.md) — `[T]`.
- [Errors](ref-errors.md) — `fails`, `fail`, `try` and `else`.
- [Panics](ref-panics.md) — what stops a program.
- [Built-in Functions](ref-built-in-functions.md) — `print`, `str`, `assert`, `replace` and `read_file`.

## Memory

- [Ownership](ref-ownership.md) — moves and copies.
- [Borrowing](ref-borrowing.md) — `&` and `&mut`.
- [From](ref-from.md) — `from`.
- [Automatic Closing](ref-closing.md) — `auto fn close`.

## Whole programs

- [Modules](ref-modules.md) — files, imports and `pub`.
- [Tests](ref-tests.md) — `test` and `assert`.
- [Calling C](ref-c.md) — `extern "C"`.
- [Structs of C](ref-c-structs.md) — structs with fields from a C header.
- [C Calls Kraken](ref-c-callbacks.md) — functions that a C library calls.
- [Grammar](ref-grammar.md) — the exact syntax.

## Library

- [Overview](std-overview.md) — all modules by task.

## Data

- [collections](std-collections.md) — sorting, sets, queues, sorted maps and pools.
- [math](std-math.md) — sine, powers, logarithms and constants.
- [random](std-random.md) — random numbers.
- [regex](std-regex.md) — patterns in text.
- [uuid](std-uuid.md) — ids that are different everywhere.

## Files and formats

- [compress](std-compress.md) — gzip, zlib and deflate.
- [csv](std-csv.md) — tables as text.
- [encoding](std-encoding.md) — hexadecimal and base64.
- [fs](std-fs.md) — files and folders.
- [json](std-json.md) — JSON.
- [path](std-path.md) — paths.
- [toml](std-toml.md) — TOML.

## Web and network

- [docs](std-docs.md) — a manual from Markdown files.
- [http](std-http.md) — a web server, and calls to web services.
- [markdown](std-markdown.md) — Markdown to HTML.
- [net](std-net.md) — TCP, UDP and Unix sockets.
- [template](std-template.md) — values in HTML.
- [tls](std-tls.md) — encrypted connections.

## System

- [c](std-c.md) — text, bytes and structs for C.
- [clock](std-clock.md) — time.
- [exec](std-exec.md) — running other programs.
- [os](std-os.md) — arguments, environment, input and fast output.
- [sync](std-sync.md) — tasks, channels and locks.

## Storage and security

- [crypto](std-crypto.md) — encryption, passwords and keys.
- [hash](std-hash.md) — SHA-256 and signatures.
- [sqlite](std-sqlite.md) — a database.

## Tools

- [Overview](tool-overview.md) — what `kraken` can do.
- [Commands](tool-cli.md) — every command and option.
- [Project File](tool-project.md) — `kraken.toml`.
- [Formatter](tool-fmt.md) — `kraken fmt`.
- [Linter](tool-lint.md) — `kraken lint` and its rules.
- [Reach](tool-reach.md) — what a program and its libraries can use.
- [Editors](tool-editors.md) — VS Code, Neovim and Zed.
