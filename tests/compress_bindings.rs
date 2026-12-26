//! `std/compress`: packing and unpacking in real programs.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const PROGRAM: &str = r#"
import "std/compress"

/// Packs at a level, or unpacks at most `n` bytes.
fn call(name: &str, data: &[u8], n: int) -> [u8] fails str {
    if name == "gzip" { return try compress.gzip_level(data, n) }
    if name == "zlib" { return try compress.zlib_level(data, n) }
    if name == "deflate" { return try compress.deflate_level(data, n) }
    if name == "gunzip" { return try compress.gunzip(data, n as usize) }
    if name == "unzlib" { return try compress.unzlib(data, n as usize) }
    return try compress.inflate(data, n as usize)
}

fn text_of(bytes: &[u8]) -> str {
    return str.from_utf8(bytes) else str("not text")
}

fn show(label: &str, name: &str, data: &[u8], n: int) {
    let bytes = call(name, data, n) else err {
        print(label, "error:", err)
        return
    }
    print(label, text_of(&bytes))
}

fn work() fails str {
    let mut text = str("")
    for i in 0..2000 { text = f"{text}line {i % 7}, " }
    let data = text.bytes()
    let limit = data.len()

    let packed = compress.gzip(data)
    print("gzip:", data.len(), packed.len() < 2000, packed[0], packed[1])
    print("same:", text_of(&(try compress.gunzip(&packed, limit))) == text)
    print("same:", text_of(&(try compress.unzlib(&compress.zlib(data), limit))) == text)
    print("same:", text_of(&(try compress.inflate(&compress.deflate(data), limit))) == text)

    let fast = try compress.gzip_level(data, compress.MIN_LEVEL)
    let small = try compress.gzip_level(data, compress.MAX_LEVEL)
    let middle = try compress.gzip_level(data, compress.DEFAULT_LEVEL)
    print("levels:", middle == packed, fast != small)
}

fn main() {
    work() else err {
        print("failed:", err)
        return
    }
    let hello = "hello".bytes()
    let packed = compress.gzip(hello)
    let zlib = compress.zlib_level(hello, 12) else _ { return }
    let deflate = compress.deflate_level(hello, 1) else _ { return }
    show("zlib:", "unzlib", &zlib, 5)
    show("deflate:", "inflate", &deflate, 5)
    show("level 0:", "gzip", hello, 0)
    show("level 13:", "zlib", hello, 13)
    show("level -1:", "deflate", hello, -1)
    show("level 4294967302:", "gzip", hello, 4294967302)

    show("too large:", "gunzip", &packed, 4)
    show("nothing:", "gunzip", &[], 100)
    show("not packed:", "gunzip", hello, 100)
    show("cut:", "gunzip", packed[0..packed.len() - 1], 100)
    show("other format:", "unzlib", &packed, 100)
    show("empty:", "gunzip", &compress.gzip(&[]), 0)

    let mut two = compress.gzip(hello)
    two.extend(&compress.gzip(" there".bytes()))
    show("two parts:", "gunzip", &two, 11)
    show("two parts, too large:", "gunzip", &two, 10)
    two.push(7)
    show("something after it:", "gunzip", &two, 100)
}
"#;

