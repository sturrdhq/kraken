//! `share()` is the name of what was `clone_handle()` before. Both are the same function, and types of a program keep their
//! own functions with these names.

mod common;

use common::{Source, must_be_refused, text};
use std::fs;

/// The types of the library that give another handle, with `NAME` for the function.
const PLAIN: &str = r#"
import { Connection, Response } from "std/http"
import "std/net"
import "std/os"
import "std/sync"

fn talk(conn: Connection) {
    let other = conn.NAME()
    other.shutdown()
}

fn plain(stream: &net.TcpStream) {
    let other = stream.NAME()
    other.shutdown()
}

fn two[T](lock: &sync.Mutex[T]) -> sync.Mutex[T] {
    return lock.NAME()
}

fn again[T](of: &T) -> T {
    return of.NAME()
}

struct App {
    names: sync.Shared[[str]]
    jobs: sync.Channel[int]
}

fn main() {
    let app = App(names: sync.shared([str("ann"), str("bob")]), jobs: sync.channel(4))
    let names = app.names.NAME()
    let sender = app.jobs.sender.NAME()
    let receiver = app.jobs.receiver.NAME()
    let give: fn(&sync.Shared[[str]]) -> sync.Shared[[str]] = sync.Shared[[str]].NAME
    let same = give(&names)
    let count = sync.mutex(1)
    let lock = two(&count)
    let more = again(&lock)
    more.update(|n| { *n += 1 })
    let task = sync.spawn(|| sender.send(names.get().len() as int))
    print(task.wait(), receiver.recv(), count.with_lock(|n| *n), same.get())
    if os.args().len() > 5 {
        let run: fn(Connection) = talk
        print(Response.take_over("chat", run).status)
        let stream = net.TcpStream.connect("127.0.0.1", 1, 1) else _ { return }
        plain(&stream)
    }
}
"#;

/// The ones for TLS. They are only turned into C code here, because `tls_bindings.rs` runs them.
const TLS: &str = r#"
import "std/tls"

fn main() fails str {
    let trust = try tls.Trust.system()
    let more = trust.NAME()
    let server = try tls.TlsServer.new(&[], "http/1.1")
    let next = server.NAME()
    let stream = try tls.TlsStream.connect_with("127.0.0.1", 1, "http/1.1", &trust, 100)
    let mut other = stream.NAME()
    try other.write_str("hello", 100)
    print(more.is_same(&trust))
    next.close()
}
"#;

fn with_name(code: &str, name: &str) -> Source {
    Source::new("share", &code.replace("NAME", name))
}

fn linted(source: &Source, args: &[&str]) -> String {
    let out = source.kraken(&[&["lint"], args].concat());
    text(&out.stdout) + &text(&out.stderr)
}

#[test]
fn both_names_are_the_same_function() {
    let c = |code: &str, name: &str| {
        let made = with_name(code, name).kraken(&["emit-c"]);
        assert!(made.status.success(), "{}", text(&made.stderr));
        text(&made.stdout)
    };
    for (code, types) in [
        (PLAIN, &["Sender", "Receiver", "Mutex", "Shared", "TcpStream", "Connection"][..]),
        (TLS, &["Trust", "TlsServer", "TlsStream"]),
    ] {
        let (old, new) = (c(code, "clone_handle"), c(code, "share"));
        for ty in types {
            assert!(new.contains(ty) && !old.contains("clone_handle"), "{ty}");
        }
        let differs = old.lines().zip(new.lines()).find(|(old, new)| old != new);
        assert_eq!(differs, None);
        assert_eq!(old.len(), new.len());
    }
    let out = with_name(PLAIN, "clone_handle").kraken(&["run"]);
    assert_eq!(text(&out.stdout), "true 2 2 [\"ann\", \"bob\"]\n", "{}", text(&out.stderr));
}

