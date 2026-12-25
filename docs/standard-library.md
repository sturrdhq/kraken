# Standard Library

Kraken ships **18 bundled standard library modules** embedded directly inside the `kraken` binary:

- **11 pure-Kraken modules:** **`std/collections`**, **`std/path`**, **`std/json`**, **`std/markdown`**, **`std/http`**, **`std/encoding`**, **`std/hash`**, **`std/template`**, **`std/docs`**, **`std/toml`**, and **`std/csv`**.
- **7 C-runtime-backed system modules:** **`std/os`**, **`std/clock`**, **`std/fs`**, **`std/exec`**, **`std/net`**, **`std/sqlite`**, and **`std/sync`**. Runtime headers are emitted only for the modules you actually import (and `std/sqlite` caches its compiled `sqlite3.o` object for fast rebuilds), so programs that don't use them pay zero compile-time or binary-size overhead.

Import any of them from any folder with zero setup or manual copying (for example `import { Set, BTreeMap, sort } from "std/collections"`, `import "std/fs"`, `import "std/net"`, `import "std/sqlite"`, or `import "std/sync"`). They work across `kraken run`, `build`, `check`, `test`, `lint`, and `lsp`, and local files with the same name (like your own `path.kr`) coexist cleanly alongside `"std/path"`.

---

## `collections`

### `sort`, `sort_by`, `is_sorted`, and `binary_search`

`sort` is an in-place pattern-defeating quicksort (PDQSort) with small-array sorting networks, insertion sort, and heapsort fallback, giving guaranteed O(n log n) worst-case steps and fast paths for sorted or repeated inputs. For primitive integer and IEEE-754 float lists (`i8`, `u8`, `i16`, `u16`, `i32`, `u32`, `i64`, `u64`, `isize`, `usize`, `f32`, `f64`) with at least 256 elements (or at least 256 non-`nan` float elements), the compiler automatically accelerates `std/collections::sort` with an O(n) radix sort in **bounded O(1) memory (`<= 512 KB` scratch via in-place IPS2Ra MSD** for large 32/64-bit integers and floats, with 0 bytes heap scratch for `i8`/`u8` and floats transformed in place without an O(n) buffer), while keeping identical PDQSort semantics (including placing `nan` floats at the end). Shorter lists and non-primitive types (`str`, `&str`, `char`) run the in-place PDQSort with zero scratch allocation:

```kraken
import { sort, is_sorted, binary_search } from "std/collections"

fn main() {
    let mut names = [str("Grace"), str("Ada"), str("Alan")]
    sort(&mut names)

    let pos = binary_search(&names, &str("Alan")) else 999
    print(is_sorted(&names), names[0], names[1], names[2], pos)
}
//> true Ada Alan Grace 1
```

Need a custom order (or sorting a struct)? Use `sort_by(&mut list, before)`, where `before(a, b)` returns `true` when `a` belongs before `b`. It uses a stable O(n log n) merge sort, so tied elements keep their original relative order:

```kraken
import sort_by from "std/collections"

struct Person {
    name: str
    age: int
}

fn older(a: &Person, b: &Person) -> bool {
    return a.age > b.age
}

fn main() {
    let mut people = [
        Person(name: str("Ada"), age: 36),
        Person(name: str("Grace"), age: 85),
        Person(name: str("Ken"), age: 85),
    ]
    sort_by(&mut people, older)
    print(people[0].name, people[1].name, people[2].name)
}
//> Grace Ken Ada
```

---

### `Set[T]`

A hash set storing unique values of any map-key type (integers, `bool`, `char`, `str`, `&str`) with O(1) average insert, remove, and lookup.

- Loop lazily with `for x in set.iter()`. Order is randomized per run, just like hash maps.
- `a == b` compares by contents regardless of order (and `same_as` is an alias for `==`).

```kraken
import Set from "std/collections"

fn main() {
    let a = Set.of(&[3, 1, 3, 2])
    let mut b = Set.of(&[2, 4])
    b.insert(5)

    let both = a.intersection(&b)
    let all = a.union(&b)
    let only_a = a.difference(&b)

    let mut sum = 0
    for x in a.iter() { sum += x }

    print(a.len(), both.contains(&2), all.len(), only_a.len(), sum)
    print(both.is_subset(&a), a == Set.of(&[1, 2, 3]))
}
//> 3 true 5 2 6
//> true true
```

Full API: `Set.new()`, `Set.of(&[T])`, `.len()`, `.is_empty()`, `.contains(&T)`, `.iter()`, `.insert(T) -> bool`, `.remove(&T) -> bool`, `.clear()`, `.union(&Set[T])`, `.intersection(&Set[T])`, `.difference(&Set[T])`, `.is_subset(&Set[T])`, `.same_as(&Set[T])`.

---

### `Deque[T]`

A ring-buffer double-ended queue with O(1) amortized push and pop at both ends.

- Loop lazily from front to back with `for x in q.iter()` (returns a `DequeIter[T]`).
- `a == b` compares logical elements in order, regardless of internal ring-buffer offset.

```kraken
import Deque from "std/collections"

fn main() {
    let mut q = Deque[str].new()
    q.push_back(str("second"))
    q.push_front(str("first"))
    q.push_back(str("third"))

    for item in q.iter() {
        print(item)
    }

    let head = q.pop_front() else str("empty")
    let tail = q.pop_back() else str("empty")

    let mut expected = Deque[str].new()
    expected.push_back(str("second"))
    print(head, tail, q == expected)
}
//> first
//> second
//> third
//> first third true
```

Full API: `Deque.new()`, `.len()`, `.is_empty()`, `.push_front(T)`, `.push_back(T)`, `.pop_front() -> T?`, `.pop_back() -> T?`, `.front() -> &T?`, `.back() -> &T?`, `.get(usize) -> &T?`, `.front_mut() -> &mut T?`, `.back_mut() -> &mut T?`, `.get_mut(usize) -> &mut T?`, `.iter() -> DequeIter[T]`, `.clear()`.

---

### `Pool[T]`, `Handle`, and `PoolEntry[T]`

A generational slot pool stored in one contiguous list. `insert` hands back a `Handle` (index + generation counter). Because handles are plain values — not borrows — objects inside a `Pool` can reference each other freely (great for graphs, game entities, and caches), and stale handles return `none` after removal even if the slot is reused.

Loop lazily over live entries with `for e in pool.iter()` — each `PoolEntry[T]` gives you `e.handle` and `e.value` (in no guaranteed order):

```kraken
import Pool from "std/collections"

fn main() {
    let mut pool = Pool[str].new()
    let h1 = pool.insert(str("alpha"))
    let h2 = pool.insert(str("beta"))

    pool.remove(&h1)
    let h3 = pool.insert(str("gamma"))   // reuses h1's slot with a bumped generation

    print(pool.get(&h1) else "stale")
    print(pool.get(&h2) else "stale")
    print(pool.get(&h3) else "stale")

    let mut live = 0
    for e in pool.iter() {
        if pool.contains(&e.handle) { live += 1 }
    }
    print("live:", live)
}
//> stale
//> beta
//> gamma
//> live: 2
```

Full API: `Pool.new()`, `.len()`, `.is_empty()`, `.insert(T) -> Handle`, `.contains(&Handle) -> bool`, `.get(&Handle) -> &T?`, `.get_mut(&Handle) -> &mut T?`, `.remove(&Handle) -> T?`, `.iter() -> PoolIter[T]`, `.clear()`. Keep handles paired with the pool that created them.

