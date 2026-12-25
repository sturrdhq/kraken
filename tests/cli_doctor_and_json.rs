//! `kraken doctor`, `kraken --version`, and programs that are nested very deeply.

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

const VERSION: &str = concat!("kraken ", env!("CARGO_PKG_VERSION"));

#[test]
fn the_version() {
    let folder = Folder::new();
    for flag in ["--version", "-V"] {
        let said = kraken(&folder.0, &[flag]);
        assert_eq!((said.code, said.out), (Some(0), format!("{VERSION}\n")));
        assert_eq!(said.err, "");
    }
    let help = kraken(&folder.0, &["--help"]).err;
    for line in [
        "  kraken doctor           check your installation, clang, and standard library\n",
        "  kraken --version        print the compiler version\n",
    ] {
        assert!(help.contains(line), "{help}");
    }
}

// --- doctor ---

/// Runs `kraken doctor` with only the given folder in `PATH`, or with the usual one. The temporary files go
/// into a folder of their own, which has to be empty again afterwards.
fn doctor(path: Option<&Path>) -> Said {
    let temporary = Folder::new();
    let mut command = Command::new(env!("CARGO_BIN_EXE_kraken"));
    command.arg("doctor").env("TMPDIR", &temporary.0);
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
    let said = doctor(None);
    assert_eq!(
        without_count(&said.out),
        format!(
            "  ok  {VERSION}
  ok  clang: {version}
  ok  stdlib: N bundled modules
  ok  smoke test: compiled and ran a test program

All checks passed. Ready to build and run Kraken programs.
"
        )
    );
    assert_eq!(said.code, Some(0));

    let wrong = kraken(&Folder::new().0, &["doctor", "now"]);
    assert_eq!((wrong.code, wrong.err.as_str()), (Some(1), "usage: kraken doctor\n"));
}

#[test]
fn doctor_without_clang() {
    let said = doctor(Some(&Folder::new().0));
    assert_eq!(
        without_count(&said.out),
        format!(
            "  ok  {VERSION}
fail  clang: not found in PATH
  ok  stdlib: N bundled modules
skip  smoke test: skipped because clang was not found
{INSTALL}"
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
            "  ok  {VERSION}
fail  clang: could not run clang --version (xcrun: error: invalid active developer path)
  ok  stdlib: N bundled modules
skip  smoke test: skipped because clang could not run
{INSTALL}"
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
                "  ok  {VERSION}
  ok  clang: clang version 18.1.3
  ok  stdlib: N bundled modules
fail  smoke test: {problem}
{LINKING}"
            )
        );
        assert_eq!(said.code, Some(1));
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
    assert_eq!(run(&["check", "main.kr"]), "ok: main.kr (0 structs, 0 enums, 1 functions)\n");
    assert_eq!(run(&["lint", "main.kr"]), "1 file checked, no problems\n");
    assert_eq!(run(&["run", "main.kr"]), "3000\n");
    for command in ["ast", "ir", "emit-c", "fmt"] {
        assert!(!run(&[command, "main.kr"]).is_empty());
    }
    assert_eq!(run(&["check", "main.kr"]), "ok: main.kr (0 structs, 0 enums, 1 functions)\n");
}
