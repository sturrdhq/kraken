//! Commands without a path inside a project, which is a folder with a `kraken.toml`.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

#[allow(dead_code)]
#[path = "../src/json.rs"]
mod json;
use json::Json;

/// A folder for one test, which is removed at the end.
struct Folder(PathBuf);

impl Folder {
    fn with(files: &[(&str, &str)]) -> Folder {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let path = env::temp_dir().join(format!("kraken_cli_manifest_{}_{count}", std::process::id()));
        fs::create_dir_all(&path).expect("creates the folder");
        let folder = Folder(path);
        for (name, text) in files {
            folder.write(name, text);
        }
        folder
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().expect("has a parent")).expect("creates the folder");
        fs::write(path, text).expect("writes the file");
    }

    /// Runs `kraken` in the folder `inside` of this one.
    fn kraken(&self, inside: &str, args: &str) -> Said {
        let mut command = Command::new(env!("CARGO_BIN_EXE_kraken"));
        command.args(args.split_whitespace()).current_dir(self.0.join(inside));
        let output = command.output().expect("starts kraken");
        let text = |bytes| String::from_utf8(bytes).expect("is UTF-8");
        Said {
            code: output.status.code(),
            out: text(output.stdout),
            err: text(output.stderr),
        }
    }

    /// The only item that a command prints with `--error-format=json`.
    fn json(&self, inside: &str, command: &str) -> Json {
        let said = self.kraken(inside, &format!("{command} --error-format=json"));
        assert_eq!((said.code, said.err.as_str()), (Some(1), ""), "{command}: {}", said.out);
        let json = Json::parse(&said.out).expect("is valid JSON");
        match json.as_arr() {
            [item] => item.clone(),
            _ => panic!("{command}: {}", said.out),
        }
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

const MANIFEST: &str = "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2026\"\n\n[dependencies]\n";

/// Prints `hi` and a number that only fits after wrapping around.
const PROGRAM: &str = "import \"greet\"

fn main() {
    let mut big = 9223372036854775807
    print(greet.hi())
    big += 1
    print(big < 0)
}
";

fn demo() -> Folder {
    Folder::with(&[
        ("kraken.toml", MANIFEST),
        ("src/main.kr", PROGRAM),
        (
            "src/greet/hi.kr",
            "pub fn hi() -> &str { return \"hi\" }\n\ntest \"says hi\" { assert(hi() == \"hi\") }\n",
        ),
        ("docs/readme.md", ""),
    ])
}

#[test]
fn run_build_and_check() {
    let folder = demo();
    let program = |path: &str| {
        let output = Command::new(folder.0.join(path)).output().expect("starts the program");
        String::from_utf8(output.stdout).expect("is UTF-8")
    };
    // `up` is the way from there to the project.
    for (inside, up) in [("", ""), ("src", "../"), ("src/greet", "../../"), ("docs", "../")] {
        assert_eq!(folder.kraken(inside, "run"), all_well("hi\ntrue\n"), "{inside}");
        let checked = format!("ok: {up}src/main.kr (0 structs, 0 enums, 2 functions)\n");
        assert_eq!(folder.kraken(inside, "check"), all_well(&checked));
        assert_eq!(folder.kraken(inside, "check --error-format=json"), all_well("[]\n"));

        assert_eq!(folder.kraken(inside, "build"), all_well(&format!("built: {up}target/demo\n")));
        assert_eq!(program("target/demo"), "hi\ntrue\n");
        fs::remove_dir_all(folder.0.join("target")).expect("removes the folder");
    }

    // With a name for the result, nothing goes into `target`.
    assert_eq!(folder.kraken("docs", "build -o here"), all_well("built: here\n"));
    assert_eq!(program("docs/here"), "hi\ntrue\n");
    assert!(!folder.0.join("target").exists());
}

/// Everything after the first `--` is for the program, also what looks like an option of `kraken`.
#[test]
fn arguments_for_the_program() {
    let shows = "import \"std/os\"\n\nfn main() {\n    let args = os.args()\n    \
                 for i in 1..args.len() { print(f\"[{args[i]}]\") }\n    os.exit(args.len() as int)\n}\n";
    let folder = Folder::with(&[("kraken.toml", MANIFEST), ("src/main.kr", shows)]);
    let run = |args: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_kraken"));
        let output = command.arg("run").args(args).current_dir(&folder.0).output().expect("starts");
        assert_eq!(String::from_utf8_lossy(&output.stderr), "", "{args:?}");
        (output.status.code(), String::from_utf8(output.stdout).expect("is UTF-8"))
    };
    let options = ["src/main.kr", "--debug", "--", "--help", "--debug", "--", "-x=1", "two words", "", "é*"];
    let expected = "[--help]\n[--debug]\n[--]\n[-x=1]\n[two words]\n[]\n[é*]\n";
    assert_eq!(run(&options), (Some(8), expected.to_string()));
    // Without a file, it is the program of the project.
    assert_eq!(run(&["--", "a.kr"]), (Some(2), "[a.kr]\n".to_string()));
    assert_eq!(run(&["--"]), (Some(1), String::new()));
}