---

### `BTreeMap[K, V]` and `Entry[K, V]`

An ordered map keeping keys sorted from small to large in O(log n) time — use this instead of `[K: V]` whenever you want sorted iteration, min/max, or range queries. Works with any key type that supports `<` (numbers, `char`, `str`, `&str`).

- `map.iter()` and `map.range_iter(low, high)` iterate lazily one `Entry[K, V]` at a time without allocating a list (`entries()` and `range(low, high)` collect the same entries into a `[Entry[K, V]]`).
- `a == b` compares logical keys and values in order, regardless of internal tree layout.

```kraken
import BTreeMap from "std/collections"

fn main() {
    let mut ages = BTreeMap[str, int].new()
    ages.insert(str("Grace"), 85)
    ages.insert(str("Ada"), 36)
    ages.insert(str("Alan"), 41)

    for e in ages.iter() {
        print(e.key, e.value)
    }

    let low = str("Ada")
    let high = str("Grace")
    let mut in_range = 0
    for _ in ages.range_iter(&low, &high) { in_range += 1 }

    let mut same = BTreeMap[str, int].new()
    same.insert(str("Alan"), 41)
    same.insert(str("Ada"), 36)
    same.insert(str("Grace"), 85)
    print("range:", in_range, "equal:", ages == same)
}
//> Ada 36
//> Alan 41
//> Grace 85
//> range: 2 equal: true
```

Full API: `BTreeMap.new()`, `.len()`, `.is_empty()`, `.contains(&K)`, `.get(&K) -> &V?`, `.get_mut(&K) -> &mut V?`, `.insert(K, V) -> V?`, `.remove(&K) -> V?`, `.clear()`, `.min() -> Entry[K, V]?`, `.max() -> Entry[K, V]?`, `.iter() -> BTreeIter[K, V]`, `.range_iter(&K?, &K?) -> BTreeIter[K, V]`, `.entries() -> [Entry[K, V]]`, `.range(&K?, &K?) -> [Entry[K, V]]`.

---

## `path`

Pure string-based POSIX path manipulation (`/` separators, touches no filesystem):

| Function | What it returns |
| :--- | :--- |
| `path.is_absolute(p: &str) -> bool` | `true` if `p` starts with `/` |
| `path.join(folder: &str, p: &str) -> str` | Joins `folder` and `p` with a single `/` (strips leading `/` on `p`, but still allows `..`) |
| `path.join_inside(folder: &str, p: &str) -> str?` | Safe join for untrusted paths (like HTTP request paths): returns `none` if `p` starts with `/`, escapes `folder` via `..`, or contains a NUL byte |
| `path.clean(p: &str) -> str` | Shortest equivalent path without `.`, `//`, trailing `/`, or collapsible `..` |
| `path.basename(p: &str) -> &str` | Final component (`c.txt` for `a/b/c.txt`, `/` for `/`, `.` for `""`) |
| `path.dirname(p: &str) -> &str` | Parent path (`a/b` for `a/b/c.txt`, `.` if none, `/` for `/a`) |
| `path.extension(p: &str) -> &str?` | Text after the last dot in the basename (`gz` for `a.tar.gz`, `none` for `.profile`) |
| `path.stem(p: &str) -> &str` | Basename without its extension (`a.tar` for `docs/a.tar.gz`) |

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

> **Security note on `join_inside`:** Decode URL escapes (like `%2e%2e`) *before* calling `join_inside`, and keep in mind that `path` only inspects strings — a symlink inside `folder` can still point outside it on disk.

---

## `json`

Strict RFC 8259 JSON parser and iterative writer — no comments, no trailing commas, and built-in guards against abusive input (refuses nesting past 128 levels, `f64` overflow like `1e999`, and lone UTF-16 surrogates like `\ud800`).

### `Json`, `Member`, `parse`, and `ParseError`

- **`parse(text: &str) -> Json fails ParseError`** parses a whole JSON value and reports 1-based `line`, `column`, and `message` on failure (`err.to_text()`).
- **`Json` variants:** `Null`, `Bool(value: bool)`, `Num(value: float)`, `Str(text: str)`, `Array(items: [Json])`, `Object(members: [Member])`.
- **`Member`:** `Member(name: str, value: Json)` or `Member.new(name: &str, value: Json)`. Objects keep insertion order (and `==` compares that order too).
- **Numbers:** stored as `float` (`f64`, like JavaScript). `.as_int()` returns `int?` only for exact whole numbers in `-9007199254740991..=9007199254740991` (send larger IDs as strings). When serializing, `nan` and `inf` become `null`.
- **Stack-safe serialization:** `.to_text()` (compact single line) and `.to_pretty()` (2-space indented) run iteratively, so deeply nested values won't overflow the stack.

```kraken
import { Json, Member, parse } from "std/json"

fn main() {
    let raw = "{\"name\": \"Ada\", \"langs\": [\"Kraken\", \"Rust\"], \"age\": 36}"
    let doc = parse(raw) else err {
        print(err.to_text())
        return
    }

    let name = (doc.get("name") else { return }).as_str() else "unknown"
    let age = (doc.get("age") else { return }).as_int() else 0
    let langs = doc.get("langs") else { return }
    let first = (langs.at(0) else { return }).as_str() else ""
    print(name, age, first)

    // Building and serializing JSON
    let payload = Json.Object([
        Member.new("ok", Json.Bool(true)),
        Member.new("count", Json.Num(2.0)),
    ])
    print(payload.to_text())

    // Parse errors include 1-based line and column
    let _ = parse("{\"bad\": ]}") else err {
        print(err.to_text())
        return
    }
}
//> Ada 36 Kraken
//> {"ok":true,"count":2}
//> line 1, column 9: expected a value
```

Full `Json` API: `.is_null() -> bool`, `.as_bool() -> bool?`, `.as_num() -> float?`, `.as_int() -> int?`, `.as_str() -> &str?`, `.as_array() -> &[Json]?`, `.as_object() -> &[Member]?`, `.at(usize) -> &Json?`, `.get(&str) -> &Json?` (returns the last matching key if repeated), `.to_text() -> str`, `.to_pretty() -> str`.

---

## `markdown`

Pure-Kraken CommonMark renderer with GitHub-style tables and automatic heading slugs — built to power Kraken's own docs site and safe to run on untrusted user text.

- **`render(text: &str) -> Page`** turns Markdown into a `Page(html: str, headings: [Heading])`. Supports headings, paragraphs, emphasis/bold, code spans and fenced/indented code blocks, inline and reference links (`[text][name]`), images, lists, blockquotes, horizontal rules, and GitHub tables.
- **`Heading`** holds `level: int` (`1`–`6`), `text: str` (plain text with tags stripped), and `slug: str` (unique GitHub-style ID like `getting-started`, deduplicated with `-1`, `-2`, ...).
- **`escape_html(text: &str) -> str`** escapes `&`, `<`, `>`, `"`, and `'` (and replaces NUL bytes with `\u{fffd}`) for safe insertion between tags or inside attributes — use it when rendering `h.text` into a table of contents.
- **Safe by default:** raw HTML in Markdown input is escaped and shown as plain text, and unsafe link schemes (like `javascript:`) stay plain text instead of becoming clickable links.

