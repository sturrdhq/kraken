# Status and Roadmap

Kraken is at version 0.1. The language works, and this website runs on it. It can still change, so a new version may need changes in your code.

## What works today

| Part | State |
| :--- | :--- |
| The language | Everything in the [reference](ref-overview.md) |
| Library | The [modules](std-overview.md) of `std` |
| Tools | [Building, testing, formatting, checking](tool-overview.md) and [editors](tool-editors.md) |
| Systems | macOS and Linux |
| C | [Calling C functions](ref-c.md), and C files in a project |
| Memory safety | Checked by the compiler, with [proven rules](safety-and-proofs.md) |

## Being built

- **Lighter tasks**: a [task](concurrency.md) that waits needs less memory.

## Not there yet

- Packages from other people, and a place to publish them.
- Functions with values from around them (closures).
- `select`, to wait for several channels at once.
- Enums in [JSON](std-json.md#a-form-of-its-own) without code of their own.
- Windows.

## What you can use until then

| Missing | Use |
| :--- | :--- |
| A list with values of different types | An [enum](ref-traits.md#different-types-in-one-list) with one variant for each type |
| Closures | A function with [one more argument](function-values.md#give-it-more-to-work-with) |
| `select` | One channel, with an enum for the different messages |
| Packages | The source files in a folder of your program |
