//! Tests for the C code behind the standard library.
//!
//! `scripts/runtime/text_test.c` answers a long list of cases. The right answers
//! come from Rust's standard library, or from a simple second version in this file.
//! `float_test.c` does the same for a lot of floats.
//! `os_test.c`, `tasks_test.c`, `sync_test.c`, `crash_test.c`, `net_test.c`,
//! `sqlite_test.c`, `compress_test.c`, `awslc_test.c` and `tls_test.c` mostly check
//! themselves, because they need real files, programs, threads and connections.

use super::tests::{SANITIZE, TempDir, kraken_to_c, run, thread_sanitizer};
use super::*;
use crate::limit::{InTime, LIMIT, Watch};
use std::ffi::OsStr;
use std::fmt::Write as _;
use std::hash::{BuildHasher, DefaultHasher, Hash, Hasher, RandomState};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::ops::Range;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

const TEXT_TEST: &str = include_str!("../../scripts/runtime/text_test.c");
const WIDE_TEST: &str = include_str!("../../scripts/runtime/wide_test.c");
const FLOAT_TEST: &str = include_str!("../../scripts/runtime/float_test.c");
const OS_TEST: &str = include_str!("../../scripts/runtime/os_test.c");
const SYNC_TEST: &str = include_str!("../../scripts/runtime/sync_test.c");
const TASKS_TEST: &str = include_str!("../../scripts/runtime/tasks_test.c");
const CRASH_TEST: &str = include_str!("../../scripts/runtime/crash_test.c");
const CRASH_ONE_TEST: &str = include_str!("../../scripts/runtime/crash_one_test.c");
const CALLS_TEST: &str = include_str!("../../scripts/runtime/calls_test.c");
const JOIN_TEST: &str = include_str!("../../scripts/runtime/join_test.c");
const CRYPTO_TEST: &str = include_str!("../../scripts/runtime/crypto_test.c");
const NET_TEST: &str = include_str!("../../scripts/runtime/net_test.c");
const SQLITE_TEST: &str = include_str!("../../scripts/runtime/sqlite_test.c");
const COMPRESS_TEST: &str = include_str!("../../scripts/runtime/compress_test.c");
const AWSLC_TEST: &str = include_str!("../../scripts/runtime/awslc_test.c");
const TLS_TEST: &str = include_str!("../../scripts/runtime/tls_test.c");
/// Both of them make their certificates with this.
const TEST_CERTS: &str = include_str!("../../scripts/runtime/test_certs.h");

/// All parts, in an order that works.
const STD_PARTS: &[&str] = &[
    KRAKEN_TEXT_H,
    KRAKEN_BYTES_H,
    KRAKEN_CRYPTO_H,
    KRAKEN_SYS_H,
    KRAKEN_FS_H,
    KRAKEN_OS_H,
    KRAKEN_CLOCK_H,
    KRAKEN_EXEC_H,
    KRAKEN_SYNC_H,
    KRAKEN_NET_H,
    KRAKEN_SQLITE_H,
    KRAKEN_TLS_H,
];

/// Random numbers (SplitMix64). Set KRAKEN_TEST_SEED to repeat a failed run.
struct Random {
    seed: u64,
    state: u64,
}

impl Random {
    fn new() -> Self {
        let seed = match std::env::var("KRAKEN_TEST_SEED") {
            Ok(seed) => seed.parse().unwrap(),
            Err(_) => RandomState::new().hash_one(0),
        };
        Random { seed, state: seed }
    }

    fn next(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn pick<T: Copy>(&mut self, from: &[T]) -> T {
        from[self.below(from.len())]
    }

    /// Between 0 and `max` items, each one of `from`.
    fn some<T: Copy>(&mut self, from: &[T], max: usize) -> Vec<T> {
        (0..self.below(max + 1)).map(|_| self.pick(from)).collect()
    }

    fn bytes(&mut self, max: usize) -> Vec<u8> {
        (0..self.below(max + 1))
            .map(|_| self.next() as u8)
            .collect()
    }
}

struct Case {
    what: char,
    given: [Vec<u8>; 3],
    wanted: Vec<u8>,
}

#[derive(Default)]
struct Cases(Vec<Case>);

impl Cases {
    fn add(&mut self, what: char, a: &[u8], b: &[u8], c: &[u8], wanted: Vec<u8>) {
        self.0.push(Case {
            what,
            given: [a.to_vec(), b.to_vec(), c.to_vec()],
            wanted,
        });
    }

    /// Returns the program's answers.
    fn ask(&self, bin: &PathBuf, seed: u64) -> Vec<Vec<u8>> {
        let mut input = Vec::new();
        for case in &self.0 {
            input.push(case.what as u8);
            for text in &case.given {
                input.extend((text.len() as u32).to_le_bytes());
                input.extend(text);
            }
        }
        let out = Command::new(bin).arg("cases").output_within(LIMIT, &input).unwrap();
        let errors = String::from_utf8_lossy(&out.stderr);
        let mut answers = Vec::new();
        let mut rest = &out.stdout[..];
        while let Some((len, tail)) = rest.split_first_chunk::<4>() {
            let len = u32::from_le_bytes(*len) as usize;
            answers.push(tail[..len].to_vec());
            rest = &tail[len..];
        }
        let at = self.0.get(answers.len()).map(show).unwrap_or_default();
        assert!(
            out.status.success(),
            "stopped (KRAKEN_TEST_SEED={seed}) at {at}\n{errors}"
        );
        assert_eq!(answers.len(), self.0.len(), "{errors}");
        answers
    }

    fn check(&self, bin: &PathBuf, random: &Random) {
        for (case, got) in self.0.iter().zip(self.ask(bin, random.seed)) {
            assert!(
                got == case.wanted,
                "wrong answer (KRAKEN_TEST_SEED={}) for {}\n   got {}\nwanted {}",
                random.seed,
                show(case),
                short(&got),
                short(&case.wanted)
            );
        }
    }
}

fn short(bytes: &[u8]) -> String {
    let mut text: String = bytes
        .iter()
        .take(300)
        .flat_map(|b| b.escape_ascii())
        .map(char::from)
        .collect();
    if bytes.len() > 300 {
        write!(text, "... ({} bytes)", bytes.len()).unwrap();
    }
    text
}

fn show(case: &Case) -> String {
    let given: Vec<String> = case
        .given
        .iter()
        .map(|g| format!("\"{}\"", short(g)))
        .collect();
    format!("'{}' {}", case.what, given.join(" "))
}

/// Numbers as the C program writes them.
fn numbers(list: &[u64]) -> Vec<u8> {
    list.iter().flat_map(|n| n.to_le_bytes()).collect()
}

fn utf8_cases(cases: &mut Cases, random: &mut Random) {
    let mut add = |bytes: &[u8]| {
        let valid = std::str::from_utf8(bytes).is_ok();
        cases.add('u', bytes, b"", b"", numbers(&[valid as u64]));
    };
    // The first and last byte of every group that UTF-8 treats differently.
    let edges = [
        0x00, 0x7F, 0x80, 0x8F, 0x90, 0x9F, 0xA0, 0xBF, 0xC0, 0xC1, 0xC2, 0xDF, 0xE0, 0xE1, 0xEC,
        0xED, 0xEE, 0xEF, 0xF0, 0xF1, 0xF3, 0xF4, 0xF5, 0xFF,
    ];
    for a in 0..=255 {
        add(&[a]);
        for b in 0..=255 {
            add(&[a, b]);
        }
    }
    for a in edges {
        for b in edges {
            for c in edges {
                add(&[a, b, c]);
            }
        }
    }
    for _ in 0..40_000 {
        let first = random.pick(&[0xE0, 0xE1, 0xED, 0xF0, 0xF1, 0xF4]);
        let mut bytes = vec![b'a'; random.below(20)];
        bytes.extend([
            first,
            random.pick(&edges),
            random.pick(&edges),
            random.pick(&edges),
        ]);
        bytes.extend(vec![b'z'; random.below(20)]);
        add(&bytes);
    }
    // A longer text is looked at in steps of 32 bytes, and in steps of 16 after the first character that isn't ASCII.
    for _ in 0..20_000 {
        let mut bytes = Vec::new();
        for _ in 0..=random.below(3) {
            bytes.extend(vec![b'a'; random.below(150)]);
            let good = ["ä", "€", "🦀", "z", ""];
            match random.below(4) {
                0 => bytes.push(random.pick(&edges)),
                _ => bytes.extend(random.pick(&good).as_bytes()),
            }
        }
        add(&bytes);
    }
    for _ in 0..10_000 {
        let text = random_text(random, 30);
        add(text.as_bytes());
        add(&text.as_bytes()[..random.below(text.len() + 1)]);
    }
}

fn random_text(random: &mut Random, max: usize) -> String {
    let letters = [
        'a', 'b', 'Z', ' ', '/', 'é', 'É', 'ß', '…', '€', '日', '🦀', '\u{7FF}', '\u{FFFF}',
    ];
    random.some(&letters, max).into_iter().collect()
}

fn text_cases(cases: &mut Cases, random: &mut Random) {
    for _ in 0..40_000 {
        // Few letters and repeated pieces, so that near matches are common.
        let piece = random.some(b"ab", 5);
        let mut text = Vec::new();
        for _ in 0..random.below(12) {
            text.extend(&piece);
            text.extend(random.some(b"abc", 2));
        }
        let mut needle = piece.repeat(random.below(5));
        needle.extend(random.some(b"ab", 2));
        if random.below(3) == 0 && !text.is_empty() {
            let start = random.below(text.len());
            needle = text[start..start + random.below(text.len() - start + 1)].to_vec();
        }
        let places: Vec<u64> = (0..=text.len())
            .filter(|&at| text[at..].starts_with(&needle))
            .map(|at| at as u64)
            .collect();
        cases.add('f', &text, &needle, b"", numbers(&places));
        let ends = u64::from(text.starts_with(&needle)) + 2 * u64::from(text.ends_with(&needle));
        cases.add('w', &text, &needle, b"", numbers(&[ends]));
    }
    for _ in 0..20_000 {
        let text = random_text(random, 40);
        let from = random_text(random, 3);
        let to = random_text(random, 4);
        let (t, f) = (text.as_bytes(), from.as_bytes());
        // Rust splits at every character here. Kraken leaves the text whole.
        let parts: Vec<&str> = if from.is_empty() {
            vec![&text]
        } else {
            text.split(&from).collect()
        };
        let mut wanted = Vec::new();
        for part in &parts {
            wanted.extend((part.len() as u64).to_le_bytes());
            wanted.extend(part.as_bytes());
        }
        cases.add('s', t, f, b"", wanted);
        cases.add('r', t, f, to.as_bytes(), parts.join(&to).into_bytes());
        cases.add('l', t, b"", b"", text.to_ascii_lowercase().into_bytes());
        cases.add('U', t, b"", b"", text.to_ascii_uppercase().into_bytes());
        let codes: Vec<u8> = text
            .chars()
            .flat_map(|c| (c as u32).to_le_bytes())
            .collect();
        cases.add('c', &codes, b"", b"", text.clone().into_bytes());
    }
    // Long texts of nearly the same letters, where the search jumps ahead or changes to its steady form.
    for _ in 0..4_000 {
        let piece = random.pick(&[&b"a"[..], b"ab", b"x y ", b"aab", b"the end, "]);
        let mut text = piece.repeat(1 + random.below(600 / piece.len()));
        let other = |random: &mut Random, bytes: &mut Vec<u8>| {
            let at = random.below(bytes.len());
            bytes[at] = random.pick(b"abz, ");
        };
        for _ in 0..random.below(4) {
            other(random, &mut text);
        }
        let start = random.below(text.len());
        let most = random.pick(&[1, 2, 3, 20, 200]).min(text.len() - start);
        let mut needle = text[start..start + 1 + random.below(most)].to_vec();
        if random.below(2) == 0 {
            other(random, &mut needle);
        }
        let places: Vec<usize> = (0..text.len()).filter(|&at| text[at..].starts_with(&needle)).collect();
        let all: Vec<u64> = places.iter().map(|&at| at as u64).collect();
        cases.add('f', &text, &needle, b"", numbers(&all));
        let (mut parts, mut replaced, mut done) = (Vec::new(), Vec::new(), 0);
        for at in places {
            if at >= done {
                parts.extend(((at - done) as u64).to_le_bytes());
                parts.extend(&text[done..at]);
                replaced.extend(&text[done..at]);
                replaced.push(b'-');
                done = at + needle.len();
            }
        }
        parts.extend(((text.len() - done) as u64).to_le_bytes());
        parts.extend(&text[done..]);
        replaced.extend(&text[done..]);
        cases.add('s', &text, &needle, b"", parts);
        cases.add('r', &text, &needle, b"-", replaced);
    }
    let every: Vec<u8> = (0..128).collect();
    cases.add('l', &every, b"", b"", every.to_ascii_lowercase());
    cases.add('U', &every, b"", b"", every.to_ascii_uppercase());
    // The simple way to search takes hours for these.
    let same = vec![b'a'; 2_000_000];
    let mut needle = vec![b'a'; 1_000_000];
    needle[500_000] = b'b';
    cases.add('f', &same, &needle, b"", Vec::new());
    needle[500_000] = b'a';
    needle[0] = b'b';
    cases.add('r', &same, &needle, b"", same.clone());
}

const OK: u64 = 0;
const EMPTY: u64 = 1;
const BAD: u64 = 2;
const TOO_LARGE: u64 = 3;

fn int_cases(cases: &mut Cases, random: &mut Random) {
    let mut add = |text: &str| {
        let digits = text.strip_prefix(['-', '+']).unwrap_or(text);
        let wanted = if text.is_empty() {
            [EMPTY, 0]
        } else if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            [BAD, 0]
        } else {
            text.parse::<i64>()
                .map_or([TOO_LARGE, 0], |n| [OK, n as u64])
        };
        cases.add('i', text.as_bytes(), b"", b"", numbers(&wanted));
    };
    for text in [
        "", "-", "+", "+-1", "--1", " 1", "1 ", "1_000", "0x10", "1.0", "1e3", "٣", "1\0",
    ] {
        add(text);
    }
    add(&"9".repeat(1_000_000));
    add(&("0".repeat(1_000_000) + "7"));
    for edge in [
        i64::MIN as i128,
        i64::MAX as i128,
        u64::MAX as i128,
        1 << 80,
    ] {
        for near in -20..=20 {
            add(&(edge + near).to_string());
            add(&format!("+{}", edge + near));
            add(&format!("{}x", edge + near));
            add(&format!("-000{}", (edge + near).unsigned_abs()));
        }
    }
    // Several digits are read at once, so there is a wrong one at each place of each length.
    for len in 1..=20 {
        for at in 0..len {
            for wrong in "/:0 -+٣\u{0}\u{7f}\u{80}\u{ff}".chars() {
                let mut text: Vec<char> = (0..len).map(|_| random.pick(&['0', '1', '8', '9'])).collect();
                text[at] = wrong;
                add(&text.iter().collect::<String>());
                text[0] = '-';
                add(&text.into_iter().collect::<String>());
            }
        }
    }
    for _ in 0..20_000 {
        let n = random.next() >> random.below(64);
        add(&n.to_string());
        add(&(n as i64).to_string());
        let text: String = random
            .some(&['0', '1', '9', '-', '+', 'a', '/', ':'], 6)
            .into_iter()
            .collect();
        add(&text);
    }
}

