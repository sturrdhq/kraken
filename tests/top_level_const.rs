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
            "kraken_top_level_const_{label}_{}_{}",
            std::process::id(),
            id
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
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

fn run_ok(label: &str, files: &[(&str, &str)]) -> String {
    let dir = TempDir::new(label);
    let mut main_file = PathBuf::new();
    for (i, (name, src)) in files.iter().enumerate() {
        let p = dir.write(name, src);
        if i == 0 {
            main_file = p;
        }
    }
    let out = run_kraken(&dir.path, &["run", "--debug", main_file.to_str().expect("utf8")]);
    assert!(
        out.status.success(),
        "kraken run failed for {label}\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).expect("utf8 stdout")
}

fn check_err(label: &str, files: &[(&str, &str)]) -> String {
    let dir = TempDir::new(label);
    let mut main_file = PathBuf::new();
    for (i, (name, src)) in files.iter().enumerate() {
        let p = dir.write(name, src);
        if i == 0 {
            main_file = p;
        }
    }
    let out = run_kraken(&dir.path, &["check", main_file.to_str().expect("utf8")]);
    assert!(
        !out.status.success(),
        "expected kraken check to fail for {label}, but it succeeded:\n{}",
        String::from_utf8_lossy(&out.stdout)
    );
    String::from_utf8(out.stderr).expect("utf8 stderr")
}

#[test]
fn scalar_inferred_explicit_expressions_and_str_consts() {
    let source = r#"
const DEFAULT_INT = 42
const NEG_I8: i8 = -128
const BIG_U64: u64 = 18446744073709551615
const WIDE_U128: u128 = 1u128 << 100u128
const PI: f64 = 3.14159
const HALF_F32: f32 = 0.5
const FLAG = true
const NOT_FLAG = !FLAG
const LETTER = 'K'
const VERSION = "0.1.0"
const EXPLICIT_STR: &str = "kraken"
const MASK: u32 = (~0u32) ^ 0xFFu32
const SHIFTED: i32 = (-16i32) >> 2i32
const CASTED: u16 = (255u8 as u16) + 1u16
const MAX_U8: u8 = u8.max
const CMP = (DEFAULT_INT * 2 == 84) && (VERSION == "0.1.0") && (10 < 20)
const PICKED = CMP ? 7 : 9

// Forward reference to another const declared later.
const DERIVED = BASE * 3 + 1
const BASE = 10

// Static lifetime borrow of scalar const and &str const.
fn get_default() -> &int { return &DEFAULT_INT }
fn get_version() -> &str { return VERSION }

fn main() {
    print(DEFAULT_INT, NEG_I8, BIG_U64, WIDE_U128 > 0u128)
    print(PI > 3.0, HALF_F32 == 0.5f32, FLAG, NOT_FLAG, LETTER)
    print(VERSION, EXPLICIT_STR, VERSION.len(), VERSION.split(".").len())
    print(MASK, SHIFTED, CASTED, MAX_U8, CMP, PICKED, DERIVED)
    print(*get_default(), get_version())
    // `const` remains contextual, not a reserved keyword.
    let const = DEFAULT_INT + 1
    print(const)
}
"#;
    let stdout = run_ok("scalars", &[("main.kr", source)]);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(
        lines,
        [
            "42 -128 18446744073709551615 true",
            "true true true false K",
            "0.1.0 kraken 5 3",
            "4294967040 -4 256 255 true 7 31",
            "42 0.1.0",
            "43",
        ]
    );
}

#[test]
fn sha256_k_table_and_array_consts_with_static_borrows_and_werror() {
    let source = r#"
/// SHA-256 round constants stored in read-only static storage.
const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
]

const ZERO_BUF = [0u8; 32]
const FILL_BUF = [0xAAu8; 4]
const EMPTY: [u32; 0] = []
const NAMES: [&str; 2] = ["alpha", "beta"]
const NESTED: [[u8; 2]; 2] = [[1, 2], [3, 4]]
const FIRST_K: u32 = K[0]
const UNUSED_CONST: u64 = 999

fn table_ref() -> &[u32; 64] { return &K }

fn elem_ref(i: usize) -> &u32 { return &K[i] }

fn first_elem[T](xs: &[T; 2]) -> &T { return &xs[0] }

fn lookup_const_in_generic[T](i: usize, _tag: T) -> u32 { return K[i] }

fn main() {
    let t = table_ref()
    let mut xor_all = 0u32
    for x in &K { xor_all ^= x }
    let mut sum_fill = 0u32
    for b in FILL_BUF { sum_fill += b as u32 }
    let mut copied = FILL_BUF.copy()
    copied[0] = 1u8
    let g = K.get(63) else { return }
    print(K.len(), t[0] == FIRST_K, *elem_ref(1) == 0x71374491u32, *g == 0xc67178f2u32)
    print(xor_all, ZERO_BUF.len(), ZERO_BUF[31], sum_fill, EMPTY.len())
    print(*first_elem(&NAMES), NAMES[1], NESTED[1][0], copied[0], FILL_BUF[0], FILL_BUF == [0xAAu8; 4], lookup_const_in_generic(0, "ok") == FIRST_K)
}
"#;

    let dir = TempDir::new("sha256_werror");
    let file = dir.write("main.kr", source);

    // 1. Verify emitted C uses `static const` and compiles cleanly under `-Wall -Wextra -Werror -fwrapv`.
    let emit = run_kraken(&dir.path, &["emit-c", file.to_str().expect("utf8")]);
    assert!(
        emit.status.success(),
        "emit-c failed:\n{}",
        String::from_utf8_lossy(&emit.stderr)
    );
    let c_src = String::from_utf8(emit.stdout).expect("utf8 C");
    assert!(
        c_src.contains("static const KrArr_"),
        "expected static const array definition in generated C"
    );

    let c_path = dir.path.join("out.c");
    let bin_path = dir.path.join("out_bin");
    fs::write(&c_path, &c_src).expect("write C");
    let clang = Command::new("clang")
        .args([
            "-std=c11",
            "-fwrapv",
            "-Wall",
            "-Wextra",
            "-Werror",
            "-O2",
            "-o",
            bin_path.to_str().expect("utf8"),
            c_path.to_str().expect("utf8"),
            "-lm",
        ])
        .output()
        .expect("run clang");
    assert!(
        clang.status.success(),
        "clang -Wall -Wextra -Werror failed:\n{}",
        String::from_utf8_lossy(&clang.stderr)
    );

    // 2. Execute the -Werror-compiled binary and verify exact output.
    let run = Command::new(&bin_path).output().expect("run binary");
    assert!(run.status.success());
    let stdout = String::from_utf8(run.stdout).expect("utf8 stdout");
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(
        lines,
        [
            "64 true true true",
            "2512690421 32 0 680 0",
            "alpha beta 3 1 170 true true",
        ]
    );
}

