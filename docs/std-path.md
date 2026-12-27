# std/path

Joins paths and takes them apart. It only works on the text and never looks at the disk. For that, see [`std/fs`](std-fs.md).

## Example

```kraken
import "std/path"

fn main() {
    let safe = path.join_inside("site", "docs/../index.html") else str("refused")
    let escape = path.join_inside("site", "../etc/passwd") else str("refused")

    print(safe)
    print(escape)
    print(path.dirname(&safe), path.basename(&safe))
    print(path.stem("docs/a.tar.gz"), path.extension("docs/a.tar.gz") else "none")
}
//> site/index.html
//> refused
//> site index.html
//> a.tar gz
```

## Paths from visitors

A path such as `../../secret` can lead out of a folder. [`join_inside`](#join_inside) gives `none` for one that could. Use it for every part of a path that comes from somebody else.

## Reference

Everything in `std/path`:

| Name | What it is |
| :--- | :--- |
| [`is_absolute`](#is_absolute) | Whether the path starts with `/`. |
| [`join`](#join) | Puts `path` after `folder`, with one `/` between them. |
| [`join_inside`](#join_inside) | Puts `path` after `folder`, or returns `none` if that could be a place outside `folder`. |
| [`clean`](#clean) | Returns the shortest path to the same place: without `.`, without `//` or a `/` at the end, and without `..` where that is possible. |
| [`basename`](#basename) | Returns the last part of a path: `c.txt` for `a/b/c.txt`, and `b` for `a/b/`. |
| [`dirname`](#dirname) | Returns the path without its last part: `a/b` for `a/b/c.txt`, and `a` for `a/b/`. |
| [`extension`](#extension) | Returns what is after the last dot in the last part: `gz` for `a.tar.gz`. |
| [`stem`](#stem) | Returns the last part without its extension: `a.tar` for `docs/a.tar.gz`. |

## Functions

### is_absolute

```api
fn is_absolute(path: &str) -> bool
```

Whether the path starts with `/`.

### join

```api
fn join(folder: &str, path: &str) -> str
```

Puts `path` after `folder`, with one `/` between them. An empty `folder` is the current folder.

A `/` at the start of `path` makes no difference: joining `/srv` and `/etc` gives `/srv/etc`. But
`path` can still leave `folder` with `..`. Use `join_inside` for a path that you don't trust.

### join_inside

```api
fn join_inside(folder: &str, path: &str) -> str?
```

Puts `path` after `folder`, or returns `none` if that could be a place outside `folder`.

This is for a path from someone else, such as the address in a web request. It refuses a path that
starts with `/`, that leaves `folder` with `..`, even if it comes back, or that has a zero byte in
it, because the operating system stops reading there. The result has no `..` from `path`.

Two things are up to the caller. Text such as `%2e%2e` has to be decoded first. And a link inside
`folder` can still point to a place outside it.

### clean

```api
fn clean(path: &str) -> str
```

Returns the shortest path to the same place: without `.`, without `//` or a `/` at the end, and
without `..` where that is possible. An empty path becomes `.`.

This only looks at the text. If `a` is a link to another folder, `a/../b` and `b` can be different
files.

### basename

```api
fn basename(path: &str) -> &str
```

Returns the last part of a path: `c.txt` for `a/b/c.txt`, and `b` for `a/b/`. As in POSIX, it is `/`
for `/` and `.` for an empty path.

### dirname

```api
fn dirname(path: &str) -> &str
```

Returns the path without its last part: `a/b` for `a/b/c.txt`, and `a` for `a/b/`. As in POSIX, it
is `.` if there is no other part, and `/` for `/` and `/a`.

### extension

```api
fn extension(path: &str) -> &str?
```

Returns what is after the last dot in the last part: `gz` for `a.tar.gz`. It is `none` if there is no
dot, and dots at the start don't count, so `.profile` has no extension.

### stem

```api
fn stem(path: &str) -> &str
```

Returns the last part without its extension: `a.tar` for `docs/a.tar.gz`.
