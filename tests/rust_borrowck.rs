//! Tests of Rust's own borrow checker, written again in Kraken. `rust_borrowck/README.md` says how to read them.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::thread;

const BORROWCK: &str = include_str!("rust_borrowck/borrowck.txt");

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let path = std::env::temp_dir().join(format!("kraken_rust_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Folder(path)
    }

    fn kraken(&self, command: &str, file: &str, text: &str) -> Output {
        fs::write(self.0.join(file), text).unwrap();
        let mut kraken = Command::new(env!("CARGO_BIN_EXE_kraken"));
        kraken.args([command, file]).current_dir(&self.0);
        kraken.output().unwrap()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Which mistake a mark belongs to: the part of the program between two empty lines, and the number in the mark.
type Mistake<'a> = (usize, &'a str);

struct Line<'a> {
    code: &'a str,
    /// The sign after `//`, such as `!`, and which mistake it is about.
    mark: Option<(char, Mistake<'a>)>,
    /// The error for a line with `!` or `=`.
    error: &'a str,
}

struct Test<'a> {
    name: &'a str,
    lines: Vec<Line<'a>>,
    output: Vec<&'a str>,
}

/// `code //!2 E0499 cannot ..` is the code, the sign, the number (often empty) and the text after Rust's error code.
fn line(part: usize, text: &str) -> Line<'_> {
    let plain = Line {
        code: text,
        mark: None,
        error: "",
    };
    let Some((code, mark)) = text.rsplit_once("//") else {
        return plain;
    };
    let Some(sign) = mark.chars().next().filter(|c| "-+!=?".contains(*c)) else {
        return plain;
    };
    let (number, rest) = mark[1..].split_once(' ').unwrap_or((&mark[1..], ""));
    let error = rest.split_once(' ').map_or("", |(_, error)| error);
    Line {
        code: code.trim_end(),
        mark: Some((sign, (part, number))),
        error,
    }
}

fn tests(file: &str) -> Vec<Test<'_>> {
    let mut tests: Vec<Test> = Vec::new();
    let mut part = 0;
    for text in file.lines().skip_while(|text| !text.starts_with("=== ")) {
        if let Some(name) = text.strip_prefix("=== ") {
            // Two originals can have one program.
            if tests.last().is_none_or(|test| !test.lines.is_empty()) {
                tests.push(Test {
                    name,
                    lines: Vec::new(),
                    output: Vec::new(),
                });
            }
            continue;
        }
        let test = tests.last_mut().unwrap();
        if let Some(output) = text.strip_prefix("//> ") {
            test.output.push(output);
        } else if !text.starts_with("# ") && !(text.is_empty() && test.lines.is_empty()) {
            part += usize::from(text.is_empty());
            test.lines.push(line(part, text));
        }
    }
    tests
}

impl Test<'_> {
    fn mistakes(&self) -> Vec<&Line<'_>> {
        let marked = |line: &&Line| matches!(line.mark, Some(('!' | '=', _)));
        self.lines.iter().filter(marked).collect()
    }

    /// The program with only this mistake, or with none, and the number of the line that is wrong.
    fn program(&self, wrong: Option<Mistake>) -> (String, usize) {
        let (mut text, mut at) = (String::new(), 0);
        let mut count = 0;
        for line in &self.lines {
            let (sign, here) = line
                .mark
                .map_or((' ', false), |(sign, of)| (sign, Some(of) == wrong));
            if (matches!(sign, '-' | '!') && !here) || (sign == '+' && here) {
                continue;
            }
            count += 1;
            if here && matches!(sign, '!' | '=') {
                at = count;
            }
            text += line.code;
            text += "\n";
        }
        (text, at)
    }

    /// What is not as the file says.
    fn check(&self, folder: &Folder, number: usize) -> Vec<String> {
        let mut bad = Vec::new();
        let file = format!("{number}.kr");
        let (text, _) = self.program(None);
        let out = folder.kraken("check", &file, &text);
        if !out.status.success() {
            let errors = String::from_utf8_lossy(&out.stderr);
            bad.push(format!(
                "{}: refused without a mistake\n{errors}\n{text}",
                self.name
            ));
        }
        for line in self.mistakes() {
            let (text, at) = self.program(line.mark.map(|(_, mistake)| mistake));
            let out = folder.kraken("check", &file, &text);
            let errors = String::from_utf8_lossy(&out.stderr);
            let named: Vec<&str> = errors
                .lines()
                .filter(|line| line.starts_with("error: "))
                .collect();
            let place = errors.lines().nth(1).unwrap_or_default();
            let fits = !out.status.success()
                && named == [format!("error: {}", line.error)]
                && place.contains(&format!("--> {file}:{at}:"));
            if !fits {
                let name = self.name;
                bad.push(format!(
                    "{name}: line {at} should be `{}`\n{errors}\n{text}",
                    line.error
                ));
            }
        }
        bad
    }
}

