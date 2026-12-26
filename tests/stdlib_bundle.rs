use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

fn kraken_bin() -> &'static str {
    env!("CARGO_BIN_EXE_kraken")
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = env::temp_dir().join(format!(
            "kraken_stdlib_bundle_{label}_{}_{}",
            std::process::id(),
            id
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp test dir");
        Self { path }
    }

    fn write(&self, name: &str, contents: &str) -> PathBuf {
        let file = self.path.join(name);
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent).expect("create parent dir");
        }
        fs::write(&file, contents).expect("write test file");
        file
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn run_kraken(dir: &Path, args: &[&str]) -> Output {
    Command::new(kraken_bin())
        .current_dir(dir)
        .args(args)
        .output()
        .expect("run kraken binary")
}

fn run_program(label: &str, source: &str) -> String {
    let dir = TempDir::new(label);
    let file = dir.write("main.kr", source);
    let out = run_kraken(&dir.path, &["run", file.to_str().expect("utf8 path")]);
    assert!(
        out.status.success(),
        "kraken run failed for {label}\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).expect("utf8 stdout")
}

#[test]
fn standalone_all_bundled_stdlib_modules_compile_and_run() {
    let source = r###"
import { BTreeMap, Deque, Pool, Set, binary_search, sort } from "std/collections"
import { Docs } from "std/docs"
import { decode_base64, decode_hex, encode_base64, encode_hex } from "std/encoding"
import { constant_time_eq, hmac_sha256, sha256_hex } from "std/hash"
import { mime_type, percent_decode, percent_encode, to_bytes, to_text } from "std/http"
import { parse } from "std/json"
import { escape_html, render } from "std/markdown"
import "std/path"
import { Regex } from "std/regex"
import { Values, fill } from "std/template"

fn main() {
    // std/collections
    let mut map = BTreeMap[int, str].new()
    map.insert(2, str("two"))
    map.insert(1, str("one"))
    let first = map.get(&1) else "missing"

    let mut q = Deque[int].new()
    q.push_back(20)
    q.push_front(10)
    let front = q.pop_front() else -1

    let mut pool = Pool[str].new()
    let handle = pool.insert(str("pooled"))
    let pooled = pool.get(&handle) else "gone"

    let mut set = Set[int].new()
    set.insert(7)

    let mut nums = [3, 1, 2]
    sort(&mut nums)
    let found_idx = binary_search(&nums, &2) else 99
    print("collections:", map.len(), first, front, pooled, set.contains(&7), found_idx)

    // std/path
    let joined = path.join("docs", "guide.md")
    let cleaned = path.clean("a/b/../c.txt")
    let ext = path.extension("site/app.css") else "none"
    let inside = path.join_inside("/srv", "docs/index.html") else str("refused")
    print("path:", joined, cleaned, ext, path.stem("site/app.css"), inside)

    // std/json
    let parsed = parse("{\"ok\":true,\"nums\":[1,2,3]}") else err {
        print("json-err:", err.to_text())
        return
    }
    print("json:", parsed.to_text())

    // std/markdown
    let md = render("# Title\n\nHello **world**.\n")
    print("markdown:", md.headings.len(), escape_html("<a&b>"))

    // std/encoding + std/http
    let raw = to_bytes("kr")
    let hex = encode_hex(&raw)
    let decoded_hex = decode_hex(&hex) else []
    let b64 = encode_base64(&raw)
    let decoded_b64 = decode_base64(&b64) else []
    let decoded_text = to_text(&decoded_b64) else str("bad")
    let enc_url = percent_encode("a b")
    let dec_url = percent_decode(&enc_url) else str("bad")
    print("encoding:", hex, decoded_hex.len(), b64, decoded_text)
    print("http:", mime_type("site/app.css"), enc_url, dec_url)

    // std/hash (cross-module std/hash -> std/encoding)
    let digest = sha256_hex(&to_bytes("abc"))
    let mac = hmac_sha256(&to_bytes("key"), &to_bytes("msg"))
    let mut mac_bytes: [u8] = []
    for b in &mac { mac_bytes.push(b) }
    print("hash:", digest, constant_time_eq(&mac_bytes, &mac_bytes))

    // std/template (cross-module std/template -> std/collections + std/markdown)
    let mut vals = Values.new()
    vals.text("name", "A & B")
    let filled = fill("<p>{{name}}</p>", &vals) else err {
        print("tpl-err:", err)
        return
    }
    print("template:", filled)

    // std/docs (cross-module std/docs -> std/markdown + std/path + std/template)
    let summary = "## Start\n\n- [Intro](intro.md)\n- [Next](next.md)\n"
    let docs = Docs.read(summary) else err {
        print("docs-err:", err)
        return
    }
    let page = docs.find("intro.html") else {
        print("docs-missing")
        return
    }
    let tpl = "{{title}}|{{section}}|{{sidebar}}|{{intro}}|{{toc}}|{{content}}|{{previous}}|{{next}}"
    let rendered = docs.render(page, "# Intro\n\nSee [next](next.md).\n", tpl, &Values.new()) else err {
        print("docs-render-err:", err)
        return
    }
    print("docs:", docs.list().len(), rendered.contains("next.html"), rendered.contains("Intro"))

    // std/regex
    let re = Regex.new("(?<year>\\d{4})-(\\d\\d)") else err {
        print("regex-err:", err.message)
        return
    }
    let m = re.find("date: 2026-12-25") else {
        print("regex-none")
        return
    }
    print("regex:", m.text(), m.named("year") else "none", re.is_match("no digits"))
}
"###;

    let stdout = run_program("all_modules", source);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(
        lines,
        [
            "collections: 2 one 10 pooled true 1",
            "path: docs/guide.md a/c.txt css app /srv/docs/index.html",
            "json: {\"ok\":true,\"nums\":[1,2,3]}",
            "markdown: 1 &lt;a&amp;b&gt;",
            "encoding: 6b72 2 a3I= kr",
            "http: text/css; charset=utf-8 a%20b a b",
            "hash: ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad true",
            "template: <p>A &amp; B</p>",
            "docs: 2 true true",
            "regex: 2026-12 2026 false",
        ]
    );
}

#[test]
fn standalone_cross_module_stdlib_imports_without_direct_siblings() {
    // Only imports std/docs, std/http, and std/hash directly; their internal bare sibling imports
    // ("markdown", "path", "template", "collections", "encoding") must resolve automatically.
    let source = r#"
import { Docs } from "std/docs"
import { sha256_hex } from "std/hash"
import { mime_type, to_bytes } from "std/http"

fn main() {
    let docs = Docs.read("- [Home](home.md)\n") else { return }
    let home = docs.find("home.html") else { return }
    print(home.title, mime_type("index.html"), sha256_hex(&to_bytes("")))
}
"#;

    let stdout = run_program("cross_module_only", source);
    assert_eq!(
        stdout.trim(),
        "Home text/html; charset=utf-8 e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
}

#[test]
fn standalone_local_module_coexists_with_stdlib_sibling() {
    let dir = TempDir::new("local_coexist");
    dir.write("path.kr", "pub fn label() -> &str { return \"local-path\" }\n");
    let main = dir.write(
        "main.kr",
        r#"
import "path" as user_path
import { mime_type } from "std/http"
import { join } from "std/path"

fn main() {
    print(user_path.label(), mime_type("a.json"), join("x", "y"))
}
"#,
    );
    let out = run_kraken(&dir.path, &["run", main.to_str().expect("utf8")]);
    assert!(
        out.status.success(),
        "kraken run failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "local-path application/json x/y"
    );
}

#[test]
fn standalone_build_and_execute_with_stdlib() {
    let dir = TempDir::new("build_exec");
    let src = dir.write(
        "app.kr",
        r#"
import { parse } from "std/json"
import "std/path"

fn main() {
    let v = parse("[10, 20]") else { return }
    print(path.join("a", "b.json"), v.to_text())
}
"#,
    );
    let bin = dir.path.join("app_bin");
    let build = run_kraken(
        &dir.path,
        &[
            "build",
            src.to_str().expect("utf8"),
            "-o",
            bin.to_str().expect("utf8"),
        ],
    );
    assert!(
        build.status.success(),
        "kraken build failed:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let run = Command::new(&bin)
        .current_dir(&dir.path)
        .output()
        .expect("run built binary");
    assert!(run.status.success());
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "a/b.json [10,20]");
}

#[test]
fn standalone_unknown_std_diagnostics() {
    let dir = TempDir::new("unknown_std");

    let bare = dir.write("bare.kr", "import \"std\"\nfn main() {}\n");
    let out = run_kraken(&dir.path, &["check", bare.to_str().expect("utf8")]);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("`std` is the standard library, not a module"),
        "{stderr}"
    );
    assert!(stderr.contains("\"std/collections\""), "{stderr}");
    assert!(stderr.contains("\"std/json\""), "{stderr}");

    let typo = dir.write("typo.kr", "import \"std/htp\"\nfn main() {}\n");
    let out = run_kraken(&dir.path, &["check", typo.to_str().expect("utf8")]);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("cannot find module \"std/htp\""), "{stderr}");
    assert!(stderr.contains("did you mean `\"std/http\"`?"), "{stderr}");
    assert!(!stderr.contains("available standard library modules:"), "{stderr}");

    let unknown = dir.write("unknown.kr", "import \"std/foo\"\nfn main() {}\n");
    let out = run_kraken(&dir.path, &["check", unknown.to_str().expect("utf8")]);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("cannot find module \"std/foo\""), "{stderr}");
    assert!(stderr.contains("available standard library modules:"), "{stderr}");
}

