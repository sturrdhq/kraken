# Kraken Ecosystem Plan

Two goals:

- **Milestone A:** a full HTTP server and web framework, written in Kraken.
- **Milestone B:** Kraken's own website, docs and playground, running on that framework and hosted on **Pier**.

`PLAN.md` covers the compiler's stages. This file covers everything from the end of Stage 6 onwards. New syntax and names here are proposals until they are approved.

## The steps at a glance

| Step | What we get |
| :--- | :--- |
| 1. Merge Step 3, split checker, start proofs | Methods and `from` merged, `checker.rs` split, fuzzers in repo; Lean proof expansion starts in parallel with Step 2 |
| 2. Finish the language | Generics, modules, function values, formatted text, automatic closing |
| 3. Core library, `kraken test`, Linux | Real command-line tools written in Kraken |
| 4. Threads, networking, JSON, HTTP | A small, safe web server |
| 5. Web framework and docs site | **Milestone A**, and the first half of **Milestone B** |
| 6. Playground | The second half of **Milestone B** |
| 7. Scale up | Lightweight tasks, SQLite, package registry, editor plugins |

## Rules for every step

A step is finished only when:

1. All tests pass, and unsafe programs are refused with a clear message.
2. Random test programs find no memory bugs.
3. The formatter, linter and language server support what was added.
4. The agent that didn't write the code has reviewed it.
5. `DESIGN.md` and `PLAN.md` describe what was built.

## Decisions already made

1. **Web framework style:** a light router with middleware, like Express, Hono or Chi.
2. **Concurrency:** `spawn`, `Channel[T]`, `select`, `Shared[T]` and `Mutex[T]`. No `async` or `await`. Lightweight tasks arrive in step 7, behind the same `spawn`.
3. **Formatted text:** `f"port {port}"`. Normal strings stay plain, because `"{\"ok\": true}"` is already valid text.
4. **Where the code lives:** `packages/web/` and `site/` in this repository until the package registry is live.
5. **Hosting:** the site, playground and registry all run on Pier.

## Decisions still open

| Decision | Suggestion | Needed by |
| :--- | :--- | :--- |
| What a crash inside one request does | End the server and restart it for steps 4 and 5 (our own docs site). Add per-request isolation or panic-free handler patterns before outside users rely on `packages/web/`. | Step 4 / Step 5 |
| How `from` is written on function types | Allow optional parameter names when `from` is used (`fn(req: &Request) -> &str from req`), or use the default rule (borrows from all matching inputs). | Step 2 |
| When the code goes public | Install downloads need a public place, such as GitHub. | Step 5 |

---

## Step 1: Merge Step 3, prepare the base, and extend the proof

1. Fix every memory bug found in the review of Step 3, and review it again. (Done.)
2. Merge `step-3` into `main` and update the installed `kraken` command. (Done.)
3. Move the random test programs into `tests/fuzz/`, with one command that runs them all.
4. Split `src/checker.rs` (about 9,500 lines) into smaller files under `src/checker/`, with no change in behaviour.
5. Extend the Lean proof (running in parallel with Step 2 in `proofs/`, rather than blocking generics) in this order: structs that hold a `&mut` pointer, recursive types, enums, `T?`, `fails`, early `return`, maps, methods. The `&mut` structs come first because the review of Step 3 found most of its memory bugs there.

**Done when:** steps 1–4 are on `main` (unblocking Step 2), and the proof in `proofs/` covers those features and agrees with the real compiler on random programs.

---

## Step 2: Finish the language

1. **Generics:** `struct Stack[T]` and `fn first[T](xs: &[T]) -> &T?`. Each type that is used gets its own checked version, and types are worked out from the arguments when possible. Generics that would expand forever are refused. Orderable key types need `<` to work when instantiated so `BTreeMap[K, V]` can be written in Kraken in Step 3.
2. **Modules:** a folder is a module, `pub` makes things visible outside it, and circular imports are refused. Rename and go-to-definition work across files.
3. **Function values:** functions can be stored and passed around, such as `fn(&Request) -> Response`. They capture nothing at first. A function type that returns a borrow says where it comes from, with `from`.
4. **Formatted text:** `f"port {port}"`.
5. **Automatic closing:** files, sockets and locks close when their owner goes out of scope. `.close()` closes early and reports errors. These values can't be copied.
6. **Safer maps:** a random seed for each program run. Today, 2,500 keys chosen to clash make a map about 35 times slower, which would let a visitor slow down a server.

