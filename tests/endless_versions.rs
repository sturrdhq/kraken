//! Generic code that needs new versions of itself without an end, and types that many ways lead through.
//! Each program has to be done within a limit of time and memory. Without the limits in the checker,
//! some of these would take all the memory of the computer, so every run is stopped at its limit.

use std::fs;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const MAX_MEGABYTES: usize = 600;
/// Far more than any of these needs, for a computer that has a lot of other work.
const MAX_TIME: Duration = Duration::from_secs(120);

/// How much memory a program has now, in megabytes. It is 0 once the program has ended.
fn memory_of(id: u32) -> usize {
    if cfg!(target_os = "linux") {
        let status = fs::read_to_string(format!("/proc/{id}/status")).unwrap_or_default();
        let line = status.lines().find_map(|line| line.strip_prefix("VmRSS:"));
        let kilobytes = line.and_then(|line| line.trim().strip_suffix(" kB"));
        return kilobytes.map_or(0, |n| n.parse::<usize>().expect("a number") / 1024);
    }
    let ps = Command::new("ps")
        .args(["-o", "rss=", "-p", &id.to_string()])
        .output();
    let text = String::from_utf8(ps.expect("ps runs").stdout).expect("ps prints text");
    text.trim().parse::<usize>().unwrap_or(0) / 1024
}

/// Runs `kraken check` on a program, and returns its errors. Panics if that takes too much.
fn check(name: &str, src: &str) -> Vec<String> {
    let dir = std::env::temp_dir().join(format!("kraken_endless_{}_{name}", std::process::id()));
    fs::create_dir_all(&dir).expect("create a folder");
    let (file, out) = (dir.join("main.kr"), dir.join("out.txt"));
    fs::write(&file, src).expect("write the program");
    let errors = fs::File::create(&out).expect("create a file for the errors");
    let mut run = Command::new(env!("CARGO_BIN_EXE_kraken"))
        .arg("check")
        .arg(&file)
        .stdout(Stdio::null())
        .stderr(errors)
        .spawn()
        .expect("kraken starts");
    let start = Instant::now();
    let mut most = 0;
    let status = loop {
        if let Some(status) = run.try_wait().expect("kraken runs") {
            break Some(status);
        }
        most = most.max(memory_of(run.id()));
        if most > MAX_MEGABYTES || start.elapsed() > MAX_TIME {
            run.kill().expect("kraken stops");
            run.wait().expect("kraken stops");
            break None;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let text = fs::read_to_string(&out).expect("read the errors");
    fs::remove_dir_all(&dir).expect("remove the folder");
    let status = status
        .unwrap_or_else(|| panic!("{name}: stopped after {:?} with {most} MB", start.elapsed()));
    let errors: Vec<String> = text
        .lines()
        .filter_map(|l| l.strip_prefix("error: "))
        .map(String::from)
        .collect();
    assert_eq!(
        status.success(),
        errors.is_empty(),
        "{name}: {status}\n{text}"
    );
    errors
}

fn endless(name: &str) -> String {
    format!("`{name}` requires infinitely many generic versions")
}

#[test]
fn one_declaration_that_needs_itself() {
    let main = |calls: &str| format!("fn main() {{\n{calls}\n}}\n");
    let deep = "fn deep[T](x: T) -> int { return deep([x]) }\n";
    for calls in [
        "print(deep(1))",
        "print(deep(\"a\"))",
        "print(deep(1)); print(deep(\"a\"))",
    ] {
        assert_eq!(
            check("function", &format!("{deep}{}", main(calls))),
            [endless("deep")],
            "{calls}"
        );
    }
    let method = "struct S[T] {
    x: T
    fn deep(&self) -> int { return S(x: [&self.x]).deep() }
}\n";
    let calls = "print(S(x: 1).deep()); print(S(x: \"a\").deep())";
    assert_eq!(
        check("method", &format!("{method}{}", main(calls))),
        [endless("S")]
    );
    let own = "struct S {
    n: int
    fn deep[T](&self, x: T) -> int { return self.deep([x]) }
}\n";
    let calls = "print(S(n: 1).deep(1)); print(S(n: 1).deep(\"a\"))";
    assert_eq!(
        check("own_parameter", &format!("{own}{}", main(calls))),
        [endless("S.deep")]
    );
    let types = "struct N[T] { x: T, next: N[[T]]? }
enum E[T] { Empty, More(T, E[[T]]?) }\n";
    let calls = "let a: N[&str]? = none\nlet b: E[&str]? = none\nprint(a == none, b == none)";
    let mut errors = check("types", &format!("{types}{}", main(calls)));
    errors.sort();
    assert_eq!(errors, [endless("E"), endless("N")]);
    let each_other = "fn a[T](x: T) -> int { return b([x]) }
fn b[T](x: T) -> int { return a([x]) }\n";
    let errors = check(
        "each_other",
        &format!("{each_other}{}", main("print(a(1)); print(b(\"a\"))")),
    );
    assert!(
        !errors.is_empty()
            && errors
                .iter()
                .all(|e| *e == endless("a") || *e == endless("b")),
        "{errors:?}"
    );
}