#[test]
fn cross_module_pub_const_imports_and_privacy() {
    let cfg = r#"
pub const MAX = 100
pub const TAG: &str = "v1"
pub const TABLE: [u32; 3] = [10, 20, 30]
const SECRET = 999
"#;
    let math = r#"
import MAX from "cfg"

pub const DOUBLE_MAX = MAX * 2
pub const PI: f64 = 3.14
"#;
    let main = r#"
import "cfg"
import MAX as LIMIT from "cfg"
import { DOUBLE_MAX, PI } from "math"

fn main() {
    let i = 2usize
    print(cfg.MAX, LIMIT, cfg.TAG, cfg.TABLE[i], DOUBLE_MAX, PI > 3.0)
}
"#;
    let stdout = run_ok(
        "cross_module_ok",
        &[("main.kr", main), ("cfg.kr", cfg), ("math.kr", math)],
    );
    assert_eq!(stdout.trim(), "100 100 v1 30 200 true");

    // Private const imported directly must be refused with visibility error.
    let err1 = check_err(
        "private_direct",
        &[
            ("main.kr", "import SECRET from \"cfg\"\nfn main() { print(SECRET) }\n"),
            ("cfg.kr", cfg),
        ],
    );
    assert!(
        err1.contains("constant `SECRET` is private to \"cfg\""),
        "{err1}"
    );
    assert!(err1.contains("pub const SECRET"), "{err1}");

    // Private const accessed via module qualifier must also be refused.
    let err2 = check_err(
        "private_qualified",
        &[
            ("main.kr", "import \"cfg\"\nfn main() { print(cfg.SECRET) }\n"),
            ("cfg.kr", cfg),
        ],
    );
    assert!(
        err2.contains("constant `SECRET` is private to \"cfg\""),
        "{err2}"
    );

    // Using an imported const as a type must be refused clearly.
    let err3 = check_err(
        "const_as_type",
        &[
            ("main.kr", "import MAX from \"cfg\"\nfn f(x: MAX) {}\nfn main() {}\n"),
            ("cfg.kr", cfg),
        ],
    );
    assert!(err3.contains("`MAX` is a constant, not a type"), "{err3}");
}