**Done when:** a program split across several folders uses all of these.

---

## Step 3: Core library, `kraken test` and Linux

### 3.1 Linux
- Run every test on Linux with Docker, on both arm64 and x86-64.
- Add memory leak checks there.
- Try a small two-stage sandbox on Pier (compile stage with read-only access to `kraken`, `clang`, and system C headers/libs; run stage locked down with no network, no `clang`, and tight memory/CPU/process caps). This tells us early whether the playground design can work. Nothing gets deployed to Pier without explicit approval.

### 3.2 `kraken test`

```kraken
test "adds numbers" {
    assert_eq(add(2, 3), 5)
}
```

- A failure shows both values and the line number.
- Each test runs in its own process, so one crash doesn't stop the rest.
- `kraken test add` runs only the tests with matching names.
- Before `kraken.toml` arrives in Step 5, `kraken test <file-or-folder>` discovers `.kr` files directly without needing a manifest.
- `kraken bench` comes later.

### 3.3 The library, in this order

System calls live in a small C layer that only the standard library can use. Kraken programs never see a raw C pointer.

| Order | Module | What it adds | Why we need it |
| :--- | :--- | :--- | :--- |
| 1 | `std/str` | `split`, `contains`, `find`, `replace`, `starts_with`, `ends_with`, `to_lower`, `to_upper`, `parse_int`, `parse_float`, `StringBuilder` | HTTP, URLs, Markdown |
| 2 | `std/collections` | `sort`, `Set[T]`, `Deque[T]`, `Pool[T]`, `BTreeMap[K, V]` | Routes, caches, rate limits, sorted maps, range queries, timers |
| 3 | `std/fs`, `std/path` | Write, list, create and delete files; join and clean paths | Static files, docs |
| 4 | `std/os`, `std/env`, `std/io` | Arguments, environment variables, exit codes, keyboard input, error output | Server settings and logs |
| 5 | `std/time` | The clock, timers, `sleep_ms`, dates as text | Logs, time limits |
| 6 | `std/os.exec` | Run another program, with a time limit | Playground |
| 7 | `std/bytes` | Hex, base64, SHA-256, UTF-8 checks | Caching, lockfiles |

Already built: `len`, `is_empty`, `trim`, `lines`, `slice` and `read_file`.

### 3.4 Better crashes
- Crashes and debuggers point to the line in the `.kr` file, not to the generated C.
- Running out of stack prints a clear message. Today it prints nothing.

**Done when:** a Markdown-to-HTML converter written in Kraken, with its own tests, runs on Mac and Linux. The docs site will use it.

---

## Step 4: Threads, networking, JSON and HTTP

1. **`spawn`:** one normal thread per task, with a limit on how many run at once. Values are moved into the task. Passing a borrowed value is a compile error.
2. **Sharing data:** `Shared[T]` for read-only data, `Mutex[T]` for data that changes, `Channel[T]` for sending values between tasks. `Mutex[T].lock(&self)` allows mutating the inner `T` through an immutable `&Mutex[T]` (so request handlers holding `&Site` can update rate limiters and queues), returning a `MutexGuard[T]` that unlocks on drop and cannot be sent across `spawn`. Because the checker relies on data behind `&` never changing (for `PlaceInfo.passed`), every pointer into the guarded data must keep the `MutexGuard[T]` locked, and the guard must keep the `Mutex[T]` locked.
3. **Allocator fix:** memory freed on another thread goes back to the thread that allocated it. In a test today, memory grew to 982 MB instead of 1 MB when one thread allocated and another freed.
4. **`std/net`:** accept connections, read, write, time out, and shut down cleanly on `SIGTERM`. Since `select` arrives in Step 7, wake a blocked `listener.accept()` on `SIGTERM` either with a short accept timeout or by closing the listening socket from a signal-watcher thread.
5. **`std/json`:** a recursive `Json` enum, a parser with a nesting limit and error positions, and a writer.
6. **`std/http`:** HTTP/1.1 requests and responses, reused connections, and limits on header size, body size and time.
7. **Proof:** add `spawn` and `MutexGuard[T]` (including interior-mutability borrow locking through `&Mutex[T]` before `Mutex` is implemented), to show that two tasks can't change the same data at once and a lock guard can't be sent to another task.

