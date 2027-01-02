//! Libraries: folders that `[dependencies]` in a `kraken.toml` names.
//!
//! Each case in `tests/libraries/*.txt` has files, and commands with what they have to print. `library colors` and
//! `program shop` in a `kraken.toml` stand for a whole `[package]`. A line with `! ` has to be in the error, in this order.
//! `! $install x` is the command for this system that installs the package `x`.

use std::env;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

mod common;
use common::text;

/// A folder for one case, which is removed at the end.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Folder {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let path = env::temp_dir().join(format!("kraken_libraries_{}_{count}", std::process::id()));
        fs::create_dir_all(&path).expect("creates the folder");
        Folder(path.canonicalize().expect("is there"))
    }

    /// `name` can be a link: `a/b.kr -> c.kr`.
    fn write(&self, name: &str, text: &str) {
        let (name, link) = name.split_once(" -> ").map_or((name, None), |(name, to)| (name, Some(to)));
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().expect("has a parent")).expect("creates the folder");
        match link {
            Some(to) => symlink(to, path).expect("makes the link"),
            None => fs::write(path, text).expect("writes the file"),
        }
    }

    /// Runs `kraken`, and gives its code, output and errors.
    fn kraken(&self, inside: &str, args: &str) -> (Option<i32>, String, String) {
        let mut command = Command::new(env!("CARGO_BIN_EXE_kraken"));
        let output = command.args(args.split_whitespace()).current_dir(self.0.join(inside)).output().expect("starts kraken");
        (output.status.code(), text(&output.stdout), text(&output.stderr))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// This Kraken without the last number, such as `0.4`.
const THIS: &str = concat!(env!("CARGO_PKG_VERSION_MAJOR"), ".", env!("CARGO_PKG_VERSION_MINOR"));

/// Writes the files of a case. Returns the folder and the commands.
fn set_up(case: &str) -> (Folder, &str) {
    let (files, commands) = case.split_once("\n$ ").expect("has a command");
    let folder = Folder::new();
    for file in files.split("--- ").skip(1) {
        let (name, content) = file.split_once('\n').unwrap_or((file, ""));
        let mut content = format!("{}\n", content.trim_end());
        for (kind, more) in [("library", format!("kraken = \"{THIS}\"\n")), ("program", String::new())] {
            if let Some(rest) = content.strip_prefix(kind).filter(|_| name.ends_with("kraken.toml")) {
                let (name, rest) = rest.trim_start().split_once('\n').expect("ends the line");
                content = format!("[package]\nname = \"{name}\"\nversion = \"1.4.0\"\n{more}{rest}");
            }
        }
        folder.write(name, &content);
    }
    (folder, commands)
}

/// Runs all cases of a file, three at a time.
fn check(file: &str, least: usize) {
    let cases: Vec<(&str, String, Vec<&str>)> =
        file.split("=== ").skip(1).filter_map(|case| case.split_once('\n')).map(|(name, case)| (name, case.to_string(), Vec::new())).collect();
    assert!(cases.len() >= least, "only {} cases", cases.len());
    let wrong = common::wrong_ones(&cases, |name, case, _| {
        if name.ends_with("(mac)") && !cfg!(target_os = "macos") {
            return None;
        }
        let (folder, commands) = set_up(case);
        commands.split("\n$ ").find_map(|command| {
            let (command, want) = command.split_once('\n').unwrap_or((command, ""));
            let (inside, args) = command.split_once(' ').expect("a folder and a command");
            let (code, out, err) = folder.kraken(inside, args);
            // Only the first program with `https` on this computer says so.
            let err = err.replace("building the TLS library (cached for later builds; this can take a minute)\n", "");
            let (errors, lines): (Vec<&str>, Vec<&str>) = want.trim_end().lines().partition(|line| line.starts_with("! "));
            let mut rest = err.as_str();
            let how = if cfg!(target_os = "macos") { "`brew install" } else { "`sudo apt install" };
            let errors: Vec<String> = errors.iter().map(|line| line.replace("! $install ", &format!("! {how} "))).collect();
            let missing = errors.iter().find(|line| match rest.split_once(&line[2..]) {
                Some((_, after)) => {
                    rest = after;
                    false
                }
                None => true,
            });
            let is_right = if errors.is_empty() {
                code == Some(0) && out.trim_end() == lines.join("\n") && err.is_empty()
            } else {
                // After a crash, `> ` is in front of the output.
                let is_out = lines.is_empty() || lines.iter().map(|line| line.trim_start_matches("> ")).eq(out.lines());
                code == Some(1) && is_out && missing.is_none() && !err.contains("SECRET") && !err.contains("panicked")
            };
            (!is_right).then(|| format!("`{command}` gave {code:?}\n{out}{err}(not there: {missing:?})"))
        })
    });
    assert!(wrong.is_empty(), "{wrong}");
}

#[test]
fn libraries_work() {
    check(include_str!("libraries/work.txt"), 12);
}

#[test]
fn what_libraries_reach() {
    check(include_str!("libraries/reach.txt"), 4);
}

#[test]
fn libraries_with_c() {
    check(include_str!("libraries/c.txt"), 30);
}

/// An earlier build leaves the object files of the library in the cache. What the program replaces can change without them.
#[test]
fn a_program_replaces_a_default_later() {
    let (_, case) = include_str!("libraries/c.txt").split_once("=== the_program_replaces_a_default_of_a_library\n").expect("is there");
    let (folder, _) = set_up(case.split("=== ").next().expect("is there"));
    let own = fs::read_to_string(folder.0.join("shop/c/main.c")).expect("is there");
    // An object is only kept if its files haven't changed for two seconds.
    std::thread::sleep(std::time::Duration::from_millis(2100));
    for (code, expected) in [("int other;\n", "1 42 201\n"), (&own, "2 46 202\n"), ("int other;\n", "1 42 201\n")] {
        folder.write("shop/c/main.c", code);
        assert_eq!(folder.kraken("shop", "run"), (Some(0), expected.to_string(), String::new()));
    }
}

/// Git leaves an empty folder behind if all files are moved out of it.
#[test]
fn an_empty_folder_with_the_name_of_the_library() {
    let folder = Folder::new();
    folder.write("colors/kraken.toml", &format!("[package]\nname = \"colors\"\nversion = \"1.4.0\"\nkraken = \"{THIS}\"\n"));
    folder.write("colors/src/c.kr", "pub fn red() -> int { return 31 }\n");
    folder.write("shop/kraken.toml", "[package]\nname = \"shop\"\nversion = \"1.0.0\"\n[dependencies]\ncolors = { path = \"../colors\" }\n");
    folder.write("shop/src/main.kr", "import \"colors\"\nfn main() { print(colors.red()) }\n");
    fs::create_dir_all(folder.0.join("colors/src/colors/deep")).expect("makes the folders");
    folder.write("colors/src/colors/deep/notes.txt", "no module");
    assert_eq!(folder.kraken("shop", "run"), (Some(0), "31\n".to_string(), String::new()));
    folder.write("colors/src/colors/deep/d.kr", "pub fn two() -> int { return 2 }\n");
    let (code, _, err) = folder.kraken("shop", "run");
    assert!(code == Some(1) && err.contains("the folder `src/colors` has the name of the library itself"), "{err}");
}

/// A C library that is built already is in no package. Only the tests and examples of a library find it there, and every
/// program says itself where it is.
#[test]
fn folders_for_the_tests_of_a_library() {
    let folder = Folder::new();
    folder.write("number.c", "int kr_test_number(void) { return 31; }\n");
    fs::create_dir_all(folder.0.join("colors/vendor")).expect("makes the folder");
    for (program, args) in [("clang", &["-c", "number.c", "-o", "number.o"][..]), ("ar", &["rcs", "colors/vendor/libkr_test_number.a", "number.o"])] {
        assert!(Command::new(program).args(args).current_dir(&folder.0).status().expect("starts").success(), "{program}");
    }
    let toml = |c: &str| format!("[package]\nname = \"colors\"\nversion = \"1.4.0\"\nkraken = \"{THIS}\"\n\n[c]\nlink = [\"kr_test_number\"]\ninclude = [\"c\"]\n{c}");
    folder.write("colors/c/number.h", "int kr_test_number(void);\n");
    folder.write("colors/src/c.kr", "extern \"C\" from \"number.h\" { fn kr_test_number() -> i32 }\npub fn red() -> int { return kr_test_number() as int }\n");
    folder.write("colors/tests/red.kr", "import \"colors\"\ntest \"red\" { assert(colors.red() == 31) }\n");
    folder.write("colors/examples/show.kr", "import \"colors\"\nfn main() { print(colors.red()) }\n");
    let shop = |c: &str| format!("[package]\nname = \"shop\"\nversion = \"1.0.0\"\n[dependencies]\ncolors = {{ path = \"../colors\" }}\n{c}");
    folder.write("shop/kraken.toml", &shop(""));
    folder.write("shop/src/main.kr", "import \"colors\"\nfn main() { print(colors.red()) }\n");
    let fails = |inside: &str, args: &str, messages: &[&str]| {
        let (code, out, err) = folder.kraken(inside, args);
        assert!(code == Some(1) && messages.iter().all(|message| err.contains(message)), "{inside} {args}: {out}{err}");
        assert!(!err.contains("cannot find module"), "{err}");
    };

    // In the folder of the library, both have the same `kraken.toml`.
    let missing = "the C library `kr_test_number` wasn't found\n";
    folder.write("colors/kraken.toml", &toml(""));
    fails("colors", "test tests", &[missing, "to `folders` in `[c]` inside `kraken.toml`"]);
    folder.write("colors/kraken.toml", &toml("folders = [\"c\"]\n"));
    fails("colors", "test tests", &[missing, "inside `kraken.toml`\n"]);
    folder.write("colors/kraken.toml", &toml("folders = [\"vendor\"]\n"));
    assert_eq!(folder.kraken("colors", "test tests").0, Some(0));
    assert_eq!(folder.kraken("colors", "run examples/show.kr"), (Some(0), "31\n".to_string(), String::new()));
    assert_eq!(folder.kraken("colors", "check").0, Some(0));

    // A program doesn't get them, and they don't have to be there.
    let missing = "the C library `kr_test_number` wasn't found, and the library `colors` needs it";
    let only_for_tests = "The `folders` of `colors` are only for its own tests and examples";
    fails("shop", "run", &[missing, "to `folders` in `[c]` inside the `kraken.toml` of this program", only_for_tests]);
    folder.write("shop/kraken.toml", &shop("[c]\nfolders = [\"../colors/vendor\"]\n"));
    assert_eq!(folder.kraken("shop", "run"), (Some(0), "31\n".to_string(), String::new()));
    folder.write("colors/kraken.toml", &toml("folders = [\"gone\"]\n"));
    assert_eq!(folder.kraken("shop", "run"), (Some(0), "31\n".to_string(), String::new()));

    // Every mistake in the file of the library is shown itself, and not as a module that nobody finds.
    let gone = "the folder `gone` in `folders` does not exist";
    for args in ["test tests", "run examples/show.kr", "check examples/show.kr", "check"] {
        fails("colors", args, &[gone, "kraken.toml:9:12"]);
    }
}

/// Nothing in `[c]` of a library can lead out of its folder, or be an option for clang or a command in a message.
#[test]
fn c_code_stays_inside_of_a_library() {
    let folder = Folder::new();
    let header = "int one(void);\n";
    for file in ["c/a.c", "a.c", "@a.c", "c/@a.c", "c/-a.c", ".c/a.c", "../out/a.c", "c/a b.c"] {
        folder.write(&format!("colors/{file}"), "int one(void) { return 1; }\n");
    }
    for file in ["c/a.h", "../out/a.h", "-I../a.h", "-include/a.h"] {
        folder.write(&format!("colors/{file}"), header);
    }
    folder.write("colors/src/c.kr", "pub fn red() -> int { return 1 }\n");
    let outside = "can't be a part of a library";
    let no_folder = "the C code of a library needs a folder of its own";
    let out = folder.0.join("out").display().to_string();
    for (setting, message) in [
        ("include = [\"../out\"]", outside),
        ("include = [\"c/../../out\"]", outside),
        ("include = [\"c/..\"]", outside),
        ("include = [\"-I..\"]", outside),
        ("include = [\"-include\"]", outside),
        ("include = [\".c\"]", outside),
        ("include = [\"\"]", outside),
        ("include = [\".\"]", no_folder),
        ("include = [\"./\"]", no_folder),
        (&format!("include = [\"{out}\"]"), outside),
        ("sources = [\"../out/a.c\"]", outside),
        ("sources = [\"@a.c\"]", outside),
        ("sources = [\"c/@a.c\"]", outside),
        ("sources = [\"c/-a.c\"]", outside),
        ("sources = [\"c/a b.c\"]", outside),
        ("sources = [\"-fplugin=x.c\"]", outside),
        (&format!("sources = [\"{out}/a.c\"]"), outside),
        ("sources = [\"a.c\"]", no_folder),
        ("sources = [\"c/b.c\"]", "the file `c/b.c` in `sources` does not exist"),
        ("sources = [\"c/a.h\"]", "`sources` can only have `.c` and `.m` files"),
        ("link = [\"-Xclang\"]", "`link` needs only the name of a library"),
        ("link = [\"@file\"]", "`link` needs only the name of a library"),
        ("link = [\"a,-B,x\"]", "`link` needs only the name of a library"),
        ("link = [\"../out/a\"]", "`link` needs only the name of a library"),
        ("frameworks = [\"-specs=x\"]", "`frameworks` needs only the name of a framework"),
        ("brew = [\"raylib; true\"]", "`brew` needs only the name of a package"),
        ("brew = [\"ada/tap/raylib\"]", "`brew` needs only the name of a package"),
        ("apt = [\"-y\"]", "`apt` needs only the name of a package"),
        ("apt = [\"$(true)\"]", "`apt` needs only the name of a package"),
        ("flags = [\"-I..\"]", "unknown key `flags` in `[c]`"),
        ("include = [\"c\"]", "a library can't have the name `"),
    ] {
        let toml = format!("[package]\nname = \"colors\"\nversion = \"1.4.0\"\nkraken = \"{THIS}\"\n[c]\n{setting}\n");
        folder.write("colors/kraken.toml", &toml);
        let (code, out, err) = folder.kraken("colors", "check");
        assert!(code == Some(1) && err.contains(message), "{setting}: {code:?}\n{out}{err}");
    }
    for file in ["c/@a.c", "c/-a.c", "c/a b.c"] {
        fs::remove_file(folder.0.join("colors").join(file)).expect("is there");
    }
    assert_eq!(folder.kraken("colors", "check").0, Some(0));
    for (from, to) in [("colors/c/link.c", "../../out/a.c"), ("colors/c/deep", "../../out")] {
        symlink(to, folder.0.join(from)).expect("makes the link");
        let (code, _, err) = folder.kraken("colors", "check");
        assert!(code == Some(1) && err.contains("is a link, and a library can't have links"), "{from}: {err}");
        fs::remove_file(folder.0.join(from)).expect("is there");
    }
    // The folder itself can be a link too.
    fs::rename(folder.0.join("colors/c"), folder.0.join("moved")).expect("moves it");
    symlink("../moved", folder.0.join("colors/c")).expect("makes the link");
    let (code, _, err) = folder.kraken("colors", "check");
    assert!(code == Some(1) && err.contains("`c` is a link, and a library can't have links"), "{err}");
}

#[test]
fn wrong_libraries_are_refused() {
    check(include_str!("libraries/refused.txt"), 30);
}

/// `kraken test`, `fmt` and `lint --fix` in a program are about its own files.
#[test]
fn a_library_is_never_changed_or_tested() {
    let folder = Folder::new();
    let library = format!("[package]\nname = \"colors\"\nversion = \"1.4.0\"\nkraken = \"{THIS}\"\n");
    let colors = "import \"std/clock\"\npub fn red()->int{\n  let mut a=31\n  return a }\ntest \"theirs\" { assert(false) }\n";
    folder.write("colors/kraken.toml", &library);
    folder.write("colors/src/c.kr", colors);
    let program = "[package]\nname = \"shop\"\nversion = \"0.1.0\"\n[dependencies]\ncolors = { path = \"../colors\" }\n";
    folder.write("shop/kraken.toml", program);
    let main = "import \"colors\"\nimport \"std/clock\"\n\nfn main() {\n    let mut a = colors.red()\n    print(a)\n}\n";
    folder.write("shop/src/main.kr", &format!("{main}\ntest \"ours\" {{ assert(colors.red()==31) }}\n"));

    let (code, out, err) = folder.kraken("shop", "test");
    assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
    assert!(out.contains(":: ours") && out.contains("1 passed, 0 failed") && !out.contains("theirs"), "{out}");
    for command in ["fmt", "lint --fix"] {
        let (code, out, err) = folder.kraken("shop", command);
        assert_eq!((code, err.as_str()), (Some(0), ""), "{command}: {out}");
        assert!(!out.contains("colors"), "{command}: {out}");
    }
    let own = fs::read_to_string(folder.0.join("shop/src/main.kr")).expect("is there");
    assert!(own.contains("let a = colors.red()") && own.contains("colors.red() == 31") && !own.contains("clock"), "{own}");
    assert_eq!(fs::read_to_string(folder.0.join("colors/src/c.kr")).expect("is there"), colors);
}

/// `kraken lint` checks each file by itself, but a library that can't be used is only one mistake.
#[test]
fn lint_with_a_wrong_library() {
    let folder = Folder::new();
    folder.write("shop/kraken.toml", "[package]\nname = \"shop\"\nversion = \"0.1.0\"\n[dependencies]\ncolors = { path = \"../colors\" }\n");
    lint_finds_the_library(&folder);
    for dependencies in ["[ dependencies ]\ncolors.path = \"../colors\"\n", "[ dependencies . colors ]\npath = \"../colors\"\n"] {
        folder.write("shop/kraken.toml", &format!("[package]\nname = \"shop\"\nversion = \"0.1.0\"\n{dependencies}"));
        lint_finds_the_library(&folder);
    }
    // The folder is there now, but it is no library.
    folder.write("colors/src/c.kr", "");
    lint_finds_the_library(&folder);
}

#[track_caller]
fn lint_finds_the_library(folder: &Folder) {
    // Nobody imports it.
    let main = "import \"m\"\nfn main() { let mut a = m.one()\n print(a) }\n";
    folder.write("shop/src/main.kr", main);
    folder.write("shop/src/m/m.kr", "import \"n\"\npub fn one() -> int { return n.one() }\n");
    folder.write("shop/src/n/n.kr", "pub fn one() -> int { return 1 }\n");
    for args in ["lint", "lint --fix"] {
        let (code, out, _) = folder.kraken("shop", args);
        assert_eq!(code, Some(1), "{out}");
        assert!(out.contains("../colors") && out.matches("error: ").count() == 1, "{out}");
        assert!(out.contains("1 error, 0 warnings"), "{out}");
    }
    assert_eq!(fs::read_to_string(folder.0.join("shop/src/main.kr")).expect("is there"), main);
    let (code, out, _) = folder.kraken("shop", "lint --error-format=json");
    assert_eq!((code, out.matches("\"severity\"").count()), (Some(1), 1), "{out}");
}

/// The names in C are made of the words for the libraries, so they don't depend on the folder. The finished program and
/// its crashes don't show where the library was.
#[test]
fn no_path_of_this_computer() {
    let case = include_str!("libraries/work.txt").split("=== ").find(|case| case.starts_with("two_with_one_name\n"));
    let made = || {
        let (folder, _) = set_up(case.expect("this case is there"));
        let (code, c, err) = folder.kraken("shop", "emit-c src/main.kr");
        assert_eq!((code, err.as_str()), (Some(0), ""));
        let (code, _, err) = folder.kraken("shop", "build");
        assert_eq!((code, err.as_str()), (Some(0), ""));
        let program = fs::read(folder.0.join("shop/target/shop")).expect("was built");
        let own = folder.0.file_name().expect("has a name").to_str().expect("is plain").to_string();
        assert!(!text(&program).contains(&own), "the program knows {own}");
        c
    };
    let c = made();
    assert!(c == made(), "the C code depends on the folder");

    // Each of the two types with one name is freed as what it is.
    let folder = Folder::new();
    folder.write("main.c", &c);
    let flags = "-std=c11 -fwrapv -fexceptions -O1 -g -fsanitize=address,undefined -fno-sanitize-recover=undefined main.c -lm -pthread -o main";
    let built = Command::new("clang").args(flags.split(' ')).current_dir(&folder.0).output().expect("starts clang");
    assert!(built.status.success(), "{}", text(&built.stderr));
    // Only Linux can find memory that is never freed.
    let leaks = format!("detect_leaks={}", u8::from(cfg!(target_os = "linux")));
    let output = Command::new(folder.0.join("main")).env("ASAN_OPTIONS", leaks).output().expect("starts");
    let (out, err) = (text(&output.stdout), text(&output.stderr));
    assert_eq!(out, "Color(code: 7) Color(name: \"red\", parts: [1, 2, 3])\n14 600\n-1\n", "{err}");
    assert!(!err.contains("Sanitizer") && !err.contains("runtime error"), "{err}");
}

/// `kraken docs` knows the public names of the libraries that a project uses, with the comments above them.
#[test]
fn docs_of_libraries() {
    let case = "--- colors/kraken.toml
library colors
--- colors/src/color.kr
/// Mixes colours. They are never wrong.

/// The most that a part can be.
pub const MOST = 255

const HIDDEN = 1

/// A colour.
///
/// # Example
///
///     let c = Color(red: 1)
pub struct Color {
    /// From 0 | 1 on.
    pub red: int
    secret: int

    /// Both at once.
    pub fn mix(&self, other: &Color) -> Color { return Color(red: self.red + other.red, secret: self.hidden()) }

    fn hidden(&self) -> int { return self.secret + HIDDEN }
}

pub enum Problem { Missing(name: str), Broken }

/// What stands around it.
pub const AROUND: &str = \"( a  b, ) // c\"

/// The help.
pub const HELP = \"\"\"
    one ( two
    ```
    \"\"\"

/// A point.
pub struct Point { pub x: int, pub y: int }

const USUAL = 8080

const SUM = 1 + 2

/// Where to go.
pub struct Way {
    /// The door.
    pub port: int = USUAL
    pub parts: [int] = [1, 2]
    pub size: int = SUM * 2
    hidden: int = 1
}

/// Goes there.
pub fn go(to: &str, port: int = USUAL, most: int = MOST) -> int { return port + most }

/// Makes one.
///
/// ```
/// # not a heading
pub fn make[T](
    // the first one, with ( and {
    red: int /* one */, // é
    parts: &[T], /* all, */
) -> Color? {
    return none
}
--- colors/src/names/names.kr
/// Finds \u{1b}[31ma name.\u{7}
pub fn find(name: &str) -> int { return 1 }
--- shop/kraken.toml
program shop
[dependencies]
colors = { path = \"../colors\" }
--- shop/src/main.kr
fn main() {}
--- http/kraken.toml
library http
--- http/src/http.kr
/// My own.
pub fn get(address: &str) -> str { return str(address) }
--- next_to_std/kraken.toml
program next_to_std
[dependencies]
http = { path = \"../http\" }
--- next_to_std/src/main.kr
fn main() {}
--- broken/kraken.toml
program broken
[dependencies]
colors = { path = \"../nowhere\" }
--- broken/src/main.kr
fn main() {}
$ ";
    let (folder, _) = set_up(case);
    let docs = |inside: &str, name: &str| folder.kraken(inside, &format!("docs {name}"));
    let end = "\n\nFrom colors. A whole page: `kraken docs --page colors`\n";
    let color = "## colors.Color\n\n```kraken\nstruct Color\n```\n\nA colour.\n\n**Example**\n\n    let c = Color(red: 1)\n\n\
                 | Field | Meaning |\n| :--- | :--- |\n| `red: int` | From 0 \\| 1 on. |\n\n\
                 The methods of `Color`:\n\n```kraken\nfn mix(&self, other: &Color) -> Color\n```";
    assert_eq!(docs("shop", "Color"), (Some(0), format!("{color}{end}"), String::new()));
    let make = "## colors.make\n\n```kraken\nfn make[T](red: int, parts: &[T]) -> Color?\n```\n\nMakes one.\n\n\
                ```\n# not a heading\n```";
    assert_eq!(docs("shop/src", "colors.make").1, format!("{make}{end}"));
    assert!(docs("shop", "MOST").1.starts_with("## colors.MOST\n\n```kraken\nconst MOST = 255\n```\n\nThe most"));
    assert!(docs("shop", "Problem").1.contains("\n| `Missing(name: str)` |  |\n| `Broken` |  |\n"));
    assert!(docs("shop", "AROUND").1.contains("\nconst AROUND: &str = \"( a  b, ) // c\"\n```\n\nWhat stands around it.\n"));
    assert!(docs("shop", "HELP").1.contains("\nconst HELP = \"\"\"...\n```\n\nThe help.\n"));
    // The comment of a type isn't about what stands on the same line.
    let point = docs("shop", "Point").1;
    assert!(point.contains("\nA point.\n") && point.contains("\n| `x: int` |  |\n| `y: int` |  |\n"), "{point}");
    // A default value: a private constant shows its value, and a public one its name.
    let way = docs("shop", "Way").1;
    let fields = "\n| `port: int = 8080` | The door. |\n| `parts: [int] = [1, 2]` |  |\n| `size: int = (1 + 2) * 2` |  |\n";
    assert!(way.contains(fields) && !way.contains("hidden"), "{way}");
    let go = docs("shop", "colors.go").1;
    assert!(go.contains("\nfn go(to: &str, port: int = 8080, most: int = MOST) -> int\n"), "{go}");
    let find = docs("shop", "names.find").1;
    assert!(find.starts_with("## colors/names.find\n") && find.contains("\nFinds \u{fffd}[31ma name.\u{fffd}\n"), "{find:?}");
    assert!(docs("shop", "--page").1.ends_with("\n- `colors`: Mixes colours.\n- `colors/names`\n"));
    for private in ["HIDDEN", "colors.Color.hidden"] {
        assert_eq!(docs("shop", private).0, Some(1), "{private}");
    }
    // If a library can't be read, the rest is there, and every answer says it.
    let left_out = "\nThe libraries of this project can't be read, `kraken check` says why.\n";
    for (name, start) in [("parse_int", "## str.parse_int\n"), ("--page", "To see a page: ")] {
        let (code, found, err) = docs("broken", name);
        let is_right = found.starts_with(start) && found.ends_with(left_out);
        assert!(code == Some(0) && is_right && err.is_empty(), "{found}{err}");
    }
    // A library with the name of a module in `std/`.
    let headings = |name: &str| {
        let found = docs("next_to_std", name).1;
        found.lines().filter(|line| line.starts_with('#')).map(str::to_string).collect::<Vec<_>>()
    };
    assert_eq!(headings("http.get"), ["## http.get", "## std/http.get"]);
    assert_eq!(headings("std/http.get"), ["## std/http.get"]);
    assert_eq!(headings("std/http.Call.get"), ["## std/http.Call.get"]);
    let wrong = docs("next_to_std", "std/http.zzzzzz").2;
    assert_eq!(wrong, "error: the docs have no `zzzzzz` for `std/http`\nhelp: `kraken docs std/http` shows what is there\n");
    assert_eq!([&headings("--page http")[0], &headings("--page std/http")[0]], ["# http", "# std/http"]);
    let (code, _, err) = docs("broken", "colors.Color.mix");
    assert!(code == Some(1) && err.ends_with("The libraries of this project can't be read, `kraken check` says why\n"), "{err}");
}
