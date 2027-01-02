# std/sync

Runs functions at the same time, and lets them work together. The [Concurrency Guide](concurrency.md) explains how to use it.

## Which one?

| Need | Use |
| :--- | :--- |
| Run something at the same time | [`spawn`](#spawn) |
| Run a function and get its result later | [`spawn`](#spawn) and [`wait`](#wait-for-a-result) |
| Send values from one task to another | [`channel`](#channel) |
| Change one value from several tasks | [`mutex`](#mutex) |
| Read one value from several tasks | [`shared`](#shared) |
| Wait for all tasks | [`wait_all`](#wait_all) |
| Go on after a panic | [`catch_panic`](#catch_panic) |

## Example

Four tasks calculate, and send their results back through a channel:

```kraken
import "std/sync"
import { Sender, Shared } from "std/sync"

fn work(n: int, factors: Shared[[int]], results: Sender[int]) {
    let mut sum = 0
    for factor in factors.get() { sum += n * factor }
    let _ = results.send(sum)
}

fn main() {
    let factors = sync.shared([1, 10, 100])
    let results = sync.channel[int](4)
    for n in 0..4 {
        sync.spawn3(work, n, factors.share(), results.sender.share())
    }
    results.sender.close()

    let mut total = 0
    for sum in results.receiver { total += sum }
    print(total, sync.wait_all(5000))
}
//> 666 true
```

`results.sender.close()` closes the sender that `main` still has. When the last one is gone, the loop ends.

## Wait for a result

`spawn` gives a task, and `wait` gives the result of its function:

```kraken
import "std/sync"

fn squares() -> int {
    let mut sum = 0
    for n in 0..1000 { sum += n * n }
    return sum
}

fn names() -> [str] fails str { return ["Ada", "Alan"] }

fn main() fails str {
    let sum = sync.spawn(squares)
    let list = sync.spawn(names)
    print(sum.wait(), try list.wait())

    print(sync.wait_each([sync.spawn(squares), sync.spawn(squares)]))
}
//> 332833500 ["Ada", "Alan"]
//> [332833500, 332833500]
```

- If the function can fail, so can `wait`. Use [`try` or `else`](ref-errors.md) as for a normal call.
- `wait_each` waits for a list of tasks and gives the results in the same order. If one of them fails, it still waits for all, and then fails with the first error in the list.
- If the task had a [panic](ref-panics.md), `wait` is a panic too. `wait_each` then doesn't wait for the others.
- Without `wait`, the task still runs to its end, and its result is dropped.
- A function that can fail needs a `wait`. `sync.spawn(names)` alone is [an error](ref-compiler-errors.md#lost-task-error), because nobody would see what went wrong. If you keep the task in a variable and never wait, the error is lost.
- The type is `Task[int]`, or `Task[int fails str]` for a function that can fail, and `Task[void]` for one without a result.

For a function that needs values, write a [closure](ref-closures.md). What it uses moves into the task, and numbers are copied:

```kraken
import "std/sync"

fn letters(text: &str) -> int { return text.len() as int }

fn main() {
    let text = str("a long text")
    let n = sync.spawn(|| letters(&text))
    print(n.wait())
}
//> 11
```

If you still need the value outside, give the task a `.copy()` or a [`Shared`](#shared-1).

Only `spawn` and `spawn_os` give a task to wait for. `spawn1`, `spawn2` and `spawn3` don't.

## Change a value from several tasks

```kraken
import "std/sync"

fn main() {
    let total = sync.mutex(0)
    for n in 1..5 {
        let total = total.share()
        sync.spawn(|| total.update(|all| *all += n))
    }
    let _ = sync.wait_all(5000)
    print(total.with_lock(|all| *all))
}
//> 10
```

The value is locked while the closure runs. It can use, change and [give away](ref-closures.md#in-a-lock) what is around it.

If the closure can fail, so can the call:

```kraken
import "std/sync"

fn take(left: &mut int) -> int fails str {
    if left == 0 { fail "none left" }
    *left -= 1
    return left
}

fn main() {
    let seats = sync.mutex(1)
    for _ in 0..2 {
        let left = seats.with_lock(|n| try take(n)) else err {
            print("error:", err)
            continue
        }
        print(left, "left")
    }
}
//> 0 left
//> error: none left
```

An error frees the lock too. What the closure has changed before the error stays changed.

## share

`share()` gives another handle for the same thing, so that another task can use it too. Nothing is copied. These have it:

- the ends of a channel, [`Sender`](#sendershare) and [`Receiver`](#receivershare)
- [`Mutex`](#mutexshare) and [`Shared`](#sharedshare)
- connections: [`TcpStream`](std-net.md#tcpstreamshare), [`TlsStream`](std-tls.md#tlsstreamshare) and [`Connection`](std-http.md#connectionshare)
- [`TlsServer`](std-tls.md#tlsservershare) and [`Trust`](std-tls.md#trustshare)

A struct of your own has no `share()`. [Put it into a `Shared`](ownership-and-borrowing.md#share-a-struct) first, or give the task a `.copy()`.

`share()` was called `clone_handle()` before 0.5.0. The old name still works, and `kraken lint --fix` changes it.

## Tasks

A task is light, so a program can have thousands. They share a few threads of the system. When a task waits for a channel, a socket or a lock, another one runs. For code that is busy or blocked for a long time, [`spawn_os`](#spawn_os) makes a thread of its own.

When `main` ends, the program ends, and tasks that still run are cut off. Call `wait_all` first.

## What can be sent

A task can live longer than the function that started it. So a value with a pointer in it, such as a `&str`, can't be sent. Send a copy, or a [`Shared`](#shared-1). Because of this rule, two tasks can never change the same value without a lock.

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
error: cannot send `&str` across tasks
  = help: send owned data without borrows instead
```

## Reference

Everything in `std/sync`:

| Name | What it is |
| :--- | :--- |
| [`spawn`](#spawn) | Runs `f` in a new lightweight M:N task on the worker pool. |
| [`spawn1`](#spawn1) | Runs `f(arg)` in a new lightweight M:N task, moving `arg` into the task. |
| [`spawn2`](#spawn2) | Runs `f(a, b)` in a new lightweight M:N task, moving `a` and `b` into the task. |
| [`spawn3`](#spawn3) | Runs `f(a, b, c)` in a new lightweight M:N task, moving `a`, `b`, and `c` into the task. |
| [`spawn_os`](#spawn_os) | Runs `f` on its own dedicated OS thread. |
| [`spawn_os1`](#spawn_os1) | Runs `f(arg)` on its own dedicated OS thread, moving `arg` into the thread. |
| [`spawn_os2`](#spawn_os2) | Runs `f(a, b)` on its own dedicated OS thread, moving `a` and `b` into the thread. |
| [`spawn_os3`](#spawn_os3) | Runs `f(a, b, c)` on its own dedicated OS thread, moving `a`, `b`, and `c` into the thread. |
| [`catch_panic`](#catch_panic) | Runs a function and returns its result, or `none` if it had a panic, such as for an index that is too large. |
| [`yield_now`](#yield_now) | Cooperatively yields the current task so other ready tasks can run. |
| [`sleep_ms`](#sleep_ms) | Sleeps the current task for at least `ms` milliseconds without blocking a worker OS thread. |
| [`wait_all`](#wait_all) | Waits up to `timeout_ms` (negative for no limit) until all spawned tasks and OS threads finish. |
| [`wait_each`](#wait_each) | Waits for all these tasks, and returns their results in the same order. |
| [`set_task_limit`](#set_task_limit) | Sets how many tasks can be open at the same time, at least 1. |
| [`channel`](#channel) | Creates a channel with room for `room` values that nobody has taken yet (`room >= 1`). |
| [`mutex`](#mutex) | Creates a new mutex guarding `val` (inferring `T` from `val`). |
| [`shared`](#shared) | Creates a new shared immutable value (inferring `T` from `val`). |
| [`Task`](#task) | A started task that gives a `T`. |
| [`Channel`](#channel-1) | A queue between tasks with two ends: what one task sends into `sender`, another one takes out of `receiver`, in the same order. |
| [`NotSent`](#notsent) | Why `try_send` or `send_timeout` could not send a value. |
| [`Sender`](#sender) | The end of a channel that values go into. |
| [`NotReceived`](#notreceived) | Why `try_recv` or `recv_timeout` got no value. |
| [`Receiver`](#receiver) | The end of a channel that values come out of. |
| [`Mutex`](#mutex-1) | A task-aware mutex protecting an owned value of type `T`. |
| [`Shared`](#shared-1) | An atomically reference-counted immutable value shared across tasks without copying. |

## Functions

### spawn

```api
fn spawn[R](f: fn() -> R) -> Task[R]
```

Runs `f` in a new lightweight M:N task on the worker pool. `wait` on the task gives its result:

```api
let task = sync.spawn(|| count_words(&text))
print(task.wait())
```

What the closure uses moves into the task, and numbers are copied. For anything that is still needed outside, give it
a `.copy()` or a `sync.shared(..)`.

Without `wait`, the task still runs to its end.

### spawn1

```api
fn spawn1[A](f: fn(A), arg: A)
```

Runs `f(arg)` in a new lightweight M:N task, moving `arg` into the task.

### spawn2

```api
fn spawn2[A, B](f: fn(A, B), a: A, b: B)
```

Runs `f(a, b)` in a new lightweight M:N task, moving `a` and `b` into the task.

### spawn3

```api
fn spawn3[A, B, C](f: fn(A, B, C), a: A, b: B, c: C)
```

Runs `f(a, b, c)` in a new lightweight M:N task, moving `a`, `b`, and `c` into the task.

### spawn_os

```api
fn spawn_os[R](f: fn() -> R) -> Task[R]
```

Runs `f` on its own dedicated OS thread. Its result is a task, as with `spawn`.

### spawn_os1

```api
fn spawn_os1[A](f: fn(A), arg: A)
```

Runs `f(arg)` on its own dedicated OS thread, moving `arg` into the thread.

### spawn_os2

```api
fn spawn_os2[A, B](f: fn(A, B), a: A, b: B)
```

Runs `f(a, b)` on its own dedicated OS thread, moving `a` and `b` into the thread.

### spawn_os3

```api
fn spawn_os3[A, B, C](f: fn(A, B, C), a: A, b: B, c: C)
```

Runs `f(a, b, c)` on its own dedicated OS thread, moving `a`, `b`, and `c` into the thread.

### catch_panic

```api
fn catch_panic[T, R, E](f: fn(T) -> R fails E, value: T) -> R? fails E
```

Runs a function and returns its result, or `none` if it had a panic, such as for an index that is too large. If it has
no result, this returns a `bool` instead: `true` if there was no panic.

```api
let answer = sync.catch_panic(|| answer_to(&request)) else { return }
```

An error isn't a panic: if the closure can fail, so can this call, with the same error. Handle that first, and then the
`none`: `(try sync.catch_panic(|| try answer_to(&request))) else { return }`.

The closure can use what is around it, but not change it, because that could be half changed after a panic. A
function with one parameter gets its value after it: `sync.catch_panic(f, value)`.

The message of the panic is still written. Everything that the function owned is closed, and then the program goes on
after this call. In the end, its exit code is 1. A panic while a `Mutex` is locked still ends the program,
because the value in it can be half changed.

In a `test`, a panic on purpose doesn't make the test fail: `assert(!sync.catch_panic(|| check(-1)))`.

### yield_now

```api
fn yield_now()
```

Cooperatively yields the current task so other ready tasks can run.

### sleep_ms

```api
fn sleep_ms(ms: int)
```

Sleeps the current task for at least `ms` milliseconds without blocking a worker OS thread.

### wait_all

```api
fn wait_all(timeout_ms: int) -> bool
```

Waits up to `timeout_ms` (negative for no limit) until all spawned tasks and OS threads finish.
Returns `true` if all tasks finished before the timeout.

### wait_each

```api
fn wait_each[T](tasks: [Task[T]]) -> [T]
```

Waits for all these tasks, and returns their results in the same order. If some of them fail, this still waits for
all, and then fails with the first error in the list. If one had a panic, this is a panic too.

### set_task_limit

```api
fn set_task_limit(limit: usize)
```

Sets how many tasks can be open at the same time, at least 1. One more `spawn` waits until one of them has ended.
If each of them waits for another one to end, that `spawn` is a panic.

Without this, it is 65,536 on macOS. On Linux it is a quarter of `vm.max_map_count`, but at least 16,384 and at
most 65,536.

### channel

```api
fn channel[T](room: usize) -> Channel[T]
```

Creates a channel with room for `room` values that nobody has taken yet (`room >= 1`).

### mutex

```api
fn mutex[T](val: T) -> Mutex[T]
```

Creates a new mutex guarding `val` (inferring `T` from `val`).

### shared

```api
fn shared[T](val: T) -> Shared[T]
```

Creates a new shared immutable value (inferring `T` from `val`).

## Task

```api
struct Task[T]
```

A started task that gives a `T`. For a function without a result, that is `Task[void]`, and for one that can fail
`Task[int fails str]`.

### Task.wait

```api
fn wait(self) -> T
```

Waits until the task has ended, and returns its result. If the function of the task can fail, so does this:
`try task.wait()`. If the task had a panic, there is no result, so this is a panic too.

### Task.close

```api
auto fn close(self)
```

Stops caring about the result. The task still runs to its end. This also happens by itself when the task goes
out of scope.

## Channel

```api
struct Channel[T]
```

A queue between tasks with two ends: what one task sends into `sender`, another one takes out of
`receiver`, in the same order. Give each task only the end that it needs, because the queue ends when
one side is gone:

```api
let jobs = sync.channel[str](8)
sync.spawn1(work, jobs.receiver)
for name in names {
    if !jobs.sender.send(str(name)) { return }
}
jobs.sender.close()
```

Here, `work` gets `none` from `recv` after the last job. Without the last line, or if `work` had a clone
of `sender`, it would wait forever.

| Field | Meaning |
| :--- | :--- |
| `sender: Sender[T]` | The end that values go into. |
| `receiver: Receiver[T]` | The end that values come out of. |

### Channel.new

```api
fn new(room: usize) -> Channel[T]
```

Creates a channel with room for `room` values that nobody has taken yet (`room >= 1`).

## NotSent

```api
enum NotSent[T]
```

Why `try_send` or `send_timeout` could not send a value. The value is still in it: `value()` gives it back.

| Variant | Meaning |
| :--- | :--- |
| `Full(value: T)` | There was no room. Only `try_send` fails with this. |
| `TimedOut(value: T)` | There was no room before the time was over. Only `send_timeout` fails with this. |
| `NoReceiver(value: T)` | All receivers are gone, so nothing can be sent any more. |

### NotSent.value

```api
fn value(self) -> T
```

The value that was not sent.

## Sender

```api
struct Sender[T]
```

The end of a channel that values go into. When the last one is gone, also because its task has crashed,
the receivers get what is left and then `none`.

### Sender.send

```api
fn send(&self, val: T) -> bool
```

Sends `val`, waiting while there is no room. Returns `false` if all receivers are gone, and then `val` is
dropped. `send_timeout(val, -1)` waits in the same way and gives the value back.

### Sender.try_send

```api
fn try_send(&self, val: T) fails NotSent[T]
```

Sends `val` if there is room now. If not, the error has the value: see `NotSent`.

### Sender.send_timeout

```api
fn send_timeout(&self, val: T, timeout_ms: int) fails NotSent[T]
```

Sends `val`, waiting up to `timeout_ms` for room (negative for no limit). If it can't, the error has the
value: see `NotSent`.

### Sender.share

```api
fn share(&self) -> Sender[T]
```

Returns another sender for the same channel, for another task. The receivers only get `none` when all
senders are gone, so close the ones that you don't need any more.

### Sender.close

```api
auto fn close(self)
```

Closes this sender. This also happens by itself when it goes out of scope.

## NotReceived

```api
enum NotReceived
```

Why `try_recv` or `recv_timeout` got no value.

| Variant | Meaning |
| :--- | :--- |
| `Empty` | There is nothing now. Only `try_recv` fails with this. |
| `TimedOut` | Nothing came before the time was over. Only `recv_timeout` fails with this. |
| `NoSender` | All senders are gone and nothing is left, so nothing can come any more. |

## Receiver

```api
struct Receiver[T]
```

The end of a channel that values come out of. A loop `for x in c.receiver` reads all of them. Several tasks can
have one, and each value goes to one of them. When the last one is gone, nothing can be sent any more, and the
values that are left are dropped.

### Receiver.recv

```api
fn recv(&self) -> T?
```

Takes the next value, waiting if there is none. Returns `none` when all senders are gone and nothing is left.
To read everything, write `for x in c.receiver`.

### Receiver.try_recv

```api
fn try_recv(&self) -> T fails NotReceived
```

Takes the next value if there is one now. If not, the error says why: see `NotReceived`. To do nothing then, write
`if let x = c.receiver.try_recv() { ... } else _ {}`.

### Receiver.recv_timeout

```api
fn recv_timeout(&self, timeout_ms: int) -> T fails NotReceived
```

Takes the next value, waiting up to `timeout_ms` (negative for no limit). If none comes, the error says
why: see `NotReceived`.

### Receiver.has_ended

```api
fn has_ended(&self) -> bool
```

Whether all senders are gone and nothing is left. Once this is true, it stays true.

### Receiver.share

```api
fn share(&self) -> Receiver[T]
```

Returns another receiver for the same channel, for another task.

### Receiver.close

```api
auto fn close(self)
```

Closes this receiver. This also happens by itself when it goes out of scope.

## Mutex

```api
struct Mutex[T]
```

A task-aware mutex protecting an owned value of type `T`.

Use `share` to share the mutex across tasks. When the last handle closes,
the inner value is dropped and the mutex is freed.

### Mutex.new

```api
fn new(val: T) -> Mutex[T]
```

Creates a new mutex guarding `val`.

### Mutex.update

```api
fn update[E](&self, f: &mut fn(&mut T) fails E) fails E from f, self
```

Locks the mutex, runs `f` with mutable access to the guarded value, and unlocks: `users.update(|all| all.push(user))`.

If `f` can fail, so can this: `try users.update(|all| { all.push(try read_user()) })`. An error frees the lock too,
and what `f` has changed by then stays changed.

### Mutex.update_with

```api
fn update_with[A, E](&self, arg: A, f: &mut fn(&mut T, A) fails E) fails E from f, arg, self
```

Locks the mutex, runs `f` with mutable access to the guarded value and `arg`, and unlocks. If `f` can fail, so can
this, as with `update`.

### Mutex.with_lock

```api
fn with_lock[R, E](&self, f: &mut fn(&mut T) -> R fails E) -> R from f, self fails E from f, self
```

Locks the mutex, runs `f` with mutable access to the guarded value, unlocks, and returns its result:
`users.with_lock(|all| all.len())`. The result can't point into the value.

If `f` can fail, so can this: `let id = try db.with_lock(|db| try add_user(db, name))`. An error frees the lock too,
and what `f` has changed by then stays changed.

### Mutex.with_lock_with

```api
fn with_lock_with[A, R, E](&self, arg: A, f: &mut fn(&mut T, A) -> R fails E) -> R from f, arg, self fails E from f, arg, self
```

Locks the mutex, runs `f` with mutable access to the guarded value and `arg`, unlocks, and returns its result. If
`f` can fail, so can this, as with `with_lock`.

### Mutex.set

```api
fn set(&self, val: T)
```

Replaces the guarded value with `val` and drops the previous value after unlocking.

### Mutex.swap

```api
fn swap(&self, val: T) -> T
```

Replaces the guarded value with `val` and returns the previous value.

### Mutex.share

```api
fn share(&self) -> Mutex[T]
```

Creates another handle referring to the same underlying mutex.

### Mutex.close

```api
auto fn close(self)
```

Releases this handle (also runs automatically at end of scope).

## Shared

```api
struct Shared[T]
```

An atomically reference-counted immutable value shared across tasks without copying.

### Shared.new

```api
fn new(val: T) -> Shared[T]
```

Moves `val` into a new shared allocation.

### Shared.share

```api
fn share(&self) -> Shared[T]
```

Creates another handle referring to the same underlying shared value.

### Shared.get

```api
fn get(&self) -> &T
```

Borrows the shared value without copying.

### Shared.close

```api
auto fn close(self)
```

Releases this handle, dropping the value when the last owner closes (also runs automatically at end of scope).
