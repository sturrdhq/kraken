//! Libraries from git, without a network.
//!
//! A script called `git` stands first in `PATH`. It looks at how it was called, refuses everything that shouldn't be
//! possible, and then leads the addresses to repositories in the folder of the test. The real git does the rest.

use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

mod common;
use common::text;

/// This Kraken without the last number, such as `0.4`.
const THIS: &str = concat!(env!("CARGO_PKG_VERSION_MAJOR"), ".", env!("CARGO_PKG_VERSION_MINOR"));

/// A computer for one test: `home`, a project `shop`, the folder `servers` with repositories, and `bin` with the script.
struct Computer(PathBuf);

/// It writes its arguments to `calls`, and changes `https://host/path` into the folder of that repository.
const GIT: &str = r#"#!/bin/sh
top='TOP'
echo "$*" >> "$top/calls"
[ "$GIT_ALLOW_PROTOCOL" = https:ssh ] || { echo "fatal: other protocols are possible" >&2; exit 99; }
[ -z "$GIT_DIR$GIT_INDEX_FILE$GIT_WORK_TREE" ] || { echo "fatal: this is the repository of the user" >&2; exit 99; }
for last; do
  case "$last" in
    https://*|ssh://git@*) [ "$before" = -- ] || { echo "fatal: an address without --" >&2; exit 99; } ;;
    *://*) echo "fatal: another address $last" >&2; exit 99 ;;
  esac
  before="$last"
done
[ -e "$top/no-network" ] && case "$*" in *://*) echo "fatal: unable to access: no network" >&2; exit 128;; esac
n=$#
while [ $n -gt 0 ]; do
  arg="$1"; shift; n=$((n-1))
  case "$arg" in
    https://*) arg="file://$top/servers/${arg#https://}" ;;
    ssh://git@*) arg="file://$top/servers/${arg#ssh://git@}" ;;
  esac
  set -- "$@" "$arg"
done
GIT_ALLOW_PROTOCOL=file exec REAL "$@"
"#;

fn real_git() -> PathBuf {
    let path = env::var_os("PATH").expect("has a path");
    env::split_paths(&path).map(|folder| folder.join("git")).find(|git| git.is_file()).expect("git is installed")
}

