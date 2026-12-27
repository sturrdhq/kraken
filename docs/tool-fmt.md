# Formatter

`kraken fmt` gives all code the same look. There is one style and no settings.

## Use it

```sh
kraken fmt                # all files of the project
kraken fmt src/main.kr    # one file
kraken fmt --check        # only say which files would change
```

In an [editor](tool-editors.md), it can run each time you save. In a CI system, use `kraken fmt --check`, which ends with code 1 if a file isn't formatted.

## What it does

| Before | After |
| :--- | :--- |
| `let a=1+2` | `let a = 1 + 2` |
| `if x{print(x)}` | `if x { print(x) }` |
| Tabs, or 2 spaces | 4 spaces |
| A call that is too long for its line | One argument on each line, with a comma after the last one |
| Several empty lines | One |

It never changes what a program does, and comments stay where they are. A file with a mistake in its syntax isn't changed.
