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
kraken = "0.4"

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
- **The word in `[dependencies]`** is the one for `import`. It can be another one than the name of the library. A library called `my-colors` is `my_colors` there.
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

To try the library while you write it, put a small program into a folder `examples` next to `src`. It imports the library by its own name, and so do the files in a folder `tests`:

```sh
kraken run examples/show.kr    # starts with import "colors"
```

### Examples in comments

Put an example into the `///` comment of a function, and `kraken test` checks it too. This is a file in `src` of the library:

```kraken
/// The text in red, for a page.
///
/// ```kraken
/// import "colors"
///
/// print(colors.red("sun"))
/// //> <red>sun</red>
/// ```
pub fn red(text: &str) -> str {
    return f"<red>{text}</red>"
}
```

```text
  PASS  src/colors.kr:3 :: example of red (277ms)
```

- **Write it as a user of the library.** It is a file of its own, so it needs its imports, and it only sees what is `pub`.
- **`fn main` isn't needed.** A few lines are enough, and `try` works in them. The example can also have its own functions and structs.
- **With lines `//>`** it runs, and has to print exactly these lines. Without them, it only has to compile.

If a change in the library breaks an example, the test fails and shows the line in the comment. `kraken publish` runs the tests too, so it stops there.

For an example that shows a mistake or a panic, write a word after `kraken`: [Examples in comments](ref-tests.md#examples-in-comments) has all of them.

## Which Kraken it needs

A library has to say it, with the oldest version that works:

```toml
[package]
name = "colors"
version = "1.0.0"
kraken = "0.4"
```

If the Kraken on a computer is older, the build stops:

```text
error: the library `colors` needs Kraken 0.8, and this is Kraken 0.7.1
  = help: install a newer Kraken
```

Kraken 0.3 doesn't know libraries yet. It stops too, but says `dependencies are not supported yet`.

A program can have this line too.

## From git

A library can also come from a git repository.

### Find one

[Packages](https://kraken.thesunset.live/packages) lists libraries of other people, with a page for each version: what it is for, what it can reach, and every function and type. `kraken search` does the same in the terminal:

```sh
kraken search colors
```

Anybody can add a package to that list, and nobody has checked them. So look at the full address and not only at the name.

### Add it

This one exists, so you can try it in a project of your own:

```sh
kraken add github.com/sturrdhq/kraken-colors
```

```text
downloading github.com/sturrdhq/kraken-colors 1.0.0
added github.com/sturrdhq/kraken-colors 1.0.0
`import "colors"` leads to it
```

After that, `colors.rgb(255, 91, 58).hex()` is `#ff5b3a`. The command has added this line to `kraken.toml`:

```toml
[dependencies]
colors = { git = "github.com/sturrdhq/kraken-colors", version = "1.0.0" }
```

It has also written `kraken.lock`, with the exact commit and a checksum of the files. **Keep `kraken.lock` in git.** Then every build, on every computer, gets the same code, or it stops.

| Command | What it does |
| :--- | :--- |
| `kraken add example.com/ada/colors` | Adds the newest version |
| `kraken add example.com/ada/colors@1.4.0` | Adds this version |
| `kraken add example.com/ada/colors --as paint` | Uses another word, for `import "paint"` |
| `kraken add ../colors` | Adds a folder on this computer |
| `kraken add` | Brings `kraken.lock` in line after a change in `kraken.toml` |
| `kraken update` | Shows which libraries have newer versions |
| `kraken update colors` | Takes the newest version that fits |
| `kraken remove colors` | Removes it |

- **Downloads** only happen if this computer doesn't have a version yet. After that, a build needs no network. `kraken doctor` shows where the files are.
- **Nothing of a library runs** while it is downloaded or built.
- **A private repository** works with your ssh key: `kraken add ssh://git@example.com/ada/colors`.
- **`git` has to be installed.**

### What it can reach

When you add a library, `kraken add` says if it can use files, the network, other programs or environment variables, and where in its code. If a later version wants more, the command stops and changes nothing until you say yes, for example with `kraken update colors --allow net`. [kraken reach](tool-reach.md) shows the whole list, and says what it can't tell you.

### Which version you get

The one in `kraken.toml`, and never a newer one by itself. `kraken update` shows what is new:

```text
paint 1.0.0: 1.2.0 is there. `kraken update paint` takes it
paint 1.0.0: 2.0.0 is there, with changes that can break this program. `kraken add example.com/ada/paint@2.0.0` takes it
```

`kraken update paint` takes 1.2.0, and `kraken add` with the number takes 2.0.0.

If several libraries need the same one, everybody gets the highest version that one of them names. With 1.4.0 in your program and 1.6.0 in a library, both use 1.6.0.

Versions 1.x and 2.x count as two libraries, and one program can have both. So do 0.3.x and 0.4.x.

### If the code changes

If the code of a version isn't the one in `kraken.lock`, the build stops. The message says which of these it is:

| Message | What happened | What to do |
| :--- | :--- | :--- |
| ``the files of example.com/ada/colors 1.4.0 are not the ones in `kraken.lock` `` | Somebody changed `kraken.lock`, for example while solving a conflict in git | Take the file from git again |
| ``example.com/ada/colors 1.4.0 is not the code in `kraken.lock` `` | The same, or the author moved the tag of this version to other code | Find out which one it was |

If the author moved the tag, ask why. Only if you know that the new code is right, delete this version in `kraken.lock` and run `kraken add` again. A computer that already has the right files goes on with them.

### Publish your own

Push the library to a git server and give the commit a tag with a `v` in front, such as `v1.4.0`. The `version` in its `kraken.toml` has to be the same.

```sh
git tag v1.4.0
git push origin v1.4.0
```

Now everybody can add it by its address. `kraken.toml` and `src` have to stand at the top of the repository. A library from git can only need others from git, because a `path` is only on your own computer.

To put it into the list of packages too, run this in its folder:

```sh
kraken publish
```

You don't need an account. [`kraken publish`](tool-cli.md#kraken-publish) checks the library and then sends its address. You can also paste the address at [Add a package](https://kraken.thesunset.live/packages/add). The repository has to be public, on github.com, gitlab.com or codeberg.org.

- **The page** is made from the code: the `///` comments of everything that is `pub`, and the README. The first line of a comment stands in the overview.
- **A new version** is a new tag. The website looks for new ones once a day, or at once after `kraken publish`.
- **A version stays as it was.** If you move its tag to other code, its page says so. Make a new version instead.
- **To take it out,** write `listed = false` under `[package]` and publish a new version.

`kraken add` never asks this website. If the list is gone, every library still works.

## Libraries that need others

A library can have its own `[dependencies]`. The program doesn't see them. If it needs one of them itself, it names it in its own `kraken.toml`.

- Two libraries can each use another one with the same name, such as two different `util`. They don't get in each other's way, and their types are different types.
- If two paths lead to the same folder, it is one library, and its types fit together.
- Two modules can't import each other, also not in different libraries.

## C code in a library

A library can bring C files, or use a C library of the system. It works as in a program, with [`extern "C"`](ref-c.md) and [`[c]`](tool-project.md#c):

```kraken project
// file: tally/kraken.toml
[package]
name = "tally"
version = "1.0.0"
kraken = "0.9"

[c]
sources = ["c/tally.c"]
include = ["c"]

// file: tally/c/tally.h
#include <stdint.h>

int32_t tally_add(int32_t a, int32_t b);

// file: tally/c/tally.c
#include "tally.h"

int32_t tally_add(int32_t a, int32_t b) { return a + b; }

// file: tally/src/tally.kr
extern "C" from "tally.h" {
    fn tally_add(a: i32, b: i32) -> i32
}

/// The sum of two numbers.
pub fn add(a: int, b: int) -> int {
    return tally_add(a as i32, b as i32) as int
}

// file: app/kraken.toml
[package]
name = "app"
version = "0.1.0"

[dependencies]
tally = { path = "../tally" }

// file: app/src/main.kr
import "tally"

fn main() {
    print(tally.add(2, 3))
}
//> 5
```

- **You are asked first.** C code can do everything, and Kraken can't check it. So `kraken add` and `kraken update` ask before they bring the first C code of a library into your program, also if another library needs it. Without a terminal, such as on a build server, write `--allow c`.
- **A folder of its own:** the C files have to be in a folder such as `c`, and not next to `kraken.toml`. Everything in the folders of `sources` and `include` becomes a part of the library.
- **Names don't collide.** The C functions of a library are only for the library itself. Two libraries can have functions with the same names, or both bring `stb_image.h`. Only Objective-C classes need [different names](ref-compiler-errors.md#c-names), because macOS finds them by name.
- **A C library of the system** goes into `link`, and the program needs nothing for it. Name its packages in [`brew` and `apt`](tool-project.md#c), so that people see how to install it.
- **`folders`** is only for the library's own tests and examples. A program that needs such a folder names it itself.

[`kraken reach`](tool-reach.md) shows which libraries have C code.

Two things stay unchecked, so only add C code from people you trust:

- **What it does when the program runs.** It can do everything that the program can.
- **Which files it includes while it is built.** An `#include` can name any file on the computer.

No part of a library runs while you build. There are no build scripts.

## What a library can't do

- **Import from the program.** It only sees its own modules and its own libraries.
- **Have links** in its folder `src`. All files have to be there themselves.
- **Decide how it is built.** `[build]` stands in the `kraken.toml` of the program.

Names of files have only letters, digits, `_`, `-` and `.`, and two of them can't differ only in large and small letters. That way, a library works on every system.

All keys: [Project File](tool-project.md#dependencies).
