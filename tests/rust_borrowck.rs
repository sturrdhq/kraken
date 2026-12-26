//! Tests of Rust's own borrow checker, written again in Kraken. `rust_borrowck/README.md` says how to read them.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::thread;

/// The files with the programs, and how many programs, mistakes and lines with an error each of them has.
const FILES: [(&str, &str, [usize; 3]); 5] = [
    (
        "borrowck",
        include_str!("rust_borrowck/borrowck.txt"),
        [201, 287, 301],
    ),
    (
        "moves",
        include_str!("rust_borrowck/moves.txt"),
        [38, 52, 54],
    ),
    (
        "nll",
        include_str!("rust_borrowck/nll.txt"),
        [104, 114, 130],
    ),
    (
        "regions",
        include_str!("rust_borrowck/regions.txt"),
        [58, 32, 32],
    ),
    (
        "changed",
        include_str!("rust_borrowck/changed.txt"),
        [34, 101, 103],
    ),
];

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
    /// Has it a line with `#`, which says what is special about it?
    has_note: bool,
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
                    has_note: false,
                    lines: Vec::new(),
                    output: Vec::new(),
                });
            }
            continue;
        }
        let test = tests.last_mut().unwrap();
        if let Some(output) = text.strip_prefix("//> ") {
            test.output.push(output);
        } else if text.starts_with("# ") {
            test.has_note = true;
        } else if !(text.is_empty() && test.lines.is_empty()) {
            part += usize::from(text.is_empty());
            test.lines.push(line(part, text));
        }
    }
    tests
}

impl Test<'_> {
    /// The lines that have an error in one of the wrong programs.
    fn errors(&self) -> impl Iterator<Item = (Mistake<'_>, &Line<'_>)> {
        self.lines.iter().filter_map(|line| match line.mark {
            Some(('!' | '=', mistake)) => Some((mistake, line)),
            _ => None,
        })
    }

    fn mistakes(&self) -> BTreeSet<Mistake<'_>> {
        self.errors().map(|(mistake, _)| mistake).collect()
    }

    /// The program with only this mistake, or with none, and the errors it should have, with the numbers of their lines.
    fn program(&self, wrong: Option<Mistake>) -> (String, Vec<(usize, &str)>) {
        let (mut text, mut errors) = (String::new(), Vec::new());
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
                errors.extend(line.error.split(" | ").map(|error| (count, error)));
            }
            text += line.code;
            text += "\n";
        }
        errors.sort_unstable();
        (text, errors)
    }

    /// What is not as the file says.
    fn check(&self, folder: &Folder, number: usize) -> Vec<String> {
        let mut bad = Vec::new();
        let (name, file) = (self.name, format!("{number}.kr"));
        let (text, _) = self.program(None);
        let out = folder.kraken("check", &file, &text);
        if !out.status.success() {
            let errors = String::from_utf8_lossy(&out.stderr);
            bad.push(format!(
                "{name}: refused without a mistake\n{errors}\n{text}"
            ));
        }
        for mistake in self.mistakes() {
            let (text, expected) = self.program(Some(mistake));
            let out = folder.kraken("check", &file, &text);
            let errors = String::from_utf8_lossy(&out.stderr);
            if out.status.success() || errors_in(&errors, &file) != expected {
                bad.push(format!(
                    "{name}: the errors should be {expected:?}\n{errors}\n{text}"
                ));
            }
        }
        bad
    }
}

/// The errors that `kraken check` names, with the numbers of their lines. An error without a line gets the number 0.
fn errors_in<'a>(text: &'a str, file: &str) -> Vec<(usize, &'a str)> {
    let mut errors = Vec::new();
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        if let Some(error) = line.strip_prefix("error: ") {
            let place = lines
                .peek()
                .and_then(|next| next.split_once(&format!("--> {file}:")));
            let at = place.and_then(|(_, at)| at.split(':').next()?.parse().ok());
            errors.push((at.unwrap_or(0), error));
        }
    }
    errors.sort_unstable();
    errors
}

/// Does the work for each test in a few threads, and names everything that is wrong at the end.
fn for_each_test(name: &str, work: impl Fn(&Test, &Folder, usize) -> Vec<String> + Sync) {
    let folder = Folder::new(name);
    let tests: Vec<Test> = FILES.iter().flat_map(|(_, text, _)| tests(text)).collect();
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
fn the_files_are_well_formed() {
    for (file, text, counts) in FILES {
        let tests = tests(text);
        let mut names = BTreeSet::new();
        for test in &tests {
            assert!(names.insert(test.name), "{} is there twice", test.name);
            test.is_well_formed();
        }
        let mistakes = tests.iter().map(|test| test.mistakes().len()).sum();
        let errors = tests.iter().map(|test| test.errors().count()).sum();
        assert_eq!([tests.len(), mistakes, errors], counts, "{file}");
    }
}

impl Test<'_> {
    fn is_well_formed(&self) {
        let (name, wrong) = (self.name, self.mistakes());
        for line in &self.lines {
            let code = line.code;
            let Some((sign, mistake)) = line.mark else {
                assert!(!code.contains("//"), "{name}: unknown mark in `{code}`");
                continue;
            };
            let fits = match sign {
                '!' | '=' => !line.error.is_empty(),
                '-' => wrong.contains(&mistake),
                '+' => wrong.iter().any(|other| other.0 == mistake.0),
                _ => self.has_note,
            };
            assert!(fits, "{name}: `{code}` has a mark that belongs to nothing");
        }
    }
}
