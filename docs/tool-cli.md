# Commands

Every command of `kraken` and its options.

## All commands

| Command | What it does |
| :--- | :--- |
| [`kraken new <name>`](#kraken-new) | Makes a project |
| [`kraken docs [name]`](#kraken-docs) | Looks something up in these docs |
| [`kraken add [library]`](#kraken-add) | Adds a library |
| [`kraken remove <library>`](#kraken-remove) | Removes a library |
| [`kraken update [library]`](#kraken-update) | Takes a newer version, or shows what is new |
| [`kraken search <words>`](#kraken-search) | Finds libraries of other people |
| [`kraken publish`](#kraken-publish) | Puts a library into the list of packages |
| [`kraken reach [file]`](#kraken-reach) | Shows what can use files, the network and more |
| [`kraken run [file]`](#kraken-run) | Builds a program and runs it |
| [`kraken build [file]`](#kraken-build) | Builds a program |
| [`kraken check [file]`](#kraken-check) | Looks for errors without building |
| [`kraken test [paths]`](#kraken-test) | Runs the tests |
| [`kraken fmt [paths]`](#kraken-fmt) | Formats files |
| [`kraken lint [paths]`](#kraken-lint) | Finds mistakes and untidy code |
| [`kraken doctor`](#kraken-doctor) | Checks the installation |
| [`kraken lsp`](#kraken-lsp) | The language server for editors |
| [`kraken lex`, `ast`, `ir`, `emit-c`](#look-inside-the-compiler) | Show what the compiler does |
| `kraken --version`, `-V` | The version |

In a folder with a [`kraken.toml`](tool-project.md), or below it, `run`, `build`, `check`, `test`, `fmt`, `lint` and `reach` work without a path.

## kraken new

```sh
kraken new hello
```

Makes a folder with `kraken.toml`, `src/main.kr` and `.gitignore`. The name can have letters, digits, `_` and `-`. A folder that already has files in it isn't touched.

## kraken docs

```sh
kraken docs split          # one entry, or several with this name
kraken docs http.Call      # a type and its methods
kraken docs type-mismatch  # an error of the compiler
kraken docs parse_         # only the beginning: it suggests the names that fit
kraken docs HashMap        # a name from another language
kraken docs                # the cheat sheet
```

Shows what these docs say about one name, as plain Markdown. Capital letters don't matter. If more than three entries have the name, you get a list with their whole names, such as `list.get` and `map.get`.

| Option | What it does |
| :--- | :--- |
| `--page` | Lists all pages |
| `--page <page>` | Shows a whole page, such as `ref-lists` or `std-http` |

In a project, the public names of its [libraries](libraries.md) are there too, with the `///` comments above them: `kraken docs colors.mix`.

The docs are in the compiler, so they always fit its version and work offline. If a program uses a name that Kraken doesn't have, such as `text.chars()`, the error names the entry with what to use.

## kraken add

```sh
kraken add example.com/ada/colors
kraken add example.com/ada/colors@1.4.0
kraken add ../colors
kraken add
```

Adds a [library from git](libraries.md#from-git) or from a folder to `kraken.toml`. Without a version, it takes the newest one. If the program has the library already, `@1.4.0` changes its version. Without a library, it downloads what `kraken.toml` names and brings [`kraken.lock`](tool-project.md#krakenlock) in line, so run that after each change by hand.

| Option | What it does |
| :--- | :--- |
| `--as <name>` | The word for `import`, instead of the name of the library |
| `--allow <kinds>` | Accepts that a library [wants something new](tool-reach.md#when-a-library-wants-something-new), such as `files,net` |

If a library has [C code](libraries.md#c-code-in-a-library), it asks before it adds it. It needs `git` for a library from git.

## kraken remove

```sh
kraken remove colors
```

Takes libraries out of `kraken.toml` and `kraken.lock`. It also has [`--allow`](#kraken-add).

## kraken update

```sh
kraken update           # shows which libraries have newer versions
kraken update colors    # takes the newest one that fits
```

From 1.4.0 it goes to the newest 1.x, and never to 2.0.0. See [Which version you get](libraries.md#which-version-you-get). It also has [`--allow`](#kraken-add).

## kraken search

```sh
kraken search postgres
```

Searches the [packages](libraries.md#find-one) on this website, and prints the address, the newest version and the description of each. Without words, it shows the newest ones. Give the address to [`kraken add`](#kraken-add).

## kraken publish

```sh
kraken publish
```

Run it in the folder of a library, after you have pushed the tag of a version. It looks for everything that is often forgotten:

- `description` and `license` in [`kraken.toml`](tool-project.md#package), a `README.md`, and a file `LICENSE` with the whole text
- no library that is only a `path` on your computer
- no errors, and all tests pass, also the [examples in the comments](ref-tests.md#examples-in-comments)
- the tag, such as `v1.4.0`, is on the git server, and the code, the README and the licence there are the same as in your folder

Then it sends the address of the repository to this website, and nothing else. It waits until the page is there, or says why there can't be one. See [Publish your own](libraries.md#publish-your-own).

## kraken reach

```sh
kraken reach
kraken reach hello.kr
```

Shows for each module and each library if it can use files, the network, other programs, C code or environment variables, and where. See [kraken reach](tool-reach.md).

## kraken run

```sh
kraken run
kraken run src/main.kr
kraken run src/main.kr -- input.txt --verbose
```

Builds the program in a temporary folder and runs it. Everything after `--` goes to the program, which reads it with [`os.args`](std-os.md#args). The exit code is the one of the program. If the system stops the program, for example because the memory is full, an [error](ref-compiler-errors.md#stopped) says so. The options are the same as for `build`, without `-o`.

## kraken build

```sh
kraken build
kraken build src/main.kr -o hello
```

Makes one file that runs without `kraken`. In a project it is `target/<name>`. A [library](libraries.md) isn't a program, so `build` and `run` don't work there. For a single file it has the name of the file, in the current folder.

| Option | What it does |
| :--- | :--- |
| `-o <file>` | Where the program goes |
| `--release` | Fast code. This is the default |
| `--debug` | Builds faster, and an [overflow](ref-integers.md#overflow) panics |
| `--cpu=native` | A program for the processor in this computer. See [below](#for-one-processor) |
| `--overflow=auto` | Panics with `--debug`, and wraps around with `--release`. This is the default |
| `--overflow=check` | Always panics |
| `--overflow=wrap` | Always wraps around |
| `--error-format=json` | [Errors as JSON](#errors-as-json) |

Building needs `clang`. `kraken doctor` says how to get it. If there isn't enough memory for `clang`, the [error](ref-compiler-errors.md#no-memory) says so.

### For one processor

A program normally runs on every processor of its kind, so it can't use what only newer ones have. `--cpu=native` makes one for the processor in this computer, and `--cpu=<name>` for another, such as `x86-64-v3`. `clang --print-supported-cpus` lists the names.

- It can make loops over many numbers faster. The results stay the same.
- On an older processor, such a program doesn't start, or stops with "illegal instruction". So don't use it for a program that you give to others.
- It only works for a release build. `kraken run` has it too.

## kraken check

```sh
kraken check src/main.kr
```

Finds all errors without making a program, which is much faster. In a [library](libraries.md), it looks at every file. It takes `--error-format=json`.

## kraken test

```sh
kraken test
kraken test server/ math.kr
kraken test --filter parse
```

Runs the [`test` blocks](ref-tests.md) in these files and folders. Without a path, it looks in the current folder and below, but not in hidden folders and `target/`. In a library, it also checks the [examples in the comments](ref-tests.md#examples-in-comments).

| Option | What it does |
| :--- | :--- |
| `--filter <text>`, `-f <text>` | Only tests with this text in their name |
| `--exact` | The name has to be exactly the text of `--filter` |
| `--debug` | An overflow panics. This is the default for tests |
| `--release` | Fast code, as in the finished program |

```text
  PASS  src/main.kr :: one (152ms)
  FAIL  src/main.kr :: two (4ms)
        kraken panic: assertion failed: not equal
          --> src/main.kr:6:21
             in test "two"

1 passed, 1 failed (301ms)
```

The exit code is 1 if a test failed.

## kraken fmt

```sh
kraken fmt
kraken fmt --check
```

Formats files in place. See [Formatter](tool-fmt.md).

| Option | What it does |
| :--- | :--- |
| `--check` | Changes nothing, and lists the files that aren't formatted. The exit code is 1 if there are any |
| `--stdin` | Reads code from the input and writes the result to the output |

## kraken lint

```sh
kraken lint
kraken lint --fix
```

Finds all errors and gives warnings. See [Linter](tool-lint.md).

| Option | What it does |
| :--- | :--- |
| `--fix` | Repairs what can be repaired without changing what the program does |
| `--error-format=json` | [Errors as JSON](#errors-as-json) |

The exit code is 1 if there is an error. Warnings don't change it.

## kraken doctor

Checks the version, `clang` and the library, and builds and runs a small program. On a Mac, it also builds an [Objective-C file](ref-c.md#objective-c). If something is missing, it says how to install it. It also shows how large the [cache](#the-cache) and the downloaded [libraries](libraries.md#from-git) are, and where.

## The cache

Parts of a program that are already compiled are in `~/.cache/kraken`, so the next build is faster. The folder stays at about 1 GB: what no build has used for 5 days is deleted, and then the oldest files. Files from the last hour stay, so many large builds in a row can go over it for a while. You can delete the folder at any time.

If `XDG_CACHE_HOME` is set, the folder is `$XDG_CACHE_HOME/kraken`.

## kraken lsp

Editors start this by themselves. See [Editors](tool-editors.md).

## Errors as JSON

`check`, `build` and `lint` take `--error-format=json`. They write a list with one object for each problem:

```json
{
  "severity": "error",
  "message": "cannot change `count`, because it was made without `mut`",
  "file": "src/main.kr", "line": 3, "column": 5, "end_line": 3, "end_column": 10,
  "labels": [{ "file": "src/main.kr", "line": 2, "column": 9, "message": "made without `mut`" }],
  "notes": [],
  "help": "write `let mut`:\n    let mut count = 0",
  "rule": null,
  "code": "not-mutable"
}
```

`code` is the short name in [Compiler Errors](ref-compiler-errors.md), and `rule` is the name of a [warning](tool-lint.md#rules).

## Look inside the compiler

| Command | Shows |
| :--- | :--- |
| `kraken lex <file>` | The words that the file is made of |
| `kraken ast <file>` | The program as a tree |
| `kraken ir <file>` | The steps of the program, with every place where memory is freed |
| `kraken emit-c <file>` | The C code that `clang` gets |