/// The program starts in the folder of the person who runs it, and not in that of the project.
#[test]
fn the_folder_of_a_running_program() {
    let folder = Folder::with(&[
        ("kraken.toml", MANIFEST),
        (
            "src/main.kr",
            "import \"std/fs\"\n\nfn main() { print(fs.exists(\"here.txt\")) }\n",
        ),
        ("docs/here.txt", ""),
    ]);
    assert_eq!(folder.kraken("docs", "run"), all_well("true\n"));
    assert_eq!(folder.kraken("", "run"), all_well("false\n"));
}

#[test]
fn test_fmt_and_lint() {
    let folder = demo();
    folder.write("tools/x.kr", "fn main() {}\n\ntest \"in tools\" { assert(true) }\n");
    for (inside, up) in [("", ""), ("src/greet", "../../"), ("docs", "../")] {
        let said = folder.kraken(inside, "test");
        assert_eq!(said.code, Some(0), "{said:?}");
        for name in ["src/greet/hi.kr :: says hi", "tools/x.kr :: in tools"] {
            assert!(said.out.contains(&format!("{up}{name}")), "{}", said.out);
        }
        assert!(said.out.contains("2 passed, 0 failed"), "{}", said.out);

        // A pattern isn't a path.
        for filter in ["--filter tools", "-f tools", "--filter=tools"] {
            let said = folder.kraken(inside, &format!("test {filter}"));
            assert!(said.out.contains("1 passed, 0 failed"), "{filter}: {}", said.out);
        }
        assert_eq!(folder.kraken(inside, "lint"), all_well("3 files checked, no problems\n"));
        assert_eq!(folder.kraken(inside, "fmt --check"), all_well("3 files already formatted\n"));
    }

    folder.write("src/greet/bye.kr", "pub fn bye()->int{return 1}\n");
    let said = folder.kraken("docs", "fmt --check");
    assert_eq!((said.code, said.out.as_str()), (Some(1), "needs formatting: ../src/greet/bye.kr\n"));
    folder.write("src/greet/bye.kr", "pub fn bye() -> int { return x }\n");
    assert_eq!(folder.json("docs", "lint").get("file").as_str(), Some("../src/greet/bye.kr"));

    // A path is still only that path, even in a project.
    assert_eq!(folder.kraken("", "lint tools"), all_well("1 file checked, no problems\n"));
    assert_eq!(folder.kraken("docs", "fmt --check ../tools"), all_well("1 file already formatted\n"));
    let said = folder.kraken("docs", "test ../tools");
    assert!(said.out.contains("1 passed, 0 failed"), "{}", said.out);

    // These don't use the settings, so a mistake there doesn't matter.
    folder.write("kraken.toml", "oops");
    assert_eq!(folder.kraken("docs", "test ../tools").code, Some(0));
    assert_eq!(folder.kraken("tools", "fmt").code, Some(0));
}