/// The exact number halfway between two floats, with one digit after `digits`
/// places. The rounding of this number and its neighbours is the hardest part.
fn halfway(a: f64, b: f64, places: usize) -> String {
    let digits = |f: f64| -> Vec<u8> {
        format!("{f:0>1400.places$}0")
            .bytes()
            .filter(|&c| c != b'.')
            .map(|c| c - b'0')
            .collect()
    };
    let (a, b) = (digits(a), digits(b));
    let mut sum = vec![0u8; a.len()];
    let mut carry = 0;
    for i in (0..a.len()).rev() {
        let n = a[i] + b[i] + carry;
        sum[i] = n % 10;
        carry = n / 10;
    }
    let mut rest = carry;
    for digit in &mut sum {
        let n = rest * 10 + *digit;
        *digit = n / 2;
        rest = n % 2;
    }
    let mut text: String = sum.iter().map(|d| (d + b'0') as char).collect();
    text.insert(text.len() - places - 1, '.');
    text
}

fn float_cases(cases: &mut Cases, random: &mut Random) {
    let mut add = |text: &str| {
        let wanted = match text.parse::<f64>() {
            _ if text.is_empty() => [EMPTY, 0],
            Ok(f) if f.is_infinite() => [TOO_LARGE, 0],
            Ok(f) => [OK, f.to_bits()],
            Err(_) => [BAD, 0],
        };
        cases.add('d', text.as_bytes(), b"", b"", numbers(&wanted));
    };
    for text in [
        "",
        ".",
        "-",
        "+",
        "-.",
        "e5",
        ".e5",
        "1e",
        "1e+",
        "1e-",
        "1.5.2",
        "1e5.0",
        "1,5",
        " 1",
        "1 ",
        "1_0",
        "0x10",
        "0x1p3",
        "1.5f",
        "1\0",
        "0",
        "-0",
        "-0.0e-99999",
        "5.",
        ".5",
        "+.5E+1",
        "0e99999999999999999999999",
        "1e99999999999999999999999",
        "1e-99999999999999999999999",
        "1.7976931348623157e308",
        "1.7976931348623158e308",
        "1.7976931348623159e308",
        "5e-324",
        "2.4703282292062327e-324",
        "2.4703282292062328e-324",
        "2.2250738585072011e-308",
        "9007199254740993",
        "9007199254740993.00000000000000000000000000000000000000000000000001",
    ] {
        add(text);
    }
    let zeros = "0".repeat(1_000_000);
    add(&format!("-{zeros}.5{zeros}1"));
    add(&"7".repeat(1_000_000));
    add(&format!("1{}e18446744073709551615", "0".repeat(20)));
    for _ in 0..30_000 {
        let f = f64::from_bits(random.next() & !(1 << 63));
        if f.is_finite() {
            add(&format!("{f:e}"));
            add(&format!("-{f:.*e}", random.below(25)));
        }
        let f = random.next() as f64 / 10f64.powi(random.below(30) as i32);
        add(&f.to_string());
        let text: String = random
            .some(&['0', '1', '9', '.', 'e', 'E', '-', '+', '5'], 9)
            .into_iter()
            .collect();
        add(&text);
    }
    for i in 0..1500 {
        // Every size of float, and the smallest ones, which have fewer bits.
        let bits = random.next() >> if i % 5 == 0 { 12 + random.below(50) } else { 1 };
        let (a, b) = (f64::from_bits(bits), f64::from_bits(bits + 1));
        if !b.is_finite() {
            continue;
        }
        let half = halfway(a, b, 1074);
        let half = half.trim_start_matches('0').trim_end_matches('0');
        add(half);
        add(&format!("{half}{}1", "0".repeat(random.below(900))));
        if let Some(start) = half.strip_suffix('5') {
            add(&format!("{start}4{}", "9".repeat(random.below(900))));
        }
    }
    // On macOS 27.2, giving this one to C's strtod stops the whole program.
    let f = f64::from_bits(0x3412b2c9dd1ab497);
    let half = halfway(f, f.next_up(), 1074);
    let half = half.trim_matches('0').strip_suffix('5').unwrap();
    add(&format!("{half}4{}", "9".repeat(267)));
    let whole = "96345067578002881193674316369959080328898807666568768240909380391273788889\
                 032191594903339888481354332054635026485839134720";
    add(&format!("{whole}.{}", "0".repeat(331)));
    // Long numbers that only the power of ten brings back into range. Rust stops
    // counting such large powers and gets these wrong.
    for (text, value) in [
        (format!("1{zeros}e-1000000"), 1.0f64),
        (format!("0.{zeros}12e1000001"), 1.2),
        (format!("-25{zeros}e-1000001"), -2.5),
    ] {
        cases.add(
            'd',
            text.as_bytes(),
            b"",
            b"",
            numbers(&[OK, value.to_bits()]),
        );
    }
}

/// A second version of how `print` writes a float, with the digits that Rust finds: the fewest that read back
/// as the same number, and no `e` if the size is in `plain`. `shortest` is what `{v:e}` gives.
fn float_text(v: f64, shortest: &str, plain: Range<f64>, same: impl Fn(&str) -> bool) -> String {
    if v.is_nan() {
        return "nan".into();
    }
    let sign = if v.is_sign_negative() { "-" } else { "" };
    if v.is_infinite() {
        return format!("{sign}inf");
    }
    let size = v.abs();
    let split = |text: &str| -> (String, i32) {
        let (digits, power) = text.split_once('e').unwrap();
        (digits.replace(['.', '-'], ""), power.parse().unwrap())
    };
    let nearest = |count: usize| format!("{size:.*e}", count - 1);
    let (mut digits, mut exp) = split(shortest);
    // If two are equally near, Rust takes the higher one, and Kraken the even one.
    let even = nearest(digits.len());
    if same(&format!("{sign}{even}")) {
        (digits, exp) = split(&even);
    }
    let count = digits.len();
    let plain = (-4..count as i32).contains(&exp) || plain.contains(&size);
    if plain && exp >= count as i32 {
        // A whole number shows all its digits.
        digits = split(&nearest(exp as usize + 1)).0;
    }
    let fraction = |digits: &str| match digits.trim_end_matches('0') {
        "" => String::new(),
        digits => format!(".{digits}"),
    };
    if !plain {
        let e = if exp < 0 { '-' } else { '+' };
        return format!(
            "{sign}{}{}e{e}{:02}",
            &digits[..1],
            fraction(&digits[1..]),
            exp.abs()
        );
    }
    if exp < 0 {
        let zeros = "0".repeat(-exp as usize - 1);
        return format!("{sign}0{}", fraction(&(zeros + &digits)));
    }
    let whole = exp as usize + 1;
    format!("{sign}{}{}", &digits[..whole], fraction(&digits[whole..]))
}

fn text_of_f64(v: f64) -> String {
    float_text(v, &format!("{v:e}"), 1e-5..1e16, |t| t.parse() == Ok(v))
}

fn text_of_f32(v: f32) -> String {
    float_text(v.into(), &format!("{v:e}"), 1e-5f32.into()..1e8, |t| {
        t.parse() == Ok(v)
    })
}

