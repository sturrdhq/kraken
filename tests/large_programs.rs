//! A large program is cut into several C files. Functions move between them, and that must only change the speed. See
//! `src/placement.rs`.

mod common;

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use common::limit::InTime;
use common::{Source, text};

/// Enough functions for several files.
fn pads() -> String {
    (0..90).map(|i| format!("fn pad_{i}(x: int) -> int {{ return x + {i} }}\n")).collect()
}

fn run(source: &Source, name: &str, args: &[&str]) -> Output {
    Command::new(source.0.join(name)).args(args).output_in_time().expect("the program")
}

fn build(source: &Source, args: &[&str]) {
    let out = source.kraken(args);
    assert!(out.status.success(), "{args:?}: {}", text(&out.stderr));
}

/// Twelve functions with a single call, half of them in a loop. Each one crashes if it is asked to.
fn crashes() -> String {
    let mut src = "import \"std/os\"\n\n".to_string();
    for i in 0..12 {
        let steps = "    s = s * 3 % 1000 + xs[(s % 3) as usize]\n".repeat(i * 3);
        src += &format!(
            "fn inner_{i}(xs: &[int], at: int) -> int {{\n    let mut s = at\n{steps}    return s + xs[at]\n}}\n\
             fn outer_{i}(xs: &[int], most: int) -> int {{\n    let mut s = {i}\n"
        );
        src += &match i % 2 {
            0 => format!("    for at in 0..most {{ s += inner_{i}(xs, at) }}\n    return s\n}}\n"),
            _ => format!("    s += inner_{i}(xs, most - 1)\n    return s\n}}\n"),
        };
    }
    src += "\nfn main() {\n    let args = os.args()\n    let which = args[1].parse_int() else 0\n    \
            let most = args[2].parse_int() else 0\n    let xs = [1, 2, 3]\n";
    for i in 0..12 {
        src += &format!("    if which == {i} {{ for _ in 0..2 {{ print(outer_{i}(&xs, most)) }} }}\n");
    }
    src + "}\n"
}

#[test]
fn a_crash_names_the_same_functions_and_places_as_in_a_small_program() {
    let small = Source::new("crash_small", &crashes());
    let large = Source::new("crash_large", &(crashes() + &pads()));
    for flag in ["--debug", "--release"] {
        build(&small, &["build", flag, "-o", "program"]);
        build(&large, &["build", flag, "-o", "program"]);
        for which in 0..12 {
            for most in ["3", "4"] {
                let args = [&which.to_string(), most];
                let (wanted, got) = (run(&small, "program", &args), run(&large, "program", &args));
                assert_eq!(wanted.status.success(), most == "3", "{flag} {args:?}: {}", text(&wanted.stderr));
                assert_eq!(got.status, wanted.status, "{flag} {args:?}");
                assert_eq!(text(&got.stdout), text(&wanted.stdout), "{flag} {args:?}");
                assert_eq!(text(&got.stderr), text(&wanted.stderr), "{flag} {args:?}");
                if most == "4" {
                    let said = text(&got.stderr);
                    let names = format!("in inner_{which}\n     called by outer_{which} at ");
                    assert!(said.contains(&names), "{flag} {args:?}: {said}");
                }
            }
        }
    }
}

/// Small blocks go through lists that belong to one thread. A task can go on in another thread.
#[test]
fn a_library_can_bring_the_tasks_into_a_large_program() {
    let jobs = r#"import "std/sync"

pub struct Tree { left: Tree?, right: Tree?, value: int }

pub fn grown(depth: int, value: int) -> Tree {
    if depth == 0 { return Tree(left: none, right: none, value: value) }
    return Tree(left: grown(depth - 1, value * 2), right: grown(depth - 1, value * 2 + 1), value: value)
}

pub fn sum(tree: &Tree) -> int {
    let mut all = tree.value
    if let left = &tree.left { all += sum(left) }
    if let right = &tree.right { all += sum(right) }
    return all
}

fn work(from: sync.Receiver[Tree], to: sync.Sender[Tree], rounds: int) -> int {
    let mut all = 0
    for i in 0..rounds {
        if !to.send(grown(6, i)) { return all }
        let tree = from.recv() else { return all }
        all += sum(&tree) % 1000
        sync.sleep_ms(0)
    }
    return all
}

/// Two tasks for each pair make trees for each other, so each tree is freed by the task that didn't make it.
pub fn run(pairs: int, rounds: int) -> int {
    let mut tasks: [sync.Task[int]] = []
    for _ in 0..pairs {
        let a = sync.channel[Tree](2)
        let b = sync.channel[Tree](2)
        let from_a = a.receiver
        let to_a = a.sender
        let from_b = b.receiver
        let to_b = b.sender
        tasks.push(sync.spawn(|| work(from_a, to_b, rounds)))
        tasks.push(sync.spawn(|| work(from_b, to_a, rounds)))
    }
    let mut all = 0
    for sum in sync.wait_each(tasks) { all += sum }
    return all
}
"#;
    let main = format!(
        "import \"jobs\"\n\nfn main() {{\n    let mut all = jobs.run(4, 60)\n    \
         for i in 0..200 {{ all += jobs.sum(&jobs.grown(5, i)) }}\n    print(all)\n}}\n{}",
        pads()
    );
    let source = Source::new("tasks", &main);
    fs::write(source.0.join("jobs.kr"), jobs).expect("the library");
    build(&source, &["build", "--release", "-o", "program"]);
    for _ in 0..5 {
        let out = run(&source, "program", &[]);
        assert!(out.status.success(), "{}", text(&out.stderr));
        assert_eq!(text(&out.stdout), "27533620\n");
    }
}

