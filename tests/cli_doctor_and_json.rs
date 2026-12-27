//! `kraken doctor`, `kraken --version`, `--error-format=json`, and programs that are nested very deeply.

use std::env;
use std::fs;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

#[allow(dead_code)]
#[path = "../src/json.rs"]
mod json;
use json::Json;

/// A folder for one test, which is removed at the end.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Folder {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let path = env::temp_dir().join(format!("kraken_cli_json_{}_{count}", std::process::id()));
        fs::create_dir_all(&path).expect("creates the folder");
        Folder(path)
    }

    fn with(files: &[(&str, &str)]) -> Folder {
        let folder = Folder::new();
        for (name, text) in files {
            let path = folder.0.join(name);
            fs::create_dir_all(path.parent().expect("has a parent")).expect("creates the folder");
            fs::write(path, text).expect("writes the file");
        }
        folder
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Said {
    code: Option<i32>,
    out: String,
    err: String,
}

fn said(command: &mut Command) -> Said {
    let output = command.output().expect("starts kraken");
    let text = |bytes| String::from_utf8(bytes).expect("is UTF-8");
    Said {
        code: output.status.code(),
        out: text(output.stdout),
        err: text(output.stderr),
    }
}

fn kraken(folder: &Path, args: &[&str]) -> Said {
    let mut command = Command::new(env!("CARGO_BIN_EXE_kraken"));
    said(command.args(args).current_dir(folder))
}

/// What a command prints with `--error-format=json`, which has to be one line of JSON and nothing else.
fn found(folder: &Folder, args: &[&str]) -> (Option<i32>, Vec<Json>) {
    let said = kraken(&folder.0, &[args, &["--error-format=json"]].concat());
    assert_eq!(said.err, "", "{args:?}");
    assert_eq!(said.out.matches('\n').count(), 1, "{args:?}: {}", said.out);
    let json = Json::parse(&said.out).expect("is valid JSON");
    assert!(matches!(json, Json::Arr(_)), "{args:?}: {}", said.out);
    (said.code, json.as_arr().to_vec())
}

fn keys(json: &Json) -> Vec<&str> {
    match json {
        Json::Obj(entries) => entries.iter().map(|(key, _)| key.as_str()).collect(),
        _ => Vec::new(),
    }
}

/// `file:line:column-end_line:end_column`.
fn place(json: &Json) -> String {
    let number = |key| json.get(key).as_usize().expect("is a number");
    let file = json.get("file").as_str().expect("has a file");
    let (line, column) = (number("line"), number("column"));
    format!("{file}:{line}:{column}-{}:{}", number("end_line"), number("end_column"))
}

fn text<'a>(json: &'a Json, key: &str) -> &'a str {
    json.get(key).as_str().unwrap_or("none")
}

/// `kraken 0.2.0 (d9cdaff0, 2026-12-27)`. What is in it is tested in `tests/version.rs`.
fn shown_version() -> String {
    let said = Command::new(env!("CARGO_BIN_EXE_kraken")).arg("--version").output().expect("kraken runs");
    String::from_utf8(said.stdout).expect("is text").trim_end().to_string()
}

#[test]
fn the_version() {
    let folder = Folder::new();
    for flag in ["--version", "-V"] {
        let said = kraken(&folder.0, &[flag]);
        assert_eq!((said.code, said.out), (Some(0), format!("{}\n", shown_version())));
        assert_eq!(said.err, "");
    }
    let help = kraken(&folder.0, &["--help"]).out;
    for line in [
        "  kraken doctor                    check your installation, clang, and standard library\n",
        "  kraken --version                 print the compiler version\n",
    ] {
        assert!(help.contains(line), "{help}");
    }
}

// --- doctor ---

/// Runs `kraken doctor` with only the given folder in `PATH`, or with the usual one. The temporary files go
/// into a folder of their own, which has to be empty again afterwards.
fn doctor(path: Option<&Path>) -> Said {
    doctor_at_home(path, &Folder::new())
}

/// Runs it with `home` as the home folder, where the cache is.
fn doctor_at_home(path: Option<&Path>, home: &Folder) -> Said {
    let temporary = Folder::new();
    let mut command = Command::new(env!("CARGO_BIN_EXE_kraken"));
    command.arg("doctor").env("TMPDIR", &temporary.0).env("HOME", &home.0).env_remove("XDG_CACHE_HOME");
    if let Some(path) = path {
        command.env("PATH", path);
    }
    let said = said(&mut command);
    let left = fs::read_dir(&temporary.0).expect("is still there").count();
    assert_eq!(left, 0, "files are left behind");
    assert_eq!(said.err, "");
    said
}

