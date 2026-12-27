# std/sqlite

A database in a file, or in memory. SQLite is part of the library, so there is nothing to install.

## Example

```kraken
import "std/sqlite"

fn main() fails str {
    let db = try sqlite.Db.open(":memory:")
    try db.exec("CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT, age INTEGER)")

    let mut insert = try db.prepare("INSERT INTO users (name, age) VALUES (?1, ?2)")
    for name in ["Ada", "Grace"] {
        insert.reset()
        try insert.bind_text(1, name)
        try insert.bind_int(2, 36)
        let _ = try insert.step()
    }

    let mut query = try db.prepare("SELECT id, name FROM users ORDER BY id")
    while try query.step() {
        print(try query.column_int(0), try query.column_text(1))
    }
}
//> 1 Ada
//> 2 Grace
```

- `:memory:` is a database that is gone at the end. For a file, give its path.
- [`step`](#stmtstep) goes to the next row, and is `false` after the last one.
- Places for values are `?1`, `?2` and so on, and start at 1. Columns of a result start at 0.
- **Never put a value into the SQL text itself.** With `bind_text`, a value from a visitor can't change what the SQL does.

## Several changes together

Between [`begin_write`](#dbbegin_write) and [`commit`](#dbcommit), either all changes happen or none. That is also much faster than single changes.

## Search in text

```kraken
import "std/sqlite"

fn main() {
    let db = sqlite.Db.open(":memory:") else err {
        print(err)
        return
    }
    db.exec("CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT, note TEXT); CREATE VIRTUAL TABLE docs USING fts5(title, body);") else _ {
        return
    }

    db.begin_write() else _ { return }
    let mut ins = db.prepare("INSERT INTO items (name, note) VALUES (?1, ?2)") else _ { return }
    ins.bind_text(1, "alpha") else _ { return }
    ins.bind_null(2) else _ { return }
    let _ = ins.step() else _ { return }

    ins.reset()
    ins.bind_text(1, "beta") else _ { return }
    ins.bind_text(2, "ready") else _ { return }
    let _ = ins.step() else _ { return }
    db.commit() else _ { return }

    let mut q = db.prepare("SELECT id, name, note FROM items ORDER BY id") else _ { return }
    while true {
        let has_row = q.step() else _ { return }
        if !has_row { break }
        let id = q.column_int(0) else 0
        let name = q.column_text(1) else str("")
        let note = q.column_is_null(2) ? str("NULL") : (q.column_text(2) else str(""))
        print(id, name, note)
    }

    db.exec("INSERT INTO docs (title, body) VALUES ('Kraken Guide', 'Fast C++ alternative with safe memory');") else _ {
        return
    }
    let term = sqlite.fts5_quote("c++ safe")
    let mut fq = db.prepare("SELECT title FROM docs WHERE docs MATCH ?1") else _ { return }
    fq.bind_text(1, &term) else _ { return }
    if fq.step() else false {
        print("fts:", term, "->", fq.column_text(0) else str(""))
    }
}
//> 1 alpha NULL
//> 2 beta ready
//> fts: "c++" "safe" -> Kraken Guide
```

[`fts5_quote`](#fts5_quote) makes words that somebody typed in safe for a search.

## Reference

Everything in `std/sqlite`:

| Name | What it is |
| :--- | :--- |
| [`fts5_quote`](#fts5_quote) | Quotes user-typed search words safely for an SQLite FTS5 `MATCH` parameter. |
| [`Db`](#db) | An open SQLite database connection. |
| [`Stmt`](#stmt) | A prepared SQLite statement. |

## Functions

### fts5_quote

```api
fn fts5_quote(query: &str) -> str
```

Quotes user-typed search words safely for an SQLite FTS5 `MATCH` parameter.
Returns an empty string if there are no searchable words.

## Db

```api
struct Db
```

An open SQLite database connection. Closed automatically when it goes out of scope.

### Db.open

```api
fn open(path: &str) -> Db fails str
```

Opens or creates a SQLite database at `path` (or `":memory:"`) with WAL mode and a 5s busy timeout.

### Db.open_readonly

```api
fn open_readonly(path: &str) -> Db fails str
```

Opens an existing SQLite database at `path` in read-only mode.

### Db.exec

```api
fn exec(&self, sql: &str) fails str
```

Executes one or more SQL statements without returning rows.

### Db.prepare

```api
fn prepare(&self, sql: &str) -> Stmt fails str
```

Prepares a single SQL statement for parameter binding and row iteration.

### Db.begin

```api
fn begin(&self) fails str
```

Begins a deferred transaction (`BEGIN`).

### Db.begin_write

```api
fn begin_write(&self) fails str
```

Begins an immediate write transaction (`BEGIN IMMEDIATE`).

### Db.commit

```api
fn commit(&self) fails str
```

Commits the current transaction.

### Db.rollback

```api
fn rollback(&self) fails str
```

Rolls back the current transaction (no-op if no transaction is active).

### Db.in_transaction

```api
fn in_transaction(&self) -> bool
```

Returns `true` if this connection is currently inside a transaction.

### Db.changes

```api
fn changes(&self) -> int
```

Returns the number of rows modified by the most recent INSERT, UPDATE, or DELETE.

### Db.last_id

```api
fn last_id(&self) -> int
```

Returns the rowid of the most recently inserted row, or `0`.

### Db.close

```api
auto fn close(self)
```

Closes the database handle (also runs automatically at end of scope).

## Stmt

```api
struct Stmt
```

A prepared SQLite statement. Finalized automatically when it goes out of scope.

### Stmt.bind_null

```api
fn bind_null(&mut self, index: int) fails str
```

Binds SQL NULL to 1-based parameter `index`.

### Stmt.bind_int

```api
fn bind_int(&mut self, index: int, value: int) fails str
```

Binds an integer to 1-based parameter `index`.

### Stmt.bind_float

```api
fn bind_float(&mut self, index: int, value: float) fails str
```

Binds a float to 1-based parameter `index` (NaN is rejected).

### Stmt.bind_text

```api
fn bind_text(&mut self, index: int, value: &str) fails str
```

Binds UTF-8 text to 1-based parameter `index`.

### Stmt.bind_bytes

```api
fn bind_bytes(&mut self, index: int, value: &[u8]) fails str
```

Binds raw bytes to 1-based parameter `index`.

### Stmt.clear_bindings

```api
fn clear_bindings(&mut self)
```

Resets all bound parameters back to NULL.

### Stmt.reset

```api
fn reset(&mut self)
```

Resets the statement to the beginning and clears all bound parameters.

### Stmt.step

```api
fn step(&mut self) -> bool fails str
```

Advances the statement by one step. Returns `true` when a row is ready, `false` when done.

### Stmt.column_count

```api
fn column_count(&self) -> int
```

Returns the number of columns in the result set.

### Stmt.column_is_null

```api
fn column_is_null(&self, col: int) -> bool
```

Returns `true` if 0-based column `col` in the current row is NULL.

### Stmt.column_int

```api
fn column_int(&self, col: int) -> int fails str
```

Reads 0-based column `col` as an integer. Fails if not at a row or wrong type.

### Stmt.column_float

```api
fn column_float(&self, col: int) -> float fails str
```

Reads 0-based column `col` as a float. Fails if not at a row or wrong type.

### Stmt.column_text

```api
fn column_text(&self, col: int) -> str fails str
```

Reads 0-based column `col` as UTF-8 text. Fails if not at a row or wrong type.

### Stmt.column_bytes

```api
fn column_bytes(&self, col: int) -> [u8] fails str
```

Reads 0-based column `col` as raw bytes. Fails if not at a row or wrong type.

### Stmt.close

```api
auto fn close(self)
```

Finalizes the statement (also runs automatically at end of scope).