/// Every version needs two others, so there is no end long before one of them nests too deep.
#[test]
fn two_new_versions_each_time() {
    let function = "struct S[T] { x: T }
fn deep[T](x: &T) -> int { return deep(&[x]) + deep(&S(x: x)) }
fn main() { let one = 1\nprint(deep(&one)) }";
    assert_eq!(check("two_functions", function), [endless("deep")]);
    let method = "struct S[T] {
    x: T
    fn deep(&self) -> int { return S(x: [&self.x]).deep() + S(x: [1: &self.x]).deep() }
}
fn main() { print(S(x: 1).deep()) }";
    assert_eq!(check("two_methods", method), [endless("S")]);
    let types = "struct A[T] { x: T, p: B[A[T]]?, q: A[B[T]]? }
struct B[T] { x: T, p: A[B[T]]?, q: B[A[T]]? }
fn main() { let a: A[int]? = none\nprint(a == none) }";
    let mut errors = check("two_types", types);
    errors.sort();
    assert_eq!(errors, [endless("A"), endless("B")]);
}

/// With this many declarations, none of them gets to its own limit before the memory is full.
#[test]
fn many_declarations_that_need_each_other() {
    let count = 40;
    let all = |one: &dyn Fn(usize, usize, usize) -> String, main: &str| {
        let each = (0..count).map(|i| one(i, (i + 1) % count, (i * 7 + 3) % count));
        format!("{}fn main() {{\n{main}\n}}\n", each.collect::<String>())
    };
    let too_many = "the program requires too many generic versions";
    let function =
        |i, a, b| format!("fn f{i}[T](x: &T) -> int {{ return f{a}(&[x]) + f{b}(&[1: x]) }}\n");
    assert_eq!(
        check(
            "many_functions",
            &all(&function, "let one = 1\nprint(f0(&one))")
        ),
        [too_many]
    );
    let method = |i, a, b| {
        format!(
            "struct S{i}[T] {{
    x: T
    fn deep(&self) -> int {{ return S{a}(x: [&self.x]).deep() + S{b}(x: [1: &self.x]).deep() }}
}}\n"
        )
    };
    assert_eq!(
        check("many_methods", &all(&method, "print(S0(x: 1).deep())")),
        [too_many]
    );
    // A chain has only one version for each declaration and level, but it's very long.
    let chain = |i, a, _| {
        let next = if i == 0 { "[T]" } else { "T" };
        format!("struct A{i}[T] {{ x: T, next: A{a}[{next}]? }}\n")
    };
    let errors = check(
        "chain",
        &all(&chain, "let a: A0[int]? = none\nprint(a == none)"),
    );
    assert_eq!(errors, [endless("A1")]);
}

/// Here one version is large: every line of it has a value with a long type.
#[test]
fn long_types_in_a_long_function() {
    let lines: String = (0..300).map(|i| format!("    let a{i} = x\n")).collect();
    let src = format!(
        "struct P[A, B] {{ a: A, b: B }}
fn deep[T](x: &T) -> int {{
{lines}    return deep(&P(a: x, b: x)) + deep(&P(a: 1, b: x))
}}
fn main() {{ let one = 1\nprint(deep(&one)) }}"
    );
    // The names of the types get too long as well.
    let errors = check("long_types", &src);
    assert_eq!(
        errors,
        [
            "the program requires too many generic versions".to_string(),
            endless("P")
        ]
    );
}

/// These programs are correct. Each type has two fields of the one before, so there are a million ways
/// to its pointers, or a list in a list, 24 times.
#[test]
fn many_ways_through_a_type() {
    let chain = |field: &dyn Fn(usize) -> String| -> String {
        (1..21)
            .map(|i| format!("struct S{i} {{ a: {0}, b: {0} }}\n", field(i - 1)))
            .collect()
    };
    let (lists, optionals) = (
        chain(&|i| format!("[S{i}]")),
        chain(&|i| format!("[S{i}?]")),
    );
    for (name, types) in [("lists", lists), ("optionals", optionals)] {
        for (how, call) in [("&mut S20", "go(x)"), ("&S20", "go(x)"), ("S20", "go(x)")] {
            let src = format!(
                "struct S0 {{ p: &str }}
{types}fn go(x: {how}) {{}}
fn pass(x: {how}) {{ {call} }}
fn main() {{}}"
            );
            assert_eq!(check(name, &src), [""; 0], "{name}, {how}");
        }
    }
    let deep = format!("{}&str{}", "[".repeat(24), "]".repeat(24));
    let src = format!("fn go(x: {deep}) {{}}\nfn pass(x: {deep}) {{ go(x) }}\nfn main() {{}}");
    assert_eq!(check("deep_list", &src), [""; 0]);
}