```kraken
import { escape_html, render } from "std/markdown"

fn main() {
    let md = "# Getting Started\n\nA *fast* language. <b>not raw html</b> and [nope](javascript:alert(1)).\n\n## Install & Run\n"
    let page = render(md)

    print(page.html.trim())
    for h in &page.headings {
        print(f"h{h.level}: {h.slug} -> {escape_html(&h.text)}")
    }
}
//> <h1 id="getting-started">Getting Started</h1>
//> <p>A <em>fast</em> language. &lt;b&gt;not raw html&lt;/b&gt; and [nope](javascript:alert(1)).</p>
//> <h2 id="install--run">Install &amp; Run</h2>
//> h1: getting-started -> Getting Started
//> h2: install--run -> Install &amp; Run
```

---

## `http`

A pure-Kraken HTTP/1.1 protocol library: strict streaming request parser, response builder/serializer, priority router, headers, URL/query helpers, and MIME lookup. It stays completely transport-agnostic — feed it raw bytes from any socket or buffer, get parsed `Request`s out, and serialize `Response`s back to `[u8]`.

### Reading requests (`RequestReader`, `Limits`, `Request`, `RequestError`)

- **`RequestReader.new(limits: Limits)`** reads one or more HTTP/1.1 (or HTTP/1.0) requests off a connection. Append incoming bytes to its public `input: [u8]` buffer and call `.read() -> Request? fails RequestError`:
  - Returns `none` while a request is still incomplete (call `.has_started()` to distinguish a cut-off request from an idle keep-alive connection, and `.go_ahead() -> &str?` to get `"HTTP/1.1 100 Continue\r\n\r\n"` once if the client sent `Expect: 100-continue`).
  - Returns a complete `Request` once headers and body (fixed `Content-Length` or `Transfer-Encoding: chunked`) have arrived. After a non-keep-alive request, further `.read()` calls return `none` and ignore extra bytes.
  - Fails with `RequestError(status, message)` on malformed or abusive input, repeating the same error if called again. Send `err.answer()` (a plain status response with `connection: close` that hides the internal `message`) and close the connection — log `err.to_text()` server-side instead.
- **Strict against request smuggling:** requires `\r\n` line endings, rejects spaces before `:`, multiline headers, missing/duplicate `Host` on HTTP/1.1, duplicate `Content-Length`, and `Content-Length` combined with `Transfer-Encoding: chunked`.
- **`Limits.standard()`** caps sizes at 8 KiB for the request line (`request_line`), 32 KiB total headers (`headers`), 100 headers (`header_count`), and 1 MiB body (`body`). Override any field with your own `Limits(...)`.
- **`Request`** exposes `method: Method`, `path: str` (decoded path without `?query`, starting with `/` except `OPTIONS *`), `raw_path: str`, `raw_query: str`, `headers: Headers`, `body: [u8]`, and `keep_alive: bool`, plus `.query() -> Params?` and `.text() -> str?` (strict UTF-8).

### Building responses (`Response`, `Headers`, `Method`, `Status`)

- **`Response`** has `status: Status`, `headers: Headers`, `body: [u8]`, and `close: bool` (set `close = true` to close the connection even when `request.keep_alive` is `true`).
- **Constructors:**
  - `Response.new(status)` — empty response.
  - `Response.text(status, body)`, `Response.html(status, body)`, `Response.json(status, body)` — set `content-type` and `x-content-type-options: nosniff`. Escape any untrusted text with `markdown.escape_html` before putting it in HTML.
  - `Response.file(name, content)` — `200 OK` with `mime_type(name)` and `nosniff`. For user-uploaded files, also set `Content-Disposition: attachment` so browsers download them instead of executing scripts or SVGs.
  - `Response.redirect(status, address) -> Response fails str` — requires a 301–308 status (excluding 304) and a non-empty ASCII address with no spaces or control characters. Never pass a raw visitor URL (browsers treat `//evil.example` and `/\evil.example` as external sites) — `percent_encode` any user-supplied parts.
  - `Response.error(status)` — plain `"{code} {reason}\n"` body.
  - `Response.wrong_method(allowed: &[Method])` — `405 Method Not Allowed` with an `allow` header.
- **Wire serialization:** `.keeps_open(&request) -> bool` tells your server whether to keep the socket open; `.to_bytes(&request) -> [u8]` writes HTTP/1.1 bytes, manages `content-length` (omitted on `NoContent`/`NotModified`) and `connection`, strips the body on `HEAD`, and ignores manual `content-length`/`transfer-encoding`/`connection` headers in `headers`. Add `Date` yourself if needed.
- **`Headers`** stores names in lowercase while preserving insertion order: `Headers.new()`, `.get(&str) -> &str?` (first match, case-insensitive), `.all(&str) -> [&str]`, `.list() -> &[Header]` (each `Header` has `name: str` and `value: str`), `.add(name, value) fails str`, `.set(name, value) fails str`, `.remove(name)`. `add`/`set` trim spaces/tabs and reject invalid header names or CR/LF/control bytes to stop header injection.
- **`Method`** variants: `Get`, `Head`, `Post`, `Put`, `Patch`, `Delete`, `Options` (with `Method.parse(&str) -> Method?` and `.to_text() -> &str`).
- **`Status`** covers 41 standard status codes (`Ok`, `Created`, `NoContent`, `SeeOther`, `PermanentRedirect`, `BadRequest`, `NotFound`, `MethodNotAllowed`, `ContentTooLarge`, `UriTooLong`, `TooManyRequests`, `HeadersTooLarge`, `InternalServerError`, and more), with `.code() -> int` and `.reason() -> &str`.

```kraken
import { Limits, RequestReader, Response, Status, to_bytes, to_text } from "std/http"

fn main() {
    let mut reader = RequestReader.new(Limits.standard())
    reader.input = to_bytes(
        "POST /echo?tag=v1 HTTP/1.1\r\nHost: localhost\r\nContent-Length: 5\r\n\r\nhello",
    )

    let next = reader.read() else err {
        print(err.to_text())
        return
    }
    let req = next else { return }

    let q = req.query() else { return }
    print(req.method.to_text(), req.path, q.get("tag") else "", req.text() else str(""))

    let mut res = Response.json(Status.Ok, "{\"ok\":true}")
    res.headers.set("x-demo", "1") else _ { return }
    let wire = to_text(&res.to_bytes(&req)) else str("")
    let lines = wire.lines()
    print(lines[0], res.keeps_open(&req), lines[lines.len() - 1])

    // Bad input fails with a RequestError you can log and answer safely
    let mut bad = RequestReader.new(Limits.standard())
    bad.input = to_bytes("GET / HTTP/1.1\r\n\r\n")
    let _ = bad.read() else err {
        print(err.to_text())
        let reply = to_text(&err.answer()) else str("")
        print(reply.lines()[0])
        return
    }
}
//> POST /echo v1 hello
//> HTTP/1.1 200 OK true {"ok":true}
//> 400 Bad Request: `Host` is missing
//> HTTP/1.1 400 Bad Request
```

### Routing, query params, URL encoding, and MIME types

