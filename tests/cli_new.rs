//! `kraken new`.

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
  kraken run src/main.kr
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
    assert_eq!(kraken(&project, &["run", "src/main.kr"]), all_well("Hello from hello\n"));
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
        assert!(project.join("main").is_file());
        fs::create_dir(project.join("target")).expect("creates the folder");
        fs::write(project.join("target/something"), "").expect("writes the file");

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
    assert!(kraken(&folder.0, &["--help"]).err.contains(line));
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
Choose a different project name, or remove the existing files first.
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
