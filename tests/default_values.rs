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
    must_be_refused(include_str!("programs/defaults_refused.txt"), 38);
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