#[test]
fn overflow() {
    let folder = demo();
    let code = |args: &str| {
        let said = folder.kraken("src", args);
        assert!(said.out.starts_with("hi\n"), "{said:?}");
        said.code == Some(0)
    };
    // Without a setting, it depends on --debug.
    assert!(code("run") && !code("run --debug"));
    for (mode, wraps) in [("wrap", [true, true]), ("check", [false, false]), ("auto", [true, false])] {
        folder.write("kraken.toml", &format!("{MANIFEST}[build]\noverflow = \"{mode}\"\n"));
        assert_eq!([code("run"), code("run --debug")], wraps, "{mode}");
        assert_eq!(folder.kraken("", "build").code, Some(0));
        let built = Command::new(folder.0.join("target/demo")).output().expect("starts the program");
        assert_eq!(built.status.success(), wraps[0], "{mode}");
        // An option wins, and with a file the manifest isn't used at all.
        assert!(code("run --overflow=wrap") && !code("run --overflow check"));
        assert!(code("run main.kr") && !code("run main.kr --debug"));
    }
}

#[test]
fn another_main_file_and_a_project_in_a_project() {
    let folder = demo();
    folder.write("kraken.toml", &MANIFEST.replace("edition", "entry = \"./app/start.kr\"\nedition"));
    folder.write("app/start.kr", "fn main() { print(\"start\") }\n");
    folder.write("inner/kraken.toml", &MANIFEST.replace("demo", "inner"));
    folder.write("inner/src/main.kr", "fn main() { print(\"inner\") }\n");
    assert_eq!(folder.kraken("src", "run"), all_well("start\n"));
    let checked = "ok: ../app/start.kr (0 structs, 0 enums, 1 function)\n";
    assert_eq!(folder.kraken("src", "check"), all_well(checked));
    assert_eq!(folder.kraken("inner/src", "run"), all_well("inner\n"));
    assert_eq!(folder.kraken("inner/src", "build"), all_well("built: ../target/inner\n"));
    // A folder with this name is not a manifest.
    fs::create_dir(folder.0.join("app/kraken.toml")).expect("creates the folder");
    assert_eq!(folder.kraken("app", "run"), all_well("start\n"));
}

#[test]
fn no_project() {
    let folder = Folder::with(&[("a.kr", "fn main() { print(1) }\n")]);
    let message = "no file was given, and no `kraken.toml` was found in this folder or any parent folder";
    for (command, usage) in [
        ("check", "kraken check [file.kr] [--error-format=human|json]"),
        (
            "build",
            "kraken build [file.kr] [-o <bin>] [--debug | --release] [--cpu=native|<name>] [--overflow=auto|check|wrap] [--error-format=human|json]",
        ),
        ("run", "kraken run [file.kr] [--debug | --release] [--cpu=native|<name>] [--overflow=auto|check|wrap] [-- <args>...]"),
    ] {
        assert_eq!(folder.kraken("", command), refused(&format!("error: {message}\nusage: {usage}\n")));
        if command != "run" {
            let json = folder.json("", command);
            assert_eq!(json.get("message").as_str(), Some(message));
            assert!(["file", "line", "help"].iter().all(|key| json.get(key).is_null()), "{json}");
        }
    }
    // These use the current folder, as always.
    assert_eq!(folder.kraken("", "lint"), all_well("1 file checked, no problems\n"));
    assert_eq!(folder.kraken("", "fmt"), all_well("1 file already formatted\n"));
    assert_eq!(folder.kraken("", "test").code, Some(0));
    assert_eq!(folder.kraken("", "run a.kr"), all_well("1\n"));
}