fn value_cases(cases: &mut Cases, random: &mut Random) {
    let mut add = |what: char, bytes: &[u8], text: String| {
        cases.add('p', &[what as u8], bytes, b"", text.into_bytes());
    };
    let mut doubles = vec![
        0.0,
        f64::NAN,
        f64::INFINITY,
        f64::MAX,
        f64::MIN_POSITIVE,
        5e-324,
        0.1,
        1e22,
    ];
    let mut floats = vec![
        0.0,
        f32::NAN,
        f32::INFINITY,
        f32::MAX,
        f32::MIN_POSITIVE,
        1e-45,
        0.1,
        33554432.0,
    ];
    // All powers of two, where the float below is nearer than the one above, all powers of ten, and the
    // smallest numbers, which have fewer bits. Also the floats next to each.
    let near = |bits: u64| [bits.saturating_sub(1), bits, bits + 1];
    let tens = (-323..309).map(|power| format!("1e{power}").parse::<f64>().unwrap().to_bits());
    doubles.extend(
        (0..2047)
            .map(|e| e << 52)
            .chain(tens)
            .chain(1..200)
            .flat_map(near)
            .map(f64::from_bits),
    );
    let tens = (-45..39).map(|power| {
        format!("1e{power}")
            .parse::<f32>()
            .unwrap()
            .to_bits()
            .into()
    });
    let singles = (0..255)
        .map(|e| e << 23)
        .chain(tens)
        .chain(1..200)
        .flat_map(near);
    floats.extend(singles.map(|bits| f32::from_bits(bits as u32)));
    // Here the notation changes.
    for edge in [1e-5, 1e-4, 1.0, 1e8, 1e15, 1e16, 1e17] {
        for near in 0..60 {
            doubles
                .extend([f64::to_bits(edge) + near, f64::to_bits(edge) - near].map(f64::from_bits));
            let edge = edge as f32;
            floats.extend(
                [
                    f32::to_bits(edge) + near as u32,
                    f32::to_bits(edge) - near as u32,
                ]
                .map(f32::from_bits),
            );
        }
    }
    for _ in 0..8_000 {
        let bits = random.next();
        let short = (bits >> random.below(64)) as f64 / 10f64.powi(random.below(24) as i32);
        doubles.extend([f64::from_bits(bits), short]);
        floats.extend([f32::from_bits(bits as u32), short as f32]);
    }
    for v in doubles.iter().flat_map(|v| [*v, -*v]) {
        let text = text_of_f64(v);
        add('d', &v.to_le_bytes(), text);
    }
    for v in floats.iter().flat_map(|v| [*v, -*v]) {
        let text = text_of_f32(v);
        add('f', &v.to_le_bytes(), text);
    }
    let mut numbers = vec![
        0,
        1,
        9,
        10,
        u64::MAX as u128,
        u64::MAX as u128 + 1,
        u128::MAX,
        1 << 127,
        1 << 63,
    ];
    numbers.extend((0..39).flat_map(|n| [10u128.pow(n), 10u128.pow(n) - 1]));
    for _ in 0..20_000 {
        let n = (random.next() as u128) << 64 | random.next() as u128;
        numbers.push(n >> random.below(128));
    }
    for n in numbers.iter().flat_map(|n| [*n, n.wrapping_neg()]) {
        add('U', &n.to_le_bytes(), n.to_string());
        add('I', &n.to_le_bytes(), (n as i128).to_string());
        add('u', &(n as u64).to_le_bytes(), (n as u64).to_string());
        add('i', &(n as i64).to_le_bytes(), (n as i64).to_string());
    }
    for c in ('\0'..=char::MAX).step_by(61).chain([
        '\u{7F}',
        '\u{80}',
        '\u{7FF}',
        '\u{800}',
        '\u{FFFF}',
        '\u{10000}',
    ]) {
        add('c', &(c as u32).to_le_bytes(), c.to_string());
    }
    add('b', &[0], "false".into());
    add('b', &[1], "true".into());
}

fn base64_set(url: bool) -> Vec<u8> {
    let ends = if url { *b"-_" } else { *b"+/" };
    (b'A'..=b'Z')
        .chain(b'a'..=b'z')
        .chain(b'0'..=b'9')
        .chain(ends)
        .collect()
}

fn base64(data: &[u8], url: bool) -> String {
    let set = base64_set(url);
    let mut bits: String = data.iter().map(|b| format!("{b:08b}")).collect();
    while !bits.len().is_multiple_of(6) {
        bits.push('0');
    }
    let sixes = bits
        .as_bytes()
        .chunks(6)
        .map(|c| std::str::from_utf8(c).unwrap());
    let mut text: String = sixes
        .map(|c| set[usize::from_str_radix(c, 2).unwrap()] as char)
        .collect();
    while !url && !text.len().is_multiple_of(4) {
        text.push('=');
    }
    text
}

fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect()
}

/// A decoded answer: whether it worked, and the bytes.
fn decoded(data: Option<&[u8]>) -> Vec<u8> {
    let mut out = numbers(&[u64::from(data.is_some())]);
    out.extend(data.unwrap_or_default());
    out
}

fn bytes_cases(cases: &mut Cases, random: &mut Random) {
    let mut inputs = vec![(0..=255).collect::<Vec<u8>>()];
    inputs.extend((0..6000).map(|_| random.bytes(40)));
    inputs.extend((0..600).map(|_| random.bytes(300)));
    for data in &inputs {
        let text = hex(data);
        cases.add('h', data, b"", b"", text.clone().into_bytes());
        cases.add('H', text.as_bytes(), b"", b"", decoded(Some(data)));
        cases.add(
            'H',
            text.to_uppercase().as_bytes(),
            b"",
            b"",
            decoded(Some(data)),
        );
        for (url, encode, decode) in [(false, 'b', 'B'), (true, 'v', 'V')] {
            let text = base64(data, url);
            cases.add(encode, data, b"", b"", text.clone().into_bytes());
            cases.add(decode, text.as_bytes(), b"", b"", decoded(Some(data)));
            // Change, remove or add one byte. The result is only right if some
            // bytes are written exactly like that.
            let mut text = text.into_bytes();
            let at = random.below(text.len() + 1);
            let byte = random.pick(b"AQgw/+-_= \n\0\x80.z09~@[`{");
            match random.below(3) {
                0 if at < text.len() => text[at] = byte,
                1 if at < text.len() => drop(text.remove(at)),
                _ => text.insert(at, byte),
            }
            cases.add(
                decode,
                &text,
                b"",
                b"",
                decoded(unbase64(&text, url).as_deref()),
            );
        }
    }
    for a in 0..=255 {
        for b in [b'0', b'f', b'G', b' ', a] {
            let text = [a, b];
            let value = std::str::from_utf8(&text)
                .ok()
                .filter(|t| t.bytes().all(|b| b.is_ascii_hexdigit()))
                .map(|t| u8::from_str_radix(t, 16).unwrap());
            cases.add(
                'H',
                &text,
                b"",
                b"",
                decoded(value.as_ref().map(std::slice::from_ref)),
            );
            for (url, decode) in [(false, 'B'), (true, 'V')] {
                for text in [
                    vec![a, b],
                    vec![a, b, b'=', b'='],
                    vec![b, a, a, b'='],
                    vec![b'A', b, a, a],
                ] {
                    cases.add(
                        decode,
                        &text,
                        b"",
                        b"",
                        decoded(unbase64(&text, url).as_deref()),
                    );
                }
            }
        }
    }
    cases.add('H', b"abc", b"", b"", decoded(None));
}

/// Reads every character it knows, then checks that writing the result gives the
/// same text.
fn unbase64(text: &[u8], url: bool) -> Option<Vec<u8>> {
    let set = base64_set(url);
    let sixes = text.iter().filter_map(|c| set.iter().position(|s| s == c));
    let bits: String = sixes.map(|n| format!("{n:06b}")).collect();
    let bytes: Vec<u8> = (0..bits.len() / 8)
        .map(|i| u8::from_str_radix(&bits[i * 8..i * 8 + 8], 2).unwrap())
        .collect();
    (base64(&bytes, url).as_bytes() == text).then_some(bytes)
}

/// Wanted values from Python's hashlib.
fn check_sha256(bin: &PathBuf) {
    let mut cases = Cases::default();
    for n in 0..300usize {
        let data: Vec<u8> = (0..n).map(|i| (i * 7 + n) as u8).collect();
        cases.add('S', &data, &[0; 70], b"", Vec::new());
    }
    let hashes = cases.ask(bin, 0).concat();
    let mut cases = Cases::default();
    cases.add('S', &hashes, &[0; 3], b"", Vec::new());
    cases.add('S', &vec![b'a'; 1_000_000], b"", b"", Vec::new());
    cases.add('S', b"abc", b"", b"", Vec::new());
    let hashes: Vec<String> = cases.ask(bin, 0).iter().map(|h| hex(h)).collect();
    assert_eq!(
        hashes,
        [
            "d5238871a46ac4a1a75ac3fb19d645b0b3b9e5f35f5f720e2b240d605c6b694e",
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0",
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        ]
    );
}

#[test]
fn numbers_of_128_bits_are_divided_and_multiplied_right() {
    let dir = &TempDir::new("wide");
    std::thread::scope(|s| {
        for (name, flags) in [("wide_fast", &["-O3"][..]), ("wide_checked", SANITIZE)] {
            s.spawn(move || println!("{name}: {}", run(&dir.build(name, WIDE_TEST, flags), &[])));
        }
    });
}

#[test]
fn text_and_bytes_give_the_right_answers() {
    let dir = &TempDir::new("text");
    std::thread::scope(|s| {
        for (name, flags) in [("text_fast", &["-O3"][..]), ("text_checked", SANITIZE)] {
            s.spawn(move || {
                let bin = &dir.build(name, TEXT_TEST, flags);
                std::thread::scope(|s| {
                    for add in [
                        utf8_cases,
                        text_cases,
                        int_cases,
                        float_cases,
                        value_cases,
                        bytes_cases,
                    ] {
                        s.spawn(move || {
                            let mut random = Random::new();
                            let mut cases = Cases::default();
                            add(&mut cases, &mut random);
                            cases.check(bin, &random);
                        });
                    }
                    s.spawn(move || check_sha256(bin));
                    s.spawn(move || println!("{}", run(bin, &["sha256"])));
                    s.spawn(move || println!("{}", run(bin, &["locale"])));
                    s.spawn(move || run(bin, &["room"]));
                    s.spawn(move || run(bin, &["utf8"]));
                    s.spawn(move || run(bin, &["next"]));
                    s.spawn(move || run(bin, &["html"]));
                    s.spawn(move || run(bin, &["add"]));
                    s.spawn(move || run(bin, &["bytes"]));
                    s.spawn(move || run(bin, &["threads"]));
                });
            });
        }
        s.spawn(move || match thread_sanitizer(dir) {
            Some(flags) => drop(run(
                &dir.build("text_threads", TEXT_TEST, flags),
                &["threads"],
            )),
            None => eprintln!("left out ThreadSanitizer, because this is an emulator"),
        });
    });
}

/// `crypto_test.c` has the right answers. `KR_CRYPTO_PLAIN` is for a processor without AVX2.
#[test]
fn chacha20_and_argon2_are_right_in_every_way_to_work_them_out() {
    let dir = &TempDir::new("crypto");
    let plain = ["-O3", "-DKR_CRYPTO_PLAIN"];
    let ways = [("fast", &["-O3"][..]), ("simple", &["-O0"]), ("checked", SANITIZE), ("plain", &plain)];
    std::thread::scope(|s| {
        for (name, flags) in ways {
            s.spawn(move || println!("{name}: {}", run(&dir.build(name, CRYPTO_TEST, flags), &[])));
        }
    });
}

/// Compares the lines that a program writes with the right ones.
fn check_lines(bin: &PathBuf, args: &[String], right: impl Iterator<Item = String>) {
    let mut command = Command::new(bin);
    let (mut child, _watch) = command.args(args).stdout(Stdio::piped()).spawn_within(LIMIT).unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    for right in right {
        let line = lines
            .next()
            .unwrap_or_else(|| panic!("{args:?} ended before {right}"))
            .unwrap();
        assert_eq!(line, right, "{args:?}");
    }
    assert!(
        lines.next().is_none() && child.wait().unwrap().success(),
        "{args:?}"
    );
}

