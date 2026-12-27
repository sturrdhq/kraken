# Status and Roadmap

Kraken is at version 0.3. The [changelog](changelog.md) says what is new. The language works, and this website runs on it. It can still change, so a new version may need changes in your code.

## What works today

| Part | State |
| :--- | :--- |
| The language | Everything in the [reference](ref-overview.md) |
| Library | The [modules](std-overview.md) of `std` |
| Tools | [Building, testing, formatting, checking](tool-overview.md) and [editors](tool-editors.md) |
| Systems | macOS and Linux |
| C | [Functions and constants of C](ref-c.md), [structs with fields](ref-c-structs.md), [functions that C calls](ref-c-callbacks.md), and C and Objective-C files in a project |
| Libraries | [Code that several programs share](libraries.md), in a folder |
| Memory safety | Checked by the compiler, with [proven rules](safety-and-proofs.md) |

## Being built

- **Lighter tasks**: a [task](concurrency.md) that waits needs less memory.

## Not there yet

- Downloading [libraries](libraries.md) of other people.
- A [`union` of C](ref-c-structs.md#not-there-yet), and structs of C without a pointer.
- `select`, to wait for several channels at once.
- Windows.

## What you can use until then

| Missing | Use |
| :--- | :--- |
| A list with values of different types | An [enum](ref-traits.md#different-types-in-one-list) with one variant for each type |
| `select` | One channel, with an enum for the different messages |
| Downloading libraries | `git clone`, and its folder in [`kraken.toml`](libraries.md#from-other-people) |
