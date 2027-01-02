# Testing

Tests stand next to the code that they check, and `kraken test` runs them.

## Write a test

```kraken
fn clamp(n: int, low: int, high: int) -> int {
    if n < low { return low }
    if n > high { return high }
    return n
}

test "keeps a value between the limits" {
    assert(clamp(5, 0, 10) == 5)
    assert(clamp(-3, 0, 10) == 0)
    let got = clamp(42, 0, 10)
    assert(got == 10, f"expected 10, got {got}")
}
```

- A test has a name and a block. Every name in a file must be different.
- [`assert`](ref-built-in-functions.md#assert) fails the test if something isn't true, and shows the condition. With a second argument, it says that instead.
- `kraken run` and `kraken build` leave the tests out.

## Run them

```sh
kraken test                    # all tests in this folder and below
kraken test math.kr            # only one file
kraken test --filter clamp     # only names with "clamp" in them
kraken test --release          # with the speed and the numbers of a release build
```

Every test runs as a program of its own. If one has a panic, the others still run.

In a library, `kraken test` also checks the [examples in the comments](libraries.md#examples-in-comments). `--filter red` finds `example of red` too.

Without `--release`, a number that gets too large is a panic, so tests find such mistakes. See [Overflow](ref-integers.md#overflow).

## Test for an error

A test can't use `try`. Handle the error with `else`. To check that something fails, a small function that turns the error into a value helps:

```kraken
fn parse_port(text: &str) -> int fails str {
    let n = text.parse_int() else { fail "not a number" }
    if n < 1 || n > 65535 { fail "out of range" }
    return n
}

fn port_error(text: &str) -> str {
    let _ = parse_port(text) else err { return err }
    return ""
}

test "reads a port" {
    let port = parse_port("8080") else err { assert(false, &err); return }
    assert(port == 8080)
}

test "refuses everything else" {
    assert(port_error("abc") == "not a number")
    assert(port_error("70000") == "out of range")
    assert(port_error("443") == "")
}
```

## Test a web server

[`Server.handle`](std-http.md#serverhandle) answers a request without a network. With the database `:memory:`, the test leaves no file behind either.

```kraken
import { Method, Request, Response, ServerWith, Status } from "std/http"
import "std/sqlite"

struct App { db: sqlite.Db }

fn count_users(app: &App) -> int fails str {
    let mut query = try app.db.prepare("SELECT count(*) FROM users")
    let _ = try query.step()
    return try query.column_int(0)
}

fn users(app: &App, _request: &Request) -> Response {
    let count = count_users(app) else _ { return Response.error(Status.InternalServerError) }
    return Response.text(Status.Ok, &f"{count} users")
}

fn make_server() -> ServerWith[App] fails str {
    let db = try sqlite.Db.open(":memory:")
    try db.exec("CREATE TABLE users (name TEXT); INSERT INTO users VALUES ('Ada')")
    let mut server = ServerWith.new(App(db: db))
    try server.get("/users", users)
    return server
}

fn ask(path: &str) -> str fails str {
    let server = try make_server()
    let mut request = try Request.new(Method.Get, path)
    let response = server.handle(&mut request)
    let body = str.from_utf8(response.body.bytes()) else ""
    return f"{response.status.code()} {body}"
}

test "counts the users" {
    let answer = ask("/users") else err { assert(false, &err); return }
    assert(answer == "200 1 users", &answer)
}

fn main() fails str {
    print(try ask("/users"))
}
//> 200 1 users
```

All details: [Tests](ref-tests.md), [`kraken test`](tool-cli.md#kraken-test)