/// The parts call the allocator by another name in functions that run often. A program can have the same names and texts.
#[test]
fn a_program_can_have_the_names_of_the_allocator() {
    let src = r#"struct Node { name: str, kr_free: fn(int) -> int }

fn kr_free(x: int) -> int { return x + 1 }
fn kr_xmalloc(x: int) -> int { return x * 2 }

fn text_of(i: int) -> str {
    let mut parts = [f"kr_free({i}) \"and\" kr_xmalloc({i})"]
    parts.push("kr_free(p, 8); goto bb1; static KR_NOINLINE")
    parts.push(f"{i}")
    return parts.join("|")
}

fn chain(i: int) -> int {
    let mut nodes: [Node] = []
    for k in 0..4 { nodes.push(Node(name: f"kr_free({k})", kr_free: kr_free)) }
    let mut sum = 0
    for node in nodes {
        let f = node.kr_free
        sum += node.name.len() as int + f(kr_xmalloc(i))
    }
    return sum
}

fn main() {
    let mut all = 0
    for i in 0..300 {
        let t = text_of(i)
        all += t.len() as int + chain(i) + kr_free(kr_xmalloc(i))
        if i % 150 == 0 { print(t) }
    }
    print(all)
}
"#;
    let source = Source::new("names", &(src.to_string() + &pads()));
    build(&source, &["build", "--release", "-o", "program"]);
    let out = text(&run(&source, "program", &[]).stdout);
    let line = |i: i32| format!("kr_free({i}) \"and\" kr_xmalloc({i})|kr_free(p, 8); goto bb1; static KR_NOINLINE|{i}\n");
    assert_eq!(out, line(0) + &line(150) + "486270\n");
}

/// Clang could put `work` into `down`, and then each call of `down` would have its 48 numbers on the stack.
#[test]
fn a_large_function_does_not_make_a_recursion_need_more_stack() {
    let steps: String =
        (0..40).map(|i| format!("    xs[(n + {i}) % 48] = xs[{}] * {} + n % {}\n", i * 5 % 48, i + 3, i + 2)).collect();
    let src = format!(
        "fn work(n: int) -> int {{\n    let mut xs = [0; 48]\n{steps}    let mut s = 0\n    \
         for i in 0..48 {{ s += xs[(i * 7 + n) % 48] % 11 }}\n    return s\n}}\n\
         fn down(n: int, xs: &mut [int; 8]) -> int {{\n    if n == 0 {{ return xs[0] }}\n    let mut s = 0\n    \
         for i in 0..1 {{\n        xs[(n + i) % 8] += 1\n        s += down(n - 1, xs) % 1000\n        \
         xs[(n + i) % 8] -= s % 3\n    }}\n    return s + work(n) % 10\n}}\n\
         fn main() {{\n    let mut xs = [0; 8]\n    for _ in 0..1 {{ print(down(60000, &mut xs) >= 0) }}\n}}\n{}",
        pads()
    );
    let source = Source::new("deep", &src);
    build(&source, &["build", "--release", "-o", "program"]);
    // The main thread has 8 MB, and Linux and macOS give a program the same if nobody changed it.
    let out = run(&source, "program", &[]);
    assert!(out.status.success(), "{}", text(&out.stderr));
}

/// Each process has other seeds for its maps. If one of them chose what goes into a file, the next build would make it again.
#[test]
fn the_same_program_always_gives_the_same_files() {
    let source = Source::new("same", &(crashes() + &pads()));
    let cache = source.0.join("cache");
    let files = || -> BTreeSet<String> {
        fn all(dir: &Path, found: &mut BTreeSet<String>) {
            for file in fs::read_dir(dir).into_iter().flatten().flatten().map(|file| file.path()) {
                if file.is_dir() { all(&file, found) } else { found.insert(file.display().to_string()); }
            }
        }
        let mut found = BTreeSet::new();
        all(&cache, &mut found);
        found
    };
    let mut first = BTreeSet::new();
    for round in 0..6 {
        let mut kraken = Command::new(env!("CARGO_BIN_EXE_kraken"));
        kraken.current_dir(&source.0).env("XDG_CACHE_HOME", &cache);
        // Another place for the program, so that nothing but the files can be found again.
        let out = kraken.args(["build", "--release", "-o", &format!("program_{round}"), "main.kr"]).output_in_time().expect("kraken");
        assert!(out.status.success(), "{}", text(&out.stderr));
        if round == 0 {
            first = files();
            assert!(first.iter().filter(|file| file.ends_with(".o")).count() > 3, "{first:?}");
        }
        assert_eq!(files().difference(&first).collect::<Vec<_>>(), Vec::<&String>::new(), "round {round}");
    }
}