#[test]
fn standalone_lint_and_lsp_with_bundled_stdlib() {
    let dir = TempDir::new("lint_lsp");
    let code = r#"import { BTreeMap } from "std/collections"
import { parse } from "std/json"

fn main() {
    let mut m = BTreeMap[int, str].new()
    m.insert(1, str("hello"))
    let v = parse("{\"n\":42}") else { return }
    print(m.len(), v.to_text())
}
"#;
    let file = dir.write("main.kr", code);

    // 1. `kraken lint` succeeds cleanly with zero problems.
    let lint = run_kraken(&dir.path, &["lint", file.to_str().expect("utf8")]);
    let lint_stdout = String::from_utf8_lossy(&lint.stdout);
    let lint_stderr = String::from_utf8_lossy(&lint.stderr);
    assert!(
        lint.status.success(),
        "kraken lint failed:\nstdout:\n{lint_stdout}\nstderr:\n{lint_stderr}"
    );
    assert!(lint_stdout.contains("1 file checked, no problems"), "{lint_stdout}");

    // 2. `kraken lsp` handles open, hover, definition, completion, symbols, inlay hints, and shutdown cleanly.
    let uri = format!("file://{}", file.to_str().expect("utf8"));
    let escaped_code = code
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n");

    let messages = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"capabilities":{}}}"#.to_string(),
        r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#.to_string(),
        format!(
            r#"{{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{{"textDocument":{{"uri":"{uri}","languageId":"kraken","version":1,"text":"{escaped_code}"}}}}}}"#
        ),
        format!(
            r#"{{"jsonrpc":"2.0","id":2,"method":"textDocument/hover","params":{{"textDocument":{{"uri":"{uri}"}},"position":{{"line":4,"character":18}}}}}}"#
        ),
        format!(
            r#"{{"jsonrpc":"2.0","id":3,"method":"textDocument/definition","params":{{"textDocument":{{"uri":"{uri}"}},"position":{{"line":6,"character":13}}}}}}"#
        ),
        format!(
            r#"{{"jsonrpc":"2.0","id":4,"method":"textDocument/completion","params":{{"textDocument":{{"uri":"{uri}"}},"position":{{"line":5,"character":6}}}}}}"#
        ),
        format!(
            r#"{{"jsonrpc":"2.0","id":5,"method":"textDocument/inlayHint","params":{{"textDocument":{{"uri":"{uri}"}},"range":{{"start":{{"line":0,"character":0}},"end":{{"line":8,"character":0}}}}}}}}"#
        ),
        format!(
            r#"{{"jsonrpc":"2.0","id":6,"method":"textDocument/documentSymbol","params":{{"textDocument":{{"uri":"{uri}"}}}}}}"#
        ),
        format!(
            r#"{{"jsonrpc":"2.0","id":7,"method":"textDocument/semanticTokens/full","params":{{"textDocument":{{"uri":"{uri}"}}}}}}"#
        ),
        format!(
            r#"{{"jsonrpc":"2.0","id":8,"method":"textDocument/typeDefinition","params":{{"textDocument":{{"uri":"{uri}"}},"position":{{"line":4,"character":12}}}}}}"#
        ),
        format!(
            r#"{{"jsonrpc":"2.0","id":9,"method":"textDocument/references","params":{{"textDocument":{{"uri":"{uri}"}},"position":{{"line":4,"character":18}},"context":{{"includeDeclaration":true}}}}}}"#
        ),
        format!(
            r#"{{"jsonrpc":"2.0","id":10,"method":"textDocument/codeAction","params":{{"textDocument":{{"uri":"{uri}"}},"range":{{"start":{{"line":0,"character":0}},"end":{{"line":8,"character":0}}}},"context":{{"diagnostics":[]}}}}}}"#
        ),
        r#"{"jsonrpc":"2.0","id":11,"method":"workspace/symbol","params":{"query":"BTreeMap"}}"#.to_string(),
        r#"{"jsonrpc":"2.0","id":12,"method":"shutdown","params":null}"#.to_string(),
        r#"{"jsonrpc":"2.0","method":"exit","params":null}"#.to_string(),
    ];

    let mut payload = String::new();
    for msg in &messages {
        payload.push_str(&format!("Content-Length: {}\r\n\r\n{msg}", msg.len()));
    }

    let mut child = Command::new(kraken_bin())
        .current_dir(&dir.path)
        .arg("lsp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn kraken lsp");

    child
        .stdin
        .take()
        .expect("lsp stdin")
        .write_all(payload.as_bytes())
        .expect("write lsp payload");

    let output = child.wait_with_output().expect("wait kraken lsp");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "kraken lsp exited with {:?}\nstdout:\n{stdout}\nstderr:\n{stderr}",
        output.status.code()
    );
    assert!(!stdout.contains("crashed"), "LSP request crashed:\n{stdout}");
    assert!(stdout.contains("\"diagnostics\":[]"), "unexpected LSP diagnostics:\n{stdout}");
    assert!(stdout.contains("BTreeMap"), "expected BTreeMap in LSP hover/symbols:\n{stdout}");
    assert!(stdout.contains("parse.kr"), "expected parse.kr in LSP definition:\n{stdout}");
}

