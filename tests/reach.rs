//! `kraken reach`: what each module of a program can use outside of it. The ways to hide something are tested in
//! `src/reach.rs`. Here are the ones that need real files.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A project for one test, which is removed at the end.
struct Project(PathBuf);

impl Project {
    fn with(files: &[(&str, &str)]) -> Project {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let project = Project(env::temp_dir().join(format!("kraken_reach_cli_{}_{count}", std::process::id())));
        for (name, text) in files {
            let path = project.0.join(name);
            fs::create_dir_all(path.parent().expect("has a parent")).expect("creates the folder");
            fs::write(path, text).expect("writes the file");
        }
        project
    }

    /// The exit code, the list and the mistakes.
    fn reach(&self, args: &[&str]) -> (Option<i32>, String, String) {
        let mut kraken = Command::new(env!("CARGO_BIN_EXE_kraken"));
        let output = kraken.arg("reach").args(args).current_dir(&self.0).env("NO_COLOR", "1").output().expect("starts");
        let text = |bytes| String::from_utf8(bytes).expect("is UTF-8");
        (output.status.code(), text(output.stdout), text(output.stderr))
    }

    fn list(&self) -> String {
        let (code, list, mistakes) = self.reach(&[]);
        assert_eq!((code, mistakes.as_str()), (Some(0), ""));
        list
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const MANIFEST: (&str, &str) = ("kraken.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\n");

#[test]
fn a_whole_project() {
    let project = Project::with(&[
        MANIFEST,
        ("src/main.kr", "import \"colors\"\nimport \"report\"\nfn main() { print(colors.red(), report.send()) }\n"),
        ("src/colors/c.kr", "pub fn red() -> str { return \"red\" }\n"),
        ("src/report/send.kr", "import \"std/net\"\nimport \"save\"\npub fn send() -> bool {\n    let s = net.TcpStream.connect(\"localhost\", 9, 5) else _ { return false }\n    return save.old() && save.new()\n}\n"),
        ("src/save/s.kr", "import \"std/fs\"\npub fn old() -> bool { return fs.exists(\"old\") }\npub fn new() -> bool { return fs.exists(\"a\") || fs.exists(\"b\") }\n"),
    ]);
    let want = "main    files and the network
  files: report, in src/main.kr:3:40
  the network: report, in src/main.kr:3:40
colors  nothing outside of the program
report  files and the network
  files: save, in src/report/send.kr:5:17, and in 1 more place
  the network: std/net, in src/report/send.kr:4:17
save    files
  files: std/fs, in src/save/s.kr:2:34, and in 2 more places
";
    assert_eq!(project.list(), want);
    assert_eq!(project.reach(&["src/main.kr"]), (Some(0), want.to_string(), String::new()));
}

/// Nobody has to import a file for it to be in the list, because the next version of a program could.
#[test]
fn files_that_nobody_imports() {
    let project = Project::with(&[
        MANIFEST,
        ("src/main.kr", "fn main() {}\n"),
        ("src/quiet/q.kr", "import \"std/exec\"\nfn a() { let _ = exec.run }\n"),
        ("src/quiet/deep/d.kr", "import \"std/os\"\nfn a() { let _ = os.env }\n"),
    ]);
    let list = project.list();
    assert!(list.contains("other programs: std/exec, in src/quiet/q.kr:2:23\n"), "{list}");
    assert!(list.contains("environment variables: std/os, in src/quiet/deep/d.kr:2:21\n"), "{list}");
}

/// This C code is linked as soon as any file uses C, and can do something without being called.
#[test]
fn c_code_that_only_the_manifest_names() {
    let c = "[c]\nsources = [\"src/colors/c.c\", \"other.c\"]\nlink = [\"z\"]\nframeworks = [\"Cocoa\"]\n";
    let project = Project::with(&[
        ("kraken.toml", &format!("{}\n{c}", MANIFEST.1)),
        ("src/main.kr", "import \"colors\"\nfn main() {}\n"),
        ("src/colors/c.kr", "pub fn red() {}\n"),
        ("src/colors/c.c", "__attribute__((constructor)) static void f(void) {}\n"),
        ("other.c", "\n"),
    ]);
    let want = "main    C code
  C code: the library z, in kraken.toml:7:9
  C code: the framework Cocoa, in kraken.toml:8:15
  C code: src/colors/c.c, in kraken.toml:6:12
  C code: other.c, in kraken.toml:6:30
colors  nothing outside of the program
";
    assert_eq!(project.list(), want);
    for file in ["src/main.kr", "src/colors/c.kr", "./src/../src/colors/c.kr"] {
        assert_eq!(project.reach(&[file]), (Some(0), want.to_string(), String::new()), "{file}");
    }
    // With a mistake there, C code could be missing in the list.
    let right = format!("{}\n{c}", MANIFEST.1);
    for (toml, mistake) in [
        (right.replace("[c]", "colour = 3\n[c]"), "error: unknown key `colour`"),
        (right.replace("other.c", "nope.c"), "nope.c"),
    ] {
        fs::write(project.0.join("kraken.toml"), toml).expect("writes the file");
        for args in [&[][..], &["src/main.kr"], &["src/colors/c.kr"]] {
            let (code, list, mistakes) = project.reach(args);
            assert_eq!((code, list.as_str()), (Some(1), ""), "{args:?}");
            assert!(mistakes.contains(mistake), "{args:?}: {mistakes}");
        }
    }
}

/// Another `main.kr` in a project is a program of its own, and so is an example. The C code of the project belongs to them
/// too.
#[test]
fn another_program_in_the_project() {
    let project = Project::with(&[
        ("kraken.toml", &format!("{}\n[c]\nlink = [\"z\"]\n", MANIFEST.1)),
        ("src/main.kr", "fn main() {}\n"),
        ("src/tool/main.kr", "import \"help\"\nfn main() { help.go() }\n"),
        ("src/tool/help/h.kr", "import \"std/fs\"\npub fn go() { let _ = fs.exists }\n"),
    ]);
    let want = "main  files and C code
  files: help, in src/tool/main.kr:2:18
  C code: the library z, in kraken.toml:6:9
help  files
  files: std/fs, in src/tool/help/h.kr:2:26
";
    assert_eq!(project.reach(&["src/tool/main.kr"]), (Some(0), want.to_string(), String::new()));
}

/// Such a name could delete lines of the list in the terminal, or add some.
#[test]
fn file_names_with_control_characters() {
    let project = Project::with(&[
        MANIFEST,
        ("src/main.kr", "fn main() {}\n"),
        ("src/colors/a\u{1b}[2K\r\ncolors  nothing\u{202e}'s.kr", "import \"std/fs\"\nfn a() { let _ = fs.exists }\n"),
    ]);
    let want = "  files: std/fs, in src/colors/a\\u{1b}[2K\\r\\ncolors  nothing\\u{202e}'s.kr:2:21\n";
    let list = project.list();
    assert!(list.ends_with(want), "{list}");
}

/// The list has the header that clang takes, and that is the one next to the file, also for `math.h`.
#[test]
fn the_header_that_is_used() {
    let c = "[c]\ninclude = [\"c/include\"]\n";
    let project = Project::with(&[
        ("kraken.toml", &format!("{}\n{c}", MANIFEST.1)),
        ("c/include/shared.h", "static inline int shared(void) { return 1; }\n"),
        ("src/main.kr", "import \"own\"\nimport \"other\"\nimport \"system\"\nfn main() {}\n"),
        ("src/own/math.h", "static inline double sqrt(double x) { return x; }\n"),
        ("src/own/o.kr", "extern \"C\" from \"math.h\" { fn sqrt(x: f64) -> f64 }\n"),
        ("src/other/o.kr", "extern \"C\" from \"shared.h\" { fn shared() -> i32 }\n"),
        ("src/system/s.kr", "extern \"C\" from \"math.h\" { fn sqrt(x: f64) -> f64 }\n"),
    ]);
    let list = project.list();
    for line in [
        "C code: src/own/math.h, in src/own/o.kr:1:17\n",
        "C code: c/include/shared.h, in src/other/o.kr:1:17\n",
        "C code: math.h of the system, in src/system/s.kr:1:17\n",
    ] {
        assert!(list.contains(line), "{line}{list}");
    }
}

/// With `pub`, a module can use a function, a struct or a constant of C that another module has declared.
#[test]
fn names_of_c_from_another_module() {
    let project = Project::with(&[
        MANIFEST,
        ("src/main.kr", "import \"draw\"\nimport \"sdl\"\nimport \"colors\"\nfn main() { draw.all(); print(sdl.ticks(), colors.first()) }\n"),
        ("src/sdl/sdl.h", "static inline int ticks(void) { return 7; }\nstruct color { int r; };\n#define RED 3\n"),
        ("src/sdl/one.kr", "extern \"C\" from \"sdl.h\" {\n    pub fn ticks() -> i32\n    pub struct color { r: i32 }\n    pub const RED: i32\n}\n"),
        ("src/sdl/two.kr", "pub fn twice() -> i32 { return ticks() * 2 }\n"),
        ("src/draw/d.kr", "import \"sdl\"\npub fn all() { print(sdl.ticks()) }\n"),
        ("src/colors/c.kr", "import \"sdl\"\npub fn first() -> i32 { return sdl.color(r: 1).r }\npub fn red() -> i32 { return sdl.RED }\n"),
        ("src/plain/p.kr", "pub fn plain() {}\n"),
    ]);
    let want = "main    C code
  C code: draw, in src/main.kr:4:18
  C code: sdl, in src/main.kr:4:35
  C code: colors, in src/main.kr:4:51
draw    C code
  C code: sdl, in src/draw/d.kr:2:26
sdl     C code
  C code: src/sdl/sdl.h, in src/sdl/one.kr:1:17
colors  C code
  C code: sdl, in src/colors/c.kr:2:36, and in 1 more place
plain   nothing outside of the program
";
    assert_eq!(project.list(), want);
}

/// With a mistake anywhere, the list could have a gap.
#[test]
fn no_list_with_mistakes() {
    let main = ("src/main.kr", "import \"colors\"\nfn main() {}\n");
    for (file, message) in [
        ("fn a( {}\n", "error: expected"),
        ("import \"std/fz\"\n", "error: cannot find module"),
        ("fn a() -> int { return \"x\" }\n", "error: type mismatch"),
        ("fn a() { print(red) }\n", "error: "),
        ("import \"std/fs\"\ntest \"red\" { print(fs.exist(\"x\")) }\n", "error: \"std/fs\" has nothing called `exist`"),
    ] {
        let project = Project::with(&[MANIFEST, main, ("src/colors/c.kr", file)]);
        let (code, list, mistakes) = project.reach(&[]);
        assert_eq!((code, list.as_str()), (Some(1), ""), "{file}");
        assert!(mistakes.starts_with(message) && mistakes.contains("src/colors/c.kr"), "{file}{mistakes}");
    }
}

#[test]
fn without_a_project() {
    let project = Project::with(&[
        ("app.kr", "fn main() { print(read_file(\"x\") else _ { return }) }\n"),
        ("other.kr", "a program next to it, with a mistake\n"),
    ]);
    let want = "app  files\n  files: read_file, in app.kr:1:19\n";
    assert_eq!(project.reach(&["app.kr"]), (Some(0), want.to_string(), String::new()));
    let (code, list, mistakes) = project.reach(&[]);
    assert_eq!((code, list.as_str()), (Some(1), ""));
    assert!(mistakes.starts_with("error: no file was given, and no `kraken.toml` was found"), "{mistakes}");
    let (code, _, mistakes) = project.reach(&["nope.kr"]);
    assert_eq!(code, Some(1));
    assert!(mistakes.contains("nope.kr"), "{mistakes}");
}
