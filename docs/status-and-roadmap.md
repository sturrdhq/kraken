# Status and Roadmap

Kraken is at version 0.7. The [changelog](changelog.md) says what is new.

The language works, and this website runs on it. It can still change, so a new version may need changes in your code. [`kraken lint --fix`](tool-lint.md) makes many of them for you, and the changelog shows the others.

## What works today

| Part | State |
| :--- | :--- |
| The language | Everything in the [reference](ref-overview.md) |
| Library | The [modules](std-overview.md) of `std`, such as a [web server](building-web-apps.md), [calls to web services](web-services.md), [JSON](std-json.md) and [SQLite](std-sqlite.md) |
| Tools | [Building, testing, formatting, checking](tool-overview.md) and [editors](tool-editors.md) |
| Systems | macOS and Linux, both with ARM and with x86-64 |
| C | [Functions and constants of C](ref-c.md), [structs with fields](ref-c-structs.md), [functions that C calls](ref-c-callbacks.md), and C and Objective-C files in a project |
| Libraries | [Code that several programs share](libraries.md), in a folder or from git, and a list of [what each of them may reach](tool-reach.md) |
| Memory safety | Checked by the compiler, with [proven rules](safety-and-proofs.md) |

## Being built

- **Shorter JSON**: a list or a map as you write it, such as `["ok": true]`, becomes [JSON](std-json.md) by itself.
- **Lighter tasks**: a [task](concurrency.md) that waits needs less memory.

## Not there yet

- Windows.
- A place to search for [libraries](libraries.md) of other people.
- Libraries that use C. A program can use it.
- Some parts of C, such as [a function in a field of a struct](ref-c-structs.md#not-there-yet).
- Some parts of [traits](ref-traits.md#not-there-yet), such as one that changes `<`.
- `select`, to wait for several channels at once.

## What you can use until then

| Missing | Use |
| :--- | :--- |
| Windows | The [playground](../playground.html), to try Kraken |
| A list with values of different types | An [enum](ref-traits.md#different-types-in-one-list) with one variant for each type |
| `select` | One channel, with an enum for the different messages |