/// `count` floats with the bits `from`, `from + step` and so on.
fn check_f32(bin: &PathBuf, from: u32, step: u32, count: u32) {
    let args = [
        "f32".to_string(),
        from.to_string(),
        step.to_string(),
        count.to_string(),
    ];
    let floats = (0..count).map(|i| f32::from_bits(from.wrapping_add(i.wrapping_mul(step))));
    check_lines(bin, &args, floats.map(text_of_f32));
}

fn check_f64(bin: &PathBuf, count: u64) {
    let mut random = Random::new();
    let args = [
        "f64".to_string(),
        random.seed.to_string(),
        count.to_string(),
    ];
    let floats = (1..=count).rev().map(|left| match random.next() {
        bits if left % 2 == 0 => (bits >> (bits % 64)) as f64 / (1 + left % 1000 * 100) as f64,
        bits => f64::from_bits(bits),
    });
    check_lines(bin, &args, floats.map(text_of_f64));
}

#[test]
fn floats_have_the_shortest_text() {
    let dir = &TempDir::new("floats");
    std::thread::scope(|s| {
        for (name, flags) in [("fast", &["-O3"][..]), ("checked", SANITIZE)] {
            s.spawn(move || {
                let bin = dir.build(name, FLOAT_TEST, flags);
                check_f32(&bin, Random::new().next() as u32, 40_503, 100_000);
                check_f64(&bin, 100_000);
            });
        }
    });
}

/// `number` * 5^`power`, with the lowest part first.
fn times_power_of_five(number: u128, power: u32) -> Vec<u32> {
    let mut parts: Vec<u32> = (0..4).map(|i| (number >> (32 * i)) as u32).collect();
    for _ in 0..power {
        let mut carry = 0;
        for part in &mut parts {
            let product = u64::from(*part) * 5 + carry;
            *part = product as u32;
            carry = product >> 32;
        }
        if carry > 0 {
            parts.push(carry as u32);
        }
    }
    parts
}

/// The position of the highest bit of a number, counted from 1.
fn count_bits(parts: &[u32]) -> i32 {
    let highest = parts.iter().rposition(|p| *p != 0).unwrap();
    32 * highest as i32 + parts[highest].ilog2() as i32 + 1
}

/// The highest 128 bits of a power of ten are the ones of a power of five.
#[test]
fn every_power_of_ten_is_right() {
    let dir = &TempDir::new("powers");
    let bin = dir.build("powers", FLOAT_TEST, SANITIZE);
    let out = Command::new(&bin).arg("powers").output_in_time().unwrap();
    assert!(out.status.success(), "{out:?}");
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(text.lines().count(), 667);
    for (power, line) in (-342..).zip(text.lines()) {
        let (bits, log2) = line.split_once(' ').unwrap();
        let bits = u128::from_str_radix(bits, 16).unwrap();
        assert_eq!(bits.leading_zeros(), 0, "10^{power}: {line}");
        if power >= 0 {
            let five = times_power_of_five(1, power as u32);
            let count = count_bits(&five);
            let is_one = |at: i32| at >= 0 && five[at as usize / 32] >> (at % 32) & 1 == 1;
            let right = (1..=128).fold(0, |all, i| all << 1 | u128::from(is_one(count - i)));
            assert_eq!(bits, right, "10^{power}");
            assert_eq!(log2, (power + count - 1).to_string(), "10^{power}");
        } else {
            // bits / 2^s is just below 1 / 5^n, and (bits + 1) / 2^s is above it. So a power of two is between
            // bits * 5^n and (bits + 1) * 5^n.
            let below = count_bits(&times_power_of_five(bits, -power as u32));
            let above = count_bits(&times_power_of_five(bits + 1, -power as u32));
            assert_eq!(above, below + 1, "10^{power}: {line}");
            let five = count_bits(&times_power_of_five(1, -power as u32));
            assert_eq!(log2, (power - five).to_string(), "10^{power}");
        }
    }
}

/// Takes some minutes: cargo test --release every_f32 -- --ignored
#[test]
#[ignore]
fn every_f32_and_many_f64_have_the_shortest_text() {
    let dir = &TempDir::new("every_float");
    let bin = &dir.build("fast", FLOAT_TEST, &["-O3"]);
    std::thread::scope(|s| {
        for part in 0..8 {
            s.spawn(move || check_f32(bin, part << 29, 1, 1 << 29));
        }
    });
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(move || check_f64(bin, 50_000_000));
        }
    });
}

/// `uuid.v7` with a clock that stands still, goes back, and goes on. The first time is the one in the example of RFC 9562.
#[test]
fn the_time_of_an_id_always_grows() {
    let source = r#"#include "kraken_rt.h"
#include <time.h>
static struct timespec here = {1645557742, 0};
static int own_clock(clockid_t clock, struct timespec* out) { (void)clock; *out = here; return 0; }
#define clock_gettime own_clock
#include "clock.h"
static void show(const char* what) {
    uint64_t time = kr_time_never_twice();
    printf("%s %llu.%llu\n", what, (unsigned long long)(time >> 12), (unsigned long long)(time & 4095));
}
int main(void) {
    show("first"); show("still"); show("still");
    here.tv_nsec = 999999999; show("end of the second");
    here.tv_sec -= 3600; show("back");
    for (int i = 0; i < 5000; i++) kr_time_never_twice();
    show("still back");
    here.tv_sec += 3602; here.tv_nsec = 500000; show("on");
    return 0;
}
"#;
    let dir = TempDir::new("ids");
    let bin = dir.build("ids", source, &["-O3"]);
    let right = "first 1645557742000.0\nstill 1645557742000.1\nstill 1645557742000.2\nend of the second 1645557742999.4095\n\
                 back 1645557743000.0\nstill back 1645557743001.905\non 1645557744000.2048\n";
    assert_eq!(run(&bin, &[]), right);
}

#[test]
fn sizes_that_do_not_fit_end_in_a_panic() {
    let dir = TempDir::new("huge");
    let bin = dir.build("huge", TEXT_TEST, &["-O3"]);
    for what in ["hex", "base64", "add"] {
        let out = Command::new(&bin).args(["huge", what]).output_in_time().unwrap();
        assert_eq!(
            String::from_utf8_lossy(&out.stderr),
            "kraken panic: out of memory\n",
            "{what}"
        );
    }
}

#[test]
fn only_programs_that_use_a_module_get_its_code() {
    let plain = kraken_to_c("fn main() { print(\"hello\") }\n");
    for module in STD_PARTS {
        let guard = module.lines().find(|l| l.starts_with("#ifndef")).unwrap();
        assert!(!plain.contains(guard), "{guard}");
    }
    // Each part only needs the parts that its comment names.
    let (text, sys) = (KRAKEN_TEXT_H, KRAKEN_SYS_H);
    let (clock, sync) = (KRAKEN_CLOCK_H, KRAKEN_SYNC_H);
    let twice = &[STD_PARTS, STD_PARTS].concat();
    let sets: [&[&str]; 13] = [
        &[text],
        &[KRAKEN_BYTES_H],
        &[text, sys],
        &[text, sys, KRAKEN_FS_H],
        &[text, sys, KRAKEN_OS_H],
        &[clock],
        &[text, sys, clock, KRAKEN_EXEC_H],
        &[clock, sync],
        &[text, sys, clock, sync, KRAKEN_NET_H],
        &[text, sys, clock, KRAKEN_SQLITE_H],
        &[text, sys, clock, sync, KRAKEN_SQLITE_H],
        STD_PARTS,
        twice,
    ];
    let dir = &TempDir::new("modules");
    std::thread::scope(|s| {
        for (i, parts) in sets.into_iter().enumerate() {
            s.spawn(move || {
                let tasks = parts.contains(&KRAKEN_SYNC_H);
                let first = if tasks { "#define KR_TASKS 1\n" } else { "" };
                let cleans_up = if tasks { CLEANS_UP } else { &[] };
                let source = first.to_string() + KRAKEN_RUNTIME_H + &parts.concat();
                let source = source + "int main(void) { return 0; }\n";
                for flag in ["-O0", "-O3"] {
                    run(&dir.build(&format!("set{i}{flag}"), &source, &[flag]), &[]);
                    let flags = [&[flag], cleans_up].concat();
                    run(&dir.build(&format!("clean{i}{flag}"), &source, &flags), &[]);
                }
            });
        }
    });
}

/// How many test programs run now. Each one needs a few open files here, and a Mac allows
/// only 256.
static RUNNING: (Mutex<usize>, Condvar) = (Mutex::new(0), Condvar::new());
const RUNNING_MOST: usize = 40;

struct Turn;

impl Turn {
    fn wait() -> Turn {
        let (count, less) = &RUNNING;
        let full = |n: &mut usize| *n >= RUNNING_MOST;
        *less.wait_while(count.lock().unwrap(), full).unwrap() += 1;
        Turn
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        *RUNNING.0.lock().unwrap() -= 1;
        RUNNING.1.notify_one();
    }
}

/// Runs the program and returns its exit code, output and errors.
fn outcome(command: &mut Command, input: &[u8]) -> (Option<i32>, String, String) {
    outcome_within(LIMIT, command, input)
}

fn outcome_within(limit: Duration, command: &mut Command, input: &[u8]) -> (Option<i32>, String, String) {
    let _turn = Turn::wait();
    let out = command.output_within(limit, input).unwrap();
    let text = |bytes| String::from_utf8(bytes).unwrap();
    (out.status.code(), text(out.stdout), text(out.stderr))
}

/// Builds a test that checks itself, and runs these modes at the same time, each in
/// an empty folder.
fn check_modes(dir: &TempDir, name: &str, source: &str, flags: &[&str], modes: &[&str]) {
    dir.build(name, source, flags);
    run_modes(dir, name, modes);
}

/// Runs these modes of a test that is built already.
fn run_modes(dir: &TempDir, name: &str, modes: &[&str]) {
    let bin = &dir.0.join(name);
    std::thread::scope(|s| {
        for mode in modes {
            s.spawn(move || {
                let folder = dir.0.join(format!("{name}_{mode}"));
                std::fs::create_dir(&folder).unwrap();
                let result = outcome(Command::new(bin).arg(mode).current_dir(&folder), b"");
                assert_eq!(
                    result,
                    (Some(0), String::new(), String::new()),
                    "{name} {mode}"
                );
            });
        }
    });
}

/// The same with ThreadSanitizer, except in an emulator.
fn check_threads(dir: &TempDir, name: &str, source: &str, modes: &[&str]) {
    match thread_sanitizer(dir) {
        Some(flags) => check_modes(dir, name, source, flags, modes),
        None => eprintln!("left out ThreadSanitizer, because this is an emulator"),
    }
}

/// Reading and writing in steps of 7 bytes, like a slow disk or network.
const STEPS: &[&str] = &["-O1", "-DKR_SYS_MOST=7"];

#[test]
fn files_clocks_and_other_programs_work() {
    let dir = &TempDir::new("os");
    let all = &[
        "fs",
        "clock",
        "exec",
        "random",
        "closed",
        "interrupts",
        "threads",
        "here",
        "more_files",
        "starts",
    ];
    std::thread::scope(|s| {
        s.spawn(|| check_modes(dir, "os_fast", OS_TEST, &["-O3"], all));
        s.spawn(|| check_modes(dir, "os_checked", OS_TEST, SANITIZE, all));
        s.spawn(|| check_modes(dir, "os_steps", OS_TEST, STEPS, &["fs", "exec"]));
        s.spawn(|| {
            check_threads(
                dir,
                "os_threads",
                OS_TEST,
                &["exec", "threads", "more_files", "starts"],
            )
        });
    });
}

/// How the compiler builds a program where a crash ends only its task.
const CLEANS_UP: &[&str] = &["-DKR_CLEANS_UP=1", "-fexceptions"];

