# std/net

Connections over the network: TCP, UDP and Unix sockets. For web servers, use [`std/http`](std-http.md), and for encrypted connections [`std/tls`](std-tls.md).

## Send and receive

```kraken
import "std/net"
import "std/sync"

fn answer(listener: net.TcpListener) {
    let mut stream = listener.accept(5000) else _ { return }
    let mut bytes: [u8] = []
    let _ = stream.read(&mut bytes, 1024, 5000) else _ { return }
    stream.write_all(&bytes, 5000) else _ { return }
}

fn main() fails str {
    let listener = try net.TcpListener.bind("127.0.0.1", 0)
    let port = listener.port()
    sync.spawn1(answer, listener)

    let mut stream = try net.TcpStream.connect("127.0.0.1", port, 5000)
    try stream.write_str("ping", 5000)
    let mut bytes: [u8] = []
    let _ = try stream.read(&mut bytes, 1024, 5000)
    print(str.from_utf8(bytes) else "")
}
//> ping
```

- The port 0 picks one that is free.
- Every timeout is in milliseconds. A negative one means no limit.
- `read` adds to the end of the list and gives the number of bytes. 0 means that the other side has finished.
- Sockets [close by themselves](ref-closing.md).
- In a [task](concurrency.md), waiting only stops that task.

## Read and write at the same time

`clone_handle` gives another task a handle for the same connection. So one can wait for what arrives while the other one writes:

```kraken
import "std/net"
import "std/sync"

fn echo(listener: net.TcpListener) {
    let mut stream = listener.accept(5000) else _ { return }
    while true {
        let mut bytes: [u8] = []
        let size = stream.read(&mut bytes, 1024, 5000) else _ { return }
        if size == 0 { return }
        stream.write_all(&bytes, 5000) else _ { return }
    }
}

fn read_all(stream: net.TcpStream) -> str {
    let mut stream = stream
    let mut bytes: [u8] = []
    while true {
        let size = stream.read(&mut bytes, 1024, 5000) else _ { break }
        if size == 0 { break }
    }
    return str.from_utf8(bytes) else _ { return str("") }
}

fn main() fails str {
    let listener = try net.TcpListener.bind("127.0.0.1", 0)
    let port = listener.port()
    sync.spawn(|| echo(listener))

    let mut stream = try net.TcpStream.connect("127.0.0.1", port, 5000)
    let reader = stream.clone_handle()
    let answer = sync.spawn(|| read_all(reader))
    for word in ["one ", "two ", "three"] { try stream.write_str(word, 5000) }
    try stream.shutdown_write()
    print(answer.wait())
}
//> one two three
```

