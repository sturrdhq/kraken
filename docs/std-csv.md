# std/csv

Reads and writes tables as text, with a comma or something else between the values.

## Example

```kraken
import { Delimiter, Table, parse } from "std/csv"

fn main() {
    let mut table = Table.parse("name,note\nAda,\"likes, commas\"\n") else err {
        print(err.to_text())
        return
    }
    table.add([str("Grace"), str("said \"hi\"")]) else _ { return }

    print(table.rows().len(), table.get(0, "note") else "", table.get(1, "name") else "")
    print(table.to_text_with(Delimiter.Semicolon).trim())

    let rows = parse("a,b\n1,2\n") else _ { return }
    print("raw rows:", rows.len(), rows[1])
}
//> 2 likes, commas Grace
//> name;note
//> Ada;likes, commas
//> Grace;"said ""hi"""
//> raw rows: 2 ["1", "2"]
```

## With or without names

- [`Table`](#table) has names for its columns, from the first row. Each row has to be as long as the first one.
- [`parse`](#parse) and [`to_text`](#to_text) work with plain rows, which can have different lengths.

## Excel

Programs such as Excel run a cell that starts with `=`, `+`, `-` or `@` as a formula, also if it has quotes around it. Check values from visitors before you put them into a file for somebody else.

## Reference

Everything in `std/csv`:

| Name | What it is |
| :--- | :--- |
| [`parse`](#parse) | Reads the rows of a CSV file with commas between the values. |
| [`parse_with`](#parse_with) | Does the same as `parse` for a file with something else between the values. |
| [`to_text`](#to_text) | Writes rows as a CSV file with commas between the values. |
| [`to_text_with`](#to_text_with) | Does the same as `to_text` with something else between the values. |
| [`ParseError`](#parseerror) | What is wrong with a text that isn't CSV, and where. |
| [`Delimiter`](#delimiter) | What is between two values in a row. |
| [`Table`](#table) | A CSV file where the first row has the names of the columns. |

## Functions

### parse

```api
fn parse(text: &str) -> [[str]] fails ParseError
```

Reads the rows of a CSV file with commas between the values. If the first row has the names of the columns,
use `Table.parse`.

It follows RFC 4180. A value in double quotes can have commas, line ends and `""` in it, which stands for
one `"`. Spaces belong to the value. Each row has at least one value, so an empty line is a row with one
empty value. Rows can have different lengths.

These are refused: a `"` in a value without quotes around it, something between a closing `"` and the next
comma, a `"` that is never closed, and a `\r` without a `\n` after it. A line can end with `\n` as well. A
byte order mark at the start is left out, because some programs write one.

### parse_with

```api
fn parse_with(text: &str, delimiter: Delimiter) -> [[str]] fails ParseError
```

Does the same as `parse` for a file with something else between the values.

### to_text

```api
fn to_text(rows: &[[str]]) -> str
```

Writes rows as a CSV file with commas between the values. The same rows always give the same text, and
`parse` reads the same rows from it. A row without values is left out, because CSV can't have one.

Each line ends with `\r\n`, as in RFC 4180. A value gets quotes only if it needs them.

Programs such as Excel treat a value that starts with `=`, `+`, `-` or `@` as a formula, also if it is in
quotes. So check values from visitors before somebody opens the file with such a program.

### to_text_with

```api
fn to_text_with(rows: &[[str]], delimiter: Delimiter) -> str
```

Does the same as `to_text` with something else between the values.

## ParseError

```api
struct ParseError
```

What is wrong with a text that isn't CSV, and where. Lines and columns start at 1, and a column is one
character.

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

## Delimiter

```api
enum Delimiter
```

What is between two values in a row.

| Variant | Meaning |
| :--- | :--- |
| `Comma` | `,` |
| `Semicolon` | Many programs use this in countries where a comma is in numbers such as `1,5`. |
| `Tab` | A tab. |
| `Pipe` | `\|` |

## Table

```api
struct Table
```

A CSV file where the first row has the names of the columns. Every other row has a value for each of them.

```api
let table = try Table.parse("name,age\nAda,36\n")
for i in 0..table.rows().len() { print(table.get(i, "name") else "") }
```

### Table.new

```api
fn new(columns: [str]) -> Table fails str
```

Makes a table without rows. It fails if there is no column, or if two have the same name.

### Table.parse

```api
fn parse(text: &str) -> Table fails ParseError
```

Reads a file with commas between the values. See `parse` for what is refused. This also refuses two
columns with the same name, and a row with more or fewer values than there are columns.

Empty lines are left out. Only if there is a single column, such a line is a row with an empty value.

### Table.parse_with

```api
fn parse_with(text: &str, delimiter: Delimiter) -> Table fails ParseError
```

Does the same as `Table.parse` for a file with something else between the values.

### Table.columns

```api
fn columns(&self) -> &[str]
```

The names of the columns, from the first row.

### Table.rows

```api
fn rows(&self) -> &[[str]]
```

Returns the rows without the names of the columns. Use `column` to find the place of a value.

### Table.column

```api
fn column(&self, name: &str) -> usize?
```

Returns the place of the column with this name, which is the same in each row.

### Table.get

```api
fn get(&self, row: usize, column: &str) -> &str? from self
```

Returns a value, or `none` if there is no such row or column. The first row has the number 0.

### Table.add

```api
fn add(&mut self, row: [str]) fails str
```

Adds a row at the end. It needs a value for each column.

### Table.to_text

```api
fn to_text(&self) -> str
```

Writes a file with commas between the values. See the function `to_text`.

### Table.to_text_with

```api
fn to_text_with(&self, delimiter: Delimiter) -> str
```

Writes a file with something else between the values.
