use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn kraken_bin() -> &'static str {
    env!("CARGO_BIN_EXE_kraken")
}

fn temp_dir(name: &str) -> PathBuf {
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "kraken_net_sqlite_{name}_{}_{id}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn build_program(dir: &Path, name: &str, src: &str) -> PathBuf {
    let kr_path = dir.join(format!("{name}.kr"));
    let bin_path = dir.join(name);
    fs::write(&kr_path, src).expect("write .kr");
    let out = Command::new(kraken_bin())
        .arg("build")
        .arg(&kr_path)
        .arg("-o")
        .arg(&bin_path)
        .output()
        .expect("invoke kraken build");
    assert!(
        out.status.success(),
        "kraken build failed for {name}:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    bin_path
}

fn emit_c_output(dir: &Path, name: &str, src: &str) -> String {
    let kr_path = dir.join(format!("{name}.kr"));
    fs::write(&kr_path, src).expect("write .kr");
    let out = Command::new(kraken_bin())
        .arg("emit-c")
        .arg(&kr_path)
        .output()
        .expect("invoke kraken emit-c");
    assert!(
        out.status.success(),
        "kraken emit-c failed for {name}:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).expect("utf-8 C output")
}

#[test]
fn std_sqlite_end_to_end_transactions_types_fts5_and_readonly() {
    let dir = temp_dir("sqlite_e2e");
    let bin = build_program(
        &dir,
        "sqlite_app",
        r#"
import "std/sqlite"
import "std/fs"

fn main() {
    let root = fs.make_temp_dir() else err { print("tmp:", err); return }
    let db_path = f"{root}/app.db"

    // 1. Open DB, create schema + FTS5 virtual table, insert rows in transaction
    {
        let db = sqlite.Db.open(&db_path) else err { print("open:", err); return }
        db.exec("CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE, score REAL, payload BLOB, note TEXT); CREATE VIRTUAL TABLE docs USING fts5(title, body);") else err { print("schema:", err); return }

        print("tx0:", db.in_transaction())
        db.begin_write() else err { print("begin:", err); return }
        print("tx1:", db.in_transaction())

        let mut ins = db.prepare("INSERT INTO items (name, score, payload, note) VALUES (?1, ?2, ?3, ?4)") else err {
            print("prep:", err)
            return
        }
        let blob1: [u8] = [0u8, 1u8, 255u8, 42u8]
        ins.bind_text(1, "alpha") else err { print(err); return }
        ins.bind_float(2, 9.5) else err { print(err); return }
        ins.bind_bytes(3, &blob1) else err { print(err); return }
        ins.bind_null(4) else err { print(err); return }
        let _ = ins.step() else err { print("step1:", err); return }
        print("ins1:", db.changes(), db.last_id())

        ins.reset()
        let empty_blob: [u8] = []
        ins.bind_text(1, "beta") else err { print(err); return }
        ins.bind_float(2, 4.25) else err { print(err); return }
        ins.bind_bytes(3, &empty_blob) else err { print(err); return }
        ins.bind_text(4, "second row") else err { print(err); return }
        let _ = ins.step() else err { print("step2:", err); return }
        print("ins2:", db.changes(), db.last_id())

        // clear_bindings resets parameters to NULL; UNIQUE violation fails cleanly
        ins.clear_bindings()
        ins.bind_text(1, "alpha") else err { print(err); return }
        let _ = ins.step() else dup {
            print("dup:", dup.contains("UNIQUE"))
            db.commit() else err { print("commit:", err); return }
            print("tx2:", db.in_transaction())

            // Rollback test: inserted row must not persist
            db.begin() else err { print(err); return }
            db.exec("INSERT INTO items (name, score) VALUES ('rolled-back', 1.0)") else err { print(err); return }
            db.rollback() else err { print(err); return }

            // Populate FTS5 virtual table
            db.exec("INSERT INTO docs (title, body) VALUES ('Kraken Guide', 'Fast C++ alternative with safe memory'); INSERT INTO docs (title, body) VALUES ('Cooking Notes', 'How to bake sourdough bread');") else err { print(err); return }

            // Query items and verify all column types
            let mut q = db.prepare("SELECT id, name, score, payload, note FROM items ORDER BY id") else err {
                print(err)
                return
            }
            print("cols:", q.column_count())
            while true {
                let has_row = q.step() else err { print(err); return }
                if !has_row { break }
                let id = q.column_int(0) else err { print(err); return }
                let name = q.column_text(1) else err { print(err); return }
                let score = q.column_float(2) else err { print(err); return }
                let payload = q.column_bytes(3) else err { print(err); return }
                let is_null = q.column_is_null(4)
                let note = is_null ? str("NULL") : (q.column_text(4) else err { print(err); return })
                print("row:", id, name, score, payload, is_null, note)
            }

            // Type mismatch on column read fails cleanly
            q.reset()
            let _ = q.step() else err { print(err); return }
            let _ = q.column_int(1) else terr {
                print("type-err:", !terr.is_empty())

                // FTS5 search with fts5_quote safely escaping special chars like c++
                let quoted = sqlite.fts5_quote("c++ safe")
                print("fts-q:", quoted)
                let mut fq = db.prepare("SELECT title FROM docs WHERE docs MATCH ?1") else err {
                    print(err)
                    return
                }
                fq.bind_text(1, &quoted) else err { print(err); return }
                while true {
                    let has_row = fq.step() else err { print(err); return }
                    if !has_row { break }
                    let title = fq.column_text(0) else err { print(err); return }
                    print("fts-hit:", title)
                }

                // Dropping db BEFORE stmt must still be safe (refcounted handle)
                db.close()
                let still_cols = fq.column_count()
                fq.close()
                print("after-db-close:", still_cols)
                return
            }
            return
        }
        return
    }
}
"#,
    );

    let out = Command::new(&bin).output().expect("run sqlite_app");
    assert!(
        out.status.success(),
        "sqlite_app failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        concat!(
            "tx0: false\n",
            "tx1: true\n",
            "ins1: 1 1\n",
            "ins2: 1 2\n",
            "dup: true\n",
            "tx2: false\n",
            "cols: 5\n",
            "row: 1 alpha 9.5 [0, 1, 255, 42] true NULL\n",
            "row: 2 beta 4.25 [] false second row\n",
            "type-err: true\n",
            "fts-q: \"c++\" \"safe\"\n",
            "fts-hit: Kraken Guide\n",
            "after-db-close: 1\n",
        )
    );

    // 2. Test Db.open_readonly on a persisted DB + cached sqlite3.o reuse on second build!
    let ro_bin = build_program(
        &dir,
        "sqlite_ro",
        r#"
import "std/sqlite"
import "std/fs"

fn main() {
    let root = fs.make_temp_dir() else err { print(err); return }
    let db_path = f"{root}/ro.db"
    {
        let db = sqlite.Db.open(&db_path) else err { print(err); return }
        db.exec("CREATE TABLE kv (k TEXT, v INT); INSERT INTO kv VALUES ('x', 7); PRAGMA journal_mode=DELETE;") else err {
            print(err)
            return
        }
    }
    {
        let ro = sqlite.Db.open_readonly(&db_path) else err { print("ro-open:", err); return }
        let mut q = ro.prepare("SELECT v FROM kv WHERE k = ?1") else err { print(err); return }
        q.bind_text(1, "x") else err { print(err); return }
        let has_row = q.step() else err { print(err); return }
        let v = q.column_int(0) else err { print(err); return }
        print("ro-read:", has_row, v)
        ro.exec("INSERT INTO kv VALUES ('y', 8)") else werr {
            print("ro-refused:", !werr.is_empty())
            q.close()
            ro.close()
            fs.remove(&db_path) else err { print(err); return }
            fs.remove(&root) else err { print(err); return }
            return
        }
        print("unexpected readonly write")
    }
}
"#,
    );
    let ro_out = Command::new(&ro_bin).output().expect("run sqlite_ro");
    assert!(
        ro_out.status.success(),
        "sqlite_ro failed:\n{}",
        String::from_utf8_lossy(&ro_out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&ro_out.stdout),
        "ro-read: true 7\nro-refused: true\n"
    );

    // Verify cached sqlite3-*.o exists in the cache of this user (see `src/cache.rs`).
    let own = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).filter(|path| path.is_absolute());
    let cache_dir = own
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap()).join(".cache"))
        .join("kraken");
    let has_cached_obj = fs::read_dir(&cache_dir)
        .expect("the cache should exist")
        .flatten()
        .any(|e| {
            let name = e.file_name();
            let s = name.to_string_lossy();
            s.starts_with("sqlite3-") && s.ends_with(".o")
        });
    assert!(has_cached_obj, "expected cached sqlite3-*.o in {}", cache_dir.display());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn std_net_compile_lint_signals_and_optional_loopback() {
    let dir = temp_dir("net_all");
    let src = r#"import "std/net"

fn exercise_stream(s: &mut net.TcpStream) -> usize fails str {
    try s.write_str("ping", 1000)
    try s.write_all(&[10u8], 1000)
    try s.shutdown_write()
    let mut buf: [u8] = []
    let n = try s.read(&mut buf, 1024, 1000)
    s.close_now(100)
    return n + buf.len()
}

fn main() {
    net.stop_on_signals() else err {
        print("sig-err:", err)
        return
    }
    print("before:", net.stopping())
    net.stop() else err {
        print("stop-err:", err)
        return
    }
    print("after:", net.stopping())

    // Verify TcpListener/TcpStream APIs compile cleanly; loopback bind may be
    // blocked inside a restricted sandbox, which is handled gracefully.
    let mut listener = net.TcpListener.bind("127.0.0.1", 0u16) else _ {
        print("sandbox-no-bind")
        return
    }
    let p = listener.port()
    print("bound:", p > 0u16)
    let mut c = net.TcpStream.connect("127.0.0.1", p, 2000) else _ {
        listener.close_now()
        return
    }
    let _ = exercise_stream(&mut c) else _ {
        listener.close_now()
        return
    }
    let _ = listener.accept(50) else _ {
        listener.close_now()
        return
    }
    listener.close_now()
}
"#;
    let kr_path = dir.join("net_app.kr");
    fs::write(&kr_path, src).expect("write net_app.kr");

    // 1. `kraken lint` passes cleanly on std/net usage.
    let lint = Command::new(kraken_bin())
        .arg("lint")
        .arg(&kr_path)
        .output()
        .expect("invoke kraken lint");
    assert!(
        lint.status.success(),
        "kraken lint failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&lint.stdout),
        String::from_utf8_lossy(&lint.stderr)
    );
    assert!(
        String::from_utf8_lossy(&lint.stdout).contains("1 file checked, no problems"),
        "{}",
        String::from_utf8_lossy(&lint.stdout)
    );

    // 2. `kraken build` compiles cleanly and executes stop_on_signals / stop / stopping.
    let bin = build_program(&dir, "net_bin", src);
    let run = Command::new(&bin).output().expect("run net_bin");
    assert!(
        run.status.success(),
        "net_bin failed:\n{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(
        stdout.starts_with("before: false\nafter: true\n"),
        "unexpected net_bin stdout:\n{stdout}"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn std_net_and_sqlite_headers_are_emitted_only_when_used() {
    let dir = temp_dir("headers");

    let plain_c = emit_c_output(&dir, "plain", "fn main() { print(1) }\n");
    for needle in ["#define KR_TASKS 1", "KR_STD_SYNC", "KR_STD_NET", "KR_STD_SQLITE"] {
        assert!(!plain_c.contains(needle), "plain program emitted {needle}");
    }

    let sqlite_c = emit_c_output(
        &dir,
        "only_sqlite",
        "import \"std/sqlite\"\nfn main() { print(sqlite.fts5_quote(\"hi\")) }\n",
    );
    assert!(sqlite_c.contains("KR_STD_SQLITE"));
    assert!(sqlite_c.contains("KR_STD_TEXT"));
    assert!(sqlite_c.contains("KR_STD_SYS"));
    assert!(sqlite_c.contains("KR_STD_CLOCK"));
    for needle in [
        "#define KR_TASKS 1",
        "KR_STD_SYNC",
        "KR_STD_NET",
        "KR_STD_OS",
        "KR_STD_FS",
        "KR_STD_EXEC",
    ] {
        assert!(!sqlite_c.contains(needle), "sqlite-only program emitted {needle}");
    }

    let net_c = emit_c_output(
        &dir,
        "only_net",
        "import \"std/net\"\nfn main() { print(net.stopping()) }\n",
    );
    assert!(net_c.contains("#define KR_TASKS 1"));
    assert!(net_c.contains("KR_STD_SYNC"));
    assert!(net_c.contains("KR_STD_NET"));
    assert!(net_c.contains("KR_STD_TEXT"));
    assert!(net_c.contains("KR_STD_SYS"));
    assert!(net_c.contains("KR_STD_CLOCK"));
    for needle in ["KR_STD_SQLITE", "KR_STD_OS", "KR_STD_FS", "KR_STD_EXEC"] {
        assert!(!net_c.contains(needle), "net-only program emitted {needle}");
    }

    let _ = fs::remove_dir_all(&dir);
}

/// Full loopback TCP echo + HTTP-style round-trip test.
/// Marked `#[ignore]` because sandboxed environments block `bind()`/`listen()`.
/// Run with `cargo test --test net_and_sqlite_bindings -- --ignored` outside a network sandbox.
#[test]
#[ignore]
fn std_net_loopback_tcp_echo_roundtrip() {
    let dir = temp_dir("net_loopback");
    let bin = build_program(
        &dir,
        "loopback_echo",
        r#"
import "std/net"
import "std/http"

fn main() {
    let mut listener = net.TcpListener.bind("127.0.0.1", 0u16) else err {
        print("bind err:", err)
        return
    }
    let port = listener.port()
    let mut client = net.TcpStream.connect("127.0.0.1", port, 2000) else err {
        print("connect err:", err)
        return
    }
    let mut server = listener.accept(2000) else err {
        print("accept err:", err)
        return
    }

    client.write_str("GET /ping HTTP/1.1\r\nHost: localhost\r\n\r\n", 2000) else err {
        print("cwrite:", err)
        return
    }
    client.shutdown_write() else err { print("shut:", err); return }

    let mut req_buf: [u8] = []
    while true {
        let n = server.read(&mut req_buf, 4096, 2000) else err { print("sread:", err); return }
        if n == 0 { break }
    }
    let req_text = http.to_text(&req_buf) else str("bad")
    server.write_str("HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\npong", 2000) else err {
        print("swrite:", err)
        return
    }
    server.close_now(1000)

    let mut resp_buf: [u8] = []
    while true {
        let n = client.read(&mut resp_buf, 4096, 2000) else err { print("cread:", err); return }
        if n == 0 { break }
    }
    let resp_text = http.to_text(&resp_buf) else str("bad")
    print(
        port > 0u16,
        server.peer_ip == "127.0.0.1",
        client.peer_ip == "127.0.0.1",
        client.peer_port == port,
        req_text.starts_with("GET /ping"),
        resp_text.ends_with("pong"),
    )
    listener.close_now()
}
"#,
    );
    let out = Command::new(&bin).output().expect("run loopback_echo");
    let _ = fs::remove_dir_all(&dir);
    assert!(
        out.status.success(),
        "loopback_echo failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "true true true true true true\n"
    );
}

#[test]
fn std_net_sends_two_texts_in_parts() {
    let dir = temp_dir("net_parts");
    let src = r#"import { TcpListener, TcpStream } from "std/net"
import "std/sync"
import { Sender } from "std/sync"

fn send(stream: TcpStream, said: Sender[str]) {
    let mut stream = stream
    let error = sent(&mut stream) else err {
        let _ = said.send(f"failed: {err}")
        return
    }
    let _ = said.send(error)
}

fn sent(stream: &mut TcpStream) -> str fails str {
    let mut large: [u8] = []
    for i in 0..300000 { large.push((i % 251) as u8) }
    try stream.write_parts("head ".bytes(), &large, 1000, 10000)
    try stream.write_parts(&[], "|only the rest".bytes(), 1000, 10000)
    try stream.write_parts("|only the first".bytes(), &[], 1, 10000)
    try stream.write_parts(&[], &[], 1000, 10000)
    stream.write_parts("never".bytes(), &[], 0, 10000) else err { return f"part 0: {err}" }
    return str("part 0 was allowed")
}

fn read_all(stream: &mut TcpStream) -> [u8] fails str {
    let mut all: [u8] = []
    while (try stream.read(&mut all, 65536, 10000)) > 0 {}
    return all
}

fn work() fails str {
    let listener = try TcpListener.bind("127.0.0.1", 0)
    let said = sync.channel[str](1)
    let visitor = try TcpStream.connect("127.0.0.1", listener.port(), 5000)
    let mut stream = try listener.accept(5000)
    sync.spawn2(send, visitor, said.sender)
    let all = try read_all(&mut stream)
    print(all.len(), str.from_utf8(all[..5]), str.from_utf8(all[300005..]))
    let mut right = true
    for i in 0..300000 { right = right && all[i + 5] == (i % 251) as u8 }
    print(right, said.receiver.recv_timeout(10000) else str("nothing"))

    // Nobody reads this, so at some point there is no more room.
    let mut late = try TcpStream.connect("127.0.0.1", listener.port(), 5000)
    let silent = try listener.accept(5000)
    let mut much: [u8] = []
    for _ in 0..30000000 { much.push(1) }
    late.write_parts("head".bytes(), &much, 1000000000, 300) else err {
        print("late:", err)
        return
    }
    silent.close()
}

fn main() {
    work() else err {
        print("failed:", err)
        return
    }
}
"#;
    let program = build_program(&dir, "net_parts", src);
    let out = Command::new(&program).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let shown = String::from_utf8_lossy(&out.stdout);
    let (start, late) = shown.split_once("late: ").expect("nobody read, so it should be late");
    assert_eq!(
        start,
        "300034 \"head \" \"|only the rest|only the first\"\ntrue part 0: Invalid argument\n"
    );
    assert!(late.contains("timed out"), "{late}");
    let _ = fs::remove_dir_all(&dir);
}

/// Uses only this computer's own addresses, and a Unix socket in the folder of the test.
#[test]
fn std_net_parking_unix_sockets_udp_and_stop() {
    let dir = temp_dir("net_more");
    let src = r#"
import "std/net"
import { Datagram, TcpListener, TcpStream, UdpSocket, UnixListener, UnixStream, WakeReason } from "std/net"
import "std/os"
import "std/sync"
import { Sender } from "std/sync"

fn why(reason: &WakeReason) -> &str {
    return when reason {
        Ready { "ready" }
        TimedOut { "timed out" }
        Stopped { "stopped" }
        Closed { "closed" }
    }
}

struct Visitor {
    name: str
    said: Sender[str]

    auto fn close(self) { print("visitor gone:", self.name) }
}

fn woke(stream: TcpStream, reason: WakeReason) {
    print("woke:", why(&reason), stream.peer_ip)
}

fn answer(stream: TcpStream, visitor: Visitor, reason: WakeReason) {
    let mut stream = stream
    let mut buf: [u8] = []
    let got = stream.read(&mut buf, 100, 1000) else err {
        let _ = visitor.said.send(f"{visitor.name}: {why(&reason)}, {err}")
        return
    }
    let _ = visitor.said.send(f"{visitor.name}: {why(&reason)}, {got} bytes")
}

fn answer_unix(stream: UnixStream, said: Sender[str], reason: WakeReason) {
    let mut stream = stream
    let mut buf: [u8] = []
    let got = stream.read(&mut buf, 100, 1000) else _ { return }
    stream.write_all(&buf, 1000) else _ { return }
    let _ = said.send(f"unix: {why(&reason)}, {got} bytes")
}

fn tcp() fails str {
    let listener = try TcpListener.bind("127.0.0.1", 0)
    let said = sync.channel[str](4)

    let mut out = try TcpStream.connect("127.0.0.1", listener.port(), 1000)
    let there = try listener.accept(1000)
    try there.park_with(5000, Visitor(name: str("ann"), said: said.sender.clone_handle()), answer)
    try out.write_str("hello", 1000)
    print(sync.wait_all(5000), said.receiver.recv() else str("nothing"))

    let quiet = try TcpStream.connect("127.0.0.1", listener.port(), 1000)
    let there2 = try listener.accept(1000)
    try there2.park(30, woke)
    print(sync.wait_all(5000))

    let mut gone = try TcpStream.connect("127.0.0.1", listener.port(), 1000)
    gone.close_now(0)
    gone.park_with(5000, Visitor(name: str("bob"), said: said.sender), answer) else err {
        print("not parked:", err)
        return
    }
}

fn unix(path: &str) fails str {
    let listener = try UnixListener.bind(path)
    let said = sync.channel[str](4)
    let mut out = try UnixStream.connect(path, 1000)
    let there = try listener.accept(1000)
    try there.park_with(5000, said.sender, answer_unix)
    try out.write_str("hi", 1000)
    try out.wait(1000)
    let mut buf: [u8] = []
    print("unix answer:", try out.read(&mut buf, 100, 1000), buf)
    print(said.receiver.recv() else str("nothing"))
    let again = UnixListener.bind(path) else err {
        print("second bind:", err)
        return
    }
}

fn udp() fails str {
    let server = try UdpSocket.bind("127.0.0.1", 0)
    let client = try UdpSocket.bind("127.0.0.1", 0)
    try client.send_str_to("ping", "127.0.0.1", server.port(), 1000)
    try server.wait(1000)
    let got = try server.recv_from(100, 1000)
    print("udp:", got.data, got.peer_ip, got.peer_port == client.port())
    try server.reply(&got, &got.data, 1000)
    try server.reply_str(&got, "pong", 1000)
    print("udp back:", (try client.recv_from(100, 1000)).data, (try client.recv_from_or_stop(100, 1000)).data)
    try client.send_to(&got.data, "127.0.0.1", server.port(), 1000)
    let _ = server.recv_from(3, 1000) else err {
        print("too long:", err)
        return
    }
}

fn stops() fails str {
    let listener = try TcpListener.bind("127.0.0.1", 0)
    let quiet = try TcpStream.connect("127.0.0.1", listener.port(), 1000)
    let there = try listener.accept(1000)
    try there.park(-1, woke)
    let socket = try UdpSocket.bind("", 0)
    try net.stop()
    print(sync.wait_all(5000))
    let _ = socket.recv_from_or_stop(100, 1000) else err {
        print("udp stop:", err)
        return
    }
}

fn all(path: &str) fails str {
    try tcp()
    try unix(path)
    try udp()
    try stops()
}

fn main() {
    let args = os.args()
    all(&args[1]) else err {
        print("failed:", err)
        return
    }
}
"#;
    let expected = "\
visitor gone: ann
true ann: ready, 5 bytes
woke: timed out 127.0.0.1
true
visitor gone: bob
not parked: Bad file descriptor
unix answer: 2 [104, 105]
unix: ready, 2 bytes
second bind: Address already in use
udp: [112, 105, 110, 103] 127.0.0.1 true
udp back: [112, 105, 110, 103] [112, 111, 110, 103]
too long: Larger than allowed
woke: stopped 127.0.0.1
true
udp stop: The program was asked to stop
";
    same_in_each_build(&dir, src, expected);
    let _ = fs::remove_dir_all(&dir);
}

/// Builds the program in three ways, runs all of them, and compares what they print. The program gets a name for a Unix
/// socket.
fn same_in_each_build(dir: &Path, src: &str, expected: &str) {
    let c_path = dir.join("app.c");
    fs::write(&c_path, emit_c_output(dir, "app", src)).unwrap();
    // A path of a Unix socket has to be short, so this one is not a full path.
    let start = |bin: &Path, socket: &str| Command::new(bin).arg(socket).current_dir(dir).output().unwrap();
    std::thread::scope(|scope| {
        for kind in ["fast", "address,undefined", "thread"] {
            let (c_path, dir, start) = (&c_path, dir, &start);
            scope.spawn(move || {
                let bin = dir.join(kind);
                let mut clang = Command::new("clang");
                clang.args(["-std=c11", "-fwrapv", "-fexceptions", "-Wall", "-Wextra", "-Werror"]);
                if kind == "fast" {
                    clang.args(["-O2", "-DKR_CHECK_ALLOC_SIZE"]);
                } else {
                    clang.args(["-O1", "-g", "-DKR_PLAIN_MALLOC", "-fno-sanitize-recover=all"]);
                    clang.arg(format!("-fsanitize={kind}"));
                }
                let built = clang.arg("-o").arg(&bin).arg(c_path).arg("-lm").output().unwrap();
                assert!(built.status.success(), "{kind}: {}", String::from_utf8_lossy(&built.stderr));
                let out = start(&bin, &format!("{}.sock", &kind[..4]));
                assert!(out.status.success(), "{kind}: {}", String::from_utf8_lossy(&out.stderr));
                assert_eq!(String::from_utf8(out.stdout).unwrap(), expected, "{kind}");
            });
        }
    });
}

#[test]
fn tcp_sends_without_waiting() {
    let dir = temp_dir("net_some");
    let src = r#"
import "std/net"
import { TcpListener, TcpStream, WakeReason } from "std/net"
import "std/sync"
import { Receiver, Sender } from "std/sync"

struct Reply {
    text: [u8]
    /// How much of `text` is sent.
    at: usize
    timeout_ms: int
    said: Sender[str]

    auto fn close(self) { print("reply gone") }
}

/// Sends what there is room for, and goes on in another task when there is more room.
fn send(stream: TcpStream, reply: Reply) {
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
            stream.park_writing_with(timeout_ms, reply, go_on) else err {
                let _ = said.send(f"not parked: {err}")
                return
            }
            return
        }
        reply.at += sent
    }
    let _ = said.send(str("all sent"))
}

fn go_on(stream: TcpStream, reply: Reply, reason: WakeReason) {
    let why = when reason {
        Ready { "" }
        TimedOut { "timed out" }
        Stopped { "stopped" }
        Closed { "closed" }
    }
    if why == "" {
        send(stream, reply)
        return
    }
    let _ = reply.said.send(str(why))
}

/// More than the system keeps for a connection.
fn large() -> [u8] {
    let mut part: [u8] = []
    for i in 0..251000 { part.push((i % 251) as u8) }
    let mut text: [u8] = []
    for _ in 0..64 { text.extend(&part) }
    return text
}

/// Lets a visitor in and starts to send.
fn visitor(listener: &TcpListener, said: &Sender[str], timeout_ms: int) -> TcpStream fails str {
    let out = try TcpStream.connect("127.0.0.1", listener.port(), 1000)
    let there = try listener.accept(1000)
    send(there, Reply(text: large(), at: 0, timeout_ms: timeout_ms, said: said.clone_handle()))
    return out
}

/// Waits until all tasks are done, and shows how it ended.
fn show_end(said: &Receiver[str]) {
    let done = sync.wait_all(20000)
    let mut last = str("no room")
    while last == "no room" { last = said.try_recv() else str("nothing") }
    print(last, done)
}

fn refused(stream: &mut TcpStream) {
    let sent = stream.write_some("a".bytes(), "b".bytes()) else err {
        print(err)
        return
    }
    print("sent:", sent)
}

fn closed(listener: &TcpListener, said: &Sender[str]) fails str {
    let mut out = try TcpStream.connect("127.0.0.1", listener.port(), 1000)
    let there = try listener.accept(1000)
    print("nothing to send:", try out.write_some(&[], &[]))
    out.close_now(0)
    refused(&mut out)
    let reply = Reply(text: [], at: 0, timeout_ms: 0, said: said.clone_handle())
    out.park_writing_with(100, reply, go_on) else err {
        print(err)
        return
    }
}

fn work() fails str {
    let listener = try TcpListener.bind("127.0.0.1", 0)
    let said = sync.channel[str](100000)

    print("a visitor who reads later")
    let mut slow = try visitor(&listener, &said.sender, 10000)
    print(said.receiver.recv() else str("nothing"))
    let mut got: [u8] = []
    while got.len() < 16064000 {
        if (try slow.read(&mut got, 1000000, 10000)) == 0 { break }
    }
    show_end(&said.receiver)
    print(got == large())

    print("a visitor who reads nothing")
    let quiet = try visitor(&listener, &said.sender, 100)
    show_end(&said.receiver)

    print("a visitor who leaves")
    let mut leaves = try visitor(&listener, &said.sender, 10000)
    leaves.close_now(0)
    show_end(&said.receiver)

    print("a closed connection")
    try closed(&listener, &said.sender)

    print("a program that stops")
    let waits = try visitor(&listener, &said.sender, -1)
    try net.stop()
    show_end(&said.receiver)
}

fn main() {
    work() else err {
        print("failed:", err)
        return
    }
}
"#;
    let expected = "\
a visitor who reads later
no room
reply gone
all sent true
true
a visitor who reads nothing
reply gone
timed out true
a visitor who leaves
reply gone
the visitor is gone true
a closed connection
nothing to send: 0
Bad file descriptor
reply gone
Bad file descriptor
a program that stops
reply gone
stopped true
";
    same_in_each_build(&dir, src, expected);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_parked_connection_cannot_keep_a_borrow() {
    let dir = temp_dir("net_borrow");
    let file = dir.join("main.kr");
    fs::write(
        &file,
        r#"
import { TcpStream, UnixStream, WakeReason } from "std/net"

struct Held {
    text: &str
}

fn woke(stream: TcpStream, held: Held, reason: WakeReason) {}

fn woke_unix(stream: UnixStream, held: &str, reason: WakeReason) {}

fn leave(tcp: TcpStream, unix: UnixStream, name: &str) fails str {
    try tcp.park_with(1000, Held(text: name), woke)
    try unix.park_with(1000, name, woke_unix)
}

struct Page {
    lines: [&str]
}

fn go_on(stream: TcpStream, page: Page, reason: WakeReason) {}

fn send(stream: TcpStream, name: &str) fails str {
    try stream.park_writing_with(1000, Page(lines: [name]), go_on)
}

fn main() {}
"#,
    )
    .unwrap();
    let out = Command::new(kraken_bin()).arg("check").arg(&file).output().unwrap();
    let text = String::from_utf8(out.stderr).unwrap();
    assert!(!out.status.success());
    assert!(text.contains("error: cannot send `Held` across tasks"), "{text}");
    assert!(text.contains("error: cannot send `&str` across tasks"), "{text}");
    assert!(text.contains("error: cannot send `Page` across tasks"), "{text}");
    let _ = fs::remove_dir_all(&dir);
}