/// Types of a program can have a function with either name, and so can a trait.
#[test]
fn own_functions_stay_as_they_are() {
    let src = r#"
import { Shared, shared } from "std/sync"

struct Old {
    id: int
    fn clone_handle(&self) -> Old { return Old(id: self.id + 1) }
}

struct New {
    id: int
    fn share(&self) -> str { return f"new {self.id}" }
}

struct Both {
    id: int
    fn clone_handle(&self) -> str { return "both old" }
    fn share(&self) -> str { return "both new" }
}

trait Handle { fn clone_handle(&self) -> int }
impl Handle for Shared[T] { fn clone_handle(&self) -> int { return -1 } }
impl Handle for New { fn clone_handle(&self) -> int { return self.id * 10 } }

fn again[T](of: &T) -> T { return of.clone_handle() }

fn by_trait[T: Handle](of: &T) -> int { return of.clone_handle() }

fn main() {
    let number = shared(7)
    let new = New(id: 3)
    print(Old(id: 1).clone_handle().id, new.share(), Both(id: 1).clone_handle(), Both(id: 1).share())
    print(again(&Old(id: 5)).id, *again(&number).get(), *number.clone_handle().get())
    print(by_trait(&number), by_trait(&new), new.clone_handle())
    // What the help for an ordinary struct says.
    let user = Old(id: 9)
    let user = shared(user)
    print(user.share().get().id)
}
"#;
    let own = Source::new("own", src);
    let out = own.kraken(&["run"]);
    assert_eq!(text(&out.stdout), "2 new 3 both old both new\n6 7 7\n-1 30 30\n9\n", "{}", text(&out.stderr));
    // Only the two calls for a `Shared` are about the library, and one of them is generic.
    let said = linted(&own, &[]);
    assert_eq!(said.matches("old-name").count(), 1, "{said}");
}

#[test]
fn mistakes_name_the_new_one() {
    must_be_refused(include_str!("programs/share_refused.txt"), 10);
}