#[test]
fn const_errors_cycles_mutation_types_and_non_const_initializers() {
    // Self-cycle.
    let err = check_err("self_cycle", &[("main.kr", "const A = A\nfn main() {}\n")]);
    assert!(err.contains("constant `A` depends on itself"), "{err}");

    // Mutual cycle.
    let err = check_err(
        "mutual_cycle",
        &[("main.kr", "const A = B + 1\nconst B = A + 1\nfn main() {}\n")],
    );
    assert!(err.contains("constant cycle:"), "{err}");

    // Owned `str` rejected.
    let err = check_err(
        "owned_str",
        &[("main.kr", "const S: str = \"hi\"\nfn main() {}\n")],
    );
    assert!(err.contains("type `str` cannot be a constant"), "{err}");
    assert!(err.contains("&str"), "{err}");

    // Dynamic list rejected (explicit & inferred).
    let err = check_err(
        "list_explicit",
        &[("main.kr", "const XS: [int] = [1, 2]\nfn main() {}\n")],
    );
    assert!(err.contains("type `[int]` cannot be a constant"), "{err}");

    let err = check_err(
        "list_inferred",
        &[("main.kr", "const XS = [1, 2, 3]\nfn main() {}\n")],
    );
    assert!(err.contains("type `[int]` cannot be a constant"), "{err}");

    // Map rejected.
    let err = check_err(
        "map_const",
        &[("main.kr", "const M: [str: int] = [:]\nfn main() {}\n")],
    );
    assert!(err.contains("cannot be a constant"), "{err}");

    // Struct rejected.
    let err = check_err(
        "struct_const",
        &[(
            "main.kr",
            "struct Point { x: int }\nconst P: Point = Point(x: 1)\nfn main() {}\n",
        )],
    );
    assert!(err.contains("type `Point` cannot be a constant"), "{err}");

    // Runtime call rejected.
    let err = check_err(
        "runtime_call",
        &[(
            "main.kr",
            "fn compute() -> int { return 7 }\nconst X = compute()\nfn main() {}\n",
        )],
    );
    assert!(
        err.contains("constant value must be known at compile time"),
        "{err}"
    );

    // Division by zero in const rejected.
    let err = check_err("div_zero", &[("main.kr", "const X = 10 / 0\nfn main() {}\n")]);
    assert!(err.contains("division by zero"), "{err}");

    // Direct assignment to const rejected.
    let err = check_err(
        "assign_const",
        &[("main.kr", "const X = 1\nfn main() { X = 2 }\n")],
    );
    assert!(err.contains("cannot assign to constant `X`"), "{err}");

    // Compound assignment to const rejected.
    let err = check_err(
        "compound_assign_const",
        &[("main.kr", "const X = 1\nfn main() { X += 2 }\n")],
    );
    assert!(err.contains("cannot assign to a constant"), "{err}");

    // Array element mutation on const rejected.
    let err = check_err(
        "index_assign_const",
        &[("main.kr", "const A: [u32; 2] = [1, 2]\nfn main() { A[0] = 9 }\n")],
    );
    assert!(err.contains("cannot assign to a constant"), "{err}");

    // Mutable borrow of const and const array element rejected.
    let err = check_err(
        "ref_mut_const",
        &[("main.kr", "const X = 1\nfn main() { let p = &mut X; print(*p) }\n")],
    );
    assert!(err.contains("cannot borrow a constant as `&mut`"), "{err}");

    let err = check_err(
        "ref_mut_const_elem",
        &[("main.kr", "const A: [u32; 2] = [1, 2]\nfn main() { let p = &mut A[0]; print(*p) }\n")],
    );
    assert!(err.contains("cannot borrow a constant as `&mut`"), "{err}");

    // Mutating `.swap()` on const array rejected.
    let err = check_err(
        "swap_const_array",
        &[("main.kr", "const A: [u32; 2] = [1, 2]\nfn main() { A.swap(0, 1) }\n")],
    );
    assert!(err.contains("cannot call `.swap()` on a constant"), "{err}");

    // Duplicate const and name conflict with fn/type rejected.
    let err = check_err(
        "dup_const",
        &[("main.kr", "const X = 1\nconst X = 2\nfn main() {}\n")],
    );
    assert!(err.contains("there are two constants called `X`"), "{err}");

    let err = check_err(
        "conflict_fn",
        &[("main.kr", "fn foo() {}\nconst foo = 1\nfn main() {}\n")],
    );
    assert!(err.contains("conflicts with existing function `foo`"), "{err}");
}

