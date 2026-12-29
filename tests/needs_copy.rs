//! Programs from before only a text in quotes became a `str` by itself. Each place where another `&str` did is a mistake
//! now, `kraken lint --fix` writes the `.copy()` there, and then the program does what it did before.

mod common;

use common::limit::InTime;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::{env, fs, process};

struct Program {
    name: &'static str,
    source: String,
    /// `line:column`, and what is wrong there.
    places: Vec<&'static str>,
    prints: Vec<&'static str>,
}

fn programs() -> Vec<Program> {
    let file = include_str!("programs/needs_copy.txt");
    let program = |text: &'static str| {
        let (name, body) = text.split_once('\n').expect("a name");
        let after = |sign: &'static str| {
            let line = |l: &'static str| l.strip_prefix(sign).map(|l| l.strip_prefix(' ').unwrap_or(l));
            body.trim_end().lines().filter_map(line).collect()
        };
        let is_code = |l: &&str| !l.starts_with("//!") && !l.starts_with("//>");
        let source: Vec<&str> = body.trim_end().lines().filter(is_code).collect();
        Program { name, source: source.join("\n") + "\n", places: after("//!"), prints: after("//>") }
    };
    file.split("\n=== ").skip(1).map(program).collect()
}

/// A folder with the program in `main.kr`. It is gone at the end of the test.
struct Folder(PathBuf);

impl Folder {
    fn with(program: &Program, number: usize) -> Self {
        let dir = env::temp_dir().join(format!("kraken_needs_copy_{}_{number}", process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("main.kr"), &program.source).unwrap();
        Folder(dir)
    }

    fn kraken(&self, args: &[&str]) -> Output {
        let dir: &Path = &self.0;
        Command::new(env!("CARGO_BIN_EXE_kraken")).args(args).current_dir(dir).output_in_time().unwrap()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The mistakes in what `kraken check` writes, in the form of the file.
fn places(checked: &Output) -> Vec<String> {
    let text = String::from_utf8_lossy(&checked.stderr).into_owned() + &String::from_utf8_lossy(&checked.stdout);
    let mut lines = text.lines();
    let mut found = Vec::new();
    while let Some(line) = lines.next() {
        let Some(message) = line.strip_prefix("error: ") else { continue };
        let place = lines.next().and_then(|l| l.split_once("main.kr:")).expect("a place").1;
        found.push(format!("{place} {}", message.strip_prefix("type mismatch: ").unwrap_or(message)));
    }
    found
}

#[test]
fn every_other_text_needs_a_copy_and_the_fix_writes_it() {
    let all = programs();
    assert!(all.len() > 8);
    for (number, program) in all.iter().enumerate() {
        let Program { name, source, places: wanted, prints } = program;
        let folder = Folder::with(program, number);
        let checked = folder.kraken(&["check", "main.kr"]);
        assert!(!checked.status.success(), "{name}: accepted\n{source}");
        assert_eq!(&places(&checked), wanted, "{name}:\n{source}");

        folder.kraken(&["lint", "--fix", "main.kr"]);
        let fixed = fs::read_to_string(folder.0.join("main.kr")).unwrap();
        let ran = folder.kraken(&["run", "main.kr"]);
        let errors = String::from_utf8_lossy(&ran.stderr);
        assert!(ran.status.success(), "{name}, after the fix:\n{fixed}\n{errors}");
        let printed = String::from_utf8_lossy(&ran.stdout);
        assert_eq!(&printed.lines().collect::<Vec<_>>(), prints, "{name}, after the fix:\n{fixed}");
    }
}
