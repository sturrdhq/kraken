//! A program only contains the parts of the standard library that it uses.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let path =
            std::env::temp_dir().join(format!("kraken_unused_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Folder(path)
    }

    fn kraken(&self, args: &[&str], src: &str) -> String {
        self.run(Command::new(env!("CARGO_BIN_EXE_kraken")).args(args), src)
    }

    fn run(&self, command: &mut Command, src: &str) -> String {
        fs::write(self.0.join("main.kr"), src).unwrap();
        let out = command.current_dir(&self.0).output().unwrap();
        assert!(
            out.status.success(),
            "{}\n{src}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }

    /// The modules with a runtime in C that the program has, such as `SQLITE`.
    fn modules(&self, src: &str) -> Vec<String> {
        let c = self.kraken(&["emit-c", "main.kr"], src);
        let names = c
            .lines()
            .filter_map(|line| line.strip_prefix("#define KR_STD_"));
        names.map(String::from).collect()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn modules_that_are_only_imported_are_left_out() {
    let folder = Folder::new("imports");
    let all = "import \"std/compress\"\nimport \"std/sqlite\"\nimport \"std/tls\"\nimport \"std/sync\"\n\n";
    let main = "fn main() { print(\"hi\") }\n";
    assert_eq!(folder.modules(&format!("{all}{main}")), [""; 0]);
    // Only constants stay, such as `compress.MAX_LEVEL`.
    let c = folder.kraken(&["emit-c", "main.kr"], &format!("{all}{main}"));
    let left = c.lines().filter(|line| line.contains("_std_"));
    let left: Vec<&str> = left
        .filter(|line| !line.starts_with("KR_UNUSED static const int64_t "))
        .collect();
    assert_eq!(left, [""; 0]);

    // One of them is used.
    let main = "fn main() { print(compress.gzip(&[]).len() > 0) }\n";
    let has = folder.modules(&format!("{all}{main}"));
    assert!(has.contains(&"COMPRESS".to_string()), "{has:?}");
    assert!(
        !has.contains(&"SQLITE".to_string()) && !has.contains(&"TLS".to_string()),
        "{has:?}"
    );
}

/// A closure in a function that nobody calls is not used either, although its name begins with `closure 1 in`.
#[test]
fn a_closure_of_the_library_belongs_to_the_library() {
    let folder = Folder::new("closures");
    let c = folder.kraken(&["emit-c", "main.kr"], "import \"std/http\"\n\nfn main() { print(http.Status.Ok) }\n");
    for unused in ["kr_g_closure_", "Waiting", "TakenPlace", "#define KR_CLEANS_UP"] {
        assert!(!c.contains(unused), "{unused}");
    }
    // The server can hand over a connection, but no page of this one does.
    let server = r#"import { Request, Response, Server, Status } from "std/http"

fn hello(_request: &Request) -> Response { return Response.text(Status.Ok, "hello") }

fn main() fails str {
    let mut server = Server.new()
    try server.get("/", hello)
    try server.listen("127.0.0.1", 8080u16)
}
"#;
    let c = folder.kraken(&["emit-c", "main.kr"], server);
    assert!(c.contains("Waiting"));
    for unused in ["TakenPlace", "after__upgrade"] {
        assert!(!c.contains(unused), "{unused}");
    }
}

/// The C code must also be right without the types that only the other modules use.
#[test]
fn a_program_can_import_every_module() {
    let folder = Folder::new("every");
    let modules = Path::new(env!("CARGO_MANIFEST_DIR")).join("stdlib");
    let modules = fs::read_dir(modules).unwrap().map(|entry| entry.unwrap());
    let mut names: Vec<String> = modules
        .filter(|entry| entry.path().is_dir())
        .map(|entry| entry.file_name().into_string().unwrap())
        // `website` makes the site of Kraken, and no program can import it.
        .filter(|name| !name.starts_with(['.', '_']) && name != "website")
        .collect();
    let in_c = "clock compress exec fs math net os sqlite sync tls";
    names.extend(in_c.split(' ').map(String::from));
    assert!(names.len() > 20, "{names:?}");
    let mut src: String = names
        .iter()
        .map(|name| format!("import \"std/{name}\"\n"))
        .collect();
    src += "\nfn main() { print(\"hi\") }\n";
    let c = folder.kraken(&["emit-c", "main.kr"], &src);
    fs::write(folder.0.join("main.c"), c).unwrap();
    let mut clang = Command::new("clang");
    clang.args([
        "-std=c11",
        "-fwrapv",
        "-Wall",
        "-Wextra",
        "-Werror",
        "-fsyntax-only",
        "main.c",
    ]);
    let out = clang.current_dir(&folder.0).output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Everything here is used without a plain call.
#[test]
fn what_is_used_in_another_way_stays() {
    let folder = Folder::new("ways");
    let src = r#"import "std/clock"
import "std/compress"
import "std/sync"
import { Deque, Set } from "std/collections"
import { Mutex, Shared } from "std/sync"

struct Way { pack: fn(&[u8]) -> [u8] }
struct Held { names: Shared[[str]], sum: Mutex[int]? }

fn pick(ways: &[fn(&[u8]) -> [u8]], i: usize) -> fn(&[u8]) -> [u8] { return ways[i] }

fn main() {
    // A function in a list and in a field.
    let ways = [compress.gzip, compress.zlib]
    let way = Way(pack: compress.deflate)
    print(pick(&ways, 1)("aaaa".bytes()).len() > 0, (way.pack)("aaaa".bytes()).len() > 0)
    // They close themselves at the end.
    let held = Held(names: sync.shared([str("ada")]), sum: none)
    print(held.names.get()[0], held.sum == none ? "no sum" : "a sum")
    // They have an `equals` of their own.
    let mut a = Deque[int].new()
    let mut b = Deque[int].new()
    a.push_back(1)
    b.push_front(1)
    print(a == b, Set[int].of(&[1, 2]) == Set[int].of(&[2, 1]))
}

test "only a test uses this" {
    assert(clock.now_ms() > 0)
}
"#;
    let want = "true true\nada no sum\ntrue true\n";
    assert_eq!(folder.kraken(&["run", "main.kr"], src), want);
    folder.kraken(&["test", "main.kr"], src);

    // The tests of a program also only get what they use, and that is little enough to compile it in one piece.
    let src = "import \"std/http\"\nimport \"std/sqlite\"\n\ntest \"one\" { assert(1 + 1 == 2) }\n";
    let cache = folder.0.join("cache");
    let mut command = Command::new(env!("CARGO_BIN_EXE_kraken"));
    folder.run(
        command
            .args(["test", "main.kr"])
            .env("XDG_CACHE_HOME", &cache),
        src,
    );
    // Every program has the code that shows the list of functions after a crash.
    let mut names: Vec<String> = fs::read_dir(cache.join("kraken"))
        .unwrap()
        .map(|file| file.unwrap().file_name().into_string().unwrap())
        .collect();
    names.retain(|name| !name.starts_with("calls-") && !["cleaning.lock", "last-cleanup", "written"].contains(&&name[..]));
    assert_eq!(names, [""; 0], "nothing here needs a compiled library");
}
