# std/toml

Reads and writes TOML, a format for configuration that people write by hand.

## Example

```kraken
import { DateTime, Table, Toml, parse } from "std/toml"

fn main() {
    let raw = "[package]\nname = \"squid\"\nthreads = 4\nreleased = 2026-05-27T07:32:00+02:00\n\n[[bin]]\nname = \"cli\"\n"
    let cfg = parse(raw) else err {
        print(err.to_text())
        return
    }

    let pkg = cfg.get("package") else { return }
    let name = (pkg.get("name") else { return }).as_str() else ""
    let threads = (pkg.get("threads") else { return }).as_float() else 0.0
    let when_rel = (pkg.get("released") else { return }).as_date_time() else { return }
    let bin0 = ((cfg.get("bin") else { return }).at(0) else { return }).get("name") else { return }
    print(name, threads, when_rel.offset() else 0, bin0.as_str() else "")

    // Building and writing a TOML file (plain values are written before tables)
    let mut doc = Table.new()
    let mut server = Table.new()
    server.set("port", Toml.Int(8080))
    doc.set("server", Toml.Table(server))
    doc.set("debug", Toml.Bool(true))
    print(doc.to_text().trim())

    // Single-line formatting, DateTime.parse, and BOM refusal
    print(Toml.Array([Toml.Int(1), Toml.Int(2)]).to_text())
    let dt = DateTime.parse("1979-05-27") else { return }
    print(dt.to_text(), dt.time().is_none())

    let _ = parse("\u{feff}a = 1") else err {
        print(err.to_text())
        return
    }
}
//> squid 4 120 cli
//> debug = true
//>
//> [server]
//> port = 8080
//> [1, 2]
//> 1979-05-27 true
//> line 1, column 1: the text starts with a byte order mark, which TOML doesn't have
```