#[test]
fn os_random_bytes_flush_fs_append_bytes_and_tcp_wait_compile() {
    let source = r#"
import "std/fs"
import "std/os"

fn main() {
    let empty = os.random_bytes(0)
    let a = os.random_bytes(32)
    let b = os.random_bytes(32)
    let mut diff = false
    for i in 0..32 {
        if a[i] != b[i] { diff = true }
    }
    print("rand:", empty.len(), a.len(), b.len(), diff)
    os.flush()

    let dir = fs.make_temp_dir() else err {
        print("dir-err:", err)
        return
    }
    let file = f"{dir}/bin.dat"
    let first: [u8] = [0u8, 1u8, 255u8]
    let more: [u8] = [10u8, 0u8, 42u8]
    fs.write_bytes(&file, &first) else err { print("w-err:", err); return }
    fs.append_bytes(&file, &more) else err { print("a-err:", err); return }
    let all = fs.read_bytes(&file) else err { print("r-err:", err); return }
    print("bytes:", all.len(), all[0], all[2], all[3], all[4], all[5])
    fs.remove(&file) else _ { return }
    fs.remove(&dir) else _ { return }
}
"#;
    let stdout = run_program("os_fs_new_bindings", source);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines, ["rand: 0 32 32 true", "bytes: 6 0 255 10 0 42"]);

    // Verify `TcpStream.wait` compiles cleanly to C (full loopback wakeup tested separately).
    let dir = TempDir::new("tcp_wait_compile");
    let wait_src = dir.write(
        "wait_check.kr",
        r#"
import { TcpStream } from "std/net"

fn wait_for_data(conn: &TcpStream) -> bool {
    conn.wait(1000) else _ { return false }
    return true
}

fn main() {
    print("ok")
}
"#,
    );
    let build = run_kraken(&dir.path, &["build", wait_src.to_str().expect("utf8"), "-o", "wait_bin"]);
    assert!(
        build.status.success(),
        "TcpStream.wait build failed:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );
}

