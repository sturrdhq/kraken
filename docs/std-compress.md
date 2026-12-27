# std/compress

Makes data smaller and back again: gzip, zlib and raw deflate.

## Example

```kraken
import "std/compress"

fn main() fails str {
    let mut text = str("")
    for _ in 0..100 { text.push_str("kraken ") }

    let small = compress.gzip(text.bytes())
    let back = try compress.gunzip(&small, 1000000)

    print(text.len(), small.len() < 100, back == text.bytes().copy())
}
//> 700 true true
```

## Which one?

| Format | Used for |
| :--- | :--- |
| gzip | Files that end in `.gz`, and web servers |
| zlib | PNG and many other formats. HTTP calls it `deflate` |
| deflate | Inside ZIP files |

## Data from others

A few kilobytes can grow to a thousand times as much. That is why every function that unpacks needs a limit in bytes.

Don't compress a secret together with something that a visitor can choose. From the size of the result, the secret can be guessed.

## Reference

Everything in `std/compress`:

| Name | What it is |
| :--- | :--- |
| [`DEFAULT_LEVEL`](#default_level) | Default compression level (6), balancing speed and compressed size (about 7 ms per MB). |
| [`MIN_LEVEL`](#min_level) | Fastest compression level (1). |
| [`MAX_LEVEL`](#max_level) | Smallest output compression level (12). |
| [`gzip`](#gzip) | Compresses `data` into gzip format (RFC 1952) at the default level (`DEFAULT_LEVEL`, 6). |
| [`gzip_level`](#gzip_level) | Compresses `data` into gzip format (RFC 1952) at `level` (from `1` fastest to `12` smallest). |
| [`gunzip`](#gunzip) | Decompresses gzip data (RFC 1952), returning at most `max_bytes` bytes. |
| [`zlib`](#zlib) | Compresses `data` into zlib format (RFC 1950, what HTTP calls `"deflate"`) at the default level (`DEFAULT_LEVEL`, 6). |
| [`zlib_level`](#zlib_level) | Compresses `data` into zlib format (RFC 1950, what HTTP calls `"deflate"`) at `level` (from `1` fastest to `12` smallest). |
| [`unzlib`](#unzlib) | Decompresses zlib data (RFC 1950, what HTTP calls `"deflate"`), returning at most `max_bytes` bytes. |
| [`deflate`](#deflate) | Compresses `data` into raw deflate format (RFC 1951, no header or checksum, as inside ZIP files) at the default level (`DEFAULT_LEVEL`, 6). |
| [`deflate_level`](#deflate_level) | Compresses `data` into raw deflate format (RFC 1951, no header or checksum, as inside ZIP files) at `level` (from `1` fastest to `12` smallest). |
| [`inflate`](#inflate) | Decompresses raw deflate data (RFC 1951, no header or checksum), returning at most `max_bytes` bytes. |

## Constants

### DEFAULT_LEVEL

```api
const DEFAULT_LEVEL: int = 6
```

Default compression level (6), balancing speed and compressed size (about 7 ms per MB).

### MIN_LEVEL

```api
const MIN_LEVEL: int = 1
```

Fastest compression level (1).

### MAX_LEVEL

```api
const MAX_LEVEL: int = 12
```

Smallest output compression level (12).

## Functions

### gzip

```api
fn gzip(data: &[u8]) -> [u8]
```

Compresses `data` into gzip format (RFC 1952) at the default level (`DEFAULT_LEVEL`, 6).

### gzip_level

```api
fn gzip_level(data: &[u8], level: int) -> [u8] fails str
```

Compresses `data` into gzip format (RFC 1952) at `level` (from `1` fastest to `12` smallest).
Fails if `level` is outside `1` to `12`.

### gunzip

```api
fn gunzip(data: &[u8], max_bytes: usize) -> [u8] fails str
```

Decompresses gzip data (RFC 1952), returning at most `max_bytes` bytes.
Concatenated multi-member gzip streams are all unpacked and count together toward `max_bytes`.
Fails if the input is damaged, truncated, has trailing non-gzip bytes, or expands beyond `max_bytes`.

### zlib

```api
fn zlib(data: &[u8]) -> [u8]
```

Compresses `data` into zlib format (RFC 1950, what HTTP calls `"deflate"`) at the default level (`DEFAULT_LEVEL`, 6).

### zlib_level

```api
fn zlib_level(data: &[u8], level: int) -> [u8] fails str
```

Compresses `data` into zlib format (RFC 1950, what HTTP calls `"deflate"`) at `level` (from `1` fastest to `12` smallest).
Fails if `level` is outside `1` to `12`.

### unzlib

```api
fn unzlib(data: &[u8], max_bytes: usize) -> [u8] fails str
```

Decompresses zlib data (RFC 1950, what HTTP calls `"deflate"`), returning at most `max_bytes` bytes.
Rejects trailing bytes after the zlib stream.
Fails if the input is damaged, truncated, has a bad checksum, or expands beyond `max_bytes`.

### deflate

```api
fn deflate(data: &[u8]) -> [u8]
```

Compresses `data` into raw deflate format (RFC 1951, no header or checksum, as inside ZIP files)
at the default level (`DEFAULT_LEVEL`, 6).

### deflate_level

```api
fn deflate_level(data: &[u8], level: int) -> [u8] fails str
```

Compresses `data` into raw deflate format (RFC 1951, no header or checksum, as inside ZIP files)
at `level` (from `1` fastest to `12` smallest).
Fails if `level` is outside `1` to `12`.

### inflate

```api
fn inflate(data: &[u8], max_bytes: usize) -> [u8] fails str
```

Decompresses raw deflate data (RFC 1951, no header or checksum), returning at most `max_bytes` bytes.
Rejects trailing bytes after the deflate stream.
Fails if the input is damaged, truncated, or expands beyond `max_bytes`.