- **`Router[H]`** maps `(Method, path)` to any handler value `H` (a function value, an enum of pages, a string tag, anything):
  - `Router.new()` and `.add(method, path, handler) fails str`.
  - Route syntax: exact paths (`/about` — note `/about/` is a separate path), single non-empty params (`/users/:id`), and trailing catch-alls (`/files/*path`, which may be empty).
  - **Specificity beats insertion order:** compared left-to-right per segment, literal text wins over `:param`, and `:param` wins over `*rest`. `Get` routes automatically answer `Head` unless you register a `Head` route separately. Duplicate or malformed patterns fail with `str`.
  - `.find(&request) -> Match[H]` splits `raw_path` on `/` *before* percent-decoding (so `%2F` stays inside a single `:param`) and returns `Match.Route(handler, params)`, `Match.WrongMethod(allowed)`, or `Match.NotFound`.
- **`Params`** holds `items: [Param]` (`Param(name, value)`) with `.get(&str) -> &str?` and `.all(&str) -> [&str]`.
- **URL, MIME, and byte helpers:** `parse_query(&str) -> Params?` (decodes `+` as space, caps at 1,000 items), `percent_decode(&str) -> str?` (`none` on malformed `%`, invalid UTF-8, or `\0` — never decode twice), `percent_encode(&str) -> str`, `mime_type(&str) -> &str` (extension lookup, falls back to `application/octet-stream`), `to_bytes(&str) -> [u8]`, and `to_text(&[u8]) -> str?`.

> **Security warning — validate route params and queries before touching files:** Route parameters (`:id` and `*path`) and query string values are already percent-decoded when you read them, so any of them — even a single `:id` segment if a visitor sends `%2F` — can contain `..`, `../../secret`, or slashes. Always run them through `path.join_inside` before opening a file on disk.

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
                        let safe = path.join_inside("public", rel) else str("blocked")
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
    print(q.get("q") else "", q.all("tag").len(), encoded, percent_decode(&encoded) else str(""))
}
//> asset: public/css/site.css text/css; charset=utf-8
//> asset: blocked application/octet-stream
//> wrong method: 405 GET, HEAD
//> hello world 2 a%20b%2Fc a b/c
```

### Cookies and multipart forms

- **Cookies (`Cookie`, `SameSite`, `Request.cookie`/`cookies`, `Response.set_cookie`):**
  - `Cookie.new(name, value)` defaults to login-safe settings (`path: "/"`, `domain: none`, `max_age: none`, `http_only: true`, `secure: true`, `same_site: SameSite.Lax`). `SameSite` has `Strict`, `Lax`, and `None`.
  - `Cookie.to_text() -> str fails str` and `res.set_cookie(&cookie) fails str` reject invalid names, values with spaces/quotes/`,`/`;`/`\`/non-ASCII (use `percent_encode`), oversized cookies (> 4,096 bytes for name + value), `SameSite.None` without `secure`, and invalid `__Secure-` / `__Host-` prefix rules. Delete a cookie by resending it with `max_age = 0` and the same `path` and `domain`.
  - Read incoming cookies with `req.cookie(name) -> &str?` (first match) or `req.cookies() -> Params`.
- **Multipart forms (`Form`, `Part`, `FormLimits`, `Request.form`, `parse_form`):**
  - `req.form(&limits) -> Form fails RequestError` (or `parse_form(content_type, body, &limits)`) strictly parses `multipart/form-data` bodies (refuses text outside boundaries, non-`\r\n` lines, duplicate names/types, or missing closing boundaries). Unlike `RequestReader` errors, a `form()` error doesn't require closing the connection.
  - `FormLimits.standard()` caps at 1,000 parts, 8 KiB headers per part, 1 MiB per part, and 1 MiB total body (`Limits.body` must be at least as large).
  - `Form` exposes `parts: [Part]`, `.get(name) -> &Part?`, and `.all(name) -> [&Part]`. Each `Part` has `name`, `filename: str?`, `content_type: str?`, `headers`, `body: [u8]`, and `.text() -> str?`.

> **Security warning on uploads:** Every field in a `Part` comes from the visitor. Never pass `part.filename` directly to `fs` (it can contain `../../secret`), and a file named `cat.png` with `image/png` can still contain HTML or scripts — validate uploaded bytes and serve user files with `Content-Disposition: attachment`.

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
    let title = (form.get("title") else { return }).text() else str("")
    let file = form.get("file") else { return }
    print(
        req.cookie("session") else "",
        req.cookies().items.len(),
        title,
        file.filename.copy() else str(""),
        file.text() else str(""),
    )
}
//> session=tok_123; Path=/; Max-Age=3600; HttpOnly; Secure; SameSite=Strict
//> tok_123 2 hello note.txt hi!
```

---

## `encoding`

Strict RFC 4648 hex and base64 encoders and decoders — no whitespace tolerance, no silent padding fixes, and strict canonical decoding so a token or signature can't be written in two different valid ways.

| Function | What it does |
| :--- | :--- |
| `encode_hex(bytes: &[u8]) -> str` | Two lowercase hex digits per byte |
| `decode_hex(text: &str) -> [u8]?` | Accepts lowercase and uppercase hex; returns `none` on odd lengths, spaces, `0x`, or non-hex bytes |
| `encode_base64(bytes: &[u8]) -> str` | Standard RFC 4648 base64 (`+`, `/`) with `=` padding |
| `decode_base64(text: &str) -> [u8]?` | Strict canonical decode: returns `none` on spaces, newlines, missing/extra `=`, `-`/`_`, or non-zero trailing bits |
| `encode_base64_url(bytes: &[u8]) -> str` | URL- and filename-safe base64 (`-`, `_`) with no `=` padding |
| `decode_base64_url(text: &str) -> [u8]?` | Equally strict canonical decode, and also rejects any `=` padding |

```kraken
import {
    decode_base64,
    decode_base64_url,
    decode_hex,
    encode_base64,
    encode_base64_url,
    encode_hex,
} from "std/encoding"
import { to_bytes, to_text } from "std/http"

fn main() {
    let raw = to_bytes("fo")
    let hex = encode_hex(&raw)
    let b64 = encode_base64(&raw)
    let b64_url = encode_base64_url(&raw)
    print(hex, b64, b64_url)

    let from_hex = decode_hex("666F") else []
    let from_b64 = decode_base64(&b64) else []
    let from_url = decode_base64_url(&b64_url) else []
    print(
        to_text(&from_hex) else str(""),
        to_text(&from_b64) else str(""),
        to_text(&from_url) else str(""),
    )

    // Strict canonical decoding rejects bad lengths, wrong padding, and non-zero trailing bits
    print(
        decode_hex("66f").is_none(),
        decode_base64("Zm8").is_none(),
        decode_base64("Zh==").is_none(),
        decode_base64_url("Zm8=").is_none(),
    )
}
//> 666f Zm8= Zm8
//> fo fo fo
//> true true true true
```

---

## `hash`

Pure-Kraken SHA-256 (FIPS 180-4), HMAC-SHA256 (RFC 4231), and constant-time byte comparison.

- **`sha256(data: &[u8]) -> [u8; 32]`** — one-shot SHA-256 digest as 32 raw bytes.
- **`sha256_hex(data: &[u8]) -> str`** — one-shot SHA-256 as 64 lowercase hex characters.
- **`Sha256`** — streaming hasher for chunked input (never buffers the whole stream):
  - `Sha256.new() -> Sha256`
  - `.update(&mut self, data: &[u8])` — feeds another chunk of bytes.
  - `.finish(&self) -> [u8; 32]` — returns the digest of everything fed so far without changing the hasher (so you can take an intermediate digest and keep calling `.update(...)`, or `.copy()` the hasher to branch from a shared prefix).
