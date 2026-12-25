# Testing

Kraken has a built-in test runner right inside the `kraken` CLI. Write top-level `test "name" { ... }` blocks next to your code (or in dedicated test files), assert with `assert(...)`, and run them with `kraken test`.

---

## 1. Writing `test` blocks

A `test` block lives at the top level of any `.kr` file — either alongside `fn main()` or in a test-only file with no `main`:

```kraken
fn clamp(n: int, lo: int, hi: int) -> int {
    if n < lo { return lo }
    if n > hi { return hi }
    return n
}

test "clamp keeps values inside bounds" {
    assert(clamp(5, 0, 10) == 5)
    assert(clamp(-3, 0, 10) == 0)
    assert(clamp(42, 0, 10) == 10)
}

test "clamp handles negative ranges" {
    assert(clamp(-5, -10, -2) == -5)
    assert(clamp(0, -10, -2) == -2, "expected upper bound -2")
}
```

How `test` blocks work:

- **`test` is contextual:** Kraken stays at 23 reserved keywords, so functions and variables can still be named `test`.
- **Zero bloat in builds:** `kraken run` and `kraken build` strip `test` blocks out completely. `kraken test` compiles and runs only `test` blocks and skips `fn main()`.
- **Isolated subprocesses:** each test runs in its own child process. If one `assert` fails or panics, `kraken test` prints the failure output and still runs every remaining test.
- **Unique names per file:** `kraken check` rejects duplicate test names in the same file.
- **Editor and linter integration:** `kraken fmt` formats `test` blocks, `kraken lint` counts calls inside `test` blocks as uses, and `kraken lsp` lists tests in the document outline with hover and go-to-definition.

---

## 2. Assertions (`assert` and comparison helpers)

Kraken ships one built-in assertion function in two forms:

- `assert(cond: bool)` — panics with a failure message if `cond` is `false`.
- `assert(cond: bool, msg: &str)` — panics with `msg` if `cond` is `false`. `msg` accepts `&str`, `str`, or `f"..."`, and **short-circuits**: it is only evaluated when `cond` is `false`.

Kraken does not have separate built-in `assert_eq` or `assert_ne` functions — write `assert(got == want)` or `assert(got != bad)` directly (with an `f"..."` message when you want context), or define tiny generic helpers of your own:

```kraken
fn assert_eq[T](got: T, want: T, label: &str) {
    assert(got == want, label)
}

fn assert_ne[T](got: T, unexpected: T, label: &str) {
    assert(got != unexpected, label)
}

fn square(n: int) -> int {
    return n * n
}

test "assert and custom helpers" {
    let got = square(7)
    assert(got == 49, f"expected 49, got {got}")
    assert_eq(got, 49, "square(7) mismatch")
    assert_ne(got, 50, "square(7) should not be 50")
}

fn main() {
    let got = square(7)
    assert(got == 49, f"expected 49, got {got}")
    assert_eq(got, 49, "square(7) mismatch")
    assert_ne(got, 50, "square(7) should not be 50")
    print("assertions passed:", got)
}
//> assertions passed: 49
```

`assert` is also shadowable: if a module declares its own `fn assert(...)` or local variable named `assert`, your name takes precedence inside that scope.

---

## 3. Running tests (`kraken test`, `--filter`, `--debug` vs `--release`)

```sh
kraken test                          # discover and run all tests under .
kraken test server/                  # run every test file inside server/
kraken test math.kr                  # run tests in a single file
kraken test --filter parse           # run only tests whose name contains "parse"
kraken test -f "sqlite" server/      # short form `-f` (or `--filter=sqlite`)
kraken test --release                # run tests with -O3 and release wrapping math
```

Two details to keep in mind:

- **Discovery:** with no path arguments, `kraken test` walks `.` for `.kr` files containing `test` blocks, skipping hidden folders (`.git`, etc.), `target/`, and `tests/programs/` fixture directories.
- **`--debug` is the default (overflow checks ON):** unlike `kraken run` and `kraken build` (which default to `--release`), `kraken test` defaults to `--debug` so integer `+`, `-`, `*`, and unary `-` overflow panics stay active. That catches accidental wraps early — if an algorithm intentionally wraps (like a hash function or checksum), use `.wrapping_add` / `.wrapping_sub` / `.wrapping_mul` so it passes in both `--debug` and `--release`. Pass `--release` to benchmark or test with `-O3` optimizations and wrapping overflow semantics.

---

## 4. Testing failing functions (`fails` / `else`) and optionals (`T?`)

Because an `else err { ... }` block exits the current function, testing both the success path and the error path stays clean when you either:

- Assert on the happy path with `else err { assert(false, &err); return }`, and
- Wrap expected-failure checks in a tiny helper returning `E?` so one test can check several bad inputs in a row.