#[test]
fn tasks_locks_channels_and_shared_values_work() {
    let dir = &TempDir::new("sync");
    let all = &[
        "shared",
        "lock",
        "channel",
        "naps",
        "sides",
        "tasks",
        "changes",
        "no_threads",
        "waits",
        "crowd",
        "select",
        "storm",
        "bursts",
    ];
    let sizes = &[&["-O1", "-DKR_CHECK_ALLOC_SIZE"], CLEANS_UP].concat();
    std::thread::scope(|s| {
        s.spawn(|| check_modes(dir, "sync_fast", SYNC_TEST, &["-O3"], all));
        s.spawn(|| check_modes(dir, "sync_checked", SYNC_TEST, SANITIZE, all));
        s.spawn(|| check_modes(dir, "sync_sizes", SYNC_TEST, sizes, all));
        s.spawn(|| check_threads(dir, "sync_threads", SYNC_TEST, all));
    });
}

#[test]
fn many_tasks_share_a_few_threads() {
    let dir = &TempDir::new("tasks");
    let all = &[
        "moves",
        "registers",
        "many",
        "storm",
        "wakes",
        "blocked",
        "full",
        "places",
        "lowered",
        "limits",
        "os_threads",
        "memory",
        "below",
        "parked",
        "running",
        "turns",
        "quiet",
        "visitors",
        "reuse",
        "order",
        "news",
        "put_back",
        "stolen",
        // The same, while one of the threads waits for connections.
        "net_storm",
        "net_wakes",
        "net_blocked",
        "net_full",
        "net_places",
        "net_lowered",
        "net_limits",
        "net_quiet",
        "net_memory",
        "net_news",
    ];
    let build = |name, flags: &[&str]| {
        let flags = [flags, &["-Wno-infinite-recursion"]].concat();
        check_modes(dir, name, TASKS_TEST, &flags, all);
    };
    std::thread::scope(|s| {
        s.spawn(|| build("tasks_fast", &["-O3"]));
        s.spawn(|| build("tasks_checked", SANITIZE));
        let sizes = [&["-O1", "-DKR_CHECK_ALLOC_SIZE"], CLEANS_UP].concat();
        s.spawn(move || build("tasks_sizes", &sizes));
        s.spawn(|| match thread_sanitizer(dir) {
            Some(flags) => build("tasks_threads", flags),
            None => eprintln!("left out ThreadSanitizer, because this is an emulator"),
        });
    });
}

#[test]
fn a_crash_ends_only_its_task() {
    let dir = &TempDir::new("crash");
    let check = |name: &str, flags: &[&str]| {
        let flags = [flags, CLEANS_UP, &["-Wno-infinite-recursion"]].concat();
        let bin = &dir.build(name, CRASH_TEST, &flags);
        let crash = "kraken panic: list index out of bounds: index 9, len 3";
        let end = "kraken panic: the end";
        std::thread::scope(|s| {
            // The exit code is `None` if the whole program ends.
            for (args, code, message, most) in [
                (&["closes"][..], Some(0), crash, usize::MAX),
                (&["catches"], Some(0), crash, usize::MAX),
                (&["moves"], Some(0), crash, usize::MAX),
                (&["many"], Some(0), crash, usize::MAX),
                (&["code", "0"], Some(1), crash, 1),
                (&["code", "5"], Some(5), crash, 1),
                (&["ends", "main"], None, crash, 1),
                (&["ends", "lock"], None, crash, 1),
                (&["ends", "off"], None, crash, 1),
                (&["ends", "close"], None, crash, 2),
                (&["ends", "fatal"], None, end, 1),
            ] {
                s.spawn(move || {
                    let (got, out, errors) = outcome(Command::new(bin).args(args), b"");
                    let other = errors.lines().find(|line| *line != message);
                    assert_eq!(
                        (got, out.as_str(), other),
                        (code, "", None),
                        "{name} {args:?}"
                    );
                    let count = errors.lines().count();
                    assert!(count > 0 && count <= most, "{name} {args:?}: {count}");
                });
            }
        });
    };
    std::thread::scope(|s| {
        s.spawn(|| check("crash_fast", &["-O3"]));
        s.spawn(|| check("crash_slow", &["-O0", "-g"]));
        s.spawn(|| check("crash_checked", SANITIZE));
        s.spawn(|| check("crash_sizes", &["-O1", "-DKR_CHECK_ALLOC_SIZE"]));
        s.spawn(|| match thread_sanitizer(dir) {
            Some(flags) => check("crash_threads", flags),
            None => eprintln!("left out ThreadSanitizer, because this is an emulator"),
        });
    });
}

/// The result of a task belongs to whoever waits for it, or to the task if nobody does.
#[test]
fn a_task_gives_its_result_to_the_one_who_waits() {
    let dir = &TempDir::new("join");
    let check = |name: &str, flags: &[&str]| {
        let bin = &dir.build(name, JOIN_TEST, &[flags, CLEANS_UP].concat());
        // The sanitizers need more memory themselves.
        let memory = (!flags.iter().any(|flag| flag.starts_with("-fsanitize"))).then_some(&["memory"][..]);
        std::thread::scope(|s| {
            let always = [
                &["each"][..],
                &["many", "1"],
                &["many", "2"],
                &["race", "10000"],
                &["tree", "12"],
                &["tree", "12", "100"],
                &["old"],
                &["requests"],
                &["in_order"],
                &["queue", "1000000"],
            ];
            for args in always.into_iter().chain(memory) {
                s.spawn(move || {
                    let (code, out, errors) = outcome(Command::new(bin).args(args), b"");
                    let crashes = ["list index out of bounds: index 9, len 3", "the task has crashed, so it has no result"];
                    let is_expected = |line: &&str| {
                        line.strip_prefix("kraken panic: ").is_some_and(|message| crashes.contains(&message))
                    };
                    let other = errors.lines().find(|line| !is_expected(line));
                    assert_eq!((code, out.as_str(), other), (Some(0), "", None), "{name} {args:?}");
                });
            }
        });
    };
    std::thread::scope(|s| {
        s.spawn(|| check("join_fast", &["-O3"]));
        s.spawn(|| check("join_checked", SANITIZE));
        s.spawn(|| check("join_sizes", &["-O1", "-DKR_CHECK_ALLOC_SIZE"]));
        s.spawn(|| match thread_sanitizer(dir) {
            Some(flags) => check("join_threads", flags),
            None => eprintln!("left out ThreadSanitizer, because this is an emulator"),
        });
    });
}

/// With only one function, clang knows which one `kr_crash_catch` calls. In `crash_test.c` there
/// are many.
#[test]
fn a_crash_closes_everything_in_a_program_with_one_catch() {
    let dir = &TempDir::new("crash_one");
    std::thread::scope(|s| {
        for level in ["-O0", "-O1", "-O2", "-O3", "-Os"] {
            s.spawn(move || {
                let flags = [&[level], CLEANS_UP].concat();
                let bin = &dir.build(&format!("one{level}"), CRASH_ONE_TEST, &flags);
                let (code, out, _) = outcome(&mut Command::new(bin), b"");
                assert_eq!(
                    (code, out.as_str()),
                    (Some(0), "closed 2 and 1\n"),
                    "{level}"
                );
            });
        }
    });
}

/// The list of functions that led to a crash, from tables written by hand. Many damaged ones may
/// not make the program read anything else.
#[test]
fn the_list_of_calls_reads_only_its_table() {
    let dir = &TempDir::new("calls");
    // On Linux, what finds the way back is only for programs that clean up after a crash.
    let quiet = "-Wno-unused-function";
    std::thread::scope(|s| {
        for (name, flags) in [
            ("fast", &["-O3"][..]),
            ("small", &["-Oz"]),
            ("checked", SANITIZE),
        ] {
            s.spawn(move || {
                let bin = &dir.build(name, CALLS_TEST, &[flags, &[quiet]].concat());
                let (code, out, errors) = outcome(&mut Command::new(bin), b"");
                assert_eq!((code, out.as_str()), (Some(0), "ok\n"), "{name}: {errors}");
            });
        }
    });
}

/// The sanitizers know about the stacks of tasks. If that went wrong, they could also
/// stop finding mistakes.
#[test]
fn the_sanitizers_find_mistakes_in_tasks() {
    let dir = &TempDir::new("tasks_mistakes");
    let quiet = "-Wno-infinite-recursion";
    if let Some(flags) = thread_sanitizer(dir) {
        let bin = &dir.build("race", TASKS_TEST, &[flags, &[quiet]].concat());
        let (code, _, errors) = outcome(Command::new(bin).arg("race"), b"");
        assert_ne!(code, Some(0));
        assert!(errors.contains("data race"), "{errors}");
    }
    // LeakSanitizer does not work on macOS.
    if cfg!(target_os = "linux") {
        let bin = &dir.build("leak", TASKS_TEST, &[SANITIZE, &[quiet]].concat());
        let (code, _, errors) = outcome(Command::new(bin).arg("leak"), b"");
        assert_ne!(code, Some(0));
        assert!(errors.contains("100 byte(s) leaked"), "{errors}");
    }
}

/// Without `KR_TASKS`, a task that has moved would use the data of its old thread.
#[test]
fn a_program_with_tasks_has_to_say_so() {
    let dir = TempDir::new("tasks_missing");
    let path = dir.0.join("missing.c");
    let source = [KRAKEN_RUNTIME_H, KRAKEN_CLOCK_H, KRAKEN_SYNC_H].concat();
    std::fs::write(&path, source).unwrap();
    let out = Command::new("clang")
        .args(["-std=c11", "-fsyntax-only"])
        .arg(&path)
        .output_in_time();
    let errors = String::from_utf8(out.unwrap().stderr).unwrap();
    assert!(errors.contains("needs `#define KR_TASKS 1`"), "{errors}");
}

#[test]
fn mistakes_with_tasks_end_with_a_message() {
    let dir = TempDir::new("sync_panics");
    let flags = &["-O3", "-Wno-infinite-recursion"];
    let bin = &dir.build("panics", SYNC_TEST, flags);
    // Here the task has moved between threads, on a stack that others have used.
    let moved = &dir.build("moved", TASKS_TEST, flags);
    let all_wait = |open: usize| {
        format!(
            "too many tasks: {open} are open, and each of them waits for another one to end. Start fewer at the same \
             time, or allow more with `sync.set_task_limit`"
        )
    };
    let (two, three) = (all_wait(2), all_wait(3));
    let one = "too many tasks: 1 is open, and it waits for another one to end. Start fewer at the same time, or allow \
               more with `sync.set_task_limit`";
    std::thread::scope(|s| {
        for (what, message) in [
            ("twice", "this task waits for a lock that it holds itself"),
            ("other", "could not unlock"),
            ("all", three.as_str()),
            ("behind", one), // the other one has ended, and the limit is lower now
            ("wait", "a task cannot wait until every task has ended"),
            ("none", "could not start a thread"),
            ("none_os", "could not start a thread"),
            ("stack", "stack overflow"),
            ("room", "a channel needs room for at least one value"),
            ("limit", "the limit has to allow at least one task"),
            ("select", "a `select` without channels would wait forever"),
            ("in_use", "dropped a lock that is still in use"),
        ] {
            s.spawn(move || {
                let got = outcome(Command::new(bin).args(["panic", what]), b"");
                let wanted = format!("kraken panic: {message}\n");
                assert_eq!(got, (None, String::new(), wanted), "{what}");
            });
        }
        for (what, message) in [
            ("stack", "stack overflow"),
            ("arrays", "stack overflow"),
            ("os_stack", "stack overflow"),
            ("os_arrays", "stack overflow"),
            ("os_wait", "a task cannot wait until every task has ended"),
            ("last_place", two.as_str()),
            // It is a different moment each time.
            ("places", three.as_str()),
            ("places", three.as_str()),
            ("places", three.as_str()),
        ] {
            s.spawn(move || {
                let got = outcome(Command::new(moved).args(["panic", what]), b"");
                let wanted = format!("kraken panic: {message}\n");
                assert_eq!(got, (None, String::new(), wanted), "{what}");
            });
        }
    });
}

