# Getting Started

Install Kraken, then write and run a first program.

## Install

Run this in a terminal on a Mac or on Linux:

```sh
curl -fsSL https://kraken.thesunset.live/install.sh | sh
```

It puts one program, `kraken`, into the folder `~/.kraken/bin` and says how to add that folder to your `PATH`. With `| sh -s -- --add-to-path` at the end instead of `| sh`, it does that for you.

Kraken also needs **clang**, which turns its output into a program:

| System | Command |
| :--- | :--- |
| macOS | `xcode-select --install` |
| Ubuntu, Debian | `sudo apt install clang` |
| Fedora | `sudo dnf install clang` |

At the end, the script runs `kraken doctor`. That builds and runs a small program, and if something is missing, it says what.

- **Update:** run the same command again.
- **Remove:** delete the folders `~/.kraken` and `~/.cache/kraken`.
- **Look first:** [the script](../install.sh) is plain text. It compares the download with its SHA-256 checksum before it installs anything.

Windows isn't supported yet. You can try Kraken in the [playground](../playground.html) on any system.

## Write a program

Put this into a file called `hello.kr`:

```kraken
fn greet(name: &str) {
    print(f"Hello, {name}")
}

fn main() {
    greet("world")
}
//> Hello, world
```

- Every program starts in `main`.
- `name: &str` means that `greet` only reads the text. It doesn't get to keep it.
- `f"..."` puts values into a text.

On the website, you can try the examples on the page: click in the code, change it and press Run.

## Run it

```sh
kraken run hello.kr
```

To get a program that you can keep and give to others, build it:

```sh
kraken build hello.kr
./hello
```

It needs neither Kraken nor anything else to run.

## Make a project

For more than one file, start with a project:

```sh
kraken new shop
cd shop
kraken run
```

`kraken new` makes a folder with [`kraken.toml`](tool-project.md) and `src/main.kr`.

## While you write

| Command | What it does |
| :--- | :--- |
| [`kraken check`](tool-cli.md#kraken-check) | Looks for mistakes, without building |
| [`kraken test`](tool-cli.md#kraken-test) | Runs the tests |
| [`kraken fmt`](tool-fmt.md) | Puts the code into the usual form |
| [`kraken lint`](tool-lint.md) | Also finds code that is never used, and more |

[Editors](tool-editors.md) shows how to see mistakes while you type, in VS Code, Neovim and Zed.

## Next

- [Tour](tour.md): the whole language in a few minutes.
- [Types and Collections](types-and-collections.md): learn it step by step.
- [For Rust, Go and C++ Developers](for-rust-go-cpp-devs.md): what is the same and what isn't.
- [Playground](../playground.html): try it in the browser.
