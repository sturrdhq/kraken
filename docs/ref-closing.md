# Automatic Closing

A struct with an `auto fn close(self)` closes by itself when its value goes away. Files, connections and locks use this, so nobody can forget to give them back.

## Syntax

```kraken
struct Timer {
    name: str

    auto fn close(self) { print("stopped", self.name) }
}

fn main() {
    let a = Timer(name: str("a"))
    let b = Timer(name: str("b"))
    b.close()
    print("working", a.name)
}
//> stopped b
//> working a
//> stopped a
```

## When it closes

Exactly once, at the first of these:

- at the end of the block of its variable, also through `return`, `fail`, `try`, `break` and `continue`
- when its variable gets a new value
- when the list, map, optional or struct that holds it goes away
- when you call `close` yourself
- at the end of the statement, if no variable holds it. In the condition of an `if` or a `while`, that is before the block runs

A value that moved somewhere else closes there. `let _guard = lock()` keeps the value until the end of the block, and so does `let _ = lock()`.

## In which order

- The last variable closes first.
- A value closes before its own fields.
- Fields close in the order they are written, and items of a list from first to last.

## Errors while closing

`auto fn close(self) fails str` is possible. If you call `close`, you get the error and have to handle it. If the value closes by itself, the error is dropped. So call it where the error matters.

## Limits

- It can't be [copied](ref-ownership.md#copy), and neither can anything that holds it, because it would close twice.
- A field can't be moved out of it. Use [`replace`](ref-built-in-functions.md#replace) or an optional with [`take`](ref-optionals.md#take).
- Only a struct can have one, and only for `fn close(self)`.
- A type that closes itself can't contain itself.
- `pub auto fn close` lets other modules call it. It runs by itself either way.
- If a [panic](ref-panics.md) ends the whole program, nothing closes.

```kraken error
struct File {
    id: int

    auto fn close(self) { print("close", self.id) }
}

fn main() {
    let a = File(id: 1)
    let b = a.copy()
    print(b.id)
}
```

```text
error: cannot copy `File`
```

## Closing is a use

`close` can read everything that the value points at. So a value with pointers keeps them borrowed until it closes, even if the code doesn't mention it again.

`close` can also store a pointer, such as `self.lines.push(self.text)`. A function in which such a value closes then needs a [`from`](ref-from.md#store-a-pointer), as if it stored the pointer itself. The error shows what to write.

## In the library

These close by themselves: [`fs.File`](std-fs.md#file), [`TcpStream`](std-net.md#tcpstream) and the other sockets, [`TlsStream`](std-tls.md#tlsstream), [`sqlite.Db`](std-sqlite.md#db) and [`Stmt`](std-sqlite.md#stmt), and the handles in [`std/sync`](std-sync.md).
