# Concurrency Guide

Kraken gives you lightweight M:N tasks (`spawn*`), dedicated OS threads (`spawn_os*`), bounded channels, task-aware mutexes, and atomically reference-counted `Shared[T]` values in [`std/sync`](standard-library.md#sync) — with **no `async`/`await` function coloring** and **compile-time send safety**.

Regular functions can wait on channels, mutexes, timers, TCP sockets, DNS lookups, and SQLite write locks without changing their signatures or splitting your codebase into sync and async halves.

---

## How tasks work under the hood

- **No function coloring:** a normal `fn` can call `ch.recv()`, `sync.sleep_ms(...)`, `stream.read(...)`, or `db.begin_write()`. When an M:N task waits, it parks on its own stack and hands its OS worker thread back to other ready tasks.
- **Edge-triggered `kqueue`/`epoll` I/O reactor:** `std/net` registers sockets once (`kqueue` on macOS, `epoll` on Linux) so waiting on `accept`, `connect`, `read`, `write_all`, `write_str`, or `SIGTERM`/`SIGINT` shutdown never pins an OS worker thread.
- **Non-blocking DNS and SQLite write-wait:** numeric IPs skip DNS entirely; hostname lookups run on helper threads (up to 64 at once) while the calling task parks with its timeout. Inside an M:N task, `db.begin_write()` in `std/sqlite` yields its worker thread between retries instead of holding the thread while another writer finishes.
- **Automatic open-file limit raise:** the first time `std/net` opens a socket or `std/sqlite` opens a database, the runtime raises `RLIMIT_NOFILE` up to 65,536 (falling back to 10,240 on macOS versions that cap `setrlimit` there), so servers do not run into the default 256-file limit on macOS.
- **16,384 default live task limit:** up to 16,384 M:N tasks can be live at once by default. You can raise or lower that cap with `sync.set_task_limit(limit)` (`limit >= 1`). If live tasks hit the limit, `spawn*` applies backpressure and waits for an active task to finish (panicking only if every live task is simultaneously blocked trying to spawn another).
- **Zero overhead when unused:** the task scheduler and sync runtime are only compiled into programs that import `std/sync` or `std/net`.

---

## 1. Worker pools with `Channel[T]`

`Channel[T]` is a bounded multi-producer, multi-consumer queue (`cap >= 1`). It implements `auto fn close(self)` so handles clean up automatically, and you share it across tasks with `.clone_handle()`.

The standard worker-pool shape in Kraken is:

1. Create a bounded `jobs` channel and a bounded `results` channel.
2. Spawn `N` worker tasks with `sync.spawn2(worker, jobs.clone_handle(), results.clone_handle())`.
3. Send jobs into `jobs`, then call `jobs.close_channel()` — workers drain any buffered items and exit cleanly as soon as `jobs.recv()` returns `none`.
4. Read the results and call `sync.wait_all(timeout_ms)` from `main` to make sure every worker has finished.

```kraken
import "std/sync"
import { Channel } from "std/sync"

struct Job {
    id: int
    n: int
}

struct Done {
    id: int
    square: int
}

fn worker(jobs: Channel[Job], out: Channel[Done]) {
    while true {
        let job = jobs.recv() else { break }
        let _ = out.send(Done(id: job.id, square: job.n * job.n))
    }
}

fn main() {
    let jobs = sync.channel[Job](8)
    let out = sync.channel[Done](8)

    for _ in 0..4 {
        sync.spawn2(worker, jobs.clone_handle(), out.clone_handle())
    }

    for i in 0..6 {
        let _ = jobs.send(Job(id: i, n: i + 1))
    }
    jobs.close_channel()

    let mut squares = [0, 0, 0, 0, 0, 0]
    for _ in 0..6 {
        let res = out.recv() else { break }
        squares[res.id] = res.square
    }

    let finished = sync.wait_all(5000)
    print(finished, squares)
}
//> true [1, 4, 9, 16, 25, 36]
```

Channel details worth knowing:

- **Backpressure is built in:** `send(val)` parks the sender when the buffer is full; `recv()` parks the receiver when it is empty.
- **Non-blocking and timed variants:** use `try_send(val)` / `try_recv()` to check immediately without waiting, or `send_timeout(val, ms)` / `recv_timeout(ms)` (negative `ms` = wait forever) when you need a deadline.
- **Closing cleanly:** once `close_channel()` runs, every subsequent send returns `false` (and drops the unsent value cleanly), while receivers keep draining queued items until the channel is empty and then get `none`.

---

## 2. Read-only sharing with `Shared[T]`

If many tasks need the same read-only config, routing table, or lookup data, copying it into every task wastes memory and CPU. Wrap it once in `sync.shared(val)` (`Shared[T]`):

- `.clone_handle()` increments an atomic reference count without copying `T`.
- `.get() -> &T` borrows the inner value directly — and Kraken's borrow checker keeps the `Shared[T]` handle locked while that `&T` is in use, so you cannot move the handle away out from under the borrow.
- When the last handle leaves scope, `auto fn close(self)` drops `T` and frees the allocation.

```kraken
import "std/sync"
import { Channel, Shared } from "std/sync"

struct Pricing {
    currency: str
    tax_pct: int
    free_over: int
}

fn price_order(cfg: Shared[Pricing], amount: int, out: Channel[int]) {
    let p = cfg.get()
    let shipping = amount >= p.free_over ? 0 : 5
    let total = amount + (amount * p.tax_pct) / 100 + shipping
    let _ = out.send(total)
}

fn main() {
    let cfg = sync.shared(Pricing(currency: str("USD"), tax_pct: 10, free_over: 100))
    let out = sync.channel[int](4)

    for amount in [50, 100, 200] {
        sync.spawn3(price_order, cfg.clone_handle(), amount, out.clone_handle())
    }

    let mut grand_total = 0
    for _ in 0..3 {
        let total = out.recv() else { break }
        grand_total += total
    }

    let _ = sync.wait_all(5000)
    print(cfg.get().currency, grand_total)
}
//> USD 390
```

---

## 3. Guarded mutable state with `Mutex[T]`

When multiple tasks need to update shared state — counters, caches, in-memory metrics — put the owned value inside `sync.mutex(val)` (`Mutex[T]`).

Instead of manual `lock()` / `unlock()` calls that are easy to forget on an early `return`, `Mutex[T]` scopes every critical section to a callback (plus `set` and `swap`):

- `.update(f: fn(&mut T))` and `.update_with(arg, f: fn(&mut T, A))` — mutate the value in place.
- `.with_lock(f: fn(&mut T) -> R) -> R` and `.with_lock_with(arg, f: fn(&mut T, A) -> R) -> R` — inspect or mutate the value and return a result.
- `.set(val)` and `.swap(val) -> T` — replace the inner value atomically (dropping or returning the old one after unlocking).

```kraken
import "std/sync"
import { Mutex } from "std/sync"

struct Stats {
    ok: int
    failed: int
}

fn record_result(stats: &mut Stats, succeeded: bool) {
    if succeeded {
        stats.ok += 1
    } else {
        stats.failed += 1
    }
}

fn read_summary(stats: &mut Stats) -> str {
    return f"ok={stats.ok} failed={stats.failed}"
}

fn run_check(id: int, stats: Mutex[Stats]) {
    let ok = id % 3 != 0
    stats.update_with(ok, record_result)
}

fn main() {
    let stats = sync.mutex(Stats(ok: 0, failed: 0))

    for i in 0..6 {
        sync.spawn2(run_check, i, stats.clone_handle())
    }

    let done = sync.wait_all(5000)
    print(done, stats.with_lock(read_summary))

    let prev = stats.swap(Stats(ok: 0, failed: 0))
    print("reset from:", prev.ok, prev.failed, "now:", stats.with_lock(read_summary))
}
//> true ok=4 failed=2
//> reset from: 4 2 now: ok=0 failed=0
```

How `Mutex[T]` behaves at runtime:

- **Task-aware locking:** waiting on a contended mutex parks only the waiting M:N task, freeing its OS worker thread for other tasks.
- **Owned by the task, not the OS thread:** a task can yield or wait while holding a mutex and resume safely on another worker thread. Locking the same mutex twice from the same task panics immediately instead of deadlocking silently.
- **No starvation:** after 1 ms of waiting, the lock hands off directly to the longest-waiting task.
- **Keep critical sections short:** do parsing, formatting, or I/O outside the lock whenever you can.

---

## 4. When to pick `spawn` vs `spawn_os` (and `wait_all`)

Kraken gives you both M:N tasks (`spawn`, `spawn1`, `spawn2`, `spawn3`) and dedicated OS threads (`spawn_os`, `spawn_os1`, `spawn_os2`, `spawn_os3`). Both work with the exact same `Channel[T]`, `Mutex[T]`, and `Shared[T]` handles.

| Pick | When to use it | Details |
| :--- | :--- | :--- |
| **`spawn` / `spawn1..3`** | Default choice for almost everything: TCP connections (`std/net`), HTTP handlers, channel pipelines, timers (`sync.sleep_ms`), SQLite `begin_write()` loops, fan-out requests | Runs on the M:N worker pool; parks on waits without holding an OS thread; counts toward `set_task_limit` (default 16,384) |
| **`spawn_os` / `spawn_os1..3`** | Heavy CPU loops that rarely yield, blocking syscalls (`std/fs`, `std/exec`, or single-statement SQLite queries that wait), or a long-lived producer/coordinator that must stay on its own OS thread | Gets a dedicated OS thread with an 8 MB stack; does **not** count against `set_task_limit`; waiting on a channel or mutex parks that OS thread |

Two small runtime helpers round out the picture:

- **`sync.yield_now()`** — cooperatively yields an M:N task inside a long loop so other ready tasks get a turn.
- **`sync.wait_all(timeout_ms) -> bool`** — blocks the **main thread** until every spawned M:N task *and* every `spawn_os` thread has finished (negative `timeout_ms` = wait forever; returns `true` if all finished before the deadline). Always call `wait_all` from `main` — calling it from inside a spawned task or `spawn_os` thread panics, since a task cannot wait for itself to exit.

Here is a dedicated `spawn_os` producer feeding a capped pool of M:N consumers, joined cleanly with `wait_all`:

```kraken
import "std/sync"
import { Channel } from "std/sync"

fn heavy_producer(out: Channel[int], count: int) {
    // Runs on its own OS thread so CPU-heavy loops never hold an M:N worker thread.
    let mut acc = 1
    for i in 1..count + 1 {
        acc = (acc * 3 + i) % 97
        let _ = out.send(acc)
    }
    out.close_channel()
}

fn consumer(inbox: Channel[int], sums: Channel[int]) {
    let mut subtotal = 0
    while true {
        let v = inbox.recv() else { break }
        subtotal += v
        sync.yield_now()
    }
    let _ = sums.send(subtotal)
}

fn main() {
    sync.set_task_limit(64)
    let work = sync.channel[int](8)
    let sums = sync.channel[int](4)

    sync.spawn_os2(heavy_producer, work.clone_handle(), 10)
    for _ in 0..3 {
        sync.spawn2(consumer, work.clone_handle(), sums.clone_handle())
    }

    let mut total = 0
    for _ in 0..3 {
        let part = sums.recv() else { break }
        total += part
    }

    let done = sync.wait_all(5000)
    print(done, total)
}
//> true 251
```

> **Tip:** If you need to pass more than 3 arguments to `spawn*` or `spawn_os*`, pack them into a small owned struct and pass it with `spawn1` or `spawn_os1` (just like `Work` in [`std/sync`](standard-library.md#sync)).

---

## 5. Compile-time send safety (no borrows across tasks)

Kraken's concurrency safety rule is simple: **only owned values cross task boundaries**.

The compiler rejects `&T`, `&mut T`, `&str`, and any struct, enum, or list containing a borrow whenever you pass it to `spawn*`, `spawn_os*`, `Channel[T]`, `Mutex[T]`, or `Shared[T]`. Because a spawned task can outlive the stack frame that spawned it, refusing borrows at compile time eliminates dangling cross-thread pointers and unsynchronized shared mutation before the program ever builds.

Even when a borrow is tucked inside a struct, Kraken catches it:

```kraken error
import "std/sync"

struct Job {
    label: &str
}

fn run_job(job: Job) {
    print(job.label)
}

fn main() {
    let name = str("resize-avatar")
    sync.spawn1(run_job, Job(label: &name))
}
```

```text
error: cannot send type `Job` across tasks: it contains a borrow that may not outlive the task
```

How to fix it:

- Move an owned value (`str`, `[T]`, owned struct) into the task — or pass `.copy()` if the caller still needs its own copy.
- Wrap read-only data in `sync.shared(val)` and pass `cfg.clone_handle()` so tasks share it without copying.
- Wrap shared mutable data in `sync.mutex(val)` and pass `state.clone_handle()`.

The compiler enforces one more lock guardrail too: `Mutex.with_lock` and `Mutex.with_lock_with` cannot return a borrow pointing into the locked value, because the lock releases the moment the callback returns:

```kraken error
import { Mutex } from "std/sync"

fn leak_ref(n: &mut int) -> &int {
    return n
}

fn main() {
    let m = Mutex[int].new(42)
    let bad = m.with_lock(leak_ref)
    print(*bad)
}
```

```text
error: cannot return type `&i64` from a mutex lock: it contains a borrow that would outlive the lock
```

---

## 6. Concurrency with `std/net` and `std/sqlite`

A few practical habits when combining `std/sync` with sockets and SQLite (see [Building Web Apps](building-web-apps.md) for full HTTP and website patterns):

- **One task per connection (`std/net`):** `listener.accept(...)` and every `TcpStream` call (`connect`, `read`, `write_all`, `write_str`, `close_now`) park only the calling M:N task on the `kqueue`/`epoll` reactor. You can spawn a lightweight task per accepted socket without paying an OS thread per client.
- **Set timeouts on every network call:** always pass a positive `timeout_ms` to `read` / `write_all` / `write_str` so slow or silent clients cannot sit in your task pool forever, and install `net.stop_on_signals()` so `SIGTERM`/`SIGINT` wakes `accept` cleanly before you call `sync.wait_all(...)`.
- **One `Db` connection per writer (`std/sqlite`):** several tasks can read through `std/sqlite`, and a task waiting in `db.begin_write()` (`BEGIN IMMEDIATE`) yields its OS worker thread cleanly instead of blocking the pool. Because each `Db` handle holds a single transaction, `changes()`, and `last_id()`, give each writing task its own `Db.open(...)` connection (or serialize writes through a dedicated writer task over a `Channel`). Never open the same `.db` file through `std/fs` while SQLite has it open.
- **Coming next:** `select` language syntax for waiting on multiple channels at once (the underlying `kr_select` runtime primitive is already built and tested).