- A [`Table`](#table) keeps its entries in the order of the file.
- [`as_float`](#tomlas_float) also takes a whole number, so a person can write `2` for `2.0`.
- Writing a table that was read doesn't keep its comments.

## Reference

Everything in `std/toml`:

| Name | What it is |
| :--- | :--- |
| [`parse`](#parse) | Reads a TOML file. |
| [`DateTime`](#datetime) | A date, a time, or both. |
| [`Date`](#date) | A day. |
| [`Time`](#time) | A time of day. |
| [`ParseError`](#parseerror) | What is wrong with a text that isn't TOML, and where. |
| [`Toml`](#toml) | A value in a TOML file. |
| [`Table`](#table) | Values with names, in the order they were read or added. |
| [`Entry`](#entry) | A name and its value in a table. |

## Functions

### parse

```api
fn parse(text: &str) -> Table fails ParseError
```

Reads a TOML file. It follows TOML 1.0, and a line can end with `\n` or `\r\n`. In a text over several
lines, both become `\n`.

These are refused as well, because a `Toml` can't hold them or to protect the program:
- more than 128 arrays and tables inside each other
- a whole number that doesn't fit in an `int`, or a number that is too large for a float

## DateTime

```api
struct DateTime
```

A date, a time, or both. `date`, `time` and `offset` say which parts there are:
- `1979-05-27T07:32:00Z` has all three, so it is an exact moment
- `1979-05-27T07:32:00` has a date and a time, but nobody knows for which part of the world
- `1979-05-27` is only a date, and `07:32:00` is only a time

### DateTime.parse

```api
fn parse(text: &str) -> DateTime?
```

Reads a date, a time or both, or returns `none` if this isn't one that exists, such as 30 February.

Digits after the ninth in a part of a second are left out. The second 60 is allowed, because some
years have one more second.

### DateTime.date

```api
fn date(&self) -> &Date?
```

The date, or `none` if there is only a time.

### DateTime.time

```api
fn time(&self) -> &Time?
```

The time, or `none` if there is only a date.

### DateTime.offset

```api
fn offset(&self) -> int?
```

Returns how many minutes the time is ahead of UTC, such as 120 for `+02:00`. It is negative west of
Greenwich.

### DateTime.to_text

```api
fn to_text(&self) -> str
```

The value as it is written in TOML.

## Date

```api
struct Date
```

A day.

| Field | Meaning |
| :--- | :--- |
| `year: int` | Such as 2026. |
| `month: int` | From 1 to 12. |
| `day: int` | From 1 to 31. |

## Time

```api
struct Time
```

A time of day.

| Field | Meaning |
| :--- | :--- |
| `hour: int` | From 0 to 23. |
| `minute: int` | From 0 to 59. |
| `second: int` | From 0 to 60. |
| `nanosecond: int` | From 0 to 999999999. |

## ParseError

```api
struct ParseError
```

What is wrong with a text that isn't TOML, and where. Lines and columns start at 1, and a column is
one character.

| Field | Meaning |
| :--- | :--- |
| `message: str` | What is wrong. |
| `line: int` | The line of the mistake. The first one is 1. |
| `column: int` | The character in the line. The first one is 1. |

### ParseError.to_text

```api
fn to_text(&self) -> str
```

The error as one line of text, with its place.

## Toml

```api
enum Toml
```

A value in a TOML file. `parse` reads a file, and gives the `Table` with everything in it.

`to_text` writes the value on one line, as it can be after a `=`. Use `Table.to_text` for a file.

| Variant | Meaning |
| :--- | :--- |
| `Bool(value: bool)` | `true` or `false` |
| `Int(value: int)` | A whole number. |
| `Float(value: float)` | A number with a `.` or an exponent. |
| `Str(text: str)` | Text. |
| `DateTime(value: DateTime)` | A date, a time or both. |
| `Array(items: [Toml])` | A list of values. |
| `Table(table: Table)` | Values with names. |

### Toml.as_bool

```api
fn as_bool(&self) -> bool?
```

The value of a `Bool`, or `none`.

### Toml.as_int

```api
fn as_int(&self) -> int?
```

The value of an `Int`, or `none`.

### Toml.as_float

```api
fn as_float(&self) -> float?
```

Returns a float, or a whole number that a float can hold exactly, up to 9007199254740991. So a
person can write `2` in a file and doesn't have to write `2.0`.

### Toml.as_str

```api
fn as_str(&self) -> &str?
```

The text of a `Str`, or `none`.

### Toml.as_date_time

```api
fn as_date_time(&self) -> &DateTime?
```

The value of a `DateTime`, or `none`.

### Toml.as_array

```api
fn as_array(&self) -> &[Toml]?
```

The items of an `Array`, or `none`.

### Toml.as_table

```api
fn as_table(&self) -> &Table?
```

The table, or `none`.

### Toml.at

```api
fn at(&self, i: usize) -> &Toml?
```

Returns a value of an array, or `none` if this isn't an array or it is shorter.

### Toml.get

```api
fn get(&self, name: &str) -> &Toml? from self
```

Returns the value with this name, or `none` if this isn't a table or it has no such name.

### Toml.to_text

```api
fn to_text(&self) -> str
```

Writes the value on one line, such as `[1, 2]` or `{ name = "Ada" }`.

## Table

```api
struct Table
```

Values with names, in the order they were read or added. A name is there only once.

`==` compares the order as well.

### Table.new

```api
fn new() -> Table
```

Makes an empty table.

### Table.list

```api
fn list(&self) -> &[Entry]
```

All entries, in order.

### Table.get

```api
fn get(&self, name: &str) -> &Toml? from self
```

Returns the value with this name. This looks through the entries one by one.

### Table.set

```api
fn set(&mut self, name: &str, value: Toml)
```

Adds a value at the end, or puts it in the place of the one that has this name.

### Table.to_text

```api
fn to_text(&self) -> str
```

Writes a TOML file. The same table always gives the same text, and `parse` reads the same values
from it, if there are at most 128 arrays and tables inside each other.

In each table, the tables come after all other values, because everything after a line such as
`[server]` belongs to that table. So the order can be different when the file is read again. An
array that is too long for one line gets a line for each value. Comments from a file that was read
aren't kept.

## Entry

```api
struct Entry
```

A name and its value in a table.

| Field | Meaning |
| :--- | :--- |
| `name: str` | The name. |
| `value: Toml` | The value. |