- **`hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32]`** — keyed HMAC-SHA256 signature. Any key length works (keys longer than 64 bytes are hashed first; use at least 32 random bytes for production keys).
- **`constant_time_eq(a: &[u8], b: &[u8]) -> bool`** — checks every byte via XOR accumulation so comparison time never leaks how many leading bytes match. Note that lists of different lengths return `false` immediately, so treat lengths as public.
- **Fixed arrays vs lists (`[u8; 32]` -> `[u8]`):** `sha256`, `Sha256.finish`, and `hmac_sha256` return a fixed `[u8; 32]` array, while `encode_hex`, `encode_base64*`, and `constant_time_eq` take `&[u8]`. Until `&[T; N]` coerces to `&[T]`, copy a `[u8; 32]` digest into a `[u8]` list before passing it to `encode_hex` or `constant_time_eq`.

> **Security warnings:**
> 1. **Don't use SHA-256 for passwords.** It is fast on purpose, so anyone with a leaked hash can brute-force billions of guesses per second. Use a dedicated slow password hash (like Argon2, scrypt, or PBKDF2 with a per-user salt) instead.
> 2. **Always compare signatures and MACs with `constant_time_eq`, never `==`.** Normal `==` stops at the first wrong byte, letting an attacker recover a valid signature one byte at a time by measuring response time.

```kraken
import { decode_base64_url, encode_base64_url, encode_hex } from "std/encoding"
import { Sha256, constant_time_eq, hmac_sha256, sha256, sha256_hex } from "std/hash"
import to_bytes from "std/http"

fn to_list(digest: &[u8; 32]) -> [u8] {
    let mut out: [u8] = []
    for byte in digest { out.push(byte) }
    return out
}

fn main() {
    let msg = to_bytes("abc")
    print(sha256_hex(&msg))

    // Streaming Sha256: finish() doesn't mutate the hasher
    let mut h = Sha256.new()
    h.update(&to_bytes("ab"))
    let mid = h.finish()
    h.update(&to_bytes("c"))
    print(mid == sha256(&to_bytes("ab")), h.finish() == sha256(&msg))

    // Sign with HMAC-SHA256, copy [u8; 32] into [u8], and verify in constant time
    let key = to_bytes("a secret key")
    let payload = to_bytes("user=ada")
    let expected = to_list(&hmac_sha256(&key, &payload))
    let token = encode_base64_url(&expected)

    let valid = decode_base64_url(&token) else []
    let mut tampered = valid.copy()
    tampered[0] ^= 1
    print(
        encode_hex(&expected).len(),
        constant_time_eq(&expected, &valid),
        constant_time_eq(&expected, &tampered),
    )
}
//> ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad
//> true true
//> 64 true false
```

---

## `template`

Minimal, strict HTML template filling with `{{name}}` placeholders — built so typos and unescaped user strings don't slip into pages quietly.

- **`Values`** holds the named substitutions for a template:
  - `Values.new() -> Values`
  - `.text(&mut self, name: &str, value: &str)` — HTML-escapes `value` (via `markdown.escape_html`), safe between tags and inside quoted attributes (not inside `<script>`, and check that URLs start with `https://` or `/` before dropping them into `href`). Setting the same name twice keeps the last value.
  - `.html(&mut self, name: &str, value: &str)` — inserts pre-rendered HTML verbatim (such as output from `markdown.render`).
- **`fill(template: &str, values: &Values) -> str fails str`** replaces every `{{name}}` (no spaces inside) in a single pass. Placeholders can repeat, and any `{{` inside a substituted value stays literal. Fails with `str` if a `{{` isn't closed with `}}` on the same line, if a placeholder has no value, or if any value in `values` is never used in the template.

> **Security warning:** `Values.html` inserts raw HTML without escaping — never use it for text from untrusted visitors. Always use `Values.text` for user input.

```kraken
import render from "std/markdown"
import { Values, fill } from "std/template"

fn main() {
    let mut values = Values.new()
    values.text("title", "Ada & <Grace>")
    values.html("body", render("A *trusted* note.").html.trim())

    let html = fill("<h1 title=\"{{title}}\">{{title}}</h1>\n{{body}}", &values) else err {
        print(err)
        return
    }
    print(html)

    // Missing placeholders and unused values both fail instead of silently producing broken HTML
    for bad in ["<h1>{{typo}}</h1>{{body}}", "<h1>{{title}}</h1>"] {
        let _ = fill(bad, &values) else err {
            print("refused:", err)
            continue
        }
    }
}
//> <h1 title="Ada &amp; &lt;Grace&gt;">Ada &amp; &lt;Grace&gt;</h1>
//> <p>A <em>trusted</em> note.</p>
//> refused: line 1: `{{typo}}` has no value
//> refused: the template has no `{{body}}`
```

---

## `docs`

Pure-Kraken docs site builder that turns a `SUMMARY.md` index plus Markdown pages into finished HTML pages — the same module that builds Kraken's own documentation.

- **`Docs.read(summary: &str) -> Docs fails str`** parses a `SUMMARY.md` where `##` headings define sidebar groups and list items starting with a link (`- [A Tour](tour.md)`) define pages (descriptions after the link are ignored). Fails on duplicate pages or any link that isn't a plain `.md` filename in the same folder (`a-z`, `A-Z`, `0-9`, `-`, `_` only).
- **`DocsPage`** fields: `file: str` (e.g. `"tour.md"`), `address: str` (e.g. `"tour.html"`), `title: str` (HTML from the summary link), and `group: str` (HTML from its `##` heading, or `""` before the first group).
- **Lookup and listing:** `.list(&self) -> &[DocsPage]` returns all pages in summary order; `.find(&self, address: &str) -> &DocsPage?` looks up a page by address (like `"tour.html"`). Because only pages listed in `SUMMARY.md` can match, `page.file` is safe to open even when `address` came from a visitor.
- **`.render(&self, page: &DocsPage, text: &str, template: &str, values: &Values) -> str fails str`** renders `text` with `markdown.render`, rewrites relative links to `.md` files in the summary (including `#anchors`) into `.html` links, splits the page before its first top-level `<h2>`, and fills `template` with `values` plus eight built-in placeholders:
  - `title` (plain page title with inline tags stripped, for `<title>`), `section` (group heading HTML), `sidebar` (grouped nav lists with `aria-current="page"` on the current page), `intro` (HTML before the first top-level `<h2>`), `content` (HTML from the first top-level `<h2>` onward), `toc` (`<li>` links for every `<h2>`), `previous`, and `next`.
  - Fails via `template.fill` if the template omits any of these placeholders or references an unknown one.

```kraken
import Docs from "std/docs"
import Values from "std/template"

fn main() {
    let summary = "## Start\n\n- [Getting Started](start.md)\n- [A Tour](tour.md)\n"
    let docs = Docs.read(summary) else err {
        print(err)
        return
    }

    let tour = docs.find("tour.html") else { return }
    print("pages:", docs.list().len(), tour.file, docs.find("../secret.html").is_none())

    let md = "# A Tour\n\nSee [Getting Started](start.md#install).\n\n## Basics\n\nHello.\n"
    let mut tmpl = str("<title>{{title}} - {{site}}</title>\nsection={{section}}\n")
    tmpl.push_str("prev={{previous}}\nnext={{next}}\n")
    tmpl.push_str("intro={{intro}}content={{content}}toc={{toc}}sidebar={{sidebar}}")
    let mut values = Values.new()
    values.text("site", "Kraken")

    let out = docs.render(tour, md, &tmpl, &values) else err {
        print(err)
        return
    }
    let lines = out.lines()
    print(lines[0])
    print(lines[1])
    print(lines[2])
    print(out.contains("href=\"start.html#install\""), out.contains("aria-current=\"page\""))
}
//> pages: 2 tour.md true
//> <title>A Tour - Kraken</title>
//> section=Start
//> prev=<a href="start.html" rel="prev"><span>Previous</span>Getting Started</a>
//> true true
```

