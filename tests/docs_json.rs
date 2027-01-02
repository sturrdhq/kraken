//! `kraken docs --json`, which the website makes the page of a library from: in its folder, and from packs of git, as the
//! website has them. There it runs without a home folder and without a network.

use std::env;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

#[path = "../src/json.rs"]
#[allow(dead_code)]
mod json;
use json::Json;

mod common;
use common::text;

const THIS: &str = concat!(env!("CARGO_PKG_VERSION_MAJOR"), ".", env!("CARGO_PKG_VERSION_MINOR"));

/// Repositories by their address, and an empty folder `job` like the one on the website.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Folder {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let path = env::temp_dir().join(format!("kraken_docs_json_{}_{count}", std::process::id()));
        fs::create_dir_all(path.join("job")).expect("creates the folder");
        Folder(path.canonicalize().expect("is there"))
    }

    fn write(&self, name: &str, text: impl AsRef<[u8]>) {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().expect("has a parent")).expect("creates the folder");
        fs::write(path, text).expect("writes the file");
    }

    fn git(&self, address: &str, args: &[&str], input: &str) -> Vec<u8> {
        let mut git = Command::new("git");
        for (name, value) in [("NAME", "Ada"), ("EMAIL", "ada@example.com"), ("DATE", "1767312000 +0000")] {
            git.env(format!("GIT_AUTHOR_{name}"), value).env(format!("GIT_COMMITTER_{name}"), value);
        }
        git.env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null").current_dir(self.0.join(address)).args(args);
        let mut running = git.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().expect("starts git");
        running.stdin.take().expect("a pipe").write_all(input.as_bytes()).expect("git reads it");
        let said = running.wait_with_output().expect("git ends");
        assert!(said.status.success(), "git {args:?}: {}", text(&said.stderr));
        said.stdout
    }

    /// Writes the files of a library, each after a line `--- src/colors.kr`, and a commit with a tag.
    fn publish(&self, address: &str, version: &str, files: &str) {
        for part in files.split("--- ").skip(1) {
            let (path, content) = part.split_once('\n').expect("a path and a text");
            self.write(&format!("{address}/{path}"), content.replace("$THIS", THIS));
        }
        self.git(address, &["init", "--quiet"], "");
        self.git(address, &["add", "--all"], "");
        self.git(address, &["commit", "--quiet", "--message=new"], "");
        self.git(address, &["tag", "--annotate", &format!("v{version}"), "--message=new"], "");
    }

    /// What the website has loaded: one pack for each, without the content of large files.
    fn packs(&self, libraries: &[(&str, &str)]) {
        let mut all = Vec::new();
        for (address, version) in libraries {
            let tag = text(&self.git(address, &["rev-parse", &format!("v{version}")], "")).trim().to_string();
            let pack = self.git(address, &["pack-objects", "--quiet", "--stdout", "--revs", "--filter=blob:limit=1m"], &(tag.clone() + "\n"));
            all.extend(format!("{address} {version} {tag} {}\n", pack.len()).into_bytes());
            all.extend(pack);
        }
        self.write("job/packs", all);
    }

    /// The code, and what it printed. `inside` is the folder.
    fn kraken(&self, inside: &str, args: &[&str]) -> (Option<i32>, String, String) {
        let mut kraken = Command::new(env!("CARGO_BIN_EXE_kraken"));
        kraken.env_clear().env("PATH", env::var_os("PATH").expect("a path")).env("TMPDIR", self.0.join("job"));
        kraken.env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_TERMINAL_PROMPT", "0");
        let said = kraken.current_dir(self.0.join(inside)).args(args).output().expect("starts kraken");
        let left: Vec<_> = fs::read_dir(self.0.join("job")).expect("a folder").flatten().map(|entry| entry.file_name()).filter(|name| name != "packs").collect();
        assert!(left.is_empty(), "{left:?} is left in the folder");
        (said.status.code(), text(&said.stdout), text(&said.stderr))
    }

    fn json(&self, inside: &str, args: &[&str]) -> Json {
        let (code, out, err) = self.kraken(inside, args);
        assert_eq!((code, err.as_str()), (Some(0), ""), "{out}");
        Json::parse(&out).expect("is valid JSON")
    }

    fn json_of_packs(&self, libraries: &[(&str, &str)]) -> Json {
        self.packs(libraries);
        self.json("job", &["docs", "--json", "--packs", "packs"])
    }

    fn mistake(&self, libraries: &[(&str, &str)]) -> String {
        self.packs(libraries);
        let (code, out, err) = self.kraken("job", &["docs", "--json", "--packs", "packs"]);
        assert_eq!((code, out.as_str()), (Some(1), ""), "{err}");
        assert!(!err.contains(self.0.to_str().expect("is plain")), "the author sees a path of the server: {err}");
        err
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The same without what is different for each way to get it.
fn without(json: &Json, keys: &[&str]) -> Json {
    let Json::Obj(entries) = json else { panic!("no object") };
    Json::Obj(entries.iter().filter(|(key, _)| !keys.contains(&key.as_str())).cloned().collect())
}

/// One entry for each line, to see what is different.
fn lines(json: &Json) -> String {
    json.to_string().replace("},{", "},\n{").replace("],\"", "],\n\"").replace("[{", "[\n{")
}

const SHAPES: &str = include_str!("docs_json/shapes.txt");
const LOG: &str = include_str!("docs_json/log.txt");

#[test]
fn everything_about_a_library() {
    let folder = Folder::new();
    folder.publish("example.com/ada/log", "0.2.0", LOG);
    folder.publish("example.com/ada/shapes", "1.2.3", SHAPES);
    let found = folder.json_of_packs(&[("example.com/ada/shapes", "1.2.3"), ("example.com/ada/log", "0.2.0")]);
    let expected = include_str!("docs_json/shapes.json").replace("$THIS", THIS);
    let expected = Json::parse(&expected).expect("is valid JSON");
    let [found_lines, expected_lines] = [&found, &expected].map(|json| lines(&without(json, &["commit", "checksum"])));
    assert!(found_lines == expected_lines, "found:\n{found_lines}\n\nexpected:\n{expected_lines}");
    // The tag leads to an object of its own, and this is the commit.
    let commit = text(&folder.git("example.com/ada/shapes", &["rev-parse", "v1.2.3^{commit}"], ""));
    assert_eq!(found.get("commit").as_str(), Some(commit.trim()));
    assert!(found.get("checksum").as_str().is_some_and(|sum| sum.starts_with("sha256:") && sum.len() == 71), "{}", found.get("checksum"));
}

/// The website runs this where no program can have a socket, not even a pair that leads nowhere.
#[test]
#[cfg(target_os = "linux")]
fn without_any_socket() {
    let folder = Folder::new();
    folder.publish("example.com/ada/log", "0.2.0", LOG);
    folder.write("refuse.c", "#include <errno.h>\n#include <unistd.h>\nstatic int no(void) { write(2, \"SOCKET\\n\", 7); errno = EACCES; return -1; }\nint socket(int a, int b, int c) { (void)a, (void)b, (void)c; return no(); }\nint socketpair(int a, int b, int c, int d[2]) { (void)a, (void)b, (void)c, (void)d; return no(); }\n");
    let made = Command::new("clang").args(["-shared", "-fPIC", "-o", "refuse.so", "refuse.c"]).current_dir(&folder.0).status();
    assert!(made.expect("starts clang").success());
    folder.packs(&[("example.com/ada/log", "0.2.0")]);
    let mut kraken = Command::new(env!("CARGO_BIN_EXE_kraken"));
    kraken.args(["docs", "--json", "--packs", "packs"]).current_dir(folder.0.join("job")).env("TMPDIR", folder.0.join("job"));
    let said = kraken.env("LD_PRELOAD", folder.0.join("refuse.so")).output().expect("starts kraken");
    assert!(said.status.success() && said.stderr.is_empty(), "{}", text(&said.stderr));
    assert!(Json::parse(&text(&said.stdout)).is_ok_and(|json| json.get("modules").as_arr().len() == 2), "{}", text(&said.stdout));
}

#[test]
fn libraries_that_are_missing() {
    let folder = Folder::new();
    folder.publish("example.com/ada/log", "0.2.0", &LOG.replace("[package]", "[dependencies]\nsigns = { git = \"example.com/ada/signs\", version = \"1.0.0\" }\n\n[package]"));
    folder.publish("example.com/ada/signs", "1.0.0", &LOG.replace("\"log\"", "\"signs\"").replace("0.2.0", "1.0.0"));
    folder.publish("example.com/ada/shapes", "1.2.3", SHAPES);
    let needs = |json: &Json| json.get("needs").as_arr().iter().map(|one| format!("{} {}", one.get("address").as_str().unwrap_or("-"), one.get("version").as_str().unwrap_or("-"))).collect::<Vec<_>>();
    let all = [("example.com/ada/shapes", "1.2.3"), ("example.com/ada/log", "0.2.0"), ("example.com/ada/signs", "1.0.0")];
    for (count, expected) in [(1, vec!["example.com/ada/log 0.2.0"]), (2, vec!["example.com/ada/signs 1.0.0"]), (3, vec![])] {
        let found = folder.json_of_packs(&all[..count]);
        assert_eq!(needs(&found), expected);
        assert_eq!(found.get("reach").is_null(), count < 3);
        assert_eq!(found.get("modules").as_arr().len(), 2);
        // Where a name is from is only known once its library is there.
        let text = found.get("modules").to_string();
        assert_eq!(text.contains("example.com/ada/log/src/log.kr"), count > 1, "{text}");
    }
}

#[test]
fn files_that_are_too_large_for_the_website() {
    let folder = Folder::new();
    folder.write("example.com/ada/log/vendor/big.a", vec![1; 1_200_000]);
    folder.publish("example.com/ada/log", "0.2.0", LOG);
    let found = folder.json_of_packs(&[("example.com/ada/log", "0.2.0")]);
    assert_eq!(found.get("left_out").to_string(), r#"["vendor/big.a"]"#);
    assert!(!found.get("checksum").is_null(), "the file doesn't count");

    // A C file counts.
    let folder = Folder::new();
    folder.write("example.com/ada/log/c/large.c", "int large;\n".repeat(120_000));
    let toml = "[c]\nsources = [\"c/large.c\"]\n\n[package]";
    folder.publish("example.com/ada/log", "0.2.0", &LOG.replace("[package]", toml));
    let found = folder.json_of_packs(&[("example.com/ada/log", "0.2.0")]);
    assert_eq!(found.get("left_out").to_string(), r#"["c/large.c"]"#);
    assert!(found.get("checksum").is_null());
    assert_eq!(found.get("reach").to_string(), r#"["files","c"]"#);

    let folder = Folder::new();
    folder.write("example.com/ada/log/src/words.kr", "// words\n".repeat(150_000));
    folder.publish("example.com/ada/log", "0.2.0", LOG);
    let why = folder.mistake(&[("example.com/ada/log", "0.2.0")]);
    assert!(why.contains("`src/words.kr` of example.com/ada/log 0.2.0 is larger than 1 MB"), "{why}");
}

#[test]
fn a_library_with_a_mistake() {
    for (from, to, expected) in [
        ("return found", "return fond", "src/log.kr:"),
        ("version = \"0.2.0\"", "version = \"0.3.0\"", "the tag is `v0.2.0`, but `kraken.toml` says 0.3.0"),
        ("--- src/log.kr", "--- src/log/log.kr", "the folder `src/log` has the name of the library itself"),
        ("description", "licence", "did you mean `license`?"),
        ("[package]", "[dependencies]\na = { path = \"../a\" }\n[package]", "only on the computer of its author"),
        ("--- src/log.kr", "--- src/main.kr\nfn main() {}\n--- src/log.kr", "is a program and not a library"),
        ("\"MIT\"", "\"see below!\"", "`license` must be the short name of a license"),
        ("# log", &"a long README\n".repeat(72_000), "more than 1 MB of text"),
    ] {
        let folder = Folder::new();
        assert!(LOG.contains(from), "{from}");
        folder.publish("example.com/ada/log", "0.2.0", &LOG.replacen(from, to, 1));
        let why = folder.mistake(&[("example.com/ada/log", "0.2.0")]);
        assert!(why.contains(expected), "{from}: {why}");
    }
    // Something that isn't a pack at all, or only a part of one.
    let folder = Folder::new();
    folder.publish("example.com/ada/log", "0.2.0", LOG);
    folder.packs(&[("example.com/ada/log", "0.2.0")]);
    let whole = fs::read(folder.0.join("job/packs")).expect("is there");
    let start = whole.iter().position(|&b| b == b'\n').expect("a line") + 1;
    let first = text(&whole[..start]);
    let length = first.trim().rsplit(' ').next().expect("a length");
    let broken = first.replace(length, "4") + "PACK";
    let cases = [
        (Vec::new(), "it has no pack"),
        (b"PACK".to_vec(), "the line before a pack has no end"),
        (whole[..whole.len() - 1].to_vec(), "before a pack is wrong"),
        (first.replace("example.com", "-example").into_bytes(), "can't be read"),
        (broken.into_bytes(), "could not read example.com/ada/log 0.2.0"),
    ];
    for (data, expected) in cases {
        folder.write("job/packs", data);
        let (code, out, err) = folder.kraken("job", &["docs", "--json", "--packs", "packs"]);
        assert_eq!((code, out.as_str()), (Some(1), ""));
        assert!(err.contains(expected), "{expected}: {err}");
    }
}

/// The author sees the same before anything is published.
#[test]
fn the_same_in_the_folder_of_the_library() {
    let folder = Folder::new();
    folder.publish("example.com/ada/log", "0.2.0", LOG);
    let different = ["address", "commit", "checksum", "modules"];
    let (packs, here) = (folder.json_of_packs(&[("example.com/ada/log", "0.2.0")]), folder.json("example.com/ada/log", &["docs", "--json"]));
    assert_eq!(lines(&without(&here, &different)), lines(&without(&packs, &different)));
    for key in ["address", "commit", "checksum"] {
        assert!(here.get(key).is_null(), "{key}");
    }
    // Only the address in front of a file is different.
    let modules = packs.get("modules").to_string().replace("\"example.com/ada/log/src/", "\"src/");
    assert_eq!(here.get("modules").to_string(), modules);

    folder.write("example.com/ada/log/src/log.kr", "pub fn wrong() -> int { return true }\n");
    let (code, out, err) = folder.kraken("example.com/ada/log", &["docs", "--json"]);
    assert_eq!((code, out.as_str()), (Some(1), ""));
    assert!(err.contains("src/log.kr:1:"), "{err}");

    folder.write("shop/kraken.toml", "[package]\nname = \"shop\"\nversion = \"0.1.0\"\n");
    folder.write("shop/src/main.kr", "fn main() {}\n");
    let (code, _, err) = folder.kraken("shop", &["docs", "--json"]);
    assert_eq!(code, Some(1));
    assert!(err.contains("`shop` is a program, and only a library has public names for others"), "{err}");
    for args in [&["docs", "--packs", "packs"][..], &["docs", "--json", "list"], &["docs", "--json", "--packs"]] {
        let (code, out, err) = folder.kraken("job", args);
        assert_eq!((code, out.as_str()), (Some(1), ""));
        assert!(err.starts_with("usage: kraken docs"), "{args:?}: {err}");
    }
}

/// The pages about a library on the computer of its author. A page of a module that is gone doesn't stay.
#[test]
fn pages_for_the_author() {
    let folder = Folder::new();
    folder.publish("example.com/ada/log", "0.2.0", LOG);
    let inside = "example.com/ada/log";
    let pages = || {
        let mut kraken = Command::new(env!("CARGO_BIN_EXE_kraken"));
        kraken.args(["docs", "--html"]).current_dir(folder.0.join(inside)).env("XDG_CACHE_HOME", folder.0.join("cache"));
        let said = kraken.output().expect("starts kraken");
        (said.status.code(), text(&said.stdout), text(&said.stderr))
    };
    let names = || {
        let all = fs::read_dir(folder.0.join(inside).join("target")).expect("a folder").flatten().map(|entry| entry.file_name());
        assert_eq!(all.collect::<Vec<_>>(), ["docs"], "something is left");
        let all = fs::read_dir(folder.0.join(inside).join("target/docs")).expect("a folder").flatten();
        let mut names: Vec<String> = all.map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    };
    let (code, out, err) = pages();
    assert_eq!((code, &out[..]), (Some(0), "target/docs/index.html\n"), "{err}");
    assert!(err.starts_with("building the program that makes the pages"), "{err}");
    assert_eq!(names(), ["index.html", "log-deep.html", "log.html"]);
    let page = fs::read_to_string(folder.0.join(inside).join("target/docs/log.html")).expect("is there");
    assert!(page.contains("Whether there is a file already.") && page.contains("is_there"), "{page}");

    fs::remove_dir_all(folder.0.join(inside).join("src/deep")).expect("is there");
    assert_eq!(pages(), (Some(0), "target/docs/index.html\n".to_string(), String::new()));
    assert_eq!(names(), ["index.html", "log.html"]);

    folder.write(&format!("{inside}/src/log.kr"), "pub fn broken() -> int { return \"\" }\n");
    let (code, out, err) = pages();
    assert!(code == Some(1) && out.is_empty() && err.contains("src/log.kr:1:"), "{err}");
    assert_eq!(names(), ["index.html", "log.html"]);

    // A library from somebody else can have a link there. What it leads to stays.
    folder.write(&format!("{inside}/src/log.kr"), "/// Writes.\npub fn write() {}\n");
    folder.write("example.com/ada/docs/notes.txt", "my own");
    let target = folder.0.join(inside).join("target");
    for (link, goal) in [(target.clone(), ".."), (target.join("docs"), "../../docs")] {
        fs::remove_dir_all(&target).expect("is there");
        if link != target {
            fs::create_dir(&target).expect("is free");
        }
        std::os::unix::fs::symlink(goal, &link).expect("is free");
        let (code, out, err) = pages();
        assert!(code == Some(1) && out.is_empty() && err.contains("is a link. The pages only replace a folder"), "{err}");
        assert_eq!(fs::read_dir(folder.0.join("example.com/ada/docs")).expect("is there").count(), 1);
        fs::remove_file(&link).expect("is there");
        fs::create_dir_all(&target).expect("is free");
    }
    assert_eq!(pages().0, Some(0));
    assert_eq!(names(), ["index.html", "log.html"]);
}

/// On a Mac, `Index.html` and `index.html` are the same file.
#[test]
fn pages_of_a_library_named_index() {
    let folder = Folder::new();
    folder.write("kraken.toml", format!("[package]\nname = \"Index\"\nversion = \"0.1.0\"\nkraken = \"{}\"\n", env!("CARGO_PKG_VERSION")));
    folder.write("README.md", "# Index\n\nThe README.\n");
    folder.write("src/Index.kr", "/// F.\npub fn f() -> int { return 1 }\n");
    let mut kraken = Command::new(env!("CARGO_BIN_EXE_kraken"));
    let said = kraken.args(["docs", "--html"]).current_dir(&folder.0).env("XDG_CACHE_HOME", folder.0.join("cache")).output().expect("starts kraken");
    assert!(said.status.success(), "{}", text(&said.stderr));
    let page = |name: &str| fs::read_to_string(folder.0.join("target/docs").join(name)).expect("is there");
    assert!(page("index.html").contains("The README.") && page("-Index.html").contains("id=\"f\""));
}
