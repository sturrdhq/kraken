//! How somebody starts with Kraken: `kraken new`, and `scripts/install.sh`.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A folder for one test, which is removed at the end.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Folder {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let path = env::temp_dir().join(format!("kraken_cli_new_{}_{count}", std::process::id()));
        fs::create_dir_all(&path).expect("creates the folder");
        // On macOS the temporary folder is behind a link.
        Folder(fs::canonicalize(path).expect("is there"))
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().expect("has a parent")).expect("creates the folder");
        fs::write(path, text).expect("writes the file");
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.0.join(name)).expect("reads the file")
    }

    /// Everything in the folder, sorted.
    fn all(&self) -> Vec<String> {
        fn add(top: &Path, folder: &Path, all: &mut Vec<String>) {
            for entry in fs::read_dir(folder).expect("is a folder") {
                let path = entry.expect("has a name").path();
                let name = path.strip_prefix(top).expect("is inside").display().to_string();
                if path.is_dir() {
                    all.push(format!("{name}/"));
                    add(top, &path, all);
                } else {
                    all.push(name);
                }
            }
        }
        let mut all = Vec::new();
        add(&self.0, &self.0, &mut all);
        all.sort();
        all
    }
}

impl Drop for Folder {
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

fn said(command: &mut Command) -> Said {
    let output = command.output().expect("starts");
    let text = |bytes| String::from_utf8(bytes).expect("is UTF-8");
    Said {
        code: output.status.code(),
        out: text(output.stdout),
        err: text(output.stderr),
    }
}

fn kraken(folder: &Path, args: &[&str]) -> Said {
    said(Command::new(env!("CARGO_BIN_EXE_kraken")).args(args).current_dir(folder))
}

/// Not every computer has every tool, such as the container of `scripts/linux-test.sh`.
fn has(tool: &str) -> bool {
    let there = Command::new(tool).arg("--version").output().is_ok();
    if !there {
        eprintln!("`{tool}` is missing here");
    }
    there
}

fn all_well(out: &str) -> Said {
    Said {
        code: Some(0),
        out: out.to_string(),
        err: String::new(),
    }
}

fn refused(err: &str) -> Said {
    Said {
        code: Some(1),
        out: String::new(),
        err: err.to_string(),
    }
}

// --- kraken new ---

#[test]
fn a_new_project_works() {
    let folder = Folder::new();
    assert_eq!(
        kraken(&folder.0, &["new", "hello"]),
        all_well(
            "Created Kraken project `hello`

  hello/kraken.toml
  hello/src/main.kr
  hello/.gitignore

Next steps:
  cd hello
  kraken run
"
        )
    );
    let files = ["hello/", "hello/.gitignore", "hello/kraken.toml", "hello/src/", "hello/src/main.kr"];
    assert_eq!(folder.all(), files);
    assert_eq!(
        folder.read("hello/kraken.toml"),
        "[package]\nname = \"hello\"\nversion = \"0.1.0\"\nedition = \"2026\"\n\n[dependencies]\n"
    );

    // From outside, and in the way that the next steps say.
    assert_eq!(kraken(&folder.0, &["run", "hello/src/main.kr"]), all_well("Hello from hello\n"));
    let project = folder.0.join("hello");
    assert_eq!(kraken(&project, &["run"]), all_well("Hello from hello\n"));
    assert_eq!(kraken(&project, &["fmt", "--check"]).code, Some(0));
    assert_eq!(kraken(&project, &["lint"]), all_well("1 file checked, no problems\n"));
}

/// Nothing that a build makes is something to commit.
#[test]
fn git_ignores_what_a_build_makes() {
    if !has("git") {
        return;
    }
    let folder = Folder::new();
    // A name that is in the .gitignore as well must not hide anything.
    for name in ["main", "target", "src"] {
        assert_eq!(kraken(&folder.0, &["new", name]).code, Some(0));
        let project = folder.0.join(name);
        assert_eq!(kraken(&project, &["build", "src/main.kr"]).code, Some(0));
        assert_eq!(kraken(&project, &["build", "--debug", "src/main.kr"]).code, Some(0));
        assert_eq!(kraken(&project, &["build"]).code, Some(0));
        assert!(project.join("main").is_file() && project.join("target").join(name).is_file());

        let git = |args: &[&str]| said(Command::new("git").args(args).current_dir(&project));
        assert_eq!(git(&["init", "--quiet"]).code, Some(0));
        let status = git(&["status", "--short", "--untracked-files=all"]);
        assert_eq!(status.out, "?? .gitignore\n?? kraken.toml\n?? src/main.kr\n");
    }
}

#[test]
fn the_manifest_is_toml() {
    let folder = Folder::new();
    let name = "Web_app-2";
    assert_eq!(kraken(&folder.0, &["new", name]).code, Some(0));
    let manifest = folder.read(&format!("{name}/kraken.toml"));
    folder.write(
        "read.kr",
        &format!(
            r#"import "std/toml"

fn main() {{
    let text = {manifest:?}
    let table = toml.parse(text) else err {{
        print("wrong:", err)
        return
    }}
    print(table.to_text() == text)
    print(table)
}}
"#
        ),
    );
    let said = kraken(&folder.0, &["run", "read.kr"]);
    assert_eq!((said.code, said.err.as_str()), (Some(0), ""), "{}", said.out);
    let (same, table) = said.out.split_once('\n').expect("has two lines");
    assert_eq!(same, "true", "{table}");
    for part in ["package", "name", name, "version", "0.1.0", "edition", "2026", "dependencies"] {
        assert!(table.contains(part), "{part} is not in {table}");
    }
}

#[test]
fn names_that_are_refused() {
    let folder = Folder::new();
    let only = "use only ASCII letters, digits, `_`, and `-`";
    let path = "must be a single name, not a path";
    for (name, why) in [
        ("../up", path),
        ("a/b", path),
        ("/tmp", path),
        ("a\\b", path),
        (".", path),
        ("..", path),
        ("a b", only),
        ("a.b", only),
        ("caf\u{e9}", only),
        ("a\"b", only),
        ("a\nb", only),
        ("$HOME", only),
    ] {
        let expected = refused(&format!("error: invalid project name `{name}`: {why}\n"));
        assert_eq!(kraken(&folder.0, &["new", name]), expected);
    }
    let usage = "usage: kraken new <name>\n";
    for (args, message) in [
        (&["new", ""][..], "error: project name cannot be empty\n".to_string()),
        (&["new"], usage.to_string()),
        (&["new", "a", "b"], format!("error: expected a single project name\n{usage}")),
        (&["new", "-a"], format!("error: unknown option `-a`\n{usage}")),
        (&["new", "a", "--lib"], format!("error: unknown option `--lib`\n{usage}")),
    ] {
        assert_eq!(kraken(&folder.0, args), refused(&message));
    }
    for help in ["-h", "--help"] {
        assert_eq!(kraken(&folder.0, &["new", help]), all_well(usage));
    }
    assert!(folder.all().is_empty(), "{:?}", folder.all());

    let line = "  kraken new <name>                create a new Kraken project\n";
    assert!(kraken(&folder.0, &["--help"]).out.contains(line));
}

#[test]
fn folders_that_are_there_already() {
    let folder = Folder::new();
    folder.write("full/notes.txt", "mine");
    folder.write("file", "mine");
    let before = folder.all();
    assert_eq!(
        kraken(&folder.0, &["new", "full"]),
        refused(
            "error: folder `full` already exists and is not empty
help: choose a different project name, or remove the existing files first
"
        )
    );
    assert_eq!(
        kraken(&folder.0, &["new", "file"]),
        refused("error: `file` already exists and is a file, not a folder\n")
    );
    assert_eq!(folder.all(), before);
    assert_eq!((folder.read("full/notes.txt"), folder.read("file")), ("mine".into(), "mine".into()));

    // Nothing is wrong with an empty folder. The second time, it isn't empty any more.
    fs::create_dir(folder.0.join("empty")).expect("creates the folder");
    assert_eq!(kraken(&folder.0, &["new", "empty"]).code, Some(0));
    assert_eq!(kraken(&folder.0, &["run", "empty/src/main.kr"]).out, "Hello from empty\n");
    assert_eq!(kraken(&folder.0, &["new", "empty"]).code, Some(1));
}

/// The name is too long for a folder, which is one of the ways in which this can fail.
#[test]
fn a_folder_that_can_not_be_made() {
    let folder = Folder::new();
    let name = "a".repeat(300);
    let said = kraken(&folder.0, &["new", &name]);
    assert_eq!((said.code, said.out.as_str()), (Some(1), ""));
    assert!(said.err.starts_with(&format!("error: could not create `{name}`: ")), "{}", said.err);
    assert!(folder.all().is_empty());
}

// --- scripts/install.sh ---

#[cfg(unix)]
mod install {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::thread;

