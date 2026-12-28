//! What `std/crypto`, `std/hash` and `std/encoding` do with a secret must not take another time for another secret, or read another place
//! in memory. Clang can undo that: it sees what a mask means and makes a jump out of it. So this looks at the programs that
//! `kraken build` makes, with valgrind: for memcheck, the secret is memory that was never written, and it reports each jump
//! and each address that depends on it. Callgrind counts the instructions, which have to be the same for every secret.
//!
//! `argon2id` isn't here: it reads memory in an order that depends on the password, as RFC 9106 wants it.
#![cfg(target_os = "linux")]

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

const START: &str = r#"import "std/crypto"
import "std/encoding"
import "std/hash"
import "std/os"

extern "C" from "marks.h" {
    fn mark_secret(bytes: *mut u8, len: usize)
    fn mark_public(bytes: *u8, len: usize)
}

const TEXT: [u8; 6] = [97, 32, 116, 101, 120, 116]
"#;

/// The end of each program: which function, the byte that the secret consists of, and the place of the wrong byte.
const END: &str = r#"
fn main() {
    let args = os.args()
    let secret = args[2].parse_int() else 0
    let place = args[3].parse_int() else 0
    let mut key = [secret as u8; 32]
    mark_secret(&mut key, 32)
    run(&args[1], &key, place as usize)
}
"#;

/// How many jumps may depend on the secret: one for the answer of a comparison, which everybody may know.
struct Case {
    name: &'static str,
    answers: usize,
    code: &'static str,
}

const fn case(name: &'static str, answers: usize, code: &'static str) -> Case {
    Case { name, answers, code }
}

