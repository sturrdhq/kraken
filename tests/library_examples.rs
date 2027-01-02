//! `kraken test` checks the examples in the comments of a library.
//!
//! Each case in `tests/library_examples/cases.txt` is a comment without its `///`, which stands above `pub fn paint` in the library
//! `colors`. After `$ kraken test` comes all that this prints, without the times.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

mod common;
use common::text;

const CODE: &str = "pub fn paint(text: &str) -> str { return f\"<{text}>\" }\n";

/// The library `colors` in a new folder, which is removed at the end.
struct Library(PathBuf);

impl Library {
    fn new(files: &[(&str, &str)]) -> Library {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let library = Library(env::temp_dir().join(format!("kraken_examples_{}_{count}", std::process::id())));
        let toml = "[package]\nname = \"colors\"\nversion = \"0.1.0\"\nkraken = \"0.8\"\n";
        for (name, content) in [("kraken.toml", toml)].iter().chain(files) {
            let file = library.0.join(name);
            fs::create_dir_all(file.parent().expect("has a parent")).expect("creates the folder");
            fs::write(file, content).expect("writes the file");
        }
        library
    }

    /// What `kraken` prints in its folder, without the times. The errors come last.
    fn kraken(&self, args: &[&str]) -> (Option<i32>, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_kraken")).args(args).current_dir(&self.0).output().expect("starts kraken");
        let without_time = |line: &str| match line.rsplit_once(" (") {
            Some((before, time)) if time.ends_with("s)") && time.starts_with(|c: char| c.is_ascii_digit()) => before.to_string(),
            _ => line.trim_end().to_string(),
        };
        let lines: Vec<String> = (text(&out.stdout) + &text(&out.stderr)).lines().map(without_time).collect();
        (out.status.code(), lines.join("\n").trim_matches('\n').to_string())
    }