    const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/install.sh");
    const UNVERIFIED: &str = "No checksum was given, so the download was not verified.\n";

    /// `kraken 0.2.0 (d9cdaff0, 2026-12-27)`. What is in it is tested in `tests/version.rs`.
    fn shown_version() -> String {
        let said = Command::new(env!("CARGO_BIN_EXE_kraken")).arg("--version").output().expect("kraken runs");
        String::from_utf8(said.stdout).expect("is text").trim_end().to_string()
    }

    fn program(folder: &Folder, name: &str, text: &str) {
        folder.write(name, text);
        let all = fs::Permissions::from_mode(0o755);
        fs::set_permissions(folder.0.join(name), all).expect("can be started");
    }

    /// A small stand-in for `kraken`, which is much faster to pack than the real one.
    fn stand_in(version: &str, doctor: &str) -> String {
        format!("#!/bin/sh\ncase $1 in\n--version) echo 'kraken {version}' ;;\ndoctor) {doctor} ;;\nesac\n")
    }

    /// Packs `inside` of the folder `from` as `archive.tar.gz`.
    fn pack(folder: &Folder, from: &str, inside: &str) -> String {
        let archive = folder.0.join("archive.tar.gz");
        let mut tar = Command::new("tar");
        tar.arg("-czf").arg(&archive).arg("-C").arg(folder.0.join(from)).arg(inside);
        assert_eq!(said(&mut tar).code, Some(0));
        archive.display().to_string()
    }

