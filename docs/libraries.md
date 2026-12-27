# Libraries

A library is code that several programs can use. It has a folder of its own, and a program names it in its `kraken.toml`.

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

## From git

A library can also come from a git repository. Name its address and a version:

```toml
[dependencies]
colors = { git = "github.com/sturrdhq/kraken-colors", version = "1.0.0" }
```

Then run this once, and again after each change in `[dependencies]`:

```sh
kraken add
```

```text
added github.com/sturrdhq/kraken-colors 1.0.0
```

This library exists, so you can try it. After `import "colors"`, `colors.rgb(255, 91, 58).hex()` is `#ff5b3a`.

`kraken add` downloads the library and writes `kraken.lock`, with the exact commit and a checksum of the files. **Keep `kraken.lock` in git.** Then every build, on every computer, gets the same code, or it stops.

- **Downloads** only happen if this computer doesn't have a version yet. After that, a build needs no network. `kraken doctor` shows where the files are.
- **Nothing of a library runs** while it is downloaded or built.
- **A private repository** works with your ssh key: `git = "ssh://git@example.com/ada/colors"`.
- **`git` has to be installed.**

### Which version you get

The one that you name, and never a newer one by itself. For an update, change the number in `kraken.toml` and run `kraken add`.

If several libraries need the same one, everybody gets the highest version that one of them names. With 1.4.0 in your program and 1.6.0 in a library, both use 1.6.0.

Versions 1.x and 2.x count as two libraries, and one program can have both. So do 0.3.x and 0.4.x.

### If the code changes

If somebody moves the tag of a version to other code, `kraken.lock` no longer fits. A computer that already has the right files goes on with them. One that has to download them stops:

```text
error: example.com/ada/colors 1.4.0 is not the code in `kraken.lock`
```

Ask the author why, before you delete this version in `kraken.lock` and run `kraken add` again.

### Publish your own

Push the library to a git server and give the commit a tag with a `v` in front, such as `v1.4.0`. The `version` in its `kraken.toml` has to be the same.

```sh
git tag v1.4.0
git push origin v1.4.0
```

`kraken.toml` and `src` have to stand at the top of the repository. A library from git can only need others from git, because a `path` is only on your own computer.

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

All keys: [Project File](tool-project.md#dependencies).
