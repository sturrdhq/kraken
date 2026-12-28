# std/fs

Files and folders.

## Read and write

```kraken
import "std/fs"
import "std/path"

fn main() {
    let dir = fs.make_temp_dir() else err {
        print(err)
        return
    }
    let sub = path.join(&dir, "nested")
    fs.mkdir_all(&sub) else _ { return }

    let note = path.join(&sub, "note.txt")
    fs.write_file(&note, "hello") else _ { return }
    fs.append_file(&note, " kraken") else _ { return }

    let renamed = path.join(&sub, "final.txt")
    fs.rename(&note, &renamed) else _ { return }

    let text = fs.read_file(&renamed) else ""
    let entries = fs.list_dir(&sub) else []
    print(fs.is_dir(&sub), fs.is_file(&renamed), text, entries)

    fs.remove(&renamed) else _ { return }
    fs.remove(&sub) else _ { return }
    fs.remove(&dir) else _ { return }
    print("cleaned:", !fs.exists(&dir))
}
//> true true hello kraken ["final.txt"]
//> cleaned: true
```

To join and check paths, use [`std/path`](std-path.md).

## Large files

`read_file` puts the whole file into memory. [`open`](#open) reads it piece by piece:

```kraken
import "std/fs"

fn count_bytes(path: &str) -> usize fails str {
    let mut file = try fs.open(path)
    let mut buffer: [u8] = []
    let mut total = 0usize
    while true {
        buffer.clear()
        let count = try file.read(&mut buffer, 65536)
        if count == 0 { return total }
        total += count
    }
}

fn main() fails str {
    let folder = try fs.make_temp_dir()
    let path = f"{folder}/a.txt"
    try fs.write_file(&path, "hello")
    print(try count_bytes(&path))
    try fs.remove_all(&folder)
}
//> 5
```

## Keep a file open

`append_file` opens the file again each time. [`open_append`](#open_append) opens it once, for example for a log. It can read what is there, and it adds to the end:

```kraken
import "std/fs"

fn main() fails str {
    let folder = try fs.make_temp_dir()
    let path = f"{folder}/news.log"
    let mut log = try fs.open_append(&path)
    for n in 1..4 { try log.write_str(&f"line {n}\n") }
    try log.truncate(14)     // keeps the first 14 bytes, which are two lines
    try log.write_str("the end\n")
    print(try fs.read_file(&path))
    try fs.remove_all(&folder)
}
//> line 1
//> line 2
//> the end
//>
```

- **Each write goes to the end** that the file has at that moment. So two programs can write to the same log, and neither overwrites the other.
- **Read first, then write.** After a write, [`read`](#fileread) goes on at the end of the file.
- **After `write_str`, the text is safe** if the program crashes. Only [`sync`](#filesync), the `fsync` of C and Python, also makes it safe if the computer loses its power. It takes milliseconds, so call it when something is complete, and not after each line. On a Mac, it does more than `fsync` in C, which can leave the data in the memory of the disk.
- **An error comes from the call that writes.** If the file is a pipe and its reader has gone, that is `Broken pipe`.

[`create`](#create) keeps a file open too, but it starts with an empty file and can only write.

### Many short lines

Each `write_str` is a call to the system, and nothing is collected in between. So put short lines into a text first:

```kraken check
import "std/fs"

fn save(path: &str) fails str {
    let mut file = try fs.create(path)
    let mut lines = str("")
    for n in 0..200000 {
        lines.push_str(&f"line {n}\n")
        if lines.len() > 65536 {
            try file.write_str(&lines)
            lines = str("")
        }
    }
    try file.write_str(&lines)
}
```

On a Mac, these 200,000 lines take about 4 ms, and about 770 ms with a call for each line. For what the program prints, [`os.output()`](std-os.md#print-a-lot) collects by itself.

## Errors

Every function that touches the disk can fail. The error says what went wrong, but not for which path. If somebody has to know that, put the path in front:

```kraken
import "std/fs"

fn load(path: &str) -> str fails str {
    return fs.read_file(path) else err { fail f"{path}: {err}" }
}

fn main() {
    let text = load("missing.txt") else err {
        print(err)
        return
    }
    print(text)
}
//> missing.txt: No such file or directory
```

`exists`, `is_file` and `is_dir` don't fail. They give `false` instead.

## Reference

Everything in `std/fs`:

| Name | What it is |
| :--- | :--- |
| [`read_file`](#read_file) | Reads an entire UTF-8 text file. |
| [`read_bytes`](#read_bytes) | Reads an entire file as raw bytes, with the same limits as `read_file`. |
| [`open`](#open) | Opens the file at `path` to read it in pieces. |
| [`create`](#create) | Creates the file at `path` for writing, and keeps it open. |
| [`open_append`](#open_append) | Opens the file at `path` for reading and for adding to its end, and creates it if it does not exist. |
| [`write_file`](#write_file) | Creates or replaces the file at `path` with `text`. |
| [`write_bytes`](#write_bytes) | Creates or replaces the file at `path` with raw `data` bytes. |
| [`append_file`](#append_file) | Appends `text` to the file at `path`, creating it if it does not exist. |
| [`append_bytes`](#append_bytes) | Appends raw `data` bytes to the file at `path`, creating it if it does not exist. |
| [`copy_file`](#copy_file) | Copies the regular file at `from` to `to`, replacing `to` if it exists. |
| [`exists`](#exists) | Returns `true` if `path` exists (following symbolic links). |
| [`is_file`](#is_file) | Returns `true` if `path` exists and is a regular file. |
| [`is_dir`](#is_dir) | Returns `true` if `path` exists and is a directory. |
| [`metadata`](#metadata) | Returns metadata for `path`, following symbolic links. |
| [`symlink_metadata`](#symlink_metadata) | Returns metadata for `path` without following a final symbolic link. |
| [`chmod`](#chmod) | Sets Unix permission bits on `path` (up to `0o7777`, such as `0o755`), following symbolic links. |
| [`list_dir`](#list_dir) | Returns the sorted entry names in the directory at `path` (excluding `.` and `..`). |
| [`mkdir`](#mkdir) | Creates a single new directory at `path`. |
| [`mkdir_all`](#mkdir_all) | Creates the directory at `path` and any missing parent directories. |
| [`make_temp_dir`](#make_temp_dir) | Creates a new temporary directory and returns its path. |
| [`real_path`](#real_path) | Returns the canonical absolute path of `path`, resolving symbolic links. |
| [`symlink`](#symlink) | Creates a symbolic link at `path` pointing to `target` (`target` does not need to exist). |
| [`read_link`](#read_link) | Returns the target path stored in the symbolic link at `path`. |
| [`remove`](#remove) | Deletes the file or empty directory at `path`. |
| [`remove_all`](#remove_all) | Deletes a file, symbolic link, or directory and all of its contents. |
| [`rename`](#rename) | Moves or renames `from` to `to`. |
| [`FileKind`](#filekind) | The kind of entry at a filesystem path. |
| [`FileInfo`](#fileinfo) | Metadata about a file, directory, or symbolic link. |
| [`File`](#file) | An open file, from `open` (for reading), `create` (for writing) or `open_append` (for both). |

## Functions

### read_file

```api
fn read_file(path: &str) -> str fails str
```

Reads an entire UTF-8 text file.
A file of more than 64 MiB can be at most half as large as the memory of the computer (or container).
To read a larger one, use `open`. A pipe or device can have up to 64 MiB.

### read_bytes

```api
fn read_bytes(path: &str) -> [u8] fails str
```

Reads an entire file as raw bytes, with the same limits as `read_file`.

### open

```api
fn open(path: &str) -> File fails str
```

Opens the file at `path` to read it in pieces. This works for files of any size:

```api
import "std/fs"

fn count_lines(path: &str) -> int fails str {
    let mut file = try fs.open(path)
    let mut part: [u8] = []
    let mut lines = 0
    while (try file.read(&mut part, 65536)) > 0 {
        for byte in part {
            if byte == 10 { lines += 1 }
        }
        part.clear()
    }
    return lines
}
```

### create

```api
fn create(path: &str) -> File fails str
```

Creates the file at `path` for writing, and keeps it open. If it exists, everything in it is removed.
To write everything at once, use `write_file`.

### open_append

```api
fn open_append(path: &str) -> File fails str
```

Opens the file at `path` for reading and for adding to its end, and creates it if it does not exist.
Nothing in it is removed. If the program may write to the file but not read it, only `read` fails.

```api
import "std/fs"

/// A log in which a line only counts with its line break. If the computer stopped while the last one was written, its
/// first part is cut off here.
fn open_log(path: &str) -> fs.File fails str {
    let mut file = try fs.open_append(path)
    let mut part: [u8] = []
    let mut size = 0usize
    let mut whole = 0usize
    while (try file.read(&mut part, 65536)) > 0 {
        for byte in part {
            size += 1
            if byte == 10 { whole = size }
        }
        part.clear()
    }
    if whole < size { try file.truncate(whole) }
    return file
}

fn main() fails str {
    let mut log = try open_log("news.log")
    try log.write_str("started\n")
    try log.sync()
}
```

### write_file

```api
fn write_file(path: &str, text: &str) fails str
```

Creates or replaces the file at `path` with `text`.

### write_bytes

```api
fn write_bytes(path: &str, data: &[u8]) fails str
```

Creates or replaces the file at `path` with raw `data` bytes.

### append_file

```api
fn append_file(path: &str, text: &str) fails str
```

Appends `text` to the file at `path`, creating it if it does not exist.

### append_bytes

```api
fn append_bytes(path: &str, data: &[u8]) fails str
```

Appends raw `data` bytes to the file at `path`, creating it if it does not exist.

### copy_file

```api
fn copy_file(from: &str, to: &str) fails str
```

Copies the regular file at `from` to `to`, replacing `to` if it exists.
Preserves permissions when creating a new file and fails if both paths refer to the same file
(including through symbolic links). If copying fails partway through, partial data may remain in `to`.

### exists

```api
fn exists(path: &str) -> bool
```

Returns `true` if `path` exists (following symbolic links).

### is_file

```api
fn is_file(path: &str) -> bool
```

Returns `true` if `path` exists and is a regular file.

### is_dir

```api
fn is_dir(path: &str) -> bool
```

Returns `true` if `path` exists and is a directory.

### metadata

```api
fn metadata(path: &str) -> FileInfo fails str
```

Returns metadata for `path`, following symbolic links.

### symlink_metadata

```api
fn symlink_metadata(path: &str) -> FileInfo fails str
```

Returns metadata for `path` without following a final symbolic link.

### chmod

```api
fn chmod(path: &str, mode: u32) fails str
```

Sets Unix permission bits on `path` (up to `0o7777`, such as `0o755`), following symbolic links.

### list_dir

```api
fn list_dir(path: &str) -> [str] fails str
```

Returns the sorted entry names in the directory at `path` (excluding `.` and `..`).

### mkdir

```api
fn mkdir(path: &str) fails str
```

Creates a single new directory at `path`. Fails if it already exists or its parent is missing.

### mkdir_all

```api
fn mkdir_all(path: &str) fails str
```

Creates the directory at `path` and any missing parent directories.

### make_temp_dir

```api
fn make_temp_dir() -> str fails str
```

Creates a new temporary directory and returns its path.

### real_path

```api
fn real_path(path: &str) -> str fails str
```

Returns the canonical absolute path of `path`, resolving symbolic links.

### symlink

```api
fn symlink(target: &str, path: &str) fails str
```

Creates a symbolic link at `path` pointing to `target` (`target` does not need to exist).
Relative `target` paths are resolved relative to the link's parent directory.

### read_link

```api
fn read_link(path: &str) -> str fails str
```

Returns the target path stored in the symbolic link at `path`.

### remove

```api
fn remove(path: &str) fails str
```

Deletes the file or empty directory at `path`.

### remove_all

```api
fn remove_all(path: &str) fails str
```

Deletes a file, symbolic link, or directory and all of its contents.
Symbolic links are removed without deleting what they point to.
Fails if `path` does not exist, or if `path` is `"/"` or ends in `"."` or `".."`.
If deletion fails partway through, part of the directory may already be gone.

### rename

```api
fn rename(from: &str, to: &str) fails str
```

Moves or renames `from` to `to`.

## FileKind

```api
enum FileKind
```

The kind of entry at a filesystem path.

| Variant | Meaning |
| :--- | :--- |
| `File` | A regular file. |
| `Dir` | A directory. |
| `Symlink` | A symbolic link (only returned when symbolic links are not followed). |
| `Other` | Another filesystem entry such as a socket, pipe, or device. |

## FileInfo

```api
struct FileInfo
```

Metadata about a file, directory, or symbolic link.

| Field | Meaning |
| :--- | :--- |
| `kind: FileKind` | The kind of filesystem entry. |
| `size: int` | Size in bytes. |
| `modified_ms: int` | Last modification time as milliseconds since the Unix epoch (1970-01-01T00:00:00Z). |
| `mode: u32` | Unix permission bits (for example `0o644` or `0o755`). |
| `is_symlink: bool` | True if the path itself is a symbolic link, even when links were followed. |

## File

```api
struct File
```

An open file, from `open` (for reading), `create` (for writing) or `open_append` (for both).
Closed automatically when it goes out of scope.

### File.read

```api
fn read(&mut self, buf: &mut [u8], max: usize) -> usize fails str
```

Adds the next bytes of the file to the end of `buf`, at most `max`, and returns how many.
That can be fewer than `max`, also before the end of the file. It returns `0` only at the end.
A piece of a text can end in the middle of a character. Fails if `max` is `0`.

Reading starts at the beginning of the file. After a write, it goes on at the end, because both share one place.

### File.write_all

```api
fn write_all(&mut self, data: &[u8]) fails str
```

Writes all bytes of `data` to the end of the file. This is always the end that the file has at this moment, also
after `truncate`, or if another program writes to it too.
Each call goes to the system, so for many small pieces it is faster to join some of them first.
After an error, such as a full disk, part of `data` may be in the file. `truncate` can cut that off.

### File.write_str

```api
fn write_str(&mut self, text: &str) fails str
```

Writes all bytes of `text` to the end of the file. The same as `write_all` otherwise.

### File.truncate

```api
fn truncate(&mut self, size: usize) fails str
```

Cuts off the end, so that the file has `size` bytes. If it has fewer, zeros are added.

### File.sync

```api
fn sync(&mut self) fails str
```

Waits until everything that was written to the file is on the disk. Without this, the system does it a little later:
the data survives if the program ends or crashes, but not if the computer loses its power.
It takes milliseconds, so call it when something is complete and not after each line.

### File.close

```api
auto fn close(self)
```

Closes the file (also runs automatically at end of scope).
An error that the system only reports now is lost. `sync` reports it.