    /// An archive with a stand-in, in a folder with a home for the user.
    fn ready() -> (Folder, String) {
        let folder = Folder::new();
        fs::create_dir(folder.0.join("home")).expect("creates the folder");
        program(&folder, "new/kraken", &stand_in("9.9.9", "echo all well"));
        let archive = pack(&folder, "new", "kraken");
        (folder, archive)
    }

    fn checksum(path: &str) -> String {
        let said = said(Command::new("openssl").args(["dgst", "-sha256"]).arg(path));
        said.out.trim().rsplit(' ').next().expect("has a checksum").to_string()
    }

    /// Runs the script with a home in the folder, and only with the settings that are given here.
    fn install(folder: &Folder, settings: &[(&str, &str)], args: &[&str]) -> Said {
        install_with(SCRIPT, folder, settings, args)
    }

    fn install_with(script: &str, folder: &Folder, settings: &[(&str, &str)], args: &[&str]) -> Said {
        let mut command = Command::new("sh");
        command.arg(script).args(args).current_dir(&folder.0).env_clear();
        command.env("PATH", env::var_os("PATH").expect("has a PATH"));
        command.env("HOME", folder.0.join("home")).env("SHELL", "/bin/zsh");
        // Everything in there has to be gone afterwards.
        let temporary = Folder::new();
        command.env("TMPDIR", &temporary.0);
        for (name, value) in settings {
            match *value {
                "" => command.env_remove(name),
                value => command.env(name, value),
            };
        }
        let said = said(&mut command);
        assert!(temporary.all().is_empty(), "left behind: {:?}", temporary.all());
        assert!(!folder.all().iter().any(|name| name.contains(".kraken-new")), "{:?}", folder.all());
        said
    }