/// The number of modules changes, so it is replaced.
fn without_count(said: &str) -> String {
    let is_number = |word: &str| word.parse::<usize>().is_ok_and(|n| n > 1);
    let line = |line: &str| match line.strip_prefix("  ok  stdlib: ").and_then(|l| l.split_once(' ')) {
        Some((n, rest)) if is_number(n) => format!("  ok  stdlib: N {rest}\n"),
        _ => format!("{line}\n"),
    };
    said.lines().map(line).collect()
}

const INSTALL: &str = "
Kraken needs clang to compile native executables. Install it with:
  macOS:          xcode-select --install
  Ubuntu/Debian:  sudo apt install clang
  Fedora:         sudo dnf install clang

Doctor found 1 problem.
";

const LINKING: &str = "
Check that clang can link C11 programs on this machine, then run `kraken doctor` again.

Doctor found 1 problem.
";

#[test]
fn doctor_on_a_computer_with_everything() {
    let version = said(Command::new("clang").arg("--version")).out;
    let version = version.lines().next().expect("clang has a version");
    let objective_c = match cfg!(target_os = "macos") {
        true => "  ok  Objective-C: compiled and ran a `.m` file\n",
        false => "",
    };
    let said = doctor(None);
    assert_eq!(
        without_count(&said.out),
        format!(
            "  ok  {}
  ok  clang: {version}
  ok  stdlib: N bundled modules
  ok  cache: empty
  ok  smoke test: compiled and ran a test program
{objective_c}
All checks passed. Ready to build and run Kraken programs.
",
            shown_version()
        )
    );
    assert_eq!(said.code, Some(0));

    let wrong = kraken(&Folder::new().0, &["doctor", "now"]);
    assert_eq!((wrong.code, wrong.err.as_str()), (Some(1), "usage: kraken doctor\n"));
}

#[test]
fn doctor_shows_how_large_the_cache_is() {
    let home = Folder::new();
    let line = |said: &Said| said.out.lines().find(|line| line.contains("cache")).map(str::to_string);
    assert_eq!(line(&doctor_at_home(None, &home)).as_deref(), Some("  ok  cache: empty"));
    assert_eq!(fs::read_dir(&home.0).expect("is still there").count(), 0, "it only looks");

    let cache = home.0.join(".cache/kraken");
    fs::DirBuilder::new().mode(0o700).recursive(true).create(cache.join("shards")).expect("can be made");
    fs::write(cache.join("shards/shard-1.o"), vec![0; 2_500_000]).expect("can be written");
    let shown = format!("  ok  cache: 3 MB in {}", cache.display());
    assert_eq!(line(&doctor_at_home(None, &home)), Some(shown));
}

#[test]
fn doctor_without_clang() {
    let said = doctor(Some(&Folder::new().0));
    assert_eq!(
        without_count(&said.out),
        format!(
            "  ok  {}
fail  clang: not found in PATH
  ok  stdlib: N bundled modules
  ok  cache: empty
skip  smoke test: skipped because clang was not found
{INSTALL}",
            shown_version()
        )
    );
    assert_eq!(said.code, Some(1));
}

/// Runs `kraken doctor` with a small script in place of clang.
#[cfg(unix)]
fn doctor_with(script: &str) -> Said {
    use std::os::unix::fs::PermissionsExt;
    let folder = Folder::with(&[("clang", &format!("#!/bin/sh\n{script}\n"))]);
    let script = folder.0.join("clang");
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).expect("can be started");
    // Linux refuses to start a file while another test is just starting a program and still has it open.
    for _ in 0..50 {
        if !Command::new(&script).arg("--version").output().is_err_and(|err| err.raw_os_error() == Some(26)) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    doctor(Some(&folder.0))
}

#[cfg(unix)]
#[test]
fn doctor_with_a_clang_that_does_not_work() {
    // This is what macOS has in place of clang before its tools are installed.
    let said = doctor_with("echo 'xcrun: error: invalid active developer path' >&2\nexit 1");
    assert_eq!(
        without_count(&said.out),
        format!(
            "  ok  {}
fail  clang: could not run clang --version (xcrun: error: invalid active developer path)
  ok  stdlib: N bundled modules
  ok  cache: empty
skip  smoke test: skipped because clang could not run
{INSTALL}",
            shown_version()
        )
    );
    assert_eq!(said.code, Some(1));
}