```kraken
fn parse_port(raw: &str) -> int fails str {
    let n = raw.parse_int() else { fail str("not an integer") }
    if n < 1 || n > 65535 { fail str("port out of range") }
    return n
}

fn port_error(raw: &str) -> str? {
    let _ = parse_port(raw) else err { return err }
    return none
}

test "parse_port accepts valid ports and rejects bad ones" {
    let p = parse_port("8080") else err {
        assert(false, &err)
        return
    }
    assert(p == 8080)

    let err1 = port_error("abc") else {
        assert(false, "expected parse error for abc")
        return
    }
    assert(err1 == "not an integer")

    let err2 = port_error("70000") else {
        assert(false, "expected range error for 70000")
        return
    }
    assert(err2.contains("out of range"))

    assert(port_error("443").is_none())
}

fn main() {
    let p = parse_port("8080") else err {
        assert(false, &err)
        return
    }
    let err1 = port_error("abc") else str("")
    let err2 = port_error("70000") else str("")
    assert(p == 8080 && err1 == "not an integer" && err2.contains("out of range"))
    print(p, "|", err1, "|", err2)
}
//> 8080 | not an integer | port out of range
```

---

## 5. Testing HTTP and SQLite apps in memory

Kraken's own website server (`server/app.kr`, `server/db.kr`, `server/config.kr`, `server/digest.kr`, and `server/runner.kr`) tests its HTTP routing, `ETag`/`304` caching, path-traversal guards, SQLite FTS5 search, and expiring shares **completely in memory** — no TCP ports bound, no temporary database files left on disk:

- **In-memory SQLite (`std/sqlite`):** call `sqlite.Db.open(":memory:")` inside each test for a fresh, isolated database with full SQL and FTS5 support. `auto fn close(self)` tears it down automatically when the test finishes.
- **In-memory HTTP (`std/http`):** feed raw HTTP/1.1 bytes directly into `RequestReader.new(Limits.standard())`, dispatch through `Router[H]`, serialize with `res.to_bytes(&req)`, and assert on the response status line, headers, and body.

Here is that exact pattern combining an in-memory `sqlite.Db.open(":memory:")` store with an in-memory `std/http` router:

```kraken
import { Limits, Method, Request, RequestReader, Response, Router, Status, to_bytes, to_text } from "std/http"
import "std/sqlite"

enum Route {
    ListItems
}

fn init_db() -> sqlite.Db fails str {
    let db = try sqlite.Db.open(":memory:")
    try db.exec("CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL);")
    try db.exec("INSERT INTO items (name) VALUES ('alpha'), ('beta');")
    return db
}

fn handle(router: &Router[Route], db: &sqlite.Db, req: &Request) -> Response {
    when router.find(req) {
        Route(route, _) {
            return when route {
                ListItems {
                    let mut stmt = db.prepare("SELECT name FROM items ORDER BY id") else _ {
                        return Response.error(Status.InternalServerError)
                    }
                    let mut names: [str] = []
                    while true {
                        let has_row = stmt.step() else false
                        if !has_row { break }
                        let name = stmt.column_text(0) else str("")
                        names.push(name)
                    }
                    Response.text(Status.Ok, &names.join(","))
                }
            }
        }
        WrongMethod(allowed) { return Response.wrong_method(&allowed) }
        NotFound { return Response.error(Status.NotFound) }
    }
}

fn run_request(router: &Router[Route], db: &sqlite.Db, raw: &str) -> str {
    let mut reader = RequestReader.new(Limits.standard())
    reader.input = to_bytes(raw)
    let req = (reader.read() else _ { return str("") }) else { return str("") }
    let res = handle(router, db, &req)
    return to_text(&res.to_bytes(&req)) else str("")
}

test "in-memory HTTP and SQLite handler serves items and rejects unknown routes" {
    let db = init_db() else err {
        assert(false, &err)
        return
    }
    let mut router = Router[Route].new()
    router.add(Method.Get, "/items", Route.ListItems) else err {
        assert(false, &err)
        return
    }

    let ok_wire = run_request(&router, &db, "GET /items HTTP/1.1\r\nHost: localhost\r\n\r\n")
    assert(ok_wire.starts_with("HTTP/1.1 200 OK\r\n"))
    assert(ok_wire.ends_with("\r\n\r\nalpha,beta"))

    let bad_method = run_request(&router, &db, "POST /items HTTP/1.1\r\nHost: localhost\r\n\r\n")
    assert(bad_method.starts_with("HTTP/1.1 405 Method Not Allowed\r\n"))

    let missing = run_request(&router, &db, "GET /nope HTTP/1.1\r\nHost: localhost\r\n\r\n")
    assert(missing.starts_with("HTTP/1.1 404 Not Found\r\n"))
}

fn main() {
    let db = init_db() else err {
        assert(false, &err)
        return
    }
    let mut router = Router[Route].new()
    router.add(Method.Get, "/items", Route.ListItems) else _ { return }

    let ok_wire = run_request(&router, &db, "GET /items HTTP/1.1\r\nHost: localhost\r\n\r\n")
    let lines = ok_wire.lines()
    print(lines[0], "|", lines[lines.len() - 1])
}
//> HTTP/1.1 200 OK | alpha,beta
```

For real-world server test suites in the repository, run `kraken test server/` and inspect `server/app.kr` and `server/db.kr`.
