//! `fn connect(host: &str, port: int = 8080)`: a call that leaves something out gets the default value.

mod common;

use common::{Source, must_be_refused, must_be_the_same, must_run, text};

const RUN: &str = include_str!("programs/defaults_run.txt");

#[test]
fn what_is_left_out_gets_its_default_value() {
    must_run(RUN, 13);
}

#[test]
fn the_program_is_the_same_as_with_the_values_written_out() {
    must_be_the_same(RUN, 7);
}

#[test]
fn mistakes_with_default_values_say_what_to_write() {
    must_be_refused(include_str!("programs/defaults_refused.txt"), 41);
}

/// The line below the help has to be a program that works.
#[test]
fn the_help_shows_the_right_line() {
    let connect = "fn connect(host: &str, port: int = 8080, tls: bool = false) { print(host, port, tls) }\n\n";
    let retry = "struct Retry { times: int = 3 }\n\n";
    let host = "const HOST: &str = \"a.org\"\n\n";
    for (before, wrong, right, after, printed) in [
        (connect, "fn main() { connect(\"a\", true) }", "fn main() { connect(\"a\", tls: true) }", "", "a 8080 true\n"),
        ("fn add(k: float, n: int = 1, s: str = \"s\") { print(k, n, s) }\n\n", "fn main() { add(1.5, \"x\") }", "fn main() { add(1.5, s: \"x\") }", "", "1.5 1 x\n"),
        ("", "fn show(name: str = 4) { print(name) }", "fn show(name: str = \"4\") { print(name) }", "fn main() { show() }", "4\n"),
        (host, "fn show(name: str = HOST) { print(name) }", "fn show(name: str = HOST.copy()) { print(name) }", "fn main() { show() }", "a.org\n"),
        ("struct Options { port: int = 8080, host: str, tls: bool = false }\n\n", "fn main() { print(Options(\"a\")) }", "fn main() { print(Options(host: \"a\")) }", "", "Options(port: 8080, host: \"a\", tls: false)\n"),
        ("struct Options { port: int, host: str = \"a\", tls: bool = false }\n\n", "fn main() { print(Options(80, true)) }", "fn main() { print(Options(port: 80, tls: true)) }", "", "Options(port: 80, host: \"a\", tls: true)\n"),
        (retry, "struct Job { retry: &Retry = &Retry() }", "struct Job { retry: Retry = Retry() }", "fn main() { print(Job().retry.times) }", "3\n"),
    ] {
        let program = |line: &str| Source::new("the_help_shows_the_right_line", &format!("{before}{line}\n\n{after}\n"));
        let found = text(&program(wrong).kraken(&["check"]).stderr);
        assert!(found.lines().any(|line| line.trim() == right), "{right}\n{found}");
        let out = program(right).kraken(&["run"]);
        assert_eq!(text(&out.stdout), printed, "{}", text(&out.stderr));
    }
}