/// Answers `--version` and then does something else instead of compiling. `$out` is the program to write.
#[cfg(unix)]
fn doctor_with_compiler(script: &str) -> Said {
    doctor_with(&format!(
        "[ \"$1\" = --version ] && {{ echo 'clang version 18.1.3'; exit 0; }}
while [ \"$1\" != -o ]; do shift; done
out=\"$2\"
{script}"
    ))
}

#[cfg(unix)]
#[test]
fn doctor_when_the_test_program_goes_wrong() {
    let write = |program: &str| format!("printf '#!/bin/sh\\n{program}\\n' > \"$out\"; /bin/chmod +x \"$out\"");
    for (script, problem) in [
        (
            "echo \"ld: library 'm' not found\n\nclang: error: linker command failed\" >&2; exit 1".to_string(),
            "failed to compile test program (`clang` failed)
      ld: library 'm' not found
      clang: error: linker command failed",
        ),
        (
            write("echo no memory >&2; exit 3"),
            "compiled binary failed to run (exit status: 3)\n      no memory",
        ),
        (
            write("echo hello; echo there"),
            "unexpected output from test program (expected `Kraken works: 42`, got `hello\\nthere`)",
        ),
        (
            ":".to_string(),
            "compiled binary failed to run (No such file or directory (os error 2))",
        ),
    ] {
        let said = doctor_with_compiler(&script);
        assert_eq!(
            without_count(&said.out),
            format!(
                "  ok  {}
  ok  clang: clang version 18.1.3
  ok  stdlib: N bundled modules
  ok  cache: empty
fail  smoke test: {problem}
{LINKING}",
                shown_version()
            )
        );
        assert_eq!(said.code, Some(1));
    }
}

// --- JSON ---

const KEYS: [&str; 12] = [
    "severity",
    "message",
    "file",
    "line",
    "column",
    "end_line",
    "end_column",
    "labels",
    "notes",
    "help",
    "rule",
    "code",
];

#[test]
fn errors_as_json() {
    // Quotes, a backslash, a tab and an emoji are all before or in the wrong place.
    let folder = Folder::with(&[
        ("main.kr", "import \"tools\"\n\nfn main() {\n\tprint(\"🦀 \\\"\\\\\", nme)\n\ttools.hide()\n}\n"),
        ("tools/a.kr", "fn hide() {}\n"),
    ]);
    for command in ["check", "build", "lint"] {
        let (code, found) = found(&folder, &[command, "main.kr"]);
        assert_eq!(code, Some(1));
        let errors = found.iter().filter(|e| text(e, "severity") == "error");
        let errors: Vec<&Json> = errors.collect();
        assert_eq!(errors.len(), 2, "{command}: {found:?}");
        assert!(errors.iter().all(|e| keys(e) == KEYS), "{command}");

        let of = |name: &str| *errors.iter().find(|e| text(e, "message").contains(name)).expect("is found");
        assert_eq!(place(of("`nme`")), "main.kr:4:18-4:21");
        assert_eq!(of("`nme`").get("rule"), &Json::Null);

        // A place in another file has its own name and line.
        let private = of("private");
        assert_eq!(text(private, "file"), "main.kr");
        let labels = private.get("labels").as_arr();
        let elsewhere = labels.iter().find(|l| text(l, "file") != "main.kr").expect("points at the other file");
        assert!(text(elsewhere, "file").ends_with("tools/a.kr"), "{elsewhere:?}");
        assert_eq!(elsewhere.get("line").as_usize(), Some(1));
        assert_eq!(elsewhere.get("primary").as_bool(), Some(false));
        let mut label_keys = KEYS[2..7].to_vec();
        label_keys.extend(["message", "primary"]);
        assert_eq!(keys(elsewhere), label_keys);
    }
}

#[test]
fn the_same_text_as_for_people() {
    let folder = Folder::with(&[("main.kr", "fn main() {\n    let x = 1.5u8\n    print(\"a\n}\n")]);
    for command in ["check", "lint"] {
        let (_, found) = found(&folder, &[command, "main.kr"]);
        let said = kraken(&folder.0, &[command, "main.kr"]);
        let human = format!("{}{}", said.out, said.err);
        // Asking for the usual format is the same as asking for nothing.
        for args in [["--error-format=human", "main.kr"], ["main.kr", "--error-format=human"]] {
            let again = kraken(&folder.0, &[command, args[0], args[1]]);
            assert_eq!(format!("{}{}", again.out, again.err), human);
        }
        assert!(!found.is_empty());
        for error in &found {
            let line = format!("error: {}\n", text(error, "message"));
            let place = place(error);
            let place = place.split('-').next().expect("has a start");
            assert!(human.contains(&line) && human.contains(&format!("--> {place}\n")), "{human}");
            for note in error.get("notes").as_arr() {
                let note = note.as_str().expect("is a text");
                assert!(human.contains(&format!("= note: {note}")), "{human}");
            }
        }
    }
}

#[test]
fn warnings_have_the_name_of_their_rule() {
    let folder = Folder::with(&[
        ("a.kr", "fn main() {\n    let unused = 1\n}\n"),
        ("b.kr", "fn main() {}\n"),
        ("c.kr", "fn main() { print(y) }\n"),
    ]);
    let (code, warnings) = found(&folder, &["lint", "a.kr", "b.kr"]);
    assert_eq!((code, warnings.len()), (Some(0), 1));
    assert_eq!(text(&warnings[0], "severity"), "warning");
    assert_eq!(text(&warnings[0], "rule"), "unused-variable");
    assert_eq!(place(&warnings[0]), "a.kr:2:9-2:15");
    assert!(warnings[0].get("help").as_str().is_some());

    // All files are in one list.
    let (code, all) = found(&folder, &["lint"]);
    assert_eq!((code, all.len()), (Some(1), 2));

    // After `--fix`, only what is left.
    let (code, left) = found(&folder, &["lint", "--fix", "b.kr"]);
    assert_eq!((code, left), (Some(0), Vec::new()));
}

#[test]
fn nothing_wrong_is_an_empty_list() {
    let folder = Folder::with(&[("main.kr", "fn main() { print(1) }\n")]);
    for args in [&["check", "main.kr"][..], &["lint", "main.kr"], &["build", "main.kr", "-o", "program"]] {
        assert_eq!(found(&folder, args), (Some(0), Vec::new()), "{args:?}");
    }
    assert!(folder.0.join("program").exists());
}

#[test]
fn errors_without_a_place() {
    let folder = Folder::with(&[("empty.kr", "fn other() {}\n")]);
    for (args, file, message) in [
        (&["check", "gone.kr"][..], "gone.kr", "could not read `gone.kr`: "),
        (&["build", "gone.kr"], "gone.kr", "could not read `gone.kr`: "),
        (&["lint", "gone.kr"], "gone.kr", "could not read `gone.kr`: "),
        (&["build", "empty.kr"], "empty.kr", "`empty.kr` has no `fn main()` entry point"),
    ] {
        let (code, errors) = found(&folder, args);
        assert_eq!((code, errors.len()), (Some(1), 1), "{args:?}");
        assert_eq!(keys(&errors[0]), KEYS);
        assert_eq!(text(&errors[0], "file"), file);
        assert!(text(&errors[0], "message").starts_with(message), "{:?}", errors[0]);
        assert!(["line", "column", "end_line", "end_column"].iter().all(|key| errors[0].get(key).is_null()));
    }
}

#[test]
fn wrong_formats() {
    let folder = Folder::with(&[("main.kr", "fn main() {}\n")]);
    for command in ["check", "build", "lint"] {
        let said = kraken(&folder.0, &[command, "--error-format=xml", "main.kr"]);
        let message = "error: invalid error format `xml` (expected `human` or `json`)\n";
        assert_eq!((said.code, said.err.as_str(), said.out.as_str()), (Some(1), message, ""));

        let said = kraken(&folder.0, &[command, "main.kr", "--error-format"]);
        assert_eq!(said.code, Some(1));
        assert!(said.err.contains("`human` or `json`"), "{}", said.err);

        // The value can also be the next word.
        let said = kraken(&folder.0, &[command, "--error-format", "json", "gone.kr"]);
        assert_eq!(said.code, Some(1));
        assert_eq!(Json::parse(&said.out).expect("is JSON").as_arr().len(), 1);

        let said = kraken(&folder.0, &[command, "--error-formats=json", "main.kr"]);
        assert!(said.err.starts_with("error: unknown option `--error-formats=json`"), "{}", said.err);
    }
}

// --- deep programs ---

/// A sum is as deep as it is long, because each `+` has everything before it inside.
#[test]
fn a_sum_of_3000_parts() {
    let sum = vec!["x"; 3000].join(" + ");
    let folder = Folder::with(&[("main.kr", &format!("fn main() {{\n    let x = 1\n    print({sum})\n}}\n"))]);
    let run = |args: &[&str]| {
        let said = kraken(&folder.0, args);
        assert_eq!(said.code, Some(0), "{args:?}: {}", said.err);
        said.out
    };
    assert_eq!(run(&["check", "main.kr"]), "ok: main.kr (0 structs, 0 enums, 1 function)\n");
    assert_eq!(run(&["lint", "main.kr"]), "1 file checked, no problems\n");
    assert_eq!(run(&["run", "main.kr"]), "3000\n");
    assert_eq!(found(&folder, &["check", "main.kr"]), (Some(0), Vec::new()));
    for command in ["ast", "ir", "emit-c", "fmt"] {
        assert!(!run(&[command, "main.kr"]).is_empty());
    }
    assert_eq!(run(&["check", "main.kr"]), "ok: main.kr (0 structs, 0 enums, 1 function)\n");
}
