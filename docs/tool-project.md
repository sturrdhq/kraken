# Project File

`kraken.toml` stands in the top folder of a program or a [library](libraries.md). It says what it is called, what it needs and how to build it.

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

[dependencies]
colors = { path = "../colors" }
```

`kraken new` makes this file. A key that `kraken` doesn't know is an error, so a wrong spelling can't go unnoticed.

## package

| Key | | Meaning |
| :--- | :--- | :--- |
| `name` | needed | The name of the program or library. Letters, digits, `_` and `-` |
| `version` | needed | Three numbers, such as `"0.1.0"` |
| `edition` | | `"2026"` is the only one |
| `entry` | | The file with `fn main`. Without it, `src/main.kr`. A library has none |
| `description` | needed to publish | What it is for, in one sentence |
| `license` | needed to publish | The licence, such as `"MIT"` |
| `listed` | | With `false`, the library isn't in the [list of packages](libraries.md#publish-your-own) |
| `kraken` | needed in a library | The oldest Kraken that works, such as `"0.4"`. An older one stops and says so. Kraken 0.3.0 only says that it doesn't know this key |

The folder of the `entry` is the top folder for [imports](ref-modules.md).

## build

| Key | Meaning |
| :--- | :--- |
| `overflow` | `"auto"`, `"check"` or `"wrap"`, as for [`--overflow`](tool-cli.md#kraken-build). An option in the command goes first |

## c

What a program or a [library](libraries.md#c-code-in-a-library) with [`extern "C"`](ref-c.md) needs. Every key has a list.

| Key | Meaning |
| :--- | :--- |
| `link` | Libraries, by their short name: `"sqlite3"` and not `"libsqlite3.a"` |
| `sources` | C files that are built with the program, and on a Mac also [Objective-C files](ref-c.md#objective-c) (`.m`) |
| `include` | Folders with headers |
| `folders` | Folders with libraries |
| `frameworks` | Frameworks of macOS, by their name: `"CoreGraphics"`. Not needed for those that only `.m` files use |
| `brew` | Homebrew packages with the libraries in `link`, such as `"raylib"` |
| `apt` | The same for Debian and Ubuntu, such as `"libraylib-dev"` |

If a library is missing, the error shows the command that installs the package from `brew` or `apt`. Kraken never installs one itself. On a Mac, it finds the headers and libraries of the packages in `brew` without `include` and `folders`.

Paths start at the folder of `kraken.toml`, and `"."` is this folder itself. With a `.m` file or a framework, the project can only be built on a Mac.

## dependencies

The [libraries](libraries.md) that the program uses. Each has a line:

```toml
[dependencies]
colors = { path = "../colors" }
charts = { git = "example.com/ada/charts", version = "1.4.0" }
```

- The word on the left is the one for `import "colors"`. If two libraries have the same name, choose another word for one of them.
- `path` leads to the folder with the `kraken.toml` of the library. It starts at the folder of this file, so it can't be a full path such as `/home/ada/colors`.
- The word can't be the name of a file or folder in your `src`, and not `std` or `main`.
- `git` is the address of a repository, without `https://` and `.git`. For a private one, write `ssh://git@example.com/ada/charts`.
- `version` belongs to `git`. It has three numbers, and the repository needs a tag with a `v` in front, `v1.4.0`.

[`kraken add`](tool-cli.md#kraken-add) writes these lines. After a change by hand, run it without a library.

## kraken.lock

`kraken add` writes this file. It has the commit and a checksum for each [library from git](libraries.md#from-git), so that every build gets the same code. The line `uses` says [what it can reach](tool-reach.md). Keep it in git, and don't change it by hand.
