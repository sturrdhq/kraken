# Library

Everything in the standard library, `std`. It comes with `kraken`, so there is nothing to install. A program only contains the parts that it uses.

## Use a module

```kraken
import "std/math"
import { encode_hex } from "std/encoding"

fn main() {
    print(math.cos(0.0), encode_hex("hi".bytes()))
}
//> 1 6869
```

An import gives the module a name, or takes single things out of it. See [Imports](ref-modules.md#imports) for all forms. Each page starts with examples, and has every function and type under **Reference**.

## Data

| Module | What it is for |
| :--- | :--- |
| [`std/collections`](std-collections.md) | Sorting, sets, queues, sorted maps and pools |
| [`std/math`](std-math.md) | Sine, powers, logarithms and constants such as pi |
| [`std/random`](std-random.md) | Random numbers, and lists in a random order |
| [`std/regex`](std-regex.md) | Finding patterns in text |
| [`std/uuid`](std-uuid.md) | Ids that are different on all computers |

## Files and formats

| Module | What it is for |
| :--- | :--- |
| [`std/fs`](std-fs.md) | Reading and writing files and folders |
| [`std/path`](std-path.md) | Taking paths apart and joining them |
| [`std/json`](std-json.md) | JSON |
| [`std/toml`](std-toml.md) | TOML, for configuration |
| [`std/csv`](std-csv.md) | Tables as text |
| [`std/compress`](std-compress.md) | gzip, zlib and deflate |
| [`std/encoding`](std-encoding.md) | Hexadecimal and base64 |

## Web and network

| Module | What it is for |
| :--- | :--- |
| [`std/http`](std-http.md) | A web server with routes, cookies and forms, and calls to web services |
| [`std/template`](std-template.md) | Putting values into HTML safely |
| [`std/markdown`](std-markdown.md) | Markdown to HTML |
| [`std/docs`](std-docs.md) | A manual like this one, from Markdown files |
| [`std/net`](std-net.md) | TCP, UDP and Unix sockets |
| [`std/tls`](std-tls.md) | Encrypted connections |

## System

| Module | What it is for |
| :--- | :--- |
| [`std/os`](std-os.md) | Arguments, environment, input, and ending the program |
| [`std/exec`](std-exec.md) | Running other programs |
| [`std/clock`](std-clock.md) | The time, measuring and waiting |
| [`std/sync`](std-sync.md) | Tasks, channels and shared values |
| [`std/c`](std-c.md) | Text and bytes for functions of C |

## Data that lasts, and security

| Module | What it is for |
| :--- | :--- |
| [`std/sqlite`](std-sqlite.md) | A database in a file |
| [`std/hash`](std-hash.md) | SHA-256 and signatures |
| [`std/crypto`](std-crypto.md) | Encryption, passwords and keys |

## What needs no import

Text, lists, maps and numbers have [methods](ref-all-methods.md) of their own, and a few functions are [always there](ref-built-in-functions.md).
