# Cookbook

Short programs for common tasks. Press Run to try one, or Copy to take it.

## Read and write a file

```kraken
import "std/fs"

fn main() fails str {
    let folder = try fs.make_temp_dir()
    let path = f"{folder}/notes.txt"

    try fs.write_file(&path, "first\nsecond\n")
    let text = try fs.read_file(&path)
    for line in text.lines() { print(line) }

    try fs.remove_all(&folder)
}
//> first
//> second
```

More: [`std/fs`](std-fs.md)

## Count words

```kraken
import BTreeMap from "std/collections"

fn main() {
    let text = "the cat and the dog and the bird"
    let mut counts: BTreeMap[str, int] = BTreeMap.new()
    for word in text.split(" ") {
        let before = counts.get(word).copy() else 0
        let _ = counts.insert(word, before + 1)
    }
    for entry in counts.iter() { print(entry.key, entry.value) }
}
//> and 2
//> bird 1
//> cat 1
//> dog 1
//> the 3
```

A `BTreeMap` keeps its keys in order. If the order doesn't matter, use a normal [map](ref-maps.md#get_or_insert), which also needs less code.

## Sort your own types

```kraken
struct Player { name: str, points: int }

fn main() {
    let mut players = [Player(name: "Ada", points: 7), Player(name: "Kai", points: 12)]
    players.sort_by(|a, b| a.points > b.points)
    for player in &players { print(player.name, player.points) }
}
//> Kai 12
//> Ada 7
```