---

## `toml`

Strict TOML 1.0 parser and iterative writer — passes all 708 tests in the official TOML 1.0 compliance suite and is built for config files and manifests like `kraken.toml`.

- **`parse(text: &str) -> Table fails ParseError`** parses a TOML 1.0 document and reports 1-based `line`, `column`, and `message` on failure (`err.to_text()`).
- **`Table` and `Entry`:** `Table.new()`, `.get(&str) -> &Toml?`, `.set(&str, Toml)` (updates an existing key in place or appends at the end), `.list() -> &[Entry]` (each `Entry` has `name: str` and `value: Toml`), and `.to_text() -> str`. Tables keep entry order (and `==` compares that order too).
- **`Toml` variants:** `Bool(value: bool)`, `Int(value: int)`, `Float(value: float)`, `Str(text: str)`, `DateTime(value: DateTime)`, `Array(items: [Toml])`, `Table(table: Table)`.
  - Accessors: `.as_bool() -> bool?`, `.as_int() -> int?`, `.as_float() -> float?` (also accepts exact `Int` values in `-9007199254740991..=9007199254740991`, so users can write `2` instead of `2.0`), `.as_str() -> &str?`, `.as_date_time() -> &DateTime?`, `.as_array() -> &[Toml]?`, `.as_table() -> &Table?`, `.at(usize) -> &Toml?`, `.get(&str) -> &Toml?`.
  - `.to_text() -> str` formats a single value on one line (such as `[1, 2]` or `{ name = "Ada" }`); use `Table.to_text()` to write a full file.
- **`DateTime`, `Date`, and `Time`:** `DateTime.parse(&str) -> DateTime?` parses offset date-times, local date-times, local dates, and local times (validating real calendar dates and allowing leap second `60`). Read parts with `.date() -> &Date?` (`year`, `month`, `day`), `.time() -> &Time?` (`hour`, `minute`, `second`, `nanosecond`), `.offset() -> int?` (minutes ahead of UTC, negative west of Greenwich, `0` for `Z`), and `.to_text() -> str`.
- **Limits and writer rules:** TOML 1.0 only; refuses nesting past 128 arrays/tables, integers outside signed 64-bit `i64` range, overflowing floats, and leading UTF-8 BOMs (`\u{feff}`). `Table.to_text()` runs iteratively (stack-safe), writes plain values before `[table]` and `[[array]]` sections, wraps arrays longer than 80 characters onto one line per item, and does not preserve comments from parsed input.

```kraken
import { DateTime, Table, Toml, parse } from "std/toml"

fn main() {
    let raw = "[package]\nname = \"squid\"\nthreads = 4\nreleased = 2026-05-27T07:32:00+02:00\n\n[[bin]]\nname = \"cli\"\n"
    let cfg = parse(raw) else err {
        print(err.to_text())
        return
    }

    let pkg = cfg.get("package") else { return }
    let name = (pkg.get("name") else { return }).as_str() else ""
    let threads = (pkg.get("threads") else { return }).as_float() else 0.0
    let when_rel = (pkg.get("released") else { return }).as_date_time() else { return }
    let bin0 = ((cfg.get("bin") else { return }).at(0) else { return }).get("name") else { return }
    print(name, threads, when_rel.offset() else 0, bin0.as_str() else "")

    // Building and writing a TOML file (plain values are written before tables)
    let mut doc = Table.new()
    let mut server = Table.new()
    server.set("port", Toml.Int(8080))
    doc.set("server", Toml.Table(server))
    doc.set("debug", Toml.Bool(true))
    print(doc.to_text().trim())

    // Single-line formatting, DateTime.parse, and BOM refusal
    print(Toml.Array([Toml.Int(1), Toml.Int(2)]).to_text())
    let dt = DateTime.parse("1979-05-27") else { return }
    print(dt.to_text(), dt.time().is_none())

    let _ = parse("\u{feff}a = 1") else err {
        print(err.to_text())
        return
    }
}
//> squid 4 120 cli
//> debug = true
//>
//> [server]
//> port = 8080
//> [1, 2]
//> 1979-05-27 true
//> line 1, column 1: the text starts with a byte order mark, which TOML doesn't have
```

---

## `csv`

Strict RFC 4180 CSV parser and writer with header-indexed `Table` support and configurable delimiters (`import "std/csv"`).

- **`Delimiter`:** `Comma` (`,`), `Semicolon` (`;`), `Tab` (`\t`), or `Pipe` (`|`).
- **Row API:**
  - `parse(text: &str) -> [[str]] fails ParseError` and `parse_with(text: &str, delimiter: Delimiter) -> [[str]] fails ParseError` (`ParseError` has 1-based `line`, `column`, `message`, and `.to_text()`). Strips a leading UTF-8 BOM, supports `\r\n` and `\n`, keeps spaces as part of values, and allows ragged row lengths; refuses unquoted `"`, unclosed `"`, extra characters after a closing `"`, and bare `\r`.
  - `to_text(rows: &[[str]]) -> str` and `to_text_with(rows: &[[str]], delimiter: Delimiter) -> str` — writes `\r\n`-terminated RFC 4180 lines, quoting only when needed.
