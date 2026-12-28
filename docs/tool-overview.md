# Tools

One program, `kraken`, does everything: it builds, runs, tests, formats and checks your code, and it is the language server for your editor.

| Page | What is in it |
| :--- | :--- |
| [Commands](tool-cli.md) | Every command and option of `kraken` |
| [Project File](tool-project.md) | What can stand in `kraken.toml` |
| [Formatter](tool-fmt.md) | `kraken fmt` |
| [Linter](tool-lint.md) | `kraken lint` and all of its rules |
| [kraken reach](tool-reach.md) | What a program and its libraries can use |
| [Editors](tool-editors.md) | VS Code, Neovim and Zed |

## The usual day

```sh
kraken docs split     # look something up
kraken new hello      # start a project
cd hello
kraken run            # build and run it
kraken test           # run its tests
kraken lint --fix     # find mistakes, and repair the simple ones
kraken fmt            # format all files
kraken build          # make the program in target/
```

If something doesn't work, `kraken doctor` checks the installation.
