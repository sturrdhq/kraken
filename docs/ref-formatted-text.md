# Formatted Text

`f"..."` puts values into text. It gives a new `str`.

## Syntax

```kraken body
let name = "Ada"
let n = 3
print(f"{name} wrote {n} {n == 1 ? "file" : "files"}")
print(f"{{braces}}")
//> Ada wrote 3 files
//> {braces}
```

- **What goes between the braces:** any expression on one line, also a call, `try` or `? :`.
- **What can be shown:** every value, in the same way as with [`print`](ref-built-in-functions.md#print). Only an [optional](#optionals) needs an `else`.
- **`{{` and `}}`** are the braces themselves.
- **`f"""`** does the same for [text over several lines](ref-text.md#over-several-lines).
- The values are only read, from left to right. One of them can't change another one: `f"{s} {change(&mut s)}"` is an error.

## Options

A `:` after the value starts an option for how to write it.

| Option | For | What it does | Example | Result |
| :--- | :--- | :--- | :--- | :--- |
| `:.2` | floats | This many digits after the point, 0 to 15 | `{3.14159:.2}` | `3.14` |
| `:05` | integers | Leading zeros up to this width, 1 to 64 | `{42:05}` | `00042` |
| `:x` | integers | Hexadecimal | `{255:x}` | `ff` |
| `:X` | integers | Hexadecimal with large letters | `{255:X}` | `FF` |
| `:04x`, `:04X` | integers | Hexadecimal with leading zeros | `{255:04x}` | `00ff` |

```kraken body
let price = 12.5
let id = 7
print(f"{price:.2} #{id:04} 0x{255:02X}")
//> 12.50 #0007 0xFF
```

An option that doesn't fit the type is an error when the program is built.

## As an argument

`f"..."` fits a parameter of the type `&str`. The text is freed after the call.

```kraken
fn log(text: &str) { print("log:", text) }

fn main() {
    log(f"{1 + 1} files")
}
//> log: 2 files
```

It can't be kept as a `&str`, because then nobody owns the text:

```kraken error
fn main() {
    let line: &str = f"{1 + 1}"
    print(line)
}
```

```text
error: cannot bind formatted text to `&str`
  = help: remove the `&str` annotation so `let` owns the `str`
```

Write `let line = f"..."`, which is a `str`.

## Add to a text

`push_str(f"...")` writes the values right into a text that is there already, without another text in between:

```kraken body
let mut out = str("")
for i in 1..4 { out.push_str(f"{i},") }
print(out)
//> 1,2,3,
```

## Lists, structs and other values

They look as they do with [`print`](ref-built-in-functions.md#print). Text and characters have quotes when they are inside of another value:

```kraken
struct User { name: str, age: int }

fn main() {
    let users = [User(name: str("Ada"), age: 36)]
    print(f"{users.len()} user: {users}")
}
//> 1 user: [User(name: "Ada", age: 36)]
```

- `x.string()` is short for `f"{x}"`. Every type has it, also numbers: `5.string()`.
- A type can say itself how it is shown, with [`impl Debug`](ref-traits.md#debug).

## Optionals

An [optional](ref-optionals.md) can be `none`, so say what to show then: `{port else 80}`. Without the `else`, it is an error:

```kraken error
fn main() {
    let port: int? = none
    print(f"port {port}")
}
```

```text
error: cannot format `i64?` in formatted text
  = help: it can be `none`: write `{x else ...}`, or handle the `none` first
```