impl Computer {
    fn new(dependencies: &str) -> Computer {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let path = env::temp_dir().join(format!("kraken_git_libraries_{}_{count}", std::process::id()));
        for folder in ["home", "servers", "bin"] {
            fs::create_dir_all(path.join(folder)).expect("creates the folder");
        }
        let computer = Computer(path.canonicalize().expect("is there"));
        let script = GIT.replace("TOP", computer.0.to_str().expect("is plain")).replace("REAL", real_git().to_str().expect("is plain"));
        computer.write("bin/git", &script);
        fs::set_permissions(computer.0.join("bin/git"), fs::Permissions::from_mode(0o755)).expect("can run");
        computer.asks(dependencies);
        computer
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().expect("has a parent")).expect("creates the folder");
        fs::write(path, text).expect("writes the file");
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.0.join(name)).unwrap_or_default()
    }

    /// Changes `[dependencies]` of the project.
    fn asks(&self, dependencies: &str) {
        self.write("shop/kraken.toml", &format!("[package]\nname = \"shop\"\nversion = \"0.1.0\"\n\n[dependencies]\n{dependencies}"));
    }

    fn command(&self, program: &str, inside: &str) -> Command {
        let mut command = Command::new(program);
        let path = env::join_paths([self.0.join("bin")].into_iter().chain(env::split_paths(&env::var_os("PATH").expect("a path"))));
        command.current_dir(self.0.join(inside)).env("PATH", path.expect("a path"));
        command.env("HOME", self.0.join("home")).env_remove("XDG_CACHE_HOME").env_remove("XDG_CONFIG_HOME");
        command.env("GIT_CONFIG_NOSYSTEM", "1");
        command
    }

    /// Runs the real git in a repository of a server.
    fn git(&self, repository: &str, args: &str) -> String {
        let mut git = self.command(real_git().to_str().expect("is plain"), &format!("servers/{repository}"));
        for (name, value) in [("NAME", "Ada"), ("EMAIL", "ada@example.com")] {
            git.env(format!("GIT_AUTHOR_{name}"), value).env(format!("GIT_COMMITTER_{name}"), value);
        }
        let output = git.args(args.split_whitespace()).output().expect("starts git");
        assert!(output.status.success(), "git {args}: {}", text(&output.stderr));
        text(&output.stdout).trim().to_string()
    }

    /// Makes a version of a library with these files, and a tag for it. `kraken.toml` can be left out.
    fn publish(&self, address: &str, version: &str, needs: &str, files: &[(&str, &str)]) {
        let folder = self.0.join("servers").join(address);
        if !folder.join(".git").exists() {
            fs::create_dir_all(&folder).expect("creates the folder");
            self.git(address, "init --quiet --initial-branch=main");
        }
        for entry in fs::read_dir(&folder).expect("a folder").flatten().filter(|entry| entry.file_name() != ".git") {
            let path = entry.path();
            let _ = fs::remove_dir_all(&path).or_else(|_| fs::remove_file(&path));
        }
        let name = address.rsplit('/').next().expect("has a name");
        let toml = format!("[package]\nname = \"{name}\"\nversion = \"{version}\"\nkraken = \"{THIS}\"\n\n[dependencies]\n{needs}");
        self.write(&format!("servers/{address}/kraken.toml"), &toml);
        for (path, content) in files {
            self.write(&format!("servers/{address}/{path}"), content);
        }
        self.tag(address, version);
    }

    /// Commits what is there, and lets the tag of this version lead to it.
    fn tag(&self, address: &str, version: &str) {
        self.git(address, "add --all --force");
        self.git(address, "commit --quiet --allow-empty -m new");
        self.git(address, &format!("tag --force v{version}"));
    }

    fn kraken(&self, args: &str) -> Said {
        self.kraken_with(args, |_| ())
    }

    fn kraken_with(&self, args: &str, change: impl Fn(&mut Command)) -> Said {
        let mut command = self.command(env!("CARGO_BIN_EXE_kraken"), "shop");
        command.args(args.split_whitespace());
        change(&mut command);
        Said::of(command.output().expect("starts kraken"))
    }

    fn lock(&self) -> String {
        self.read("shop/kraken.lock")
    }

    /// How often git was started since the last question.
    fn calls(&self) -> usize {
        let calls = self.read("calls").lines().count();
        let _ = fs::remove_file(self.0.join("calls"));
        calls
    }

    /// The folder in the cache with the files of the only library.
    fn cached(&self) -> PathBuf {
        let mut all = fs::read_dir(self.0.join("home/.cache/kraken/libraries")).expect("a folder").flatten().map(|entry| entry.path());
        all.find(|path| path.join(".files").is_file()).expect("a library")
    }

    fn forget_downloads(&self) {
        let _ = fs::remove_dir_all(self.0.join("home/.cache/kraken/libraries"));
    }
}

impl Drop for Computer {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Debug, PartialEq)]
struct Said {
    code: Option<i32>,
    out: String,
    err: String,
}

impl Said {
    fn of(output: Output) -> Said {
        Said { code: output.status.code(), out: text(&output.stdout), err: text(&output.stderr) }
    }

    /// It worked, and printed this. Without lines about downloads.
    #[track_caller]
    fn is(&self, out: &str) {
        let err: Vec<&str> = self.err.lines().filter(|line| !line.starts_with("downloading ")).collect();
        assert_eq!((self.code, self.out.as_str(), err), (Some(0), out, Vec::new()), "{}", self.err);
    }

    /// It failed, and said all of this.
    #[track_caller]
    fn says(&self, parts: &[&str]) {
        assert_eq!(self.code, Some(1), "{self:?}");
        for part in parts {
            assert!(self.err.contains(part), "{part}\n{}", self.err);
        }
        assert!(!self.err.contains("panicked"), "{}", self.err);
    }
}

const MAIN: &str = "import \"colors\"\n\nfn main() { print(colors.red()) }\n";
const COLORS: &str = "colors = { git = \"github.com/ada/colors\", version = \"1.4.0\" }\n";

