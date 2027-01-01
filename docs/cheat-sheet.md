# Cheat Sheet

The language on one page. Every part links to its details.

## Different from Rust and Go

| Not like this | But like this | Why |
| :--- | :--- | :--- |
| `User { name: "Ada" }` | `User(name: "Ada")` | A value is made like a [call](ref-structs.md). `Shape.Circle(r: 2.0)` too |
| `fn next(n: int) -> int { n + 1 }` | `fn next(n: int) -> int { return n + 1 }` | A function only gives back a value with [`return`](ref-functions.md#return), never its last line by itself |
| `load()?`, `if err != nil` | `let n = load() else err { print(err); return }` | The block after `else` [leaves](ref-errors.md#else), or its last line is the value. `load() else 0` gives another value, and `try load()` passes the error on |
| `jobs.remove(0).name` | `let job = jobs.remove(0) else { return }` | `remove`, `pop` and `get` give a [`T?`](ref-optionals.md), because there may be nothing |
| `name else "" == "Ada"` | `(name else "") == "Ada"` | `else` takes everything to its right |
| `greet(name)` | `greet(&name)` | `&` [lends](ref-borrowing.md) a `str`. Text in quotes doesn't need it |
| `i < xs.len()` | `i < xs.len() as int` | A length is a `usize`, and types of numbers [don't mix](ref-conversions.md). A limit can be one from the start: `const MOST: usize = 8` |
| `text.chars()`, `text.split_whitespace()` | `for c in text { }`, `text.split(" ")` | Two spaces in a row give an empty part. Use [text](ref-text.md) and not bytes, unless the input can be broken |
| `b == b'0'`, `b'0'..=b'9'` | `b == '0'`, `'0'..='9'` | A letter in single quotes fits a [byte](ref-bool-and-char.md#a-letter-as-a-byte) too |
| `line.split(',')`, `line.split(b",")` | `line.split(",")` | A separator is text in quotes, for [text](ref-text.md) and for [bytes](ref-bytes.md#search-and-split) |
| `line.find("GET")` | `line.index_of("GET")` | [`find`](ref-lists.md#find) looks for an item with a closure |
| `str::from_utf8(&data)?` | `let text = data.text() else { return }` | [`text`](ref-bytes.md#text-1) looks at the bytes without a copy |
| `*b`, `&data[1..4]` | `for b in data[1..4] { sum += b as int }` | A loop gives the numbers themselves, and a [part](ref-list-parts.md) is borrowed already |
| `"\{"` | `f"{{{name}}}"` | `{{` and `}}` are brackets in [formatted text](ref-formatted-text.md) |

JSON, a web server, HTTPS and SQLite are in the [library](std-overview.md), so you don't need packages for them. More differences: [For Rust, Go and C++ Developers](for-rust-go-cpp-devs.md).

## Basics

| Write | Meaning | More |
| :--- | :--- | :--- |
| `let x = 1` | A variable that keeps its value | [Variables](ref-variables.md) |
| `let mut x = 1` | One that can change | [Variables](ref-variables.md#let-mut) |
| `const LIMIT = 64` | A value that is known before the program runs | [Constants](ref-variables.md#const) |
| `x as float` | Convert a number | [Conversions](ref-conversions.md) |
| `f"{name}: {x:.2}"` | Text with values in it | [Formatted Text](ref-formatted-text.md) |
| `"""` before and after | Text over several lines, a `&str`. `f"""` has values in it | [Text](ref-text.md#over-several-lines) |
| `a ? b : c` | One of two values | [If](ref-if.md) |
| `// note` | A comment | [Syntax](ref-syntax.md#comments) |

## Types

| Type | Example | More |
| :--- | :--- | :--- |
| `int`, `u8`, `usize` | `42`, `0xFFu8` | [Integers](ref-integers.md) |
| `float`, `f32` | `2.5` | [Floats](ref-floats.md) |
| `bool`, `char` | `true`, `'a'` | [Booleans and Characters](ref-bool-and-char.md) |
| `str` | `let s: str = "hi"`, owns its text | [Text](ref-text.md) |
| `&str` | `"hi"`, only looks at text | [Text](ref-text.md) |
| `[T]` | `[1, 2, 3]` | [Lists](ref-lists.md) |
| `[T; 3]` | `[1, 2, 3]`, or `[0; 3]` | [Fixed Arrays](ref-arrays.md) |
| `&[T]` | `xs[1..3]` | [Parts of Lists](ref-list-parts.md) |
| `[K: V]` | `["a": 1]`, or `[:]` for an empty one | [Maps](ref-maps.md) |
| `T?` | `none` or a value | [Optionals](ref-optionals.md) |
| `fn(int) -> int` | The name of a function, or `\|x\| x + n` | [Function Types](ref-function-types.md), [Closures](ref-closures.md) |

## Your own types

| Write | Meaning | More |
| :--- | :--- | :--- |
| `struct User { name: str }` | Values that belong together | [Structs](ref-structs.md) |
| `struct Options { port: int = 8080 }` | A field with a [default value](ref-structs.md#default-values), so `Options()` works. A parameter can have one too | [Structs](ref-structs.md) |
| `enum Shape { Dot, Circle(r: float) }` | One of several things | [Enums](ref-enums.md) |
| `fn area(&self) -> float { }` | A method, inside the type | [Methods](ref-methods.md) |
| `trait Area { fn area(&self) -> float }` | A function that several types can have | [Traits](ref-traits.md) |
| `impl Area for Shape { }` | The code of a trait for one type | [Traits](ref-traits.md) |
| `struct Stack[T] { items: [T] }` | Works with any type | [Generics](ref-generics.md) |
| `impl Debug for Shape { }` | How `print` and `f"{x}"` show a type | [Traits](ref-traits.md#debug) |
| `fn total[T: Area](xs: &[T])` | Works with every type that has the trait | [Traits](ref-traits.md#in-generic-code) |

## Control flow

| Write | Meaning | More |
| :--- | :--- | :--- |
| `if a { } else { }` | Also gives a value | [If](ref-if.md) |
| `if let x = maybe { }` | Only if there is a value | [If](ref-if.md#if-let) |
| `when shape { Circle(r) { } _ { } }` | One block for each case | [When](ref-when.md) |
| `for i in 0..n { }` | The numbers from 0 to `n - 1` | [Loops](ref-loops.md) |
| `for x in &xs { }` | Read every item | [Loops](ref-loops.md#for) |
| `for x in &mut xs { }` | Change every item | [Loops](ref-loops.md#for) |
| `for x in c.receiver { }` | Read a channel to its end | [Loops](ref-loops.md#over-a-channel) |
| `for i, x in xs { }` | The number of each item, and the item | [Loops](ref-loops.md#count-the-items) |
| `for k, v in &map { }` | Keys and values | [Loops](ref-loops.md#for) |
| `while a { }` | As long as `a` is true | [Loops](ref-loops.md#while) |

## Missing values and errors

| Write | Meaning | More |
| :--- | :--- | :--- |
| `x else 0` | Another value for `none` or an error | [Optionals](ref-optionals.md#else) |
| `let v = x else { return }` | Leave if there is no value | [Optionals](ref-optionals.md#else) |
| `-> int fails str` | Can fail, with a `str` | [Errors](ref-errors.md) |
| `fail "why"` | End with an error | [Errors](ref-errors.md#fail) |
| `try f()` | Pass the error on, also [as another type](ref-errors.md#to-another-type-of-error) | [Errors](ref-errors.md#try) |
| `f() else err { ... }` | Handle the error | [Errors](ref-errors.md#else) |
| `if let x = f() { } else err { }` | One block for the result, one for the error | [If](ref-if.md#if-let-with-a-call-that-can-fail) |
| `assert(a, "why")` | Stop the program if `a` is false | [assert](ref-built-in-functions.md#assert) |

## Memory

| Write | Meaning | More |
| :--- | :--- | :--- |
| `f(x)` | Gives `x` away, but copies small values | [Ownership](ref-ownership.md) |
| `f(&x)` | Lets `f` read it | [Borrowing](ref-borrowing.md) |
| `f(&mut x)` | Lets `f` change it | [Borrowing](ref-borrowing.md) |
| `x.copy()` | A second one | [Ownership](ref-ownership.md#copy) |
| `-> &str from names` | The result points into `names` | [From](ref-from.md) |
| `replace(&mut x, new)` | Puts `new` there and gives the old value | [replace](ref-built-in-functions.md#replace) |
| `auto fn close(self)` | Runs when a value goes away | [Automatic Closing](ref-closing.md) |

Many can read a value, or one can change it. Never both at once.

## A bit of everything

```kraken
const DEFAULT_PORT = 8080

struct Guard {
    label: str

    auto fn close(self) {
        print("closed:", self.label)
    }
}

enum Status {
    Up(int)
    Down(str)
}

fn first_match(items: &[str], needle: &str) -> &str? from items {
    for item in items {
        if item.starts_with(needle) { return item }
    }
    return none
}

fn parse_port(raw: &str) -> int fails str {
    let n = raw.parse_int() else { fail "not an integer" }
    if n < 1 || n > 65535 { fail "out of range" }
    return n
}

fn check_host(raw_port: &str) -> Status {
    let port = parse_port(raw_port) else err { return Status.Down(err) }
    return Status.Up(port)
}

test "parse_port validates bounds" {
    let ok = parse_port("443") else -1
    assert(ok == 443)
    let bad = parse_port("99999") else -1
    assert(bad == -1)
}

fn main() {
    let _g = Guard(label: "session")
    let tags: [str] = ["api", "web", "cli"]
    let hit = first_match(&tags, "we") else "none"
    let ratio = 2.0 / 3.0

    let state = check_host("8080")
    when state {
        Up(p) { print(f"up:{p} ({p == DEFAULT_PORT ? "default" : "custom"})") }
        Down(msg) { print("down:", msg) }
    }

    print(f"hit={hit} has_cli={tags.contains("cli")} ratio={ratio:.2} all={tags.join(",")}")
}
//> up:8080 (default)
//> hit=web has_cli=true ratio=0.67 all=api,web,cli
//> closed: session
```

## Tasks

```kraken
import "std/sync"
import Sender from "std/sync"

fn double_and_send(n: int, out: Sender[int]) {
    let _ = out.send(n * 2)
}

fn main() {
    let ch = sync.channel[int](4)
    sync.spawn2(double_and_send, 21, ch.sender)
    let answer = ch.receiver.recv() else 0
    let done = sync.wait_all(5000)
    print(done, answer)
}
//> true 42
```

More: [Concurrency](concurrency.md), [`std/sync`](std-sync.md)

## Commands

| Command | What it does |
| :--- | :--- |
| `kraken docs split` | Looks something up, here `split`. `kraken docs` shows this page |
| `kraken new shop` | Makes a project |
| `kraken run main.kr` | Builds and runs |
| `kraken build main.kr -o app` | Builds a program to keep |
| `kraken check main.kr` | Only looks for mistakes |
| `kraken test` | Runs all tests |
| `kraken fmt` | Formats the code |
| `kraken lint --fix` | Finds unused code and more, and repairs what is safe |

More: [Commands](tool-cli.md)
