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
- **What can be shown:** numbers, `bool`, `char`, text and pointers to them. For an [optional](ref-optionals.md), say what to show for `none`: `{port else 80}`.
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

## Values that can't be shown

```kraken error
struct User { name: str }

fn main() {
    let user = User(name: str("Ada"))
    print(f"user: {user}")
}
```

```text
error: cannot format `User` in formatted text
  = help: only numbers, `bool`, `char` and text can go there
```

[`print`](ref-built-in-functions.md#print) can show every type, also structs and lists. For formatted text, give the type a method such as `to_text`.