```kraken
fn serve(listener: TcpListener, site: Shared[Site]) {
    while true {
        let conn = listener.accept() else err {
            eprint(f"could not accept a connection: {err}")
            continue
        }
        spawn handle(conn, site.share())
    }
}
```

**Done when:** a small server handles around 100 concurrent connections (with short keep-alive timeouts so idle connections don't starve the thread pool), passes a 1,000-request load test with flat memory, and broken requests can't crash it. (1,000+ simultaneous open keep-alive connections arrive in Step 7 with `kqueue`/`epoll`.)

---

## Step 5: Web framework, then the docs site

### 5.1 The framework (`packages/web/`): Milestone A

Handlers receive the app's shared state, because Kraken has no global variables and function values capture nothing.

```kraken
fn show_doc(req: &Request, site: &Site) -> Response {
    let page = site.docs.get(req.param("slug")) else {
        return Response.text(404, "Not found")
    }
    return Response.html(200, page)
}

fn main() {
    let mut app = App.new(load_site("docs"))
    app.get("/docs/:slug", show_doc)
    app.listen("0.0.0.0:8080") else err {
        eprint(f"server error: {err}")
    }
}
```

1. **A basic `kraken.toml`:** name, version, and dependencies by folder path. Also `kraken new`.
2. **Routes:** all common methods, `/docs/:slug`, `/assets/*path`, and route groups.
3. **Requests and responses:** parameters, query, headers, body, text, HTML, JSON, files and redirects.
4. **Middleware:** functions that run before or after a handler. Logging, security headers, CORS and a limit per visitor.
5. **Static files:** correct file types, caching, and protection against reading outside the folder.
6. **Checks:** tests written with `kraken test`, plus a load test that shows memory stays flat.

### 5.2 The site (`site/`): first half of Milestone B

1. Approve the Glassine designs, including phone versions.
2. Write the docs: getting started, a tour, ownership and borrows, `from`, recursive types, methods and generics, modules, and building a web server.
3. Generate the library reference with `kraken doc`.
4. Add search, built in memory when the server starts. No database.
5. Add install downloads for Mac and Linux: `install.sh`, Homebrew and `kraken doctor`.
6. Put a preview on Pier. Go live only after approval.

**Done when:** the live site is a Kraken program running on Pier.

---

## Step 6: Playground (second half of Milestone B)

1. **Two-stage isolation:** the compile stage (`kraken` + `clang`) gets read-only access to the compiler and system headers/libraries plus a small temp folder; the run stage (the user's compiled binary) gets no network, no `clang`, no access to our files, and tight memory/CPU/process limits.
2. **Separate limits** for compiling and running. The compiler needs more memory than most small programs, so one shared limit doesn't fit both.
3. **Traffic control:** a queue, a limit per visitor, and a cap on output.
4. **The page:** code and output only, with Run, Format and Share. Share links hold the code themselves, so there is no database.
5. **Attack it before launch:** endless loops, huge output, programs that keep starting programs, file reading, network access, and code that is slow to compile.

| Address | What it does |
| :--- | :--- |
| `POST /api/run` | Compiles and runs code. Returns output, errors and timings. |
| `POST /api/fmt` | Returns formatted code. |
| `POST /api/lint` | Returns errors and suggestions. |

**Done when:** every attack is contained and normal programs still work.

**Risk:** we haven't confirmed that Pier allows this kind of isolation. The test in step 3 answers that.

---

## Step 7: Scale up

1. **Lightweight tasks** behind the same `spawn`, so existing code doesn't change.
   - An event loop, using `kqueue` on Mac and `epoll` on Linux.
   - `select`, for waiting on several channels or a timer.
   - Safe stack limits, because Kraken allows large arrays on the stack.
   - Separate threads for slow file and database work.
   - An allocator that stays correct when a task moves to another thread. Compiled code can keep using the old thread's memory today.
2. **SQLite**, with safe queries only. Short share links for the playground.
3. **Package registry:** `kraken add`, `kraken publish`, `kraken search`, accounts, and `kraken.lock` with SHA-256 checksums. Published versions can't be changed.
4. **Editor plugins** for VS Code, Neovim and Zed, once approved.

**Done when:** the site runs on lightweight tasks, handles 1,000+ simultaneous keep-alive connections with flat memory, and someone else can publish a package.
