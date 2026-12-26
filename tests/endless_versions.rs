//! Generic code that needs new versions of itself without an end, and types that many ways lead through.
//! Each program has to be done within a limit of time and memory. Without the limits in the checker,
//! some of these would take all the memory of the computer, so every run is stopped at its limit.

use std::fs;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const MAX_MEGABYTES: usize = 600;
/// Far more than any of these needs, for a computer that has a lot of other work.
const MAX_TIME: Duration = Duration::from_secs(120);

const INSIDE: &str = "the program has too many generic types inside each other";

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
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    let number = COUNT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("kraken_endless_{}_{number}", std::process::id()));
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

/// Checks that a program is refused for the versions that it needs, and for nothing else.
fn is_endless(name: &str, src: &str) {
    let errors = check(name, src);
    let is_right = |e: &String| e.ends_with(" requires infinitely many generic versions");
    assert!(
        errors.len() == 1 && is_right(&errors[0]),
        "{name}: {errors:?}"
    );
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
        is_endless("function", &format!("{deep}{}", main(calls)));
    }
    let method = "struct S[T] {
    x: T
    fn deep(&self) -> int { return S(x: [&self.x]).deep() }
}\n";
    is_endless(
        "method",
        &format!(
            "{method}{}",
            main("print(S(x: 1).deep()); print(S(x: \"a\").deep())")
        ),
    );
    let own = "struct S {
    n: int
    fn deep[T](&self, x: T) -> int { return self.deep([x]) }
}\n";
    is_endless(
        "own_parameter",
        &format!(
            "{own}{}",
            main("print(S(n: 1).deep(1)); print(S(n: 1).deep(\"a\"))")
        ),
    );
    let types = "struct N[T] { x: T, next: N[[T]]? }
enum E[T] { Empty, More(T, E[[T]]?) }\n";
    for of in ["N[&str]", "E[&str]"] {
        is_endless(
            "types",
            &format!(
                "{types}{}",
                main(&format!("let a: {of}? = none\nprint(a == none)"))
            ),
        );
    }
    let each_other = "fn a[T](x: T) -> int { return b([x]) }
fn b[T](x: T) -> int { return a([x]) }\n";
    is_endless(
        "each_other",
        &format!("{each_other}{}", main("print(a(1)); print(b(\"a\"))")),
    );
}

/// Every version needs two others, so there are millions of them up to the depth of the limit.
#[test]
fn two_new_versions_each_time() {
    let function = "struct S[T] { x: T }
fn deep[T](x: &T) -> int { return deep(&[x]) + deep(&S(x: x)) }
fn main() { let one = 1\nprint(deep(&one)) }";
    is_endless("two_functions", function);
    let method = "struct S[T] {
    x: T
    fn deep(&self) -> int { return S(x: [&self.x]).deep() + S(x: [1: &self.x]).deep() }
}
fn main() { print(S(x: 1).deep()) }";
    is_endless("two_methods", method);
    let types = "struct A[T] { x: T, p: B[A[T]]?, q: A[B[T]]? }
struct B[T] { x: T, p: A[B[T]]?, q: B[A[T]]? }
fn main() { let a: A[int]? = none\nprint(a == none) }";
    is_endless("two_types", types);
}

/// Every version needs five others, and all of them get only one level deeper.
#[test]
fn five_new_versions_each_time() {
    let types = (0..5).map(|i| {
        format!(
            "struct W{i}[T] {{ l: [T] }}\nfn w{i}[T](x: &T) -> W{i}[T] {{ return W{i}(l: []) }}\n"
        )
    });
    let calls: Vec<String> = (0..5).map(|i| format!("deep(&w{i}(x))")).collect();
    let src = format!(
        "{}fn deep[T](x: &T) -> int {{ return {} }}
fn main() {{ let one = 1\nprint(deep(&one)) }}",
        types.collect::<String>(),
        calls.join(" + ")
    );
    is_endless("five_functions", &src);
}

