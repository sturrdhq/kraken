# Project File

`kraken.toml` stands in the top folder of a project. It says what the program is called and how to build it.

## Example

```toml
[package]
name = "hello"
version = "0.1.0"
edition = "2026"
entry = "src/main.kr"

[build]
overflow = "check"

[c]
link = ["sqlite3"]
```

`kraken new` makes this file. A key that `kraken` doesn't know is an error, so a wrong spelling can't go unnoticed.

## package

| Key | | Meaning |
| :--- | :--- | :--- |
| `name` | needed | The name of the program. Letters, digits, `_` and `-` |
| `version` | needed | Three numbers, such as `"0.1.0"` |
| `edition` | | `"2026"` is the only one |
| `entry` | | The file with `fn main`. Without it, `src/main.kr` |

The folder of the `entry` is the top folder for [imports](ref-modules.md).

## build

| Key | Meaning |
| :--- | :--- |
| `overflow` | `"auto"`, `"check"` or `"wrap"`, as for [`--overflow`](tool-cli.md#kraken-build). An option in the command goes first |

## c

What a program with [`extern "C"`](ref-c.md) needs. Every key has a list.

| Key | Meaning |
| :--- | :--- |
| `link` | Libraries, by their short name: `"sqlite3"` and not `"libsqlite3.a"` |
| `sources` | C files that are built with the program |
| `include` | Folders with headers |
| `folders` | Folders with libraries |

Paths start at the folder of `kraken.toml`.

## dependencies

This table is there for later. Kraken has no packages yet.