#[test]
fn fmt_lint_and_lsp_support_top_level_consts() {
    let dir = TempDir::new("tooling");
    let clean_code = r#"/// Maximum retries.
pub const MAX_RETRIES: u32 = 5

const BASE = 10

const TOTAL = BASE * 2

fn main() { print(MAX_RETRIES, TOTAL) }
"#;
    let file = dir.write("main.kr", clean_code);

    // 1. `kraken fmt --check` passes cleanly on formatted const code.
    let fmt = run_kraken(&dir.path, &["fmt", "--check", file.to_str().expect("utf8")]);
    assert!(
        fmt.status.success(),
        "kraken fmt --check failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&fmt.stdout),
        String::from_utf8_lossy(&fmt.stderr)
    );

    // 2. `kraken lint` reports zero problems (including no false naming warning on SCREAMING_SNAKE_CASE).
    let lint = run_kraken(&dir.path, &["lint", file.to_str().expect("utf8")]);
    let lint_out = String::from_utf8_lossy(&lint.stdout);
    assert!(lint.status.success(), "lint failed:\n{lint_out}");
    assert!(lint_out.contains("1 file checked, no problems"), "{lint_out}");

    // 3. `kraken lint` reports `unused-constant` on an unused private const.
    let unused = dir.write(
        "unused.kr",
        "const DEAD = 1\nfn main() {}\n",
    );
    let lint_unused = run_kraken(&dir.path, &["lint", unused.to_str().expect("utf8")]);
    let unused_out = String::from_utf8_lossy(&lint_unused.stdout);
    assert!(unused_out.contains("unused-constant"), "{unused_out}");
    assert!(unused_out.contains("`DEAD` is never used"), "{unused_out}");

    // 4. `kraken lsp`: hover (with doc comment + type), definition, documentSymbol, rename, completion.
    let uri = format!("file://{}", file.to_str().expect("utf8"));
    let escaped = clean_code
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n");

    let messages = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"capabilities":{}}}"#.to_string(),
        r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#.to_string(),
        format!(
            r#"{{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{{"textDocument":{{"uri":"{uri}","languageId":"kraken","version":1,"text":"{escaped}"}}}}}}"#
        ),
        // Hover on `MAX_RETRIES` in `fn main() { print(MAX_RETRIES, TOTAL) }` (line 7, char 20)
        format!(
            r#"{{"jsonrpc":"2.0","id":2,"method":"textDocument/hover","params":{{"textDocument":{{"uri":"{uri}"}},"position":{{"line":7,"character":20}}}}}}"#
        ),
        // Hover on inferred `TOTAL` (line 7, char 32)
        format!(
            r#"{{"jsonrpc":"2.0","id":3,"method":"textDocument/hover","params":{{"textDocument":{{"uri":"{uri}"}},"position":{{"line":7,"character":32}}}}}}"#
        ),
        // Go-to-definition on `BASE` inside `const TOTAL = BASE * 2` (line 5, char 15)
        format!(
            r#"{{"jsonrpc":"2.0","id":4,"method":"textDocument/definition","params":{{"textDocument":{{"uri":"{uri}"}},"position":{{"line":5,"character":15}}}}}}"#
        ),
        // Document outline includes constants (kind 14)
        format!(
            r#"{{"jsonrpc":"2.0","id":5,"method":"textDocument/documentSymbol","params":{{"textDocument":{{"uri":"{uri}"}}}}}}"#
        ),
        // Rename `BASE` -> `START`
        format!(
            r#"{{"jsonrpc":"2.0","id":6,"method":"textDocument/rename","params":{{"textDocument":{{"uri":"{uri}"}},"position":{{"line":3,"character":7}},"newName":"START"}}}}"#
        ),
        // Completion inside main offers constants
        format!(
            r#"{{"jsonrpc":"2.0","id":7,"method":"textDocument/completion","params":{{"textDocument":{{"uri":"{uri}"}},"position":{{"line":7,"character":19}}}}}}"#
        ),
        r#"{"jsonrpc":"2.0","id":8,"method":"shutdown","params":null}"#.to_string(),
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
        .expect("spawn lsp");

    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(payload.as_bytes())
        .expect("write payload");

    let out = child.wait_with_output().expect("wait lsp");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "lsp failed:\nstdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(!stdout.contains("crashed"), "LSP crashed:\n{stdout}");
    assert!(stdout.contains("\"diagnostics\":[]"), "unexpected diagnostics:\n{stdout}");
    assert!(stdout.contains("pub const MAX_RETRIES: u32"), "missing hover signature:\n{stdout}");
    assert!(stdout.contains("Maximum retries."), "missing doc comment in hover:\n{stdout}");
    assert!(stdout.contains("const TOTAL: int"), "missing inferred const hover:\n{stdout}");
    assert!(stdout.contains("\"kind\":14"), "missing Constant outline symbol:\n{stdout}");
    assert!(stdout.contains("\"newText\":\"START\""), "missing rename edit:\n{stdout}");
}
