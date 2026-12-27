//! What C declares can be `pub`. Then the other files of a program use it, and clang still compares it only once.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::thread;

const PROGRAM_OUT: &str = include_str!("c_pub/main.txt");

/// A copy of the project in `tests/c_pub`, which is removed at the end.
struct Project(PathBuf);

impl Project {
    fn new(name: &str) -> Self {
        let project = Self(env::temp_dir().join(format!("kraken_c_pub_{name}_{}", std::process::id())));
        copy(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/c_pub"), &project.0);
        project
    }

    fn change(&self, path: &str, old: &str, new: &str) {
        let path = self.0.join(path);
        let text = fs::read_to_string(&path).expect("a file");
        assert!(text.contains(old), "{old}");
        fs::write(&path, text.replace(old, new)).expect("a new file");
    }

    fn kraken(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_kraken"))
            .args(args)
            .current_dir(&self.0)
            .env("XDG_CACHE_HOME", self.0.join("cache"))
            .output()
            .expect("kraken runs")
    }

    fn run(&self, args: &[&str]) -> String {
        let out = self.kraken(args);
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("a new folder");
    for entry in fs::read_dir(from).expect("a folder").map(|entry| entry.expect("an entry")) {
        let to = to.join(entry.file_name());
        match entry.path() {
            path if path.is_dir() => copy(&path, &to),
            path => _ = fs::copy(path, to).expect("a copy"),
        }
    }
}

/// Four files declare something of C. Two of them have the same names for other things, and five files use them.
#[test]
fn other_files_can_use_it() {
    let project = Project::new("use");
    thread::scope(|scope| {
        for args in [["run", "--release"], ["run", "--debug"]] {
            let project = &project;
            scope.spawn(move || assert_eq!(project.run(&args), PROGRAM_OUT, "{args:?}"));
        }
    });
    assert_eq!(project.run(&["lint"]), "5 files checked, no problems\n");
}

/// Each block is compared in the file that has it, and not again for a file that imports it.
#[test]
fn a_mistake_is_reported_once() {
    let project = Project::new("mistake");
    project.change("src/shapes.kr", "pub fn pen_draw(p: *mut pen, points: *Point, n: usize)", "pub fn pen_draw(p: *mut pen, points: *Point, n: i32)");
    let out = project.kraken(&["build"]);
    let error = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{error}");
    assert_eq!(error.matches("error: ").count(), 1, "{error}");
    assert!(error.contains("src/shapes.kr:14:") && error.contains("n: usize"), "{error}");
}