#[test]
fn kraken_test_exact_filter_matches_only_exact_name() {
    let dir = TempDir::new("test_exact");
    let file = dir.write(
        "math_test.kr",
        r#"
test "adds" {
    assert(1 + 1 == 2)
}

test "adds up" {
    assert(1 + 2 + 3 == 6)
}
"#,
    );
    let path_str = file.to_str().expect("utf8");

    let sub = run_kraken(&dir.path, &["test", path_str, "--filter", "adds"]);
    assert!(sub.status.success(), "substring filter failed:\n{}", String::from_utf8_lossy(&sub.stderr));
    let sub_out = String::from_utf8_lossy(&sub.stdout);
    assert!(sub_out.contains("2 passed"), "expected 2 passed:\n{sub_out}");

    let exact = run_kraken(&dir.path, &["test", path_str, "--filter", "adds", "--exact"]);
    assert!(exact.status.success(), "exact filter failed:\n{}", String::from_utf8_lossy(&exact.stderr));
    let exact_out = String::from_utf8_lossy(&exact.stdout);
    assert!(exact_out.contains("1 passed"), "expected 1 passed with --exact:\n{exact_out}");
    assert!(!exact_out.contains("adds up"), "unexpected `adds up` in --exact output:\n{exact_out}");
}

#[test]
fn std_math_trig_exp_log_and_helpers_work() {
    let source = r#"
import "std/math"

fn main() {
    let s = math.sin(math.PI / 2.0)
    let c = math.cos(0.0)
    let a = math.atan2(1.0, 1.0)
    let p = math.pow(2.0, 10.0)
    let h = math.hypot(3.0, 4.0)
    let l = math.ln(math.E)
    let d = math.to_degrees(math.PI)
    let r = math.to_radians(180.0)
    let cl = math.clamp(12.0, 0.0, 10.0)
    let lp = math.lerp(10.0, 20.0, 0.25)
    let sf = math.sin_f32(0.0f32)
    let cf = math.cos_f32(0.0f32)
    print(f"{s:.4} {c:.4} {a:.4} {p:.1} {h:.1} {l:.4} {d:.1} {r:.4} {cl:.1} {lp:.2} {sf:.1} {cf:.1}")
    print(f"{math.trunc(-3.7):.1} {math.fract(3.25):.2} {math.fmod(5.5, 2.0):.1} {math.cbrt(27.0):.1} {math.log2(8.0):.1} {math.log10(1000.0):.1} {math.exp2(5.0):.1}")
}
"#;
    let stdout = run_program("std_math", source);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(
        lines,
        [
            "1.0000 1.0000 0.7854 1024.0 5.0 1.0000 180.0 3.1416 10.0 12.50 0.0 1.0",
            "-3.0 0.25 1.5 3.0 3.0 3.0 32.0",
        ]
    );
}

