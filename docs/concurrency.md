# Concurrency Guide

How to run functions at the same time with [`std/sync`](std-sync.md): tasks, channels, shared values and locks.

There is no `async` and no `await`. Any function can wait for a channel, a timer or a socket, and only its own task stops.

## Start a task

[`spawn1`](std-sync.md#spawn1) runs a function with one value in a new task. `spawn` takes no value, and `spawn2` and `spawn3` take two and three. For more, put them into a struct.

```kraken
import "std/sync"

fn greet(name: str) { print(f"hello {name}") }

fn main() {
    sync.spawn1(greet, "Ada")
    print(sync.wait_all(5000))
}
//> hello Ada
//> true
```

When `main` ends, the program ends, also if tasks still run. [`wait_all`](std-sync.md#wait_all) waits for them, here for up to 5,000 milliseconds, and gives `false` if that wasn't enough. Only call it in `main`.

A task is light. By default, 16,384 can be alive at once, and another `spawn` waits until one of them ends. [`set_task_limit`](std-sync.md#set_task_limit) changes the number.

## Get a result

`spawn` gives a task. `wait` stops until its function has ended, and gives the result:

```kraken
import "std/sync"

fn load() -> int { return 40 }

fn main() {
    let task = sync.spawn(load)
    print("loading")
    print(task.wait() + 2)
}
//> loading
//> 42
```

[Wait for a result](std-sync.md#wait-for-a-result) has more: functions that can fail, and many tasks at once.

## Send values through a channel

A [channel](std-sync.md#channel) is a queue with two ends. What goes into `sender` comes out of `receiver`, in the same order. Give each task only the end that it needs.

```kraken
import "std/sync"
import Sender from "std/sync"

fn count(out: Sender[int]) {
    for n in 1..4 { let _ = out.send(n) }
}

fn main() {
    let numbers = sync.channel[int](8)
    sync.spawn1(count, numbers.sender)

    while true {
        let n = numbers.receiver.recv() else { break }
        print(n)
    }
}
//> 1
//> 2
//> 3
```

- The `8` is the room in the queue. If it is full, `send` waits, so a fast task can't fill the memory.
- When all senders are gone, `recv` gives what is left, and then `none`. Here that happens when `count` returns.
- When all receivers are gone, `send` gives `false`.

| Want to | Send | Receive |
| :--- | :--- | :--- |
| Wait as long as it takes | [`send`](std-sync.md#sendersend) | [`recv`](std-sync.md#receiverrecv) |
| Not wait at all | [`try_send`](std-sync.md#sendertry_send) | [`try_recv`](std-sync.md#receivertry_recv) |
| Wait for some time | [`send_timeout`](std-sync.md#sendersend_timeout) | [`recv_timeout`](std-sync.md#receiverrecv_timeout) |

After a `none` from `try_recv` or `recv_timeout`, [`has_ended`](std-sync.md#receiverhas_ended) says whether another value can still come.

## Share work between tasks

Several tasks can take jobs from the same channel. Each job goes to one of them. `clone_handle` makes another end of the same channel.

```kraken
import "std/sync"
import { Receiver, Sender } from "std/sync"

struct Job { id: int, n: int }
struct Done { id: int, square: int }

fn work(jobs: Receiver[Job], results: Sender[Done]) {
    while true {
        let job = jobs.recv() else { break }
        let _ = results.send(Done(id: job.id, square: job.n * job.n))
    }
}

fn main() {
    let jobs = sync.channel[Job](8)
    let results = sync.channel[Done](8)
    for _ in 0..4 {
        sync.spawn2(work, jobs.receiver.clone_handle(), results.sender.clone_handle())
    }
    results.sender.close()

    for i in 0..6 { let _ = jobs.sender.send(Job(id: i, n: i + 1)) }
    jobs.sender.close()

    let mut squares = [0; 6]
    while true {
        let done = results.receiver.recv() else { break }
        squares[done.id] = done.square
    }
    print(squares)
}
//> [1, 4, 9, 16, 25, 36]
```

> **Close the senders that you don't need.** `main` keeps the first sender of each channel. Without the two `close()` lines, the tasks and `main` would wait for each other forever.

## Read the same value

[`Shared`](std-sync.md#shared-1) lets tasks read one value without a copy for each of them. `clone_handle` gives another task access, and `get` borrows the value.

```kraken
import "std/sync"
import { Sender, Shared } from "std/sync"

struct Pricing { currency: str, tax: int }

fn price(pricing: Shared[Pricing], amount: int, out: Sender[int]) {
    let _ = out.send(amount + amount * pricing.get().tax / 100)
}

fn main() {
    let pricing = sync.shared(Pricing(currency: "EUR", tax: 10))
    let prices = sync.channel[int](4)
    for amount in [50, 100, 200] {
        sync.spawn3(price, pricing.clone_handle(), amount, prices.sender.clone_handle())
    }
    prices.sender.close()

    let mut total = 0
    while true { total += prices.receiver.recv() else { break } }
    print(total, pricing.get().currency)
}
//> 385 EUR
```

## Change the same value

A [`Mutex`](std-sync.md#mutex-1) lets one task at a time change a value. You give it a function, and it is locked while that function runs. So nobody can forget to unlock it.

```kraken
import "std/sync"
import Mutex from "std/sync"

struct Stats { ok: int, failed: int }

fn add(stats: &mut Stats, ok: bool) {
    if ok { stats.ok += 1 } else { stats.failed += 1 }
}

fn summary(stats: &mut Stats) -> str { return f"{stats.ok} ok, {stats.failed} failed" }

fn check(id: int, stats: Mutex[Stats]) { stats.update_with(id % 3 != 0, add) }

fn main() {
    let stats = sync.mutex(Stats(ok: 0, failed: 0))
    for id in 0..6 { sync.spawn2(check, id, stats.clone_handle()) }

    let _ = sync.wait_all(5000)
    print(stats.with_lock(summary))
}
//> 4 ok, 2 failed
```

| Want to | Method |
| :--- | :--- |
| Change the value | [`update`](std-sync.md#mutexupdate), or [`update_with`](std-sync.md#mutexupdate_with) with one more argument |
| Get something out of it | [`with_lock`](std-sync.md#mutexwith_lock), or [`with_lock_with`](std-sync.md#mutexwith_lock_with) |
| Put in another value | [`set`](std-sync.md#mutexset), or [`swap`](std-sync.md#mutexswap) to get the old one |

Locking a mutex again inside its own function is a [panic](ref-panics.md). Keep these functions short, because other tasks wait for them.

## What a task may get

A task can live longer than the function that started it. So the compiler refuses to send a borrow such as `&str`, also inside a struct or a list:

```kraken error
import "std/sync"

struct Job { label: &str }

fn run(job: Job) { print(job.label) }

fn main() {
    let name = str("resize")
    sync.spawn1(run, Job(label: &name))
}
```

```text
error: cannot send `Job` across tasks
  = help: send owned data without borrows instead
```

- Send the value itself, or a `.copy()` of it.
- To let several tasks read it, use a `Shared`.
- To let several tasks change it, use a `Mutex`.

This is why two tasks can never change the same memory at once.

A mutex doesn't let a borrow of its value out either, because it would still be there after the lock:

```kraken error
import Mutex from "std/sync"

fn leak(n: &mut int) -> &int { return n }

fn main() {
    let m = Mutex[int].new(42)
    let bad = m.with_lock(leak)
    print(*bad)
}
```

```text
error: cannot return `&i64` from a mutex lock
  = help: return owned data without borrows instead
```

## Tasks and threads

Tasks share a few threads of the system. A task that waits for a channel, a mutex, a timer or a socket gives its thread to another one. Reading a file, running a program or a long calculation doesn't, so these can hold up other tasks.

| Use | For |
| :--- | :--- |
| [`spawn`](std-sync.md#spawn) | Nearly everything: connections, requests, timers, pipelines |
| [`spawn_os`](std-sync.md#spawn_os) | Long calculations, and code that blocks for a long time, such as `std/exec` |

`spawn_os` makes a thread of its own. It has the same forms, `spawn_os1` to `spawn_os3`, and works with the same channels.

In a long loop in a task, [`yield_now`](std-sync.md#yield_now) lets other tasks run in between.

## After a panic

A [panic](ref-panics.md) in a task ends only that task. What it owns closes, and the others go on. A `wait` for its result is a panic too. The exit code of the program isn't 0 after that.

The whole program ends if the panic is in `main`, or while the task holds a [`Mutex`](std-sync.md#mutex). To go on in the same task, call the function with [`catch_panic`](std-sync.md#catch_panic).

## With sockets and databases

- Start one task for each connection, and always give `read` and `write_all` a timeout. Otherwise a silent client keeps its task forever.
- [`net.stop_on_signals`](std-net.md#stop_on_signals) wakes up `accept` when the program should stop. Then call `wait_all`, so that open requests can finish.
- Give each task that writes to a database its own [`Db.open`](std-sqlite.md#dbopen).
