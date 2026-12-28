//! `std/tls` with real connections, on this computer only.
//!
//! `tests/certificates` has two certificates that sign themselves, and their keys: `one` is for `localhost` and
//! `127.0.0.1`, `two` for `*.kraken.test`. They are only for these tests, so the keys are no secret.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kraken_tls_{name}_{}", std::process::id()));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn kraken(args: &[&str], src: &str, dir: &PathBuf) -> std::process::Output {
    fs::write(dir.join("main.kr"), src).unwrap();
    Command::new(env!("CARGO_BIN_EXE_kraken"))
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run kraken")
}

#[test]
fn clients_and_servers_talk() {
    let dir = temp_dir("talk");
    let src = r#"
import "std/fs"
import { TcpListener, TcpStream, WakeReason } from "std/net"
import "std/net"
import "std/os"
import "std/sync"
import { Channel, Sender } from "std/sync"
import { TlsCert, TlsServer, TlsStream, Trust } from "std/tls"

fn cert(dir: &str, name: &str) -> TlsCert fails str {
    return TlsCert(
        chain: try fs.read_file(&f"{dir}/{name}.pem"),
        key: try fs.read_file(&f"{dir}/{name}.key"),
    )
}

/// Answers one visitor: says hello, then sends back what it hears until the end.
fn serve(server: TlsServer, stream: TcpStream, log: Sender[str]) {
    let said = served(&server, stream) else _ {
        let _ = log.send(str("refused"))
        return
    }
    let _ = log.send(said)
}

fn served(server: &TlsServer, stream: TcpStream) -> str fails str {
    let mut tls = try server.accept(stream, 5000)
    let protocol = tls.protocol()
    try tls.write_str("hello ", 5000)
    let mut buf: [u8] = []
    let mut total: usize = 0
    while true {
        let got = tls.read(&mut buf, 4096, 5000) else err { return f"{protocol}: {total} bytes, then {err}" }
        if got == 0 { break }
        total = total + got
        try tls.write_all(&buf, 5000)
        buf.clear()
    }
    try tls.shutdown_write(5000)
    return f"{protocol}: {total} bytes, then the end"
}

struct Place {
    server: TlsServer
    listener: TcpListener
    log: Channel[str]

    /// Lets one visitor in, and answers them in a task of their own.
    fn let_in(&self) fails str {
        let visitor = try self.listener.accept(5000)
        sync.spawn3(serve, self.server.clone_handle(), visitor, self.log.sender.clone_handle())
    }

    fn heard(&self) -> str {
        return self.log.receiver.recv_timeout(10000) else str("nothing")
    }
}

/// Reads until the end.
fn all(tls: &mut TlsStream) -> [u8] fails str {
    let mut buf: [u8] = []
    while (try tls.read(&mut buf, 4096, 5000)) > 0 {}
    return buf
}

fn connect_first(visit: Visit, trust: Trust, out: Sender[str]) {
    let said = connected(&visit.host, visit.port, &trust) else err {
        let _ = out.send(f"failed: {err}")
        return
    }
    let _ = out.send(said)
}

fn connected(host: &str, port: u16, trust: &Trust) -> str fails str {
    let tcp = try TcpStream.connect("127.0.0.1", port, 5000)
    let mut tls = try TlsStream.upgrade(tcp, host, "http/1.1", trust, 5000)
    try tls.write_parts("kra".bytes(), "ken".bytes(), 4, 5000)
    try tls.shutdown_write(5000)
    return f"{(try all(&mut tls)).len()} bytes from {tls.peer_ip}, {tls.protocol()}"
}

fn visit(place: &Place, host: &str, trust: &Trust) fails str {
    let out = sync.channel[str](1)
    sync.spawn3(connect_first, Visit(host: str(host), port: place.listener.port()), trust.clone_handle(), out.sender)
    try place.let_in()
    print(host, "client:", out.receiver.recv_timeout(10000) else str("nothing"))
    print(host, "server:", place.heard())
}

struct Visit {
    host: str
    port: u16
}

fn write_much(tls: TlsStream) {
    let mut tls = tls
    let mut data: [u8] = []
    for _ in 0..200000 { data.push(107) }
    // The limit is for each part, and not for everything.
    tls.write_parts(data[..5], data[5..], 16384, 10000) else err {
        print("write:", err)
        return
    }
    tls.shutdown_write(5000) else err {
        print("shutdown:", err)
        return
    }
}

fn woke(stream: TlsStream, out: Sender[str], reason: WakeReason) {
    let mut stream = stream
    let ready = when reason { Ready { true } _ { false } }
    if !ready {
        let _ = out.send(when reason { Stopped { str("stopped") } Closed { str("closed") } _ { str("something else") } })
        return
    }
    let mut buf: [u8] = []
    let got = stream.read(&mut buf, 100, 5000) else err {
        let _ = out.send(f"{err}")
        return
    }
    let _ = out.send(f"ready, {got} bytes")
}

fn woke_alone(stream: TlsStream, reason: WakeReason) {
    print("alone:", when reason { TimedOut { "timed out" } _ { "something else" } })
}

fn work(dir: &str) fails str {
    let first = [try cert(dir, "one")]
    let place = Place(
        server: try TlsServer.new(&first, "http/1.1"),
        listener: try TcpListener.bind("127.0.0.1", 0),
        log: sync.channel(4),
    )
    let port = place.listener.port()
    let trust = try Trust.from_pem(&f"{first[0].chain}{(try cert(dir, "two")).chain}")

    try visit(&place, "localhost", &trust)
    try visit(&place, "127.0.0.1", &trust)
    try visit(&place, "docs.kraken.test", &trust)

    try not_trusted(&place, port)

    // The new certificates count for the next visitor. Bad ones change nothing.
    let mixed = [TlsCert(chain: first[0].chain.copy(), key: (try cert(dir, "two")).key)]
    change(&place.server, &mixed)
    try place.server.set_certs(&[try cert(dir, "one"), try cert(dir, "two")])
    try visit(&place, "docs.kraken.test", &trust)
    try visit(&place, "localhost", &trust)

    try two_owners(&place, port, &trust)
    try waits(&place, port, &trust)
    try parked(&place, port, &trust)
}

/// This computer trusts nobody who has signed the certificate.
fn not_trusted(place: &Place, port: u16) fails str {
    let out = sync.channel[bool](1)
    sync.spawn2(connect_system, port, out.sender)
    try place.let_in()
    print("trusted by this computer:", out.receiver.recv_timeout(10000) else true)
    let _ = place.heard()
}

fn connect_system(port: u16, out: Sender[bool]) {
    let tls = TlsStream.connect("localhost", port, 5000) else _ {
        let _ = out.send(false)
        return
    }
    let _ = out.send(true)
}

fn change(server: &TlsServer, certs: &[TlsCert]) {
    server.set_certs(certs) else err {
        print("not changed:", err)
        return
    }
}

fn enter(place: &Place, port: u16, trust: &Trust) -> TlsStream fails str {
    let out = sync.channel[TlsStream](1)
    sync.spawn3(enter_later, port, trust.clone_handle(), out.sender)
    try place.let_in()
    let tls = out.receiver.recv_timeout(10000) else { fail str("nobody came") }
    return tls
}

fn enter_later(port: u16, trust: Trust, out: Sender[TlsStream]) {
    let tls = TlsStream.connect_with("localhost", port, "http/1.1", &trust, 5000) else err {
        print("connect:", err)
        return
    }
    let _ = out.send(tls)
}

fn two_owners(place: &Place, port: u16, trust: &Trust) fails str {
    let mut tls = try enter(place, port, trust)
    sync.spawn1(write_much, tls.clone_handle())
    print("two owners:", (try all(&mut tls)).len(), place.heard())
    tls.close_now(1000)
    tls.close_now(1000)
    tls.write_str("late", 1000) else err {
        print("after closing:", err)
        return
    }
}

fn reason(tls: &TlsStream, timeout_ms: int) -> str {
    tls.wait(timeout_ms) else err { return str(err.contains("timed out") ? "timed out" : err) }
    return str("ready")
}

fn waits(place: &Place, port: u16, trust: &Trust) fails str {
    let mut tls = try enter(place, port, trust)
    let mut buf: [u8] = []
    print("before:", reason(&tls, -1), try tls.read(&mut buf, 1, 5000))
    // The others are already decrypted, so the system knows nothing about them.
    print("inside:", reason(&tls, 0), try tls.read(&mut buf, 100, 5000))
    print("silent:", reason(&tls, 20))
    // The server sends it back while this thread waits, which is no task.
    let mut sender = tls.clone_handle()
    sync.spawn(|| {
        sync.sleep_ms(100)
        sender.write_str("later", 5000) else err {
            print("write:", err)
            return
        }
    })
    print("later:", reason(&tls, 5000), try tls.read(&mut buf, 100, 0))
    let ending = tls.clone_handle()
    let waiting = sync.spawn(|| {
        let mut rest: [u8] = []
        let why = reason(&tls, 60000)
        let _ = tls.read(&mut rest, 100, 5000) else _ { return f"{why}, reading fails" }
        return f"{why}, read {rest.len()}"
    })
    sync.sleep_ms(20)
    ending.shutdown()
    print("ended:", waiting.wait())
    print("server:", place.heard())
}

fn parked(place: &Place, port: u16, trust: &Trust) fails str {
    let out = sync.channel[str](1)
    let mut tls = try enter(place, port, trust)
    let mut buf: [u8] = []
    // One byte of "hello ", so the others are already decrypted.
    print("read:", try tls.read(&mut buf, 1, 5000))
    tls.park_with(5000, out.sender.clone_handle(), woke)
    print("parked:", out.receiver.recv_timeout(10000) else str("nothing"))
    print("server:", place.heard())

    let mut quiet = try enter(place, port, trust)
    let mut rest: [u8] = []
    print("read:", try quiet.read(&mut rest, 100, 5000))
    quiet.park(50, woke_alone)
    print("server:", place.heard())

    let mut gone = try enter(place, port, trust)
    print("read:", try gone.read(&mut rest, 100, 5000))
    gone.close_now(1000)
    gone.park_with(-1, out.sender.clone_handle(), woke)
    print("parked:", out.receiver.recv_timeout(10000) else str("nothing"))
    print("server:", place.heard())

    let mut last = try enter(place, port, trust)
    print("read:", try last.read(&mut rest, 100, 5000))
    last.park_with(-1, out.sender, woke)
    try net.stop()
    print("parked:", out.receiver.recv_timeout(10000) else str("nothing"))
    print("server:", place.heard())
}

fn main() {
    let args = os.args()
    work(&args[1]) else err {
        print("failed:", err)
        return
    }
    print(sync.wait_all(10000))
}
"#;
    let expected = [
        "localhost client: 12 bytes from 127.0.0.1, http/1.1",
        "localhost server: http/1.1: 6 bytes, then the end",
        "127.0.0.1 client: 12 bytes from 127.0.0.1, http/1.1",
        "127.0.0.1 server: http/1.1: 6 bytes, then the end",
        "docs.kraken.test client: failed: The certificate is for another host",
        "docs.kraken.test server: refused",
        "trusted by this computer: false",
        "not changed: The private key does not belong to the first certificate",
        "docs.kraken.test client: 12 bytes from 127.0.0.1, http/1.1",
        "docs.kraken.test server: http/1.1: 6 bytes, then the end",
        "localhost client: 12 bytes from 127.0.0.1, http/1.1",
        "localhost server: http/1.1: 6 bytes, then the end",
        "two owners: 200006 http/1.1: 200000 bytes, then the end",
        "after closing: Bad file descriptor",
        "before: ready 1",
        "inside: ready 5",
        "silent: timed out",
        "later: ready 5",
        "ended: ready, reading fails",
        "server: http/1.1: 5 bytes, then The connection was cut off before its end",
        "read: 1",
        "parked: ready, 5 bytes",
        "server: http/1.1: 0 bytes, then the end",
        "read: 6",
        "alone: timed out",
        "server: http/1.1: 0 bytes, then the end",
        "read: 6",
        "parked: closed",
        "server: http/1.1: 0 bytes, then the end",
        "read: 6",
        "parked: stopped",
        "server: http/1.1: 0 bytes, then the end",
        "true",
    ];
    // A program with many functions is compiled and linked in another way.
    let many: String = (0..70)
        .map(|i| format!("fn step_{i}(a: int) -> int {{ return a * {i} }}\n"))
        .collect();
    let calls: String = (0..70)
        .map(|i| format!("    sum = sum + step_{i}(1)\n"))
        .collect();
    let main =
        format!("{many}\nfn main() {{\n    let mut sum = 0\n{calls}    assert(sum == 2415)\n");
    let large = src.replace("fn main() {\n", &main);
    assert_ne!(large, src);

    let certificates = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/certificates");
    for (name, src, mode) in [
        ("small", src, "--debug"),
        ("large", &large, "--debug"),
        ("release", &large, "--release"),
    ] {
        // The first time, this makes AWS-LC, which takes a while.
        let built = kraken(&["build", mode, "main.kr", "-o", name], src, &dir);
        assert!(
            built.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&built.stderr)
        );
        let out = Command::new(dir.join(name))
            .arg(certificates)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let text = String::from_utf8(out.stdout).unwrap();
        assert_eq!(text.lines().collect::<Vec<_>>(), expected, "{name}");
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn tls_sends_without_waiting() {
    let dir = temp_dir("some");
    let src = r#"
import "std/fs"
import { TcpListener, TcpStream, WakeReason } from "std/net"
import "std/os"
import "std/sync"
import { Receiver, Sender } from "std/sync"
import { TlsCert, TlsServer, TlsStream, Trust } from "std/tls"

struct Reply {
    text: [u8]
    /// How much of `text` is sent.
    at: usize
    timeout_ms: int
    said: Sender[str]
}

/// More than the system keeps for a connection.
fn large() -> [u8] {
    let mut part: [u8] = []
    for i in 0..251000 { part.push((i % 251) as u8) }
    let mut text: [u8] = []
    for _ in 0..64 { text.extend(&part) }
    return text
}

fn answer(server: TlsServer, stream: TcpStream, reply: Reply) {
    let tls = server.accept(stream, 5000) else err {
        print("accept:", err)
        return
    }
    send(tls, reply)
}

/// Sends what there is room for, and goes on in another task when there is more room.
fn send(stream: TlsStream, reply: Reply) {
    let mut stream = stream
    let mut reply = reply
    let said = reply.said.clone_handle()
    while reply.at < reply.text.len() {
        // The first 10 bytes are a text of their own, like the start of an answer from a web server.
        let head = reply.at < 10 ? reply.text[reply.at..10] : reply.text[0..0]
        let body = reply.at < 10 ? reply.text[10..] : reply.text[reply.at..]
        let sent = stream.write_some(head, body) else _ {
            let _ = said.send(str("the visitor is gone"))
            return
        }
        if sent == 0 {
            let timeout_ms = reply.timeout_ms
            let _ = said.send(str("no room"))
            stream.park_writing_with(timeout_ms, reply, go_on)
            return
        }
        reply.at += sent
    }
    // The other way of writing can go on after it.
    stream.write_parts("the ".bytes(), "end".bytes(), 100, 5000) else err {
        let _ = said.send(f"the end: {err}")
        return
    }
    let _ = said.send(str("all sent"))
}

fn go_on(stream: TlsStream, reply: Reply, reason: WakeReason) {
    let is_ready = when reason { Ready { true } _ { false } }
    if is_ready {
        send(stream, reply)
        return
    }
    let _ = reply.said.send(when reason { TimedOut { str("timed out") } _ { str("something else") } })
}

/// Waits until all tasks are done, and shows how it ended.
fn show_end(said: &Receiver[str]) {
    let done = sync.wait_all(20000)
    let mut last = str("no room")
    while last == "no room" { last = said.try_recv() else str("nothing") }
    print(last, done)
}

fn work(dir: &str) fails str {
    let certs = [TlsCert(chain: try fs.read_file(&f"{dir}/one.pem"), key: try fs.read_file(&f"{dir}/one.key"))]
    let server = try TlsServer.new(&certs, "")
    let trust = try Trust.from_pem(&certs[0].chain)
    let listener = try TcpListener.bind("127.0.0.1", 0)
    let said = sync.channel[str](100000)
    for timeout_ms in [10000, 100] {
        let out = try TcpStream.connect("127.0.0.1", listener.port(), 5000)
        let there = try listener.accept(5000)
        let reply = Reply(text: large(), at: 0, timeout_ms: timeout_ms, said: said.sender.clone_handle())
        sync.spawn3(answer, server.clone_handle(), there, reply)
        let mut tls = try TlsStream.upgrade(out, "localhost", "", &trust, 5000)
        print(said.receiver.recv_timeout(10000) else str("nothing"))
        let mut got: [u8] = []
        while timeout_ms > 100 && got.len() < 16064007 {
            if (try tls.read(&mut got, 1000000, 10000)) == 0 { break }
        }
        show_end(&said.receiver)
        if got.len() > 0 {
            let text = large()
            print(got[..16064000] == text[..], got[16064000..] == "the end".bytes())
        }
    }
}

fn main() {
    let args = os.args()
    work(&args[1]) else err {
        print("failed:", err)
        return
    }
}
"#;
    let built = kraken(&["build", "--release", "main.kr", "-o", "app"], src, &dir);
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let certificates = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/certificates");
    let out = Command::new(dir.join("app"))
        .arg(certificates)
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "no room\nall sent true\ntrue true\nno room\ntimed out true\n",
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_parked_connection_cannot_keep_a_borrow() {
    let dir = temp_dir("borrow");
    let src = r#"
import { WakeReason } from "std/net"
import { TlsStream } from "std/tls"

fn woke(stream: TlsStream, held: &str, reason: WakeReason) {}

fn leave(stream: TlsStream, name: &str) fails str {
    stream.park_with(1000, name, woke)
}

fn go_on(stream: TlsStream, held: [&str], reason: WakeReason) {}

fn send(stream: TlsStream, name: &str) fails str {
    stream.park_writing_with(1000, [name], go_on)
}

fn main() {}
"#;
    let out = kraken(&["check", "main.kr"], src, &dir);
    let text = String::from_utf8(out.stderr).unwrap();
    assert!(!out.status.success());
    assert!(
        text.contains("error: cannot send `&str` across tasks"),
        "{text}"
    );
    assert!(
        text.contains("error: cannot send `[&str]` across tasks"),
        "{text}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn only_programs_with_tls_have_it() {
    let dir = temp_dir("unused");
    let tls = |src: &str| {
        let out = kraken(&["emit-c", "main.kr"], src, &dir);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout)
            .unwrap()
            .contains("#define KR_STD_TLS\n")
    };
    assert!(!tls(
        "import \"std/net\"\n\nfn main() { print(net.stopping()) }\n"
    ));
    assert!(tls(
        "import { Trust } from \"std/tls\"\n\nfn main() {\n    let trust = Trust.system() else _ { return }\n    print(1)\n}\n"
    ));
    let _ = fs::remove_dir_all(&dir);
}

/// The library for TLS has 2 MB. A program only gets it if it can make a connection, a list of certificates or a server.
/// Knowing the types isn't enough, also if it could close or read a connection that is never there.
///
/// On a Mac, loading the parts of macOS that check certificates takes longer than the rest of a small program. A program
/// only gets them if it can ask whom this computer trusts.
#[test]
fn only_programs_with_tls_have_the_library() {
    let dir = temp_dir("library");
    let without = r#"
import { TcpListener, TcpStream, WakeReason } from "std/net"
import "std/sync"
import { TlsServer, TlsStream, Trust } from "std/tls"

enum Wire {
    Plain(TcpStream)
    Secure(TlsStream)
}

struct Connection {
    wire: Wire

    fn send(&mut self, text: &str) fails str {
        when &mut self.wire {
            Plain(stream) { try stream.write_str(text, 1000) }
            Secure(stream) { try stream.write_str(text, 1000) }
        }
    }

    fn wait(self) fails str {
        when self.wire {
            Plain(stream) { stream.park(10, plain_again) }
            Secure(stream) { stream.park(10, secure_again) }
        }
    }
}

/// A function of this program, also if it belongs to a type of the library.
trait Named {
    fn name() -> str
}

impl Named for TlsStream {
    fn name() -> str { return "a stream" }
}

struct Pool { all: [TlsStream], by_name: [str: TlsStream], trust: Trust?, server: TlsServer? }

fn plain_again(stream: TcpStream, _reason: WakeReason) { print("again") }

fn secure_again(stream: TlsStream, _reason: WakeReason) { print(stream.protocol()) }

fn serve(server: &TlsServer, stream: TcpStream) -> TlsStream fails str {
    return try server.clone_handle().accept(stream, 1000)
}

fn main() fails str {
    let pool = Pool(all: [], by_name: [:], trust: none, server: none)
    print(pool.all.len(), pool.by_name.len(), pool.trust.is_some())
    let listener = try TcpListener.bind("127.0.0.1", 0)
    let _client = try TcpStream.connect("127.0.0.1", listener.port(), 1000)
    let stream = try listener.accept(1000)
    if let server = pool.server {
        let _stream = try serve(server, stream)
        return
    }
    print(TlsStream.name())
    let mut connection = Connection(wire: Wire.Plain(stream))
    try connection.send("hi")
    try connection.wait()
    let _done = sync.wait_all(10000)
}
"#;
    let with = [
        // The certificate is written by hand, so `new` is the first function of `std/tls`.
        ("server", "TlsServer.new(&[TlsCert(chain: str(\"x\"), key: str(\"x\"))], \"\")", "The text is not a valid certificate\n"),
        ("trust", "Trust.from_pem(\"x\")", "The list of trusted certificates is not valid\n"),
        ("own_list", "own_list()", "The list of trusted certificates is not valid\n"),
        ("client", "[TlsStream.connect][0](\"127.0.0.1\", 1, 1000)", "Connection refused\n"),
        ("system", "maybe()", "not asked\n"),
        ("large_system", "maybe()", "not asked\n"),
    ];
    let own_list = "fn own_list() -> TlsStream fails str {
    let trust = try Trust.from_pem(\"x\")
    if os.args().len() < 5 { return try TlsStream.connect_with(\"127.0.0.1\", 1, \"\", &trust, 1000) }
    return try TlsStream.upgrade(try TcpStream.connect(\"127.0.0.1\", 1, 1000), \"a\", \"\", &trust, 1000)
}";
    let maybe = "fn maybe() -> Trust fails str {
    if os.args().len() < 5 { fail \"not asked\" }
    return try Trust.system()
}";
    // The compiler builds a large program in several parts.
    let many: String = (0..70).map(|i| format!("fn f{i}(n: int) -> int {{\n    return n * {i}\n}}\n")).collect();
    let calls: String = (0..70).map(|i| format!("    sum += f{i}(1)\n")).collect();
    let main = format!("{many}\nfn main() fails str {{\n    let mut sum = 0\n{calls}    assert(sum == 2415)\n");
    let large = without.replace("fn main() fails str {\n", &main);
    assert_ne!(large, without);
    let with = with.map(|(name, call, said)| {
        let import = "import { TcpStream } from \"std/net\"\nimport \"std/os\"\nimport { TlsCert, TlsServer, TlsStream, Trust } from \"std/tls\"";
        let more = match name {
            "own_list" => own_list.to_string(),
            "system" => maybe.to_string(),
            "large_system" => format!("{maybe}\n\n{many}\nfn sum() -> int {{\n    let mut sum = 0\n{calls}    return sum\n}}"),
            _ => String::new(),
        };
        let sum = if name == "large_system" { "    assert(sum() == 2415)\n" } else { "" };
        let main = format!("fn main() {{\n{sum}    let _made = {call} else err {{ print(err); return }}\n}}\n");
        (name, format!("{import}\n\n{more}\n\n{main}"), said, true)
    });
    let without = [("types", without), ("large", &large)].map(|(name, src)| (name, src.to_string(), "0 0 false\na stream\nagain\n", false));
    for (name, src, said, has_library) in with.into_iter().chain(without) {
        for mode in ["--debug", "--release"] {
            let built = kraken(&["build", mode, "main.kr", "-o", name], &src, &dir);
            assert!(built.status.success(), "{name}: {}", String::from_utf8_lossy(&built.stderr));
            let program = fs::read(dir.join(name)).unwrap();
            // A message that only this library has.
            let is_there = program.windows(7).any(|text| text == b"AWS-LC ");
            assert_eq!(is_there, has_library, "{name} {mode}: {} bytes", program.len());
            let asks_macos = program.windows(20).any(|text| text == b"/Security.framework/");
            let can_ask = cfg!(target_os = "macos") && ["client", "system", "large_system"].contains(&name);
            assert_eq!(asks_macos, can_ask, "{name} {mode}");
            let out = Command::new(dir.join(name)).output().unwrap();
            assert_eq!(String::from_utf8_lossy(&out.stdout), said, "{name} {mode}: {}", String::from_utf8_lossy(&out.stderr));
        }
    }
    let _ = fs::remove_dir_all(&dir);
}

/// `std/http` gets an error of the runtime as a text, and finds out from that what has happened.
#[test]
fn http_calls_know_the_texts_of_the_runtime() {
    let client = include_str!("../stdlib/http/client.kr");
    let runtime = [include_str!("../src/runtime/sys.h"), include_str!("../src/runtime/tls.h")].concat();
    for text in ["No address found for this name", "Larger than allowed"] {
        assert!(client.contains(&format!("err == \"{text}\"")), "client.kr doesn't look for: {text}");
        assert!(runtime.contains(&format!("text = \"{text}\";")), "the runtime doesn't say: {text}");
    }
    // Each problem with a certificate has this word in it, and nothing else that can happen to a client.
    let about = |kind: &str| {
        let line = runtime.lines().find(|line| line.contains(&format!("case KR_ERR_TLS_{kind}: text = "))).expect(kind);
        line.contains("certificate")
    };
    for kind in ["ISSUER", "EXPIRED", "HOST", "CERT", "NO_LIST"] {
        assert!(about(kind), "{kind}");
    }
    for kind in ["CUT", "NOT_TLS", "VERSION", "BROKEN", "PROTOCOL"] {
        assert!(!about(kind), "{kind}");
    }
}

/// Only functions that can run count for the library and for the frameworks of macOS. All others are left out by clang, so
/// a library can have a function for HTTPS that this program doesn't use.
#[test]
fn functions_that_never_run_bring_no_library() {
    let dir = temp_dir("runs");
    let [app, asker] = ["app", "asker"].map(|name| {
        let folder = dir.join(name);
        fs::create_dir_all(folder.join("src")).unwrap();
        fs::write(folder.join("kraken.toml"), format!("[package]\nname = \"{name}\"\nversion = \"1.0.0\"\nkraken = \"0.4\"\n")).unwrap();
        folder
    });
    let ask = r#"import { TlsCert, TlsServer, TlsStream } from "std/tls"

/// Asks a server.
pub fn ask() -> str {
    let _made = TlsStream.connect("127.0.0.1", 1, 1000) else err { return err }
    return str("made")
}

/// Starts a server.
pub fn serve() -> str {
    let _made = TlsServer.new(&[TlsCert(chain: str("x"), key: str("x"))], "") else err { return err }
    return str("made")
}

/// Never uses TLS.
pub fn hello() -> str { return str("hello") }
"#;
    fs::write(asker.join("src/asker.kr"), ask).unwrap();
    let kraken = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_kraken")).args(args).current_dir(&app).output().expect("run kraken");
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    };
    fs::write(app.join("src/main.kr"), "fn main() {}\n").unwrap();
    kraken(&["add", "../asker"]);

    let (hello, server, client) = ((false, false), (true, false), (true, true));
    let refused = "Connection refused\n";
    let programs = [
        // Nothing calls `ask`, or only functions that never run do.
        ("fn main() { print(asker.hello()) }", "hello\n", hello),
        ("fn main() { print(asker.serve()) }", "The text is not a valid certificate\n", server),
        (
            "fn a(n: int) -> str {
    if n == 0 { return asker.ask() }
    return b(n - 1)
}
fn b(n: int) -> str { return a(n) }
fn c() -> str {
    let f = || a(1)
    return f()
}
fn main() { print(asker.hello()) }",
            "hello\n",
            hello,
        ),
        // A function can run without a call that names it.
        ("fn main() {\n    for f in [asker.hello, asker.ask] { print(f()) }\n}", "hello\nConnection refused\n", client),
        ("fn run(f: &fn() -> str) -> str { return f() }\nfn main() { print(run(|| asker.ask())) }", refused, client),
        (
            "struct Job { run: fn() -> str }
fn job(n: int) -> Job { return Job(run: || if n == 1 { asker.ask() } else { str(\"\") }) }
fn main() {
    let job = job(1)
    print((job.run)())
}",
            refused,
            client,
        ),
        ("fn main() {\n    let task = sync.spawn(|| asker.ask())\n    print(task.wait())\n}", refused, client),
        // The C code calls these where the program only drops, compares or shows a value.
        (
            "struct Goes {
    n: int

    auto fn close(self) { print(asker.ask()) }
}
struct Holder { all: [Goes] }
fn main() {
    let mut holder = Holder(all: [Goes(n: 1)])
    holder.all.clear()
    print(holder.all.len())
}",
            "Connection refused\n0\n",
            client,
        ),
        (
            "struct Same {
    n: int

    fn equals(&self, other: &Same) -> bool {
        print(asker.ask())
        return self.n == other.n
    }
}
fn main() { print([Same(n: 1)] == [Same(n: 1)]) }",
            "Connection refused\ntrue\n",
            client,
        ),
        (
            "struct Shown { n: int }
impl Debug for Shown {
    fn string(&self) -> str { return f\"{self.n} {asker.ask()}\" }
}
fn main() { print([Shown(n: 1)]) }",
            "[1 Connection refused]\n",
            client,
        ),
        // C calls it.
        (
            "extern \"C\" from \"stdlib.h\" {
    fn atexit(f: fn()) -> i32
}
fn bye() { print(asker.ask()) }
fn main() { atexit(bye) }",
            refused,
            client,
        ),
    ];
    for (i, (code, said, (has_library, can_ask))) in programs.iter().enumerate() {
        fs::write(app.join("src/main.kr"), format!("import \"asker\"\nimport \"std/sync\"\n\n{code}\n")).unwrap();
        for mode in ["--debug", "--release"] {
            let name = format!("program{i}");
            kraken(&["build", mode, "-o", &name]);
            let program = fs::read(app.join(&name)).unwrap();
            let has = |text: &[u8]| program.windows(text.len()).any(|part| part == text);
            assert_eq!(has(b"AWS-LC "), *has_library, "{mode}: {code}");
            assert_eq!(has(b"/Security.framework/"), cfg!(target_os = "macos") && *can_ask, "{mode}: {code}");
            let out = Command::new(app.join(&name)).output().unwrap();
            assert_eq!(String::from_utf8_lossy(&out.stdout), *said, "{mode}: {}\n{code}", String::from_utf8_lossy(&out.stderr));
        }
    }
    // Tests start by themselves.
    fs::write(app.join("src/main.kr"), "import \"asker\"\n\nfn main() {}\n\ntest \"it asks\" { assert(asker.ask() == \"Connection refused\") }\n").unwrap();
    kraken(&["test"]);
    let _ = fs::remove_dir_all(&dir);
}