/// A project with one library that gives the number 14.
fn shop() -> Computer {
    let computer = Computer::new(COLORS);
    computer.write("shop/src/main.kr", MAIN);
    computer.publish("github.com/ada/colors", "1.4.0", "", &[
        ("src/c.kr", "import \"names\"\npub fn red() -> int { return names.one() + 13 }\n"),
        ("src/names/n.kr", "pub fn one() -> int { return 1 }\n"),
        ("LICENSE", "MIT\n"),
        ("README.md", "# Colors\n"),
        ("examples/demo/src/main.kr", "fn main() {}\n"),
        (".gitattributes", "*.kr text eol=crlf\nsrc/names/n.kr export-ignore\nsrc/c.kr filter=bad\n"),
    ]);
    computer
}

#[test]
fn add_and_build() {
    let computer = shop();
    computer.kraken("run").says(&["there is no `kraken.lock`", "run `kraken add`"]);
    assert_eq!(computer.calls(), 0);
    computer.kraken("add").is("added github.com/ada/colors 1.4.0\n");
    let lock = computer.lock();
    let commit = computer.git("github.com/ada/colors", "rev-parse HEAD");
    let start = "# Written by kraken. Keep it in git, and change kraken.toml instead.\nformat = 1\n\n[[library]]\n";
    let start = format!("{start}git = \"github.com/ada/colors\"\nversion = \"1.4.0\"\ncommit = \"{commit}\"\nchecksum = \"sha256:");
    assert!(lock.starts_with(&start) && lock.lines().count() == 8, "{lock}");

    // Only the files that count are on this computer, with the bytes of the commit.
    let folder = computer.cached();
    let list = fs::read_to_string(folder.join(".files")).expect("a list");
    let names: Vec<&str> = list.lines().skip(1).map(|line| line.rsplit(' ').next().expect("a name")).collect();
    assert_eq!(names, ["LICENSE", "kraken.toml", "src/c.kr", "src/names/n.kr"]);
    assert_eq!(fs::read_to_string(folder.join("src/names/n.kr")).expect("is there"), "pub fn one() -> int { return 1 }\n");

    // From now on, git isn't started any more.
    assert!(computer.calls() > 0);
    computer.write("no-network", "");
    computer.kraken("run").is("14\n");
    computer.kraken("run --release").is("14\n");
    computer.kraken("add").is("");
    assert_eq!(computer.kraken("check").code, Some(0));
    assert_eq!((computer.calls(), computer.lock()), (0, lock.clone()));

    // On another computer, the first build downloads the same.
    computer.forget_downloads();
    computer.kraken("run").says(&["could not get github.com/ada/colors 1.4.0: fatal: unable to access: no network"]);
    fs::remove_file(computer.0.join("no-network")).expect("is there");
    let said = computer.kraken("run");
    said.is("14\n");
    assert_eq!(said.err, "downloading github.com/ada/colors 1.4.0\n");
    assert_eq!(computer.lock(), lock);
    // Nothing is left of the download itself.
    let left = fs::read_dir(computer.0.join("home/.cache/kraken/libraries")).expect("a folder").count();
    assert_eq!(left, 2);
}

