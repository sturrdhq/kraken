//! An `if` in an interpreter that sets the place of the next instruction stays a branch in the machine code, and so does
//! one that empties a list when it is full. No other `if` does. The line for it changes nothing in what a program does.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> TempDir {
        let path = std::env::temp_dir().join(format!("kraken_branches_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        TempDir(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Program {
    name: &'static str,
    source: &'static str,
    args: &'static [&'static str],
    kept: usize,
    prints: &'static str,
}

/// A program in `kept_branches/`, its arguments, how many branches it keeps, and what it prints.
macro_rules! program {
    ($name:literal, $args:expr, $kept:expr, $prints:expr) => {
        Program {
            name: $name,
            source: include_str!(concat!("kept_branches/", $name, ".kr")),
            args: $args,
            kept: $kept,
            prints: $prints,
        }
    };
}

const PROGRAMS: &[Program] = &[
    program!("vm", &["1000", "2"], 2, "168 37432\n"),
    // Both blocks set the place, but only one may have the line.
    program!("vm_else", &["1000", "2"], 2, "168 37432\n"),
    program!("vm_self", &["1000", "2"], 2, "168 37432\n"),
    program!("vm_ways", &["1000", "2"], 2, "168 37432\n"),
    program!("vm_value", &[], 1, "30\n3\n"),
    program!("clear", &[], 8, "1050 1100 1050 [21, 22, 23, 24] [12] 50\n14\n3 114 4 4\n3 2 1 1050\n"),
    // A branch in a binary search makes it slower.
    program!("search", &["1000", "1000", "0"], 0, "488345\n"),
    program!("pick", &["1000", "2", "0"], 0, "511474\n"),
    // Trees in a list. Nobody can guess the way there either.
    program!("tree", &["1", "8", "1000", "0"], 0, "224929\n"),
    // The enum changes before a value of it is used.
    program!("changed_a", &[], 0, "5\n"),
    program!("changed_b", &[], 0, "5\n"),
    program!("changed_c", &[], 0, "6\n6\n"),
    program!("changed_d", &[], 0, "5\n"),
];

fn succeeds(command: &mut Command) -> String {
    let out = command.output().unwrap();
    assert!(out.status.success(), "{command:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

fn kraken(dir: &Path, args: &[&str]) -> String {
    succeeds(Command::new(env!("CARGO_BIN_EXE_kraken")).args(args).current_dir(dir))
}

#[test]
fn only_an_interpreter_and_a_full_list_keep_their_branches() {
    for Program { name, source, kept, .. } in PROGRAMS {
        let dir = &TempDir::new(&format!("{name}_c")).0;
        fs::write(dir.join("main.kr"), source).unwrap();
        let c = kraken(dir, &["emit-c", "main.kr"]);
        assert_eq!(c.matches("    KR_KEEP_BRANCH;").count(), *kept, "{name}");
    }
}

#[test]
fn a_kept_branch_changes_nothing_else() {
    std::thread::scope(|scope| {
        for Program { name, source, args, prints, .. } in PROGRAMS {
            scope.spawn(move || {
                let dir = &TempDir::new(name).0;
                fs::write(dir.join("main.kr"), source).unwrap();
                for way in ["--debug", "--release"] {
                    kraken(dir, &["build", way, "main.kr", "-o", "main"]);
                    assert_eq!(succeeds(Command::new(dir.join("main")).args(*args)), *prints, "{name} {way}");
                }
            });
        }
    });
}
