# Building Web Apps

You can already build a complete concurrent web server — TCP sockets, M:N tasks and OS threads, channels and mutexes, HTTP/1.1 parsing with cookies and multipart forms, routing, JSON APIs, HTML templates, Markdown rendering, CSV export, path safety, disk I/O, clock, child-process execution, and embedded SQLite with FTS5 search — in Kraken today, with zero external frameworks and zero garbage collector. All 18 standard library modules are bundled straight into `kraken` via `import "std/..."`, and Kraken's own website server (`server/` + `stdlib/website/`) is built on top of them right now.

This guide walks through how the pieces fit together with runnable examples (see [Concurrency Guide](concurrency.md) for M:N task pools, `Channel[T]`, `Mutex[T]`, and `Shared[T]` patterns).

---

## The stack at a glance

All 18 standard library modules are bundled directly into `kraken` via `import "std/..."` — they work from any folder with zero setup (see [Standard Library](standard-library.md) for the full API reference). `stdlib/website/` is Kraken's own website app handler in the repository (not bundled as `"std/website"`):

| Module | What it handles |
| :--- | :--- |
| [`std/http`](standard-library.md#http) | Streaming HTTP/1.1 parser (`RequestReader`, `Limits`, `Request`, `RequestError`), response builder (`Response`, `Headers`), cookies (`Cookie`, `SameSite`), `multipart/form-data` (`Form`, `Part`, `FormLimits`), priority `Router[H]`, `parse_query`, `percent_encode`/`percent_decode`, `mime_type`, `to_bytes`/`to_text` |
| [`std/json`](standard-library.md#json) & [`std/csv`](standard-library.md#csv) | Strict RFC 8259 JSON parsing/writing and RFC 4180 CSV rows and `Table`s |
| [`std/template`](standard-library.md#template) | Strict `{{name}}` HTML templates (`Values.text` escapes untrusted input, `Values.html` inserts trusted HTML, `fill` fails on typos or unused keys) |
| [`std/markdown`](standard-library.md#markdown) & [`std/docs`](standard-library.md#docs) | Safe CommonMark rendering (`render`, `escape_html`) and `SUMMARY.md`-driven docs sites (`Docs`, `DocsPage`) |
| [`std/path`](standard-library.md#path) | Safe POSIX path joining (`path.join_inside`) to block directory traversal |
| [`std/hash`](standard-library.md#hash) & [`std/encoding`](standard-library.md#encoding) | `sha256_hex` for `ETag` caching; `hmac_sha256`, `constant_time_eq`, and `encode_base64_url` for signed tokens and IDs |
| [`std/net`](standard-library.md#net), [`std/sqlite`](standard-library.md#sqlite), [`std/sync`](standard-library.md#sync) | Non-blocking `kqueue`/`epoll` TCP listeners and streams + off-worker DNS + signal shutdown, embedded SQLite 3 with WAL mode, non-blocking `begin_write()` under M:N tasks, and FTS5 search, automatic macOS/Linux `RLIMIT_NOFILE` raise, and M:N tasks (`spawn*`, 16,384 default limit), OS threads (`spawn_os*`), `Channel[T]`, `Mutex[T]`, and `Shared[T]` |
| [`std/fs`](standard-library.md#fs), [`std/clock`](standard-library.md#clock), [`std/os`](standard-library.md#os), [`std/exec`](standard-library.md#exec) | Disk files and `real_path`, Unix timestamps and HTTP `Date` headers, CLI args/env, and sandboxed child processes with timeouts |
| `stdlib/website` | Kraken's own transport-agnostic website request handler (`Website[S]`, `Hooks[S]`), composing the modules above |

---

## 1. Parsing requests, routing, and JSON APIs

A Kraken web handler stays clean because HTTP parsing and serialization are pure byte transforms:

1. Append incoming bytes to `RequestReader.new(Limits.standard()).input` and call `.read()`.
   - Incomplete requests return `none`.
   - Bad or abusive requests fail with `RequestError` — send `err.answer()` and close the connection.
2. Dispatch the parsed `Request` through `Router[H].find(&req)`.
   - `H` can be anything — a small enum of endpoints, a function value, or a struct.
   - Exact segments always beat `:param`, which beats `*rest`, regardless of registration order.
   - `Get` routes automatically answer `Head`, and unknown methods on a real path return `Match.WrongMethod(allowed)` so you can reply with `Response.wrong_method(&allowed)`.
3. Build a `Response` (`Response.json`, `Response.text`, `Response.error`, etc.) and serialize it with `res.to_bytes(&req)`. It manages `content-length`, `connection`, `HEAD` body stripping, and `x-content-type-options: nosniff` for you.

Here is a small in-memory notes API handling `GET /notes?tag=...`, `POST /notes` (validating `content-type: application/json`), `405 Method Not Allowed`, and `404 Not Found`:

```kraken
import {
    Limits,
    Method,
    Request,
    RequestReader,
    Response,
    Router,
    Status,
    to_bytes,
    to_text,
} from "std/http"
import { Json, Member, parse } from "std/json"

enum Endpoint {
    ListNotes
    CreateNote
}

fn json_response(status: Status, members: [Member]) -> Response {
    let mut res = Response.json(status, &Json.Object(members).to_text())
    res.headers.set("cache-control", "no-store") else _ { return res }
    return res
}

fn handle(router: &Router[Endpoint], notes: &mut [str], req: &Request) -> Response {
    when router.find(req) {
        Route(endpoint, _) {
            return when endpoint {
                ListNotes {
                    let q = req.query() else { return Response.error(Status.BadRequest) }
                    let filter = q.get("tag") else ""
                    let mut items: [Json] = []
                    for i in 0..notes.len() {
                        let note = &notes[i]
                        if filter.is_empty() || note.contains(filter) {
                            items.push(Json.Str(note.copy()))
                        }
                    }
                    json_response(Status.Ok, [Member.new("notes", Json.Array(items))])
                }
                CreateNote {
                    let kind = req.headers.get("content-type") else ""
                    if kind.split(";")[0].trim().to_lower() != "application/json" {
                        return Response.error(Status.UnsupportedMediaType)
                    }
                    let text = req.text() else { return Response.error(Status.BadRequest) }
                    let doc = parse(&text) else _ { return Response.error(Status.BadRequest) }
                    let body = (doc.get("text") else { return Response.error(Status.BadRequest) }).as_str() else {
                        return Response.error(Status.BadRequest)
                    }
                    notes.push(str(body))
                    json_response(Status.Created, [Member.new("count", Json.Num(notes.len() as float))])
                }
            }
        }
        WrongMethod(allowed) { return Response.wrong_method(&allowed) }
        NotFound { return Response.error(Status.NotFound) }
    }
}

fn main() {
    let mut router = Router[Endpoint].new()
    router.add(Method.Get, "/notes", Endpoint.ListNotes) else _ { return }
    router.add(Method.Post, "/notes", Endpoint.CreateNote) else _ { return }

    let mut notes: [str] = []
    let mut reader = RequestReader.new(Limits.standard())
    let body = "{\"text\":\"ship kraken\"}"
    let requests = [
        f"POST /notes HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {body.len()}\r\n\r\n{body}",
        str("GET /notes?tag=kraken HTTP/1.1\r\nHost: localhost\r\n\r\n"),
        str("DELETE /notes HTTP/1.1\r\nHost: localhost\r\n\r\n"),
    ]

    for raw in &requests {
        for b in to_bytes(raw) { reader.input.push(b) }
        let next = reader.read() else err {
            print(err.to_text())
            return
        }
        let req = next else { return }
        let res = handle(&router, &mut notes, &req)
        let wire = to_text(&res.to_bytes(&req)) else str("")
        let lines = wire.lines()
        print(lines[0], "|", lines[lines.len() - 1])
    }
}
//> HTTP/1.1 201 Created | {"count":1}
//> HTTP/1.1 200 OK | {"notes":["ship kraken"]}
//> HTTP/1.1 405 Method Not Allowed | 405 Method Not Allowed
```

---

## 2. Safe HTML templates, Markdown, and static files

When rendering pages and serving files, four habits prevent the usual web bugs:

- **Escape everything untrusted:** put user-controlled text into templates with `Values.text` (never `Values.html`). Use `Values.html` only for trusted HTML such as output from `markdown.render`, which already escapes raw HTML tags and leaves `javascript:` links as plain text.
- **Fail fast on template typos:** `template.fill` fails if any `{{placeholder}}` has no value or any value is unused. Fill static page templates at startup so typos break immediately instead of in production.
- **Lock down file paths:** route parameters (`:id` and `*path`) are percent-decoded before your handler sees them, so `%2e%2e` or `%2F` can still turn into `../../secret`. Reject empty segments (`//`) and dotfiles (`.env`, `.DS_Store`), then always validate with `path.join_inside` before reading a file.
- **Set `Content-Type` and `ETag` cleanly:** `Response.file(name, bytes)` picks the right MIME type via `mime_type(name)` and adds `x-content-type-options: nosniff` (add `Content-Disposition: attachment` for user uploads). Hashing file bytes with `sha256_hex` gives you a deterministic `ETag` for `304 Not Modified` responses.

```kraken
import render from "std/markdown"
import { Values, fill } from "std/template"

fn main() {
    let mut values = Values.new()
    values.text("title", "Release <0.1>")
    values.html("body", render("Built in *pure* Kraken. <script>alert(1)</script>").html.trim())

    let page = fill("<h1>{{title}}</h1>\n{{body}}", &values) else err {
        print(err)
        return
    }
    print(page)
}
//> <h1>Release &lt;0.1&gt;</h1>
//> <p>Built in <em>pure</em> Kraken. &lt;script&gt;alert(1)&lt;/script&gt;</p>
```

And for static assets with `path.join_inside`, `Response.file` (which sets `mime_type` and `nosniff`), and `sha256_hex` `ETag` caching:

```kraken
import sha256_hex from "std/hash"
import { Limits, Method, Request, RequestReader, Response, Router, Status, to_bytes, to_text } from "std/http"
import "std/path"

fn serve_asset(files: &[str: str], req: &Request, rel: &str) -> Response {
    for part in rel.split("/") {
        if part.is_empty() || part.starts_with(".") { return Response.error(Status.NotFound) }
    }
    let safe = path.join_inside("public", rel) else { return Response.error(Status.NotFound) }
    let text = files.get(&safe) else { return Response.error(Status.NotFound) }

    let bytes = to_bytes(text)
    let etag = f"\"{sha256_hex(&bytes)}\""
    let mut res = (req.headers.get("if-none-match") else "") == &etag ?
        Response.new(Status.NotModified) :
        Response.file(&safe, bytes)
    res.headers.set("etag", &etag) else _ { return res }
    return res
}

fn main() {
    let files = [
        str("public/css/site.css"): str("body { margin: 0; }"),
        str("secret.txt"): str("do not serve"),
    ]
    let mut router = Router[str].new()
    router.add(Method.Get, "/assets/*filepath", str("assets")) else _ { return }

    let mut reader = RequestReader.new(Limits.standard())
    reader.input = to_bytes("GET /assets/css/site.css HTTP/1.1\r\nHost: localhost\r\n\r\n")
    let req1 = (reader.read() else _ { return }) else { return }
    let res1 = when router.find(&req1) {
        Route(_, params) { serve_asset(&files, &req1, params.get("filepath") else "") }
        _ { Response.error(Status.NotFound) }
    }
    let tag = str(res1.headers.get("etag") else "")
    print("first:", res1.status.code(), res1.headers.get("content-type") else "")

    // Repeat with If-None-Match -> 304, then attempt traversal -> 404
    let checks = [
        f"GET /assets/css/site.css HTTP/1.1\r\nHost: localhost\r\nIf-None-Match: {tag}\r\n\r\n",
        str("GET /assets/%2e%2e/secret.txt HTTP/1.1\r\nHost: localhost\r\n\r\n"),
    ]
    for raw in &checks {
        for b in to_bytes(raw) { reader.input.push(b) }
        let req = (reader.read() else _ { return }) else { return }
        let res = when router.find(&req) {
            Route(_, params) { serve_asset(&files, &req, params.get("filepath") else "") }
            _ { Response.error(Status.NotFound) }
        }
        if res.body.is_empty() {
            print("check:", res.status.code())
        } else {
            print("check:", res.status.code(), (to_text(&res.body) else str("")).trim())
        }
    }
}
//> first: 200 text/css; charset=utf-8
//> check: 304
//> check: 404 404 Not Found
```

---

## 3. How `stdlib/website/` composes Kraken's own site

Kraken's own website core lives in `stdlib/website/` (`website.kr`, `hooks.kr`, `api.kr`, `files.kr`, `pages.kr`). It is a real, working blueprint for structuring a Kraken web app today.

### Injecting side effects through `Hooks[S]`

Rather than hardcoding filesystem, subprocess, database, or clock calls inside HTTP handlers, `Website[S]` takes a `Hooks[S]` struct of function values plus a caller-owned `state: &mut S`:

- `read_file(state, path) -> [u8]?` — reads static assets and templates (never receives `..`, since `Website` runs `path.join_inside` first).
- `run(state, program, visitor) -> Ran fails Trouble` — compiles and runs playground code in a sandbox.
- `format(state, program, visitor) -> Formatted fails Trouble` — runs `kraken fmt` on playground code.
- `search(state, words, visitor) -> [Found] fails Trouble` — searches the docs index.
- `save(state, snippet, visitor) -> str fails Trouble` and `load(state, id) -> Snippet? fails Trouble` — stores and fetches temporary shared playground snippets.
- `now(state) -> int` — Unix timestamp in seconds, used to enforce snippet expiry (`ttl` defaults to 3 hours, capped at 24 hours).

Keeping side effects behind `Hooks[S]` means the entire router, docs renderer, validation, caching, and security-header logic runs and fuzz-tests cleanly in memory today, and drops straight onto real OS/SQLite/socket hooks once they are wired in.

### What `Website` does for you automatically

- **Pre-builds every page at boot (`Website.new`):** reads `site/index.html`, `site/playground.html`, `docs/SUMMARY.md`, `site/templates/docs.html`, and every Markdown doc page up front, running `Docs.read`, `docs.render`, and `template.fill`, and pre-computing SHA-256 `ETag`s. Missing files or template typos fail at startup.
- **Routes both pages and APIs:** serves `/`, `/playground`, `/docs/:page` (with redirects from `/docs`, `/docs/`, `/playground/`, and `/docs/tour` -> `tour.html`), allow-listed asset folders (`css`, `js`, `fonts`, `img`, `examples` — keeping `site/templates/` and `site/README.md` private), `POST /api/run`, `POST /api/fmt`, `POST /api/share`, `GET /api/share/:id`, and `GET /search?q=...`.
- **Hardens every response (`Website.handle`):** requires `content-type: application/json` on `POST /api/*`, limits playground code to 64 KiB and 5,000 lines with simple `*.kr` filenames, filters search results through `self.docs.find` so links can never leave the site, and sets `Content-Security-Policy`, `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY`, and `Referrer-Policy: same-origin` on every reply.

Here is how a server wires its own `State` and `Hooks[State]` into `Website.new` and `Website.handle` (see `stdlib/test_website.kr` for the full end-to-end test suite):

```kraken stdlib
import { Request, Response, to_bytes } from "http"
import { Formatted, Found, Hooks, Outcome, Program, Ran, Snippet, Trouble, Website } from "website"

struct AppState {
    files: [str: str]
    snippets: [str: Snippet]
    next_id: int
    now: int
}

fn read_stored(state: &mut AppState, name: &str) -> [u8]? {
    let text = state.files.get(name) else { return none }
    return to_bytes(text)
}

fn run_sandbox(_state: &mut AppState, _program: &Program, _visitor: &str) -> Ran fails Trouble {
    return Ran(outcome: Outcome.Finished, output: str(""), error: str(""), cut: false)
}

fn fmt_code(_state: &mut AppState, program: &Program, _visitor: &str) -> Formatted fails Trouble {
    return Formatted.Code(program.code.copy())
}

fn search_docs(_state: &mut AppState, _words: &str, _visitor: &str) -> [Found] fails Trouble {
    return []
}

fn save_snippet(state: &mut AppState, snippet: &Snippet, _visitor: &str) -> str fails Trouble {
    state.next_id += 1
    let id = f"snip-{state.next_id}"
    state.snippets[id.copy()] = snippet.copy()
    return id
}

fn load_snippet(state: &mut AppState, id: &str) -> Snippet? fails Trouble {
    let found = state.snippets.get(id) else { return none }
    return found.copy()
}

fn clock_now(state: &mut AppState) -> int { return state.now }

fn start_website(state: &mut AppState, github: &str) -> Website[AppState] fails str {
    let hooks = Hooks(
        read_file: read_stored,
        run: run_sandbox,
        format: fmt_code,
        search: search_docs,
        save: save_snippet,
        load: load_snippet,
        now: clock_now,
    )
    return try Website.new(hooks, state, github)
}

fn answer(site: &Website[AppState], state: &mut AppState, req: &Request, ip: &str) -> Response {
    return site.handle(state, req, ip)
}
```

---

## 4. Building, running, and deploying on Pier (`server/`)

The repository includes `server/`, the complete pure-Kraken HTTP/1.1 server that powers Kraken's own website, pre-rendered docs, SQLite FTS5 search, and live Playground (`Run`, `Format`, and expiring `Share` links):

- **Pre-rendered pages & caching:** loads `site/index.html`, `site/playground.html`, and every chapter in `docs/SUMMARY.md` at startup with `ETag` / `If-None-Match` `304` responses and strict security headers (`CSP`, `nosniff`, `DENY`, `same-origin`).
- **SQLite 3.55 + FTS5 search:** indexes every docs chapter section-by-section into an SQLite FTS5 virtual table at startup and serves ranked results at `GET /search?q=...`.
- **Expiring Playground shares:** stores temporary snippets (`POST /api/share`, `GET /api/share/:id`) in SQLite with 128-bit base64url IDs, 60 s–24 h TTL (default 3 hours), and automatic expiry cleanup.
- **Sandboxed Playground execution:** runs `POST /api/run` and `POST /api/fmt` via `std/exec` + `std/fs` with strict body limits (64 KiB / 5,000 lines), timeouts, temp-directory cleanup, and optional Linux `docker/sandbox/sandbox` isolation (`KRAKEN_SANDBOX`).
- **Health check & graceful shutdown:** answers `GET /health` with `200 {"ok": true}` and handles `SIGTERM`/`SIGINT` cleanly via `std/net.stop_on_signals()`.

### Build and run locally

From the repository root (where `site/` and `docs/` live):

```sh
kraken build --release server/main.kr -o kraken-site
KRAKEN_BIN=./target/release/kraken ./kraken-site
```

Then open `http://127.0.0.1:8080`. Run the server's built-in tests, formatter check, and linter with:

```sh
kraken test server/
kraken fmt --check server/
kraken lint server/
```

### Configuration

Every setting can be passed via environment variable or CLI flag:

| Environment Variable | CLI Flag | Default | Purpose |
| :--- | :--- | :--- | :--- |
| `KRAKEN_HOST` | `--host` | `127.0.0.1` | Bind address (set `0.0.0.0` in containers) |
| `KRAKEN_PORT` or `PORT` | `--port` | `8080` | Listening TCP port (`PORT` is set automatically by Pier) |
| `KRAKEN_SITE_DIR` | `--site-dir` | `site` | Path to static site files and templates |
| `KRAKEN_DOCS_DIR` | `--docs-dir` | `docs` | Path to `SUMMARY.md` and Markdown chapters |
| `KRAKEN_DB_PATH` | `--db` | `kraken-site.db` | SQLite database file (or `:memory:`) |
| `KRAKEN_BIN` | `--kraken-bin` | `kraken` | Path to the `kraken` compiler binary |
| `KRAKEN_SANDBOX` | `--sandbox` | *(empty)* | Optional path to compiled `docker/sandbox/sandbox` binary |
| `KRAKEN_GITHUB` | `--github` | `https://github.com/kraken-lang/kraken` | URL substituted for `{{github}}` |

### Deploying on Pier

Pier sets `PORT` automatically and checks `GET /health` to verify readiness. In a Pier container, bind to `0.0.0.0`, point `KRAKEN_DB_PATH` at persistent storage, and enable the Linux sandbox binary from `docker/sandbox/`:

```sh
KRAKEN_HOST=0.0.0.0 \
KRAKEN_DB_PATH=/data/kraken-site.db \
KRAKEN_BIN=/usr/local/bin/kraken \
KRAKEN_SANDBOX=/usr/local/bin/sandbox \
./kraken-site
```

Because `server/` calls `std/net.stop_on_signals()`, Pier's `SIGTERM` during redeploys stops accepting new connections, finishes in-flight requests cleanly, and exits without dropping active responses.

---

## What is live today vs what plugs in next

Here is the honest split right now (see [Status, Proofs, and Roadmap](status-and-roadmap.md) for the full scorecard):

- **Live today:** all 18 bundled `"std/..."` modules (`std/http` including cookies and multipart forms, `std/json`, `std/csv`, `std/markdown`, `std/template`, `std/docs`, `std/toml`, `std/encoding`, `std/hash`, `std/path`, `std/collections`, plus runtime-backed `std/os`, `std/clock`, `std/fs`, `std/exec`, `std/net`, `std/sqlite`, and `std/sync`), the edge-triggered `kqueue`/`epoll` I/O reactor, non-blocking DNS and SQLite `begin_write()` write-wait, the 16,384 default M:N task limit, automatic macOS/Linux `RLIMIT_NOFILE` raise for `net` and `sqlite`, Kraken's website handler (`stdlib/website`), the static `site/` frontend, and the complete pure-Kraken website, SQLite FTS5 search, and playground server in `server/` (`kraken build --release server/main.kr -o kraken-site`, `kraken test server/`, `GET /health`, graceful `SIGTERM`/`SIGINT` shutdown, optional Linux `docker/sandbox/` isolation, ready to deploy on Pier).
- **Plugging in next:** `select` language syntax on top of the merged `kr_select` runtime primitive.