/// What the help for `x.share()` and `x.clone()` says has to compile, where `x` isn't a type of the library with handles.
#[test]
fn the_help_can_be_followed() {
    const TYPES: &str = r#"
import { Mutex, shared, spawn } from "std/sync"

struct User { name: str, tags: [str] }

struct Locked { name: str, lock: Mutex[int] }

struct Door {
    name: str
    auto fn close(self) {}
}

fn make() -> User { return User(name: str("ann"), tags: []) }

fn main() {}

"#;
    // The value, a function with `LINE` in it, what goes into `shared(...)`, and the copy.
    let none = ("", "");
    // For a built-in type, `clone` is explained in the docs if nothing better is known.
    const IN_DOCS: &str = "`kraken docs clone` shows what to use in Kraken";
    let cases = [
        ("user", "fn run(user: User) { LINE }", ("user", "user.copy()")),
        ("user", "fn run(user: &User) { LINE }", ("user.copy()", "user.copy()")),
        ("user", "fn run(user: &mut User) { LINE }", ("(*user).copy()", "(*user).copy()")),
        ("user.name", "fn run(user: User) { LINE }", ("user.name", "user.name.copy()")),
        ("user.name", "fn run(user: &User) { LINE }", ("user.name.copy()", "user.name.copy()")),
        ("user.tags", "fn run(user: &mut User) { LINE }", ("user.tags.copy()", "user.tags.copy()")),
        // It can't be copied.
        ("user", "fn run(user: Locked) { LINE }", ("user", "")),
        ("user", "fn run(user: &Locked) { LINE }", none),
        ("user", "fn run(user: &mut Locked) { LINE }", none),
        ("user.name", "fn run(user: &Locked) { LINE }", ("user.name.copy()", "user.name.copy()")),
        // `close` needs all of it.
        ("door.name", "fn run(door: Door) { LINE }", ("door.name.copy()", "door.name.copy()")),
        ("self", "struct Own { name: str, fn run(self) { LINE } }", ("self", "self.copy()")),
        ("self", "struct Own { name: str, fn run(&self) { LINE } }", ("self.copy()", "self.copy()")),
        ("self.name", "struct Own { name: str, fn run(&mut self) { LINE } }", ("self.name.copy()", "self.name.copy()")),
        // A closure that can run more than once can't give away what is from outside.
        ("user", "fn run(user: User) { let f = || { LINE }; f(); f() }", ("user.copy()", "user.copy()")),
        ("user", "fn run(user: User) { spawn(|| { LINE }).wait() }", ("user", "user.copy()")),
        ("user", "fn run(all: [User]) { for user in all { LINE } }", ("user.copy()", "user.copy()")),
        ("user", "fn run() { while true { let user = make(); LINE } }", ("user", "user.copy()")),
        // Without a name there is nothing to call it.
        ("make()", "fn run() { LINE }", ("...", "")),
        ("make().name", "fn run(all: [User]) { LINE }", ("", IN_DOCS)),
        ("[str(\"a\")]", "fn run() { LINE }", ("...", IN_DOCS)),
        ("all[0]", "fn run(all: [User]) { LINE }", none),
        ("n", "fn run(n: int) { LINE }", ("", IN_DOCS)),
        ("text", "fn run(text: &str) { LINE }", ("", IN_DOCS)),
    ];
    let check = |around: &str, line: &str| {
        let out = Source::new("help", &format!("{TYPES}{}\n", around.replace("LINE", line))).kraken(&["check"]);
        (out.status.success(), text(&out.stderr))
    };
    let help = |said: &str| said.lines().find_map(|line| line.trim().strip_prefix("= help: ")).unwrap_or_default().to_string();
    let import = "with `import { shared } from \"std/sync\"`";
    let mut wrong = Vec::new();
    for (value, around, (own, copy)) in cases {
        let (copy, in_docs) = if copy == IN_DOCS { ("", IN_DOCS) } else { (copy, "") };
        let name = value.rsplit('.').next().filter(|name| *name != "self").unwrap_or("value");
        let or_copy = if copy.is_empty() { String::new() } else { format!(", or give a copy: `{copy}`") };
        let (share, lines) = match own {
            "" => (String::new(), vec![]),
            "..." => (format!("put the value into `shared(...)` first, {import}"), vec![format!("let _ = shared({value}).share()")]),
            _ => {
                let first = format!("let {name} = shared({own})");
                (format!("write `{first}` first, {import}{or_copy}"), vec![format!("{first}; let _ = {name}.share()")])
            }
        };
        let clone = if copy.is_empty() { in_docs.to_string() } else { format!("write `{copy}`") };
        for (function, want) in [("share", share), ("clone", clone)] {
            let (is_fine, said) = check(around, &format!("let _ = {value}.{function}()"));
            if is_fine || help(&said) != want || said.matches("error").count() != 1 {
                wrong.push(format!("{value}.{function}() in {around}\nwant: {want}\n{said}"));
            }
        }
        let copied = (!copy.is_empty()).then(|| format!("let _ = {copy}"));
        for line in lines.into_iter().chain(copied) {
            let (is_fine, said) = check(around, &line);
            if !is_fine {
                wrong.push(format!("{line} in {around}\n{said}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong\n{}", wrong.len(), wrong.join("\n"));
}

#[test]
fn lint_changes_the_old_name() {
    // Not the one in `again`, where the type can be any.
    let (open, kept) = ("return of.share()", "return of.clone_handle()");
    for (code, count) in [(PLAIN, 7), (TLS, 3)] {
        let old = with_name(code, "clone_handle");
        let said = linted(&old, &[]);
        assert_eq!(said.matches("`clone_handle` is called `share` now").count(), count, "{said}");
        assert!(said.contains("write `share`, which is the same function"), "{said}");
        linted(&old, &["--fix"]);
        let fixed = fs::read_to_string(old.0.join("main.kr")).unwrap();
        assert_eq!(fixed, code.replace("NAME", "share").replace(open, kept));
        let said = linted(&old, &[]);
        assert!(!said.contains("old-name"), "{said}");
    }
    // It can be switched off like every other tip.
    let kept = "import \"std/sync\"\nfn main() {\n    let a = sync.shared(1)\n    print(*a.clone_handle().get()) // lint: allow(old-name)\n}\n";
    let said = linted(&Source::new("kept", kept), &[]);
    assert!(said.contains("no problems"), "{said}");
}