#[test]
fn connections_work() {
    let dir = &TempDir::new("net");
    let all = &[
        "errors",
        "limits",
        "parts",
        "closing",
        "stop",
        "stop_time",
        "echo",
        "interrupts",
        "large",
        "many",
        "idle",
        "park",
        "room",
        "pollers",
        "order",
        "quick",
        "both",
        "closed",
        "share",
        "handles",
        "wait",
        "late",
        "now",
        "ends",
        "busy",
        "lookups",
        "udp",
        "unix",
        // The same, but in a task, which waits in another way.
        "task_errors",
        "task_limits",
        "task_large",
        "task_parts",
        "task_closing",
        "task_udp",
        "task_unix",
    ];
    // Larger steps than for files, because each one can become a packet.
    let steps = &["-O1", "-DKR_SYS_MOST=997"];
    std::thread::scope(|s| {
        s.spawn(|| check_modes(dir, "net_fast", NET_TEST, &["-O3"], all));
        s.spawn(|| check_modes(dir, "net_checked", NET_TEST, SANITIZE, all));
        s.spawn(|| check_modes(dir, "net_steps", NET_TEST, steps, &all[1..7]));
        s.spawn(|| check_threads(dir, "net_threads", NET_TEST, all));
    });
    // Alone, because on macOS it can reach other listeners with the same port.
    check_modes(dir, "net_addresses", NET_TEST, SANITIZE, &["addresses"]);
}

/// `net_test serve`, which sends every line back.
struct Server {
    child: Child,
    _watch: Watch,
    out: BufReader<ChildStdout>,
    port: u16,
}

impl Server {
    fn start(command: &mut Command) -> Self {
        let (mut child, watch) = command.stdout(Stdio::piped()).spawn_within(LIMIT).unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        let mut server = Server {
            child,
            _watch: watch,
            out,
            port: 0,
        };
        server.port = server.line().parse().unwrap();
        server
    }

    fn line(&mut self) -> String {
        let mut line = String::new();
        self.out.read_line(&mut line).unwrap();
        line.trim_end().to_string()
    }

    fn signal(&self, name: &str) {
        // The shell has its own `kill`. Small Linux systems have no other one.
        let kill = format!("kill {name} {}", self.child.id());
        let done = Command::new("sh").args(["-c", &kill]).status().unwrap();
        assert!(done.success());
    }

