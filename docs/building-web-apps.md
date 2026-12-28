# Web Apps

A web server in Kraken is one file and one program. The [library](std-overview.md) has everything that it needs: HTTP, JSON, templates and a database.

## Hello

```kraken check
import { Request, Response, Server, Status } from "std/http"

fn home(_request: &Request) -> Response {
    return Response.html(Status.Ok, "<h1>Hello</h1>")
}

fn hello(request: &Request) -> Response {
    return Response.text(Status.Ok, &f"Hello, {request.param("name") else "you"}\n")
}

fn main() fails str {
    let mut server = Server.new()
    try server.get("/", home)
    try server.get("/hello/:name", hello)
    try server.listen("127.0.0.1", 8080)
}
```

```sh
kraken run main.kr
curl http://127.0.0.1:8080/hello/Ada
```

- A route has a path and a function. The function gets the request and returns a response.
- `:name` stands for any part, and `request.param("name")` reads it. `*path` takes everything that follows.
- Many requests can run at the same time, in [tasks](concurrency.md).
- With Ctrl+C, the server answers what is still open and then ends.

## Share something between requests

Most apps need a database or settings in every function. [`ServerWith`](std-http.md#serverwith) keeps one value and passes it on:

```kraken
import { Method, Request, Response, ServerWith, Status } from "std/http"
import "std/json"
import "std/sqlite"

struct App { db: sqlite.Db }

struct Note { text: str }

struct Notes { notes: [str] }

fn add_note(app: &App, text: &str) fails str {
    let mut insert = try app.db.prepare("INSERT INTO notes (text) VALUES (?1)")
    try insert.bind_text(1, text)
    let _ = try insert.step()
}

fn all_notes(app: &App) -> [str] fails str {
    let mut query = try app.db.prepare("SELECT text FROM notes ORDER BY id")
    let mut notes: [str] = []
    while try query.step() { notes.push(try query.column_text(0)) }
    return notes
}

fn list(app: &App, _request: &Request) -> Response {
    let notes = all_notes(app) else _ { return Response.error(Status.InternalServerError) }
    return Response.json(Status.Ok, &json.stringify(&Notes(notes: notes)))
}

fn create(app: &App, request: &Request) -> Response {
    let body = str.from_utf8(&request.body) else { return Response.error(Status.BadRequest) }
    let note: Note = json.parse(&body) else err {
        return Response.text(Status.BadRequest, &err.to_text())
    }
    add_note(app, &note.text) else _ { return Response.error(Status.InternalServerError) }
    return Response.new(Status.NoContent)
}

fn make_server() -> ServerWith[App] fails str {
    let db = try sqlite.Db.open(":memory:")
    try db.exec("CREATE TABLE notes (id INTEGER PRIMARY KEY, text TEXT)")
    let mut server = ServerWith.new(App(db: db))
    try server.get("/notes", list)
    try server.post("/notes", create)
    return server
}

fn main() fails str {
    let server = try make_server()

    // A real program calls `server.listen(...)` here. This one asks its server directly.
    let mut post = try Request.new(Method.Post, "/notes")
    post.body = "{\"text\": \"buy milk\"}".bytes().copy()
    print(server.handle(&mut post).status.code())

    let mut get = try Request.new(Method.Get, "/notes")
    print(str.from_utf8(server.handle(&mut get).body.bytes()) else "")
}
//> 204
//> {"notes":["buy milk"]}
```

[`std/json`](std-json.md) reads the request into a `Note` and writes the `Notes`. A request with a wrong text gets an answer that says what is wrong.

To keep the notes, open a file such as `notes.db` instead of `:memory:`.

A page that [sends its answer bit by bit](std-http.md#send-an-answer-bit-by-bit), or uses a WebSocket, needs `App` for longer than the request. There, start the server with `ServerWith.new(sync.shared(App(db: db)))`.

## Pages

A [template](std-template.md) keeps the HTML in one place. Text that comes from a visitor goes in with `text`, which makes it safe:

```kraken
import { Values, fill } from "std/template"

const PAGE = "<title>{{title}}</title>\n<p>{{comment}}</p>"

fn page(comment: &str) -> str fails str {
    let mut values = Values.new()
    values.text("title", "Guest book")
    values.text("comment", comment)
    return try fill(PAGE, &values)
}

fn main() fails str {
    print(try page("<script>alert(1)</script>"))
}
//> <title>Guest book</title>
//> <p>&lt;script&gt;alert(1)&lt;/script&gt;</p>
```

To let people write with formatting, use [`std/markdown`](std-markdown.md). Its HTML is safe as well.

## Files

A path from a visitor could be `../../secret`. [`join_inside`](std-path.md#join_inside) refuses everything that leads out of the folder:

```kraken
import { Method, Request, Response, Server, Status } from "std/http"
import "std/fs"
import "std/path"

fn file(request: &Request) -> Response {
    let wanted = request.param("path") else ""
    let place = path.join_inside("public", wanted) else { return Response.error(Status.NotFound) }
    let bytes = fs.read_bytes(&place) else _ { return Response.error(Status.NotFound) }
    return Response.file(&place, bytes)
}

fn main() fails str {
    let mut server = Server.new()
    try server.get("/files/*path", file)
    let mut request = try Request.new(Method.Get, "/files/%2e%2e/secret")
    print(server.handle(&mut request).status.code())
}
//> 404
```

[`Response.file`](std-http.md#responsefile) sets the right type from the name of the file.

## Forms and logins

- [`Request.form`](std-http.md#form) reads a form, also with files in it.
- [`Cookie`](std-http.md#cookie) makes a cookie that scripts can't read and that only goes over HTTPS.
- Store passwords with [`crypto.argon2id`](std-crypto.md#passwords), and never as they are.
- Sign what a cookie says with [`hmac_sha256`](std-hash.md#sign-a-value), so nobody can change it.

## Stop the server

With Ctrl+C, or when the system asks the program to end, the server takes no new visitors. The others still get their answers. Then `listen` returns, and the program can clean up:

```kraken check
import { Request, Response, Server, ServerConfig, Status } from "std/http"

fn home(_request: &Request) -> Response {
    return Response.text(Status.Ok, "Hello\n")
}

fn main() fails str {
    let mut config = ServerConfig.standard()
    config.shutdown_timeout_ms = 8000
    let mut server = Server.with_config(config)
    try server.get("/", home)
    try server.listen("127.0.0.1", 8080)
    print("All visitors have their answers.")
}
```

- **The time for this** is `shutdown_timeout_ms`, normally 5 seconds. If it isn't enough, `listen` fails, and the program ends with an error. So [a call to another service](web-services.md#limits) in a page needs a shorter limit.
- **A task that a page starts**, such as one that sends a mail, can finish too. The same time counts for it.
- **A connection that stays open**, as with [`Response.stream`](std-http.md#send-an-answer-bit-by-bit), has to end by itself. Its `wait` gives `Stopped` at once, so it can say goodbye.
- **A host** often waits only 10 to 30 seconds before it ends the program for good. So choose a shorter time than your host does.

The server doesn't wait for a task that `main` has started, because such a task may never end. If one still has work to do, as with a queue, wait for it after `listen`:

```kraken check
import { Request, Response, ServerWith, Status } from "std/http"
import "std/sync"
import { Receiver, Sender } from "std/sync"

fn order(jobs: &Sender[str], request: &Request) -> Response {
    let what = request.param("what") else "nothing"
    let _ = jobs.send(what.copy())
    return Response.text(Status.Ok, "ordered\n")
}

fn work_on(jobs: &Receiver[str]) {
    while true {
        let what = jobs.recv() else { return }
        print("done:", what)
    }
}

fn main() fails str {
    let jobs = sync.channel[str](100)
    let from = jobs.receiver
    let queue = sync.spawn(|| work_on(&from))
    let mut server = ServerWith.new(jobs.sender)
    try server.get("/order/:what", order)
    try server.listen("127.0.0.1", 8080)
    queue.wait()
}
```

The queue ends by itself. After `listen`, the server and its `Sender` are gone, so `recv` gives `none` as soon as all jobs are done.

## Go online

```sh
kraken build main.kr -o app
```

The program needs nothing else on the server.

- Listen on `0.0.0.0`, and take the port from the environment: `os.env("PORT")`.
- Put a proxy with HTTPS in front of it, or use a host that does this for you, such as Pier.
- Write the database to a disk that stays when you put a new version online.

This website is made in the same way. Its code is in the folder `server/`.

## See also

- [Testing](testing.md#test-a-web-server): test a server without a network.
- [Web Services](web-services.md): use the API of another service.
- [`std/http`](std-http.md): everything about requests and responses.
- [`std/sqlite`](std-sqlite.md): the database.