const CASES: &[Case] = &[
    case("x25519", 0, "let out = crypto.x25519(key, &[7u8; 32])\n    mark_public(&out, 32)"),
    case("x25519_public_key", 0, "let out = crypto.x25519_public_key(key)\n    mark_public(&out, 32)"),
    case("x25519_checked", 1, "let _ = crypto.x25519_checked(key, &[9u8; 32]) else { return }"),
    case("ed25519_public_key", 0, "let out = crypto.ed25519_public_key(key)\n    mark_public(&out, 32)"),
    case("ed25519_sign", 0, "let out = crypto.ed25519_sign(key, &TEXT)\n    mark_public(&out, 64)"),
    case("sha512", 0, "let out = crypto.sha512(key[..])\n    mark_public(&out, 64)"),
    // Four blocks go side by side, and then the two that are left.
    case("sha512_long", 0, "let mut text = [0u8; 760]
    for i in 0..760 { text[i] = key[i % 32] }
    let out = crypto.sha512(&text)
    mark_public(&out, 64)"),
    case("sha256", 0, "let out = hash.sha256(key[..])\n    mark_public(&out, 32)"),
    case("hmac_sha512", 0, "let out = crypto.hmac_sha512(key[..], &TEXT)\n    mark_public(&out, 64)"),
    case("hmac_sha256", 0, "let out = hash.hmac_sha256(key[..], &TEXT)\n    mark_public(&out, 32)"),
    case("hkdf_sha256", 0, "let out = crypto.hkdf_sha256(&[1u8; 9], key[..], &[2u8; 9], 70) else { return }\n    mark_public(&out, 70)"),
    case("pbkdf2", 0, "let out = crypto.pbkdf2_hmac_sha256(key[..], &[1u8; 9], 3, 40) else { return }\n    mark_public(&out, 40)"),
    case("seal", 0, "let out = crypto.chacha20_poly1305_seal(key, &[9u8; 12], &[1u8; 21], key[..])\n    mark_public(&out, 48)"),
    case("open", 1, "let mut sealed = crypto.chacha20_poly1305_seal(key, &[9u8; 12], &[1u8; 21], &[3u8; 300])
    mark_public(&sealed, 316)
    sealed[300 + place % 16] ^= 1
    let _ = crypto.chacha20_poly1305_open(key, &[9u8; 12], &[1u8; 21], &sealed) else { return }
    print(\"a wrong tag was right\")"),
    case("open_right", 1, "let sealed = crypto.chacha20_poly1305_seal(key, &[9u8; 12], &[1u8; 21], &[3u8; 300])
    mark_public(&sealed, 316)
    let _ = crypto.chacha20_poly1305_open(key, &[9u8; 12], &[1u8; 21], &sealed) else { print(\"a right tag was wrong\"); return }"),
    // From 512 bytes on, eight blocks go side by side.
    case("seal_long", 0, "let mut text = [0u8; 1100]
    for i in 0..1100 { text[i] = key[i % 32] }
    let out = crypto.chacha20_poly1305_seal(key, &[9u8; 12], &[1u8; 21], &text)
    mark_public(&out, 1116)"),
    case("open_long", 1, "let mut sealed = crypto.chacha20_poly1305_seal(key, &[9u8; 12], &[1u8; 21], &[3u8; 1100])
    mark_public(&sealed, 1116)
    sealed[1100 + place % 16] ^= 1
    let _ = crypto.chacha20_poly1305_open(key, &[9u8; 12], &[1u8; 21], &sealed) else { return }
    print(\"a wrong tag was right\")"),
    case("open_long_right", 1, "let sealed = crypto.chacha20_poly1305_seal(key, &[9u8; 12], &[1u8; 21], &[3u8; 1100])
    mark_public(&sealed, 1116)
    let _ = crypto.chacha20_poly1305_open(key, &[9u8; 12], &[1u8; 21], &sealed) else { print(\"a right tag was wrong\"); return }"),
    case("hmac_sha512_verify", 1, "let mut tag = crypto.hmac_sha512(key[..], &TEXT)
    mark_public(&tag, 64)
    tag[place * 2] ^= 1
    if crypto.hmac_sha512_verify(key[..], &TEXT, &tag) { print(\"a wrong tag was right\") }"),
    case("hmac_sha256_verify", 1, "let mut tag = crypto.hmac_sha256(key[..], &TEXT)
    mark_public(&tag, 32)
    tag[place] ^= 1
    if crypto.hmac_sha256_verify(key[..], &TEXT, &tag) { print(\"a wrong tag was right\") }"),
    case("crypto_eq", 1, "let mut other = *key
    other[place] ^= 1
    if crypto.constant_time_eq(key[..], &other) { print(\"different bytes were the same\") }"),
    case("hash_eq", 1, "let mut other = *key
    other[place] ^= 1
    if hash.constant_time_eq(key[..], &other) { print(\"different bytes were the same\") }"),
    case("encode_hex", 0, "let text = encoding.encode_hex(key[..])\n    mark_public(text.bytes(), 64)"),
    case("encode_base64", 0, "let text = encoding.encode_base64(key[..])\n    mark_public(text.bytes(), 44)"),
    case("encode_base64_url", 0, "let text = encoding.encode_base64_url(key[..])\n    mark_public(text.bytes(), 43)"),
    case("decode_hex", 1, "let text = encoding.encode_hex(key[..])
    let bytes = encoding.decode_hex(&text) else { print(\"right hex was wrong\"); return }
    mark_public(&bytes, 32)"),
    // The last two letters can be = signs, and those say how long the bytes are. So everybody may know them.
    case("decode_base64", 1, "let text = encoding.encode_base64(key[..])
    mark_public(text.bytes()[42..], 2)
    let bytes = encoding.decode_base64(&text) else { print(\"right base64 was wrong\"); return }
    mark_public(&bytes, 32)"),
    case("decode_base64_url", 1, "let text = encoding.encode_base64_url(key[..])
    let bytes = encoding.decode_base64_url(&text) else { print(\"right base64 was wrong\"); return }
    mark_public(&bytes, 32)"),
];

/// All cases as one program in several C files, or one case as a program in one file.
fn source(cases: &[Case]) -> String {
    let mut functions = String::new();
    let mut calls = String::new();
    for Case { name, code, .. } in cases {
        functions += &format!("\nfn do_{name}(key: &[u8; 32], place: usize) {{\n    {code}\n}}\n");
        calls += &format!("    if name == \"{name}\" {{ do_{name}(key, place) }}\n");
    }
    format!("{START}{functions}\nfn run(name: &str, key: &[u8; 32], place: usize) {{\n{calls}}}\n{END}")
}

struct Project(PathBuf);

impl Project {
    fn new(code: &str) -> Self {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("kraken_crypto_secrets_{}_{count}", std::process::id()));
        for folder in ["c", "src"] {
            fs::create_dir_all(dir.join(folder)).expect("a folder");
        }
        let manifest = "[package]\nname = \"secrets\"\nversion = \"0.1.0\"\n\n[c]\nsources = [\"c/marks.c\"]\ninclude = [\"c\"]\n";
        fs::write(dir.join("kraken.toml"), manifest).expect("the manifest");
        fs::write(dir.join("c/marks.h"), include_str!("crypto_secrets/marks.h")).expect("the header");
        fs::write(dir.join("c/marks.c"), include_str!("crypto_secrets/marks.c")).expect("the C file");
        fs::write(dir.join("src/main.kr"), code).expect("the program");
        Self(dir)
    }

    fn build(&self, flags: &[&str]) -> PathBuf {
        self.build_with(flags, &[])
    }

    fn build_with(&self, flags: &[&str], settings: &[(&str, &OsStr)]) -> PathBuf {
        let out = self.0.join(format!("program{}", flags.concat()));
        let mut kraken = Command::new(env!("CARGO_BIN_EXE_kraken"));
        kraken.current_dir(&self.0).arg("build").args(flags).arg("-o").arg(&out).envs(settings.iter().copied());
        let built = kraken.output().expect("run kraken");
        assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
        out
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn valgrind(options: &[&str], program: &Path, args: [&str; 3]) -> String {
    let mut valgrind = Command::new("valgrind");
    let run = valgrind.args(options).arg(program).args(args).output();
    let run = run.expect("this test needs valgrind: sudo apt-get install valgrind libc6-dbg");
    let said = String::from_utf8_lossy(&run.stderr).into_owned();
    assert!(run.status.success() && run.stdout.is_empty(), "{args:?} {}\n{said}", String::from_utf8_lossy(&run.stdout));
    said
}

/// The jumps and addresses that depend on the secret.
fn reports(program: &Path, name: &str) -> Vec<String> {
    let said = valgrind(&["--error-limit=no", "--num-callers=4"], program, [name, "090", "03"]);
    assert!(said.contains("ERROR SUMMARY: "), "{said}");
    let is_one = |report: &&str| ["Conditional jump", "Use of uninitialised"].iter().any(|start| report.contains(start));
    // An empty line, with the number of the process, is between two reports.
    let pid = said.split(' ').next().unwrap_or("").to_string();
    said.split(&format!("{pid} \n")).filter(is_one).map(str::to_string).collect()
}

fn instructions(program: &Path, args: [&str; 3]) -> u64 {
    let said = valgrind(&["--tool=callgrind", "--callgrind-out-file=/dev/null"], program, args);
    let count = said.split("Collected : ").nth(1).and_then(|rest| rest.split_whitespace().next());
    count.and_then(|count| count.parse().ok()).unwrap_or_else(|| panic!("no number of instructions:\n{said}"))
}

/// For different secrets and places of the wrong byte. All arguments are equally long.
fn is_always_the_same(program: &Path, name: &str) -> Result<(), String> {
    let runs = [("000", "00"), ("255", "00"), ("090", "07"), ("001", "08"), ("090", "31")];
    let counts = runs.map(|(secret, place)| instructions(program, [name, secret, place]));
    if counts.iter().all(|count| *count == counts[0]) { Ok(()) } else { Err(format!("{name}: {counts:?} instructions")) }
}

/// What is wrong for each case, from four threads.
fn wrong_ones(check: impl Fn(&Case) -> Result<(), String> + Sync) -> Vec<String> {
    let next = AtomicUsize::new(0);
    let work = || {
        let mut wrong = Vec::new();
        while let Some(case) = CASES.get(next.fetch_add(1, Ordering::Relaxed)) {
            wrong.extend(check(case).err());
        }
        wrong
    };
    thread::scope(|scope| {
        let threads: Vec<_> = (0..4).map(|_| scope.spawn(work)).collect();
        threads.into_iter().flat_map(|thread| thread.join().expect("no panic")).collect()
    })
}

fn check_reports(program: &Path, case: &Case) -> Result<(), String> {
    let found = reports(program, case.name);
    let only_jumps = found.iter().all(|report| report.contains("Conditional jump"));
    if only_jumps && found.len() <= case.answers {
        return Ok(());
    }
    Err(format!("{}: {} places depend on the secret, not {}\n{}", case.name, found.len(), case.answers, found.join("\n")))
}

#[test]
fn a_secret_decides_no_jump_and_no_address() {
    let all = Project::new(&source(CASES));
    let large = all.build(&["--release"]);
    let wrong = wrong_ones(|case| {
        check_reports(&large, case).map_err(|wrong| format!("in a large program, {wrong}"))?;
        is_always_the_same(&large, case.name).map_err(|wrong| format!("in a large program, {wrong}"))?;
        let one = Project::new(&source(std::slice::from_ref(case)));
        let small = one.build(&["--release"]);
        check_reports(&small, case).map_err(|wrong| format!("in a small program, {wrong}"))
    });
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// These have a jump for each number that could be too large. It never happens, but memcheck can't know that.
#[test]
fn a_secret_takes_the_same_time_with_checks_too() {
    let all = Project::new(&source(CASES));
    for flags in [&["--debug"][..], &["--release", "--overflow=check"]] {
        let program = all.build(flags);
        let wrong = wrong_ones(|case| is_always_the_same(&program, case.name));
        assert!(wrong.is_empty(), "{flags:?}\n{}", wrong.join("\n"));
    }
}

/// The program chooses when it runs whether it uses AVX2, see `runtime/crypto.h`. The tests above take the way of this
/// processor, and this one the other.
#[test]
#[cfg(target_arch = "x86_64")]
fn a_secret_decides_nothing_without_avx2() {
    let is_long = |case: &&Case| case.name.contains("long");
    let cases: Vec<Case> = CASES.iter().filter(is_long).map(|c| Case { ..*c }).collect();
    let project = Project::new(&source(&cases));
    // `xgetbv`, which is only in the function that looks for AVX2.
    let can_choose = |program: &Path| fs::read(program).expect("the program").windows(3).any(|code| code == [0x0f, 0x01, 0xd0]);
    assert!(can_choose(&project.build(&["--release"])));
    // clang adds this to its arguments. Another cache, because the files in it are for a clang without it.
    let cache = project.0.join("cache");
    let settings = [("CCC_OVERRIDE_OPTIONS", OsStr::new("# +-DKR_CRYPTO_PLAIN")), ("XDG_CACHE_HOME", cache.as_os_str())];
    let program = project.build_with(&["--release"], &settings);
    assert!(!can_choose(&program));
    for case in &cases {
        check_reports(&program, case).unwrap_or_else(|wrong| panic!("{wrong}"));
        is_always_the_same(&program, case.name).unwrap_or_else(|wrong| panic!("{wrong}"));
    }
}

/// The tests above would say nothing if valgrind didn't know what the secret is.
#[test]
fn valgrind_finds_a_comparison_that_stops_early() {
    let stops = "let mut other = *key
    other[place] ^= 1
    let mut same = 0usize
    while same < 32 && key[same] == other[same] { same += 1 }
    mark_public(&other, same)";
    let case = case("stops", 0, stops);
    let project = Project::new(&source(std::slice::from_ref(&case)));
    let program = project.build(&["--release"]);
    assert!(check_reports(&program, &case).is_err());
    assert!(is_always_the_same(&program, "stops").is_err());
}