    fn visit(&self) -> TcpStream {
        let visitor = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        visitor
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        visitor
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Sends the rest of a line and checks what comes back.
fn say(visitor: &mut TcpStream, text: &str, wanted: &str) {
    visitor.write_all(text.as_bytes()).unwrap();
    let mut got = vec![0; wanted.len()];
    visitor.read_exact(&mut got).unwrap();
    assert_eq!(String::from_utf8(got).unwrap(), wanted);
}

fn ended(visitor: &mut TcpStream) -> bool {
    visitor.read(&mut [0]).unwrap() == 0
}

#[test]
fn a_server_stops_cleanly_when_asked() {
    let dir = &TempDir::new("net_signals");
    let check = |name: &str, flags: &[&str]| {
        let bin = &dir.build(name, NET_TEST, flags);
        for signal in ["-TERM", "-INT"] {
            let mut server = Server::start(Command::new(bin).arg("serve"));
            let mut idle = server.visit();
            let mut busy = server.visit();
            say(&mut idle, "one\n", "one\n");
            say(&mut busy, "two\n", "two\n");
            busy.write_all(b"half").unwrap();
            std::thread::sleep(Duration::from_millis(200)); // until the server has it
            server.signal(signal);
            assert_eq!(server.line(), "stopping");
            assert!(ended(&mut idle), "nothing to wait for");
            say(&mut busy, " a line\n", "half a line\n");
            assert!(ended(&mut busy), "no more after this one");
            assert_eq!(server.line(), "all done");
            assert_eq!(server.child.wait().unwrap().code(), Some(0));
        }

        // The second time, it ends at once.
        for (signal, number) in [("-TERM", 15), ("-INT", 2)] {
            let mut server = Server::start(Command::new(bin).arg("serve"));
            let mut busy = server.visit();
            say(&mut busy, "one\n", "one\n");
            busy.write_all(b"half").unwrap();
            std::thread::sleep(Duration::from_millis(200));
            server.signal("-TERM");
            assert_eq!(server.line(), "stopping");
            server.signal(signal);
            assert_eq!(server.child.wait().unwrap().signal(), Some(number));
        }

        // A signal that whoever started it ignores stays ignored.
        let mut server = Server::start(Command::new(bin).arg("serve_quiet"));
        server.signal("-INT");
        std::thread::sleep(Duration::from_millis(100));
        say(&mut server.visit(), "still here\n", "still here\n");
        server.signal("-TERM");
        assert_eq!(server.line(), "stopping");
    };
    std::thread::scope(|s| {
        s.spawn(|| check("serve_fast", &["-O3"]));
        s.spawn(|| check("serve_checked", SANITIZE));
        s.spawn(|| match thread_sanitizer(dir) {
            Some(flags) => check("serve_threads", flags),
            None => eprintln!("left out ThreadSanitizer, because this is an emulator"),
        });
    });
}

#[test]
fn arguments_environment_input_and_exit_codes_work() {
    let dir = TempDir::new("os_values");
    for (name, flags) in [("values_fast", &["-O3"][..]), ("values_checked", SANITIZE)] {
        let bin = dir.build(name, OS_TEST, flags);
        let command = |mode: &str| {
            let mut command = Command::new(&bin);
            command.arg(mode);
            command
        };
        let bad = OsStr::from_bytes(b"caf\xe9");
        let ok = |code: i32, out: &str| (Some(code), out.to_string(), String::new());

        let got = outcome(command("args").args(["", "a b", "\u{1f980}", "$HOME"]), b"");
        assert_eq!(got, ok(0, "0[args][][a b][\u{1f980}][$HOME]"));
        assert_eq!(
            outcome(command("args").arg(bad), b""),
            ok(0, "-2"),
            "not valid UTF-8"
        );

        for (variable, wanted) in [
            ("KR_SET", "0 1 [a=b \u{e9}]"),
            ("KR_EMPTY", "0 1 []"),
            ("KR_BAD", "-2 1 []"),
            ("KR_NOT_SET", "0 0 []"),
            ("KR_SET=a", "0 0 []"),
            ("", "0 0 []"),
        ] {
            let mut command = command("env");
            command
                .arg(variable)
                .env("KR_SET", "a=b \u{e9}")
                .env("KR_EMPTY", "")
                .env("KR_BAD", bad);
            assert_eq!(outcome(&mut command, b""), ok(0, wanted), "{variable}");
        }

        for (input, wanted) in [
            (&b""[..], "0 0 []\n"),
            (
                b"one\r\n\ntwo\rx\n\xc3\xa9",
                "0 1 [one]\n0 1 []\n0 1 [two\rx]\n0 1 [\u{e9}]\n0 0 []\n",
            ),
            (b"last\r", "0 1 [last\r]\n0 0 []\n"),
            (b"\xff\nok\n", "-2 1 []\n0 1 [ok]\n0 0 []\n"),
            (
                b"123456\n1234567\n",
                "0 1 [123456]\n-3 1 []\n0 1 []\n0 0 []\n",
            ),
            // A line break of two bytes does not count either.
            (b"123456\r\nend", "0 1 [123456]\n0 1 [end]\n0 0 []\n"),
            (b"123456\r7\n", "-3 1 []\n0 1 []\n0 0 []\n"),
            (b"123456\r", "-3 1 []\n0 0 []\n"),
        ] {
            let got = outcome(command("lines").arg("6"), input);
            assert_eq!(got, ok(0, wanted), "{}", input.escape_ascii());
        }

        let large: Vec<u8> = (0..100_000u32).map(|i| (i * 7 % 251) as u8).collect();
        let sum = |bytes: &[u8]| {
            let add = |sum: u32, &b: &u8| sum.wrapping_mul(31).wrapping_add(b.into());
            bytes.iter().fold(0, add)
        };
        for (input, max, wanted) in [
            (&b""[..], 0, "0 0 0"),
            (b"x", 0, "-3 0 0"),
            (b"\xff\0", 2, &format!("0 2 {}", 255 * 31)),
            (b"abc", 2, "-3 0 0"),
            (&large, 100_000, &format!("0 100000 {}", sum(&large))),
            (
                &large[..4096],
                4096,
                &format!("0 4096 {}", sum(&large[..4096])),
            ),
        ] {
            let got = outcome(command("rest").arg(max.to_string()), input);
            // After too much, what comes next depends on how much was read at once.
            let first = got.1.lines().next().map(String::from);
            assert_eq!((got.0, first.as_deref()), (Some(0), Some(wanted)), "{max}");
            if !wanted.starts_with('-') {
                assert_eq!(got.1, format!("{wanted}\n0 0 0\n"), "nothing is left");
            }
        }
        for (input, wanted) in [
            (&b"one\ntwo\nthree"[..], "one|0 [two\nthree]"),
            (b"one\n", "one|0 []"),
            (b"one\n\xff", "one|-2 []"),
            (b"one\n0123456789", "one|0 [0123456789]"),
            (b"one\n0123456789a", "one|-3 []"),
        ] {
            let got = outcome(command("text").arg("10"), input);
            assert_eq!(got, ok(0, wanted), "{}", input.escape_ascii());
        }

        // The question has to be on the screen before the program waits for input.
        let mut ask = command("ask");
        let ask = ask.stdin(Stdio::piped()).stdout(Stdio::piped());
        let (mut child, _watch) = ask.spawn_within(LIMIT).unwrap();
        let mut out = child.stdout.take().unwrap();
        let (send, question) = std::sync::mpsc::channel();
        let answer = std::thread::spawn(move || {
            let mut text = [0; 6];
            out.read_exact(&mut text).unwrap();
            send.send(text).unwrap();
            let mut rest = String::new();
            out.read_to_string(&mut rest).unwrap();
            rest
        });
        let asked = question.recv_timeout(Duration::from_secs(20));
        child.stdin.take().unwrap().write_all(b"Ada\n").unwrap();
        assert_eq!(
            (asked, answer.join().unwrap()),
            (Ok(*b"Name? "), "Ada".into())
        );
        assert!(child.wait().unwrap().success());

        for (code, wanted) in [("0", 0), ("7", 7), ("255", 255), ("256", 255), ("-1", 255)] {
            let got = outcome(command("exit").arg(code), b"");
            assert_eq!(
                got,
                (Some(wanted), "printed".into(), "error\n".into()),
                "exit {code}"
            );
        }
    }
}

/// ThreadSanitizer does not look at these two functions of SQLite. They race on purpose.
///
/// - `unixOpen` says so in a comment.
/// - `walIndexRecover` sets a number while `walTryBeginRead` can read it without a lock.
///   The reader later checks, with a lock, that nothing has changed. Its read is atomic,
///   and clang always checks those, so only leaving out the writer helps.
///
/// Hiding the reports when the test runs is not enough. On Linux, the program that looks
/// up names for a report prints an error about the database file before it is hidden.
const SQLITE_RACES: &str = "fun:unixOpen\nfun:walIndexRecover\n";

/// A folder that stays there for the next run.
fn kept_folder(name: &str) -> PathBuf {
    // The tests are in target/debug/deps.
    let tests = std::env::current_exe().unwrap();
    tests.ancestors().nth(2).unwrap().join(name)
}

/// Compiles SQLite, or returns the object file from an earlier run. That is in Cargo's
/// folder, because it takes about 15 seconds of processor time, or 35 with checks.
fn sqlite_object(name: &str, flags: &[&str]) -> String {
    let clang = Command::new("clang").arg("--version").output_in_time().unwrap();
    let mut hash = DefaultHasher::new();
    (
        sqlite::SOURCE,
        sqlite::FLAGS,
        flags,
        SQLITE_RACES,
        clang.stdout,
    )
        .hash(&mut hash);
    let kept = kept_folder("sqlite");
    let object = kept.join(format!("{name}-{:016x}.o", hash.finish()));
    if !object.exists() {
        let dir = TempDir::new(&format!("sqlite_{name}"));
        let source = dir.0.join("sqlite3.c");
        let new = kept.join(format!("{name}-{}.new", std::process::id()));
        std::fs::create_dir_all(&kept).unwrap();
        std::fs::write(&source, sqlite::SOURCE).unwrap();
        let mut command = Command::new("clang");
        if flags.contains(&"-fsanitize=thread") {
            let races = dir.0.join("races");
            std::fs::write(&races, SQLITE_RACES).unwrap();
            command.arg(format!("-fsanitize-ignorelist={}", races.display()));
        }
        command
            .args(sqlite::FLAGS)
            .args(flags)
            .arg("-c")
            .arg(&source)
            .arg("-o")
            .arg(&new);
        // Nothing else takes this long: 168 seconds next to all other tests on four processors.
        let result = outcome_within(3 * LIMIT, &mut command, b"");
        assert_eq!(
            result,
            (Some(0), String::new(), String::new()),
            "SQLite, {name}"
        );
        // Another run can do the same at this moment. Both files are good.
        std::fs::rename(&new, &object).unwrap();
    }
    object.into_os_string().into_string().unwrap()
}

#[test]
fn databases_work() {
    let dir = &TempDir::new("sqlite");
    let all = &[
        "open",
        "statements",
        "values",
        "transactions",
        "search",
        "tasks",
        "crash",
        "gives_up",
    ];
    let check = |name: &str, sqlite: &str, flags: &[&str]| {
        std::thread::scope(|s| {
            s.spawn(|| check_modes(dir, name, SQLITE_TEST, &[flags, &[sqlite]].concat(), all));
            s.spawn(|| {
                let name = &format!("{name}_turns");
                let flags = &[flags, &["-DKR_TASKS=1", sqlite]].concat();
                check_modes(dir, name, SQLITE_TEST, flags, &["turns", "gives_up"]);
            });
        });
    };
    std::thread::scope(|s| {
        s.spawn(|| {
            let sqlite = &sqlite_object("fast", &[]);
            let sizes = &["-O1", "-DKR_CHECK_ALLOC_SIZE"];
            std::thread::scope(|s| {
                s.spawn(|| check("sqlite_fast", sqlite, &["-O3"]));
                s.spawn(|| check("sqlite_sizes", sqlite, sizes));
            });
        });
        s.spawn(|| {
            check(
                "sqlite_checked",
                &sqlite_object("checked", SANITIZE),
                SANITIZE,
            )
        });
        s.spawn(|| match thread_sanitizer(dir) {
            Some(flags) => check("sqlite_threads", &sqlite_object("threads", flags), flags),
            None => eprintln!("left out ThreadSanitizer, because this is an emulator"),
        });
    });
}

/// `sqlite.h` declares the functions of SQLite itself. They have to be the real ones.
#[test]
fn the_declarations_of_sqlite_are_right() {
    let version = "3.55.0";
    let source = std::str::from_utf8(sqlite::SOURCE).unwrap();
    assert!(source.contains(&format!("#define SQLITE_VERSION        \"{version}\"\n")));
    let about = include_str!("sqlite/README.md");
    assert!(about.starts_with(&format!("# SQLite {version}\n")));

    // The compiler refuses a second declaration that differs from the first.
    let dir = TempDir::new("sqlite_names");
    std::fs::write(dir.0.join("sqlite3.c"), sqlite::SOURCE).unwrap();
    let mut test = String::from("#include \"sqlite3.c\"\n");
    for part in ["kraken_rt", "text", "sys", "clock", "sqlite"] {
        writeln!(test, "#include \"{part}.h\"").unwrap();
    }
    let names = KRAKEN_SQLITE_H
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|name| name.starts_with("KR_SQLITE_") && *name != "KR_SQLITE_COPY");
    let mut count = 0;
    for name in names {
        let real = &name["KR_".len()..];
        writeln!(test, "_Static_assert({name} == {real}, \"{name}\");").unwrap();
        count += 1;
    }
    assert!(count > 20);
    for (ours, real) in [
        ("KR_DB_INT", "SQLITE_INTEGER"),
        ("KR_DB_FLOAT", "SQLITE_FLOAT"),
        ("KR_DB_TEXT", "SQLITE_TEXT"),
        ("KR_DB_BLOB", "SQLITE_BLOB"),
        ("KR_DB_NULL", "SQLITE_NULL"),
        ("KR_DB_SQL_MOST", "SQLITE_MAX_LENGTH"),
    ] {
        writeln!(test, "_Static_assert((int){ours} == {real}, \"{ours}\");").unwrap();
    }
    test += "int main(void) { return KR_SQLITE_COPY == SQLITE_TRANSIENT ? 0 : 1; }\n";
    let file = dir.0.join("names.c");
    std::fs::write(&file, test).unwrap();
    let mut command = Command::new("clang");
    command.args(sqlite::FLAGS).arg("-fsyntax-only").arg(&file);
    let result = outcome(&mut command, b"");
    assert_eq!(result, (Some(0), String::new(), String::new()));
}

/// Compiles libdeflate into this folder.
fn libdeflate_object(dir: &TempDir, name: &str, flags: &[&str]) -> String {
    let source = dir.0.join(format!("libdeflate_{name}.c"));
    let object = source.with_extension("o");
    std::fs::write(&source, libdeflate::SOURCE).unwrap();
    let mut command = Command::new("clang");
    command.args(libdeflate::FLAGS).args(flags).arg("-c");
    command.arg(&source).arg("-o").arg(&object);
    assert_eq!(
        outcome(&mut command, b""),
        (Some(0), String::new(), String::new())
    );
    object.into_os_string().into_string().unwrap()
}

#[test]
fn packing_works() {
    let dir = &TempDir::new("compress");
    let all = &["there_and_back", "most", "broken", "others", "tasks"];
    let check = |name: &str, flags: &[&str], library: &[&str], modes: &[&str]| {
        let object = libdeflate_object(dir, name, library);
        let flags = &[flags, &[&object]].concat();
        check_modes(
            dir,
            &format!("compress_{name}"),
            COMPRESS_TEST,
            flags,
            modes,
        );
    };
    std::thread::scope(|s| {
        s.spawn(|| check("fast", &["-O3"], &[], all));
        s.spawn(|| check("sizes", &["-O1", "-DKR_CHECK_ALLOC_SIZE"], &[], all));
        s.spawn(|| check("checked", SANITIZE, SANITIZE, all));
        s.spawn(|| match thread_sanitizer(dir) {
            // The other modes have only one thread.
            Some(flags) => check("threads", flags, flags, &["tasks"]),
            None => eprintln!("left out ThreadSanitizer, because this is an emulator"),
        });
    });
}

/// `compress.h` declares the functions of libdeflate itself. They have to be the real ones.
#[test]
fn the_declarations_of_libdeflate_are_right() {
    let source = std::str::from_utf8(libdeflate::SOURCE).unwrap();
    let find = |name: &str| {
        let script = include_str!("../../scripts/runtime/libdeflate.py");
        let start = script.find(&format!("\n{name} = \"")).unwrap() + name.len() + 5;
        script[start..].split('"').next().unwrap()
    };
    let version = find("VERSION");
    assert!(source.starts_with(&format!("/* libdeflate {version} in one file")));
    assert!(source.contains(&format!(
        "#define LIBDEFLATE_VERSION_STRING\t\"{version}\"\n"
    )));
    let about = include_str!("libdeflate/README.md");
    assert!(about.starts_with(&format!("# libdeflate {version}\n")));
    assert!(about.contains(&format!("/v{version}.tar.gz>")));
    assert!(about.contains(&format!("`{}`", find("SHA256"))));

    // The compiler refuses a second declaration that differs from the first.
    let dir = TempDir::new("libdeflate_names");
    std::fs::write(dir.0.join("libdeflate.c"), libdeflate::SOURCE).unwrap();
    let mut test = String::from("#include \"libdeflate.c\"\n");
    for part in ["kraken_rt", "text", "sys", "compress"] {
        writeln!(test, "#include \"{part}.h\"").unwrap();
    }
    for (ours, real) in [
        ("KR_DEFLATE_OK", "LIBDEFLATE_SUCCESS"),
        ("KR_DEFLATE_NO_ROOM", "LIBDEFLATE_INSUFFICIENT_SPACE"),
    ] {
        writeln!(
            test,
            "_Static_assert((int){ours} == (int){real}, \"{ours}\");"
        )
        .unwrap();
    }
    test += "int main(void) { return 0; }\n";
    let file = dir.0.join("names.c");
    std::fs::write(&file, test).unwrap();
    let mut command = Command::new("clang");
    command
        .args(libdeflate::FLAGS)
        .args(["-D_GNU_SOURCE", "-fsyntax-only"])
        .arg(&file);
    let result = outcome(&mut command, b"");
    assert_eq!(result, (Some(0), String::new(), String::new()));
}

/// ThreadSanitizer does not look at these functions of AWS-LC. They set `errno`, which belongs to
/// the thread. Tasks share a thread, but for ThreadSanitizer each of them is one.
const AWSLC_RACES: &str = "fun:*clear_system_error*\nfun:fill_with_entropy\n";

/// Compiles AWS-LC, or returns the folder from an earlier run. It has `libawslc.a` and
/// `include`.
fn awslc_folder(name: &str, flags: &[&str]) -> PathBuf {
    // Each build already uses all processors.
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap();
    let clang = Command::new("clang").arg("--version").output_in_time().unwrap();
    let platform = &awslc::this_platform();
    let mut hash = DefaultHasher::new();
    let key = awslc::key(platform);
    (awslc::SOURCE, key, flags, clang.stdout).hash(&mut hash);
    let threads = flags.contains(&"-fsanitize=thread");
    if threads {
        AWSLC_RACES.hash(&mut hash);
    }
    let kept = kept_folder("awslc");
    let folder = kept.join(format!("{name}-{:016x}", hash.finish()));
    if !folder.exists() {
        let dir = TempDir::new(&format!("awslc_{name}"));
        let files = dir.0.join("files");
        let new = kept.join(format!("{name}-{}.new", std::process::id()));
        std::fs::create_dir(&files).unwrap();
        std::fs::create_dir_all(&new).unwrap();
        let races = dir.0.join("races");
        std::fs::write(&races, AWSLC_RACES).unwrap();
        let ignore = &format!("-fsanitize-ignorelist={}", races.display());
        let mut flags = flags.to_vec();
        if threads {
            flags.push(ignore);
        }
        awslc::build(platform, &files, &flags, false, &new.join("libawslc.a")).unwrap();
        for (path, bytes) in awslc::unpack(awslc::SOURCE).unwrap() {
            if path.starts_with("include/") {
                std::fs::create_dir_all(new.join(&path).parent().unwrap()).unwrap();
                std::fs::write(new.join(&path), bytes).unwrap();
            }
        }
        // Another run can be faster. Then this one is not needed.
        if std::fs::rename(&new, &folder).is_err() {
            assert!(folder.exists(), "cannot keep {}", folder.display());
            std::fs::remove_dir_all(&new).unwrap();
        }
    }
    folder
}

/// What clang needs for a program that uses AWS-LC, besides `flags`.
fn awslc_flags(name: &str, flags: &[&str]) -> Vec<String> {
    let folder = awslc_folder(name, flags);
    let mut all = vec![
        format!("-I{}", folder.join("include").display()),
        folder.join("libawslc.a").display().to_string(),
    ];
    all.extend([awslc::LINK, awslc::LINK_SYSTEM].concat().iter().map(|flag| flag.to_string()));
    all
}

/// Runs a test of TLS with several kinds of AWS-LC and flags.
fn check_tls(dir: &TempDir, name: &str, source: &str, modes: &[&str]) {
    std::fs::write(dir.0.join("test_certs.h"), TEST_CERTS).unwrap();
    let check = |kind: &str, library: &[&str], flags: &[&str]| {
        let library = awslc_flags(kind.split('_').next().unwrap(), library);
        let mut all: Vec<&str> = library.iter().map(|flag| flag.as_str()).collect();
        all.extend(["-D_GNU_SOURCE"]);
        all.extend(flags);
        check_modes(dir, &format!("{name}_{kind}"), source, &all, modes);
    };
    std::thread::scope(|s| {
        s.spawn(|| check("fast", &[], &["-O3"]));
        s.spawn(|| check("fast_sizes", &[], &["-O1", "-DKR_CHECK_ALLOC_SIZE"]));
        s.spawn(|| check("checked", SANITIZE, SANITIZE));
        s.spawn(|| match thread_sanitizer(dir) {
            Some(flags) => check("threads", flags, flags),
            None => eprintln!("left out ThreadSanitizer, because this is an emulator"),
        });
    });
}

#[test]
fn the_tls_library_works() {
    let dir = &TempDir::new("awslc");
    let all = &["answers", "handshakes", "refuses", "ends", "shared"];
    check_tls(dir, "awslc", AWSLC_TEST, all);

    // Nobody has to install a library to run the finished program.
    let tool: &[&str] = if cfg!(target_os = "macos") {
        &["otool", "-L"]
    } else {
        &["ldd"]
    };
    let mut command = Command::new(tool[0]);
    command.args(&tool[1..]).arg(dir.0.join("awslc_fast"));
    let (code, needs, _) = outcome(&mut command, b"");
    assert_eq!(code, Some(0));
    assert!(
        needs.contains("libSystem") || needs.contains("libc.so"),
        "{needs}"
    );
    for wrong in ["c++", "ssl", "crypto", "gcc", "unwind"] {
        assert!(!needs.contains(wrong), "{needs}");
    }
}

#[test]
fn encrypted_connections_work() {
    let dir = &TempDir::new("tls");
    let mut all = vec!["talks", "refuses", "limits", "pieces", "task_pieces"];
    all.extend(["many", "system", "texts", "alerts"]);
    all.extend(["serve_talks", "serve_hosts", "serve_alpn", "serve_certs"]);
    all.extend(["serve_refuses", "serve_pieces", "serve_stops", "serve_many"]);
    all.extend(["park_starts", "park_many", "park_stops", "files", "waits_outside", "late", "now"]);
    all.extend(["shared_both_ways", "shared_writers", "shared_ends"]);
    all.extend(["shared_keys", "gathers", "parts", "some"]);
    if cfg!(target_os = "macos") {
        all.extend(["system_many", "system_late"]);
    } else {
        all.extend(["list_file", "list_folder", "list_none", "list_bad"]);
        all.extend(["list_empty", "list_long", "list_other", "list_refuses", "list_at_once"]);
        all.extend(["list_spelling", "list_reader", "list_edits"]);
    }
    check_tls(dir, "tls", TLS_TEST, &all);

    // The other side sends and takes 7 bytes at a time.
    let library = awslc_flags("fast", &[]);
    let mut flags: Vec<&str> = library.iter().map(|flag| flag.as_str()).collect();
    flags.extend(["-D_GNU_SOURCE"]);
    flags.extend(STEPS);
    check_modes(
        dir,
        "tls_steps",
        TLS_TEST,
        &flags,
        &[
            "refuses",
            "limits",
            "many",
            "serve_refuses",
            "serve_stops",
            "park_starts",
            "shared_ends",
            "alerts",
        ],
    );
}

/// `tls.h` declares the functions of AWS-LC itself. They have to be the real ones.
#[test]
fn the_declarations_of_aws_lc_are_right() {
    // `tls_test.c` includes both, and the compiler refuses a second declaration that differs
    // from the first. This compares the numbers.
    let end = KRAKEN_TLS_H.find("---- End of AWS-LC ----").unwrap();
    let mut test = String::new();
    for part in ["err", "pem", "ssl", "x509"] {
        writeln!(test, "#include <openssl/{part}.h>").unwrap();
    }
    test += "#define KR_TASKS 1\n";
    test += awslc::ASKS_SYSTEM;
    for part in ["kraken_rt", "text", "sys", "clock", "sync", "net", "tls"] {
        writeln!(test, "#include \"{part}.h\"").unwrap();
    }
    let mut count = 0;
    for line in KRAKEN_TLS_H[..end].split([',', '{', '\n']) {
        if let Some((name, _)) = line.split_once(" = ") {
            let name = name.trim();
            let real = name.strip_prefix("KR_").unwrap();
            writeln!(test, "_Static_assert({name} == {real}, \"{name}\");").unwrap();
            count += 1;
        }
    }
    assert!(count > 30, "{count}");
    test += "int main(void) { return 0; }\n";
    let dir = TempDir::new("tls_names");
    let library = awslc_flags("fast", &[]);
    let mut flags: Vec<&str> = library.iter().map(|flag| flag.as_str()).collect();
    flags.extend(["-D_GNU_SOURCE", "-O1"]);
    dir.build("names", &test, &flags);
}

#[test]
fn the_source_of_the_tls_library_is_complete() {
    // This also compares the checksum of everything.
    let files = awslc::unpack(awslc::SOURCE).unwrap();
    let find = |name: &str| {
        files
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, bytes)| bytes)
    };
    let mut platforms = Vec::new();
    let mut count = 0;
    for line in awslc::FILES.lines().filter(|line| !line.starts_with('#')) {
        if line.starts_with('[') {
            platforms.push(line);
            continue;
        }
        let file = line.split(' ').next().unwrap();
        assert!(find(file).is_some(), "`{file}` is not there");
        count += 1;
    }
    let wanted = [
        "[all]",
        "[linux-aarch64]",
        "[linux-x86_64]",
        "[macos-aarch64]",
        "[macos-x86_64]",
    ];
    platforms.sort();
    assert_eq!(platforms, wanted);
    assert!(count > 700, "{count}");
    for unknown in ["all", "windows-x86_64"] {
        assert_eq!(awslc::key(unknown), unknown, "it has no files");
    }
    assert!(find("LICENSE").unwrap() == include_bytes!("awslc/LICENSE"));

    let script = include_str!("../../scripts/runtime/awslc.py");
    let about = include_str!("awslc/README.md");
    let value = |name: &str| {
        let line = script
            .lines()
            .find_map(|line| line.strip_prefix(name))
            .unwrap();
        line.trim_matches([' ', '=', '"']).to_string()
    };
    let version = value("VERSION");
    assert!(about.starts_with(&format!("# AWS-LC {version}\n")));
    assert!(about.contains(&format!("/v{version}.tar.gz>")));
    assert!(about.contains(&format!("`{}`", value("SHA256"))));
    let base = String::from_utf8_lossy(find("include/openssl/base.h").unwrap());
    assert!(base.contains(&format!(
        "#define AWSLC_VERSION_NUMBER_STRING \"{version}\""
    )));

    let dir = TempDir::new("awslc_none");
    let error = awslc::build("windows-x86_64", &dir.0, &[], false, &dir.0.join("lib.a"));
    assert_eq!(
        error,
        Err("TLS is not available for windows-x86_64".to_string())
    );
}

