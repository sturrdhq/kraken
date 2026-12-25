# Getting Started

Kraken compiles `.kr` files straight to native binaries with no garbage collector and no runtime VM. Getting it running on your machine takes about two minutes.

---

## What you need

- **Rust (`cargo`)** — the v0.1 compiler is written in Rust with zero external crate dependencies, so it builds quickly.
- **`clang`** — Kraken generates clean C11 and compiles it with `clang -O3` (or `-O0 -g` in `--debug` mode). On macOS, Apple's Xcode Command Line Tools already include `clang`.

---

## Install from source

Clone the repo and install the `kraken` binary onto your `PATH`:

```sh
cargo install --path .
```

Check that everything (including `clang` and the 18 bundled `std/*` modules) is wired up:

```sh
kraken --version
kraken doctor
```

If you'd rather not install globally, `cargo build --release` puts the binary at `target/release/kraken`.

### Prebuilt archive installer (`scripts/install.sh`)

For macOS and Linux (`arm64` and `x64`), `scripts/install.sh` installs a release archive (verifying its SHA-256 checksum), puts `kraken` in `$HOME/.kraken/bin` by default (override with `KRAKEN_INSTALL_DIR`), optionally updates your shell profile (`--add-to-path`), and runs `kraken doctor`:

```sh
sh scripts/install.sh --add-to-path
```

To install from a specific archive URL or local tarball, set `KRAKEN_INSTALL_URL` (and `KRAKEN_INSTALL_SHA256` if verifying manually).

---

## Your first program

Scaffold a new project with `kraken new`:

```sh
kraken new hello
cd hello
kraken run src/main.kr
```

`kraken new hello` creates `hello/kraken.toml`, `hello/src/main.kr`, and `hello/.gitignore` (refusing to overwrite an existing non-empty folder).

Or create a standalone file called `hello.kr`:

```kraken
fn greet(name: &str) {
    print(f"hey, {name}")
}

fn main() {
    let user = str("world")
    greet(&user)
}
//> hey, world
```

Compile and run it in one shot:

```sh
kraken run hello.kr
```

Output:

```text
hey, world
```

Want to keep the compiled native executable? Use `kraken build`:

```sh
kraken build hello.kr -o hello
./hello
```

By default `kraken run` and `kraken build` compile an optimized release binary (`clang -O3`, with `--overflow=auto` wrapping on integer overflow). Pass `--debug` when you want fast unoptimized builds with debug symbols and integer overflow panics (`kraken test` defaults to `--debug`), or override explicitly with `--overflow=auto|check|wrap`.

---

## Day-to-day commands

Everything ships inside the single `kraken` binary:

| Command | What it does |
| :--- | :--- |
| `kraken new <name>` | Scaffolds `<name>/kraken.toml`, `<name>/src/main.kr`, and `<name>/.gitignore`. |
| `kraken run <file.kr>` | Compiles to a temp native binary and runs it right away. |
| `kraken build <file.kr> [-o bin]` | Compiles and keeps the native binary (`--release` default, or `--debug`). |
| `kraken check <file.kr>` | Type-checks and borrow-checks your program without building. |
| `kraken test [paths]` | Discovers and runs `test "name" { ... }` blocks in isolated subprocesses (`--filter` / `-f`, `--debug` default). |
| `kraken fmt [paths]` | Formats files in place with Kraken's single standard style. |
| `kraken lint [paths]` | Checks for errors and untidy code (add `--fix` for safe auto-fixes). |
| `kraken lsp` | Starts the language server used by VS Code, Neovim, and Zed. |
| `kraken doctor` | Checks `kraken`, `clang`, bundled stdlib modules, and runs a compile-and-run smoke test. |
| `kraken --version` / `-V` | Prints the compiler version. |

For editor plugins and LSP features, see [CLI and Editor Setup](cli-and-editors.md).

---

## Where to go next

- Want a fast feel for the whole language? Read [A 5-Minute Tour](tour.md) or [Cheat Sheet](cheat-sheet.md).
- Coming from Rust, Go, or C++? Jump to [For Rust, Go, and C++ Devs](for-rust-go-cpp-devs.md).
- Ready to see how Kraken does memory safety without `'a` lifetimes? Read [Ownership and Borrowing](ownership-and-borrowing.md) or [Safety and Proofs](safety-and-proofs.md).
- Want to write tests or tune hot code? See [Testing](testing.md) and [Performance](performance.md).