/// The kinds of `git = ".."` are tested in `src/versions.rs`. Here, git isn't started for any of them.
#[test]
fn addresses_that_git_never_gets() {
    let computer = shop();
    for address in ["--upload-pack=touch x", "ext::sh -c touch% x/a", "file:///tmp/a", "http://github.com/a/b", "github.com/a/../b", "ada:secret@github.com/a"] {
        computer.asks(&format!("colors = {{ git = \"{address}\", version = \"1.4.0\" }}\n"));
        for command in ["add", "build", "check"] {
            computer.kraken(command).says(&["in this address", "github.com/ada/colors"][1..]);
        }
    }
    for (line, message) in [
        ("colors = { git = \"github.com/ada/colors\", version = \"v1.4.0\" }", "`v1.4.0` is not a version"),
        ("colors = { git = \"github.com/ada/colors\", version = \"1.4\" }", "a version has three numbers, such as `1.4.0`"),
        ("colors = { git = \"github.com/ada/colors\", version = \"99999999999999999999.0.0\" }", "is not a version"),
        ("colors = { git = \"github.com/ada/colors\" }", "missing `version` in `colors`"),
        ("colors = { version = \"1.4.0\" }", "missing `git` in `colors`"),
        ("colors = { git = \"github.com/ada/colors\", version = \"1.4.0\", path = \"x\" }", "`colors` can have `path` or `git`, but not both"),
        ("colors = { git = \"github.com/ada/colors\", version = \"1.4.0\", branch = \"x\" }", "unknown key `branch`"),
        ("colors = { git = \"github.com/ada/colors\", version = \"1.4.0\" }\n[dependencies.other]\ngit = 5\nversion = \"1.0.0\"", "`git` must be a string"),
    ] {
        computer.asks(&format!("{line}\n"));
        computer.kraken("add").says(&[message]);
    }
    assert_eq!((computer.calls(), computer.lock()), (0, String::new()));
}

/// Settings of the user that run something, or that change what is read.
#[test]
fn nothing_runs_and_nothing_is_changed() {
    let computer = shop();
    let top = computer.0.to_str().expect("is plain").to_string();
    for hook in ["post-checkout", "reference-transaction", "post-index-change", "pre-auto-gc", "fsmonitor"] {
        for folder in ["hooks", "template/hooks"] {
            computer.write(&format!("{folder}/{hook}"), &format!("#!/bin/sh\ntouch '{top}/it-ran'\n"));
            fs::set_permissions(computer.0.join(folder).join(hook), fs::Permissions::from_mode(0o755)).expect("can run");
        }
    }
    let config = format!(
        "[core]\nhooksPath = {top}/hooks\nautocrlf = true\neol = crlf\nfsmonitor = {top}/hooks/fsmonitor\n[init]\ntemplateDir = {top}/template\n\
         defaultObjectFormat = sha256\n[filter \"bad\"]\nsmudge = touch '{top}/it-ran'; cat\nclean = cat\n[fetch]\nrecurseSubmodules = true\n"
    );
    computer.write("home/.gitconfig", &config);
    // As in a hook of the user: these lead to another repository.
    computer.publish("own.example/mine", "1.0.0", "", &[("src/a.kr", "")]);
    let own = computer.0.join("servers/own.example/mine/.git");
    let state = || computer.git("own.example/mine", "for-each-ref") + &computer.git("own.example/mine", "count-objects -v");
    let before = state();
    let _ = fs::remove_file(computer.0.join("it-ran"));
    let in_hook = |command: &mut Command| {
        command.env("GIT_DIR", &own).env("GIT_INDEX_FILE", own.join("index")).env("GIT_WORK_TREE", &top).env("GIT_NAMESPACE", "x");
    };
    computer.kraken_with("add", in_hook).is("added github.com/ada/colors 1.4.0\n");
    computer.kraken_with("run", in_hook).is("14\n");
    assert_eq!(state(), before);
    assert!(!computer.0.join("it-ran").exists());
    let text = fs::read_to_string(computer.cached().join("src/names/n.kr")).expect("is there");
    assert_eq!(text, "pub fn one() -> int { return 1 }\n");
}

/// The user's own settings can lead an address to another place, but only with https or ssh. This is the real git.
#[test]
fn the_real_git_only_uses_https_and_ssh() {
    let computer = shop();
    let top = computer.0.to_str().expect("is plain").to_string();
    fs::remove_file(computer.0.join("bin/git")).expect("is there");
    for (place, protocol) in [(format!("ext::touch {top}/it-ran #"), "ext"), (format!("{top}/servers/"), "file"), ("http://".to_string(), "http")] {
        computer.write("home/.gitconfig", &format!("[url \"{place}\"]\ninsteadOf = https://\n[protocol]\nallow = always\n"));
        computer.kraken("add").says(&["could not get github.com/ada/colors 1.4.0", &format!("'{protocol}' not allowed")]);
        assert!(!computer.0.join("it-ran").exists());
    }
}