- **Any number of tasks can write.** What one `write_all` sends stays together, and the next one waits for it.
- **Only one should read,** because whoever reads first gets the next bytes.
- **The connection closes** with its last handle. [`shutdown`](#tcpstreamshutdown) ends it at once for all of them.

## Many silent connections

A task that waits for a connection needs about 12 KB on Linux, and 16 KB on a Mac. With [`park_with`](#tcpstreampark_with), the connection waits without a task, and that needs about 0.5 KB. When something arrives, a function goes on in a new task:

```kraken
import "std/net"
import WakeReason from "std/net"
import "std/sync"

fn answer(stream: net.TcpStream, count: int, reason: WakeReason) {
    if reason != WakeReason.Ready { return }
    let mut stream = stream
    let mut bytes: [u8] = []
    let size = stream.read(&mut bytes, 1024, 5000) else _ { return }
    if size == 0 { return }
    stream.write_str(f"message {count}\n", 5000) else _ { return }
    stream.park_with(60000, count + 1, answer)
}

fn main() fails str {
    let listener = try net.TcpListener.bind("127.0.0.1", 0)
    let port = listener.port()
    sync.spawn(|| {
        let stream = listener.accept(5000) else _ { return }
        stream.park_with(60000, 1, answer)
    })

    let mut stream = try net.TcpStream.connect("127.0.0.1", port, 5000)
    for _ in 0..3 {
        try stream.write_str("hello", 5000)
        let mut bytes: [u8] = []
        let _ = try stream.read(&mut bytes, 1024, 5000)
        print((str.from_utf8(bytes) else _ { return }).trim())
    }
}
//> message 1
//> message 2
//> message 3
```

- **The function gets** the connection, your value, here `count`, and a [`WakeReason`](#wakereason). [`park`](#tcpstreampark) is the same without a value.
- **It always runs exactly once,** so `park_with` can't fail. Whatever has to be cleaned up belongs there.
- **`Ready` can also mean the end.** If the other side has left, `read` gives 0 or fails. `TimedOut` comes after the time, and `Closed` if this connection was closed already, or if the system has no room to wait.
- **Read everything first.** Only what arrives later starts the function.
- **To wait for room to write,** there is [`park_writing_with`](#tcpstreampark_writing_with).

## Stop cleanly

[`stop_on_signals`](#stop_on_signals) lets a server finish after Ctrl+C: every waiting `accept` ends with an error, and [`stopping`](#stopping) is `true`.

## Reference

Everything in `std/net`:

| Name | What it is |
| :--- | :--- |
| [`stop_on_signals`](#stop_on_signals) | Installs SIGTERM/SIGINT handlers that wake `TcpListener.accept`, `UnixListener.accept`, `wait`, `UdpSocket.recv_from_or_stop`, and parked connections with a stop event. |
| [`stop`](#stop) | Signals all waiting `TcpListener.accept`, `UnixListener.accept`, `wait`, `UdpSocket.recv_from_or_stop`, and parked connections in this process to stop. |
| [`stopping`](#stopping) | Returns `true` if a graceful stop has been requested. |
| [`stopping_ms`](#stopping_ms) | How many milliseconds ago a graceful stop was requested, or `none` as long as `stopping()` is `false`. |
| [`TcpListener`](#tcplistener) | A listening TCP socket. |
| [`WakeReason`](#wakereason) | Why a parked connection resumed. |
| [`TcpStream`](#tcpstream) | A connected TCP stream. |
| [`Sending`](#sending) | What a connection still has to send, from `TcpStream.sending`. |
| [`UnixListener`](#unixlistener) | A listening Unix domain socket for local inter-process connections. |
| [`UnixStream`](#unixstream) | A connected Unix domain stream socket. |
| [`Datagram`](#datagram) | A received UDP datagram and the address of its sender. |
| [`UdpSocket`](#udpsocket) | A UDP socket for sending and receiving datagrams. |

## Functions

### stop_on_signals

```api
fn stop_on_signals() fails str
```

Installs SIGTERM/SIGINT handlers that wake `TcpListener.accept`, `UnixListener.accept`,
`wait`, `UdpSocket.recv_from_or_stop`, and parked connections with a stop event.

### stop

```api
fn stop() fails str
```

Signals all waiting `TcpListener.accept`, `UnixListener.accept`, `wait`,
`UdpSocket.recv_from_or_stop`, and parked connections in this process to stop.

### stopping

```api
fn stopping() -> bool
```

Returns `true` if a graceful stop has been requested.

### stopping_ms

```api
fn stopping_ms() -> int?
```

How many milliseconds ago a graceful stop was requested, or `none` as long as `stopping()` is `false`.
Only the first request counts, also if others follow. A task that hears of the stop late can use this
to count its time limit from the stop itself.

## TcpListener

```api
struct TcpListener
```

A listening TCP socket. Closed automatically when it goes out of scope.

### TcpListener.bind

```api
fn bind(host: &str, port: u16) -> TcpListener fails str
```

Binds a TCP listener to `host` and `port` (empty `host` listens on all interfaces; port `0` picks a free port).

### TcpListener.port

```api
fn port(&self) -> u16
```

Returns the local port this listener is bound to (useful after binding port `0`).

### TcpListener.accept

```api
fn accept(&self, timeout_ms: int) -> TcpStream fails str
```

Waits up to `timeout_ms` (negative for no limit) for the next incoming connection.

### TcpListener.close_now

```api
fn close_now(&mut self)
```

Closes the listening socket immediately (safe to call more than once).

### TcpListener.close

```api
auto fn close(self)
```

Closes the listening socket (also runs automatically at end of scope).

## WakeReason

```api
enum WakeReason
```

Why a parked connection resumed.

| Variant | Meaning |
| :--- | :--- |
| `Ready` | Data arrived, the peer closed the connection, or an error is ready to read. After `park_writing_with`, there is room to write, or an error that `write_some` returns. |
| `TimedOut` | None of this happened before `timeout_ms` elapsed. |
| `Stopped` | Graceful shutdown was requested via `stop()` or `stop_on_signals()`. |
| `Closed` | The socket was closed before any event arrived, or the system had no room to wait for one, such as with too many open files. Either way, let go of the connection. |

## TcpStream

```api
struct TcpStream
```

A connected TCP stream. Closed automatically when it goes out of scope.
Two tasks can share one connection via `clone_handle` (one reading and one writing).

| Field | Meaning |
| :--- | :--- |
| `peer_ip: str` | The remote peer IP address (e.g. `"127.0.0.1"` or `"::1"`). |
| `peer_port: u16` | The remote peer TCP port. |

### TcpStream.connect

```api
fn connect(host: &str, port: u16, timeout_ms: int) -> TcpStream fails str
```

Connects to `host` and `port` within `timeout_ms` (negative for no limit).

### TcpStream.wait

```api
fn wait(&self, timeout_ms: int) fails str
```

Waits up to `timeout_ms` (negative for no limit) until data is readable, EOF arrives,
or graceful shutdown is requested via `stop()` / `stop_on_signals()`.

### TcpStream.read

```api
fn read(&mut self, buf: &mut [u8], max: usize, timeout_ms: int) -> usize fails str
```

Reads up to `max` bytes into `buf`, waiting up to `timeout_ms`. Returns `0` on EOF.

### TcpStream.write_all

```api
fn write_all(&mut self, data: &[u8], timeout_ms: int) fails str
```

Writes all bytes of `data` within `timeout_ms`.
If another task is writing on a cloned handle, waits for that write to finish before the timeout starts.
`shutdown` ends both.
After an error, also when the time is over, part of `data` may have been sent. So if there are several handles,
no further writes succeed on any of them.

### TcpStream.write_str

```api
fn write_str(&mut self, text: &str, timeout_ms: int) fails str
```

Writes all bytes of `text` within `timeout_ms`.
Shares the same concurrency and error behavior as `write_all`.

### TcpStream.write_parts

```api
fn write_parts(&mut self, first: &[u8], rest: &[u8], part: usize, timeout_ms: int) fails str
```

Sends `first` and then `rest`. The time starts again after every `part` bytes, so a slow reader has enough time.
`timeout_ms` must be enough for about 2 MB, however small `part` is, because the system only reports in large
steps what the other side has read. Fails if `part` is `0`.
Shares the same concurrency and error behavior as `write_all`.

### TcpStream.write_some

```api
fn write_some(&mut self, first: &[u8], rest: &[u8]) -> usize fails str
```

Sends as much of `first` and then of `rest` as there is room for right now, and never waits. Returns how many
bytes of both together that was, or `0` if there is no room. The next write must go on with exactly the bytes
after these.

It also fails while another handle writes, with the error `Another handle is writing`. That sends nothing, and the
connection is still good. After any other error it is of no more use.

### TcpStream.sending

```api
fn sending(&self) -> Sending
```

Tells how much of what was sent hasn't arrived yet, also later, while the stream is parked.

### TcpStream.shutdown_write

```api
fn shutdown_write(&mut self) fails str
```

Half-closes the write side of the TCP connection (reading still works).
If another task is writing on a cloned handle, waits for that write to finish.

### TcpStream.park

```api
fn park(self, timeout_ms: int, handler: fn(TcpStream, WakeReason))
```

Parks an idle connection without holding a task stack while waiting.
Process any data already read before calling this; the runtime only watches for unread data.
Moves `self` into the runtime, and `handler(stream, reason)` runs exactly once in a new task
(`sync.wait_all` waits for it). Pass a negative `timeout_ms` for no limit.

### TcpStream.park_with

```api
fn park_with[A](self, timeout_ms: int, state: A, handler: fn(TcpStream, A, WakeReason))
```

Parks an idle connection with one extra owned value `state` (which cannot contain borrows).
Process any data already read before calling this; the runtime only watches for unread data.
Moves `self` and `state` into the runtime, and `handler(stream, state, reason)` runs exactly once
in a new task (`sync.wait_all` waits for it). Pass a negative `timeout_ms` for no limit.

### TcpStream.park_writing_with

```api
fn park_writing_with[A](self, timeout_ms: int, state: A, handler: fn(TcpStream, A, WakeReason))
```

Parks a connection until there is room to write, without holding a task stack while waiting. Use it when
`write_some` has returned `0`. Moves `self` and `state` (which cannot contain borrows) into the runtime, and
`handler(stream, state, reason)` runs exactly once in a new task (`sync.wait_all` waits for it). Pass a negative
`timeout_ms` for no limit.

The system only reports room after the other side has read a lot. So after `TimedOut`, try `write_some` once
more before you give up.

After `stop()` it always resumes at once with `Stopped`, so send the rest with `write_parts` and a short limit
then, instead of parking again.

### TcpStream.clone_handle

```api
fn clone_handle(&self) -> TcpStream
```

Returns another handle to the same TCP connection so one task can read while others write. Two that write at
once wait for each other. Only one of them should read, because whoever reads first gets the next bytes.
The connection stays open until the last handle is closed. `shutdown` ends it for all of them.

### TcpStream.shutdown

```api
fn shutdown(&self)
```

Ends the connection at once for all handles and in both directions. Whoever waits on it, or has parked it, wakes
up as if the other side had left: `read` returns `0` or fails, on Linux after the bytes that were already there.
Writing fails.

What was written before can get lost: if the other side sends anything after this, Linux resets the connection.
For a clean end, use `shutdown_write`.

### TcpStream.close_now

```api
fn close_now(&mut self, timeout_ms: int)
```

Releases this handle immediately (safe to call more than once).
If this is the last handle, drains and closes the connection, waiting up to `timeout_ms`.

### TcpStream.close

```api
auto fn close(self)
```

Releases this handle (also runs automatically at end of scope). The last one closes the connection.

## Sending

```api
struct Sending
```

What a connection still has to send, from `TcpStream.sending`. It doesn't keep the connection open, and is of no use
after it has been closed.

### Sending.unconfirmed

```api
fn unconfirmed(&self) -> usize?
```

How many bytes the other side hasn't confirmed yet, or `none` if the system can't tell. If nothing is being sent and
this gets smaller, the other side reads. The system knows that much sooner than there is room to write again.

## UnixListener

```api
struct UnixListener
```

A listening Unix domain socket for local inter-process connections.
Closed automatically when it goes out of scope (the socket file stays on disk).

### UnixListener.bind

```api
fn bind(path: &str) -> UnixListener fails str
```

Creates a Unix socket at `path` and starts listening.
Replaces a stale socket file if no server is listening on it.
Path length is limited to 103 bytes on macOS and 107 bytes on Linux.

### UnixListener.accept

```api
fn accept(&self, timeout_ms: int) -> UnixStream fails str
```

Waits up to `timeout_ms` (negative for no limit) for the next incoming connection.
Fails with a stop error if `stop()` or a shutdown signal is triggered.

### UnixListener.close_now

```api
fn close_now(&mut self)
```

Closes the listening socket immediately (safe to call more than once).

### UnixListener.close

```api
auto fn close(self)
```

Closes the listening socket (also runs automatically at end of scope).

## UnixStream

```api
struct UnixStream
```

A connected Unix domain stream socket. Closed automatically when it goes out of scope.

### UnixStream.connect

```api
fn connect(path: &str, timeout_ms: int) -> UnixStream fails str
```

Connects to the Unix socket at `path` within `timeout_ms` (negative for no limit).

### UnixStream.wait

```api
fn wait(&self, timeout_ms: int) fails str
```

Waits up to `timeout_ms` (negative for no limit) until data is readable, EOF arrives,
or graceful shutdown is requested via `stop()` / `stop_on_signals()`.

### UnixStream.read

```api
fn read(&mut self, buf: &mut [u8], max: usize, timeout_ms: int) -> usize fails str
```

Reads up to `max` bytes into `buf`, waiting up to `timeout_ms`. Returns `0` on EOF.

### UnixStream.write_all

```api
fn write_all(&mut self, data: &[u8], timeout_ms: int) fails str
```

Writes all bytes of `data` within `timeout_ms`.

### UnixStream.write_str

```api
fn write_str(&mut self, text: &str, timeout_ms: int) fails str
```

Writes all bytes of `text` within `timeout_ms`.

### UnixStream.shutdown_write

```api
fn shutdown_write(&mut self) fails str
```

Half-closes the write side of the connection (reading still works).

### UnixStream.park

```api
fn park(self, timeout_ms: int, handler: fn(UnixStream, WakeReason))
```

Parks an idle connection without holding a task stack while waiting.
Process any data already read before calling this; the runtime only watches for unread data.
Moves `self` into the runtime, and `handler(stream, reason)` runs exactly once in a new task
(`sync.wait_all` waits for it). Pass a negative `timeout_ms` for no limit.

### UnixStream.park_with

```api
fn park_with[A](self, timeout_ms: int, state: A, handler: fn(UnixStream, A, WakeReason))
```

Parks an idle connection with one extra owned value `state` (which cannot contain borrows).
Process any data already read before calling this; the runtime only watches for unread data.
Moves `self` and `state` into the runtime, and `handler(stream, state, reason)` runs exactly once
in a new task (`sync.wait_all` waits for it). Pass a negative `timeout_ms` for no limit.

### UnixStream.close_now

```api
fn close_now(&mut self, timeout_ms: int)
```

Drains and closes the connection immediately, waiting up to `timeout_ms`.

### UnixStream.close

```api
auto fn close(self)
```

Closes the connection and frees its resources (also runs automatically at end of scope).

## Datagram

```api
struct Datagram
```

A received UDP datagram and the address of its sender.

| Field | Meaning |
| :--- | :--- |
| `data: [u8]` | The received payload bytes. |
| `peer_ip: str` | The sender IP address (for example `"127.0.0.1"` or `"::1"`). |
| `peer_port: u16` | The sender UDP port. |

## UdpSocket

```api
struct UdpSocket
```

A UDP socket for sending and receiving datagrams.
Closed automatically when it goes out of scope.

### UdpSocket.bind

```api
fn bind(host: &str, port: u16) -> UdpSocket fails str
```

Binds a UDP socket to `host` and `port` (empty `host` listens on all interfaces; port `0` picks a free port).

### UdpSocket.port

```api
fn port(&self) -> u16
```

Returns the local port this socket is bound to (useful after binding port `0`).

### UdpSocket.wait

```api
fn wait(&self, timeout_ms: int) fails str
```

Waits up to `timeout_ms` (negative for no limit) until a datagram is readable
or graceful shutdown is requested via `stop()` / `stop_on_signals()`.

### UdpSocket.send_to

```api
fn send_to(&self, data: &[u8], host: &str, port: u16, timeout_ms: int) fails str
```

Sends `data` (at most 65,507 bytes) as one UDP datagram to `host` and `port` within `timeout_ms`.
When answering a received datagram (especially from a link-local IPv6 address), use `reply` instead.

### UdpSocket.send_str_to

```api
fn send_str_to(&self, text: &str, host: &str, port: u16, timeout_ms: int) fails str
```

Sends `text` (at most 65,507 bytes) as one UDP datagram to `host` and `port` within `timeout_ms`.
When answering a received datagram (especially from a link-local IPv6 address), use `reply_str` instead.

### UdpSocket.reply

```api
fn reply(&self, to: &Datagram, data: &[u8], timeout_ms: int) fails str
```

Sends `data` (at most 65,507 bytes) back to the sender of `to` within `timeout_ms`,
preserving the network scope for link-local IPv6 addresses.

### UdpSocket.reply_str

```api
fn reply_str(&self, to: &Datagram, text: &str, timeout_ms: int) fails str
```

Sends `text` (at most 65,507 bytes) back to the sender of `to` within `timeout_ms`,
preserving the network scope for link-local IPv6 addresses.

### UdpSocket.recv_from

```api
fn recv_from(&self, max: usize, timeout_ms: int) -> Datagram fails str
```

Receives one UDP datagram of at most `max` bytes, waiting up to `timeout_ms`.
If a received datagram is larger than `max` bytes, it is discarded and this call fails.

### UdpSocket.recv_from_or_stop

```api
fn recv_from_or_stop(&self, max: usize, timeout_ms: int) -> Datagram fails str
```

Receives one UDP datagram of at most `max` bytes, waiting up to `timeout_ms`
or until graceful shutdown is requested via `stop()` / `stop_on_signals()`.
If a received datagram is larger than `max` bytes, it is discarded and this call fails.

### UdpSocket.close_now

```api
fn close_now(&mut self)
```

Closes the UDP socket immediately (safe to call more than once).

### UdpSocket.close

```api
auto fn close(self)
```

Closes the UDP socket (also runs automatically at end of scope).