    /// All files and folders in it.
    fn files(&self) -> Vec<PathBuf> {
        fn add(folder: &Path, files: &mut Vec<PathBuf>) {
            for entry in fs::read_dir(folder).expect("is there").flatten() {
                files.push(entry.path());
                if entry.path().is_dir() {
                    add(&entry.path(), files);
                }
            }
        }
        let mut files = Vec::new();
        add(&self.0, &mut files);
        files.sort();
        files
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The lines as a comment.
fn comment(text: &str) -> String {
    text.lines().map(|line| format!("{}\n", format!("/// {line}").trim_end())).collect()
}

#[test]
fn examples_in_comments() {
    let all = include_str!("library_examples/cases.txt");
    let cases: Vec<(&str, String, Vec<&str>)> =
        all.split("=== ").skip(1).filter_map(|case| case.split_once('\n')).map(|(name, case)| (name, case.to_string(), Vec::new())).collect();
    assert!(cases.len() >= 30, "only {} cases", cases.len());
    let wrong = common::wrong_ones(&cases, |name, case, _| {
        if name.ends_with("(mac)") && !cfg!(target_os = "macos") {
            return None;
        }
        let (example, want) = case.split_once("$ kraken test\n").expect("has a command");
        let library = Library::new(&[("src/colors.kr", &(comment(example) + CODE))]);
        let (code, out) = library.kraken(&["test"]);
        let want_code = if want.contains("  FAIL  ") { Some(1) } else { Some(0) };
        (code != want_code || out != want.trim_end()).then(|| format!("gave {code:?}\n{out}\n"))
    });
    assert!(wrong.is_empty(), "{wrong}");
}

const RIGHT: &str = "```kraken\nimport \"colors\"\n\nfn show() -> str { return colors.paint(\"a\") }\n```";
const WRONG: &str = "```kraken\nfn show() -> int { return \"a\" }\n```";

/// What `kraken test` prints without the lines about why something is wrong.
fn results(out: &str) -> Vec<&str> {
    out.lines().filter(|line| !line.starts_with("    ") && !line.is_empty()).map(str::trim).collect()
}

#[test]
fn each_example_has_the_name_of_what_it_is_about() {
    let about = comment(RIGHT);
    let inside = about.replace("///", "    ///");
    let code = format!(
        "{about}\n{about}pub struct Color {{\n{inside}    pub name: str\n\n{inside}    pub fn new() -> Color {{ return Color(name: \"red\") }}\n}}\n\n\
         {about}pub const RED: int = 1\n\n{about}fn inner() {{}}\n\n{about}impl Debug for Color {{\n    fn string(&self) -> str {{ return \"c\" }}\n}}\n\n\
         const TEXT: &str = \"\"\"\n    /// ```kraken\n    /// fn wrong(\n    /// ```\n    \"\"\"\n\n{CODE}"
    );
    let (ending, lines) = (code.replace('\n', "\r\n"), |names: &[&str]| names.iter().map(|name| format!("example of {name}")).collect::<Vec<_>>());
    for code in [&code, &ending] {
        let library = Library::new(&[("src/colors.kr", code)]);
        let (exit, out) = library.kraken(&["test"]);
        let names: Vec<_> = results(&out).iter().filter_map(|line| Some(line.split_once(" :: ")?.1.to_string())).collect();
        let mut want = lines(&["Color", "name", "new", "RED", "inner", "Debug"]);
        want.insert(0, "example".to_string());
        assert_eq!((exit, names), (Some(0), want), "{out}");
    }
}

#[test]
fn only_examples_in_the_source_of_a_library() {
    let wrong = comment(WRONG) + "pub fn other() {}\n";
    let library = Library::new(&[("src/colors.kr", CODE), ("tests/other.kr", &wrong), ("examples/show.kr", &wrong)]);
    assert_eq!(library.kraken(&["test"]), (Some(0), "no tests found".to_string()));

    // Nobody can import a program.
    let program = Library::new(&[("kraken.toml", "[package]\nname = \"shop\"\nversion = \"0.1.0\"\n"), ("src/main.kr", &(wrong + "fn main() {}\n"))]);
    assert_eq!(program.kraken(&["test"]), (Some(0), "no tests found".to_string()));
}

#[test]
fn some_of_the_examples() {
    let other = comment(WRONG) + "pub fn other() {}\n\ntest \"other\" { assert(1 == 1) }\n";
    let library = Library::new(&[("src/colors.kr", &(comment(RIGHT) + CODE)), ("src/other.kr", &other)]);
    let (right, wrong, test) = ("PASS  src/colors.kr:1 :: example of paint", "FAIL  src/other.kr:1 :: example of other", "PASS  src/other.kr :: other");
    let all: [(&[&str], i32, &[&str]); 7] = [
        (&[], 1, &[test, right, wrong, "2 passed, 1 failed"]),
        (&["src/colors.kr"], 0, &[right, "1 passed, 0 failed"]),
        (&["src"], 1, &[test, right, wrong, "2 passed, 1 failed"]),
        (&["--filter", "paint"], 0, &[right, "1 passed, 0 failed"]),
        (&["--filter", "other"], 1, &[test, wrong, "1 passed, 1 failed"]),
        (&["--filter", "other", "--exact"], 0, &[test, "1 passed, 0 failed"]),
        (&["--filter", "example of paint", "--exact"], 0, &[right, "1 passed, 0 failed"]),
    ];
    for (args, code, want) in all {
        let (exit, out) = library.kraken(&[&["test"], args].concat());
        assert_eq!((exit, results(&out)), (Some(code), want.to_vec()), "{args:?}\n{out}");
    }
}

/// Neither in the library, nor where the system has files that are only there for a while. That counts for one that runs alone
/// and for several that are one program.
#[test]
fn an_example_leaves_no_files() {
    let example = "```kraken\nimport \"std/fs\"\n\nfn main() fails str {\n    try fs.write_file(\"left.txt\", \"a\")\n    print(fs.exists(\"left.txt\"))\n    //> true\n}\n```";
    for count in [1, 3] {
        let library = Library::new(&[("src/colors.kr", &(comment(&vec![example; count].join("\n\n")) + CODE)), ("for-a-while/a.txt", "")]);
        let before = library.files();
        let mut kraken = Command::new(env!("CARGO_BIN_EXE_kraken"));
        let out = kraken.arg("test").current_dir(&library.0).env("TMPDIR", library.0.join("for-a-while")).output().expect("starts kraken");
        let out = text(&out.stdout) + &text(&out.stderr);
        assert!(out.contains(&format!("{count} passed, 0 failed")), "{out}");
        assert_eq!(library.files(), before);
    }
}

/// It is in the way of every example, so it is only shown once.
#[test]
fn a_mistake_in_the_library_itself() {
    let code = format!("{}{CODE}\npub fn wrong() -> int {{ return \"a\" }}\n", comment(&format!("{RIGHT}\n\n{RIGHT}")));
    let library = Library::new(&[("src/colors.kr", &code)]);
    let (exit, out) = library.kraken(&["test"]);
    assert_eq!(exit, Some(1), "{out}");
    assert_eq!(out.matches("error: type mismatch").count(), 1, "{out}");
    assert_eq!(out.matches("the same mistake in the library as above").count(), 1, "{out}");
    assert!(out.contains("--> src/colors.kr:14:32"), "{out}");

    let toml = "[package]\nname = \"colors\"\nversion = \"0.1.0\"\nkraken = \"0.8\"\n\n[dependencies]\nshapes = { path = \"../nothing-is-here\" }\n";
    for more in ["", "\ntest \"a\" { assert(1 == 1) }\n\ntest \"b\" { assert(1 == 1) }\n"] {
        let library = Library::new(&[("kraken.toml", toml), ("src/colors.kr", &(comment(RIGHT) + CODE + more))]);
        let (exit, out) = library.kraken(&["test"]);
        assert!(exit == Some(1) && out.matches("does not exist").count() == 1, "{out}");
    }
}

/// Without a wrong example, it gets as far as the address, which this library doesn't have. So nothing is sent.
#[test]
fn a_library_with_a_wrong_example_is_not_published() {
    let toml = "[package]\nname = \"colors\"\nversion = \"0.1.0\"\nkraken = \"0.8\"\ndescription = \"Colors\"\nlicense = \"MIT\"\n";
    for (example, tests_fail) in [(WRONG, true), (RIGHT, false)] {
        let code = comment(example) + CODE;
        let library = Library::new(&[("kraken.toml", toml), ("README.md", "# colors\n"), ("LICENSE", "MIT\n"), ("src/colors.kr", &code)]);
        let (exit, out) = library.kraken(&["publish"]);
        assert_eq!(exit, Some(1), "{out}");
        assert_eq!(out.contains("the tests of this library fail"), tests_fail, "{out}");
    }
}