#[test]
fn a_tag_that_moved_or_is_gone() {
    let computer = shop();
    computer.kraken("add").is("added github.com/ada/colors 1.4.0\n");
    let lock = computer.lock();
    let old = computer.git("github.com/ada/colors", "rev-parse HEAD");
    // A branch with the name of the tag, and a commit that no tag leads to.
    computer.git("github.com/ada/colors", "checkout --quiet -b v1.4.0");
    computer.write("servers/github.com/ada/colors/src/c.kr", "pub fn red() -> int { return 666 }\n");
    computer.git("github.com/ada/colors", "commit --quiet -a -m other");
    let new = computer.git("github.com/ada/colors", "rev-parse HEAD");
    computer.forget_downloads();
    computer.kraken("run").is("14\n");

    computer.git("github.com/ada/colors", "tag --force v1.4.0");
    // As long as the files are here, nothing happens.
    computer.kraken("run").is("14\n");
    computer.forget_downloads();
    for command in ["run", "check", "add"] {
        let said = computer.kraken(command);
        said.says(&["is not the same code as before", &old[..12], &new[..12], "ask its author", "delete this version in `kraken.lock`"]);
        assert!(!said.err.contains("kraken add"), "{}", said.err);
        assert_eq!(computer.lock(), lock);
    }
    // Only somebody who deletes the entry by hand accepts it.
    computer.write("shop/kraken.lock", lock.split("\n[[library]]").next().expect("the start"));
    computer.kraken("run").says(&["doesn't have github.com/ada/colors 1.4.0", "run `kraken add`"]);
    computer.kraken("add").is("added github.com/ada/colors 1.4.0\n");
    computer.kraken("run").is("666\n");

    let lock = computer.lock();
    computer.git("github.com/ada/colors", "tag --delete v1.4.0");
    computer.forget_downloads();
    for command in ["run", "add"] {
        computer.kraken(command).says(&["github.com/ada/colors has no version 1.4.0 any more: the tag `v1.4.0` is gone"]);
        assert_eq!(computer.lock(), lock);
    }
}

/// A lock that somebody else wrote can say anything.
#[test]
fn a_lock_with_other_code() {
    let computer = shop();
    computer.publish("github.com/ada/names", "1.0.0", "", &[("src/n.kr", "pub fn red() -> int { return 99 }\n")]);
    computer.asks(&format!("{COLORS}names = {{ git = \"github.com/ada/names\", version = \"1.0.0\" }}\n"));
    computer.kraken("add").is("added github.com/ada/colors 1.4.0\nadded github.com/ada/names 1.0.0\n");
    computer.kraken("run").is("14\n");
    let lock = computer.lock();
    let value = |key: &str, i: usize| lock.lines().filter(|line| line.starts_with(key)).nth(i).expect("is there").to_string();
    let change = |from: &str, to: &str| computer.write("shop/kraken.lock", &lock.replacen(from, to, 1));

    // The checksum of another library that is on this computer.
    change(&value("checksum", 0), &value("checksum", 1));
    computer.kraken("run").says(&["the files of github.com/ada/colors 1.4.0 are not the ones in `kraken.lock`"]);
    // A commit in the same repository that no tag leads to, with its right checksum, as in a fork on GitHub.
    computer.write("servers/github.com/ada/colors/src/c.kr", "pub fn red() -> int { return 666 }\n");
    computer.tag("github.com/ada/colors", "1.4.1");
    computer.asks(&COLORS.replace("1.4.0", "1.4.1"));
    let _ = fs::remove_file(computer.0.join("shop/kraken.lock"));
    let toml = computer.read("servers/github.com/ada/colors/kraken.toml").replace("1.4.0", "1.4.1");
    computer.write("servers/github.com/ada/colors/kraken.toml", &toml);
    computer.tag("github.com/ada/colors", "1.4.1");
    computer.kraken("add").is("added github.com/ada/colors 1.4.1\n");
    computer.kraken("run").is("666\n");
    let evil = computer.lock().replace("1.4.1", "1.4.0");
    computer.asks(COLORS);
    computer.write("shop/kraken.lock", &evil);
    computer.kraken("run").says(&["is not the same code as before"]);
    assert_eq!(computer.lock(), evil);
}