/// The help has the names that the program uses: with the module in front, or the one after `as`.
#[test]
fn the_help_knows_the_names_of_other_modules() {
    let net = "pub enum Kind { Plain, Safe }\n\npub struct Box[T] { pub item: T }\n\npub struct Opts { pub port: int = 1, pub host: str }\n\npub struct Door {\n    pub id: int\n\n    pub fn open(id: int, wide: bool = true) -> Door { return Door(id: id) }\n\n    pub fn width(&self, scale: int = 1) -> int { return self.id * scale }\n\n    pub fn first[T](item: T, wide: bool = true) -> T { return item }\n}\n\npub fn one[T](item: T, it: int = 1) -> T { return item }\n\npub fn connect(host: &str, port: int = 8080) -> int { return port + host.len() as int }\n";
    let imports = "import \"net\"\nimport \"net\" as web\nimport { connect, connect as dial, connect as contact, Opts, Opts as Settings, Opts as Conf, Door, Door as Gate, one } from \"net\"\n\n";
    let check = |code: &str, command: &str| {
        let source = Source::new("the_help_knows_the_names", &format!("{imports}{code}\n"));
        std::fs::write(source.0.join("net.kr"), net).expect("the module");
        let out = source.kraken(&[command]);
        (text(&out.stdout), text(&out.stderr))
    };
    for (wrong, right) in [
        ("fn main() { print([\"a\"].map(net.connect)) }", "fn main() { print([\"a\"].map(|host| net.connect(host))) }"),
        ("fn main() { print([\"a\"].map(dial)) }", "fn main() { print([\"a\"].map(|host| dial(host))) }"),
    ] {
        let found = check(wrong, "check").1;
        assert!(found.lines().any(|line| line.trim() == right), "{right}\n{found}");
        assert_eq!(check(right, "run"), ("[8081]\n".to_string(), String::new()));
    }
    // The line is around the name as it is written, with the type in front of it and the brackets behind.
    let takes = "fn door(run: fn(int) -> Door) { print(run(3).id) }\n\nfn wide(run: fn(&Door) -> int) { print(run(&Door(id: 3))) }\n\nfn number(run: fn(int) -> int) { print(run(3)) }\n\n";
    for (wrong, right) in [
        ("door(Door.open)", "door(|id| Door.open(id))"),
        ("door(Gate.open)", "door(|id| Gate.open(id))"),
        ("door(net.Door.open)", "door(|id| net.Door.open(id))"),
        ("door(web.Door.open)", "door(|id| web.Door.open(id))"),
        ("wide(Door.width)", "wide(|it| it.width())"),
        ("wide(web.Door.width)", "wide(|it| it.width())"),
        ("number(one)", "number(|item| one(item))"),
        ("number(one[int])", "number(|item| one[int](item))"),
        ("number(net.one[int])", "number(|item| net.one[int](item))"),
        ("number(Gate.first)", "number(|item| Gate.first(item))"),
        ("number(web.Door.first[int])", "number(|item| web.Door.first[int](item))"),
    ] {
        let [wrong, right] = [wrong, right].map(|line| format!("fn main() {{ {line} }}"));
        let found = check(&format!("{takes}{wrong}"), "check").1;
        assert!(found.lines().any(|line| line.trim() == right), "{right}\n{found}");
        assert_eq!(check(&format!("{takes}{right}"), "run"), ("3\n".to_string(), String::new()), "{right}");
    }
    for (wrong, help) in [
        ("fn work() { print(net.Opts(port: 2)) }", "write it too: `net.Opts(port: 2, host: ...)`"),
        ("fn work() { print(Opts(port: 2)) }", "write it too: `Opts(port: 2, host: ...)`"),
        ("fn work() { print(Opts()) }", "write it too: `Opts(host: ...)`"),
        ("fn work() { print(connect(port: 2, host: \"a\")) }", "the same order as the parameters: `connect(host: \"a\", port: 2)`"),
        ("fn pick() -> net.Kind { return net.Kind.Plain }\n\nfn work(k: net.Kind = pick()) {}", "`k: net.Kind? = none`, and call it in the function: `let k = k else pick()`"),
        ("fn made() -> net.Box[int] { return net.Box(item: 1) }\n\nfn work(k: &net.Box[int] = &made()) {}", "`k: &net.Box[int]? = none`, and call it in the function: `let k = k else &made()`"),
    ] {
        let found = check(&format!("{wrong}\n\nfn main() {{ work() }}"), "check").1;
        assert!(found.contains(help), "{help}\n{found}");
    }
    // Another name from an `as` can be as long as the real one.
    for (wrong, message) in [
        ("print(Settings(port: 2))", "needs `host`"),
        ("print(Conf(port: 2))", "needs `host`"),
        ("print(web.Opts(port: 2))", "needs `host`"),
        ("print(contact(port: 2, host: \"a\"))", "the arguments have the same order as the parameters\n"),
        ("print(web.connect(port: 2, host: \"a\"))", "the arguments have the same order as the parameters\n"),
    ] {
        let found = check(&format!("fn main() {{ {wrong} }}"), "check").1;
        assert!(found.contains(message) && !found.contains("write it too"), "{found}");
    }
    let found = check("fn work(o: Conf = made()) {}\n\nfn made() -> Conf { return Conf(host: \"a\") }\n\nfn main() { work() }", "check").1;
    assert!(found.contains("help:") && !found.contains("Opts"), "{found}");
}

/// Without anything generic, only the functions and tests that changed are kept beside the program.
#[test]
fn a_test_can_leave_out_what_has_a_default_value() {
    let connect = "struct Options { host: str, port: int = 8080 }\n\nfn connect(host: &str, port: int = 8080) -> int { return port + host.len() as int }\n\nfn twice() -> int { return connect(\"a\") * 2 }\n\n";
    let tests = "test \"nothing is left out\" { assert(connect(\"a\", 1) == 2) }\n\ntest \"a parameter\" { assert(connect(\"a\") == 8081) }\n\ntest \"a function\" { assert(twice() == 16162) }\n\ntest \"a field\" { assert(Options(host: \"a\").port == 8080) }\n";
    let out = Source::new("a_test_can_leave_out", &format!("{connect}{tests}")).kraken(&["test"]);
    assert!(out.status.success() && text(&out.stdout).contains("4 passed"), "{}{}", text(&out.stdout), text(&out.stderr));
}