#[test]
fn many_declarations_that_need_each_other() {
    let all = |count: usize, one: &dyn Fn(usize, usize, usize) -> String, main: &str| {
        let each = (0..count).map(|i| one(i, (i + 1) % count, (i * 7 + 3) % count));
        format!("{}fn main() {{\n{main}\n}}\n", each.collect::<String>())
    };
    let function =
        |i, a, b| format!("fn f{i}[T](x: &T) -> int {{ return f{a}(&[x]) + f{b}(&[1: x]) }}\n");
    is_endless(
        "many_functions",
        &all(100, &function, "let one = 1\nprint(f0(&one))"),
    );
    let method = |i, a, b| {
        format!(
            "struct S{i}[T] {{
    x: T
    fn deep(&self) -> int {{ return S{a}(x: [&self.x]).deep() + S{b}(x: [1: &self.x]).deep() }}
}}\n"
        )
    };
    is_endless("many_methods", &all(100, &method, "print(S0(x: 1).deep())"));
    let types = |i, a, b| format!("struct A{i}[T] {{ x: T, p: A{a}[[T]]?, q: A{b}[T?]? }}\n");
    let main = "let a: A0[int]? = none\nprint(a == none)";
    is_endless("many_types", &all(300, &types, main));
    // Here the types get deeper only once in 400 steps, and the compiler goes as deep as there are steps.
    let chain = |i, a, _| {
        let next = if i == 0 { "[T]" } else { "T" };
        format!("struct A{i}[T] {{ x: T, next: A{a}[{next}]? }}\n")
    };
    assert_eq!(check("chain", &all(400, &chain, main)), [INSIDE]);
}

/// This one has an end, but the compiler goes one step deeper for each type.
#[test]
fn a_long_chain_of_types() {
    let chain = |count: usize| {
        let each = (0..count).map(|i| match i {
            0 => String::from("struct A0[T] { x: T }\n"),
            _ => format!("struct A{i}[T] {{ x: T, next: A{}[T]? }}\n", i - 1),
        });
        let last = count - 1;
        format!(
            "{}fn main() {{ let a: A{last}[int]? = none\nprint(a == none) }}",
            each.collect::<String>()
        )
    };
    assert_eq!(check("long_chain", &chain(2000)), [""; 0]);
    assert_eq!(check("longer_chain", &chain(3100)), [INSIDE]);
}

/// Here one version is large: every line of it has a value with a long type.
#[test]
fn long_types_in_a_long_function() {
    let lines: String = (0..100).map(|i| format!("    let a{i} = x\n")).collect();
    let src = format!(
        "struct P[A, B] {{ a: A, b: B }}
fn deep[T](x: &T) -> int {{
{lines}    return deep(&P(a: x, b: x)) + deep(&P(a: 1, b: x))
}}
fn main() {{ let one = 1\nprint(deep(&one)) }}"
    );
    is_endless("long_types", &src);
}

/// A correct program with 200 types, and each of them is in two collections and sorted. That is about 7600
/// versions of code from the library.
#[test]
fn many_types_in_collections() {
    let mut src = String::from("import { BTreeMap, Deque, sort_by } from \"std/collections\"\n");
    for i in 0..200 {
        src += &format!(
            "struct CustomerInvoiceLineItem{i} {{ id: int, name: str }}
fn by_{i}(a: &CustomerInvoiceLineItem{i}, b: &CustomerInvoiceLineItem{i}) -> bool {{ return a.id < b.id }}
fn use_{i}() -> int {{
    let mut line = Deque[CustomerInvoiceLineItem{i}].new()
    line.push_back(CustomerInvoiceLineItem{i}(id: {i}, name: str(\"a\")))
    let mut all = [CustomerInvoiceLineItem{i}(id: {i}, name: str(\"b\"))]
    sort_by(&mut all, by_{i})
    let mut tree = BTreeMap[int, CustomerInvoiceLineItem{i}].new()
    tree.insert({i}, CustomerInvoiceLineItem{i}(id: {i}, name: str(\"c\")))
    let mut total = all[0].id
    for e in tree.range(&0, none) {{ total += e.value.id }}
    for x in line.iter() {{ total += x.id }}
    return total
}}\n"
        );
    }
    let calls: String = (0..200)
        .map(|i| format!("    total += use_{i}()\n"))
        .collect();
    src += &format!("fn main() {{\n    let mut total = 0\n{calls}    print(total)\n}}\n");
    assert_eq!(check("many_types", &src), [""; 0]);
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