- **Header-named `Table`:**
  - `Table.new(columns: [str]) -> Table fails str`, `Table.parse(text: &str) -> Table fails ParseError`, and `Table.parse_with(text: &str, delimiter: Delimiter) -> Table fails ParseError` (rejects duplicate header names and rows whose length doesn't match the header; skips empty lines when there are 2+ columns).
  - `.columns() -> &[str]`, `.rows() -> &[[str]]`, `.column(name: &str) -> usize?`, `.get(row: usize, column: &str) -> &str?`, `.add(row: [str]) fails str`, `.to_text() -> str`, and `.to_text_with(delimiter: Delimiter) -> str`.

> **Spreadsheet formula note:** Programs like Excel treat cells starting with `=`, `+`, `-`, or `@` as formulas even inside quotes — check or escape untrusted user values before exporting CSVs meant for spreadsheets.

```kraken
import { Delimiter, Table, parse } from "std/csv"

fn main() {
    let mut table = Table.parse("name,note\nAda,\"likes, commas\"\n") else err {
        print(err.to_text())
        return
    }
    table.add([str("Grace"), str("said \"hi\"")]) else _ { return }

    print(table.rows().len(), table.get(0, "note") else "", table.get(1, "name") else "")
    print(table.to_text_with(Delimiter.Semicolon).trim())

    let rows = parse("a,b\n1,2\n") else _ { return }
    print("raw rows:", rows.len(), rows[1])
}
//> 2 likes, commas Grace
//> name;note
//> Ada;likes, commas
//> Grace;"said ""hi"""
//> raw rows: 2 ["1", "2"]
```

---

## `os`

Command-line arguments, environment variables, standard input, standard error, and process exit (`import "std/os"`):

| Function | What it does |
| :--- | :--- |
| `os.args() -> [str]` | Command-line arguments passed to the program, starting with the program name |
| `os.env(name: &str) -> str?` | Value of an environment variable, or `none` if unset |
| `os.read_line() -> str? fails str` | Reads one line from stdin (without trailing newline), up to 16 MiB; `none` at EOF |
| `os.read_line_max(max: usize) -> str? fails str` | Reads one line from stdin up to `max` bytes; `none` at EOF |
| `os.eprint(text: &str)` | Writes `text` followed by a newline to standard error |
| `os.exit(code: int)` | Flushes output and exits with `code` (`0..=255`; out-of-range values exit with `255`) |

---

## `clock`

Wall-clock time, monotonic timing, sleeping, and UTC date formatting (`import "std/clock"`):

| Function | What it does |
| :--- | :--- |
| `clock.now_ms() -> int` | Current wall-clock time in milliseconds since `1970-01-01T00:00:00Z` |
| `clock.monotonic_ns() -> int` | Monotonic timestamp in nanoseconds for measuring elapsed time |
| `clock.sleep_ms(ms: int)` | Pauses the current thread for at least `ms` milliseconds |
| `clock.iso_text(unix_ms: int) -> str` | Formats `unix_ms` as RFC 3339 UTC (`YYYY-MM-DDTHH:MM:SS.sssZ`) |
| `clock.http_date(unix_ms: int) -> str` | Formats `unix_ms` as an HTTP GMT `Date` header (`Thu, 01 Jan 1970 00:00:00 GMT`) |

```kraken
import "std/clock"
import "std/os"

fn main() {
    print(os.args().len() >= 1, os.env("KRAKEN_UNSET_DOC_ENV").is_none())
    print(clock.iso_text(0))
    print(clock.http_date(0))

    let t0 = clock.monotonic_ns()
    clock.sleep_ms(1)
    print(clock.monotonic_ns() >= t0, clock.now_ms() > 0)
}
//> true true
//> 1970-01-01T00:00:00.000Z
//> Thu, 01 Jan 1970 00:00:00 GMT
//> true true
```

---

## `fs`

Files and directories on disk (`import "std/fs"`):

| Function | What it does |
| :--- | :--- |
| `fs.read_file(path: &str) -> str fails str` | Reads a UTF-8 text file (up to 64 MiB) |
| `fs.read_bytes(path: &str) -> [u8] fails str` | Reads raw file bytes (up to 64 MiB) |
| `fs.write_file(path: &str, text: &str) fails str` | Creates or replaces a file with UTF-8 text |
| `fs.write_bytes(path: &str, data: &[u8]) fails str` | Creates or replaces a file with raw bytes |
| `fs.append_file(path: &str, text: &str) fails str` | Appends UTF-8 text, creating the file if needed |
| `fs.exists(path: &str) -> bool` | `true` if `path` exists (following symlinks) |
| `fs.is_file(path: &str) -> bool`, `fs.is_dir(path: &str) -> bool` | Checks whether `path` is a regular file or directory |
| `fs.list_dir(path: &str) -> [str] fails str` | Sorted entry names in `path` (excluding `.` and `..`) |
| `fs.mkdir_all(path: &str) fails str` | Creates `path` and any missing parent directories |
| `fs.make_temp_dir() -> str fails str` | Creates a new temporary directory and returns its path |
| `fs.real_path(path: &str) -> str fails str` | Canonical absolute path with symlinks resolved |
| `fs.remove(path: &str) fails str` | Deletes a file or empty directory |
| `fs.rename(from: &str, to: &str) fails str` | Moves or renames a file or directory |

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

    let text = fs.read_file(&renamed) else str("")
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

---

## `exec`

Run child processes directly without invoking a shell (`import "std/exec"`):

- **`Output`** struct fields: `code: int` (exit status, or `-1` if killed by a signal or timeout), `stdout: str`, `stderr: str`, `timed_out: bool`, and `cut: bool` (`true` if output hit the capture limit and was truncated).
- **`exec.run(program: &str, args: &[str], timeout_ms: int) -> Output fails str`** — runs `program` with `args`. Pass a negative `timeout_ms` for no timeout.
- **`exec.run_with_input(program: &str, args: &[str], input: &str, dir: &str, timeout_ms: int) -> Output fails str`** — same, plus feeds `input` to stdin and sets working directory `dir` (`""` keeps the current directory).

```kraken
import "std/exec"

fn main() {
    let r1 = exec.run("/bin/echo", &[str("hello"), str("kraken")], 5000) else err {
        print(err)
        return
    }
    print(r1.code, r1.timed_out, r1.cut, r1.stdout.trim())

    let r2 = exec.run_with_input("/bin/sh", &[str("-c"), str("cat")], "piped text", "", 5000) else err {
        print(err)
        return
    }
    print(r2.code, r2.stdout)
}
//> 0 false false hello kraken
//> 0 piped text
```

---

## `net`

TCP listeners, TCP streams, and graceful signal-driven shutdown (`import "std/net"`). Both `TcpListener` and `TcpStream` implement `auto fn close(self)`, so sockets always close automatically when they leave scope. Waiting on `accept`, `connect`, `read`, `write_all`, `write_str`, or `close_now` inside an M:N task parks only that task on the edge-triggered `kqueue`/`epoll` reactor (hostname DNS lookups run on helper threads up to 64 at once while numeric IPs skip DNS), and opening the first socket raises `RLIMIT_NOFILE` automatically on macOS and Linux (up to 65,536, or 10,240 on macOS versions that cap `setrlimit` there).

- **`TcpListener`:**
  - `TcpListener.bind(host: &str, port: u16) -> TcpListener fails str` — binds to `host` and `port` (`""` listens on all interfaces; `0u16` picks a free port).
  - `.port(&self) -> u16` — returns the bound local port (useful after binding `0u16`).
  - `.accept(&self, timeout_ms: int) -> TcpStream fails str` — waits up to `timeout_ms` (negative for no limit) for the next client connection.
  - `.close_now(&mut self)` — closes immediately (safe to call more than once).
- **`TcpStream`:**
  - Public fields: `peer_ip: str` (e.g. `"127.0.0.1"` or `"::1"`) and `peer_port: u16`.
  - `TcpStream.connect(host: &str, port: u16, timeout_ms: int) -> TcpStream fails str`.
  - `.read(&mut self, buf: &mut [u8], max: usize, timeout_ms: int) -> usize fails str` — appends up to `max` bytes into `buf`; returns `0` on EOF.
  - `.write_all(&mut self, data: &[u8], timeout_ms: int) fails str` and `.write_str(&mut self, text: &str, timeout_ms: int) fails str`.
  - `.shutdown_write(&mut self) fails str` — half-closes the write side while keeping reads open.
  - `.close_now(&mut self, timeout_ms: int)` — drains and closes immediately.
- **Graceful shutdown:** `net.stop_on_signals() fails str` installs `SIGTERM`/`SIGINT` handlers that wake waiting `accept` calls with a stop error; `net.stop() fails str` triggers that stop programmatically; `net.stopping() -> bool` reports whether a stop was requested.

```kraken
import "std/net"

fn send_ping(stream: &mut net.TcpStream) -> usize fails str {
    try stream.write_str("GET /ping HTTP/1.1\r\nHost: localhost\r\n\r\n", 1000)
    try stream.shutdown_write()
    let mut buf: [u8] = []
    let n = try stream.read(&mut buf, 4096, 1000)
    stream.close_now(100)
    return n
}

fn main() {
    net.stop_on_signals() else err {
        print(err)
        return
    }
    let before = net.stopping()
    net.stop() else err {
        print(err)
        return
    }
    print(before, net.stopping())

    // Bind on loopback when the environment permits sockets
    let mut listener = net.TcpListener.bind("127.0.0.1", 0u16) else _ { return }
    let port = listener.port()
    if port == 0u16 {
        let mut s = net.TcpStream.connect("127.0.0.1", port, 500) else _ { return }
        let _ = send_ping(&mut s) else _ { return }
    }
    listener.close_now()
}
//> false true
```

---

## `sqlite`

Embedded SQLite 3 database with WAL mode, prepared statements, transactions, and FTS5 full-text search (`import "std/sqlite"`). Both `Db` and `Stmt` implement `auto fn close(self)`, and the underlying database handle is reference-counted so open statements stay safe even if `Db` closes first. Inside an M:N task, `db.begin_write()` yields its worker thread while waiting for another writer instead of holding the thread, and opening the first database raises `RLIMIT_NOFILE` automatically on macOS and Linux.

- **`Db`:**
  - `Db.open(path: &str) -> Db fails str` — opens or creates a database at `path` (or `":memory:"`) with WAL mode and a 5-second busy timeout.
  - `Db.open_readonly(path: &str) -> Db fails str` — opens an existing database read-only.
  - `.exec(&self, sql: &str) fails str` — runs one or more SQL statements that don't return rows.
  - `.prepare(&self, sql: &str) -> Stmt fails str` — prepares a single SQL statement.
  - Transactions: `.begin() fails str` (`BEGIN`), `.begin_write() fails str` (`BEGIN IMMEDIATE`), `.commit() fails str`, `.rollback() fails str` (no-op if not in a transaction), and `.in_transaction() -> bool`.
  - `.changes() -> int` (rows changed by last `INSERT`/`UPDATE`/`DELETE`) and `.last_id() -> int` (last inserted rowid, or `0`).
- **`Stmt`:**
  - 1-based binding: `.bind_null(index)`, `.bind_int(index, value)`, `.bind_float(index, value)` (rejects `nan`), `.bind_text(index, value)`, `.bind_bytes(index, value)` (all `fails str`), plus `.clear_bindings()` and `.reset()`.
  - `.step(&mut self) -> bool fails str` — advances one step (`true` when a row is ready, `false` when done).
  - 0-based columns: `.column_count() -> int`, `.column_is_null(col) -> bool`, `.column_int(col) -> int fails str`, `.column_float(col) -> float fails str`, `.column_text(col) -> str fails str`, and `.column_bytes(col) -> [u8] fails str`.
- **`sqlite.fts5_quote(query: &str) -> str`** — safely quotes user search terms for an SQLite FTS5 `MATCH` query (returns `""` if there are no searchable words).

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

---

## `sync`

Lightweight M:N tasks, dedicated OS threads, bounded channels, task-aware mutexes, and atomically reference-counted shared values — with compile-time send safety and zero `async`/`await` function coloring (`import "std/sync"`). See the [Concurrency Guide](concurrency.md) for practical worker-pool, `Shared[T]`, `Mutex[T]`, and `spawn` vs `spawn_os` patterns.

- **Spawning tasks and OS threads:**
  - **M:N lightweight tasks (worker pool):** `sync.spawn(f: fn())`, `sync.spawn1(f, a)`, `sync.spawn2(f, a, b)`, `sync.spawn3(f, a, b, c)` — moves arguments into the task.
  - **Dedicated OS threads:** `sync.spawn_os(f: fn())`, `sync.spawn_os1(f, a)`, `sync.spawn_os2(f, a, b)`, `sync.spawn_os3(f, a, b, c)` — for dedicated blocking or CPU-heavy threads.
  - **Task control:** `sync.yield_now()`, `sync.sleep_ms(ms: int)` (sleeps the task without blocking a worker thread), `sync.wait_all(timeout_ms: int) -> bool` (negative `timeout_ms` = no limit; returns `true` if all tasks and OS threads finished; call from `main` only), and `sync.set_task_limit(limit: usize)` (default live M:N task limit is 16,384; `limit >= 1`).
- **`Channel[T]`** (helper `sync.channel[T](cap: usize)`): bounded MPMC queue (`cap >= 1`, `auto fn close(self)`).
  - `Channel[T].new(cap)`, `.send(val) -> bool`, `.try_send(val) -> bool`, `.send_timeout(val, timeout_ms) -> bool`, `.recv() -> T?`, `.try_recv() -> T?`, `.recv_timeout(timeout_ms) -> T?`, `.close_channel()`, `.clone_handle() -> Channel[T]`.
- **`Mutex[T]`** (helper `sync.mutex(val)`): task-aware lock guarding an owned `T` (`auto fn close(self)`).
  - `Mutex[T].new(val)`, `.update(f: fn(&mut T))`, `.update_with(arg, f: fn(&mut T, A))`, `.with_lock(f: fn(&mut T) -> R) -> R`, `.with_lock_with(arg, f: fn(&mut T, A) -> R) -> R`, `.set(val)`, `.swap(val) -> T`, `.clone_handle() -> Mutex[T]`.
- **`Shared[T]`** (helper `sync.shared(val)`): atomically reference-counted read-only value shared across tasks without copying (`auto fn close(self)`).
  - `Shared[T].new(val)`, `.clone_handle() -> Shared[T]`, `.get() -> &T` (keeps `Shared` locked while borrowed).

```kraken
import "std/sync"
import { Channel, Mutex, Shared } from "std/sync"

struct Config {
    base: int
}

struct Work {
    id: int
    cfg: Shared[Config]
    out: Channel[int]
    total: Mutex[int]
}

fn add_to(total: &mut int, delta: int) {
    *total += delta
}

fn read_total(total: &mut int) -> int {
    return *total
}

fn worker(w: Work) {
    let val = w.cfg.get().base + w.id
    w.total.update_with(val, add_to)
    let _ = w.out.send(val)
}

fn main() {
    let cfg = sync.shared(Config(base: 10))
    let ch = sync.channel[int](8)
    let total = sync.mutex(0)

    for i in 0..5 {
        sync.spawn1(
            worker,
            Work(id: i, cfg: cfg.clone_handle(), out: ch.clone_handle(), total: total.clone_handle()),
        )
    }

    let mut received = 0
    for _ in 0..5 {
        let v = ch.recv() else { break }
        received += v
    }

    let done = sync.wait_all(5000)
    print(done, received, total.with_lock(read_total))
}
//> true 60 60
```

### Compile-time send safety

You cannot send `&T`, `&mut T`, `&str`, or any struct or list containing a borrow across `spawn*`, `spawn_os*`, `Channel[T]`, `Mutex[T]`, or `Shared[T]`, and `Mutex.with_lock` cannot return a borrow into the locked value — preventing data races and dangling cross-thread pointers before the program compiles:

```kraken error
import "std/sync"

fn take(s: &str) {
    print(s)
}

fn main() {
    let owned = str("local")
    sync.spawn1(take, &owned)
}
```

```text
error: cannot send type `&str` across tasks: it contains a borrow that may not outlive the task
```
