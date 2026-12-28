//! The version that the compiler shows, the commit in it, and `CHANGELOG.md`.

#[path = "../src/version/commit.rs"]
mod commit;

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::{env, fs};

const NUMBER: &str = env!("CARGO_PKG_VERSION");
const CHANGELOG: &str = include_str!("../CHANGELOG.md");

struct Folder(PathBuf);

impl Folder {
    fn new() -> Folder {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let path = env::temp_dir().join(format!("kraken_version_{}_{count}", std::process::id()));
        fs::create_dir_all(&path).expect("creates the folder");
        Folder(path)
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().expect("has a parent")).expect("creates the folder");
        fs::write(path, text).expect("writes the file");
    }

    /// Runs git with nothing of what the person at this computer has set up. The day is always the same.
    fn git(&self, folder: &str, args: &[&str]) {
        let mut git = Command::new("git");
        for name in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"] {
            git.env_remove(name);
        }
        for who in ["AUTHOR", "COMMITTER"] {
            git.env(format!("GIT_{who}_NAME"), "a").env(format!("GIT_{who}_EMAIL"), "a@example.com");
            git.env(format!("GIT_{who}_DATE"), "2026-12-27T10:00:00Z");
        }
        git.env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1");
        let done = git.current_dir(self.0.join(folder)).args(args).stdout(Stdio::null()).status();
        assert!(done.expect("git runs").success(), "git {args:?}");
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn kraken(args: &[&str], folder: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_kraken")).args(args).current_dir(folder).output().expect("kraken runs")
}

/// `kraken 0.2.0 (d9cdaff0, 2026-12-27)`, or only `kraken 0.2.0` if the source has no git folder.
#[test]
fn the_compiler_shows_its_commit() {
    let said = kraken(&["--version"], Path::new(".")).stdout;
    let said = String::from_utf8(said).expect("is text");
    let rest = said.strip_prefix(&format!("kraken {NUMBER}")).expect("starts with the version");
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    if commit::of(root).is_none() {
        assert_eq!(rest, "\n");
        return;
    }
    // The commit can be an older one than now: a commit alone doesn't build the compiler again.
    let inside = rest.strip_prefix(" (").and_then(|rest| rest.strip_suffix(")\n")).expect("has a commit");
    let (commit, date) = inside.split_once(", ").expect("has a date");
    let commit = commit.strip_suffix(" with changes").unwrap_or(commit);
    assert!(commit.len() >= 8 && commit.bytes().all(|b| b.is_ascii_hexdigit()), "{said}");
    let form: String = date.chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).collect();
    assert_eq!(form, "0000-00-00");
}

#[test]
fn the_commit_of_a_folder() {
    let top = Folder::new();
    let of = |folder: &str| commit::of(&top.0.join(folder));
    top.write("src/main.rs", "one");
    top.write("tests/a.rs", "one");
    assert_eq!(of(""), None, "no git");

    top.git("", &["init", "-q"]);
    assert_eq!(of(""), None, "no commit");
    top.git("", &["add", "."]);
    top.git("", &["commit", "-qm", "one"]);
    let first = of("").expect("has a commit");
    let (commit, date) = first.split_once(", ").expect("has a date");
    assert_eq!((commit.len(), date), (8, "2026-12-27"));

    // Tests aren't a part of the compiler, so it is still the same one.
    top.write("tests/a.rs", "two");
    assert_eq!(of("").as_ref(), Some(&first));
    top.git("", &["commit", "-qam", "tests"]);
    assert_eq!(of("").as_ref(), Some(&first));

    let changed = format!("{commit} with changes, {date}");
    top.write("src/main.rs", "two");
    assert_eq!(of("").as_ref(), Some(&changed));
    top.write("src/main.rs", "one");
    top.write("src/new.rs", "a file that git doesn't know yet");
    assert_eq!(of(""), Some(changed));
    top.git("", &["add", "."]);
    top.git("", &["commit", "-qm", "two"]);
    let second = of("").expect("has a commit");
    assert!(second != first && !second.contains("changes"), "{second}");

    // A second folder of the same repository, where `.git` is a file.
    top.git("", &["worktree", "add", "-q", "other"]);
    assert_eq!(of("other"), Some(second));
    // The compiler as a part of another project: the commits there say nothing about it.
    top.write("project/src/main.rs", "one");
    top.git("", &["add", "project"]);
    top.git("", &["commit", "-qm", "three"]);
    assert_eq!(of("project"), None);
}

/// Every old form is an error today, and every new one is right.
#[test]
fn the_examples_in_the_changelog() {
    let folder = Folder::new();
    let mut count = 0;
    for part in CHANGELOG.split("\nBefore:\n").skip(1) {
        // The old form can be marked as one: "```kraken old".
        let code = |code: &'static str| code.split_once('\n')?.1.split("```").next();
        let codes: Vec<&str> = part.split("```kraken").skip(1).filter_map(code).collect();
        let [old, new, ..] = codes[..] else { panic!("an old form without a new one: {part}") };
        assert!(part.contains("\nNow:\n"), "{part}");
        folder.write("old.kr", old);
        folder.write("new.kr", new);
        let refused = kraken(&["check", "old.kr"], &folder.0);
        assert_eq!(refused.status.code(), Some(1), "{old}");
        let accepted = kraken(&["check", "new.kr"], &folder.0);
        assert!(accepted.status.success(), "{new}\n{}", String::from_utf8_lossy(&accepted.stderr));
        count += 1;
    }
    assert!(count >= 6, "{count} examples");
}

/// The newest version in the list is the one of this compiler, so nobody forgets the list. `Next` above it has what
/// comes with the version after this one.
#[test]
fn the_changelog_has_this_version() {
    let newest = CHANGELOG.lines().filter_map(|line| line.strip_prefix("## ")).find(|&name| name != "Next");
    assert_eq!(newest.expect("has versions").split(' ').next(), Some(NUMBER));
}