#[test]
fn mistakes_in_the_manifest() {
    let folder = demo();
    folder.write("kraken.toml", "[package]\nname = \"demo\"\nversion = 0.1.0\n");
    let message = "error: invalid TOML value
 --> ../kraken.toml:3:11
  |
3 | version = 0.1.0
  |           ^^^^^
  = help: put text values in quotes

";
    for command in ["run", "build", "check"] {
        assert_eq!(folder.kraken("src", command), refused(message));
    }
    for command in ["build", "check"] {
        let json = folder.json("src", command);
        let number = |key| json.get(key).as_usize();
        assert_eq!(json.get("file").as_str(), Some("../kraken.toml"));
        assert_eq!(json.get("message").as_str(), Some("invalid TOML value"));
        assert_eq!(json.get("help").as_str(), Some("put text values in quotes"));
        assert_eq!([number("line"), number("column")], [Some(3), Some(11)]);
        assert_eq!([number("end_line"), number("end_column")], [Some(3), Some(16)]);
    }

    // All mistakes are told at once, in the order of the file.
    folder.write("kraken.toml", "[package]\nnmae = \"demo\"\nversion = 1\n[build]\noverflow = \"no\"\n");
    let said = folder.kraken("", "check");
    let headlines: Vec<&str> = said.err.lines().filter(|line| line.starts_with("error: ")).collect();
    assert_eq!(
        headlines,
        [
            "error: missing `name` in `[package]`",
            "error: unknown key `nmae` in `[package]`",
            "error: `version` must be a string",
            "error: invalid overflow mode `no` (expected `auto`, `check`, or `wrap`)",
        ]
    );
    assert!(!folder.0.join("target").exists());
}

#[test]
fn files_that_are_missing() {
    let folder = demo();
    fs::remove_file(folder.0.join("src/main.kr")).expect("removes the file");
    let message = "cannot find default entry file `../src/main.kr`";
    let this = concat!(env!("CARGO_PKG_VERSION_MAJOR"), ".", env!("CARGO_PKG_VERSION_MINOR"));
    let help = "create `../src/main.kr`, or set `entry` in `[package]` inside `kraken.toml`";
    let help = &format!("{help}. For a library, add `kraken = \"{this}\"` there");
    assert_eq!(folder.kraken("docs", "run"), refused(&format!("error: {message}\nhelp: {help}\n")));
    let json = folder.json("docs", "check");
    assert_eq!(json.get("file").as_str(), Some("../kraken.toml"));
    assert_eq!((json.get("message").as_str(), json.get("help").as_str()), (Some(message), Some(&help[..])));
    assert!(json.get("line").is_null());

    fs::create_dir(folder.0.join("src/main.kr")).expect("creates the folder");
    let message = "error: entry path `src/main.kr` is a folder, not a file\n";
    assert_eq!(folder.kraken("", "run"), refused(message));

    folder.write("kraken.toml", &MANIFEST.replace("edition", "entry = \"src/main.kr\"\nedition"));
    let said = folder.kraken("", "run");
    let start = format!("{message} --> kraken.toml:4:9\n");
    assert!(said.err.starts_with(&start), "{}", said.err);

    // The file is there, but nobody can read it as text.
    fs::write(folder.0.join("kraken.toml"), [0xff]).expect("writes the file");
    let said = folder.kraken("", "run");
    assert_eq!(said.code, Some(1));
    assert!(said.err.starts_with("error: could not read `kraken.toml`: "), "{}", said.err);
}

#[test]
fn a_target_folder_that_can_not_be_made() {
    let folder = demo();
    folder.write("target", "a file");
    let said = folder.kraken("src", "build");
    assert_eq!(said.code, Some(1));
    assert!(said.err.starts_with("error: could not create `../target`: "), "{}", said.err);
    let json = folder.json("src", "build");
    assert_eq!(json.get("file").as_str(), Some("../target"));
}

#[test]
fn help() {
    let folder = Folder::with(&[]);
    let help = folder.kraken("", "--help").out;
    for line in [
        "  kraken check [file.kr]           type-check and safety-check a project or source file\n",
        "  kraken build [file.kr] [-o bin]  compile to a native executable (--debug / --release, --cpu=native, --overflow=auto|check|wrap)\n",
        "  kraken run [file.kr] [-- args]   compile and run immediately (--debug / --release, --cpu=native, --overflow=auto|check|wrap)\n",
        "  kraken test [paths]              run test blocks, and check the examples of a library (--filter <pat>, --exact, --debug)\n",
        "  kraken fmt [paths]               format files in place (--check, --stdin)\n",
        "  kraken lint [paths]              find mistakes and untidy code (--fix)\n",
        "  kraken reach [file.kr]           show what can use files, the network, other programs or C code\n",
        "\nInside a project (with `kraken.toml`), `check`, `build`, `run`, `test`, `fmt`, `lint`, and `reach` work without a path.\n",
    ] {
        assert!(help.contains(line), "{line} is not in {help}");
    }
}