/// Does the work for each test in a few threads, and names everything that is wrong at the end.
fn for_each_test(name: &str, work: impl Fn(&Test, &Folder, usize) -> Vec<String> + Sync) {
    let folder = Folder::new(name);
    let tests = tests(BORROWCK);
    let threads = thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(3);
    let bad: Vec<String> = thread::scope(|scope| {
        let run = |first: usize| {
            let mine = tests.iter().enumerate().skip(first).step_by(threads);
            mine.flat_map(|(number, test)| work(test, &folder, number))
                .collect::<Vec<String>>()
        };
        let running: Vec<_> = (0..threads)
            .map(|first| scope.spawn(move || run(first)))
            .collect();
        running
            .into_iter()
            .flat_map(|thread| thread.join().unwrap())
            .collect()
    });
    assert!(
        bad.is_empty(),
        "{}\n{} are wrong",
        bad.join("\n"),
        bad.len()
    );
}

#[test]
fn each_mistake_is_refused_and_the_repaired_program_is_accepted() {
    for_each_test("check", |test, folder, number| test.check(folder, number));
}

/// `kraken check` is enough for the borrow checker, and running takes much longer. So this one runs only when it is
/// asked for: `cargo test --test rust_borrowck -- --ignored`.
#[test]
#[ignore]
fn the_repaired_programs_print_what_they_should() {
    for_each_test("run", |test, folder, number| {
        let (text, _) = test.program(None);
        let out = folder.kraken("run", &format!("{number}.kr"), &text);
        let printed = String::from_utf8_lossy(&out.stdout).into_owned();
        if out.status.success() && printed.lines().eq(test.output.iter().copied()) {
            return Vec::new();
        }
        let errors = String::from_utf8_lossy(&out.stderr);
        vec![format!("{}: printed\n{printed}{errors}\n{text}", test.name)]
    });
}

/// A mark with a typing mistake would leave something out without a word.
#[test]
fn the_file_is_well_formed() {
    let tests = tests(BORROWCK);
    let (mut names, mut mistakes) = (BTreeSet::new(), 0);
    for test in &tests {
        assert!(names.insert(test.name), "{} is there twice", test.name);
        let wrong: Vec<Mistake> = test.mistakes().iter().map(|l| l.mark.unwrap().1).collect();
        mistakes += wrong.len();
        assert_eq!(
            wrong.iter().collect::<BTreeSet<_>>().len(),
            wrong.len(),
            "{}: two errors for one mistake",
            test.name
        );
        for line in &test.lines {
            let Some((sign, mistake)) = line.mark else {
                assert!(
                    !line.code.contains("//"),
                    "{}: unknown mark in `{}`",
                    test.name,
                    line.code
                );
                continue;
            };
            assert!(
                !matches!(sign, '!' | '=') || !line.error.is_empty(),
                "{}: no error for `{}`",
                test.name,
                line.code
            );
            assert!(
                sign != '-' || wrong.contains(&mistake),
                "{}: `{}` is in no program",
                test.name,
                line.code
            );
            let known = sign != '+' || wrong.iter().any(|other| other.0 == mistake.0);
            assert!(known, "{}: `{}` repairs nothing", test.name, line.code);
        }
    }
    assert_eq!((tests.len(), mistakes), (50, 105));
}
