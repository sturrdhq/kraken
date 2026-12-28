# Performance

Kraken makes C out of a program, and `clang` turns that into machine code. There is no garbage collector that stops the program. Most of the speed needs nothing from you. This page has what is left to do.

## Measure a release build

| Command | Makes |
| :--- | :--- |
| `kraken run`, `kraken build` | A fast program (`--release`) |
| `kraken test`, or with `--debug` | A slow one, which also checks numbers that get too large |

Measure with [`clock.monotonic_ns`](std-clock.md#monotonic_ns), and only measure release builds.

## Borrow instead of copying

A `.copy()` of a text, list or map needs new memory. A function that only reads takes a borrow:

```kraken
fn count(names: &[str], allowed: &[str: int], limit: int) -> int {
    let mut n = 0
    for name in names {
        let value = allowed.get(name) else { continue }
        if *value > limit { n += 1 }
    }
    return n
}

fn main() {
    let names: [str] = ["fast", "safe"]
    let allowed: [str: int] = ["fast": 10, "safe": 20]
    print(count(&names, &allowed, 15), allowed.contains("safe"))
}
//> 1 true
```

You can look into a `[str: int]` with a `&str`, as in `contains("safe")`. That makes no new text.

For several tasks that read the same value, use a [`Shared`](std-sync.md#shared-1).

## Go over parts of a text

`for line in text.lines()` goes through the text without making a list first:

```kraken
fn sum(text: &str) -> int {
    let mut total = 0
    for line in text.lines() { total += line.trim().parse_int() else 0 }
    return total
}

fn main() {
    print(sum("100\n250\n  -50"))
}
//> 300
```

The same goes for [`split`](ref-text.md#split), and for one part or the number of parts, as in `text.split(",")[1]` and `text.split(",").len()`. In a [regex](std-regex.md), `matches` and `parts` do it.

Each `text.split(",")[i]` starts at the front again. To use several parts, keep the list: `let parts = text.split(",")`.

## Print many lines

Each `print` is a call to the system. [`os.output`](std-os.md#print-a-lot) collects thousands of lines for one call. For lines that go into a file, [collect them in a text](std-fs.md#many-short-lines).

```kraken
import "std/os"

fn main() {
    let mut out = os.output()
    for n in 1..4 { out.write_str(f"{n}\n") }
}
//> 1
//> 2
//> 3
```

## Index in a loop

Each `xs[i]` checks that `i` is in the list. If the loop goes up to the length, the compiler sees that this is always so, and leaves the check out:

```kraken
fn add_up(xs: &mut [int]) {
    for i in 1..xs.len() { xs[i] += xs[i - 1] }
}

fn main() {
    let mut values = [1, 2, 3, 4]
    add_up(&mut values)
    print(values)
}
//> [1, 3, 6, 10]
```

If the end comes from somewhere else, as in `0..n`, it checks once before the loop.

## Get memory at once

If you know how many items will come, say so with [`reserve`](ref-lists.md#reserve). Then the list doesn't have to grow in many steps. Text and maps have it too.

## Keep numbers together

The items of a `[T]` lie next to each other, and the processor reads them fast. A type that contains itself, such as `Node?`, has a place of its own for every value. For many small values, use a list or a [`Pool`](std-collections.md#pool).

## Sort

[`sort`](std-collections.md#sort) has a special way for long lists of numbers. It takes at most 512 KB more memory, however long the list is. Text is sorted in place.

## Build for one processor

If a program only runs on one kind of computer, [`--cpu=native`](tool-cli.md#for-one-processor) lets it use everything that this processor has. Measure if it helps: it is mostly for loops over many numbers.

## Look at the result

```sh
kraken ir main.kr        # each step, with what is freed where
kraken emit-c main.kr    # the C code
```

In both, an index without a check has the note `/*unchecked*/`.

## How it works

- Because a `&mut` is always the only way to a value, `clang` can keep values in registers and work on several at once.
- Small values, up to 512 bytes, come from a fast allocator that every thread has for itself. When they are freed, their memory is used again for the next ones and not given back to the system. So a program can show more memory than it needs right now, but it doesn't grow from that.
- A `fails` costs as much as returning a value and a flag.
- Waiting for a socket or a channel doesn't take a thread of the system.