    fn after<'a>(said: &'a Said, line: &str) -> &'a str {
        let (_, rest) = said.out.split_once(line).unwrap_or_else(|| panic!("no {line:?} in {said:?}"));
        rest
    }

    #[test]
    fn is_a_plain_script() {
        assert_eq!(super::said(Command::new("sh").arg("-n").arg(SCRIPT)), all_well(""));
        let script = fs::read_to_string(SCRIPT).expect("is there");
        assert!(script.starts_with("#!/bin/sh\n") && script.ends_with("\nmain \"$@\"\n"));
        assert_ne!(fs::metadata(SCRIPT).expect("is there").permissions().mode() & 0o111, 0);

        let folder = Folder::new();
        for help in ["-h", "--help"] {
            let said = install(&folder, &[], &[help]);
            assert_eq!((said.code, said.err.as_str()), (Some(0), ""));
            assert!(said.out.starts_with("Install the Kraken compiler.\n\nusage:\n"), "{}", said.out);
            assert!(said.out.ends_with("(default: $HOME/.kraken/bin)\n"), "{}", said.out);
        }
    }

    /// The whole way, with the real compiler.
    #[test]
    fn the_real_compiler() {
        let folder = Folder::new();
        fs::create_dir_all(folder.0.join("home")).expect("creates the folder");
        fs::create_dir_all(folder.0.join("release")).expect("creates the folder");
        fs::copy(env!("CARGO_BIN_EXE_kraken"), folder.0.join("release/kraken")).expect("copies kraken");
        let archive = pack(&folder, ".", "release");
        let url = format!("file://{archive}");
        let sum = checksum(&archive).to_uppercase();
        let said = install(&folder, &[("KRAKEN_INSTALL_URL", &url), ("KRAKEN_INSTALL_SHA256", &sum)], &[]);
        assert_eq!((said.code, said.err.as_str()), (Some(0), ""), "{}", said.out);

        let bin = folder.0.join("home/.kraken/bin");
        let version = shown_version();
        let shown = bin.display();
        let system = if cfg!(target_os = "macos") { "macOS" } else { "Linux" };
        let processor = if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" };
        let start = format!(
            "Downloading Kraken for {system} {processor} from {url}...
Checksum verified.
Installed {version} to {shown}/kraken

`{shown}` is not in your PATH. Add it to ~/.zshrc:

  export PATH=\"{shown}:$PATH\"

Then run `source ~/.zshrc` or open a new terminal.

Running kraken doctor...
  ok  {version}
"
        );
        assert!(said.out.starts_with(&start), "{}\n--- instead of\n{start}", said.out);
        assert!(said.out.ends_with("\nAll checks passed. Ready to build and run Kraken programs.\n"));
        // Nothing else was written, and above all no .zshrc.
        let home = Folder(folder.0.join("home"));
        assert_eq!(home.all(), [".kraken/", ".kraken/bin/", ".kraken/bin/kraken"]);

        // What was installed can make a project and run it.
        let kraken = |args: &[&str]| super::said(Command::new(bin.join("kraken")).args(args).current_dir(&folder.0));
        assert_eq!(kraken(&["new", "first"]).code, Some(0));
        assert_eq!(kraken(&["run", "first/src/main.kr"]), all_well("Hello from first\n"));
    }

    #[test]
    fn where_the_archive_and_the_program_can_be() {
        for (inside, pack_this) in [
            ("kraken", "kraken"),
            ("bin/kraken", "bin"),
            ("kraken-macos-arm64/kraken", "kraken-macos-arm64"),
            ("a b/bin/kraken", "a b"),
        ] {
            let folder = Folder::new();
            program(&folder, &format!("new files/{inside}"), &stand_in("9.9.9", "echo all well"));
            let archive = pack(&folder, "new files", pack_this);
            // A path without file://, and a folder that has a space and isn't there yet.
            for url in [archive.as_str(), "archive.tar.gz"] {
                let settings = [("KRAKEN_INSTALL_URL", url), ("KRAKEN_INSTALL_DIR", "my tools/bin")];
                let said = install(&folder, &settings, &[]);
                assert_eq!((said.code, said.err.as_str()), (Some(0), ""), "{inside}: {}", said.out);
                let dir = folder.0.join("my tools/bin");
                let installed = format!("{UNVERIFIED}Installed kraken 9.9.9 to {}/kraken\n", dir.display());
                assert!(said.out.contains(&installed), "{}", said.out);
                assert!(said.out.ends_with("\n\nRunning kraken doctor...\nall well\n"), "{}", said.out);
            }
        }
    }

    #[test]
    fn a_problem_that_doctor_finds() {
        let (folder, _) = ready();
        program(&folder, "new/kraken", &stand_in("9.9.9", "echo fail; exit 1"));
        let archive = pack(&folder, "new", "kraken");
        let said = install(&folder, &[("KRAKEN_INSTALL_URL", &archive)], &[]);
        assert_eq!(said.code, Some(0));
        assert_eq!(
            after(&said, "Running kraken doctor...\n"),
            "fail\nNote: Kraken is installed, but `kraken doctor` found a setup issue above.\n"
        );
        assert!(said.out.contains("is not in your PATH"));
    }

    /// Whatever goes wrong, the Kraken that is there already stays as it is.
    #[test]
    fn nothing_changes_if_something_is_wrong() {
        let (folder, archive) = ready();
        let old = stand_in("1.0.0", "true");
        program(&folder, "home/.kraken/bin/kraken", &old);
        folder.write("no archive", "just text");
        folder.write("other/readme", "no program here");
        let other = pack(&folder, "other", "readme");
        fs::rename(&other, folder.0.join("other.tar.gz")).expect("renames the archive");
        program(&folder, "broken/kraken", "#!/bin/sh\necho 'cannot start' >&2\nexit 1\n");
        pack(&folder, "broken", "kraken");
        fs::rename(&archive, folder.0.join("broken.tar.gz")).expect("renames the archive");
        fs::create_dir(folder.0.join("linked")).expect("creates the folder");
        symlink("/bin/sh", folder.0.join("linked/kraken")).expect("makes a link");
        pack(&folder, "linked", "kraken");
        fs::rename(&archive, folder.0.join("linked.tar.gz")).expect("renames the archive");
        let archive = pack(&folder, "new", "kraken");
        let before = folder.all();

        let zeros = "0".repeat(64);
        let mismatch = format!(
            "error: SHA-256 checksum mismatch; nothing was installed\n  expected: {zeros}\n  actual:   {}\n",
            checksum(&archive)
        );
        let missing = "error: the downloaded archive does not contain a `kraken` binary\n";
        for (settings, end) in [
            (&[("KRAKEN_INSTALL_SHA256", zeros.as_str())][..], mismatch.as_str()),
            (
                &[("KRAKEN_INSTALL_URL", "gone.tar.gz")],
                "error: could not download `gone.tar.gz`\nCheck the URL and your internet connection, then try again.\n",
            ),
            (&[("KRAKEN_INSTALL_URL", "no archive")], "error: could not unpack the downloaded archive\n"),
            (&[("KRAKEN_INSTALL_URL", "other.tar.gz")], missing),
            (&[("KRAKEN_INSTALL_URL", "linked.tar.gz")], missing),
            (
                &[("KRAKEN_INSTALL_URL", "broken.tar.gz")],
                "cannot start\nerror: downloaded `kraken` failed to run on this machine; nothing was changed\n",
            ),
            (
                &[("KRAKEN_INSTALL_URL", "http://127.0.0.1:1/kraken.tar.gz")],
                "error: refusing to download over `http://` without a checksum
Use `https://`, or set KRAKEN_INSTALL_SHA256 to verify the download.
",
            ),
            (
                &[("KRAKEN_INSTALL_URL", ""), ("KRAKEN_VERSION", "0.0.1")],
                "error: only the newest version can be installed for now
Run this script again without KRAKEN_VERSION.
",
            ),
            (
                &[("HOME", "")],
                "error: `HOME` is not set. Set KRAKEN_INSTALL_DIR to choose an install folder.\n",
            ),
        ] {
            let settings = [&[("KRAKEN_INSTALL_URL", archive.as_str())], settings].concat();
            let said = install(&folder, &settings, &[]);
            assert_eq!(said.code, Some(1), "{settings:?}: {said:?}");
            assert!(said.err.ends_with(end), "{settings:?}: {}", said.err);
            assert!(!said.out.contains("Installed"), "{}", said.out);
            assert_eq!(folder.all(), before);
            assert_eq!(folder.read("home/.kraken/bin/kraken"), old);
        }

        let said = install(&folder, &[("KRAKEN_INSTALL_URL", &archive)], &["--force"]);
        assert_eq!(
            said,
            refused("error: unknown option `--force`\nRun with `--help` to see available options.\n")
        );

        // And if all is well, the old one is replaced.
        assert_eq!(install(&folder, &[("KRAKEN_INSTALL_URL", &archive)], &[]).code, Some(0));
        assert_ne!(folder.read("home/.kraken/bin/kraken"), old);
    }

    #[test]
    fn a_folder_that_can_not_be_used() {
        let (folder, archive) = ready();
        folder.write("file", "mine");
        fs::create_dir_all(folder.0.join("taken/kraken")).expect("creates the folder");
        let before = folder.all();
        for dir in ["file", "file/bin", "taken"] {
            let said = install(&folder, &[("KRAKEN_INSTALL_URL", &archive), ("KRAKEN_INSTALL_DIR", dir)], &[]);
            assert_eq!(said.code, Some(1), "{dir}: {said:?}");
            let start = "error: cannot write to `";
            let end = "`. Set KRAKEN_INSTALL_DIR to a writable folder and try again.\n";
            assert!(said.err.contains(start) && said.err.ends_with(end), "{dir}: {}", said.err);
            assert_eq!(folder.all(), before);
        }
    }

    #[test]
    fn the_line_for_every_shell() {
        let (folder, archive) = ready();
        // The backslashes keep the shell from reading these characters as its own.
        let dir = folder.0.join("a$b \"c\"");
        let sh = format!("export PATH=\"{}/a\\$b \\\"c\\\":$PATH\"", folder.0.display());
        let fish = format!("fish_add_path \"{}/a\\$b \\\"c\\\"\"", folder.0.display());
        let bash = if cfg!(target_os = "macos") { "~/.bash_profile" } else { "~/.bashrc" };
        let named = |file: &str| format!("Add it to {file}:");
        let source = |file: &str| format!("Then run `source {file}` or open a new terminal.");
        let open = "Then open a new terminal.".to_string();
        let any = "Add this line to your shell profile (such as ~/.profile):".to_string();
        let shown = dir.display().to_string();
        for (shell, file, what, line, then) in [
            ("/bin/zsh", "~/.zshrc", named("~/.zshrc"), &sh, source("~/.zshrc")),
            ("/usr/local/bin/bash", bash, named(bash), &sh, source(bash)),
            (
                "/opt/homebrew/bin/fish",
                "~/.config/fish/config.fish",
                named("~/.config/fish/config.fish"),
                &fish,
                open.clone(),
            ),
            ("/bin/ksh", "~/.profile", any, &sh, open),
        ] {
            let settings = [("KRAKEN_INSTALL_URL", archive.as_str()), ("KRAKEN_INSTALL_DIR", &shown), ("SHELL", shell)];
            let instructions =
                format!("/kraken\n\n`{shown}` is not in your PATH. {what}\n\n  {line}\n\n{then}\n\nRunning");
            let said = install(&folder, &settings, &[]);
            assert_eq!((said.code, said.err.as_str()), (Some(0), ""));
            assert!(said.out.contains(&instructions), "{}\n--- instead of\n{instructions}", said.out);
            let path = file.replace('~', &folder.0.join("home").display().to_string());
            assert!(!Path::new(&path).exists(), "{file} was made without being asked for");

            // With --add-to-path it is added, but only once, and everything else stays.
            let (parent, _) = path.rsplit_once('/').expect("is in a folder");
            fs::create_dir_all(parent).expect("creates the folder");
            fs::write(&path, "alias k=kraken").expect("writes the file");
            for (count, message) in [
                (1, format!("Added `{shown}` to PATH in {file}. Open a new terminal to use `kraken`.\n")),
                (
                    2,
                    format!("`{file}` already adds `{shown}` to PATH. Open a new terminal if `kraken` is not found yet.\n"),
                ),
            ] {
                let said = install(&folder, &settings, &["--add-to-path"]);
                assert_eq!((said.code, said.err.as_str()), (Some(0), ""));
                assert!(said.out.contains(&format!("/kraken\n{message}\nRunning")), "{count}: {}", said.out);
                let text = fs::read_to_string(&path).expect("is there");
                assert_eq!(text, format!("alias k=kraken\n{line}\n"));
            }

            // The line does what it should.
            if line == &sh {
                let mut command = Command::new("sh");
                command.arg("-c").arg(". \"$0\"; command -v kraken").arg(&path);
                let found = super::said(command.env("PATH", "/usr/bin:/bin"));
                assert_eq!(found.out, format!("{shown}/kraken\n"));
            }
            fs::remove_file(&path).expect("removes the file");
        }
    }

    #[test]
    fn a_profile_that_can_not_be_changed() {
        let (folder, archive) = ready();
        fs::create_dir(folder.0.join("home/.zshrc")).expect("creates the folder");
        let said = install(&folder, &[("KRAKEN_INSTALL_URL", &archive)], &["--add-to-path"]);
        assert_eq!(said.code, Some(0));
        let rest = after(&said, "Note: could not write to `~/.zshrc`.\n");
        assert!(rest.contains("is not in your PATH. Add it to ~/.zshrc:\n"), "{rest}");

        // Without a home there is no profile, and nothing may be written to the top folder.
        let settings = [("KRAKEN_INSTALL_URL", archive.as_str()), ("KRAKEN_INSTALL_DIR", "bin"), ("HOME", "")];
        let said = install(&folder, &settings, &["--add-to-path"]);
        assert_eq!((said.code, said.err.as_str()), (Some(0), ""));
        assert!(said.out.contains("is not in your PATH. Add it to ~/.zshrc:\n"), "{}", said.out);
    }

    #[test]
    fn a_folder_that_is_in_path() {
        let (folder, archive) = ready();
        let bin = folder.0.join("home/.kraken/bin").display().to_string();
        let usual = env::var("PATH").expect("has a PATH");
        let first = format!("{bin}:{usual}");
        let settings = [("KRAKEN_INSTALL_URL", archive.as_str()), ("PATH", &first)];
        let said = install(&folder, &settings, &[]);
        assert_eq!(after(&said, "/kraken\n"), "\nRunning kraken doctor...\nall well\n");

        // It can be in PATH only for now, so the line is still added if that is asked for.
        let said = install(&folder, &settings, &["--add-to-path"]);
        assert!(after(&said, "/kraken\n").starts_with("Added `"), "{}", said.out);
        let said = install(&folder, &settings, &["--add-to-path"]);
        let again = format!("`~/.zshrc` already adds `{bin}` to PATH.\n\nRunning kraken doctor...\nall well\n");
        assert_eq!(after(&said, "/kraken\n"), again);

        // Another Kraken that comes first would be started instead.
        program(&folder, "cargo/kraken", &stand_in("0.0.1", "true"));
        let cargo = folder.0.join("cargo").display().to_string();
        let second = format!("{cargo}:{bin}/:{usual}");
        let said = install(&folder, &[("KRAKEN_INSTALL_URL", &archive), ("PATH", &second)], &[]);
        let note = format!(
            "Note: another `kraken` at `{cargo}/kraken` comes first in your PATH.
Remove it or move `{bin}` earlier in PATH to use the new one.

Running"
        );
        assert!(after(&said, "/kraken\n").starts_with(&note), "{}", said.out);
    }

    /// Makes a folder with only some programs, and with `uname` for another computer.
    fn tools(folder: &Folder, uname: Option<(&str, &str)>, names: &[&str]) -> String {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let name = format!("tools{}", COUNT.fetch_add(1, Ordering::Relaxed));
        let dir = folder.0.join(&name);
        fs::create_dir(&dir).expect("creates the folder");
        for tool in names {
            let found = said(Command::new("sh").arg("-c").arg(format!("command -v {tool}"))).out;
            symlink(found.trim(), dir.join(tool)).expect("makes a link");
        }
        if let Some((system, processor)) = uname {
            let text = format!("#!/bin/sh\ncase $1 in -s) echo {system} ;; -m) echo {processor} ;; esac\n");
            program(folder, &format!("{name}/uname"), &text);
        }
        dir.display().to_string()
    }

    const NEEDED: [&str; 14] = [
        "sh", "cat", "tr", "sed", "grep", "rm", "mv", "cp", "mkdir", "mktemp", "chmod", "dirname", "tar", "gzip",
    ];

    #[test]
    fn computers_and_missing_tools() {
        let (folder, archive) = ready();
        let sum = checksum(&archive);
        for (system, processor) in [("FreeBSD", "amd64"), ("Linux", "riscv64"), ("Darwin", "i386")] {
            let path = tools(&folder, Some((system, processor)), &NEEDED);
            let said = install(&folder, &[("KRAKEN_INSTALL_URL", &archive), ("PATH", &path)], &[]);
            let message = format!(
                "error: unsupported platform `{system} {processor}`. Kraken supports macOS and Linux on arm64 and x64.\n"
            );
            assert_eq!(said, refused(&message));
        }

        let linux = Some(("Linux", "x86_64"));
        let without = |tool: &str| -> Vec<&str> { NEEDED.into_iter().filter(|name| *name != tool).collect() };
        let web = "https://127.0.0.1:1/kraken.tar.gz";
        for (path, url, message) in [
            (
                tools(&folder, linux, &without("tar")),
                archive.as_str(),
                "error: `tar` is required to unpack Kraken. Install tar and run this script again.\n",
            ),
            (
                tools(&folder, linux, &NEEDED),
                web,
                "error: `curl` or `wget` is required to download Kraken. Install one and run this script again.\n",
            ),
            (
                tools(&folder, linux, &NEEDED),
                archive.as_str(),
                "error: `sha256sum`, `shasum`, or `openssl` is required to verify the download. Install one and run this script again.\n",
            ),
        ] {
            let settings = [("KRAKEN_INSTALL_URL", url), ("KRAKEN_INSTALL_SHA256", &sum), ("PATH", &path)];
            let said = install(&folder, &settings, &[]);
            assert_eq!((said.code, said.err.as_str()), (Some(1), message));
        }

        // Each of the three tools for checksums is enough.
        for tool in ["sha256sum", "shasum", "openssl"] {
            if !has(tool) {
                continue;
            }
            let mut names = NEEDED.to_vec();
            names.push(tool);
            // shasum is written in Perl.
            let path = format!("{}:/usr/bin", tools(&folder, linux, &names));
            let settings = [("KRAKEN_INSTALL_URL", archive.as_str()), ("KRAKEN_INSTALL_SHA256", &sum), ("PATH", &path)];
            let said = install(&folder, &settings, &[]);
            assert_eq!((said.code, said.err.as_str()), (Some(0), ""), "{tool}: {}", said.out);
            assert!(said.out.starts_with("Downloading Kraken for Linux x64 from "), "{}", said.out);
            assert!(said.out.contains("...\nChecksum verified.\nInstalled kraken 9.9.9"), "{tool}: {}", said.out);
        }
    }

    /// Answers with a file for each known path, and with 404 for all others. Returns the address.
    fn serve(files: Vec<(&'static str, Vec<u8>)>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").expect("finds a port");
        let address = listener.local_addr().expect("has an address").to_string();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let (mut request, mut byte) = (Vec::new(), [0]);
                while !request.ends_with(b"\r\n\r\n") && stream.read(&mut byte).is_ok_and(|n| n == 1) {
                    request.push(byte[0]);
                }
                let request = String::from_utf8_lossy(&request).to_string();
                let path = request.split(' ').nth(1).unwrap_or_default();
                let (status, body) = match files.iter().find(|(name, _)| *name == path) {
                    Some((_, body)) => ("200 OK", body.as_slice()),
                    None => ("404 Not Found", &b"no such file"[..]),
                };
                let head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = stream.write_all(head.as_bytes()).and_then(|()| stream.write_all(body));
            }
        });
        address
    }

    #[test]
    fn downloads() {
        if !has("curl") && !has("wget") {
            return;
        }
        let (folder, archive) = ready();
        let sum = checksum(&archive);
        let address = serve(vec![("/kraken.tar.gz", fs::read(&archive).expect("is there"))]);
        let url = format!("http://{address}/kraken.tar.gz");
        let said = install(&folder, &[("KRAKEN_INSTALL_URL", &url), ("KRAKEN_INSTALL_SHA256", &sum)], &[]);
        assert_eq!((said.code, said.err.as_str()), (Some(0), ""), "{}", said.out);
        assert!(said.out.contains("Checksum verified.\nInstalled kraken 9.9.9"), "{}", said.out);

        // The text of an error page must not be taken for the archive.
        let url = format!("http://{address}/gone.tar.gz");
        let said = install(&folder, &[("KRAKEN_INSTALL_URL", &url), ("KRAKEN_INSTALL_SHA256", &sum)], &[]);
        assert_eq!(said.code, Some(1));
        let end = format!(
            "error: could not download `{url}`\nCheck the URL and your internet connection, then try again.\n"
        );
        assert!(said.err.ends_with(&end), "{}", said.err);
    }

    /// The archives come from the website, or from GitHub as soon as the script has the name of the repository.
    /// Here, `curl` is a script that has the files.
    #[test]
    fn archives_from_the_website_and_from_github() {
        let (folder, archive) = ready();
        let script = fs::read_to_string(SCRIPT).expect("is there");
        let empty = "\nKRAKEN_RELEASE_REPO=\"\"\n";
        assert_eq!(script.matches(empty).count(), 1);
        folder.write("install.sh", &script.replace(empty, "\nKRAKEN_RELEASE_REPO=\"someone/kraken\"\n"));
        let script = folder.0.join("install.sh").display().to_string();
        folder.write("sum", &format!("{}  kraken-linux-x64.tar.gz\n", checksum(&archive)));
        let top = folder.0.display();
        let curl = format!(
            "#!/bin/sh
while [ $# -gt 1 ]; do [ \"$1\" != -o ] || out=$2; shift; done
echo \"$1\" >>'{top}/asked'
case $1 in *.sha256) cat '{top}/sum' ;; *) cat '{archive}' ;; esac >\"$out\"
"
        );
        let github = "https://github.com/someone/kraken/releases";
        let website = "https://kraken.thesunset.live/download";
        for (script, uname, version, address) in [
            (&*script, ("Linux", "x86_64"), "", format!("{github}/latest/download/kraken-linux-x64.tar.gz")),
            (&*script, ("Linux", "aarch64"), "0.2.0", format!("{github}/download/v0.2.0/kraken-linux-arm64.tar.gz")),
            (&*script, ("Darwin", "arm64"), "v0.2.0", format!("{github}/download/v0.2.0/kraken-macos-arm64.tar.gz")),
            (&*script, ("Darwin", "x86_64"), "latest", format!("{github}/latest/download/kraken-macos-x64.tar.gz")),
            (SCRIPT, ("Linux", "x86_64"), "", format!("{website}/kraken-linux-x64.tar.gz")),
            (SCRIPT, ("Linux", "aarch64"), "latest", format!("{website}/kraken-linux-arm64.tar.gz")),
            (SCRIPT, ("Darwin", "arm64"), "", format!("{website}/kraken-macos-arm64.tar.gz")),
            (SCRIPT, ("Darwin", "x86_64"), "", format!("{website}/kraken-macos-x64.tar.gz")),
        ] {
            let path = tools(&folder, Some(uname), &NEEDED);
            program(&folder, &format!("{}/curl", path.rsplit('/').next().expect("has a name")), &curl);
            let path = format!("{path}:/usr/bin:/bin");
            let _ = fs::remove_file(folder.0.join("asked"));
            let said = install_with(script, &folder, &[("KRAKEN_VERSION", version), ("PATH", &path)], &[]);
            assert_eq!((said.code, said.err.as_str()), (Some(0), ""), "{}", said.out);
            assert!(said.out.contains("Checksum verified."), "{}", said.out);
            assert_eq!(folder.read("asked"), format!("{address}\n{address}.sha256\n"));
        }

        // The checksum isn't optional here.
        let path = format!("{}:/usr/bin:/bin", tools(&folder, Some(("Linux", "x86_64")), &NEEDED));
        let dir = path.split(':').next().expect("has a folder").rsplit('/').next().expect("has a name");
        program(&folder, &format!("{dir}/curl"), &curl.replace("cat '", "false '"));
        let said = install_with(&script, &folder, &[("PATH", &path)], &[]);
        assert_eq!(said.code, Some(1), "{said:?}");
        folder.write("sum", "");
        program(&folder, &format!("{dir}/curl"), &curl);
        let said = install_with(&script, &folder, &[("PATH", &path)], &[]);
        assert_eq!(said.code, Some(1), "{said:?}");
        assert!(said.err.starts_with("error: SHA-256 checksum mismatch; nothing was installed\n"), "{}", said.err);
    }
}
