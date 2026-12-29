# Concurrency Guide

How to run functions at the same time with [`std/sync`](std-sync.md): tasks, channels, shared values and locks.

There is no `async` and no `await`. Any function can wait for a channel, a timer or a socket, and only its own task stops.

## Start a task

[`spawn`](std-sync.md#spawn) runs a function or a [closure](ref-closures.md) in a new task. What a closure uses moves into the task, and numbers are copied.

```kraken
import "std/sync"

fn greet(name: str) { print(f"hello {name}") }

fn main() {
    let name = str("Ada")
    sync.spawn(|| greet(name))
    print(sync.wait_all(5000))
}
//> hello Ada
//> true
```

When `main` ends, the program ends, also if tasks still run. [`wait_all`](std-sync.md#wait_all) waits for them, here for up to 5,000 milliseconds, and gives `false` if that wasn't enough. Only call it in `main`.

A task is light. On macOS, 65,536 can be open at once, and on Linux between 16,384 and 65,536, depending on the system. One more `spawn` waits until one of them has ended, so a program can start any number of tasks that don't wait for each other. [`set_task_limit`](std-sync.md#set_task_limit) changes the number.

If every open task waits for another one to end, none of them can go on. That can happen in a recursion that starts a task at each level and goes too deep. Then the next `spawn` is a [panic](ref-panics.md), which says `too many tasks`.

`spawn1`, `spawn2` and `spawn3` do the same with a function and its values: `sync.spawn1(greet, "Ada")`. But they give no task to wait for, so they are for functions without a result.

## Get a result

`spawn` gives a task. `wait` stops until its function has ended, and gives the result:

```kraken
import "std/sync"

fn load(id: int) -> int { return id * 10 }

fn main() {
    let id = 4
    let task = sync.spawn(|| load(id))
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
    for n in numbers.receiver { print(n) }
}
//> 1
//> 2
//> 3
```

- The `8` is the room in the queue. If it is full, `send` waits, so a fast task can't fill the memory.
- `for n in numbers.receiver` waits for each value. It ends when all senders are gone and everything is read. Here that happens after `count` returns.
- [`recv`](std-sync.md#receiverrecv) takes a single value, or gives `none` at the end. Use it if you need only one, as in `let first = numbers.receiver.recv() else 0`.
- When all receivers are gone, `send` gives `false`.

| Want to | Send | Receive |
| :--- | :--- | :--- |
| Wait as long as it takes | [`send`](std-sync.md#sendersend) | [`recv`](std-sync.md#receiverrecv) |
| Not wait at all | [`try_send`](std-sync.md#sendertry_send) | [`try_recv`](std-sync.md#receivertry_recv) |
| Wait for some time | [`send_timeout`](std-sync.md#sendersend_timeout) | [`recv_timeout`](std-sync.md#receiverrecv_timeout) |

The functions in the last two rows can [fail](ref-errors.md), and the error says why:

| | [`NotSent`](std-sync.md#notsent) | [`NotReceived`](std-sync.md#notreceived) |
| :--- | :--- | :--- |
| Right now | `Full`: there is no room | `Empty`: nothing is there |
| The time is over | `TimedOut` | `TimedOut` |
| Never again | `NoReceiver`: all receivers are gone | `NoSender`: all senders are gone, and nothing is left |

With [`if let`](ref-if.md#if-let-with-a-call-that-can-fail), a task can take a job if one is there, and do something else if not:

```kraken
import "std/sync"

fn main() {
    let jobs = sync.channel[str](4)
    let _ = jobs.sender.send("job 1")
    for _ in 0..2 {
        if let job = jobs.receiver.try_recv() {
            print("run", job)
        } else err {
            print("no job:", err)
        }
    }
}
//> run job 1
//> no job: Empty
```

With a time limit of 0, `send_timeout` and `recv_timeout` try once and then fail with `TimedOut`. With a negative one, they wait as long as it takes.

A loop that waits with a time limit should only end after `NoSender`. With `else { break }`, it would already end at the first pause, and miss what comes later:

```kraken
import "std/sync"

fn main() {
    let news = sync.channel[str](8)
    let sender = news.sender
    sync.spawn(|| {
        let _ = sender.send("first")
        sync.sleep_ms(300)
        let _ = sender.send("second")
    })

    let mut pauses = 0
    while true {
        let line = news.receiver.recv_timeout(100) else err {
            when err {
                NoSender { break }
                _ { pauses += 1; continue }
            }
        }
        print(line)
    }
    print("had to wait:", pauses > 0)
}
//> first
//> second
//> had to wait: true
```

If the values can be `none` themselves, as in a `Channel[int?]`, write `else err { ... }` or `else _ { ... }` here, because a plain `else` could mean [both](ref-optionals.md#an-optional-and-an-error).

## Share work between tasks

Several tasks can take jobs from the same channel. Each job goes to one of them. [`share`](std-sync.md#share) makes another end of the same channel.

```kraken
import "std/sync"
import { Receiver, Sender } from "std/sync"

struct Job { id: int, n: int }
struct Done { id: int, square: int }

fn work(jobs: Receiver[Job], results: Sender[Done]) {
    for job in jobs {
        let _ = results.send(Done(id: job.id, square: job.n * job.n))
    }
}

fn main() {
    let jobs = sync.channel[Job](8)
    let results = sync.channel[Done](8)
    for _ in 0..4 {
        sync.spawn2(work, jobs.receiver.share(), results.sender.share())
    }
    results.sender.close()

    for i in 0..6 { let _ = jobs.sender.send(Job(id: i, n: i + 1)) }
    jobs.sender.close()

    let mut squares = [0; 6]
    for done in results.receiver { squares[done.id] = done.square }
    print(squares)
}
//> [1, 4, 9, 16, 25, 36]
```

> **Close the senders that you don't need.** `main` keeps the first sender of each channel. Without the two `close()` lines, the loops would never end, and the tasks and `main` would wait for each other forever. [`kraken lint`](tool-lint.md#waits-forever) finds such a loop if the same function still has the sender.

## Read the same value

[`Shared`](std-sync.md#shared-1) lets tasks read one value without a copy for each of them. `share` gives another task access, and `get` borrows the value.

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
        sync.spawn3(price, pricing.share(), amount, prices.sender.share())
    }
    prices.sender.close()

    let mut total = 0
    for cost in prices.receiver { total += cost }
    print(total, pricing.get().currency)
}
//> 385 EUR
```

## Change the same value

A [`Mutex`](std-sync.md#mutex-1) lets one task at a time change a value. You give it a [closure](ref-closures.md#in-a-lock), and it is locked while that runs. So nobody can forget to unlock it.

```kraken
import "std/sync"

struct Stats { ok: int, failed: int }

fn main() {
    let stats = sync.mutex(Stats(ok: 0, failed: 0))
    for id in 0..6 {
        let stats = stats.share()
        sync.spawn(|| stats.update(|all| {
            if id % 3 != 0 { all.ok += 1 } else { all.failed += 1 }
        }))
    }

    let _ = sync.wait_all(5000)
    print(stats.with_lock(|all| f"{all.ok} ok, {all.failed} failed"))
}
//> 4 ok, 2 failed
```

| Want to | Method |
| :--- | :--- |
| Change the value | [`update`](std-sync.md#mutexupdate) |
| Get something out of it | [`with_lock`](std-sync.md#mutexwith_lock) |
| Put in another value | [`set`](std-sync.md#mutexset), or [`swap`](std-sync.md#mutexswap) to get the old one |

Locking a mutex again inside its own closure is a [panic](ref-panics.md). Keep these closures short, because other tasks wait for them.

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
error: cannot return `&int` from a mutex lock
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