/// A damaged file is an error, and nothing is written outside the folder.
#[test]
fn unpacking_the_tls_library_is_safe() {
    fn crc(bytes: &[u8]) -> u32 {
        !bytes.iter().fold(!0u32, |c, &b| {
            (0..8).fold(c ^ u32::from(b), |c, _| (c >> 1) ^ (0xedb8_8320 * (c & 1)))
        })
    }
    /// With `packed` as the packed form of `plain`.
    fn gzip(packed: &[u8], plain: &[u8]) -> Vec<u8> {
        let mut out = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 3];
        out.extend(packed);
        out.extend(crc(plain).to_le_bytes());
        out.extend((plain.len() as u32).to_le_bytes());
        out
    }
    fn stored(plain: &[u8]) -> Vec<u8> {
        let len = plain.len() as u16;
        let mut out = vec![1];
        out.extend(len.to_le_bytes());
        out.extend((!len).to_le_bytes());
        out.extend(plain);
        gzip(&out, plain)
    }
    fn tar(name: &str, kind: u8, size: &str, bytes: &[u8]) -> Vec<u8> {
        let mut out = vec![0; 512];
        out[..name.len()].copy_from_slice(name.as_bytes());
        out[124..124 + size.len()].copy_from_slice(size.as_bytes());
        out[156] = kind;
        out.extend(bytes);
        out.resize(out.len().next_multiple_of(512) + 1024, 0);
        out
    }
    let damaged = || Err("the source of AWS-LC is damaged".to_string());
    let good = tar("a/b.c", b'0', "00000000005", b"hello");
    let files = Ok(vec![("a/b.c".to_string(), b"hello".to_vec())]);
    assert_eq!(awslc::unpack(&stored(&good)), files);
    for (name, kind, size) in [
        ("/a.c", b'0', "00000000005"),
        ("../a.c", b'0', "00000000005"),
        ("a/../../b.c", b'0', "00000000005"),
        ("a.c", b'2', "00000000005"),
        ("a.c", b'0', "77777777777"),
        ("a.c", b'0', "1777777777777777777777"),
        ("a.c", b'0', "-0000000001"),
    ] {
        let bad = stored(&tar(name, kind, size, b"hello"));
        assert_eq!(awslc::unpack(&bad), damaged(), "{name} {size}");
    }

    // Packed by zlib, with its fixed code.
    let plain = b"abcabcabcabcabcabc, and then abcabc again. ".repeat(3);
    let packed = [
        75, 76, 74, 78, 68, 69, 58, 10, 137, 121, 41, 10, 37, 25, 169, 121, 10, 16, 1, 133, 196,
        244, 196, 204, 60, 61, 133, 68, 154, 40, 5, 0,
    ];
    assert_eq!(awslc::gunzip(&gzip(&packed, &plain)), Some(plain.clone()));
    let mut other = plain.clone();
    other[7] ^= 1;
    assert_eq!(awslc::gunzip(&gzip(&packed, &other)), None);

    // Nothing makes it stop or read outside, however wrong the bytes are.
    let mut random = Random::new();
    let start = &awslc::SOURCE[10..5000];
    for packed in [&packed[..], start] {
        for len in 0..packed.len().min(300) {
            assert_eq!(awslc::gunzip(&gzip(&packed[..len], &plain)), None);
        }
        for _ in 0..2000 {
            let mut bad = packed.to_vec();
            for _ in 0..1 + random.below(3) {
                let at = random.below(bad.len().min(200));
                bad[at] ^= 1 << random.below(8);
            }
            awslc::gunzip(&gzip(&bad, &plain));
        }
    }
}