#[test]
fn map_program_compiles_and_runs_under_asan_ubsan() {
    let dir = TempDir::new("map_asan");
    let src = dir.write(
        "map_asan.kr",
        r#"
fn main() {
    let mut ages: [str: int] = [:]
    ages[str("Ada")] = 36
    print(ages["Ada"])
}
"#,
    );
    let emitted = run_kraken(&dir.path, &["emit-c", src.to_str().expect("utf8")]);
    assert!(
        emitted.status.success(),
        "emit-c failed:\n{}",
        String::from_utf8_lossy(&emitted.stderr)
    );
    let c_path = dir.path.join("map_asan.c");
    let bin_path = dir.path.join("map_asan_bin");
    fs::write(&c_path, &emitted.stdout).expect("write C");
    let cc = Command::new("clang")
        .args([
            "-std=c11",
            "-fwrapv",
            "-Wall",
            "-Wextra",
            "-Werror",
            "-O1",
            "-fsanitize=address,undefined",
        ])
        .arg(&c_path)
        .arg("-o")
        .arg(&bin_path)
        .arg("-lm")
        .output()
        .expect("run clang");
    assert!(
        cc.status.success(),
        "clang ASan+UBSan failed:\n{}",
        String::from_utf8_lossy(&cc.stderr)
    );
    let mut run_cmd = Command::new(&bin_path);
    if cfg!(target_os = "macos") {
        run_cmd.env("ASAN_OPTIONS", "detect_leaks=0");
    }
    let out = run_cmd.output().expect("run map_asan_bin");
    assert!(
        out.status.success(),
        "map_asan_bin failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "36");
}

#[test]
fn bundled_std_crypto_works_standalone() {
    let dir = TempDir::new("std_crypto_standalone");
    let src = dir.write(
        "crypto_demo.kr",
        r#"
import {
    chacha20_poly1305_open,
    chacha20_poly1305_seal,
    constant_time_eq,
    ed25519_public_key,
    ed25519_sign,
    ed25519_verify,
    hmac_sha256,
    hmac_sha256_verify,
    sha512_hex,
} from "std/crypto"

fn main() {
    let empty_bytes: [u8] = []
    let h = sha512_hex(&empty_bytes)
    let key: [u8] = [1u8, 2u8, 3u8, 4u8]
    let msg: [u8] = [104u8, 105u8]
    let tag = hmac_sha256(&key, &msg)
    let mut tag_list: [u8] = []
    for b in tag { tag_list.push(b) }
    let hmac_ok = hmac_sha256_verify(&key, &msg, &tag_list)

    let aead_key = [7u8; 32]
    let nonce = [9u8; 12]
    let aad: [u8] = [65u8, 66u8]
    let sealed = chacha20_poly1305_seal(&aead_key, &nonce, &aad, &msg)
    let opened = chacha20_poly1305_open(&aead_key, &nonce, &aad, &sealed) else _ { return }
    let aead_ok = constant_time_eq(&msg, &opened)

    let seed = [3u8; 32]
    let pk = ed25519_public_key(&seed)
    let sig = ed25519_sign(&seed, &msg)
    let ed_ok = ed25519_verify(&pk, &msg, &sig)

    print(h.len(), hmac_ok, aead_ok, ed_ok)
}
"#,
    );
    let out = run_kraken(&dir.path, &["run", src.to_str().expect("utf8")]);
    assert!(
        out.status.success(),
        "std/crypto standalone run failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "128 true true true"
    );
}

#[test]
fn bundled_std_http_server_works_standalone() {
    let dir = TempDir::new("std_http_server_standalone");
    let src = dir.write(
        "server_demo.kr",
        r#"
import { Method, Request, Response, Server, Status } from "std/http"

fn greet(req: &Request) -> Response {
    let name = req.param("name") else "world"
    return Response.text(Status.Ok, &f"hello {name}")
}

fn main() {
    let mut server = Server.new()
    server.get("/users/:name", greet) else _ { return }

    let mut ok_req = Request.new(Method.Get, "/users/ada") else _ { return }
    let ok_res = server.handle(&mut ok_req)

    let mut wrong_req = Request.new(Method.Post, "/users/ada") else _ { return }
    let wrong_res = server.handle(&mut wrong_req)

    let mut miss_req = Request.new(Method.Get, "/nope") else _ { return }
    let miss_res = server.handle(&mut miss_req)

    print(ok_res.status.code(), wrong_res.status.code(), miss_res.status.code(), ok_res.body.len())
}
"#,
    );
    let out = run_kraken(&dir.path, &["run", src.to_str().expect("utf8")]);
    assert!(
        out.status.success(),
        "std/http server standalone run failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "200 405 404 9"
    );
}
