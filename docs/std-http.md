# std/http

A web server for HTTP/1.1, calls to other servers, and everything around both: routes, cookies, forms and files.

## A server

```kraken check
import { Request, Response, Server, Status } from "std/http"
import "std/os"

fn hello(request: &Request) -> Response {
    return Response.text(Status.Ok, &f"Hello {request.param("name") else "you"}\n")
}

fn main() {
    let mut server = Server.new()
    server.get("/hello/:name", hello) else err { os.eprint(&err); os.exit(1) }
    server.listen("127.0.0.1", 8080) else err { os.eprint(&err); os.exit(1) }
}
```

| Path | Fits |
| :--- | :--- |
| `/about` | Only this |
| `/users/:id` | One part, in `request.param("id")` |
| `/files/*path` | All that follows, in `request.param("path")` |

If the pages need something in common, such as a database, use [`ServerWith`](#serverwith). For one function that answers everything, use [`serve`](#serve). [Building Web Apps](building-web-apps.md) shows a whole program.

## Test without a network

[`Server.handle`](#serverhandle) answers a request that you made yourself.

```kraken
import { Method, Request, Response, Server, Status } from "std/http"

fn hello(request: &Request) -> Response {
    return Response.text(Status.Ok, request.param("name") else "")
}

fn main() fails str {
    let mut server = Server.new()
    try server.get("/hello/:name", hello)

    let mut request = try Request.new(Method.Get, "/hello/Ada")
    let response = server.handle(&mut request)
    print(response.status.code(), str.from_utf8(response.body.bytes()) else "")

    let mut wrong = try Request.new(Method.Get, "/nothing")
    print(server.handle(&mut wrong).status.code())
}
//> 200 Ada
//> 404
```

## Answers

```kraken
import { Response, Status } from "std/http"

fn main() fails str {
    let page = Response.html(Status.Ok, "<h1>Hi</h1>")
    let data = Response.json_text(Status.Created, "{\"id\": 1}")
    let moved = try Response.redirect(Status.SeeOther, "/login")
    for response in [page, data, moved] {
        print(response.status.code(), response.headers.get("content-type") else "", response.headers.get("location") else "")
    }
}
//> 200 text/html; charset=utf-8 
//> 201 application/json 
//> 303 text/plain; charset=utf-8 /login
```

Text from visitors has to go through [`escape_html`](std-markdown.md#escape_html) or a [template](std-template.md) before it is put into HTML.

## Call a web service

```kraken check
import "std/http"

fn main() {
    let page = http.get("https://example.com") else err {
        print("It didn't work:", err)
        return
    }
    print(page.status, page.text())
}
```

[`Call`](#call) does everything else, such as sending JSON with a key. [Web Services](web-services.md) shows how.

## Send an answer bit by bit

With [`Response.stream`](#responsestream), a page can send news when they happen. The browser gets the start of the answer at once, and the function writes the rest:

```kraken check
import { Connection, Request, Response, Server } from "std/http"
import WakeReason from "std/net"
import "std/os"

fn ticks(_request: &Request) -> Response {
    return Response.stream("text/event-stream", tick)
}

fn tick(conn: Connection) {
    let mut conn = conn
    while conn.wait(1000) == WakeReason.TimedOut {
        conn.write_str("data: tick\n\n", 5000) else _ { return }
    }
}

fn main() {
    let mut server = Server.new()
    server.get("/ticks", ticks) else err { os.eprint(&err); os.exit(1) }
    server.listen("127.0.0.1", 8080) else err { os.eprint(&err); os.exit(1) }
}
```

- **`wait`** pauses here for a second. It ends earlier if the visitor leaves or the server stops, and then it gives another reason than `TimedOut`.
- **The answer ends** when the function returns.
- **In the browser,** these are server-sent events (SSE): `new EventSource("/ticks").onmessage = (event) => console.log(event.data)` gets each `data:` line.

If the function needs what all pages share, such as a database, put that into a [`Shared`](std-sync.md#shared-1) in `main`. The page takes a handle of it along, because the function still runs when the page has returned:

```kraken check
import { Connection, Request, Response, ServerWith } from "std/http"
import "std/sync"
import { Shared } from "std/sync"

struct App { name: str }

fn news(app: &Shared[App], _request: &Request) -> Response {
    let app = app.share()
    return Response.stream("text/event-stream", |conn| tell(app.get(), conn))
}

fn tell(app: &App, conn: Connection) {
    let mut conn = conn
    conn.write_str(&f"data: {app.name}\n\n", 5000) else _ { return }
}

fn main() fails str {
    let mut server = ServerWith.new(sync.shared(App(name: "Kraken News")))
    try server.get("/news", news)
    try server.listen("127.0.0.1", 8080)
}
```

This works for a WebSocket too.

## Send to all visitors

For live news or a chat, the program keeps a list of who is there. [`conn.writer()`](#connectionwriter) gives a handle for that, which can only write:

```kraken check
import { Connection, ConnectionWriter, Request, Response, ServerWith, Status } from "std/http"
import "std/sync"
import { Mutex } from "std/sync"

struct Room {
    last: int
    visitors: [int: ConnectionWriter]
}

fn events(room: &Mutex[Room], _request: &Request) -> Response {
    let room = room.share()
    return Response.stream("text/event-stream", |conn| stay(&room, conn))
}

fn stay(room: &Mutex[Room], conn: Connection) {
    let id = room.with_lock_with(conn.writer(), |all, writer| {
        all.last += 1
        all.visitors[all.last] = writer
        return all.last
    })
    let mut conn = conn
    let _ = conn.wait(-1)
    room.update(|all| all.visitors.remove(id))
}

fn say(room: &Mutex[Room], request: &Request) -> Response {
    let text = request.text() else ""
    let message = f"data: {text.lines().join(" ")}\n\n"
    let mut writers: [ConnectionWriter] = []
    room.update(|all| {
        for _, writer in all.visitors { writers.push(writer.share()) }
    })
    for writer in &mut writers {
        writer.write_str(&message, 1000) else _ {
            writer.shutdown()
            continue
        }
    }
    return Response.text(Status.Ok, "sent\n")
}

fn main() fails str {
    let mut server = ServerWith.new(Mutex.new(Room(last: 0, visitors: [:])))
    try server.get("/events", events)
    try server.post("/say", say)
    try server.listen("127.0.0.1", 8080)
}
```

- **`stay`** runs until the visitor leaves or the server stops. Then it takes the writer out of the list. Without that, the connection would stay open.
- **`say`** makes its own list of handles first, and sends after that. So a slow visitor doesn't keep others from joining.
- **`shutdown`** ends the connection of a visitor who was too slow. After an error, nobody can write to it any more, so they would stay in the list and never get news again. Now `wait` in `stay` returns, and an `EventSource` in the browser connects again by itself. It misses what was sent in between.
- **In a chat,** the function of [`take_over`](#websockets-and-other-protocols) reads what its visitor writes, and the list keeps the writers. If most visitors are silent, use [`park`](#connectionpark) in place of `wait`.

[`conn.share()`](#connectionshare) gives a second handle that can read too. Most programs don't need that.

## WebSockets and other protocols

[`Response.take_over`](#responsetake_over) leaves HTTP. The server agrees to the other protocol, and the function gets the [`Connection`](#connection):

```kraken check
import { Connection, Request, Response } from "std/http"
import WakeReason from "std/net"

fn echo(_request: &Request) -> Response {
    return Response.take_over("echo", talk)
}

fn talk(conn: Connection) {
    let mut conn = conn
    while conn.wait(60000) == WakeReason.Ready {
        let mut data: [u8] = []
        let size = conn.read(&mut data, 4096, 0) else _ { return }
        if size == 0 { return }
        conn.write_all(&data, 10000) else _ { return }
    }
}
```

`std/http` only does the change to the other protocol. What both sides send after that is up to you. For a WebSocket, that is also the header `sec-websocket-accept`, which the page has to set.

For this and for `stream`:

- **Give each wait a time.** The limits of the server don't count any more, and a visitor who is gone doesn't always say so.
- **A connection keeps its task,** which needs about 12 KB while it waits. For many silent ones, [`park_with`](#connectionpark_with) needs less than 1 KB for each.
- **At most 10,000** can be open at once. The next visitor gets a 503. `max_taken_connections` in [`ServerConfig`](#serverconfig) changes that.

## Addresses

```kraken
import {
    Limits,
    Method,
    RequestReader,
    Response,
    Router,
    mime_type,
    parse_query,
    percent_decode,
    percent_encode,
    to_bytes,
} from "std/http"
import "std/path"

enum Page {
    Docs
    Asset
}

fn main() {
    let mut router = Router[Page].new()
    router.add(Method.Get, "/docs/:slug", Page.Docs) else _ { return }
    router.add(Method.Get, "/files/*filepath", Page.Asset) else _ { return }

    let mut reader = RequestReader.new(Limits.standard())
    for raw in [
        "GET /files/css/site.css HTTP/1.1\r\nHost: localhost\r\n\r\n",
        "GET /files/../../secret HTTP/1.1\r\nHost: localhost\r\n\r\n",
        "POST /docs/types HTTP/1.1\r\nHost: localhost\r\n\r\n",
    ] {
        for b in to_bytes(raw) { reader.input.push(b) }
        let next = reader.read() else _ { return }
        let req = next else { return }
        when router.find(&req) {
            Route(page, params) {
                when page {
                    Docs { print("docs:", params.get("slug") else "") }
                    Asset {
                        let rel = params.get("filepath") else ""
                        let safe = path.join_inside("public", rel) else "blocked"
                        print("asset:", safe, mime_type(&safe))
                    }
                }
            }
            WrongMethod(allowed) {
                let res = Response.wrong_method(&allowed)
                print("wrong method:", res.status.code(), res.headers.get("allow") else "")
            }
            NotFound { print("not found") }
        }
    }

    let q = parse_query("q=hello+world&tag=a&tag=b") else { return }
    let encoded = percent_encode("a b/c")
    print(q.get("q") else "", q.all("tag").len(), encoded, percent_decode(&encoded) else "")
}
//> asset: public/css/site.css text/css; charset=utf-8
//> asset: blocked application/octet-stream
//> wrong method: 405 GET, HEAD
//> hello world 2 a%20b%2Fc a b/c
```

## Cookies and forms

```kraken
import {
    Cookie,
    FormLimits,
    Limits,
    RequestReader,
    Response,
    SameSite,
    Status,
    to_bytes,
} from "std/http"

fn main() {
    let mut cookie = Cookie.new("session", "tok_123")
    cookie.max_age = 3600
    cookie.same_site = SameSite.Strict
    let mut res = Response.new(Status.Ok)
    res.set_cookie(&cookie) else _ { return }
    print(res.headers.get("set-cookie") else "")

    let body = "--b1\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nhello\r\n--b1\r\nContent-Disposition: form-data; name=\"file\"; filename=\"note.txt\"\r\nContent-Type: text/plain\r\n\r\nhi!\r\n--b1--\r\n"
    let raw = f"POST /upload HTTP/1.1\r\nHost: localhost\r\nCookie: session=tok_123; theme=dark\r\nContent-Type: multipart/form-data; boundary=b1\r\nContent-Length: {body.len()}\r\n\r\n{body}"

    let mut reader = RequestReader.new(Limits.standard())
    reader.input = to_bytes(&raw)
    let req = (reader.read() else _ { return }) else { return }

    let form = req.form(&FormLimits.standard()) else _ { return }
    let title = (form.get("title") else { return }).text() else ""
    let file = form.get("file") else { return }
    print(
        req.cookie("session") else "",
        req.cookies().items.len(),
        title,
        file.filename.copy() else "",
        file.text() else "",
    )
}
//> session=tok_123; Path=/; Max-Age=3600; HttpOnly; Secure; SameSite=Strict
//> tok_123 2 hello note.txt hi!
```

## Below the server

[`RequestReader`](#requestreader) and [`Router`](#router) also work on their own, for example over a connection of your own:

```kraken
import { Limits, RequestReader, Response, Status, to_bytes, to_text } from "std/http"

fn main() {
    let mut reader = RequestReader.new(Limits.standard())
    reader.input = to_bytes(
        "POST /echo?tag=v1 HTTP/1.1\r\nHost: localhost\r\nContent-Length: 5\r\n\r\nhello",
    )

    let next = reader.read() else err {
        print(err)
        return
    }
    let req = next else { return }

    let q = req.query() else { return }
    print(req.method.to_text(), req.path, q.get("tag") else "", req.text() else "")

    let mut res = Response.json_text(Status.Ok, "{\"ok\":true}")
    res.headers.set("x-demo", "1") else _ { return }
    let wire = to_text(&res.to_bytes(&req)) else ""
    let lines = wire.lines()
    print(lines[0], res.keeps_open(&req), lines[lines.len() - 1])

    // Bad input fails with a RequestError you can log and answer safely
    let mut bad = RequestReader.new(Limits.standard())
    bad.input = to_bytes("GET / HTTP/1.1\r\n\r\n")
    let _ = bad.read() else err {
        print(err)
        let reply = to_text(&err.answer()) else ""
        print(reply.lines()[0])
        return
    }
}
//> POST /echo v1 hello
//> HTTP/1.1 200 OK true {"ok":true}
//> 400 Bad Request: `Host` is missing
//> HTTP/1.1 400 Bad Request
```

## Reference

Everything in `std/http`:

| Name | What it is |
| :--- | :--- |
| [`to_bytes`](#to_bytes) | Returns the bytes of a text. |
| [`to_text`](#to_text) | Returns the text that these bytes are, or `none` if they aren't valid UTF-8. |
| [`get`](#get) | Loads an address, such as `http.get("https://example.com")`. |
| [`parse_form`](#parse_form) | Reads a form that was sent as `multipart/form-data`, which is the way to send files. |
| [`mime_type`](#mime_type) | Returns what kind of file this is, for the `Content-Type` header. |
| [`save`](#save) | Loads an answer into a file, without holding all of it in memory, such as `http.save(&Call.get(address), "model.bin")`. |
| [`serve`](#serve) | Answers all requests with one function, until the program is asked to stop. |
| [`serve_with`](#serve_with) | Does the same as `serve` with another configuration. |
| [`parse_query`](#parse_query) | Reads the part of an address after the `?`, or a form that a browser sent as `application/x-www-form-urlencoded`. |
| [`percent_decode`](#percent_decode) | Replaces each `%` and the two digits after it by the byte that they stand for: `a%20b` becomes `a b`. |
| [`percent_encode`](#percent_encode) | Makes a text safe for one part of a path, or for a name or value after the `?`: `a b/c` becomes `a%20b%2Fc`. |
| [`Call`](#call) | A call to a server. |
| [`Answer`](#answer) | What a server has sent back, all of it. |
| [`CallError`](#callerror) | Why a call didn't work. |
| [`Connection`](#connection) | A connection that has left HTTP, such as for WebSockets. |
| [`ConnectionWriter`](#connectionwriter-1) | A handle of a `Connection` that can only write, from `Connection.writer`. |
| [`SameSite`](#samesite) | Which requests that start on another website get a cookie. |
| [`Cookie`](#cookie) | A cookie for the browser to keep, see `Response.set_cookie`. |
| [`Event`](#event) | One message of a stream of events, the format `text/event-stream`. |
| [`Part`](#part) | One value or file in a form that was sent as `multipart/form-data`. |
| [`Form`](#form) | The values and files of a form, in the order they were sent. |
| [`FormLimits`](#formlimits) | How large a form can be. |
| [`Header`](#header) | One header of a request or a response. |
| [`Headers`](#headers) | The headers of a request or a response. |
| [`Incoming`](#incoming) | An answer that is still coming, from `Call.open` |
| [`Method`](#method) | What a request asks for. |
| [`RequestReader`](#requestreader) | Reads the requests of one connection. |
| [`Request`](#request) | A request that has arrived completely and follows the rules of HTTP/1.1. |
| [`RequestError`](#requesterror) | Why a request or a form was refused. |
| [`Limits`](#limits) | How large a request can be. |
| [`Body`](#body) | The content of a response. |
| [`Response`](#response) | What a server sends back. |
| [`Match`](#match) | What a router found for a request. |
| [`Router`](#router) | Finds the handler for a request. |
| [`ServerConfig`](#serverconfig) | How a server treats its visitors. |
| [`Server`](#server) | A server with a function for each kind of page. |
| [`ServerWith`](#serverwith) | A `Server` with functions that share something, such as settings or a database. |
| [`Status`](#status) | How a request went. |
| [`Param`](#param) | A name with a value, from an address, the path of a route or a cookie. |
| [`Params`](#params) | Values with names, from a query, a form or a path. |

## Functions

### to_bytes

```api
fn to_bytes(text: &str) -> [u8]
```

Returns the bytes of a text.

### to_text

```api
fn to_text(bytes: &[u8]) -> str?
```

Returns the text that these bytes are, or `none` if they aren't valid UTF-8.

### get

```api
fn get(address: &str) -> Answer fails CallError
```

Loads an address, such as `http.get("https://example.com")`. See `Call` for everything else.

### parse_form

```api
fn parse_form(content_type: &str, body: &[u8], limits: &FormLimits) -> Form fails RequestError
```

Reads a form that was sent as `multipart/form-data`, which is the way to send files. `Request.form` does
this for a request.

It is strict, because programs that don't agree on where a part ends can be tricked. So these are
refused: text before the first part or after the last one, lines that don't end with `\r\n`, a form
without its end, a part without a name, and a name or type that is there twice. Only empty lines can be
before and after the parts.

The status of the error is `UnsupportedMediaType` if it is another kind of content, `ContentTooLarge` for
the limits, and `BadRequest` for all others.

### mime_type

```api
fn mime_type(path: &str) -> &str from path
```

Returns what kind of file this is, for the `Content-Type` header. Only the end of the name counts:
`text/css; charset=utf-8` for `site/main.css`. A browser saves a file of an unknown kind and doesn't
show it.

### save

```api
fn save(call: &Call, path: &str) fails CallError
```

Loads an answer into a file, without holding all of it in memory, such as
`http.save(&Call.get(address), "model.bin")`. Until everything is there, it goes to another file next to it, which only
you can read. So there is never half a file with this name. It can have 1 GB, and `max_bytes` changes that.

A file that is there already gets the new content and keeps its permissions. If `path` is a link, that is the file it
points to. What isn't a file, such as `/dev/null`, is an error.

### serve

```api
fn serve(host: &str, port: u16, handler: fn(&Request) -> Response) fails str
```

Answers all requests with one function, until the program is asked to stop:

```api
fn hello(request: &Request) -> Response {
    return Response.text(Status.Ok, &f"This is {request.path}\n")
}

fn main() {
    serve("127.0.0.1", 8080u16, hello) else err {
        os.eprint(&err)
        os.exit(1)
    }
}
```

See `Server.listen` for what it does, and `Server` for more than one page.

### serve_with

```api
fn serve_with(host: &str, port: u16, config: ServerConfig, handler: fn(&Request) -> Response) fails str
```

Does the same as `serve` with another configuration.

### parse_query

```api
fn parse_query(text: &str) -> Params?
```

Reads the part of an address after the `?`, or a form that a browser sent as
`application/x-www-form-urlencoded`. A `+` is a space.

It is `none` if there are more than 1000 values, or if something can't be decoded, see
`percent_decode`.

### percent_decode

```api
fn percent_decode(text: &str) -> str?
```

Replaces each `%` and the two digits after it by the byte that they stand for: `a%20b` becomes `a b`.

It is `none` if a `%` has no two digits after it, if the result isn't valid UTF-8, or if it has a zero
byte in it, because the operating system stops reading a path there. Never decode a text twice: `%2541`
stands for `%41`, and not for `A`.

### percent_encode

```api
fn percent_encode(text: &str) -> str
```

Makes a text safe for one part of a path, or for a name or value after the `?`: `a b/c` becomes
`a%20b%2Fc`.

## Call

```api
struct Call
```

A call to a server. It is made first, and then sent:

```api
let question = Question(text: str("How are you?"))
let reply: Reply = try Call.post("https://api.example.com/ask")
    .bearer(&key)
    .json(&question)
    .read_json()
```

- A call ends after 60 seconds, and an answer can have 10 MB. See `timeout_ms` and `max_bytes`.
- An answer such as 404 or 500 is an error, `CallError.Status`, with the whole answer in it. See `any_status`.
- `GET` and `HEAD` follow up to 10 redirects. To another server, no headers go along that you have set, apart from
  `accept`, `accept-language` and `user-agent`.
- After a call, its connection stays open for a while, and the next call to the same server uses it. All of the program
  shares these connections, also the libraries in it. A call with `trust` only gets one that was made with the same list.
- If something is wrong with the address or a header, `send` says so, and nothing is sent.

### Call.new

```api
fn new(method: Method, address: &str) -> Call
```

A call with any method. The functions below are shorter for the usual ones.

### Call.get

```api
fn get(address: &str) -> Call
```

Asks for what is at this address.

### Call.head

```api
fn head(address: &str) -> Call
```

Asks only for the status and the headers, without the body.

### Call.post

```api
fn post(address: &str) -> Call
```

Sends something to this address, such as a form or a question. Set it with `json`, `form` or `body`.

### Call.put

```api
fn put(address: &str) -> Call
```

Puts something at this address, and replaces what is there.

### Call.patch

```api
fn patch(address: &str) -> Call
```

Changes a part of what is at this address.

### Call.delete

```api
fn delete(address: &str) -> Call
```

Deletes what is at this address.

### Call.part

```api
fn part(self, text: &str) -> Call
```

Adds one part to the path: `.part("a/b")` adds `/a%2Fb`. Use it for every value that isn't your own, such as a
name that a visitor has typed. Then the value can't lead to another place, as `../admin` could.

### Call.query

```api
fn query(self, name: &str, value: &str) -> Call
```

Adds a name and a value after the `?` of the address. Both can have any text in them.

### Call.header

```api
fn header(self, name: &str, value: &str) -> Call
```

Sets a header. If there is one with this name already, it is replaced.

### Call.bearer

```api
fn bearer(self, token: &str) -> Call
```

Sends a token, as most services want their keys: `Authorization: Bearer <token>`.

### Call.basic

```api
fn basic(self, user: &str, password: &str) -> Call
```

Sends a name and a password.

### Call.json

```api
fn json[T = json.Json](self, value: &T) -> Call
```

Sends a value as JSON.

### Call.form

```api
fn form(self, name: &str, value: &str) -> Call
```

Adds a field of a form, as a browser sends it. Each field needs its own `form`.

### Call.body

```api
fn body(self, content_type: &str, content: [u8]) -> Call
```

Sends these bytes. If you have already set a `content-type` with `header`, that one counts.

### Call.take_body

```api
fn take_body(self) -> [u8]
```

Returns the list with the bytes that `body` took, or an empty one without a body. A program that sends many large
pieces can fill the same list again, and doesn't need new memory for each of them.

### Call.timeout_ms

```api
fn timeout_ms(self, ms: int) -> Call
```

How long all of it can take, with redirects. It is 60 seconds if you say nothing, and a negative number means no
limit.

### Call.max_bytes

```api
fn max_bytes(self, count: usize) -> Call
```

How large the body of the answer can be, also after it is unpacked. It is 10 MB if you say nothing.

### Call.trust

```api
fn trust(self, trust: &Trust) -> Call
```

Trusts these certificates, and not those of the system. This is for servers of your own.

### Call.redirects

```api
fn redirects(self, most: int) -> Call
```

Follows at most so many redirects. One more is the error `CallError.Moved`.

### Call.any_status

```api
fn any_status(self) -> Call
```

Returns every answer, also one such as 404 or 500, or a redirect that isn't followed.

### Call.send

```api
fn send(&self) -> Answer fails CallError
```

Sends the call, and waits for the whole answer. The same call can be sent again.

### Call.open

```api
fn open(&self) -> Incoming fails CallError
```

Sends the call, and returns when the answer begins. So you can read a long one while the server still writes it,
such as the answer of an AI service. `timeout_ms` then counts for the beginning, and again for each time that you
wait for more. `max_bytes` counts for one line or one event, and not for the whole answer. If the server answers with
an error such as 500, all of that answer is in the error, and so `max_bytes` counts for all of it.

### Call.read_json

```api
fn read_json[T](&self) -> T fails CallError
```

Sends the call, and reads the answer as JSON.

## Answer

```api
struct Answer
```

What a server has sent back, all of it.

| Field | Meaning |
| :--- | :--- |
| `status: int` | The number, such as 200. Some services have numbers of their own, such as 529. |
| `headers: Headers` | The headers that the server has sent. |
| `body: [u8]` | The body as bytes, already unpacked if it came as gzip. See `text` and `json`. |
| `address: str` | Where it came from, after all redirects. |

### Answer.text

```api
fn text(&self) -> str
```

Returns the body as text. Each byte that can't be a part of UTF-8 becomes a `�`.

### Answer.json

```api
fn json[T](&self) -> T fails CallError
```

Reads the body as JSON.

## CallError

```api
enum CallError
```

Why a call didn't work. With `WrongCall`, `NoSuchHost`, `NotConnected` and `NotTrusted`, the server has not
received it. So then it is safe to send it again, also if it pays something. With all others it isn't.

| Variant | Meaning |
| :--- | :--- |
| `WrongCall(reason: str)` | Something is wrong with the call itself, such as a line end in a header. |
| `NoSuchHost(host: str)` | There is no server with this name, or the name can't be looked up. |
| `NotConnected(host: str, reason: str)` | The server can't be reached, for example because nothing listens there. |
| `NotTrusted(host: str, reason: str)` | The certificate of the server isn't good. |
| `TooSlow(host: str, limit_ms: int)` | It took longer than `timeout_ms`. |
| `TooLarge(host: str, limit: usize)` | The answer has more than `max_bytes`. |
| `Broken(host: str, reason: str)` | The connection ended too early, or the answer breaks the rules of HTTP. |
| `Moved(address: str, reason: str)` | The server sends us to another address, and the call can't just follow. |
| `Status(Answer)` | The server has answered, but not with a status from 200 to 299. |
| `NotJson(json.ParseError)` | The answer isn't the JSON that was expected. |
| `NotSaved(path: str, reason: str)` | `save` can't write the file. |

### CallError.is_status

```api
fn is_status(&self, status: int) -> bool
```

Whether the server has answered with this status, such as 404.

## Connection

```api
struct Connection
```

A connection that has left HTTP, such as for WebSockets. It works like `net.TcpStream`, with two differences:

- Bytes that arrived together with the request, but belong to what comes after it, can't get lost. `read` gives
  them first, and `wait` and `park_with` know that they are there.
- `wait` returns why it ended.

```api
fn echo(conn: Connection) {
    let mut conn = conn
    while conn.wait(60000) == WakeReason.Ready {
        let mut data: [u8] = []
        let size = conn.read(&mut data, 4096, 0) else _ { return }
        if size == 0 { return }
        conn.write_all(&data, 10000) else _ { return }
    }
}
```

A task that waits needs about 12 KB, and more if its functions keep much on the stack. For many connections that are
silent most of the time, use `park_with`, which needs less than 1 KB for each. The connection closes when its last
handle goes out of scope. One from the server does that in two steps, so that the other side still gets all that was
written, see `Response.take_over`.

### Connection.new

```api
fn new(stream: net.TcpStream, input: [u8]) -> Connection
```

`input` is what somebody has already read from `stream`, but not used.

### Connection.peer_ip

```api
fn peer_ip(&self) -> &str
```

The address of the other side, such as `127.0.0.1`. Behind a proxy, this is the address of the proxy.

### Connection.peer_port

```api
fn peer_port(&self) -> u16
```

The port of the other side.

### Connection.wait

```api
fn wait(&self, timeout_ms: int) -> WakeReason
```

Waits up to `timeout_ms` (negative for no limit) until there is something to read, and returns why it ended:

- `Ready`: something is there, or the other side has ended the connection. Then `read` returns `0`.
- `TimedOut`: nothing has arrived in that time.
- `Stopped`: the program should stop, and nothing is there to read. This is the moment to say goodbye.
- `Closed`: this handle has been given back with `close_now`, or the system can't wait for it.

### Connection.read

```api
fn read(&mut self, buf: &mut [u8], max: usize, timeout_ms: int) -> usize fails str
```

Adds the next bytes to the end of `buf`, at most `max`, and returns how many. It waits up to `timeout_ms` for
them (negative for no limit). `0` is the end of the connection.

### Connection.write_all

```api
fn write_all(&mut self, data: &[u8], timeout_ms: int) fails str
```

Writes all of `data` within `timeout_ms` (negative for no limit). If another handle is writing, this first waits
for its end, and the time only starts then. So it can take much longer than `timeout_ms`, and `shutdown` ends
both.

After an error, also when the time is over, part of `data` may have been sent. So if there are several handles,
none of them can write any more.

### Connection.write_str

```api
fn write_str(&mut self, text: &str, timeout_ms: int) fails str
```

Writes all of `text` within `timeout_ms`. See `write_all`.

### Connection.write_parts

```api
fn write_parts(&mut self, first: &[u8], rest: &[u8], part: usize, timeout_ms: int) fails str
```

Writes `first` and then `rest`. The time starts again after every `part` bytes. See `write_all` and
`net.TcpStream.write_parts`.

### Connection.write_some

```api
fn write_some(&mut self, first: &[u8], rest: &[u8]) -> usize fails str
```

Writes as much of both as there is room for, and never waits. While another handle writes, it fails with
`Another handle is writing`, and the connection is still good. See `net.TcpStream.write_some`.

### Connection.shutdown_write

```api
fn shutdown_write(&mut self, _timeout_ms: int) fails str
```

Says that no more will be written. Reading still works. `timeout_ms` is for an encrypted connection, which
has to send something for that. If another handle is writing, this first waits for its end, which can take
longer than `timeout_ms`.

### Connection.writer

```api
fn writer(&self) -> ConnectionWriter
```

Returns a handle for the same connection that can only write, for all tasks that send something while this one
reads. It is what most programs need, see `ConnectionWriter`.

### Connection.share

```api
fn share(&self) -> Connection
```

Returns another handle for the same connection that can do the same as this one, also read. If the other task only
writes, use `writer` instead: then `park` wakes up faster, and nobody can take bytes from the reader by mistake.

Two that write at once wait for each other. The connection stays open until the last handle is gone. Only one of
them should read, because whoever reads first gets the next bytes, also those that arrived early.

### Connection.shutdown

```api
fn shutdown(&self)
```

Ends the connection at once for all handles and in both directions, such as for somebody who is too slow. Whoever
waits on it wakes up with `Ready`, as if the other side had left: `read` returns `0` or fails, on Linux after the
bytes that were already there. Writing fails.

What was written before can get lost: if the other side sends anything after this, Linux resets the connection.
For a clean end, use `shutdown_write`.

### Connection.close_now

```api
fn close_now(&mut self, timeout_ms: int)
```

Gives back this handle now. If it is the last one, this closes the connection, and waits up to `timeout_ms` until
the other side has got everything. For a connection from the server, it doesn't have to wait, because the server
does that without a task.

### Connection.park

```api
fn park(self, timeout_ms: int, handler: fn(Connection, WakeReason))
```

Does the same as `park_with` without a `state`.

### Connection.park_with

```api
fn park_with[A](self, timeout_ms: int, state: A, handler: fn(Connection, A, WakeReason))
```

Lets the connection wait without a task until there is something to read. Then `handler(connection, state,
reason)` runs exactly once in a new task, and `reason` is what `wait` would return. `sync.wait_all` waits for it.
Pass a negative `timeout_ms` for no limit.

If `read` hasn't given all bytes that arrived early, the handler starts at once. With `Closed`, the handler runs
too, for what it has to clean up. If there is no other handle that can read, up to 64 KB can have been read when
the handler starts, and `read` gives them first. That is faster, so for tasks that only write, use `writer`.

Before a handler parks again, it can go on for as long as `conn.wait(0) == WakeReason.Ready`. Then what has
arrived in the meantime needs no new task.

### Connection.park_writing_with

```api
fn park_writing_with[A](self, timeout_ms: int, state: A, handler: fn(Connection, A, WakeReason))
```

Lets the connection wait without a task until there is room to write. See `net.TcpStream.park_writing_with`.

## ConnectionWriter

```api
struct ConnectionWriter
```

A handle of a `Connection` that can only write, from `Connection.writer`. One task reads, and others send whenever they
have something:

```api
let writer = conn.writer()
sync.spawn(|| send_news(writer))
```

Two that write at once wait for each other. The connection stays open until all handles are gone, also those that only
write. So a writer can go on after the reader has ended, and nobody reads what the other side still sends. `write_all`
fails as soon as the system knows that the other side has left. Often that is only the second time.

### ConnectionWriter.peer_ip

```api
fn peer_ip(&self) -> &str
```

See `Connection.peer_ip`.

### ConnectionWriter.peer_port

```api
fn peer_port(&self) -> u16
```

The port of the other side.

### ConnectionWriter.write_all

```api
fn write_all(&mut self, data: &[u8], timeout_ms: int) fails str
```

Writes all of `data` within `timeout_ms` (negative for no limit). See `Connection.write_all`.

### ConnectionWriter.write_str

```api
fn write_str(&mut self, text: &str, timeout_ms: int) fails str
```

Writes all of `text` within `timeout_ms`. See `Connection.write_all`.

### ConnectionWriter.write_parts

```api
fn write_parts(&mut self, first: &[u8], rest: &[u8], part: usize, timeout_ms: int) fails str
```

Writes `first` and then `rest`. See `Connection.write_parts`.

### ConnectionWriter.write_some

```api
fn write_some(&mut self, first: &[u8], rest: &[u8]) -> usize fails str
```

Writes as much of both as there is room for, and never waits. See `Connection.write_some`.

### ConnectionWriter.shutdown_write

```api
fn shutdown_write(&mut self, timeout_ms: int) fails str
```

Says that no more will be written, by none of the handles. See `Connection.shutdown_write`.

### ConnectionWriter.share

```api
fn share(&self) -> ConnectionWriter
```

Returns one more handle that can only write.

### ConnectionWriter.shutdown

```api
fn shutdown(&self)
```

Ends the connection at once for all handles, also for the one that reads. See `Connection.shutdown`.

### ConnectionWriter.close_now

```api
fn close_now(&mut self, timeout_ms: int)
```

Gives back this handle now. See `Connection.close_now`.

### ConnectionWriter.park_writing_with

```api
fn park_writing_with[A](self, timeout_ms: int, state: A, handler: fn(ConnectionWriter, A, WakeReason))
```

Lets this handle wait without a task until there is room to write. Then `handler(writer, state, reason)` runs
exactly once in a new task. See `Connection.park_writing_with`.

## SameSite

```api
enum SameSite
```

Which requests that start on another website get a cookie.

| Variant | Meaning |
| :--- | :--- |
| `Strict` | None of them, also not when somebody follows a link to this website. |
| `Lax` | Only when somebody follows a link. |
| `None` | All of them. A browser accepts this only if the cookie is `secure`. |

## Cookie

```api
struct Cookie
```

A cookie for the browser to keep, see `Response.set_cookie`. To read the cookies that come back, use
`Request.cookie`.

`new` makes one that is safe for a login. Scripts can't read it, it is sent only with HTTPS, and other
websites can't use it to send a form in the name of a visitor. Change the fields to get another one. To
remove a cookie from the browser, send it again with `max_age` set to 0, and with the same `path` and
`domain`.

| Field | Meaning |
| :--- | :--- |
| `name: str` | The name of the cookie. |
| `value: str` | What is in the cookie. |
| `path: str` | The cookie is sent only for this path and what is below it. |
| `domain: str?` | With `example.com`, `a.example.com` gets the cookie too. Without it, only the same host does. |
| `max_age: int?` | How many seconds the browser keeps it. Without this, it is until the browser is closed. |
| `http_only: bool` | Whether scripts on the page can't read it. |
| `secure: bool` | Whether it is sent only with HTTPS. |
| `same_site: SameSite` | Which requests from other websites get the cookie. |

### Cookie.new

```api
fn new(name: &str, value: &str) -> Cookie
```

Makes a cookie that is safe for a login: `path` is `/`, `http_only` and `secure` are `true`, and `same_site` is `Lax`.

### Cookie.to_text

```api
fn to_text(&self) -> str fails str
```

Returns the value for the header `Set-Cookie`.

It fails if a text could end its part of the header and add something else, or if browsers ignore
such a cookie. A value can't have spaces, quotes, commas, `;`, `\` or characters such as `é` in it.
Use `percent_encode` for such a value, and `percent_decode` when it comes back.

## Event

```api
struct Event
```

One message of a stream of events, the format `text/event-stream`. Services for AI send their answers like this.

| Field | Meaning |
| :--- | :--- |
| `name: str` | `message`, if the server has given it no name. |
| `data: str` | The text. If it has several lines, there is a `\n` between them. |
| `id: str` | The last id that the server has sent, also with an event before this one. It can be empty. |

### Event.new

```api
fn new(data: &str) -> Event
```

Makes an event with this text, the name `message` and no id.

### Event.to_text

```api
fn to_text(&self) -> str
```

Returns what a server has to send for this event. Line ends in the name and in the id are left out, because they
would start something else.

## Part

```api
struct Part
```

One value or file in a form that was sent as `multipart/form-data`.

All of it comes from the visitor. A file with the name `cat.png` and the type `image/png` can still be a
page with a script in it.

| Field | Meaning |
| :--- | :--- |
| `name: str` | The name of the field in the form. |
| `filename: str?` | Only a file has this. It is empty if the visitor didn't choose one. Never use it as a path, because it can be `../../secret`. A browser writes `%22` for a `"` in it. |
| `content_type: str?` | What the browser says the content is. It can be wrong. |
| `headers: Headers` | All headers of this part. |
| `body: [u8]` | The content. |

### Part.text

```api
fn text(&self) -> str?
```

Returns the content as text, or `none` if it isn't valid UTF-8.

## Form

```api
struct Form
```

The values and files of a form, in the order they were sent.

| Field | Meaning |
| :--- | :--- |
| `parts: [Part]` | All parts, in the order they were sent. |

### Form.get

```api
fn get(&self, name: &str) -> &Part? from self
```

Returns the first part with this name.

### Form.all

```api
fn all(&self, name: &str) -> [&Part] from self
```

Returns every part with this name. A field for more than one file sends a part for each of them.

## FormLimits

```api
struct FormLimits
```

How large a form can be. All sizes are in bytes.

| Field | Meaning |
| :--- | :--- |
| `parts: usize` | How many parts there can be. |
| `headers: usize` | All headers of one part together. |
| `part: usize` | The content of one part. |
| `body: usize` | The whole body of the request. `Limits.body` has to be at least as large. |

### FormLimits.standard

```api
fn standard() -> FormLimits
```

1000 parts with 8 KiB of headers each, and 1 MiB for one part and for all of them.

## Header

```api
struct Header
```

One header of a request or a response.

| Field | Meaning |
| :--- | :--- |
| `name: str` | In small letters. |
| `value: str` | The value. |

## Headers

```api
struct Headers
```

The headers of a request or a response. Capital letters make no difference in names, so they are kept
in small letters. The order stays the same.

A name or value that could end its line is refused. So a text from a visitor can't add another header
or a second response.

### Headers.new

```api
fn new() -> Headers
```

Makes a list without headers.

### Headers.get

```api
fn get(&self, name: &str) -> &str?
```

Returns the first value with this name.

### Headers.all

```api
fn all(&self, name: &str) -> [&str]
```

Returns every value with this name.

### Headers.list

```api
fn list(&self) -> &[Header]
```

All headers, in order.

### Headers.add

```api
fn add(&mut self, name: &str, value: &str) fails str
```

Adds a header, also if there is one with this name already. Spaces around the value are dropped.

### Headers.set

```api
fn set(&mut self, name: &str, value: &str) fails str
```

Adds a header, and removes all others with this name.

### Headers.remove

```api
fn remove(&mut self, name: &str)
```

Removes every header with this name.

## Incoming

```api
struct Incoming
```

An answer that is still coming, from `Call.open`:

```api
let mut answer = try Call.post(address).bearer(&key).json(&question).open()
while true {
    let event = (try answer.next_event()) else { break }
    print(event.data)
}
```

If the connection ends too early, that is an error. There is one exception: with `http`, an answer without a length and
without chunks is over when the connection ends, so nobody can know if that was too early. With `https`, it's an error.

| Field | Meaning |
| :--- | :--- |
| `status: int` | The number, such as 200. |
| `headers: Headers` | The headers that the server has sent. |
| `address: str` | Where it comes from, after all redirects. |

### Incoming.read

```api
fn read(&mut self, into: &mut [u8], most: usize) -> usize fails CallError
```

Adds the next bytes of the answer to the end of `into`, at most `most`, and returns how many. It returns `0` only at
the end of the answer.

### Incoming.next_line

```api
fn next_line(&mut self) -> str? fails CallError
```

Returns the next line without its end, or `none` at the end of the answer. Some services send one JSON value in each
line.

### Incoming.next_event

```api
fn next_event(&mut self) -> Event? fails CallError
```

Returns the next event of a stream with the type `text/event-stream`, or `none` at the end of the answer.

## Method

```api
enum Method
```

What a request asks for. A reader refuses every other method, such as `CONNECT` and `TRACE`, which are
for proxies and tests.

| Variant | Meaning |
| :--- | :--- |
| `Get` | `GET` |
| `Head` | `HEAD` |
| `Post` | `POST` |
| `Put` | `PUT` |
| `Patch` | `PATCH` |
| `Delete` | `DELETE` |
| `Options` | `OPTIONS` |

### Method.parse

```api
fn parse(text: &str) -> Method?
```

Reads a method as it is in a request, in capital letters.

### Method.to_text

```api
fn to_text(&self) -> &str
```

The name in capital letters, such as `GET`.

## RequestReader

```api
struct RequestReader
```

Reads the requests of one connection. It works with any way to receive bytes:

```api
let mut reader = RequestReader.new(Limits.standard())
while true {
    let next = reader.read() else err { ... send err.answer(), then close }
    let request = next else { ... add what arrives to `reader.input`, then continue }
    ... send response.to_bytes(&request), and close if !response.keeps_open(&request)
}
```

It is strict on purpose. If a proxy and a server don't agree on where a request ends, an attacker can
hide a second request in the first one. So these are refused, although some servers accept them: lines
that don't end with `\r\n`, a space before the `:` of a header, a header on more than one line, more
than one length, and a length together with chunks.

| Field | Meaning |
| :--- | :--- |
| `input: [u8]` | The bytes that have arrived. Add new ones to the end. |

### RequestReader.new

```api
fn new(limits: Limits) -> RequestReader
```

Starts to read a new connection.

### RequestReader.read

```api
fn read(&mut self) -> Request? fails RequestError
```

Returns the next request, or `none` if it hasn't arrived completely.

After an error it gives the same error each time. After a request with `keep_alive` set to `false`
it gives `none`, and ignores what still arrives.

### RequestReader.has_started

```api
fn has_started(&self) -> bool
```

Whether a part of a request has arrived. If the other side leaves or takes too long, this tells a
request that was cut off from a connection that isn't needed any more.

### RequestReader.go_ahead

```api
fn go_ahead(&mut self) -> &str?
```

Some programs wait before they send a large body, until the server says that it wants it. This
returns what to send to them, once. Call it when `read` gives `none`.

## Request

```api
struct Request
```

A request that has arrived completely and follows the rules of HTTP/1.1.

| Field | Meaning |
| :--- | :--- |
| `method: Method` | Such as `Method.Get`. |
| `path: str` | Without the part after the `?`, and decoded. It starts with `/`, except for `OPTIONS *`. |
| `raw_path: str` | As it was sent. |
| `raw_query: str` | The part after the `?`, as it was sent. Use `query` to read it. |
| `headers: Headers` | The value of `host` is always the host that the request is for. It is missing only if an HTTP/1.0 request didn't have it. |
| `body: [u8]` | The content that came with the request. |
| `keep_alive: bool` | Whether more requests can come over the same connection. |
| `params: Params` | The parts of the path that have a name in the route, such as `id` for `/users/:id`. A `Server` sets them. |
| `peer_ip: str` | The address of the visitor, such as `127.0.0.1`. Behind a proxy, this is the address of the proxy. A `Server` sets it. |

### Request.new

```api
fn new(method: Method, address: &str) -> Request fails str
```

Makes a request for a test. The address is as in the first line of a request, such as `/users/5?tab=1`.
Change the fields to add more, such as a body.

### Request.param

```api
fn param(&self, name: &str) -> &str? from self
```

Returns the part of the path that has this name in the route, such as `id` for `/users/:id`.

A visitor can put any text in it, such as `../../secret`. Never use it for the name of a file without
`path.join_inside`.

### Request.query

```api
fn query(&self) -> Params?
```

Returns the names and values after the `?`, or `none` if they can't be read. See `parse_query`.

### Request.text

```api
fn text(&self) -> str?
```

Returns the body as text, or `none` if it isn't valid UTF-8.

### Request.json

```api
fn json[T = json.Json](&self) -> T fails json.ParseError
```

Reads the body as JSON, into the type that the result goes to. See `json.parse`.

```api
let question: Question = request.json() else { return Response.error(Status.BadRequest) }
```

The error says what is wrong and where, also if the body isn't text. It doesn't matter which
`Content-Type` the request has.

### Request.cookie

```api
fn cookie(&self, name: &str) -> &str? from self
```

Returns the value of the first cookie with this name.

The value is as the browser sent it. A visitor can put any text in it, except for control characters
and `;`. If it was made with `percent_encode`, use `percent_decode`.

### Request.cookies

```api
fn cookies(&self) -> Params
```

Returns all cookies in the order they were sent. A part of the header that isn't a cookie, such as one
without a `=`, is left out, and the others still count.

There can be more than one with the same name, if they were set for different paths or by another
website on the same domain.

### Request.form

```api
fn form(&self, limits: &FormLimits) -> Form fails RequestError
```

Reads a form with files in it, which a browser sends as `multipart/form-data`. See `parse_form`. For
other forms, use `text` and `parse_query`.

## RequestError

```api
struct RequestError
```

Why a request or a form was refused.

If it is from `RequestReader`, send `answer()`, and then close the connection. It isn't certain where the
next request would start, and an attacker could use that to hide one. After an error from `form`, the
connection can stay open.

A server can also make one itself, such as for somebody who is too slow.

| Field | Meaning |
| :--- | :--- |
| `status: Status` | The status to answer with. |
| `message: str` | What is wrong. |

### RequestError.to_text

```api
fn to_text(&self) -> str
```

The status and the message as one line.

### RequestError.answer

```api
fn answer(&self) -> [u8]
```

Returns a response with the status, for the connection. It doesn't have the message in it.

## Limits

```api
struct Limits
```

How large a request can be. All sizes are in bytes.

| Field | Meaning |
| :--- | :--- |
| `request_line: usize` | The first line, which has the address in it, and the line before each chunk of a body. |
| `headers: usize` | All headers together, with what a body in chunks adds to them. |
| `header_count: usize` | How many headers there can be. |
| `body: usize` | The content of a request, in bytes. |

### Limits.standard

```api
fn standard() -> Limits
```

8 KiB for the first line, 100 headers with 32 KiB, and a body of 1 MiB.

## Body

```api
enum Body
```

The content of a response.

| Variant | Meaning |
| :--- | :--- |
| `Bytes(content: [u8])` | Bytes that belong to this response. |
| `Shared(content: Shared[[u8]])` | The same bytes for many responses, so that none of them needs a copy. See `Response.shared_file`. |

### Body.bytes

```api
fn bytes(&self) -> &[u8]
```

The bytes, without copying them.

### Body.len

```api
fn len(&self) -> usize
```

How many bytes there are.

### Body.is_empty

```api
fn is_empty(&self) -> bool
```

Whether there is nothing in it.

## Response

```api
struct Response
```

What a server sends back. `to_bytes` adds the headers that say how long it is and whether the
connection stays open, and ignores such headers in `headers`.

The HTTP standard also wants a `Date`, which the server has to add itself.

| Field | Meaning |
| :--- | :--- |
| `status: Status` | Such as `Status.Ok`. |
| `headers: Headers` | The headers to send. |
| `body: Body` | The content. |
| `close: bool` | Closes the connection after this response, also if the other side could use it again. |

### Response.new

```api
fn new(status: Status) -> Response
```

A response without content.

### Response.text

```api
fn text(status: Status, body: &str) -> Response
```

A response with plain text.

### Response.html

```api
fn html(status: Status, body: &str) -> Response
```

The caller has to use `escape_html` for all text in it that isn't its own.

### Response.json

```api
fn json(status: Status, body: Json) -> Response
```

Sends a value as JSON:

```api
return Response.json(Status.Ok, ["ok": true, "count": users.len()])
```

A text that is JSON already goes to `json_text`.

### Response.json_text

```api
fn json_text(status: Status, body: &str) -> Response
```

Sends a text that is JSON already, such as one from `json.stringify` or from a file.

### Response.file

```api
fn file(name: &str, content: [u8]) -> Response
```

Sends what is in a file. The end of its name decides what kind of file it is, see `mime_type`.

This is for the files of the website itself. A page, a script or an `svg` picture from a visitor
could do anything on the website in the name of others. Send such a file with the header
`Content-Disposition: attachment`, so that the browser saves it and doesn't open it.

### Response.shared_file

```api
fn shared_file(name: &str, content: &Shared[[u8]]) -> Response
```

Like `file`, but all responses use the same bytes, and `file` needs a copy for each. This is much faster
for large content that is sent often. Keep it where the server has its other things:

```api
struct App { logo: Shared[[u8]] }

fn logo(app: &App, _request: &Request) -> Response {
    return Response.shared_file("logo.png", &app.logo)
}
```

`sync.shared` makes it from the bytes.

### Response.redirect

```api
fn redirect(status: Status, address: &str) -> Response fails str
```

Sends the browser to another address. The status is `SeeOther` after a form, or
`PermanentRedirect` if the page has moved forever. Use `percent_encode` for each part of the
address that comes from somebody else.

Never use a whole address from a visitor, also not if it starts with `/`. To a browser,
`//b.example` and `/\b.example` are both another website.

### Response.take_over

```api
fn take_over(protocol: &str, run: fn(Connection)) -> Response
```

Leaves HTTP, such as for a WebSocket: the server says that both sides speak `protocol` from now on, and then `run`
gets the connection.

```api
fn echo(_request: &Request) -> Response { return Response.take_over("echo", talk) }

fn talk(conn: Connection) {
    let mut conn = conn
    // `Ready`: there is something to read. The others: a minute of silence, or the server stops.
    while conn.wait(60000) == WakeReason.Ready {
        let mut data: [u8] = []
        let size = conn.read(&mut data, 4096, 0) else _ { return }
        if size == 0 { return }
        conn.write_all(&data, 10000) else _ { return }
    }
    conn.write_str("bye\n", 1000) else _ { return }
}
```

If the request didn't ask for this protocol, the visitor gets `426 Upgrade Required` and `run` isn't called. If
too many connections are taken over already, it is `503 Service Unavailable`, see
`ServerConfig.max_taken_connections`.

A panic in `run` ends only this visitor. If you have made more handles with `Connection.share` or
`Connection.writer`, the connection stays open until the last one is gone or calls `shutdown`.

The limits of the server don't count for the connection any more. So give each wait a time, because a visitor who
is gone doesn't always say so.

When the server stops, `wait` returns `Stopped`. What you still do then, such as waiting for the answer to a
goodbye, has to take less time than `ServerConfig.shutdown_timeout_ms`, or `listen` fails.

When the last handle is gone, the server says that no more comes, and closes the connection when the visitor has
left, at the latest after a second. So they get all that was written, also if they have sent something that nobody
has read.

While `run` waits, it keeps its task, which needs about 12 KB, and more if its functions keep much on the stack. For
many connections that are silent most of the time, use `Connection.park_with`, which needs less than 1 KB for each.

### Response.stream

```api
fn stream(kind: &str, run: fn(Connection)) -> Response
```

Sends an answer bit by bit, such as news for a browser that come when they happen. The visitor gets the start of
the response at once, and `run` writes the rest. The answer ends when `run` returns.

```api
fn ticks(_request: &Request) -> Response { return Response.stream("text/event-stream", tick) }

fn tick(conn: Connection) {
    let mut conn = conn
    // `Ready` would mean that the visitor has left, because they have nothing more to say.
    while conn.wait(1000) == WakeReason.TimedOut {
        conn.write_str("data: tick\n\n", 5000) else _ { return }
    }
}
```

Nobody knows before how long the answer is. So a visitor can't see whether it was complete or the connection broke.
Say it at the end of the content if that matters.

Limits, panics, memory, the end of the connection and the end of the server are the same as for `take_over`, and
these connections have a place in `ServerConfig.max_taken_connections` too. For a HEAD request, the visitor only
gets the start. What is in `body` of this response is never sent.

### Response.set_cookie

```api
fn set_cookie(&mut self, cookie: &Cookie) fails str
```

Gives a cookie to the browser. It fails if the cookie has a wrong character in it or if browsers would
ignore it, see `Cookie.to_text`.

### Response.error

```api
fn error(status: Status) -> Response
```

A short text with the number and name of the status, such as `404 Not Found`.

### Response.wrong_method

```api
fn wrong_method(allowed: &[Method]) -> Response
```

The error for a path that exists, but only for these methods.

### Response.keeps_open

```api
fn keeps_open(&self, request: &Request) -> bool
```

Whether the connection can be used again after this response to `request`.

### Response.to_bytes

```api
fn to_bytes(&self, request: &Request) -> [u8]
```

Returns the bytes to send as the answer to `request`.

## Match

```api
enum Match[H]
```

What a router found for a request.

| Variant | Meaning |
| :--- | :--- |
| `Route(handler: &H, params: Params)` | The handler, and the parts of the path that have a name. |
| `WrongMethod(allowed: [Method])` | The path exists, but not for this method. `Response.wrong_method` makes the answer. |
| `NotFound` | There is no route for this path. |

## Router

```api
struct Router[H]
```

Finds the handler for a request. A handler can be anything, such as a function, or an enum with the
pages of a website.

If more than one route fits, the most exact one is used, no matter which was added first. The paths are
compared part by part from the left: text goes before `:name`, and `:name` before `*rest`.

### Router.new

```api
fn new() -> Router[H]
```

Makes a router without routes.

### Router.add

```api
fn add(&mut self from handler, method: Method, path: &str, handler: H) fails str
```

Adds a route. These are the forms that a path can have:
- `/about` is only this path. `/about/` would be another one.
- `/users/:id` has one part of the path in `id`, which can't be empty.
- `/files/*path` has everything after `/files/` in `path`, which can be empty.

Never put one of these values into the name of a file without `path.join_inside`. They are decoded,
so both kinds can be `..` or `../../secret`: a visitor can write `%2F` for a `/`, also in `:id`.

A route for `Get` is also used for `Head`, if that has none itself. It is an error if there is
already a route for the same requests.

### Router.find

```api
fn find(&self, request: &Request) -> Match[H] from self
```

Finds the route for a request.

## ServerConfig

```api
struct ServerConfig
```

How a server treats its visitors. Start with `ServerConfig.standard()`, and change what should be different.
The times are in milliseconds, and one day at most.

| Field | Meaning |
| :--- | :--- |
| `limits: Limits` | How large a request can be. |
| `read_timeout_ms: int` | How long a request can take to arrive. A connection without a request is closed after the same time. |
| `write_timeout_ms: int` | How long it can take to send a response. For a large one, the time starts again and again while the visitor reads. But the system of the visitor can report in steps of up to about 400 KB what has been read. So this has to be long enough for about 500 KB. A visitor who is slower than that can be cut off in the middle of a large response. |
| `max_waiting_bytes: usize` | How many bytes can wait in the whole server: the parts of requests that have arrived, and responses whose visitors read too slowly. Above it, the server drops what belongs to those who have shown no progress. 2 seconds are enough for that if theirs has about the size of the new one, or if all who are that silent need at least as much memory as the new ones of its size. For all others it takes 10 seconds. Those who have never read go before those who have. It begins with the size that needs the most memory together, for example many large responses, and there with the longest time without progress. Less than 64 KB isn't progress. If nobody can lose something, a new request becomes a 503, and so does a new response of more than 64 KB. A smaller one that has to wait ends in the middle then.  The system reports only in steps how much has arrived. So those who read less than about 20 KB a second, or 45 KB on a Mac, can look silent for 10 seconds, and with less than about 100 KB a second for 2 seconds. Somebody who fills the memory on purpose with several sizes can still cut off such a slow download. What `Response.shared_file` sends can't be lost like that and doesn't count, because it is in memory only once. |
| `shutdown_timeout_ms: int` | How much time the visitors who are being served still have when the server has to stop. It is always at least 100 ms. |
| `max_requests_per_conn: int` | How many requests can come over one connection. 0 is for any number. |
| `max_taken_connections: int` | How many connections can be taken over at once, see `Response.take_over` and `stream`. The next visitor gets a 503, and that connection ends. 0 is for none. The ones that wait without a task count too. Each one with a task also counts for the limit of tasks, which is 16384 on many Linux computers. If they took all of them, nobody would get a normal page. |
| `handle_signals: bool` | Whether the server stops cleanly after Ctrl+C, and when the system asks the program to end. |
| `add_date_header: bool` | Whether each response gets the header `Date`, if it doesn't have it yet. |

### ServerConfig.standard

```api
fn standard() -> ServerConfig
```

60 seconds to read and to write, 1 GiB of waiting bytes, 5 seconds to shut down, any number of requests per connection, and both signals and dates turned on.

## Server

```api
struct Server
```

A server with a function for each kind of page:

```api
fn user(request: &Request) -> Response {
    return Response.text(Status.Ok, request.param("name") else "")
}

let mut server = Server.new()
try server.get("/users/:name", user)
try server.listen("127.0.0.1", 8080u16)
```

It answers with `404 Not Found` if there is no such page, and with `405 Method Not Allowed` if there is one,
but not for this method. See `Router.add` for how a path is written. If the functions need something that
they share, such as a database, use `ServerWith`.

Many requests are answered at the same time. A function that has to wait, such as for another server, doesn't
hold up the others. But only a limited number of them can wait at once, see `sync.set_task_limit`. Give each such
wait a time limit, so that it can't keep new visitors out for long.

If a function has a panic, such as for a wrong index of a list, its visitor gets `500 Internal Server Error` and
the server goes on. The message is in the error output, and when the server stops, the exit code is 1. Only a
panic while a `Mutex` is locked still ends the whole program. So use `else` for everything that can go wrong
with what a visitor sends, and let the system start the program again.

### Server.new

```api
fn new() -> Server
```

A server with the standard configuration.

### Server.with_config

```api
fn with_config(config: ServerConfig) -> Server
```

A server with your own configuration.

### Server.get

```api
fn get(&mut self, path: &str, handler: fn(&Request) -> Response) fails str
```

Adds a handler for `GET` requests to this path. It is short for `route`.

### Server.post

```api
fn post(&mut self, path: &str, handler: fn(&Request) -> Response) fails str
```

Adds a handler for `POST` requests to this path. It is short for `route`.

### Server.put

```api
fn put(&mut self, path: &str, handler: fn(&Request) -> Response) fails str
```

Adds a handler for `PUT` requests to this path. It is short for `route`.

### Server.patch

```api
fn patch(&mut self, path: &str, handler: fn(&Request) -> Response) fails str
```

Adds a handler for `PATCH` requests to this path. It is short for `route`.

### Server.delete

```api
fn delete(&mut self, path: &str, handler: fn(&Request) -> Response) fails str
```

Adds a handler for `DELETE` requests to this path. It is short for `route`.

### Server.route

```api
fn route(&mut self, method: Method, path: &str, handler: fn(&Request) -> Response) fails str
```

Adds a function for a method and a path. It fails if the path is wrong or already has one, see
`Router.add`.

### Server.not_found

```api
fn not_found(&mut self, handler: fn(&Request) -> Response)
```

Sets what answers if there is no such page. The status should still be `NotFound`.

### Server.handle

```api
fn handle(&self, request: &mut Request) -> Response
```

Answers one request without a connection, which is useful for tests. See `Request.new`. A panic isn't
caught here, so a test can't miss it.

### Server.listen

```api
fn listen(self, host: &str, port: u16) fails str
```

Answers requests until the program is asked to stop. Then it takes no new visitors, gives the others
`shutdown_timeout_ms` to finish, and returns. A task that a page has started gets this time too, such as one that
sends a mail. It fails if it can't use the port, or if this time wasn't enough.

It doesn't wait for a task that `main` has started, because that may never end. When `main` returns, the program
ends, also in the middle of such a task. So if one has to finish its work, such as a queue, wait for it:

```api
let queue = sync.spawn(|| work_on(from))
let mut server = ServerWith.new(jobs.sender)
try server.listen("127.0.0.1", 8080u16)
queue.wait()
```

Here the pages send their jobs with `jobs.sender`. After `listen`, the server and all it has are gone, so
`from.recv()` returns `none` as soon as the last job is done, and the queue can end. For a time limit, call
`sync.wait_all(5000)` instead, but that also waits for a task that never ends.

With the host `127.0.0.1`, only programs on the same computer can reach it, and with an empty one,
everybody can. Call it from `main` and not from a task, because it waits for other tasks to end.

### Server.listen_on

```api
fn listen_on(self, listener: net.TcpListener) fails str
```

Does the same as `listen` with a listener that is already there. For a test, bind the port 0, which picks
a free one, and ask `listener.port()` which one it is.

## ServerWith

```api
struct ServerWith[S]
```

A `Server` with functions that share something, such as settings or a database:

```api
struct App { greeting: str, visits: Mutex[int] }

fn hello(app: &App, request: &Request) -> Response {
    return Response.text(Status.Ok, &app.greeting)
}

let mut server = ServerWith.new(App(greeting: str("Hello"), visits: sync.mutex(0)))
try server.get("/", hello)
try server.listen("127.0.0.1", 8080u16)
```

Many functions use it at the same time, so they can only read it. Put what they change in a `Mutex`.

### ServerWith.new

```api
fn new(state: S) -> ServerWith[S]
```

A server with the standard configuration, and a value that all handlers share.

### ServerWith.with_config

```api
fn with_config(state: S, config: ServerConfig) -> ServerWith[S]
```

The same with your own configuration.

### ServerWith.get

```api
fn get(&mut self, path: &str, handler: fn(&S, &Request) -> Response) fails str
```

Adds a handler for `GET` requests to this path. It is short for `route`.

### ServerWith.post

```api
fn post(&mut self, path: &str, handler: fn(&S, &Request) -> Response) fails str
```

Adds a handler for `POST` requests to this path. It is short for `route`.

### ServerWith.put

```api
fn put(&mut self, path: &str, handler: fn(&S, &Request) -> Response) fails str
```

Adds a handler for `PUT` requests to this path. It is short for `route`.

### ServerWith.patch

```api
fn patch(&mut self, path: &str, handler: fn(&S, &Request) -> Response) fails str
```

Adds a handler for `PATCH` requests to this path. It is short for `route`.

### ServerWith.delete

```api
fn delete(&mut self, path: &str, handler: fn(&S, &Request) -> Response) fails str
```

Adds a handler for `DELETE` requests to this path. It is short for `route`.

### ServerWith.route

```api
fn route(&mut self, method: Method, path: &str, handler: fn(&S, &Request) -> Response) fails str
```

See `Server.route`.

### ServerWith.not_found

```api
fn not_found(&mut self, handler: fn(&S, &Request) -> Response)
```

See `Server.not_found`.

### ServerWith.handle

```api
fn handle(&self, request: &mut Request) -> Response
```

See `Server.handle`.

### ServerWith.listen

```api
fn listen(self, host: &str, port: u16) fails str
```

See `Server.listen`.

### ServerWith.listen_on

```api
fn listen_on(self, listener: net.TcpListener) fails str
```

See `Server.listen_on`.

## Status

```api
enum Status
```

How a request went. These are the codes that a server can end a request with.

| Variant | Meaning |
| :--- | :--- |
| `SwitchingProtocols` | 101 |
| `Ok` | 200 |
| `Created` | 201 |
| `Accepted` | 202 |
| `NoContent` | 204 |
| `PartialContent` | 206 |
| `MovedPermanently` | 301 |
| `Found` | 302 |
| `SeeOther` | 303 |
| `NotModified` | 304 |
| `TemporaryRedirect` | 307 |
| `PermanentRedirect` | 308 |
| `BadRequest` | 400 |
| `Unauthorized` | 401 |
| `PaymentRequired` | 402 |
| `Forbidden` | 403 |
| `NotFound` | 404 |
| `MethodNotAllowed` | 405 |
| `NotAcceptable` | 406 |
| `RequestTimeout` | 408 |
| `Conflict` | 409 |
| `Gone` | 410 |
| `LengthRequired` | 411 |
| `PreconditionFailed` | 412 |
| `ContentTooLarge` | 413 |
| `UriTooLong` | 414 |
| `UnsupportedMediaType` | 415 |
| `RangeNotSatisfiable` | 416 |
| `ExpectationFailed` | 417 |
| `MisdirectedRequest` | 421 |
| `UnprocessableContent` | 422 |
| `UpgradeRequired` | 426 |
| `PreconditionRequired` | 428 |
| `TooManyRequests` | 429 |
| `HeadersTooLarge` | 431 |
| `LegalReasons` | 451 |
| `InternalServerError` | 500 |
| `NotImplemented` | 501 |
| `BadGateway` | 502 |
| `ServiceUnavailable` | 503 |
| `GatewayTimeout` | 504 |
| `VersionNotSupported` | 505 |

### Status.code

```api
fn code(&self) -> int
```

Returns the number, such as 404.

### Status.reason

```api
fn reason(&self) -> &str
```

Returns the name from the HTTP standard, such as `Not Found`.

## Param

```api
struct Param
```

A name with a value, from an address, the path of a route or a cookie. A visitor can put any text in
them, such as `../../secret` or `<script>`. In an address and a path, both are decoded.

| Field | Meaning |
| :--- | :--- |
| `name: str` | The name. |
| `value: str` | The value. |

## Params

```api
struct Params
```

Values with names, from a query, a form or a path.

| Field | Meaning |
| :--- | :--- |
| `items: [Param]` | All values, in order. |

### Params.get

```api
fn get(&self, name: &str) -> &str?
```

Returns the first value with this name.

### Params.all

```api
fn all(&self, name: &str) -> [&str]
```

Returns every value with this name, such as `1` and `2` for `a` in `a=1&a=2`.
