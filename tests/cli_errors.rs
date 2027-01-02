//! What `kraken` says when a command can't do its work: a wrong command line, files that can't be read or
//! written, a missing `clang`, and a `clang` or a program that was stopped.

mod common;

use common::limit::InTime;
use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A folder for one test, which is removed at the end.
struct Folder(PathBuf);

impl Folder {
    fn with(files: &[(&str, &str)]) -> Folder {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let folder = Folder(env::temp_dir().join(format!("kraken_cli_errors_{}_{count}", std::process::id())));
        fs::create_dir_all(&folder.0).expect("creates the folder");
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

/// The exit code, and what is on the standard output and the error output.
type Said = (Option<i32>, String, String);

fn kraken(folder: &Path, args: &[&str]) -> Said {
    said(command(folder, args))
}

fn command(folder: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_kraken"));
    command.args(args).current_dir(folder).env("NO_COLOR", "1");
    command
}

fn said(mut command: Command) -> Said {
    let output = command.output().expect("starts");
    let text = |bytes| String::from_utf8(bytes).expect("is UTF-8");
    (output.status.code(), text(output.stdout), text(output.stderr))
}

fn refused(err: &str) -> Said {
    (Some(1), String::new(), format!("{err}\n"))
}

const USAGES: [(&str, &str); 20] = [
    ("new", "usage: kraken new <name>"),
    ("docs", "usage: kraken docs [<name>] [--page [<page>]]\n       kraken docs --html\n       kraken docs --json [--packs <file>]"),
    ("lex", "usage: kraken lex <file.kr>"),
    ("ast", "usage: kraken ast <file.kr>"),
    ("check", "usage: kraken check [file.kr] [--error-format=human|json]"),
    ("ir", "usage: kraken ir <file.kr>"),
    ("emit-c", "usage: kraken emit-c <file.kr>"),
    (
        "build",
        "usage: kraken build [file.kr] [-o <bin>] [--debug | --release] [--cpu=native|<name>] [--overflow=auto|check|wrap] [--error-format=human|json]",
    ),
    ("run", "usage: kraken run [file.kr] [--debug | --release] [--cpu=native|<name>] [--overflow=auto|check|wrap] [-- <args>...]"),
    ("test", "usage: kraken test [paths] [--filter <pattern>] [--exact] [--debug | --release]"),
    ("fmt", "usage: kraken fmt [paths] [--check] [--stdin]"),
    ("lint", "usage: kraken lint [paths] [--fix] [--error-format=human|json]"),
    ("search", "usage: kraken search [<words>]"),
    ("publish", "usage: kraken publish"),
    ("add", "usage: kraken add [<address>[@<version>] | <folder>] [--as <name>] [--allow <kinds>]"),
    ("remove", "usage: kraken remove <library>... [--allow <kinds>]"),
    ("update", "usage: kraken update [<library>...] [--allow <kinds>]"),
    ("reach", "usage: kraken reach [file.kr]"),
    ("lsp", "usage: kraken lsp"),
    ("doctor", "usage: kraken doctor"),
];

#[test]
fn help() {
    let folder = Folder::with(&[]);
    let version = format!("kraken {}\n", env!("CARGO_PKG_VERSION"));
    let (code, help, err) = kraken(&folder.0, &["--help"]);
    assert_eq!((code, err.as_str()), (Some(0), ""));
    assert!(help.starts_with(&format!("{version}usage:\n")), "{help}");
    // Every description starts in the same column.
    let commands: Vec<&str> = help.lines().filter(|line| line.starts_with("  kraken ")).collect();
    assert_eq!(commands.len(), USAGES.len() + 1);
    for line in commands {
        assert!(line[..35].ends_with("  ") && !line[35..].starts_with(' '), "{line}");
    }
    for flag in ["-h", "help"] {
        assert_eq!(kraken(&folder.0, &[flag]), (Some(0), help.clone(), String::new()));
    }
    // Without a command, the same text says what was wrong.
    assert_eq!(kraken(&folder.0, &[]), (Some(1), String::new(), help));

    for (command, usage) in USAGES {
        for flag in ["-h", "--help"] {
            assert_eq!(kraken(&folder.0, &[command, flag]), (Some(0), format!("{usage}\n"), String::new()));
        }
    }
    assert_eq!(kraken(&folder.0, &["check", "a.kr", "--help"]).0, Some(0));
}

#[test]
fn docs() {
    let folder = Folder::with(&[]);
    let (code, found, err) = kraken(&folder.0, &["docs", "json.parse"]);
    assert_eq!((code, err.as_str()), (Some(0), ""));
    assert!(found.starts_with("## json.parse\n\n```kraken\nfn parse"), "{found}");
    // Several words are one name, and without any, it is the language on one page.
    assert_eq!(kraken(&folder.0, &["docs", "for", "each"]), kraken(&folder.0, &["docs", "for each"]));
    let (code, page, _) = kraken(&folder.0, &["docs"]);
    assert!(code == Some(0) && page.starts_with("# Cheat Sheet\n"), "{page}");
    assert_eq!(kraken(&folder.0, &["docs", "--page", "cheat-sheet"]).1.lines().next(), Some("# Cheat Sheet"));

    let nothing = refused("error: the docs have nothing called `splitt`\nhelp: similar names: `split`, `splitn`, `splice`");
    assert_eq!(kraken(&folder.0, &["docs", "splitt"]), nothing);
    let wrong = refused("error: unknown option `--pages`\nhelp: did you mean `--page`?");
    assert_eq!(kraken(&folder.0, &["docs", "--pages"]), wrong);
}

/// A name from another language, in the message of the compiler.
#[test]
fn docs_in_messages() {
    let help = |line: &str| {
        let folder = Folder::with(&[("a.kr", &format!("struct P {{ x: int }}\n\nfn main() {{\n    let text = \"a b\"\n    {line}\n    print(text)\n}}\n"))]);
        let err = kraken(&folder.0, &["check", "a.kr"]).2;
        err.lines().find_map(|line| line.trim().strip_prefix("= help: ")).unwrap_or("").to_string()
    };
    for (line, name) in [
        ("for c in text.chars() { print(c) }", "chars"),
        ("let m: HashMap[str, int] = [:]", "HashMap"),
        ("let v = Vec.new()", "Vec"),
        ("console.log(text)", "console"),
        ("print(Math.max(1, 2))", "Math"),
    ] {
        assert_eq!(help(line), format!("`kraken docs {name}` shows what to use in Kraken"), "{line}");
    }
    // One word is enough of an answer, and the line with it follows.
    for (line, answer) in [
        ("println(text)", "this is `print` in Kraken:"),
        ("print(True)", "this is written `true`:"),
        ("print([1, 2].length)", "this is `.len()` in Kraken:"),
        ("print(text.size)", "this is `.len()` in Kraken:"),
    ] {
        assert_eq!(help(line), answer, "{line}");
    }
    // The name is almost right, or it is a variable that isn't there.
    assert_eq!(help("print(text.contain(\"a\"))"), "did you mean `contains`?");
    assert_eq!(help("print(last)"), "");
    // For a type of the program, the docs have no answer.
    for line in ["P(x: 1).chars()", "print(P(x: 1).length)", "P.println()"] {
        assert_eq!(help(line), "", "{line}");
    }
}

#[test]
fn unknown_commands() {
    let folder = Folder::with(&[("app.kr", "fn main() {}\n")]);
    for (name, help) in [
        ("chekc", "did you mean `check`?"),
        ("biuld", "did you mean `build`?"),
        ("version", "did you mean `--version`?"),
        ("app.kr", "run `kraken run app.kr` to compile and run it"),
        ("src/app.kr", "run `kraken run src/app.kr` to compile and run it"),
        ("zebra", "run `kraken --help` to see available commands"),
        ("", "run `kraken --help` to see available commands"),
    ] {
        let expected = refused(&format!("error: unknown command `{name}`\nhelp: {help}"));
        assert_eq!(kraken(&folder.0, &[name]), expected);
    }
    for (name, help) in [
        ("--verison", "did you mean `--version`?"),
        ("--hlep", "did you mean `--help`?"),
        ("-v", "did you mean `-V`?"),
        ("--nope", "run `kraken --help` to see available commands and options"),
    ] {
        let expected = refused(&format!("error: unknown option `{name}`\nhelp: {help}"));
        assert_eq!(kraken(&folder.0, &[name]), expected);
    }
}

#[test]
fn unknown_options() {
    let folder = Folder::with(&[("app.kr", "fn main() {}\n")]);
    for (command, usage) in USAGES.into_iter().filter(|(command, _)| *command != "lsp") {
        let help = if command == "run" { "help: to pass options to the program, put `--` before them\n" } else { "" };
        let expected = refused(&format!("error: unknown option `--wat`\n{help}{usage}"));
        assert_eq!(kraken(&folder.0, &[command, "--wat"]), expected);
        assert_eq!(kraken(&folder.0, &[command, "app.kr", "--wat"]), expected);
    }
    for (args, better) in [
        (["build", "--relase"], "--release"),
        (["build", "--overflw=check"], "--overflow"),
        (["run", "--debgu"], "--debug"),
        (["check", "--eror-format=json"], "--error-format"),
        (["fmt", "--chekc"], "--check"),
        (["lint", "--fxi"], "--fix"),
        (["test", "--flter"], "--filter"),
        (["lex", "--hepl"], "--help"),
    ] {
        let message = format!("error: unknown option `{}`\nhelp: did you mean `{better}`?", args[1]);
        assert_eq!(kraken(&folder.0, &args), refused(&message));
    }
}

/// A program that is copied from a web page can have hundreds of them, so one error speaks for all.
#[test]
fn invisible_characters() {
    let copied = "fn main() {\n\u{A0} \u{A0} let x\u{A0}= 1\n    print(\u{200B}x, \"a\u{A0}b\")\n}\n";
    let half = "fn main() {\n    let\u{A0}x =\n}\n";
    let folder = Folder::with(&[("app.kr", copied), ("half.kr", half)]);
    let error = "error: these are no-break spaces (U+00A0), not normal spaces\n --> app.kr:2:1\n  |\n2 | \u{A0} \u{A0} let x\u{A0}= 1\n  | ^^^\n  = note: there are invisible characters in 2 more places in this file\n  = help: `kraken lint --fix` puts them all right\n";
    for command in ["check", "run", "fmt"] {
        assert_eq!(kraken(&folder.0, &[command, "app.kr"]), refused(error), "{command}");
    }
    let file = |name: &str| fs::read_to_string(folder.0.join(name)).expect("reads the file");
    let said = kraken(&folder.0, &["lint", "--fix", "app.kr"]);
    assert_eq!(said, (Some(0), "fixed 4 problems\n1 file checked, no problems\n".to_string(), String::new()));
    // The one in the text stays.
    assert_eq!(file("app.kr"), "fn main() {\n    let x = 1\n    print(x, \"a\u{A0}b\")\n}\n");
    // They stay if something else is wrong. With a missing quote, a text would look like code.
    let (code, said, _) = kraken(&folder.0, &["lint", "--fix", "half.kr"]);
    assert!(code == Some(1) && said.ends_with("\n2 errors, 0 warnings\n"), "{said}");
    assert_eq!(file("half.kr"), half);
    // A file that uses a repaired one is checked after the repair.
    let two = "pub fn two() -> int {\n\u{A0}\u{A0}\u{A0}\u{A0}return\u{A0}2\n}\n";
    let folder = Folder::with(&[("app.kr", "import \"parts\"\n\nfn main() { print(parts.two()) }\n"), ("parts/two.kr", two)]);
    let said = kraken(&folder.0, &["lint", "--fix", "."]);
    assert_eq!(said, (Some(0), "fixed 5 problems\n2 files checked, no problems\n".to_string(), String::new()));
}

#[test]
fn missing_and_extra_arguments() {
    let folder = Folder::with(&[("app.kr", "fn main() {}\n")]);
    for (command, usage) in USAGES {
        match command {
            "lex" | "ast" | "ir" | "emit-c" | "new" => {
                assert_eq!(kraken(&folder.0, &[command]), refused(usage));
            }
            "doctor" | "publish" => assert_eq!(kraken(&folder.0, &[command, "x"]), refused(usage)),
            _ => {}
        }
        if matches!(command, "lex" | "ast" | "ir" | "emit-c" | "check" | "build" | "run") {
            let run = "help: to pass arguments to the program, put `--` before them\n";
            let help = if command == "run" { run } else { "" };
            let expected = refused(&format!("error: expected a single source file\n{help}{usage}"));
            assert_eq!(kraken(&folder.0, &[command, "app.kr", "app.kr"]), expected);
        }
    }
    let modes = "`auto`, `check`, or `wrap`";
    for (args, message) in [
        (&["build", "app.kr", "-o"][..], "`-o` requires an output path".to_string()),
        (&["build", "app.kr", "-o", ""], "`-o` requires an output path".to_string()),
        (&["build", "--overflow"], format!("`--overflow` requires a mode ({modes})")),
        (&["run", "--overflow", "none"], format!("invalid overflow mode `none` (expected {modes})")),
        (&["run", "--overflow="], format!("invalid overflow mode `` (expected {modes})")),
        (&["test", "--filter"], "`--filter` requires a pattern".to_string()),
    ] {
        assert_eq!(kraken(&folder.0, args), refused(&format!("error: {message}")));
    }
}

#[test]
fn files_that_cannot_be_read() {
    let folder = Folder::with(&[("folder.kr/a.txt", "")]);
    fs::write(folder.0.join("latin.kr"), b"fn main() { print(\"\xff\") }\n").expect("writes the file");
    for (file, reason) in [
        ("gone.kr", "file does not exist"),
        ("no/such/file.kr", "file does not exist"),
        ("folder.kr", "it is a folder, not a file"),
        ("latin.kr", "file is not valid UTF-8 text"),
    ] {
        let expected = refused(&format!("error: could not read `{file}`: {reason}"));
        for command in ["lex", "ast", "ir", "emit-c", "check", "build", "run"] {
            assert_eq!(kraken(&folder.0, &[command, file]), expected, "{command}");
        }
        // These two take folders.
        if file != "folder.kr" {
            assert_eq!(kraken(&folder.0, &["fmt", file]), expected);
            let (code, out, err) = kraken(&folder.0, &["test", file]);
            assert_eq!((code, err), (Some(1), expected.2));
            assert!(out.starts_with("\n0 passed, 0 failed, 1 file could not be read ("), "{out}");
        }
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let secret = folder.0.join("secret.kr");
        fs::write(&secret, "fn main() {}\n").expect("writes the file");
        fs::set_permissions(&secret, fs::Permissions::from_mode(0o000)).expect("changes the file");
        // The administrator can read every file.
        if fs::read(&secret).is_err() {
            let expected = refused("error: could not read `secret.kr`: permission denied");
            assert_eq!(kraken(&folder.0, &["check", "secret.kr"]), expected);
        }
    }
}

#[test]
fn programs_that_cannot_be_written() {
    let folder = Folder::with(&[
        ("app.kr", "fn main() { print(1) }\n"),
        ("library.kr", "fn helper() {}\n"),
        ("taken/a.txt", ""),
        ("file", ""),
    ]);
    for (out, message) in [
        (
            "no/such/bin",
            "output folder `no/such` does not exist\nhelp: create `no/such` first, or pass a different path to `-o`",
        ),
        ("file/bin", "output path `file/bin` cannot be created because `file` is a file, not a folder"),
        ("file/a/bin", "output path `file/a/bin` cannot be created because `file` is a file, not a folder"),
        ("taken", "output path `taken` is a folder, not a file"),
    ] {
        assert_eq!(kraken(&folder.0, &["build", "app.kr", "-o", out]), refused(&format!("error: {message}")));
    }
    for command in ["build", "run"] {
        let message = "error: `library.kr` has no `fn main()` entry point
help: add `fn main() { ... }`, or use `kraken check library.kr` to check a library file";
        assert_eq!(kraken(&folder.0, &[command, "library.kr"]), refused(message));
    }
    let checked = "ok: library.kr (0 structs, 0 enums, 1 function)\n";
    assert_eq!(kraken(&folder.0, &["check", "library.kr"]), (Some(0), checked.to_string(), String::new()));
}

#[test]
fn without_clang() {
    // The second program is large enough to be compiled in parts, which starts `clang` elsewhere.
    let functions = (0..80).map(|i| format!("fn f{i}(x: int) -> int {{ return x + {i} }}\n"));
    let calls = (0..80).map(|i| format!("    print(f{i}(1))\n"));
    let large = format!("{}fn main() {{\n{}}}\n", functions.collect::<String>(), calls.collect::<String>());
    let folder = Folder::with(&[
        ("app.kr", "fn main() { print(1) }\n"),
        ("large.kr", &large),
        ("tests.kr", "test \"adds\" { assert(1 + 1 == 2) }\n"),
    ]);
    let without = |args: &[&str]| {
        let mut command = command(&folder.0, args);
        command.env("PATH", "/no-such-folder");
        said(command)
    };
    let problem = "could not run `clang`: command not found
help: run `kraken doctor` for instructions on installing `clang`";
    for args in [["build", "app.kr"], ["run", "app.kr"], ["build", "large.kr"], ["run", "large.kr"]] {
        assert_eq!(without(&args), refused(&format!("error: {problem}")), "{args:?}");
    }
    let (code, out, err) = without(&["test", "tests.kr"]);
    assert_eq!((code, err), (Some(1), format!("error: could not compile tests in `tests.kr`: {problem}\n")));
    assert!(out.starts_with("\n0 passed, 0 failed, 1 file failed to compile ("), "{out}");
}

/// Linux stops a large program with signal 9 if the memory is full, and clang can't say anything then.
#[test]
fn when_clang_is_stopped() {
    // Only a program in at least four parts gets a header that is compiled once for all of them.
    let functions = (0..200).map(|i| format!("fn f{i}(x: int) -> int {{ return x + {i} }}\n"));
    let calls = (0..200).map(|i| format!("    print(f{i}(1))\n"));
    let large = format!("{}fn main() {{\n{}}}\n", functions.collect::<String>(), calls.collect::<String>());
    let real = String::from_utf8(Command::new("sh").args(["-c", "command -v clang"]).output().unwrap().stdout).unwrap();
    // It does what `HOW` says if `ONLY` is one of its arguments.
    let fake = format!("#!/bin/sh\ncase \"$*\" in *\"$ONLY\"*) eval \"$HOW\";; esac\nexec {} \"$@\"\n", real.trim());
    let folder = Folder::with(&[
        ("app.kr", "fn main() { print(1) }\n"),
        ("large.kr", &large),
        ("tests.kr", "test \"adds\" { assert(1 + 1 == 2) }\n"),
        ("header/main.kr", "extern \"C\" from \"math.h\" {\n    fn cbrt(x: f64) -> f64\n}\n\nfn main() { print(cbrt(8.0)) }\n"),
        ("header/wrong.kr", "extern \"C\" from \"math.h\" {\n    fn cbrt(x: f64, y: f64) -> f64\n}\n\nfn main() { print(1) }\n"),
        ("c/main.kr", "fn main() { print(1) }\n"),
        ("c/one.c", "int one(void) { return 1; }\n"),
        ("c/kraken.toml", "[package]\nname = \"n\"\nversion = \"0.1.0\"\nentry = \"main.kr\"\n\n[c]\nsources = [\"one.c\"]\n"),
        ("bin/clang", &fake),
    ]);
    let clang = folder.0.join("bin/clang");
    fs::set_permissions(&clang, PermissionsExt::from_mode(0o755)).unwrap();
    // Linux doesn't start it while a process of another test has it open. This waits until none has.
    Command::new(&clang).env("ONLY", "nothing").arg("--version").output_in_time().expect("clang");
    let path = format!("{}:{}", folder.0.join("bin").display(), env::var("PATH").unwrap());
    let build = |inside: &str, args: &[&str], only: &str, how: &str| {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let cache = folder.0.join(format!("cache{}", COUNT.fetch_add(1, Ordering::Relaxed)));
        let mut command = command(&folder.0.join(inside), args);
        command.env("PATH", &path).env("XDG_CACHE_HOME", cache).env("ONLY", only).env("HOW", how);
        said(command)
    };

    let memory = "most likely because there was not enough memory";
    let killed = format!("`clang` was stopped by signal 9 (SIGKILL), {memory}\nhelp: close other programs, then build again");
    let kill = "kill -9 $$";
    // The first one, the header of all parts, one part, or only the last step.
    for only in ["-c", "c-header", "-include-pch", "-o program"] {
        assert_eq!(build("", &["build", "large.kr", "-o", "program"], only, kill), refused(&format!("error: {killed}")), "{only}");
    }
    let others: [(&str, &[&str], &str); 6] = [
        ("", &["build", "app.kr"], ""),
        ("", &["run", "app.kr"], "-o"),
        ("", &["build", "app.kr", "--cpu=native"], "/dev/null"),
        ("header", &["build", "main.kr"], "-MD"),
        ("header", &["build", "wrong.kr"], "-fsyntax-only"),
        ("c", &["build"], "one.c"),
    ];
    for (inside, args, only) in others {
        assert_eq!(build(inside, args, only, kill), refused(&format!("error: {killed}")), "{inside} {args:?}");
    }
    let (code, _, err) = build("", &["test", "tests.kr"], "-o", kill);
    assert_eq!((code, err), (Some(1), format!("error: could not compile tests in `tests.kr`: {killed}\n")));

    let script = "echo 'clang: line 2: Killed' >&2; exit 137";
    let full = "echo 'LLVM ERROR: out of memory' >&2; exit 134";
    let linker = "echo 'clang: error: unable to execute command: Killed' >&2; exit 1";
    for (how, want) in [
        ("kill -11 $$", "`clang` was stopped by signal 11 (SIGSEGV)".to_string()),
        ("exit 1", "`clang` failed without a message (exit status: 1)".to_string()),
        (full, format!("`clang` was stopped by signal 6 (SIGABRT), {memory}:\nLLVM ERROR: out of memory\nhelp: close other programs, then build again")),
        ("echo 'no idea' >&2; exit 1", "`clang` failed:\nno idea\n".to_string()),
        ("exit 137", killed.clone()),
        (script, killed.replace("\nhelp", ":\nclang: line 2: Killed\nhelp")),
        (linker, format!("`clang` failed, {memory}:\nclang: error: unable to execute command: Killed\nhelp: close other programs, then build again")),
    ] {
        for file in ["app.kr", "large.kr"] {
            assert_eq!(build("", &["build", file], "-o", how), refused(&format!("error: {want}")), "{how} {file}");
        }
    }

    // With a limit, as in the playground of the website, other programs have nothing to do with it. But a limit that
    // clang hasn't reached is not the reason.
    let limit = "most likely because it reached the limit for";
    let smaller = "help: make the program smaller, or build it where there is no such limit, such as on your own computer";
    let too_long = if cfg!(target_os = "macos") { "24 (SIGXCPU)" } else { "9 (SIGKILL)" };
    let no_memory = format!("`clang` was stopped by signal 6 (SIGABRT), {memory}:\nLLVM ERROR: out of memory\nhelp: close other programs, then build again");
    let mut limits = vec![
        ("-t 600", kill, killed.clone()),
        ("-t 600", linker, format!("`clang` failed, {memory}:\nclang: error: unable to execute command: Killed\nhelp: close other programs, then build again")),
        ("-t 600", full, no_memory.clone()),
        ("-t 600", "exit 1", "`clang` failed without a message (exit status: 1)".to_string()),
        ("-t 1", "while :; do :; done", format!("`clang` was stopped by signal {too_long}, {limit} processor time\n{smaller}")),
        ("-t 600", "kill -24 $$", format!("`clang` was stopped by signal 24 (SIGXCPU), {limit} processor time\n{smaller}")),
        ("-f 2000000", "kill -25 $$", format!("`clang` was stopped by signal 25 (SIGXFSZ), {limit} the size of a file\n{smaller}")),
    ];
    // A Mac doesn't keep to a limit for memory.
    if cfg!(target_os = "linux") {
        limits.push(("-v 16000000", full, no_memory.replace(memory, &format!("{limit} memory")).replace("help: close other programs, then build again", smaller)));
        limits.push(("-v 16000000", kill, killed.clone()));
    }
    for (most, how, want) in limits {
        let mut limited = Command::new("sh");
        let start = format!("ulimit {most} && exec \"$0\" build app.kr");
        limited.args(["-c", &start, env!("CARGO_BIN_EXE_kraken")]).current_dir(&folder.0);
        limited.env("NO_COLOR", "1").env("PATH", &path).env("XDG_CACHE_HOME", folder.0.join("limited")).env("ONLY", "-o").env("HOW", how);
        assert_eq!(said(limited), refused(&format!("error: {want}")), "{most} {how}");
    }
}

/// Without this, `kraken run` ended without a word, and a shell can't say it either.
#[test]
fn when_the_program_is_stopped() {
    let raise = "extern \"C\" from \"signal.h\" {\n    fn raise(signal: i32) -> i32\n}\n\n";
    let main = format!("import \"std/os\"\n\n{raise}fn main() {{\n    print(\"start\")\n    let signal = os.args()[1].parse_int() else {{ return }}\n    raise(signal as i32)\n}}\n");
    let tests = format!("{raise}test \"silent\" {{ raise(9) }}\ntest \"loud\" {{\n    print(\"start\")\n    raise(9)\n}}\ntest \"panic\" {{ assert(1 == 2) }}\n");
    let folder = Folder::with(&[("main.kr", &main), ("tests.kr", &tests)]);
    let killed = "stopped by signal 9 (SIGKILL)";
    let who = "the system does that if there is not enough memory, and so does `kill -9`";
    for (signal, want) in [
        ("9", format!("error: the program was {killed}\nhelp: {who}\n")),
        ("11", "error: the program was stopped by signal 11 (SIGSEGV)\n".to_string()),
        // After Ctrl+C, or if nobody reads the output any more, everybody knows.
        ("2", String::new()),
        ("13", String::new()),
    ] {
        assert_eq!(kraken(&folder.0, &["run", "main.kr", "--", signal]), (Some(1), "start\n".to_string(), want));
    }
    let (_, out, _) = kraken(&folder.0, &["test", "tests.kr"]);
    assert_eq!(out.matches(&format!("        the test was {killed}: {who}\n")).count(), 2, "{out}");
    assert!(out.contains(&format!("        start\n        the test was {killed}: {who}\n")), "{out}");
    assert!(out.contains("assertion failed") && !out.contains("signal 6"), "{out}");
}

#[test]
fn when_no_test_runs() {
    let folder = Folder::with(&[
        ("app.kr", "fn main() {}\n"),
        ("tests.kr", "test \"adds\" { assert(1 + 1 == 2) }\n"),
        ("broken.kr", "test \"a\" { let x = }\n"),
        ("empty/notes.txt", ""),
    ]);
    let well = |out: &str| (Some(0), format!("{out}\n"), String::new());
    assert_eq!(kraken(&folder.0, &["test", "app.kr"]), well("no tests found"));
    assert_eq!(kraken(&folder.0, &["test", "empty"]), well("no tests found"));
    assert_eq!(kraken(&folder.0, &["test", "tests.kr", "--filter", "ads"]), well("no tests matched filter `ads`"));
    let exact = &["test", "tests.kr", "--exact", "--filter=add"];
    assert_eq!(kraken(&folder.0, exact), well("no tests matched filter `add`"));

    let (code, out, _) = kraken(&folder.0, &["test", "gone.kr", "lost.kr", "broken.kr"]);
    assert_eq!(code, Some(1));
    let summary = "\n0 passed, 0 failed, 2 files could not be read, 1 file failed to compile (";
    assert!(out.starts_with(summary), "{out}");
}

#[test]
fn every_error_has_a_code() {
    let folder = Folder::with(&[
        ("app.kr", "fn main() { print(1) }\n"),
        ("library.kr", "fn helper() {}\n"),
        ("wrong.kr", "import \"nowhere\"\nfn main() {}\n"),
        ("typo.kr", "fn main() { print(nme) }\n"),
        ("bad/kraken.toml", "[package]\nname = \"a\"\nversion = \"0.1.0\"\nentri = \"b.kr\"\n"),
        ("version/kraken.toml", "[package]\nname = \"a\"\nversion = \"v1.0.0\"\n"),
        ("none/kraken.toml", "[package]\nname = \"a\"\nversion = \"0.1.0\"\n"),
        ("empty/notes.txt", ""),
    ]);
    for (inside, args, code) in [
        ("", &["check", "gone.kr"][..], "unreadable-file"),
        ("", &["check", "wrong.kr"], "unknown-module"),
        ("", &["check", "typo.kr"], "unknown-variable"),
        ("", &["build", "library.kr"], "no-main"),
        ("", &["build", "app.kr", "-o", "no/bin"], "output-path"),
        ("empty", &["check"], "no-project"),
        ("bad", &["check"], "unknown-key"),
        ("version", &["check"], "invalid-version"),
        ("none", &["build"], "entry-file"),
    ] {
        let args = [args, &["--error-format=json"]].concat();
        let (exit, out, err) = kraken(&folder.0.join(inside), &args);
        assert_eq!((exit, err.as_str()), (Some(1), ""), "{args:?}");
        assert!(out.ends_with(&format!(",\"rule\":null,\"code\":\"{code}\"}}]\n")), "{args:?}: {out}");
    }
}
