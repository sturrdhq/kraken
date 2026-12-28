# std/tls

Encrypted connections over TCP, with TLS 1.2 and 1.3.

## Connect

```kraken check
import TlsStream from "std/tls"

fn fetch(host: &str) -> str fails str {
    let mut stream = try TlsStream.connect(host, 443, 5000)
    try stream.write_str(f"GET / HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n", 5000)

    let mut bytes: [u8] = []
    while bytes.len() < 1000000 {
        let count = try stream.read(&mut bytes, 65536, 5000)
        if count == 0 { break }
    }
    return str.from_utf8(bytes) else { fail "the answer isn't text" }
}

fn main() fails str {
    print(try fetch("example.com"))
}
```

The certificate of the server is always checked, and there is no way to turn that off. For a server with a certificate of your own, make a [`Trust`](#trust) and use [`connect_with`](#tlsstreamconnect_with).

## Serve

[`TlsServer`](#tlsserver) takes a certificate and its key. [`accept`](#tlsserveraccept) turns a connection from a [`TcpListener`](std-net.md#tcplistener) into an encrypted one.

## Reference

Everything in `std/tls`:

| Name | What it is |
| :--- | :--- |
| [`TlsCert`](#tlscert) | A PEM-encoded certificate chain and matching unencrypted private key for a TLS server. |
| [`Trust`](#trust) | A set of trusted certificate authorities used by TLS clients to verify servers. |
| [`TlsServer`](#tlsserver) | Server-side TLS configuration holding one or more certificates and an optional ALPN protocol. |
| [`TlsStream`](#tlsstream) | An encrypted TLS 1.2 or 1.3 connection over TCP. |

## TlsCert

```api
struct TlsCert
```

A PEM-encoded certificate chain and matching unencrypted private key for a TLS server.

| Field | Meaning |
| :--- | :--- |
| `chain: str` | PEM-encoded certificate chain, starting with the server certificate followed by any intermediate certificates (the root certificate is not needed). |
| `key: str` | PEM-encoded private key matching the first certificate in `chain` (must not be password-protected). |

## Trust

```api
struct Trust
```

A set of trusted certificate authorities used by TLS clients to verify servers.
Multiple tasks and connections can share one `Trust` via `clone_handle`.
Freed automatically when the last handle goes out of scope.

### Trust.system

```api
fn system() -> Trust fails str
```

Returns the operating system's trusted certificate authorities (the default used by `TlsStream.connect`).
On macOS, certificates are verified by the system; on Linux, the system CA bundle (or `SSL_CERT_FILE` /
`SSL_CERT_DIR`) is loaded once and cached.

### Trust.from_pem

```api
fn from_pem(pem: &str) -> Trust fails str
```

Trusts only the PEM-encoded certificates in `pem` and certificates signed by them
(including self-signed or leaf certificates directly). Useful for private or internal servers.

### Trust.clone_handle

```api
fn clone_handle(&self) -> Trust
```

Returns another handle to the same trust store so multiple tasks can share it.

### Trust.is_same

```api
fn is_same(&self, other: &Trust) -> bool
```

Whether both are handles of the same list. Two lists with the same certificates in them are not the same.

### Trust.close

```api
auto fn close(self)
```

Releases this handle (also runs automatically at end of scope).
Existing connections keep their own reference until they close.

## TlsServer

```api
struct TlsServer
```

Server-side TLS configuration holding one or more certificates and an optional ALPN protocol.
Multiple tasks can call `accept` concurrently on cloned handles; certificates can be rotated live with `set_certs`.

### TlsServer.new

```api
fn new(certs: &[TlsCert], protocol: &str) -> TlsServer fails str
```

Creates a TLS server from one or more certificates and an optional ALPN `protocol`
(such as `"http/1.1"`, or `""` to skip ALPN).
Clients receive the certificate matching the requested SNI hostname (exact or wildcard `*.example.com`),
falling back to the first certificate. If `protocol` is non-empty, clients that do not offer it are refused.

### TlsServer.set_certs

```api
fn set_certs(&self, certs: &[TlsCert]) fails str
```

Replaces all certificates atomically (for example, during certificate renewal).
Existing connections keep their previous certificates. If any new certificate or key is invalid,
nothing changes and this call fails.

### TlsServer.accept

```api
fn accept(&self, stream: TcpStream, timeout_ms: int) -> TlsStream fails str
```

Completes a server-side TLS handshake on an accepted `TcpStream` within `timeout_ms`
(negative for no limit). Moves `stream`; closes it if the handshake fails.
Call this inside the per-connection task rather than the accept loop so slow handshakes do not stall
other connections. Fails with a stop error if `net.stop()` or a shutdown signal is triggered.

### TlsServer.clone_handle

```api
fn clone_handle(&self) -> TlsServer
```

Returns another handle to the same TLS server so multiple tasks can accept connections concurrently.

### TlsServer.close

```api
auto fn close(self)
```

Releases this handle (also runs automatically at end of scope).
Already-open connections continue running.

## TlsStream

```api
struct TlsStream
```

An encrypted TLS 1.2 or 1.3 connection over TCP.
Two tasks can share one connection via `clone_handle` (one reading and one writing).
When the last handle closes, a TLS `close_notify` alert is sent and the TCP connection is closed.

| Field | Meaning |
| :--- | :--- |
| `peer_ip: str` | The remote peer IP address (for example `"127.0.0.1"` or `"::1"`). |
| `peer_port: u16` | The remote peer TCP port. |

### TlsStream.connect

```api
fn connect(host: &str, port: u16, timeout_ms: int) -> TlsStream fails str
```

Connects to `host` and `port` over TCP and completes a client TLS handshake using `Trust.system()`.
`timeout_ms` covers both TCP connection and TLS handshake together (negative for no limit).
Always verifies the server certificate against `host` (DNS name or IP address).

### TlsStream.connect_with

```api
fn connect_with(host: &str, port: u16, protocol: &str, trust: &Trust, timeout_ms: int) -> TlsStream fails str
```

Connects to `host` and `port` over TCP and completes a client TLS handshake using `trust`
and optional ALPN `protocol` (such as `"http/1.1"`, or `""` for none).
`timeout_ms` covers both TCP connection and TLS handshake together (negative for no limit).

### TlsStream.upgrade

```api
fn upgrade(stream: TcpStream, host: &str, protocol: &str, trust: &Trust, timeout_ms: int) -> TlsStream fails str
```

Upgrades an already-open `TcpStream` to client TLS (for protocols such as PostgreSQL or SMTP STARTTLS).
Verifies the server certificate for `host` using `trust`, offering optional ALPN `protocol` (or `""`).
Moves `stream`; closes it if the handshake fails. Pass a negative `timeout_ms` for no limit.

### TlsStream.protocol

```api
fn protocol(&self) -> str
```

Returns the ALPN protocol negotiated during the handshake, or `""` if none was chosen.

### TlsStream.wait

```api
fn wait(&self, timeout_ms: int) fails str
```

Waits up to `timeout_ms` (negative for no limit) until `read` has something to give, or the other side has ended the
connection. Part of a message is not enough. Fails after the time, and when the program should stop, see
`net.TcpStream.wait`.

### TlsStream.read

```api
fn read(&mut self, buf: &mut [u8], max: usize, timeout_ms: int) -> usize fails str
```

Reads up to `max` decrypted bytes into `buf`, waiting up to `timeout_ms` (negative for no limit).
Returns `0` when the peer cleanly closes the TLS stream with `close_notify`.
Fails if `max` is `0`, or if the peer drops the connection without `close_notify` (possible truncation).

### TlsStream.write_all

```api
fn write_all(&mut self, data: &[u8], timeout_ms: int) fails str
```

Encrypts and writes all bytes of `data` within `timeout_ms` (negative for no limit).
If another task is writing on a cloned handle, waits for that write to finish before the timeout starts.
After a write error, no further writes succeed on this connection (remaining incoming data may still be read).

### TlsStream.write_str

```api
fn write_str(&mut self, text: &str, timeout_ms: int) fails str
```

Encrypts and writes all bytes of `text` within `timeout_ms` (negative for no limit).
Shares the same concurrency and error behavior as `write_all`.

### TlsStream.write_parts

```api
fn write_parts(&mut self, first: &[u8], rest: &[u8], part: usize, timeout_ms: int) fails str
```

Encrypts and sends `first` and then `rest`. The time starts again after every `part` bytes, so a slow reader has
enough time.
`timeout_ms` must be enough for about 2 MB, however small `part` is, because the system only reports in large
steps what the other side has read. Fails if `part` is `0`.
Shares the same concurrency and error behavior as `write_all`.

### TlsStream.write_some

```api
fn write_some(&mut self, first: &[u8], rest: &[u8]) -> usize fails str
```

Encrypts and sends as much of `first` and then of `rest` as there is room for right now, and never waits.
Returns how many bytes of both together that was, or `0` if there is no room. The next write must go on with
exactly the bytes after these, and with at least 32768 of them, or all that are left. So many can be encrypted
already, and with fewer it fails.

It also fails while another handle writes, with the error `Another handle is writing`. That sends nothing, and the
connection is still good. After any other error it is of no more use.

### TlsStream.shutdown_write

```api
fn shutdown_write(&mut self, timeout_ms: int) fails str
```

Sends a TLS `close_notify` alert within `timeout_ms` so the peer knows no more data will be sent.
Reading from the connection still works afterward.
If another task is writing on a cloned handle, waits for that write to finish, which can take longer than
`timeout_ms`.

### TlsStream.park

```api
fn park(self, timeout_ms: int, handler: fn(TlsStream, WakeReason)) fails str
```

Parks an idle TLS connection without holding a task stack while waiting.
Process any data already read before calling this; buffered decrypted bytes inside TLS wake immediately.
Moves `self` into the runtime; if `park` succeeds, `handler(stream, reason)` runs exactly once
in a new task (and `sync.wait_all` waits for it). Pass a negative `timeout_ms` for no limit.

### TlsStream.park_with

```api
fn park_with[A](self, timeout_ms: int, state: A, handler: fn(TlsStream, A, WakeReason)) fails str
```

Parks an idle TLS connection with one extra owned value `state` (which cannot contain borrows).
Process any data already read before calling this; buffered decrypted bytes inside TLS wake immediately.
Moves `self` and `state` into the runtime; if `park_with` succeeds, `handler(stream, state, reason)`
runs exactly once in a new task (and `sync.wait_all` waits for it). Pass a negative `timeout_ms` for no limit.

### TlsStream.park_writing_with

```api
fn park_writing_with[A](self, timeout_ms: int, state: A, handler: fn(TlsStream, A, WakeReason)) fails str
```

Parks a connection until there is room to write, without holding a task stack while waiting. Use it when
`write_some` has returned `0`. Moves `self` and `state` (which cannot contain borrows) into the runtime. If
`park_writing_with` succeeds, `handler(stream, state, reason)` runs exactly once in a new task (and
`sync.wait_all` waits for it). Pass a negative `timeout_ms` for no limit.

The system only reports room after the other side has read a lot. So after `TimedOut`, try `write_some` once
more before you give up.

After `stop()` it always resumes at once with `Stopped`, so send the rest with `write_parts` and a short limit
then, instead of parking again.

### TlsStream.clone_handle

```api
fn clone_handle(&self) -> TlsStream
```

Returns another handle to the same TLS connection so one task can read while another writes.
The connection stays open until the last handle is closed. `shutdown` ends it for all of them.

### TlsStream.shutdown

```api
fn shutdown(&self)
```

Ends the connection at once for all handles and in both directions, without a `close_notify`. Whoever waits on it,
or has parked it, wakes up as if the connection had been cut: `read` fails after what was already there, and
writing fails.

What was written before can get lost, as with `net.TcpStream.shutdown`. For a clean end, use `shutdown_write`.

### TlsStream.close_now

```api
fn close_now(&mut self, timeout_ms: int)
```

Releases this handle immediately (safe to call more than once).
If this is the last handle, sends TLS `close_notify` and drains/closes the TCP socket within `timeout_ms`;
otherwise leaves the connection open for remaining handles.

### TlsStream.close

```api
auto fn close(self)
```

Releases this handle (also runs automatically at end of scope).
When the last handle closes, sends TLS `close_notify` and closes the underlying TCP connection.
