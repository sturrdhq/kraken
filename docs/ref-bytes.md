# Bytes

`[u8]` is a [list](ref-lists.md) of bytes, for example from a file or the network. It has everything that other lists have, and these ways into text and numbers.

## Text

[`text.bytes()`](ref-text.md#bytes) looks at the bytes of a text, and [`data.text()`](#text-1) looks at bytes as text:

```kraken body
let data = "Hi!".bytes()
print(data)
print(data.text() else "not a text")
//> [72, 105, 33]
//> Hi!
```

For `48692121` or `SGkh`, there is [`std/encoding`](std-encoding.md).

### text

```api
fn text(&self) -> &str?
```

The same bytes as text, without copying them, or `none` if they aren't valid UTF-8. While the text is used, the bytes can't change:

```kraken
fn first_word(data: &[u8]) -> &str {
    let text = data.text() else { return "" }
    return text.split(" ")[0]
}

fn main() {
    let data = "GET /cats".bytes().copy()
    print(first_word(&data))
    print(data[..3].text(), [0xFFu8, 1].text())
}
//> GET
//> "GET" none
```

For a `str` of its own, use [`str.from_utf8`](ref-text.md#strfrom_utf8).

## Text in quotes

Where a `&[u8]` is needed, text in quotes is its bytes:

```kraken body
let line = "GET /cats HTTP/1.1".bytes()
print(line.starts_with("GET "), line[..3] == "GET")

let mut reply: [u8] = []
reply.extend("HTTP/1.1 200 OK\r\n")
print(reply.len())
//> true true
//> 17
```

For text in a variable, write `name.bytes()`. Bytes that aren't text are a list: `data.starts_with(&[0xFF, 0xD8])`. For one byte, a [letter](ref-bool-and-char.md#a-letter-as-a-byte) is enough: `reply.push('\n')`.

## Search and split

These work as for [text](ref-text.md), but give bytes. Nothing is copied:

```kraken body
let line = "host: example.com\r\n".bytes()
print(line.index_of(':'), line.index_of("\r\n"), line.contains("example"))
for part in line.trim().split(": ") { print(part.text() else "?") }
//> 4 17 true
//> host
//> example.com
```

### contains

```api
fn contains(&self, byte: u8) -> bool
fn contains(&self, bytes: &[u8]) -> bool
```

Whether this byte is there, or these bytes one after the other.

### index_of

```api
fn index_of(&self, byte: u8) -> usize?
fn index_of(&self, bytes: &[u8]) -> usize?
```

The first position of this byte, or where these bytes first start, or `none`.

### starts_with

```api
fn starts_with(&self, bytes: &[u8]) -> bool
```

Whether they begin with these bytes.

### ends_with

```api
fn ends_with(&self, bytes: &[u8]) -> bool
```

Whether they end with these bytes.

### split

```api
fn split(&self, separator: &[u8]) -> [&[u8]]
```

The parts between the separators.

### lines

```api
fn lines(&self) -> [&[u8]]
```

The lines, without `\n` or `\r\n`.

### trim

```api
fn trim(&self) -> &[u8]
```

The bytes without the spaces, tabs and line ends at both ends. For text, `trim` also takes away the white space of other languages.

## Numbers

Many files and protocols keep a number in 2, 4 or 8 bytes. These methods read and write one. That is shorter than putting the bytes together with `<<`, and much faster:

```kraken body
let mut data = [0u8; 8]
data.write_u16_be(0, 443)
data.write_u32_le(4, 1)
print(data)
print(data.read_u16_be(0), data.read_u32_le(4))
//> [1, 187, 0, 0, 1, 0, 0, 0]
//> 443 1
```

The name says what is there:

- **`u16`, `u32` or `u64`** is the type of the number, so 2, 4 or 8 bytes.
- **`be`** has the largest part first. The network and many files do it like this. It is also called big-endian.
- **`le`** has the smallest part first, as most computers do in their memory. It is also called little-endian.

If you take the wrong one of the two, the number is another one: 443 becomes 47873.

### read_u32_le

```api
fn read_u16_le(&self, at: int) -> u16
fn read_u16_be(&self, at: int) -> u16
fn read_u32_le(&self, at: int) -> u32
fn read_u32_be(&self, at: int) -> u32
fn read_u64_le(&self, at: int) -> u64
fn read_u64_be(&self, at: int) -> u64
```

Reads the number that starts at this position. If its bytes go past the end, that is a [panic](ref-panics.md).

For a number that can be negative, [convert](ref-conversions.md) it: `data.read_u32_le(0) as i32`.

### write_u32_le

```api
fn write_u16_le(&mut self, at: int, n: u16)
fn write_u16_be(&mut self, at: int, n: u16)
fn write_u32_le(&mut self, at: int, n: u32)
fn write_u32_be(&mut self, at: int, n: u32)
fn write_u64_le(&mut self, at: int, n: u64)
fn write_u64_be(&mut self, at: int, n: u64)
```

Writes the number over the bytes that are there. The list doesn't grow, so if there isn't enough room, that is a [panic](ref-panics.md).

All of them also work on a `[u8; N]`, and reading works on a [part of a list](ref-list-parts.md):

```kraken
struct Head { kind: u16, length: u32 }

fn read_head(data: &[u8]) -> Head? {
    if data.len() < 6 { return none }
    return Head(kind: data.read_u16_be(0), length: data.read_u32_be(2))
}

fn main() {
    let message: [u8] = [0, 7, 0, 0, 1, 0, 42, 42]
    print(read_head(&message))
    print(read_head(message[..3]))
}
//> Head(kind: 7, length: 256)
//> none
```

If the bytes come from somewhere else, check the length first, as here. Otherwise a message that is too short ends the program.

## See also

- [Lists](ref-lists.md) for `push`, `extend`, [`remove_range`](ref-lists.md#remove_range), and `find` and `filter` with a closure
- [`std/fs`](std-fs.md) to read and write files
- [`std/net`](std-net.md) for connections
