//! What a program gives back when it ends: with `fn main() fails str`, and with `os.exit`.

use std::process::Command;

#[test]
fn programs_end_with_the_right_code() {
    let dir = std::env::temp_dir().join(format!("kraken-main-and-exit-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a folder");
    for (i, (name, src, want)) in [
        (
            "nothing goes wrong",
            r#"
fn main() fails str { print("hi") }
"#,
            (0, "hi", ""),
        ),
        (
            "an error with a number in it",
            r#"
fn main() fails str {
    let n = 3
    fail f"only {n}"
}
"#,
            (1, "", "error: only 3\n"),
        ),
        (
            "an error that is only borrowed",
            r#"
fn main() fails &str { fail "short" }
"#,
            (1, "", "error: short\n"),
        ),
        (
            "an empty error",
            r#"
fn main() fails str { fail str("") }
"#,
            (1, "", "error: \n"),
        ),
        (
            "an error from another function",
            r#"
fn load(n: int) -> int fails str {
    if n > 1 { fail f"bad {n}" }
    return n
}

fn main() fails str {
    print(try load(1))
    print(try load(2))
    print("never")
}
"#,
            (1, "1", "error: bad 2\n"),
        ),
        (
            "values close first",
            r#"
struct L {
    n: str

    auto fn close(self) { print("close", self.n) }
}

fn main() fails str {
    let l = L(n: str("a"))
    if l.n.len() > 0 { fail str("x") }
    print("no")
}
"#,
            (1, "close a", "error: x\n"),
        ),
        (
            "with arguments",
            r#"
import "std/os"

fn main() fails str {
    let a = os.args()
    if a.len() > 50 { return }
    fail str("args")
}
"#,
            (1, "", "error: args\n"),
        ),
        (
            "instead of a value",
            r#"
import "std/os"

fn f(o: int?) -> int {
    return o else {
        os.eprint("none")
        os.exit(3)
    }
}

fn main() {
    print(f(2))
    print(f(none))
    print("never")
}
"#,
            (3, "2", "none\n"),
        ),
        (
            "after an error",
            r#"
import "std/os"

fn load() -> int fails str { fail str("boom") }

fn main() {
    let n = load() else err {
        os.eprint(&err)
        os.exit(1)
    }
    print(n)
}
"#,
            (1, "", "boom\n"),
        ),
        (
            "in one arm",
            r#"
import "std/os"

fn f(n: int) -> int {
    when n {
        1 { return 5 }
        _ { os.exit(4) }
    }
}

fn main() {
    print(f(1))
    print(f(2))
}
"#,
            (4, "5", ""),
        ),
        (
            "as one of two values",
            r#"
import "std/os"

fn f(n: int) -> int { return n > 1 ? n : os.exit(6) }

fn main() {
    print(f(3))
    print(f(0))
}
"#,
            (6, "3", ""),
        ),
        (
            "at the end of a function",
            r#"
import "std/os"

fn f(n: int) -> int {
    if n > 0 { return n }
    os.exit(7)
}

fn main() {
    print(f(3))
    print(f(0))
}
"#,
            (7, "3", ""),
        ),
        (
            "with a return after it",
            r#"
import "std/os"

fn main() {
    let n: int? = none
    let v = n else {
        os.exit(2)
        return
    }
    print(v)
}
"#,
            (2, "", ""),
        ),
        (
            "as a function value",
            r#"
import "std/os"

fn main() {
    let f = os.exit
    f(9)
}
"#,
            (9, "", ""),
        ),
        (
            "what moved before it",
            r#"
import "std/os"

fn eat(s: str) {}

fn main() {
    let s = str("a")
    if s.len() > 5 {
        eat(s)
        os.exit(1)
    }
    print(s)
}
"#,
            (0, "a", ""),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let file = dir.join(format!("p{i}.kr"));
        std::fs::write(&file, src).expect("a file");
        for mode in ["--debug", "--release"] {
            let run = Command::new(env!("CARGO_BIN_EXE_kraken")).args(["run", mode]).arg(&file).output().expect("runs");
            let (out, err) = (String::from_utf8_lossy(&run.stdout), String::from_utf8_lossy(&run.stderr));
            assert_eq!((run.status.code(), out.trim_end(), &*err), (Some(want.0), want.1, want.2), "{name}, {mode}:\n{src}");
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}