More: [`sort_by`](ref-lists.md#sort_by), and [`filter`](ref-lists.md#filter), [`map`](ref-lists.md#map) and others that take a [closure](ref-closures.md)

## Find patterns in text

```kraken
import Regex from "std/regex"

fn main() {
    let email = Regex.new("[\\w.]+@[\\w.]+\\w") else err { print(err); return }
    for found in email.matches("Write to ada@example.com or kai@example.org.") {
        print(found.text())
    }
}
//> ada@example.com
//> kai@example.org
```

More: [`std/regex`](std-regex.md)

## Read and write JSON

```kraken
import "std/json"

struct Player { name: str, scores: [int] }

struct Best { user: str, best: int }

fn main() {
    let raw = "{\"name\": \"Ada\", \"scores\": [95, 100]}"
    let player: Player = json.parse(raw) else err {
        print("invalid json:", err)
        return
    }

    let mut best = 0
    for score in player.scores { best = best.max(score) }
    print(json.stringify(&Best(user: player.name, best: best)))
}
//> {"user":"Ada","best":100}
```

More: [`std/json`](std-json.md)

## Read a TOML file

```kraken
import { Table, Toml, parse } from "std/toml"

fn main() {
    let raw = "[server]\nhost = \"127.0.0.1\"\nport = 8080\n"
    let cfg = parse(raw) else err {
        print("invalid toml:", err)
        return
    }

    let srv = cfg.get("server") else { return }
    let host = (srv.get("host") else { return }).as_str() else ""
    let port = (srv.get("port") else { return }).as_int() else 0
    print(f"{host}:{port}")

    let mut out = Table.new()
    out.set("name", Toml.Str("demo"))
    let mut section = Table.new()
    section.set("port", Toml.Int(port))
    out.set("server", Toml.Table(section))
    print(out.to_text().trim())
}
//> 127.0.0.1:8080
//> name = "demo"
//>
//> [server]
//> port = 8080
```

More: [`std/toml`](std-toml.md)

## Read and write CSV

```kraken
import Table from "std/csv"

fn main() {
    let mut table = Table.parse("name,role\nAda,\"systems, compiler\"\n") else err {
        print("invalid csv:", err)
        return
    }

    table.add(["Grace", "stdlib"]) else err {
        print(err)
        return
    }

    let role0 = table.get(0, "role") else ""
    let name1 = table.get(1, "name") else ""
    print(f"{name1} | {role0}")
    print(table.to_text().trim())
}
//> Grace | systems, compiler
//> name,role
//> Ada,"systems, compiler"
//> Grace,stdlib
```

More: [`std/csv`](std-csv.md)

## Arguments, environment and paths

[`join_inside`](std-path.md#join_inside) refuses a path that leads out of the folder. Use it for every path that comes from somebody else.

```kraken
import "std/os"
import "std/path"

fn main() {
    let args = os.args()
    let mode = os.env("KRAKEN_COOKBOOK_MODE") else "dev"
    let has_prog = !args.is_empty()

    let clean = path.clean("public//css/../css/site.css")
    let safe = path.join_inside("public", "css/site.css") else "blocked"
    let blocked = path.join_inside("public", "../../etc/passwd") else "blocked"

    print(has_prog, mode, "|", clean, "|", safe, "|", blocked)
}
//> true dev | public/css/site.css | public/css/site.css | blocked
```

More: [`std/os`](std-os.md), [`std/path`](std-path.md)

## Print a lot, fast

```kraken
import "std/os"

struct User { name: str, age: int }

fn table(out: &mut os.Writer, users: &[User]) {
    for user in users { out.write_str(f"{user.name}\t{user.age}\n") }
}

fn main() fails str {
    let mut out = os.output()
    out.write_str("name\tage\n")
    table(&mut out, &[User(name: "Ada", age: 36), User(name: "Alan", age: 41)])
    try out.flush()
}
//> name	age
//> Ada	36
//> Alan	41
```

`flush` at the end says if something couldn't be written, such as on a full disk.

More: [Print a lot](std-os.md#print-a-lot)

## Run another program

```kraken
import "std/exec"

fn main() fails str {
    let result = try exec.run("echo", &["hello"], 5000)
    print(result.code, result.stdout.trim())
}
//> 0 hello
```

More: [`std/exec`](std-exec.md)

## Measure the time

```kraken
import "std/clock"

fn main() {
    let start = clock.monotonic_ns()
    let mut sum = 0
    for i in 0..1000 { sum += i }
    let time = (clock.monotonic_ns() - start) / 1000
    print(sum, time < 1000000)      // `time` is in millionths of a second
}
//> 499500 true
```

More: [`std/clock`](std-clock.md)

## Share work between tasks

Three tasks take numbers from one channel, and send their squares into another. When the sender is closed, they end.

```kraken
import "std/sync"
import { Receiver, Sender } from "std/sync"

fn worker(jobs: Receiver[int], out: Sender[int]) {
    while true {
        let n = jobs.recv() else { break }
        let _ = out.send(n * n)
    }
}

fn main() {
    let jobs = sync.channel[int](8)
    let out = sync.channel[int](8)

    for _ in 0..3 {
        sync.spawn2(worker, jobs.receiver.clone_handle(), out.sender.clone_handle())
    }

    for n in 1..6 {
        let _ = jobs.sender.send(n)
    }
    jobs.sender.close()

    let mut total = 0
    for _ in 1..6 {
        let sq = out.receiver.recv() else { break }
        total += sq
    }

    let done = sync.wait_all(5000)
    print(done, total)
}
//> true 55
```

More: [Concurrency](concurrency.md)

## Store and search in a database

```kraken
import "std/sqlite"

fn main() {
    let db = sqlite.Db.open(":memory:") else err {
        print(err)
        return
    }
    db.exec("CREATE TABLE notes (id INTEGER PRIMARY KEY, title TEXT); CREATE VIRTUAL TABLE search USING fts5(title);") else _ {
        return
    }

    db.begin_write() else _ { return }
    let mut ins = db.prepare("INSERT INTO notes (title) VALUES (?1)") else _ { return }
    for title in ["Kraken Guide", "Memory Safety"] {
        ins.reset()
        ins.bind_text(1, title) else _ { return }
        let _ = ins.step() else _ { return }
    }
    db.exec("INSERT INTO search (title) SELECT title FROM notes;") else _ { return }
    db.commit() else _ { return }

    let q = sqlite.fts5_quote("memory safety")
    let mut find = db.prepare("SELECT title FROM search WHERE search MATCH ?1") else _ { return }
    find.bind_text(1, &q) else _ { return }
    if find.step() else false {
        print("match:", find.column_text(0) else "")
    }
}
//> match: Memory Safety
```

More: [`std/sqlite`](std-sqlite.md)

## Hash and sign

Compare a signature only with `constant_time_eq`, and not with `==`. For passwords, use [`argon2id`](std-crypto.md#passwords).

```kraken
import encode_hex from "std/encoding"
import { constant_time_eq, hmac_sha256, sha256_hex } from "std/hash"
import to_bytes from "std/http"

fn to_list(buf: &[u8; 32]) -> [u8] {
    let mut out: [u8] = []
    for i in 0..32 { out.push(buf[i]) }
    return out
}

fn main() {
    let payload = to_bytes("kraken")
    let digest = sha256_hex(&payload)
    print(digest[0..16])

    let key = to_bytes("secret-key")
    let mac = to_list(&hmac_sha256(&key, &payload))
    let expected = to_list(&hmac_sha256(&key, &payload))
    print(constant_time_eq(&mac, &expected), encode_hex(&mac)[0..16])
}
//> 686d22d695e2c211
//> true ae28bde0567b4bea
```

More: [`std/hash`](std-hash.md)

## Markdown into a page

`text` makes text safe for HTML. `html` is only for HTML that your program made, such as the result of `render`.

```kraken
import render from "std/markdown"
import { Values, fill } from "std/template"

fn main() {
    let md = "Fast **native** code. <script>bad()</script>"
    let page = render(md)

    let mut vals = Values.new()
    vals.text("title", "Notes & Tips")
    vals.html("body", page.html.trim())

    let html = fill("<article><h1>{{title}}</h1>{{body}}</article>", &vals) else err {
        print(err)
        return
    }
    print(html)
}
//> <article><h1>Notes &amp; Tips</h1><p>Fast <strong>native</strong> code. &lt;script&gt;bad()&lt;/script&gt;</p></article>
```

More: [`std/markdown`](std-markdown.md), [`std/template`](std-template.md)

## A web server

See [Web Apps](building-web-apps.md).