const EXPECTED: &str = "\
gzip: 16000 true 31 139
same: true
same: true
same: true
levels: true true
zlib: hello
deflate: hello
level 0: error: Compression level must be from 1 to 12
level 13: error: Compression level must be from 1 to 12
level -1: error: Compression level must be from 1 to 12
level 4294967302: error: Compression level must be from 1 to 12
too large: error: Larger than allowed
nothing: error: The packed data is damaged
not packed: error: The packed data is damaged
cut: error: The packed data is damaged
other format: error: The packed data is damaged
empty: \n\
two parts: hello there
two parts, too large: error: Larger than allowed
something after it: error: The packed data is damaged
";

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let dir =
            std::env::temp_dir().join(format!("kraken_compress_{name}_{}", std::process::id()));
        fs::create_dir_all(&dir).expect("creates the folder");
        Folder(dir)
    }

    fn kraken(&self, args: &[&str], src: &str) -> Output {
        fs::write(self.0.join("main.kr"), src).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_kraken"));
        command
            .args(args)
            .current_dir(&self.0)
            .env("XDG_CACHE_HOME", &self.0)
            .output()
            .expect("runs kraken")
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn text(out: Output) -> String {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn libraries(folder: &Path) -> usize {
    let cache = fs::read_dir(folder.join("kraken")).unwrap().flatten();
    cache
        .filter(|file| {
            file.file_name()
                .to_string_lossy()
                .starts_with("libdeflate-")
        })
        .count()
}

#[test]
fn programs_pack_and_unpack() {
    let folder = Folder::new("programs");
    // A program with many functions is compiled and linked in another way.
    let many: String = (0..70)
        .map(|i| format!("fn step_{i}(a: int) -> int {{ return a * {i} }}\n"))
        .collect();
    let calls: String = (0..70)
        .map(|i| format!("    sum = sum + step_{i}(1)\n"))
        .collect();
    let main =
        format!("{many}\nfn main() {{\n    let mut sum = 0\n{calls}    assert(sum == 2415)\n");
    let large = PROGRAM.replace("fn main() {\n", &main);
    assert_ne!(large, PROGRAM);
    for (name, src, mode) in [
        ("small", PROGRAM, "--debug"),
        ("large", &large, "--debug"),
        ("release", &large, "--release"),
    ] {
        text(folder.kraken(&["build", mode, "main.kr", "-o", name], src));
        assert_eq!(
            text(Command::new(folder.0.join(name)).output().unwrap()),
            EXPECTED,
            "{name}"
        );
        // They all use the same one.
        assert_eq!(libraries(&folder.0), 1, "{name}");
    }

    // Nothing leaks, and nothing is read or written outside its place.
    let c = text(folder.kraken(&["emit-c", "main.kr"], PROGRAM));
    fs::write(folder.0.join("app.c"), c).unwrap();
    let mut files = fs::read_dir(folder.0.join("kraken"))
        .unwrap()
        .flatten()
        .map(|file| file.path());
    let library = files
        .find(|path| path.to_string_lossy().contains("libdeflate-"))
        .unwrap();
    for (name, flags) in [
        (
            "checked",
            &[
                "-DKR_PLAIN_MALLOC",
                "-fsanitize=address,undefined",
                "-fno-sanitize-recover=all",
            ][..],
        ),
        ("sizes", &["-DKR_CHECK_ALLOC_SIZE"]),
    ] {
        let mut clang = Command::new("clang");
        clang
            .args([
                "-std=c11", "-fwrapv", "-Wall", "-Wextra", "-Werror", "-O1", "-g", "-o", name,
            ])
            .args(flags);
        text(
            clang
                .arg("app.c")
                .arg(&library)
                .arg("-lm")
                .current_dir(&folder.0)
                .output()
                .unwrap(),
        );
        assert_eq!(
            text(Command::new(folder.0.join(name)).output().unwrap()),
            EXPECTED,
            "{name}"
        );
    }
}

#[test]
fn only_programs_that_pack_something_have_it() {
    let folder = Folder::new("unused");
    let has = |src: &str| {
        text(folder.kraken(&["emit-c", "main.kr"], src)).contains("#define KR_STD_COMPRESS\n")
    };
    assert!(!has(
        "import \"std/os\"\n\nfn main() { print(os.pid() > 0) }\n"
    ));
    assert!(has(
        "import \"std/compress\"\n\nfn main() { print(compress.gzip(&[]).len() > 0) }\n"
    ));
}

/// The first guess for the size of the result can be much too large.
#[test]
fn unpacking_gives_back_the_rest_of_its_memory() {
    let folder = Folder::new("rest");
    for name in ["gunzip", "unzlib", "inflate"] {
        let main = format!("fn main() {{ print((compress.{name}(&[], 9) else []).len()) }}");
        let src = format!("import \"std/compress\"\n\n{main}\n");
        let c = text(folder.kraken(&["emit-c", "main.kr"], &src));
        let gives_back = c.matches("_out.ptr = kr_xrealloc(_out.ptr, _out.cap, _out.len);");
        assert_eq!(gives_back.count(), 1, "{name}");
    }
}
