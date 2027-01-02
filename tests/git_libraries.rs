//! Libraries from git, without a network.
//!
//! A script called `git` stands first in `PATH`. It looks at how it was called, refuses everything that shouldn't be
//! possible, and then leads the addresses to repositories in the folder of the test. The real git does the rest.

use std::env;
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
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
[ "$LC_ALL" = C ] || { echo "fatal: in another language" >&2; exit 99; }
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
    # As on GitHub, upper and lower case don't matter.
    https://*) arg="file://$top/servers/$(printf %s "${arg#https://}" | tr A-Z a-z)" ;;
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

    /// Runs a script in a repository of a server, with the real git.
    fn sh(&self, repository: &str, script: &str) {
        let path = format!("{}:{}", real_git().parent().expect("a folder").display(), env::var("PATH").expect("a path"));
        let mut sh = self.command("sh", &format!("servers/{repository}"));
        let made = sh.env("PATH", path).args(["-c", script]).output().expect("starts sh");
        assert!(made.status.success(), "{}", text(&made.stderr));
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

    /// It worked, and printed all of this.
    #[track_caller]
    fn has(&self, parts: &[&str]) {
        assert_eq!(self.code, Some(0), "{self:?}");
        for part in parts {
            assert!(self.out.contains(part), "{part}\n{}", self.out);
        }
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
    assert!(lock.starts_with(&start) && lock.lines().count() == 9 && lock.ends_with("\"\nuses = []\n"), "{lock}");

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
            computer.kraken(command).says(&["write it as `example.com/ada/colors`"]);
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
        // This one changes what a path means.
        command.env("GIT_ICASE_PATHSPECS", "1");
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
        said.says(&["is not the code in `kraken.lock`", &old[..12], &new[..12], "Either its author moved the tag", "delete this version in `kraken.lock`"]);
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
        computer.kraken(command).says(&["github.com/ada/colors has no version 1.4.0: there is no tag `v1.4.0`"]);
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
    computer.kraken("run").says(&["is not the code in `kraken.lock`"]);
    assert_eq!(computer.lock(), evil);
}

/// Each of these repositories has something wrong in it. If it is about names, nothing reaches the disk. The rest can be
/// in the cache, because it is no problem as long as no program gets that version.
#[test]
fn repositories_that_are_no_library() {
    let computer = shop();
    let refused = |message: &str| {
        computer.kraken("add").says(&[message]);
        let kept = fs::read_dir(computer.0.join("home/.cache/kraken/libraries")).into_iter().flatten().flatten();
        let is_allowed = message.contains("[build]") || ["`folders`", "gone.c", "../"].iter().any(|part| message.contains(part)) || message.contains("needs Kraken");
        assert_eq!(kept.filter(|entry| entry.file_name() != "tags").count(), usize::from(is_allowed), "{message}");
        assert_eq!(computer.lock(), "", "{message}");
        computer.forget_downloads();
    };
    let address = "github.com/ada/colors";
    let folder = computer.0.join("servers").join(address);
    let code = ("src/c.kr", "pub fn red() -> int { return 1 }\n");
    let secret = computer.0.join("secret.txt");
    fs::write(&secret, "SECRET").expect("is written");

    for (from, to) in [("src/x.kr", "../../secret.txt"), ("src/deep", "/etc"), ("src/again.kr", "c.kr"), ("src/deep/.notes", "/etc/passwd")] {
        computer.publish(address, "1.4.0", "", &[code]);
        fs::create_dir_all(folder.join(from).parent().expect("a parent")).expect("a folder");
        std::os::unix::fs::symlink(to, folder.join(from)).expect("a link");
        computer.tag(address, "1.4.0");
        refused(&format!("`{from}` is a link, and a library can't have links"));
    }
    for name in ["kraken.toml", "src"] {
        computer.publish(address, "1.4.0", "", &[code]);
        fs::rename(folder.join(name), folder.join("other")).expect("is renamed");
        std::os::unix::fs::symlink("other", folder.join(name)).expect("a link");
        computer.tag(address, "1.4.0");
        refused(&format!("`{name}` is a link"));
        fs::remove_file(folder.join(name)).expect("is deleted");
        computer.tag(address, "1.4.0");
        refused(if name == "src" { "it has no folder `src`" } else { "it has no `kraken.toml`" });
    }
    for (files, message) in [
        (&[code, ("src/main.kr", "fn main() {}\n")][..], "is a program and not a library"),
        (&[code, ("src/a/main.kr", "fn main() {}\n")], "is a program and not a library"),
        (&[code, ("src/names.kr", ""), ("src/names/n.kr", "")], "can't have both `names` and `names.kr` in `src`"),
        (&[code, ("src/a b.kr", "")], "a library can't have the name `a b.kr`"),
        (&[code, ("src/a\\b.kr", "")], "a library can't have the name `a\\\\b.kr`"),
        (&[code, ("src/a\nb.kr", "")], "a library can't have the name `a\\nb.kr`"),
        (&[code, ("src/a\u{1b}[2J.kr", "")], "a library can't have the name `a\\u{1b}[2J.kr`"),
        (&[code, ("src/x.kr", "extern \"C\" from \"../../stdlib.h\" {}\n")], "the C header \"../../stdlib.h\" can't be a part of a library"),
        (&[code, ("src/x.kr", "version https://git-lfs.github.com/spec/v1\noid sha256:1\nsize 9\n")], "`src/x.kr` is kept in another place (with git-lfs)"),
    ] {
        computer.publish(address, "1.4.0", "", files);
        refused(message);
    }

    // What `kraken.toml` in the tag says.
    for (needs, message) in [
        ("x = { path = \"../x\" }\n", "a library from git can't need a folder, because that is only on the computer of its author"),
        ("x = { git = \"ext::sh/x\", version = \"1.0.0\" }\n", "in this address can't be right"),
        ("[c]\nsources = [\"c/gone.c\"]\n", "the file `github.com/ada/colors 1.4.0/c/gone.c` in `sources` does not exist"),
        ("[c]\ninclude = [\"../other\"]\n", "`../other` in `include` can't be a part of a library"),
        ("[build]\noverflow = \"wrap\"\n", "a library can't have `[build]`"),
    ] {
        computer.publish(address, "1.4.0", needs, &[code]);
        refused(message);
    }
    computer.publish(address, "1.3.0", "", &[code]);
    computer.tag(address, "1.4.0");
    refused("can't be right: its `kraken.toml` says 1.3.0");
    computer.publish(address, "1.4.0", "", &[code]);
    let toml = computer.read(&format!("servers/{address}/kraken.toml"));
    computer.write(&format!("servers/{address}/kraken.toml"), &toml.replace(THIS, "9.0").replace("[dependencies]", "[networks]\nnew = 1\n[dependencies]"));
    computer.tag(address, "1.4.0");
    refused("the library `github.com/ada/colors` needs Kraken 9.0");

    // Things that only git can make: a name with `..`, and a repository inside of this one.
    computer.publish(address, "1.4.0", "", &[code]);
    let blob = computer.git(address, "hash-object -w src/c.kr");
    let commit = computer.git(address, "rev-parse HEAD");
    computer.git(address, &format!("update-index --add --cacheinfo 160000,{commit},src/sub"));
    computer.git(address, "commit --quiet -m sub");
    computer.git(address, "tag --force v1.4.0");
    refused("`src/sub` is another repository (a submodule)");
    // A Mac can't have both of the last ones next to each other, so only git can make them.
    let both = "blob=$(git rev-parse v1.4.0:src/c.kr); toml=$(git rev-parse v1.4.0:kraken.toml); src=$(git rev-parse v1.4.0:src); \
        all=$(printf '100644 blob %s\\tLICENSE.MD\\n100644 blob %s\\tLICENSE.md\\n100644 blob %s\\tkraken.toml\\n040000 tree %s\\tsrc\\n' $blob $blob $toml $src | git mktree); \
        git -c user.name=a -c user.email=a@b.c tag --force v1.4.0 $(git -c user.name=a -c user.email=a@b.c commit-tree -m x $all)";
    computer.publish(address, "1.4.0", "", &[code]);
    computer.sh(address, both);
    refused("a library can't have both `LICENSE.MD` and `LICENSE.md`");
    computer.publish(address, "1.4.0", "", &[code]);
    for (name, message) in [
        ("..", "it has a file with the name `src/.."),
        (".git", "it has a file with the name `src/.git"),
        (".", "it has a file with the name `src/."),
        ("C.kr", "can't have both `C.kr` and `c.kr` in `src`"),
    ] {
        let make = format!(
            "blob={blob}; top=$(printf '100644 blob %s\\tx.kr\\n' $blob | git mktree); in=$(printf '100644 blob %s\\tc.kr\\n040000 tree %s\\t{name}\\n' $blob $top | git mktree); \
             toml=$(git rev-parse v1.4.0:kraken.toml); all=$(printf '100644 blob %s\\tkraken.toml\\n040000 tree %s\\tsrc\\n' $toml $in | git mktree); \
             git -c user.name=a -c user.email=a@b.c tag --force v1.4.0 $(git -c user.name=a -c user.email=a@b.c commit-tree -m x $all)"
        );
        computer.sh(address, &make);
        refused(message);
    }
}

/// Commits that git itself never makes: a `/` in a name, and the same name twice.
#[test]
fn commits_made_by_hand() {
    let computer = shop();
    let address = "github.com/ada/colors";
    let tree = r#"tree() { perl -e 'while (@ARGV) { my ($mode, $name, $id) = splice(@ARGV, 0, 3); print "$mode $name\0", pack("H*", $id) }' "$@" | git hash-object -t tree --literally -w --stdin; }
        toml=$(git rev-parse v1.4.0:kraken.toml); code=$(git rev-parse v1.4.0:src/c.kr); other=$(echo 'pub fn red() -> int { return 666 }' | git hash-object -w --stdin)
        "#;
    let commit = "\ngit tag --force v1.4.0 $(git -c user.name=a -c user.email=a@b.c commit-tree -m x $all)";
    let top = "; all=$(tree 100644 kraken.toml $toml 40000 src $src)";
    for (script, message) in [
        (format!("src=$(tree 100644 c.kr $code 100644 'x\ny/b.kr' $other){top}"), "a library can't have the name `x\\ny`"),
        (format!("src=$(tree 100644 c.kr $code 100644 'C.kr/b.kr' $other){top}"), "a library can't have both `C.kr` and `c.kr`"),
        (format!("src=$(tree 100644 Names/b.kr $code 100644 c.kr $code 100644 names/b.kr $other){top}"), "a library can't have both `Names` and `names`"),
        (format!("src=$(tree 100644 c.kr $code 100644 'c.kr/b.kr' $other){top}"), "a library can't have both `c.kr` and `c.kr`"),
        (format!("src=$(tree 100644 c.kr $code 100644 c.kr $other){top}"), "it has `src/c.kr` twice"),
        ("src=$(tree 100644 c.kr $code); more=$(tree 100644 d.kr $other); all=$(tree 100644 kraken.toml $toml 40000 src $src 40000 src $more)".to_string(), "it has `src` twice"),
        ("src=$(tree 100644 c.kr $code); all=$(tree 100644 kraken.toml $toml 100644 kraken.toml $other 40000 src $src)".to_string(), "github.com/ada/colors 1.4.0 can't be used: it has `kraken.toml` twice"),
    ] {
        computer.publish(address, "1.4.0", "", &[("src/c.kr", "pub fn red() -> int { return 1 }\n")]);
        computer.sh(address, &format!("{tree}{script}{commit}"));
        computer.kraken("add").says(&[message]);
        assert_eq!(computer.lock(), "", "{message}");
    }
}

/// Tags that aren't versions, and tags that lead to something else than a commit.
#[test]
fn tags() {
    let computer = shop();
    let address = "github.com/ada/colors";
    let commit = computer.git(address, "rev-parse HEAD");
    computer.git(address, "tag --delete v1.4.0");
    for tag in ["1.4.0", "v1.4", "v01.4.0", "v1.4.0.0"] {
        computer.git(address, &format!("tag {tag}"));
    }
    computer.git(address, "branch v1.4.0");
    computer.kraken("add").says(&["github.com/ada/colors has no version 1.4.0"]);
    // A tag with a text of its own, and one that leads to that.
    computer.git(address, "tag -a -m first inner");
    computer.git(address, "tag -a -m second v1.4.0 inner");
    computer.kraken("add").is("added github.com/ada/colors 1.4.0\n");
    assert!(computer.lock().contains(&format!("commit = \"{commit}\"")), "{}", computer.lock());
    fs::remove_file(computer.0.join("shop/kraken.lock")).expect("is there");
    computer.git(address, "tag --force v1.4.0 HEAD:src/c.kr");
    computer.kraken("add").says(&["its tag doesn't lead to a commit"]);
}

/// Several libraries that need each other, in several versions.
#[test]
fn which_versions() {
    let computer = Computer::new("a = { git = \"github.com/x/a\", version = \"1.0.0\" }\nb = { git = \"github.com/x/b\", version = \"1.0.0\" }\n");
    computer.publish("github.com/x/d", "0.9.0", "", &[("src/d.kr", "")]);
    let need = |name: &str, version: &str| format!("{name} = {{ git = \"github.com/x/{name}\", version = \"{version}\" }}\n");
    let gives = |name: &str| format!("import \"{name}\"\npub fn n() -> str {{ return f\"({{{name}.n()}})\" }}\n");
    let c = |version: &str| format!("pub struct Kind {{ pub n: int }}\npub fn n() -> str {{ return str(\"c {version}\") }}\n");
    computer.publish("github.com/x/a", "1.0.0", &need("c", "1.2.0"), &[("src/a.kr", &gives("c"))]);
    computer.publish("github.com/x/b", "1.0.0", &need("c", "1.4.0"), &[("src/b.kr", &gives("c"))]);
    computer.publish("github.com/x/c", "1.2.0", &need("d", "1.0.0"), &[("src/c.kr", &c("1.2.0"))]);
    computer.publish("github.com/x/c", "1.4.0", "", &[("src/c.kr", &c("1.4.0"))]);
    computer.publish("github.com/x/c", "2.0.0", "", &[("src/c.kr", &c("2.0.0"))]);
    computer.write("shop/src/main.kr", "import \"a\"\nimport \"b\"\nfn main() { print(a.n(), b.n()) }\n");
    // `d` was only needed by a version of `c` that nobody gets. That version never had a tag.
    let said = computer.kraken("add");
    said.is("added github.com/x/a 1.0.0\nadded github.com/x/b 1.0.0\nadded github.com/x/c 1.4.0\ngithub.com/x/d 1.0.0 has no tag. What it needs doesn't count, so other libraries can be older than with it\n");
    computer.kraken("run").is("(c 1.4.0) (c 1.4.0)\n");
    let lock = computer.lock();
    assert!(lock.contains("version = \"1.2.0\"\ncommit = ") && lock.matches("built = false").count() == 2, "{lock}");
    assert!(lock.ends_with("git = \"github.com/x/d\"\nversion = \"1.0.0\"\nmissing = true\nbuilt = false\n"), "{lock}");
    assert!(computer.calls() > 0);

    // 1.x and 2.x are two libraries, also with the same word in different files.
    computer.publish("github.com/x/b", "1.1.0", &need("c", "2.0.0"), &[("src/b.kr", &gives("c"))]);
    computer.asks(&(need("a", "1.0.0") + &need("b", "1.1.0")));
    computer.kraken("run").says(&["`kraken.lock` doesn't have github.com/x/b 1.1.0", "run `kraken add`"]);
    assert_eq!(computer.calls(), 0, "the lock is wrong, so nothing is downloaded");
    let lock = computer.lock();
    computer.kraken("add").says(&["github.com/x/d has no version 1.0.0, which github.com/x/c 1.2.0 needs: there is no tag `v1.0.0`"]);
    assert_eq!(computer.lock(), lock);
    computer.publish("github.com/x/d", "1.0.0", "", &[("src/d.kr", "")]);
    computer.kraken("add").is(
        "added github.com/x/c 2.0.0\nadded github.com/x/d 1.0.0\n\
         changed github.com/x/b from 1.0.0 to 1.1.0\nchanged github.com/x/c from 1.4.0 to 1.2.0\n",
    );
    computer.kraken("run").is("(c 1.2.0) (c 2.0.0)\n");
}

/// Without a branch, the tags are all that a server shows. A missing one is still only a missing one.
#[test]
fn a_repository_that_has_only_tags() {
    let computer = Computer::new("old = { git = \"github.com/x/old\", version = \"1.0.0\" }\nc = { git = \"github.com/x/c\", version = \"1.2.0\" }\n");
    computer.publish("github.com/x/old", "1.0.0", "c = { git = \"github.com/x/c\", version = \"1.0.0\" }\n", &[("src/o.kr", "import \"c\"\npub fn n() -> int { return c.n() }\n")]);
    computer.publish("github.com/x/c", "1.2.0", "", &[("src/c.kr", "pub fn n() -> int { return 12 }\n")]);
    computer.git("github.com/x/c", "checkout --quiet --detach");
    computer.git("github.com/x/c", "branch -D main");
    computer.git("github.com/x/c", "symbolic-ref HEAD refs/heads/main");
    assert!(!computer.git("github.com/x/c", "ls-remote .").contains("HEAD"));
    computer.write("shop/src/main.kr", "import \"old\"\nfn main() { print(old.n()) }\n");
    let said = computer.kraken("add");
    said.is("added github.com/x/c 1.2.0\nadded github.com/x/old 1.0.0\ngithub.com/x/c 1.0.0 has no tag. What it needs doesn't count, so other libraries can be older than with it\n");
    assert!(computer.lock().contains("version = \"1.0.0\"\nmissing = true\nbuilt = false\n"), "{}", computer.lock());
    computer.kraken("run").is("12\n");
}

/// What a server can do to keep a build busy. The script stands for the server here.
#[test]
fn servers_that_are_no_help() {
    let computer = shop();
    let script = computer.read("bin/git");
    let on_fetch = |what: &str| {
        let script = script.replacen("n=$#\n", &format!("case \"$*\" in *' fetch '*) {what} ;; esac\nn=$#\n"), 1);
        computer.write("bin/git", &script);
    };
    // Colors and cursors in the messages of a server aren't printed, and its text is cut.
    on_fetch("printf 'remote: \\033[2J\\033]0;x\\007 evil\\nfatal: \\033[31mno \\342\\200\\256entry\\n' >&2; exit 128");
    let said = computer.kraken("add");
    said.says(&["could not get github.com/ada/colors 1.4.0: fatal: [31mno entry"]);
    assert!(!said.err.contains(['\u{1b}', '\u{7}', '\u{202e}']), "{:?}", said.err);
    on_fetch("yes 'fatal: no' | head -c 9000000 >&2; exit 128");
    let said = computer.kraken("add");
    said.says(&["could not get github.com/ada/colors 1.4.0: fatal: no"]);
    assert!(said.err.len() < 1000, "{}", said.err.len());

    // A web page with a friendly text and no error. Git finds nothing there, and that isn't the same as a missing tag.
    let page = script.replacen("n=$#\n", "case \"$*\" in *' fetch '*) echo \"fatal: couldn't find remote ref\" >&2; exit 128 ;; *ls-remote*) exit 0 ;; esac\nn=$#\n", 1);
    computer.write("bin/git", &page);
    computer.kraken("add").says(&["github.com/ada/colors 1.4.0: the server shows no repository there, or an empty one"]);
    // The own limits count for both questions together.
    on_fetch("yes | head -c 9000000; sleep 30");
    let _ = computer.calls();
    computer.kraken("add").says(&["it is too large"]);
    assert_eq!(computer.calls(), 2, "`init` and `fetch`");

    on_fetch("echo \"fatal: could not read Username for 'https://github.com': terminal prompts disabled\" >&2; exit 128");
    computer.kraken("add").says(&["nobody can read a repository there without a password (for a private one, write `ssh://git@github.com/ada/colors`)"]);

    // Ctrl-C also stops what git has started, and that is in no terminal that could ask for a password.
    let top = computer.0.display();
    on_fetch(&format!("(sleep 3; touch '{top}/still-there') & (: < /dev/tty) 2> /dev/null && touch '{top}/terminal'; touch '{top}/started'; sleep 30"));
    let mut command = computer.command(env!("CARGO_BIN_EXE_kraken"), "shop");
    let mut child = command.arg("add").stderr(std::process::Stdio::null()).spawn().expect("starts kraken");
    let start = Instant::now();
    while !computer.0.join("started").exists() && start.elapsed() < Duration::from_secs(20) {
        thread::sleep(Duration::from_millis(20));
    }
    let stopped = Command::new("kill").args(["-INT", &child.id().to_string()]).status().expect("starts kill");
    assert!(stopped.success());
    let status = child.wait().expect("ends");
    assert!(std::os::unix::process::ExitStatusExt::signal(&status) == Some(2), "{status}");
    thread::sleep(Duration::from_millis(3500));
    assert!(!computer.0.join("still-there").exists() && !computer.0.join("terminal").exists());
    assert_eq!(computer.lock(), "");
    // Nothing that was left behind is in the way of the next try.
    computer.write("bin/git", &script);
    computer.kraken("add").is("added github.com/ada/colors 1.4.0\n");
    fs::remove_file(computer.0.join("shop/kraken.lock")).expect("is there");
    computer.forget_downloads();

    // Without git, the message says what is missing.
    let without = |command: &mut Command| {
        command.env("PATH", computer.0.join("servers"));
    };
    computer.kraken_with("add", without).says(&["`git` is not installed"]);
}

/// Small downloads that would become very large.
#[test]
fn large_repositories() {
    let computer = shop();
    let address = "github.com/ada/colors";
    let code = ("src/c.kr", "pub fn red() -> int { return 1 }\n");
    // Thirty megabytes of zeros are a few kilobytes in git.
    computer.publish(address, "1.4.0", "", &[code]);
    let large = fs::File::create(computer.0.join("servers").join(address).join("src/large.kr")).expect("a file");
    large.set_len(30_000_000).expect("is large");
    computer.tag(address, "1.4.0");
    computer.kraken("add").says(&["`src` is too large", "2000 files and 20 MB"]);
    // The same in a file that isn't used, or that is in the license.
    computer.publish(address, "1.4.0", "", &[code]);
    let folder = computer.0.join("servers").join(address);
    fs::rename(folder.join("src/c.kr"), folder.join("src/d.kr")).expect("is renamed");
    fs::File::create(folder.join("LICENSE")).expect("a file").set_len(30_000_000).expect("is large");
    computer.tag(address, "1.4.0");
    computer.kraken("add").says(&["it is larger than 20 MB"]);
    computer.publish(address, "1.4.0", "", &[code]);
    let make = "i=0; while [ $i -lt 2100 ]; do echo > src/f$i.kr; i=$((i+1)); done";
    assert!(Command::new("sh").args(["-c", make]).current_dir(&folder).status().expect("starts sh").success());
    computer.tag(address, "1.4.0");
    computer.kraken("add").says(&["`src` is too large"]);

    // Ten folders in each of ten folders and so on are only a few objects, but 10^9 files.
    computer.publish(address, "1.4.0", "", &[code]);
    let make = "blob=$(echo x | git hash-object -w --stdin); tree=$(i=0; while [ $i -lt 10 ]; do printf '100644 blob %s\\tf%s\\n' $blob $i; i=$((i+1)); done | git mktree); \
        for level in 1 2 3 4 5 6 7 8; do tree=$(i=0; while [ $i -lt 10 ]; do printf '040000 tree %s\\tf%s\\n' $tree $i; i=$((i+1)); done | git mktree); done; \
        toml=$(git rev-parse v1.4.0:kraken.toml); all=$(printf '100644 blob %s\\tkraken.toml\\n040000 tree %s\\tsrc\\n' $toml $tree | git mktree); \
        git tag --force v1.4.0 $(git -c user.name=a -c user.email=a@b.c commit-tree -m x $all)";
    computer.sh(address, make);
    let start = Instant::now();
    computer.kraken("add").says(&["is too large"]);
    assert!(start.elapsed() < Duration::from_secs(30), "{:?}", start.elapsed());
    assert_eq!(computer.lock(), "");
}

#[test]
fn a_lock_that_does_not_fit() {
    let computer = shop();
    computer.kraken("add").is("added github.com/ada/colors 1.4.0\n");
    let lock = computer.lock();
    let (start, library) = lock.split_once("\n[[library]]").expect("one library");
    let library = format!("\n[[library]]{library}");
    let other = library.replace("ada/colors", "ada/other");
    for (text, message) in [
        (format!("{start}\n<<<<<<< HEAD{library}=======\n>>>>>>> other\n"), "this is a conflict of git"),
        (format!("{start}{library}{library}"), "this version is in the file twice"),
        (format!("{start}{library}{other}"), "nothing needs github.com/ada/other 1.4.0"),
        (start.to_string(), "doesn't have github.com/ada/colors 1.4.0"),
        (lock.replace("1.4.0", "1.5.0"), "doesn't have github.com/ada/colors 1.4.0"),
        (lock.replace("github.com/ada", "ssh://git@github.com/ada"), "`kraken.lock` has another address for github.com/ada/colors"),
        (format!("{lock}built = false\n"), "this line doesn't belong here"),
        (format!("{}built = false\n", lock.replace("uses = []\n", "")), "is used in this program, but `kraken.lock` says something else"),
        (lock.replace("uses = []\n", "missing = true\nuses = []\n"), "github.com/ada/colors has no version 1.4.0"),
        (lock.replace("format = 1", "format = 2"), "this file was made by a newer Kraken"),
        (String::new(), "this has to be `format = 1`"),
    ] {
        computer.write("shop/kraken.lock", &text);
        computer.kraken("run").says(&[message]);
        assert_eq!(computer.lock(), text, "a build never writes it");
    }
    // The place in a lock isn't asked if no `kraken.toml` names it.
    computer.forget_downloads();
    let _ = computer.calls();
    computer.write("shop/kraken.lock", &lock.replace("github.com/ada", "ssh://eve@github.com/ada"));
    computer.kraken("run").says(&["`kraken.lock` has another address for github.com/ada/colors"]);
    assert_eq!(computer.calls(), 0);
    // Windows line ends work, and a lock that was deleted comes back the same.
    computer.write("shop/kraken.lock", &lock.replace('\n', "\r\n"));
    computer.kraken("run").is("14\n");
    fs::remove_file(computer.0.join("shop/kraken.lock")).expect("is there");
    computer.kraken("add").is("added github.com/ada/colors 1.4.0\n");
    assert_eq!(computer.lock(), lock);
    // Without the library, its entry goes too.
    computer.asks("");
    computer.kraken("add").is("removed github.com/ada/colors 1.4.0\n");
    assert_eq!(computer.lock(), start);
}

#[test]
fn files_in_the_cache_that_changed() {
    let computer = shop();
    computer.kraken("add").is("added github.com/ada/colors 1.4.0\n");
    let _ = computer.calls();
    let folder = computer.cached();
    let path = folder.join("src/names/n.kr");
    let text = fs::read_to_string(&path).expect("is there");
    fs::remove_file(&path).expect("is deleted");
    computer.kraken("run").says(&["`src/names/n.kr` can't be read in", folder.to_str().expect("is plain"), "delete this folder"]);
    fs::write(&path, text.replace('1', "2")).expect("is written");
    computer.kraken("run").says(&["`src/names/n.kr` was changed in"]);
    fs::write(&path, &text).expect("is written");
    // What the Finder and vim leave behind if somebody only looks at a file.
    fs::write(folder.join(".DS_Store"), "x").expect("is written");
    fs::write(folder.join("src/names/.n.kr.swp"), "x").expect("is written");
    computer.kraken("run").is("14\n");
    fs::write(folder.join("src/names/more.kr"), "").expect("is written");
    computer.kraken("run").says(&["`src/names/more.kr` was added in"]);
    assert_eq!(computer.calls(), 0);
    fs::remove_dir_all(&folder).expect("is deleted");
    computer.kraken("run").is("14\n");
    assert!(computer.calls() > 0);
}

/// Five builds on a new computer download the same library at the same time.
#[test]
fn several_builds_at_once() {
    let computer = shop();
    computer.kraken("add").is("added github.com/ada/colors 1.4.0\n");
    computer.forget_downloads();
    thread::scope(|scope| {
        for _ in 0..5 {
            scope.spawn(|| assert_eq!(computer.kraken("check").code, Some(0)));
        }
    });
    let left = fs::read_dir(computer.0.join("home/.cache/kraken/libraries")).expect("a folder").count();
    assert_eq!(left, 2);
    // The disk is full, or the folder can't be written: nothing changes.
    computer.forget_downloads();
    let lock = computer.lock();
    let cache = computer.0.join("home/.cache/kraken/libraries");
    fs::write(&cache, "").expect("is written");
    computer.kraken("add").says(&["could not create"]);
    assert_eq!(computer.lock(), lock);
}

/// A library that needs hundreds of others stops before they are downloaded.
#[test]
fn too_many_libraries() {
    let computer = shop();
    let needs: String = (0..501).map(|i| format!("l{i} = {{ git = \"example.com/x/l{i}\", version = \"1.0.0\" }}\n")).collect();
    computer.publish("github.com/ada/colors", "1.4.0", &needs, &[("src/c.kr", "pub fn red() -> int { return 1 }\n")]);
    computer.kraken("add").says(&["this program needs more than 500 versions of libraries"]);
    assert!(computer.calls() < 20);
    assert_eq!(computer.lock(), "");
}

/// Libraries that need each other, and addresses that only differ in capitals or `ssh://`.
#[test]
fn circles_and_spellings() {
    let computer = Computer::new("a = { git = \"github.com/x/a\", version = \"1.0.0\" }\n");
    computer.write("shop/src/main.kr", "import \"a\"\nfn main() { print(a.n()) }\n");
    computer.publish("github.com/x/a", "1.0.0", "b = { git = \"github.com/X/B\", version = \"1.0.0\" }\n", &[
        ("src/a.kr", "import \"b\"\npub fn n() -> int { return b.n() + 1 }\n"),
        ("src/low/l.kr", "pub fn n() -> int { return 5 }\n"),
    ]);
    computer.publish("github.com/x/b", "1.0.0", "a = { git = \"ssh://git@github.com/x/a\", version = \"1.0.0\" }\n", &[
        ("src/b.kr", "import \"a/low\"\npub fn n() -> int { return low.n() }\n"),
    ]);
    // On this server, `X/B` and `x/b` are the same, as on github.com.
    computer.kraken("add").is("added github.com/x/a 1.0.0\nadded github.com/x/b 1.0.0\n");
    computer.kraken("run").is("6\n");
    // `kraken.toml` says https for `a`, so nobody else decides that.
    assert!(computer.lock().contains("git = \"github.com/x/a\"") && !computer.lock().contains("ssh://"), "{}", computer.lock());
    computer.asks("a = { git = \"gitlab.com/x/a\", version = \"1.0.0\" }\nb = { git = \"gitlab.com/X/a\", version = \"1.0.0\" }\n");
    computer.kraken("add").says(&["`gitlab.com/X/a` and `gitlab.com/x/a` only differ in capitals"]);
}

/// A library in a folder can need one from git. The lock belongs to the program.
#[test]
fn from_a_folder_to_git() {
    let computer = shop();
    computer.write("paint/kraken.toml", &format!("[package]\nname = \"paint\"\nversion = \"1.0.0\"\nkraken = \"{THIS}\"\n[dependencies]\n{COLORS}"));
    computer.write("paint/src/p.kr", "import \"colors\"\npub fn two() -> int { return colors.red() * 2 }\n");
    computer.asks("paint = { path = \"../paint\" }\n");
    computer.write("shop/src/main.kr", "import \"paint\"\nfn main() { print(paint.two()) }\n");
    computer.kraken("run").says(&["there is no `kraken.lock`"]);
    computer.kraken("add").is("added github.com/ada/colors 1.4.0\n");
    computer.kraken("run").is("28\n");
    assert!(!computer.0.join("paint/kraken.lock").exists());
}

/// Sends these messages to the server for editors, and returns everything that it answers.
fn editor(computer: &Computer, messages: &[String]) -> String {
    let mut command = computer.command(env!("CARGO_BIN_EXE_kraken"), "shop");
    command.arg("lsp").stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped());
    let mut server = command.spawn().expect("starts the server");
    let start = r#"{"id":1,"method":"initialize","params":{}}"#.to_string();
    let end = [r#"{"id":99,"method":"shutdown"}"#.to_string(), r#"{"method":"exit"}"#.to_string()];
    let mut input = server.stdin.take().expect("a pipe");
    for message in [start].iter().chain(messages).chain(&end) {
        write!(input, "Content-Length: {}\r\n\r\n{message}", message.len()).expect("is sent");
    }
    text(&server.wait_with_output().expect("ends").stdout)
}

fn opened(path: &std::path::Path, text: &str) -> String {
    let text = text.replace('"', "\\\"").replace('\n', "\\n");
    format!(r#"{{"method":"textDocument/didOpen","params":{{"textDocument":{{"uri":"file://{}","text":"{text}"}}}}}}"#, path.display())
}

/// The editor shows libraries, but it never downloads one and never changes a downloaded file.
#[test]
fn in_the_editor() {
    let computer = shop();
    computer.kraken("add").is("added github.com/ada/colors 1.4.0\n");
    let _ = computer.calls();
    let main = computer.0.join("shop/src/main.kr");
    let file = computer.cached().join("src/c.kr");
    let ask = |id: usize, method: &str, path: &std::path::Path, line: usize, character: usize, more: &str| {
        let uri = path.display();
        format!(r#"{{"id":{id},"method":"textDocument/{method}","params":{{"textDocument":{{"uri":"file://{uri}"}},"position":{{"line":{line},"character":{character}}}{more}}}}}"#)
    };
    // `red` leads to the file in the cache.
    let said = editor(&computer, &[opened(&main, MAIN), ask(2, "definition", &main, 2, 27, "")]);
    assert!(said.contains(&format!("file://{}", file.display())), "{said}");
    assert!(!said.contains("\"severity\""), "{said}");

    // There, a mistake isn't shown, and nothing is renamed or formatted.
    let wrong = "import \"names\"\npub fn red()   -> int { return true }\n";
    let said = editor(&computer, &[
        opened(&file, wrong),
        ask(2, "rename", &file, 1, 8, r#","newName":"blue""#),
        ask(3, "formatting", &file, 0, 0, ""),
    ]);
    assert!(!said.contains("type mismatch") && !said.contains("newText"), "{said}");
    // The same mistake in a file of the project is one.
    let said = editor(&computer, &[opened(&main, "fn main() { let x: int = true }\n")]);
    assert!(said.contains("type mismatch"), "{said}");
    // Also from the program, the name of a library stays.
    let said = editor(&computer, &[opened(&main, MAIN), ask(2, "rename", &main, 2, 27, r#","newName":"blue""#)]);
    assert!(!said.contains("newText"), "{said}");

    let said = computer.kraken("doctor");
    assert!(said.out.contains("libraries: 1 from git, 1 MB in "), "{}", said.out);

    computer.forget_downloads();
    let wrong = "import \"colors\"\n\nfn main() {print(colors.red())}\n";
    computer.write("shop/src/main.kr", wrong);
    assert_eq!((computer.kraken("fmt").code, computer.kraken("doctor").code), (Some(0), Some(0)));
    assert_eq!((computer.read("shop/src/main.kr"), computer.calls()), (MAIN.to_string(), 0));
    let said = editor(&computer, &[opened(&main, MAIN)]);
    assert!(said.contains("github.com/ada/colors 1.4.0 is not on this computer yet. `kraken build` downloads it"), "{said}");
    assert_eq!(computer.calls(), 0);
}

/// A server with several versions of two libraries: `colors` needs `names` from 1.2.0 on.
fn several_versions() -> Computer {
    let computer = Computer::new("");
    computer.write("shop/kraken.toml", "# My shop\n[package]\nname = \"shop\" # ours\nversion = \"0.1.0\"\n");
    let names = |text: &str| format!("pub fn all() -> str {{ return str(\"{text}\") }}\n");
    for version in ["0.9.0", "1.0.0", "1.1.0", "2.0.0-beta.1"] {
        computer.publish("github.com/ada/names", version, "", &[("src/n.kr", &names(version))]);
    }
    let needs = "names = { git = \"github.com/ada/names\", version = \"1.0.0\" }\n";
    let colors = "import \"names\"\npub fn red() -> str { return names.all() }\n";
    computer.publish("github.com/ada/colors", "1.0.0", "", &[("src/c.kr", "pub fn red() -> str { return str(\"old\") }\n")]);
    computer.publish("github.com/ada/colors", "1.2.0", needs, &[("src/c.kr", colors)]);
    computer.publish("github.com/ada/colors", "2.0.0", needs, &[("src/c.kr", colors)]);
    computer.git("github.com/ada/colors", "tag vnext");
    computer.write("shop/src/main.kr", "import \"colors\"\nfn main() { print(colors.red()) }\n");
    computer
}

const SHOP: &str = "# My shop\n[package]\nname = \"shop\" # ours\nversion = \"0.1.0\"\n";

#[test]
fn add_update_and_remove() {
    let computer = several_versions();
    let toml = || computer.read("shop/kraken.toml");
    // The newest finished version, with its own name.
    computer.kraken("add https://github.com/Ada/Colors.git").is("added github.com/ada/colors 2.0.0\nadded github.com/ada/names 1.0.0\n`import \"colors\"` leads to it\n");
    assert_eq!(toml(), format!("{SHOP}\n[dependencies]\ncolors = {{ git = \"github.com/Ada/Colors\", version = \"2.0.0\" }}\n"));
    computer.kraken("run").is("1.0.0\n");
    computer.publish("github.com/ada/names", "2.0.0", "", &[("src/n.kr", "")]);
    computer.kraken("update").is("github.com/ada/names 1.0.0: 1.1.0 is there. `kraken add github.com/ada/names@1.1.0` takes it\n");
    computer.kraken("remove colors").is("removed github.com/ada/colors 2.0.0\nremoved github.com/ada/names 1.0.0\n");
    assert_eq!(toml(), format!("{SHOP}\n[dependencies]\n"));

    // A version, with and without the `v` of its tag, and another word.
    computer.kraken("add github.com/ada/colors@v1.0.0 --as paint").is("added github.com/ada/colors 1.0.0\n`import \"paint\"` leads to it\n");
    computer.write("shop/src/main.kr", "import \"paint\"\nfn main() { print(paint.red()) }\n");
    computer.kraken("run").is("old\n");
    computer.kraken("update").is(
        "paint 1.0.0: 1.2.0 is there. `kraken update paint` takes it\npaint 1.0.0: 2.0.0 is there, with changes that can break this program. `kraken add github.com/ada/colors@2.0.0` takes it\n",
    );
    computer.kraken("update paint").is("added github.com/ada/names 1.0.0\nchanged github.com/ada/colors from 1.0.0 to 1.2.0\n");
    computer.kraken("run").is("1.0.0\n");
    computer.kraken("update paint").is("paint 1.2.0 is the newest version\n");
    // One more line for the library behind it raises that one.
    computer.kraken("add github.com/ada/names@1.1.0").is("changed github.com/ada/names from 1.0.0 to 1.1.0\n`import \"names\"` leads to it\n");
    computer.kraken("run").is("1.1.0\n");
    computer.kraken("remove names").is("removed names\nchanged github.com/ada/names from 1.1.0 to 1.0.0\n");
    // Another line of versions is another library, but only if somebody asks for it.
    computer.kraken("add github.com/ada/colors --as=colors").says(&["this library is there already: `paint` is github.com/ada/colors 1.2.0"]);
    computer.kraken("add github.com/ada/colors@2.0.0 --as=colors").is("added github.com/ada/colors 2.0.0\n`import \"colors\"` leads to it\n");
    computer.kraken("update").is("github.com/ada/names 1.0.0: 1.1.0 is there. `kraken add github.com/ada/names@1.1.0` takes it\n");

    // Another version of the same library: the one in the same line changes, or the only one.
    computer.kraken("add github.com/ada/colors@1.0.0").is("changed github.com/ada/colors from 1.2.0 to 1.0.0\n");
    computer.kraken("run").is("old\n");
    computer.kraken("add github.com/ada/colors@1.0.0").says(&["this library is there already: `paint` is github.com/ada/colors 1.0.0"]);
    computer.kraken("remove colors").is("removed github.com/ada/colors 2.0.0\nremoved github.com/ada/names 1.0.0\n");
    computer.kraken("add github.com/ada/colors@2.0.0").is("added github.com/ada/colors 2.0.0\nadded github.com/ada/names 1.0.0\nremoved github.com/ada/colors 1.0.0\n");
    assert_eq!(toml(), format!("{SHOP}\n[dependencies]\npaint = {{ git = \"github.com/ada/colors\", version = \"2.0.0\" }}\n"));
    computer.kraken("run").is("1.0.0\n");
}

/// After an error, both files are as before.
#[test]
fn add_that_does_not_work() {
    let computer = several_versions();
    computer.kraken("add github.com/ada/colors@1.0.0").is("added github.com/ada/colors 1.0.0\n`import \"colors\"` leads to it\n");
    computer.write("shop/src/tools/t.kr", "");
    computer.write("paint/kraken.toml", &format!("[package]\nname = \"paint\"\nversion = \"1.0.0\"\nkraken = \"{THIS}\"\n"));
    computer.write("paint/src/p.kr", "");
    computer.publish("github.com/ada/bad", "1.0.0", "", &[("src/b.kr", "extern \"C\" from \"../x.h\" {}\n")]);
    computer.publish("github.com/ada/worse", "1.0.0", "gone = { git = \"github.com/ada/names\", version = \"7.0.0\" }\n", &[("src/b.kr", "")]);
    computer.publish("github.com/ada/early", "1.0.0-rc.1", "", &[("src/b.kr", "")]);
    computer.publish("github.com/ada/tools", "1.0.0", "", &[("src/b.kr", "")]);
    let empty = computer.0.join("servers/github.com/ada/empty");
    fs::create_dir_all(&empty).expect("a folder");
    computer.git("github.com/ada/empty", "init --quiet");
    computer.publish("github.com/ada/none", "1.0.0", "", &[("src/b.kr", "")]);
    computer.git("github.com/ada/none", "tag --delete v1.0.0");
    for (folder, name) in [("std", "std"), ("word", "fn"), ("src/inner", "inner")] {
        computer.write(&format!("shop/{folder}/kraken.toml"), &format!("[package]\nname = \"{name}\"\nversion = \"1.0.0\"\nkraken = \"{THIS}\"\n"));
        computer.write(&format!("shop/{folder}/src/c.kr"), "pub fn n() -> int { return 1 }\n");
    }
    computer.publish("github.com/ada/next", "1.0.0", "", &[("src/b.kr", "")]);
    let next = computer.read("servers/github.com/ada/next/kraken.toml").replace(THIS, "9.0");
    computer.write("servers/github.com/ada/next/kraken.toml", &next);
    computer.tag("github.com/ada/next", "1.0.0");
    computer.write("next/kraken.toml", &next);
    let (toml, lock) = (computer.read("shop/kraken.toml"), computer.lock());
    for (args, message) in [
        ("add colors", "this address has no path, write it as `example.com/ada/colors`"),
        ("add http://github.com/ada/names", "write it as `example.com/ada/colors`"),
        ("add github.com/ada/names@latest", "`latest` is not a version"),
        ("add github.com/ada/names@1.0", "`1.0` is not a version"),
        ("add github.com/ada/names@5.0.0", "github.com/ada/names has no version 5.0.0"),
        ("add github.com/ada/empty", "could not get github.com/ada/empty: the server shows no repository there, or an empty one"),
        ("add github.com/ada/none", "github.com/ada/none has no versions. A version is a tag such as `v1.4.0`"),
        ("add github.com/ada/early", "write `github.com/ada/early@1.0.0-rc.1`"),
        ("add github.com/ada/colors", "this library is there already: `colors` is github.com/ada/colors 1.0.0"),
        ("add ssh://git@github.com/ada/colors", "this library is there already: `colors` is github.com/ada/colors 1.0.0"),
        ("add github.com/ada/colors@1.0.0", "run `kraken update colors`. For another one, write it behind an `@`, as in `github.com/ada/colors@1.4.0`"),
        ("add github.com/ada/names --as colors", "another library is called `colors` there"),
        ("add github.com/ada/names --as Colors", "another library is called `colors` there"),
        ("add github.com/ada/tools", "the name `tools` is taken by `src/tools`"),
        ("add github.com/ada/names --as main", "a library can't be called `main`"),
        ("add github.com/ada/names --as fn", "`fn`"),
        ("add github.com/ada/names --as a/b", "a/b"),
        ("add github.com/ada/bad", "the C header \"../x.h\" can't be a part of a library"),
        ("add github.com/ada/worse", "github.com/ada/names has no version 7.0.0, which github.com/ada/worse 1.0.0 needs"),
        ("add github.com/ada/next", "the library `github.com/ada/next` needs Kraken 9.0"),
        ("add ../next", "the library `../next` needs Kraken 9.0"),
        ("add ./std", "give it another name here: `kraken add ./std --as my_std`"),
        ("add ./word", "give it another name here: `kraken add ./word --as my_fn`"),
        ("add ./src/inner", "the library `inner` can't be inside of `src`"),
        ("add ./src/inner --as x", "the library `x` can't be inside of `src`"),
        ("add ../nothing", "`../nothing` can't be reached from this project"),
        ("add ../servers", "kraken.toml"),
        ("add .", "`.` is this project itself"),
        ("add ../shop/", "`../shop/` is this project itself"),
        ("add ./src", "kraken.toml"),
        ("add github.com/ada/names github.com/ada/bad", "usage: kraken add"),
        ("add --as x", "usage: kraken add"),
        ("add github.com/ada/names --us x", "unknown option `--us`"),
        ("remove", "usage: kraken remove"),
        ("remove paint", "no library is called `paint` in `kraken.toml`"),
        ("remove colors paint", "there are `colors`"),
        ("update paint", "no library is called `paint` in `kraken.toml`"),
    ] {
        computer.kraken(args).says(&[message]);
        assert_eq!((computer.read("shop/kraken.toml"), computer.lock()), (toml.clone(), lock.clone()), "{args}");
    }
    // Somebody else changes the file while git is still busy.
    let script = computer.read("bin/git");
    let writes = format!("n=$#\ncase \"$*\" in *' fetch '*) echo '# new' >> '{}' ;; esac\n", computer.0.join("shop/kraken.toml").display());
    computer.write("bin/git", &script.replacen("n=$#\n", &writes, 1));
    computer.forget_downloads();
    computer.kraken("update colors").says(&["`kraken.toml` was changed in the meantime", "run the command again"]);
    assert_eq!(computer.lock(), lock);
    computer.write("bin/git", &script);
    computer.write("shop/kraken.toml", &toml);
    // After a merge that didn't work, every command says so.
    computer.write("shop/kraken.lock", &format!("<<<<<<< HEAD\n{lock}"));
    for args in ["update", "update colors", "add github.com/ada/names", "remove colors"] {
        computer.kraken(args).says(&["kraken.lock:1:1"]);
        assert_eq!(computer.read("shop/kraken.toml"), toml, "{args}");
    }
    // The lock can't be written, so `kraken.toml` isn't changed either.
    let shop = computer.0.join("shop");
    fs::remove_file(shop.join("kraken.lock")).expect("is there");
    fs::create_dir(shop.join("kraken.lock")).expect("a folder");
    computer.kraken("add github.com/ada/names").says(&["kraken.lock"]);
    assert_eq!(computer.read("shop/kraken.toml"), toml);
    fs::remove_dir(shop.join("kraken.lock")).expect("is there");

    // Written in a way that has no line for each library.
    let inline = "dependencies = { colors = { git = \"github.com/ada/colors\", version = \"1.0.0\" } }\n";
    computer.write("shop/kraken.toml", &format!("{inline}{SHOP}"));
    let with_names = inline.replace(" } }", " }, names = { git = \"github.com/ada/names\", version = \"1.1.0\" } }");
    computer.kraken("add github.com/ada/names").is("added github.com/ada/colors 1.0.0\nadded github.com/ada/names 1.1.0\n`import \"names\"` leads to it\n");
    assert_eq!(computer.read("shop/kraken.toml"), format!("{with_names}{SHOP}"));
    computer.kraken("remove names").is("removed github.com/ada/names 1.1.0\n");
    assert_eq!(computer.read("shop/kraken.toml"), format!("{inline}{SHOP}"));
    let mixed = "dependencies = { colors.git = \"github.com/ada/colors\", x.path = \"../paint\", colors.version = \"1.0.0\" }\n";
    computer.write("shop/kraken.toml", &format!("{mixed}{SHOP}"));
    computer.kraken("remove colors").says(&["is written in a way that this command can't change", "remove the line by hand"]);
    assert_eq!(computer.read("shop/kraken.toml"), format!("{mixed}{SHOP}"));
    computer.write("shop/kraken.toml", &format!("{inline}{SHOP}"));
    computer.kraken("update colors").is("added github.com/ada/names 1.0.0\nchanged github.com/ada/colors from 1.0.0 to 1.2.0\n");
    assert_eq!(computer.read("shop/kraken.toml"), format!("{inline}{SHOP}").replace("1.0.0", "1.2.0"));
}

/// Somebody with an early version hears of the next one, others don't.
#[test]
fn early_versions() {
    let computer = Computer::new("");
    computer.write("shop/src/main.kr", "fn main() {}\n");
    let publish = |version: &str| computer.publish("github.com/ada/early", version, "", &[("src/e.kr", "")]);
    publish("1.0.0-beta.1");
    computer.kraken("add github.com/ada/early@1.0.0-beta.1").is("added github.com/ada/early 1.0.0-beta.1\n`import \"early\"` leads to it\n");
    computer.kraken("update").is("every library has its newest version\n");
    publish("1.0.0-beta.2");
    publish("1.1.0-beta.1");
    computer.kraken("update").is("early 1.0.0-beta.1: 1.0.0-beta.2 is there. `kraken update early` takes it\n");
    computer.kraken("update early").is("changed github.com/ada/early from 1.0.0-beta.1 to 1.0.0-beta.2\n");
    computer.kraken("update early").is("early 1.0.0-beta.2 is the newest version\n");
    publish("1.0.0");
    computer.kraken("update early").is("changed github.com/ada/early from 1.0.0-beta.2 to 1.0.0\n");
    computer.kraken("update").is("every library has its newest version\n");
}

/// Eight terminals at once. Whoever is too late hears of it, and no file is damaged.
#[test]
fn several_adds_at_once() {
    let computer = Computer::new("");
    computer.write("shop/src/main.kr", "fn main() {}\n");
    let computer = &computer;
    let names: Vec<String> = ('a'..='h').map(|name| format!("lib_{name}")).collect();
    for name in &names {
        computer.write(&format!("{name}/kraken.toml"), &format!("[package]\nname = \"{name}\"\nversion = \"1.0.0\"\nkraken = \"{THIS}\"\n"));
        computer.write(&format!("{name}/src/c.kr"), "");
    }
    thread::scope(|scope| {
        for name in &names {
            scope.spawn(move || {
                let said = computer.kraken(&format!("add ../{name}"));
                assert!(said.code == Some(0) || said.err.contains("was changed in the meantime"), "{}", said.err);
            });
        }
    });
    for name in &names {
        let said = computer.kraken(&format!("add ../{name}"));
        assert!(said.code == Some(0) || said.err.contains("is there already"), "{}", said.err);
    }
    let toml = computer.read("shop/kraken.toml");
    assert_eq!(toml.matches("path = ").count(), 8, "{toml}");
}

/// Folders are written from the folder of the project, also if the command runs somewhere else.
#[test]
fn add_a_folder() {
    let computer = Computer::new("");
    computer.write("shop/src/main.kr", "import \"paint\"\nfn main() { print(paint.two()) }\n");
    computer.write("libs/paint/kraken.toml", &format!("[package]\nname = \"paint\"\nversion = \"1.0.0\"\nkraken = \"{THIS}\"\n"));
    computer.write("libs/paint/src/p.kr", "pub fn two() -> int { return 2 }\n");
    let toml = computer.read("shop/kraken.toml");
    let expected = format!("{toml}paint = {{ path = \"../libs/paint\" }}\n");
    for (folder, path) in [("shop", "../libs/paint"), ("shop/src", "../../libs/paint/"), ("shop", "../shop/./../libs/paint")] {
        computer.write("shop/kraken.toml", &toml);
        let mut command = computer.command(env!("CARGO_BIN_EXE_kraken"), folder);
        Said::of(command.args(["add", path]).output().expect("starts kraken")).is("`import \"paint\"` leads to it\n");
        assert_eq!(computer.read("shop/kraken.toml"), expected);
    }
    // A `-` in the name of a library is a `_` in programs.
    computer.write("libs/dash/kraken.toml", &format!("[package]\nname = \"my-dash\"\nversion = \"1.0.0\"\nkraken = \"{THIS}\"\n"));
    computer.write("libs/dash/src/d.kr", "");
    computer.kraken("add ../libs/dash").is("`import \"my_dash\"` leads to it\n");
    assert_eq!(computer.read("shop/kraken.toml"), format!("{expected}my_dash = {{ path = \"../libs/dash\" }}\n"));
    computer.kraken("remove my_dash").is("removed my_dash\n");
    let full = computer.0.join("libs/paint").display().to_string();
    computer.kraken(&format!("add {full}")).says(&["`paint` is there already"]);
    computer.kraken("run").is("2\n");
    assert!(!computer.0.join("shop/kraken.lock").exists());
    computer.kraken("update").is("every library has its newest version\n");
    computer.kraken("update paint").says(&["`paint` is a folder, so there are no other versions"]);
    computer.kraken("remove paint paint").is("removed paint\n");
    assert_eq!((computer.read("shop/kraken.toml"), computer.calls()), (toml, 0));
    let mut command = computer.command(env!("CARGO_BIN_EXE_kraken"), "libs");
    Said::of(command.args(["add", "./paint"]).output().expect("starts kraken")).says(&["error: no `kraken.toml` was found in this folder"]);
}

/// `names` reads a file from 1.1.0 on, and an environment variable from 1.2.0 on. `colors` uses it, and has code of its
/// own for the network from 1.1.0 on.
fn libraries_that_reach_things() -> Computer {
    let computer = Computer::new("");
    computer.write("shop/kraken.toml", SHOP);
    computer.write("shop/src/main.kr", "import \"colors\"\nfn main() { print(colors.red()) }\ntest \"red\" { assert(colors.red() == 1) }\n");
    let names = |more: &str| format!("pub fn one() -> int {{\n{more}    return 1\n}}\n");
    let file = "    if fs.exists(\"/none\") { return 2 }\n";
    let env = format!("{file}    if os.env(\"NONE_OF_THESE\") != none {{ return 3 }}\n");
    computer.publish("github.com/ada/names", "1.0.0", "", &[("src/n.kr", &names(""))]);
    computer.publish("github.com/ada/names", "1.1.0", "", &[("src/n.kr", &format!("import \"std/fs\"\n{}", names(file)))]);
    computer.publish("github.com/ada/names", "1.2.0", "", &[("src/n.kr", &format!("import \"std/fs\"\nimport \"std/os\"\n{}", names(&env)))]);
    let needs = |version: &str| format!("names = {{ git = \"github.com/ada/names\", version = \"{version}\" }}\n");
    let colors = "import \"names\"\npub fn red() -> int { return names.one() }\n";
    // Tests of the library don't run in a program that uses it.
    let tests = "import \"std/exec\"\ntest \"x\" { let done = exec.run(\"true\", [], 1000) else { return } }\n";
    let net = "import \"std/net\"\npub fn send() -> bool {\n    let stream = net.TcpStream.connect(\"127.0.0.1\", 1, 1000) else { return false }\n    return true\n}\n";
    computer.publish("github.com/ada/colors", "1.0.0", &needs("1.0.0"), &[("src/c.kr", colors), ("src/t.kr", tests)]);
    computer.publish("github.com/ada/colors", "1.1.0", &needs("1.1.0"), &[("src/c.kr", colors), ("src/web/w.kr", net)]);
    computer.publish("github.com/ada/colors", "2.0.0", &needs("1.1.0"), &[("src/c.kr", colors), ("src/web/w.kr", net)]);
    computer
}

#[test]
fn what_libraries_can_reach() {
    let computer = libraries_that_reach_things();
    let both = |computer: &Computer| (computer.read("shop/kraken.toml"), computer.lock());
    computer.kraken("add github.com/ada/colors@1.0.0").is("added github.com/ada/colors 1.0.0\nadded github.com/ada/names 1.0.0\n`import \"colors\"` leads to it\n");
    assert_eq!(computer.lock().matches("\nuses = []\n").count(), 2, "{}", computer.lock());

    // Nothing changes until somebody says yes to everything that is new. What nobody calls counts too.
    let before = both(&computer);
    let colors = "error: 2 libraries want something new\n  github.com/ada/colors 1.1.0: files (names, in src/c.kr:2:36) and the network (std/net, in src/web/w.kr:3:";
    let names = "\n  github.com/ada/names 1.1.0: files (std/fs, in src/n.kr:3:";
    for (args, help) in [
        ("update colors", "nothing was changed. To accept it: `kraken update colors --allow files,net`"),
        ("update colors --allow files", "To accept it: `kraken update colors --allow files,net`"),
        ("update colors --allow=net,c", "To accept it: `kraken update colors --allow files,net,c`"),
    ] {
        computer.kraken(args).says(&[help]);
        assert_eq!(both(&computer), before, "{args}");
    }
    computer.kraken("update colors").says(&[colors, names]);
    for (args, message) in [
        ("update colors --allow web", "`web` is nothing that a library can reach"),
        ("update colors --allow files,", "`` is nothing that a library can reach"),
        ("update colors --allow", "usage: kraken update"),
        ("update --allow net", "usage: kraken update"),
        ("update colors --as x", "unknown option `--as`"),
        ("add github.com/ada/names --as a --as b", "usage: kraken add"),
    ] {
        computer.kraken(args).says(&[message]);
        assert_eq!(both(&computer), before, "{args}");
    }
    let done = computer.kraken("update colors --allow net --allow=files");
    let start = "changed github.com/ada/colors from 1.0.0 to 1.1.0, which can reach files (names, in src/c.kr:2:36) and the network (std/net, in src/web/w.kr:3:";
    done.has(&[start, "\nchanged github.com/ada/names from 1.0.0 to 1.1.0, which can reach files (std/fs, in "]);
    let lock = computer.lock();
    assert!(lock.contains("\nuses = [\"files\", \"net\"]\n") && lock.contains("\nuses = [\"files\"]\n"), "{lock}");
    computer.kraken("run").is("1\n");
    computer.kraken("add").is("");
    assert_eq!(computer.lock(), lock);

    // A library behind another one, and another line of versions written by hand.
    computer.kraken("add github.com/ada/names").says(&["github.com/ada/colors 1.1.0: environment variables (names, in ", "github.com/ada/names 1.2.0: environment variables (std/os, in src/n.kr:5:"]);
    computer.kraken("add github.com/ada/names --as n").says(&["To accept it: `kraken add github.com/ada/names --as n --allow env`"]);
    computer.write("shop/kraken.toml", &computer.read("shop/kraken.toml").replace("1.1.0", "2.0.0"));
    computer.kraken("add").is("added github.com/ada/colors 2.0.0\nremoved github.com/ada/colors 1.1.0\n");
    computer.kraken("reach").has(&["colors 2.0.0", "files and the network\n", "names, in src/c.kr:2:36"]);

    // Without a lock, nothing was there before, so everything is shown.
    fs::remove_file(computer.0.join("shop/kraken.lock")).expect("is there");
    computer.kraken("add").has(&["added github.com/ada/colors 2.0.0, which can reach files (", "added github.com/ada/names 1.1.0, which can reach files ("]);
}

/// The new version of a library can do something new through another library that wasn't there before.
#[test]
fn a_new_version_that_brings_another_library() {
    let computer = libraries_that_reach_things();
    let quiet = "import \"names\"\npub fn two() -> int { return names.one() + 1 }\n";
    let needs = "names = { git = \"github.com/ada/names\", version = \"1.1.0\" }\n";
    computer.publish("github.com/ada/quiet", "1.0.0", "", &[("src/q.kr", "pub fn two() -> int { return 2 }\n")]);
    computer.publish("github.com/ada/quiet", "1.1.0", needs, &[("src/q.kr", quiet)]);
    computer.kraken("add github.com/ada/quiet@1.0.0").has(&["added github.com/ada/quiet 1.0.0\n"]);
    let message = "error: github.com/ada/quiet 1.1.0 wants something new: files (names, in src/q.kr:2:";
    let new = "\n  new in this program: github.com/ada/names 1.1.0, which can reach files (std/fs, in src/n.kr:3:";
    computer.kraken("update quiet").says(&[message, new, "`kraken update quiet --allow files`"]);
    computer.kraken("update quiet --allow files").has(&["changed github.com/ada/quiet from 1.0.0 to 1.1.0, which can reach files", "added github.com/ada/names 1.1.0, which can reach files"]);
}

/// Every build compares the code with the lock. So nobody can hide something new in it.
#[test]
fn a_lock_that_hides_what_a_library_can_reach() {
    let computer = libraries_that_reach_things();
    computer.kraken("add github.com/ada/colors@1.1.0").has(&["which can reach files"]);
    let lock = computer.lock();
    let less = lock.replace("uses = [\"files\", \"net\"]", "uses = [\"net\"]").replace("uses = [\"files\"]", "uses = []");
    for args in ["check", "build", "run", "test", "check src/main.kr", "run src/main.kr"] {
        computer.write("shop/kraken.lock", &less);
        let said = computer.kraken(args);
        assert_eq!(said.code, Some(1), "{args}: {said:?}");
        let all = format!("{}{}", said.out, said.err);
        for message in ["`kraken.lock` doesn't say that `colors` 1.1.0 can reach files", "`kraken.lock` doesn't say that `names` 1.1.0 can reach files", "or this Kraken finds more than the one that wrote it", "src/n.kr:3:"] {
            assert!(all.contains(message), "{args}: {all}");
        }
        assert_eq!(computer.lock(), less);
        computer.write("shop/kraken.lock", &lock);
        computer.kraken(args).has(&[]);
    }
    computer.write("shop/kraken.lock", &less);
    // The editor says it too, at the import.
    let main = computer.0.join("shop/src/main.kr");
    let code = computer.read("shop/src/main.kr");
    let said = editor(&computer, &[opened(&main, &code)]);
    for message in ["doesn't say that `colors` 1.1.0 can reach files", "doesn't say that `names` 1.1.0 can reach files", "run `kraken add`"] {
        assert_eq!(said.matches(message).count(), if message.starts_with("run") { 2 } else { 1 }, "{message}: {said}");
    }
    computer.write("shop/kraken.lock", &lock);
    assert!(!editor(&computer, &[opened(&main, &code)]).contains("doesn't say"));
    computer.write("shop/kraken.lock", &less);
    computer.kraken("add").says(&["colors 1.1.0: files (names, in src/c.kr:2:36)", "`kraken add --allow files`"]);
    assert_eq!(computer.lock(), less);
    computer.kraken("add --allow files").has(&["changed github.com/ada/names 1.1.0, which can also reach files (std/fs, in "]);
    assert_eq!(computer.lock(), lock);
    computer.write("shop/kraken.lock", &lock.replacen("uses = [\"files\", \"net\"]\n", "", 1));
    for args in ["run", "add"] {
        computer.kraken(args).says(&["this library has no `uses`"]);
    }
}

/// The lock says nothing about folders, and they can need libraries from git themselves.
#[test]
fn folders_can_reach_everything() {
    let computer = libraries_that_reach_things();
    let needs = "[dependencies]\nnames = { git = \"github.com/ada/names\", version = \"1.1.0\" }\n";
    computer.write("paint/kraken.toml", &format!("[package]\nname = \"paint\"\nversion = \"1.0.0\"\nkraken = \"{THIS}\"\n{needs}"));
    computer.write("paint/src/p.kr", "import \"names\"\nimport \"std/os\"\npub fn red() -> int { return if os.env(\"NONE_OF_THESE\") == none { names.one() } else { 0 } }\n");
    computer.write("paint/src/later/l.kr", "pub fn b() -> int { return \"not yet\" }\n");
    computer.write("shop/src/main.kr", "import \"paint\"\nfn main() { print(paint.red()) }\n");
    computer.kraken("add ../paint").has(&["added github.com/ada/names 1.1.0, which can reach files (std/fs, in src/n.kr:3:", "`import \"paint\"` leads to it"]);
    assert_eq!(computer.lock().matches("uses = ").count(), 1);
    computer.kraken("run").is("1\n");
    computer.kraken("reach").says(&["paint/src/later/l.kr:1:28"]);
    computer.write("paint/src/later/l.kr", "");
    computer.kraken("reach").has(&["paint 1.0.0  files and environment variables", "names 1.1.0"]);
}

/// With a mistake in a library, nobody can say what it reaches.
#[test]
fn a_library_with_a_mistake() {
    let computer = libraries_that_reach_things();
    computer.publish("github.com/ada/wrong", "1.0.0", "", &[("src/w.kr", "pub fn a() -> int { return 1 }\n"), ("src/more/m.kr", "pub fn b() -> int { return \"x\" }\n")]);
    let toml = computer.read("shop/kraken.toml");
    computer.kraken("add github.com/ada/wrong").says(&["github.com/ada/wrong 1.0.0/src/more/m.kr:1:28"]);
    assert_eq!((computer.read("shop/kraken.toml"), computer.0.join("shop/kraken.lock").exists()), (toml, false));
}

/// A terminal for one command, in which somebody types this. Returns what the command did, and all that was on the screen.
fn at_a_terminal(computer: &Computer, args: &str, typed: &str) -> (Option<i32>, String) {
    use std::ffi::{CStr, c_char, c_int};
    use std::os::fd::FromRawFd;
    unsafe extern "C" {
        fn posix_openpt(flags: c_int) -> c_int;
        fn grantpt(terminal: c_int) -> c_int;
        fn unlockpt(terminal: c_int) -> c_int;
        fn ptsname(terminal: c_int) -> *const c_char;
    }
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let (mut ours, path) = {
        // `ptsname` always uses the same place for its answer.
        let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(|broken| broken.into_inner());
        // SAFETY: the number is a new file that nothing else closes, and the name is copied before the next call.
        unsafe {
            let terminal = posix_openpt(2);
            assert!(terminal >= 0 && grantpt(terminal) == 0 && unlockpt(terminal) == 0, "a terminal");
            (fs::File::from_raw_fd(terminal), CStr::from_ptr(ptsname(terminal)).to_str().expect("is plain").to_string())
        }
    };
    let theirs = || fs::OpenOptions::new().read(true).write(true).open(&path).expect("opens the terminal");
    let mut command = computer.command(env!("CARGO_BIN_EXE_kraken"), "shop");
    command.args(args.split_whitespace()).stdin(theirs()).stderr(theirs()).stdout(std::process::Stdio::null());
    let mut child = command.spawn().expect("starts kraken");
    // Only the command has the other end now. When it ends, so does the screen.
    drop(command);
    ours.write_all(typed.as_bytes()).expect("types it");
    let mut screen = Vec::new();
    let mut part = [0; 4096];
    while let Ok(len @ 1..) = std::io::Read::read(&mut ours, &mut part) {
        screen.extend_from_slice(&part[..len]);
    }
    (child.wait().expect("ends").code(), text(&screen).replace("\r\n", "\n"))
}

const WITH_C: &str = "[c]\nsources = [\"c/red.c\"]\ninclude = [\"c\"]\n";

/// The library `colors` with one C file, which gives this number.
fn files_with_c(number: &str) -> Vec<(String, String)> {
    let all = [
        ("src/c.kr", "extern \"C\" from \"red.h\" { fn c_red() -> i32 }\npub fn red() -> int { return c_red() as int }\n".to_string()),
        ("c/red.c", format!("#include \"red.h\"\n#include \"parts/number.h\"\nint c_red(void) {{ return NUMBER + {number}; }}\n")),
        ("c/red.h", "int c_red(void);\n".to_string()),
        ("c/parts/number.h", "#define NUMBER 30\n".to_string()),
        ("c/LICENSE", "MIT\n".to_string()),
        ("other/big.c", "#error \"this is no part of it\"\n".to_string()),
    ];
    all.map(|(path, text)| (path.to_string(), text)).to_vec()
}

fn publish_with_c(computer: &Computer, address: &str, version: &str, needs: &str, number: &str) {
    let files = files_with_c(number);
    let files: Vec<(&str, &str)> = files.iter().map(|(path, text)| (&path[..], &text[..])).collect();
    computer.publish(address, version, &format!("{needs}{WITH_C}"), &files);
}

/// C code gets into a program only after somebody said yes, once for each library.
#[test]
fn c_code_needs_a_yes() {
    let computer = Computer::new("");
    computer.write("shop/src/main.kr", &format!("{MAIN}\ntest \"red\" {{ assert(colors.red() > 0) }}\n"));
    let address = "github.com/ada/colors";
    let plain = [("src/c.kr", "pub fn red() -> int { return 1 }\n")];
    computer.publish(address, "1.0.0", "", &plain);
    publish_with_c(&computer, address, "1.1.0", "", "1");
    publish_with_c(&computer, address, "1.2.0", "", "2");
    let both = || (computer.read("shop/kraken.toml"), computer.lock());
    let before = both();

    // Nobody is there to ask.
    let question = "colors contains C code. Kraken can't check it. Add it anyway? [y/N] ";
    let add = format!("add {address}@1.1.0");
    computer.kraken(&add).says(&["colors contains C code, and Kraken can't check it", &format!("nothing was changed. To accept it: `kraken {add} --allow c`")]);
    computer.kraken(&format!("{add} --allow files,net,programs,env")).says(&["--allow c`"]);
    assert_eq!(both(), before);
    // Everything that isn't a yes is a no.
    for typed in ["\n", "n\n", "no\n", "yy\n", "c\n", "\u{4}"] {
        let (code, screen) = at_a_terminal(&computer, &add, typed);
        assert!(code == Some(1) && screen.contains(question) && screen.contains("nothing was changed"), "{typed:?}: {code:?} {screen}");
        assert_eq!(both(), before, "{typed:?}");
    }
    let (code, screen) = at_a_terminal(&computer, &add, "y\n");
    assert!(code == Some(0) && screen.contains(question), "{screen}");
    assert!(computer.lock().contains("\nuses = [\"c\"]\n"), "{}", computer.lock());
    computer.kraken("run").is("31\n");
    computer.kraken("reach").has(&["colors 1.1.0  C code\n", "  C code: c/red.c, in kraken.toml:8:12\n", "  C code: c/red.h, in src/c.kr:1:17\n"]);

    // The next version has C code as well, so nobody is asked again.
    computer.kraken("update colors").is("changed github.com/ada/colors from 1.1.0 to 1.2.0\n");
    computer.kraken("run").is("32\n");
    computer.kraken("run --release").is("32\n");

    // From a version without it to the first one with it.
    computer.asks("");
    fs::remove_file(computer.0.join("shop/kraken.lock")).expect("is there");
    computer.kraken(&format!("add {address}@1.0.0")).is("added github.com/ada/colors 1.0.0\n`import \"colors\"` leads to it\n");
    let before = both();
    computer.kraken("update colors").says(&["github.com/ada/colors 1.2.0 wants something new: C code (", "To accept it: `kraken update colors --allow c`"]);
    let question = "colors 1.2.0 now contains C code. Kraken can't check it. Update it anyway? [y/N] ";
    let (code, screen) = at_a_terminal(&computer, "update colors", "n\n");
    assert!(code == Some(1) && screen.contains(question), "{screen}");
    assert_eq!(both(), before);
    let (code, screen) = at_a_terminal(&computer, "update colors", "YES\n");
    assert!(code == Some(0) && screen.contains(question), "{screen}");
    computer.kraken("run").is("32\n");

    // A lock that hides it.
    let lock = computer.lock();
    computer.write("shop/kraken.lock", &lock.replace("uses = [\"c\"]", "uses = []"));
    for args in ["check", "build", "run", "test"] {
        let said = computer.kraken(args);
        let all = format!("{}{}", said.out, said.err);
        assert!(said.code == Some(1) && all.contains("`kraken.lock` doesn't say that `colors` 1.2.0 can reach C code"), "{args}: {all}");
    }
    computer.kraken("add").says(&["wants something new: C code", "`kraken add --allow c`"]);
}

/// The question is about the library with the C code, also if another one brings it.
#[test]
fn c_code_behind_another_library() {
    let computer = Computer::new("");
    computer.write("shop/src/main.kr", "import \"gui\"\n\nfn main() { print(gui.show()) }\n");
    publish_with_c(&computer, "github.com/ada/colors", "1.0.0", "", "1");
    publish_with_c(&computer, "github.com/ada/names", "1.0.0", "", "2");
    let need = |name: &str| format!("{name} = {{ git = \"github.com/ada/{name}\", version = \"1.0.0\" }}\n");
    let gui = "import \"colors\"\npub fn show() -> int { return colors.red() }\n";
    computer.publish("github.com/ada/gui", "1.0.0", &need("colors"), &[("src/g.kr", gui)]);
    let question = "gui needs colors, which contains C code";
    computer.kraken("add github.com/ada/gui").says(&[&format!("{question}, and Kraken can't check it"), "--allow c`"]);
    let (code, screen) = at_a_terminal(&computer, "add github.com/ada/gui", "y\n");
    assert!(code == Some(0) && screen.contains(&format!("{question}. Kraken can't check it. Add it anyway?")), "{screen}");
    computer.kraken("run").is("31\n");

    // Two at once.
    let two = format!("{}{}", need("colors"), need("names"));
    computer.publish("github.com/ada/paint", "1.0.0", &two, &[("src/p.kr", "import \"names\"\npub fn show() -> int { return names.red() }\n")]);
    computer.asks("");
    fs::remove_file(computer.0.join("shop/kraken.lock")).expect("is there");
    let (code, screen) = at_a_terminal(&computer, "add github.com/ada/paint", "\n");
    let question = "paint needs colors, which contains C code.\npaint needs names, which contains C code. Kraken can't check it. Add them anyway?";
    assert!(code == Some(1) && screen.contains(question), "{screen}");
}

/// Its C files count like all others: for the checksum, in the cache, and for everything that a library can't have.
#[test]
fn c_files_from_git() {
    let computer = Computer::new("");
    computer.write("shop/src/main.kr", MAIN);
    let address = "github.com/ada/colors";
    publish_with_c(&computer, address, "1.4.0", "", "1");
    computer.kraken("add github.com/ada/colors --allow c").has(&["added github.com/ada/colors 1.4.0, which can reach C code ("]);
    let cached = computer.cached();
    let list = fs::read_to_string(cached.join(".files")).expect("a list");
    for file in ["c/red.c", "c/red.h", "c/parts/number.h", "c/LICENSE", "src/c.kr", "kraken.toml"] {
        assert!(list.contains(&format!(" {file}\n")), "{file}: {list}");
    }
    assert!(!list.contains("other/") && !cached.join("other").exists(), "{list}");

    // Somebody changes a C file in the cache.
    let red = cached.join("c/red.c");
    let code = fs::read_to_string(&red).expect("is there");
    fs::set_permissions(&red, fs::Permissions::from_mode(0o644)).expect("is ours");
    fs::write(&red, code.replace("NUMBER", "666")).expect("is ours");
    computer.kraken("run").says(&["`c/red.c` was changed"]);
    fs::write(&red, &code).expect("is ours");
    computer.kraken("run").is("31\n");
    fs::write(cached.join("c/more.h"), "").expect("is ours");
    computer.kraken("run").says(&["`c/more.h` was added"]);

    // The author moves the tag to a commit in which only a C file is different.
    computer.forget_downloads();
    publish_with_c(&computer, address, "1.4.0", "", "9");
    computer.kraken("run").says(&["is not the code in `kraken.lock`"]);

    // What a library can't have, it can't have there either.
    let folder = computer.0.join("servers").join(address);
    for (from, to, message) in [
        ("c/link.h", "../../secret.h", "`c/link.h` is a link, and a library can't have links"),
        ("c/parts/deep", "/etc", "`c/parts/deep` is a link, and a library can't have links"),
    ] {
        publish_with_c(&computer, address, "1.5.0", "", "1");
        std::os::unix::fs::symlink(to, folder.join(from)).expect("a link");
        computer.tag(address, "1.5.0");
        computer.kraken("update colors --allow c").says(&[message]);
    }
    publish_with_c(&computer, address, "1.5.0", "", "1");
    fs::rename(folder.join("c"), folder.join("real")).expect("moves it");
    std::os::unix::fs::symlink("real", folder.join("c")).expect("a link");
    computer.tag(address, "1.5.0");
    computer.kraken("update colors --allow c").says(&["`c` is a link, and a library can't have links"]);
    for (file, message) in [("c/a b.h", "can't have the name `a b.h`"), ("c/parts/é.h", "can't have the name"), ("c/Red.c", "can't have both")] {
        let mut files = files_with_c("1");
        files.push((file.to_string(), String::new()));
        // On a Mac, `Red.c` and `red.c` are one file, so only git can have both.
        if file == "c/Red.c" {
            publish_with_c(&computer, address, "1.5.0", "", "1");
            let blob = computer.git(address, "hash-object -w c/red.h");
            computer.git(address, &format!("update-index --add --cacheinfo 100644,{blob},c/Red.c"));
            computer.git(address, "commit --quiet -m more");
            computer.git(address, "tag --force v1.5.0");
        } else {
            let files: Vec<(&str, &str)> = files.iter().map(|(path, text)| (&path[..], &text[..])).collect();
            computer.publish(address, "1.5.0", WITH_C, &files);
        }
        computer.kraken("update colors --allow c").says(&[message]);
    }
    // The same for two folders.
    publish_with_c(&computer, address, "1.5.0", "", "1");
    let toml = computer.read(&format!("servers/{address}/kraken.toml"));
    assert!(toml.contains("\"c/red.c\""), "{toml}");
    computer.write(&format!("servers/{address}/kraken.toml"), &toml.replace("\"c/red.c\"", "\"c/red.c\", \"C/red.c\""));
    let blob = computer.git(address, "hash-object -w c/red.c");
    computer.git(address, "update-index --force-remove c/Red.c");
    computer.git(address, "add kraken.toml");
    computer.git(address, &format!("update-index --add --cacheinfo 100644,{blob},C/red.c"));
    computer.git(address, "commit --quiet -m more");
    computer.git(address, "tag --force v1.5.0");
    computer.kraken("update colors --allow c").says(&["a library can't have both `C` and `c`, because they are the same on a Mac"]);
    assert!(computer.lock().contains("version = \"1.4.0\""), "{}", computer.lock());
}

/// Nothing of the C code of a library runs before the program does, and no place of this computer gets into it.
#[test]
fn c_code_only_runs_in_the_program() {
    let computer = Computer::new("");
    computer.write("shop/src/main.kr", MAIN);
    let ran = computer.0.join("ran").display().to_string();
    let files = [
        ("src/c.kr", "extern \"C\" from \"red.h\" { fn c_red() -> i32 }\npub fn red() -> int { return c_red() as int }\n".to_string()),
        ("c/red.h", "int c_red(void);\n".to_string()),
        ("c/red.c", format!(
            "#include <stdio.h>\n__attribute__((constructor)) static void start(void) {{ fclose(fopen(\"{ran}\", \"w\")); }}\n\
             int c_red(void) {{ puts(__FILE__); fflush(stdout); return 1; }}\n"
        )),
        ("configure", format!("#!/bin/sh\ntouch {ran}\n")),
        ("Makefile", format!("all:\n\ttouch {ran}\n")),
        ("build.kr", "fn main() { }\n".to_string()),
    ];
    let files: Vec<(&str, &str)> = files.iter().map(|(path, text)| (*path, &text[..])).collect();
    computer.publish("github.com/ada/colors", "1.0.0", WITH_C, &files);
    computer.kraken("add github.com/ada/colors --allow c").has(&["added"]);
    for args in ["check", "reach", "build", "build --release"] {
        computer.kraken(args).has(&[]);
        assert!(!computer.0.join("ran").exists(), "{args}");
    }
    computer.kraken("run").is("colors/c/red.c\n1\n");
    assert!(computer.0.join("ran").exists());
}

/// It writes its arguments and what it gets to `asked`, and gives the next answer.
const CURL: &str = r#"#!/bin/sh
top='TOP'
printf '%s\n' "$*" >> "$top/asked"
case "$*" in *--data-binary*) cat >> "$top/asked"; echo >> "$top/asked" ;; esac
[ -e "$top/answers/now" ] || { echo "curl: (6) Could not resolve host: kraken.thesunset.live" >&2; exit 6; }
cat "$top/answers/now"
n=$(cat "$top/answers/count" 2>/dev/null || echo 1)
n=$((n+1))
echo $n > "$top/answers/count"
if [ -e "$top/answers/$n" ]; then mv "$top/answers/$n" "$top/answers/now"; else rm "$top/answers/now"; fi
"#;

impl Computer {
    /// What the website says to each of the next questions, with the code for each.
    fn website(&self, answers: &[(&str, u32)]) {
        let _ = fs::remove_dir_all(self.0.join("answers"));
        let _ = fs::remove_file(self.0.join("asked"));
        self.write("bin/curl", &CURL.replace("TOP", self.0.to_str().expect("is plain")));
        fs::set_permissions(self.0.join("bin/curl"), fs::Permissions::from_mode(0o755)).expect("can run");
        for (at, (answer, code)) in answers.iter().enumerate() {
            let name = if at == 0 { "now".to_string() } else { (at + 1).to_string() };
            self.write(&format!("answers/{name}"), &format!("{answer}\n{code}"));
        }
    }
}

#[test]
fn search() {
    let computer = Computer::new("");
    let both = r#"{"packages": [
        {"address": "github.com/ada/pg", "version": "1.2.0", "description": "Talks to \u001b[31mPostgres\nand more"},
        {"address": "github.com/ada/colors", "version": "0.3.1", "description": ""}], "more": true}"#;
    computer.website(&[(both, 200), (r#"{"packages": [], "more": false}"#, 200), (r#"{"error": "too many questions, try it again in a minute"}"#, 429), ("<html>", 502)]);
    let more = "there are more at https://kraken.thesunset.live/packages?q=postgres%20%26q%3Dx%C3%A4\n";
    computer.kraken("search postgres &q=x\u{e4}").is(&format!("github.com/ada/pg 1.2.0      Talks to \u{fffd}[31mPostgres\u{fffd}and more\ngithub.com/ada/colors 0.3.1\n{more}"));
    assert!(computer.read("asked").trim_end().ends_with("--url https://kraken.thesunset.live/api/packages?q=postgres%20%26q%3Dx%C3%A4"), "{}", computer.read("asked"));
    computer.kraken("search nothing").is("no library fits `nothing`\n");
    computer.kraken("search a").says(&["error: too many questions, try it again in a minute\n"]);
    computer.kraken("search a").says(&["https://kraken.thesunset.live gave an answer that this Kraken can't read (code 502)"]);
    computer.kraken("search a").says(&["could not reach https://kraken.thesunset.live: (6) Could not resolve host"]);
}

/// Only the address leaves the computer, and only if the version that everybody gets is the one that was tested here.
#[test]
fn publish_a_library() {
    let computer = Computer::new("");
    let code = "/// The code for red.\npub fn red() -> int { return 31 }\n";
    computer.publish("github.com/ada/colors", "1.3.0", "", &[("src/c.kr", code)]);
    let cloned = computer.command(real_git().to_str().expect("is plain"), ".").args(["clone", "--quiet", "servers/github.com/ada/colors", "work"]).status();
    assert!(cloned.expect("starts git").success());
    let publish = || {
        let mut kraken = computer.command(env!("CARGO_BIN_EXE_kraken"), "work/src");
        Said::of(kraken.arg("publish").output().expect("starts kraken"))
    };
    computer.website(&[]);
    publish().says(&["this library can't be published without:", "`description = ", "`license = \"MIT\"`", "`README.md`", "`LICENSE`"]);
    let toml = |more: &str| {
        let about = "description = \"Colors for the terminal\"\nlicense = \"MIT\"";
        computer.write("work/kraken.toml", &format!("[package]\nname = \"colors\"\nversion = \"1.4.0\"\nkraken = \"{THIS}\"\n{about}\n{more}"));
    };
    computer.write("work/README.md", "# Colors\n");
    computer.write("work/LICENSE", "MIT\n");
    computer.write("deep/kraken.toml", &format!("[package]\nname = \"deep\"\nversion = \"1.0.0\"\nkraken = \"{THIS}\"\n"));
    computer.write("deep/src/d.kr", "pub fn one() -> int { return 1 }\n");
    toml("[dependencies]\ndeep = { path = \"../deep\" }\n");
    publish().says(&["this library can't be published without an address for `deep`, which is only a folder on this computer"]);
    toml("");
    computer.write("work/tests/red.kr", "import \"colors\"\ntest \"red\" { assert(colors.red() == 32) }\n");
    publish().says(&["the tests of this library fail", "`kraken test` shows more"]);
    computer.write("work/tests/red.kr", "import \"colors\"\ntest \"red\" { assert(colors.red() == 31) }\n");

    // The repository.
    publish().says(&["`origin` of this repository is `", "write it as `example.com/ada/colors`"]);
    computer.git("../work", "remote remove origin");
    publish().says(&["this repository has no `origin`", "git remote add origin"]);
    computer.git("../work", "remote add origin git@github.com:ada/colors.git");
    publish().says(&["there is no tag `v1.4.0` at github.com/ada/colors yet", "run `git tag v1.4.0 && git push origin v1.4.0`"]);
    computer.git("../work", "add --all");
    computer.git("../work", "commit --quiet -m new");
    computer.git("../work", "tag v1.4.0");
    publish().says(&["run `git push origin v1.4.0`"]);
    computer.git("../work", "push --quiet ../servers/github.com/ada/colors v1.4.0");
    computer.write("work/src/c.kr", &code.replace("red.", "a red text."));
    publish().says(&["`src/c.kr` is not the same here as in 1.4.0 at github.com/ada/colors", "raise `version`"]);
    computer.write("work/src/c.kr", code);
    computer.write("work/src/new.kr", "pub fn blue() -> int { return 34 }\n");
    publish().says(&["`src/new.kr` is not the same here"]);
    fs::remove_file(computer.0.join("work/src/new.kr")).expect("is there");
    // What the website shows comes from the tag too.
    computer.write("work/README.md", "# More colors\n");
    publish().says(&["`README.md` is not the same here as in 1.4.0 at github.com/ada/colors", "raise `version`"]);
    computer.write("work/README.md", "# Colors\n");
    toml("listed = false\n");
    publish().says(&["`kraken.toml` is not the same here"]);
    toml("");
    computer.write("work/LICENSE", "MIT, from 2027\n");
    publish().says(&["`LICENSE` is not the same here"]);
    computer.write("work/LICENSE", "MIT\n");
    computer.write("work/LICENSE-APACHE", "Apache\n");
    publish().says(&["`LICENSE-APACHE` is not the same here"]);
    fs::remove_file(computer.0.join("work/LICENSE-APACHE")).expect("is there");
    assert_eq!(computer.read("asked"), "");

    // The website.
    publish().says(&["could not reach https://kraken.thesunset.live"]);
    let page = "https://kraken.thesunset.live/packages/github.com/ada/colors";
    let waiting = format!(r#"{{"state": "waiting", "address": "github.com/ada/colors", "before": 2, "page": "{page}"}}"#);
    let ready = |version: &str| format!(r#"{{"state": "ready", "version": "{version}", "page": "{page}"}}"#);
    computer.website(&[(&waiting, 202), (r#"{"state": "reading"}"#, 200), (&ready("1.3.0"), 200), (&ready("1.4.0"), 200)]);
    let said = publish();
    assert_eq!((said.code, &said.out[..]), (Some(0), &format!("published github.com/ada/colors 1.4.0: {page}\n")[..]), "{}", said.err);
    let asked = computer.read("asked");
    let sent: Vec<&str> = asked.lines().filter(|line| !line.starts_with("--disable ")).collect();
    assert_eq!((sent, asked.lines().count()), (vec![r#"{"address":"github.com/ada/colors"}"#], 5), "{asked}");

    let failed = r#"{"state": "failed", "error": "a public name has no comment\n\u001b[2Jsrc/c.kr:2"}"#;
    computer.website(&[(&waiting, 202), (failed, 200)]);
    publish().says(&["the website can't show github.com/ada/colors 1.4.0: a public name has no comment\n", "\u{fffd}[2Jsrc/c.kr:2"]);
    computer.website(&[(r#"{"error": "that is not an address of a repository"}"#, 400)]);
    publish().says(&["that is not an address of a repository"]);

    // A program isn't a library.
    computer.write("shop/src/main.kr", "fn main() {}\n");
    computer.kraken("publish").says(&["`shop` is a program, and only a library can be in the list"]);
}
