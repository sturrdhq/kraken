# Libraries

A library is code that several programs can use. It has a folder of its own, and a program names this folder in its `kraken.toml`.

## Make and use one

Two folders stand next to each other: the library `colors`, and the program `shop` that uses it.

```text
colors/
├── kraken.toml
└── src/
    ├── color.kr          module "colors"
    └── names/
        └── names.kr      module "colors/names"
shop/
├── kraken.toml
└── src/
    └── main.kr
```

```kraken project
// file: colors/kraken.toml
[package]
name = "colors"
version = "1.0.0"
kraken = "0.3"

// file: colors/src/color.kr
pub struct Color {
    pub red: int
    pub blue: int

    pub fn mix(&self, other: &Color) -> Color {
        return Color(
            red: (self.red + other.red) / 2,
            blue: (self.blue + other.blue) / 2,
        )
    }
}

// file: colors/src/names/names.kr
import Color from "colors"

pub fn find(name: &str) -> Color? {
    return when name {
        "red" { Color(red: 200, blue: 0) }
        "blue" { Color(red: 0, blue: 200) }
        _ { none }
    }
}

// file: shop/kraken.toml
[package]
name = "shop"
version = "0.1.0"

[dependencies]
colors = { path = "../colors" }

// file: shop/src/main.kr
import "colors"
import "colors/names"

fn main() {
    let red = names.find("red") else { return }
    let blue = colors.Color(red: 0, blue: 200)
    print(red.mix(&blue))
}
//> Color(red: 100, blue: 100)
```

- **No `main.kr`:** a library has a `kraken.toml` and a folder `src`. With a `main.kr` in it, it would be a program.
- **Files directly in `src`** are one module together, `"colors"`. A folder in there is a module of its own, `"colors/names"`.
- **`pub`** says what programs can use. Everything else stays inside the library.
- **The word in `[dependencies]`** is the one for `import`. It can be another one than the name of the library.
- **Nothing runs** when a library is added or built. There are no scripts for that.

## Work on a library

There is no command that makes a library. Run [`kraken new`](tool-cli.md#kraken-new), delete `src/main.kr`, and add the line [`kraken`](#which-kraken-it-needs) under `[package]` in `kraken.toml`.

These commands work in its folder, as in a program:

```sh
kraken check    # looks for errors in all files
kraken test     # runs its tests
kraken lint
kraken fmt
```

`kraken test` in a program only runs the tests of the program, not the ones of its libraries.

To try the library while you write it, put a small program into a folder next to `src`, such as `examples/demo`, with `colors = { path = "../.." }` in its own `kraken.toml`.

## Which Kraken it needs

A library has to say it, with the oldest version that works:

```toml
[package]
name = "colors"
version = "1.0.0"
kraken = "0.3"
```

If the Kraken on a computer is older, the build stops:

```text
error: the library `colors` needs Kraken 0.4, and this is Kraken 0.3.0
  = help: install a newer Kraken
```

Kraken 0.3 doesn't know libraries yet. It stops too, but says `dependencies are not supported yet`.

A program can have this line too.

## Libraries that need others

A library can have its own `[dependencies]`. The program doesn't see them. If it needs one of them itself, it names it in its own `kraken.toml`.

- Two libraries can each use another one with the same name, such as two different `util`. They don't get in each other's way, and their types are different types.
- If two paths lead to the same folder, it is one library, and its types fit together.
- Two modules can't import each other, also not in different libraries.

## What a library can't do

- **Use C:** `extern "C"` and `[c]` are an error for now. Move that file into the program, and give the library what it needs as an argument.
- **Import from the program.** It only sees its own modules and its own libraries.
- **Have links** in its folder `src`. All files have to be there themselves.
- **Decide how it is built.** `[build]` stands in the `kraken.toml` of the program.

Names of files have only letters, digits, `_`, `-` and `.`, and two of them can't differ only in large and small letters. That way, a library works on every system.

## From other people

There is no command yet that downloads a library. Get its folder yourself, for example with `git clone`, and name it with `path`.

All keys: [Project File](tool-project.md#dependencies).
