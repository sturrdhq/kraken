//! `std/hash` and `std/encoding`: the right answers, and with the instructions that the processor has for SHA-256.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

/// Everything in the library that works out SHA-256, compared with known values and with `Plain`, which is a simple
/// version of it.
const PROGRAM: &str = r#"
import "std/crypto"
import "std/encoding"
import { Sha256, hmac_sha256, sha256, sha256_hex } from "std/hash"

fn hex(bytes: &[u8]) -> str { return encoding.encode_hex(bytes) }

fn known() fails str {
    print(sha256_hex(&[]))
    print(sha256_hex("abc".bytes()))
    print(sha256_hex("abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq".bytes()))
    let mut million: [u8] = []
    for _ in 0..1000000 { million.push(97) }
    print(sha256_hex(&million))

    let key = [0x0bu8; 20]
    let long = [0xaau8; 131]
    print(hex(&hmac_sha256(&key, "Hi There".bytes())))
    print(hex(&hmac_sha256("Jefe".bytes(), "what do ya want for nothing?".bytes())))
    print(hex(
        &crypto.hmac_sha256(
            &long,
            "Test Using Larger Than Block-Size Key - Hash Key First".bytes(),
        ),
    ))

    let salt = [0u8, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]
    let info = [0xf0u8, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8, 0xf9]
    let secret = [0x0bu8; 22]
    print(hex(&(try crypto.hkdf_sha256(&salt, &secret, &info, 42))))
    print(hex(&(try crypto.pbkdf2_hmac_sha256("password".bytes(), "salt".bytes(), 4096, 40))))
}

/// Compares the library with the plain version below.
fn compared() {
    let mut data: [u8] = []
    for i in 0..1000 { data.push((i * 7 % 251) as u8) }

    let mut hashes = 0
    for n in 0usize..201 {
        if sha256(data[..n]) != plain(data[..n]) { print("another hash for", n, "bytes") }
        hashes += 1
    }
    print("lengths:", hashes)

    let mut looks = 0
    for step in 1usize..200 {
        let mut hash = Sha256.new()
        let mut right = Plain.new()
        let mut at = 0usize
        while at < 1000 {
            let end = at + step < 1000 ? at + step : 1000
            hash.update(data[at..end])
            right.update(data[at..end])
            // More can follow after `finish`, and an empty part changes nothing.
            if hash.finish() != right.finish() {
                print("another hash after", end, "bytes in parts of", step)
            }
            hash.update(&[])
            at = end
            looks += 1
        }
    }
    print("parts:", looks)

    let mut signed = 0
    for size in [0usize, 1, 32, 63, 64, 65, 119, 120, 200] {
        for n in 0usize..201 {
            if hmac_sha256(data[..size], data[..n]) != plain_hmac(data[..size], data[..n]) {
                print("another signature for", size, "and", n, "bytes")
            }
            signed += 1
        }
    }
    print("signatures:", signed)
}

fn main() {
    known() else err {
        print("failed:", err)
        return
    }
    compared()
}

fn plain(data: &[u8]) -> [u8; 32] {
    let mut hash = Plain.new()
    hash.update(data)
    return hash.finish()
}

fn plain_hmac(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut block = [0u8; 64]
    if key.len() > 64 {
        let short = plain(key)
        for i in 0usize..32 { block[i] = short[i] }
    } else {
        for i in 0..key.len() { block[i] = key[i] }
    }

    let mut inner = Plain.new()
    for byte in block { inner.add_byte(byte ^ 0x36) }
    inner.update(data)
    let mut outer = Plain.new()
    for byte in block { outer.add_byte(byte ^ 0x5c) }
    for byte in inner.finish() { outer.add_byte(byte) }
    return outer.finish()
}

struct Plain {
    state: [u32; 8]
    block: [u8; 64]
    size: u64

    fn new() -> Plain {
        return Plain(
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
            block: [0; 64],
            size: 0,
        )
    }

    fn update(&mut self, data: &[u8]) {
        for byte in data { self.add_byte(byte) }
    }

    fn finish(&self) -> [u8; 32] {
        let mut last = self.copy()
        // After the bytes come a 1 bit, zeros up to the end of a block, and the number of bits.
        last.add_byte(0x80)
        while last.size % 64 != 56 { last.add_byte(0) }
        for i in 0u64..8 { last.add_byte((self.size * 8 >> (56 - i * 8)) as u8) }

        let mut out = [0u8; 32]
        for i in 0usize..32 { out[i] = (last.state[i / 4] >> (24 - i as u32 % 4 * 8)) as u8 }
        return out
    }

    fn add_byte(&mut self, byte: u8) {
        self.block[(self.size % 64) as usize] = byte
        self.size += 1
        if self.size % 64 == 0 { mix_block(&mut self.state, &self.block) }
    }
}

const ROUND_NUMBERS: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
]

fn mix_block(state: &mut [u32; 8], block: &[u8; 64]) {
    let mut w = [0u32; 64]
    for i in 0usize..64 {
        if i < 16 {
            let high = block[i * 4] as u32 << 24 | block[i * 4 + 1] as u32 << 16
            w[i] = high | block[i * 4 + 2] as u32 << 8 | block[i * 4 + 3] as u32
        } else {
            let x = w[i - 15]
            let y = w[i - 2]
            let s0 = rotated(x, 7) ^ rotated(x, 18) ^ x >> 3
            let s1 = rotated(y, 17) ^ rotated(y, 19) ^ y >> 10
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1)
        }
    }

    let mut a = state[0]
    let mut b = state[1]
    let mut c = state[2]
    let mut d = state[3]
    let mut e = state[4]
    let mut f = state[5]
    let mut g = state[6]
    let mut h = state[7]
    for i in 0usize..64 {
        let s1 = rotated(e, 6) ^ rotated(e, 11) ^ rotated(e, 25)
        let choice = e & f ^ ~e & g
        let t1 = h
            .wrapping_add(s1)
            .wrapping_add(choice)
            .wrapping_add(ROUND_NUMBERS[i])
            .wrapping_add(w[i])
        let s0 = rotated(a, 2) ^ rotated(a, 13) ^ rotated(a, 22)
        let majority = a & b ^ a & c ^ b & c
        h = g
        g = f
        f = e
        e = d.wrapping_add(t1)
        d = c
        c = b
        b = a
        a = t1.wrapping_add(s0).wrapping_add(majority)
    }
    state[0] = state[0].wrapping_add(a)
    state[1] = state[1].wrapping_add(b)
    state[2] = state[2].wrapping_add(c)
    state[3] = state[3].wrapping_add(d)
    state[4] = state[4].wrapping_add(e)
    state[5] = state[5].wrapping_add(f)
    state[6] = state[6].wrapping_add(g)
    state[7] = state[7].wrapping_add(h)
}

fn rotated(x: u32, by: u32) -> u32 { return x >> by | x << (32 - by) }
"#;

/// The first four are from FIPS 180-4, then three from RFC 4231, one from RFC 5869, and one from RFC 7914.
const EXPECTED: &str = "\
e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855
ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad
248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1
cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0
b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7
5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843
60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54
3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865
c5e478d59288c841aa530db6845c4c8d962893a001ce4e11a4963873aa98134af7ad98c1b458ce3f
lengths: 201
parts: 5968
signatures: 1809
";

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let dir = std::env::temp_dir().join(format!("kraken_hash_{name}_{}", std::process::id()));
        fs::create_dir_all(&dir).expect("creates the folder");
        Folder(dir)
    }

    fn kraken(&self, args: &[&str], src: &str) -> String {
        fs::write(self.0.join("main.kr"), src).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_kraken"));
        text(
            command
                .args(args)
                .current_dir(&self.0)
                .env("XDG_CACHE_HOME", &self.0)
                .output()
                .expect("runs kraken"),
        )
    }

    fn run(&self, program: &str) -> String {
        text(
            Command::new(self.0.join(program))
                .output()
                .expect("runs the program"),
        )
    }

    /// Compiles C code that the compiler has made, and runs it.
    fn run_c(&self, name: &str, source: &str, flags: &[&str]) -> Output {
        let (file, program) = (self.0.join(format!("{name}.c")), self.0.join(name));
        fs::write(&file, source).unwrap();
        let mut clang = Command::new("clang");
        clang
            .args(["-std=c11", "-fwrapv", "-w"])
            .args(flags)
            .arg("-o")
            .arg(&program)
            .arg(&file)
            .args(["-lm", "-lpthread"]);
        text(clang.output().expect("runs clang"));
        Command::new(program).output().expect("runs the program")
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
        "{:?}\n{}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

/// How often the machine code has the instruction for the main step of SHA-256. One block needs at least 16.
fn fast_steps(program: &[u8]) -> usize {
    if cfg!(target_arch = "aarch64") {
        // sha256h
        let words = program
            .chunks_exact(4)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap()));
        words
            .filter(|word| word & 0xffe0_fc00 == 0x5e00_4000)
            .count()
    } else {
        // sha256rnds2
        program
            .windows(3)
            .filter(|b| *b == [0x0f, 0x38, 0xcb])
            .count()
    }
}

#[cfg(target_arch = "aarch64")]
fn processor_has_them() -> bool {
    std::arch::is_aarch64_feature_detected!("sha2")
}

#[cfg(target_arch = "x86_64")]
fn processor_has_them() -> bool {
    std::arch::is_x86_feature_detected!("sha") && std::arch::is_x86_feature_detected!("sse4.1")
}

#[test]
fn hashes_and_signatures_are_right() {
    let folder = Folder::new("right");
    assert_eq!(folder.kraken(&["run", "main.kr"], PROGRAM), EXPECTED);
    let source = folder.kraken(&["emit-c", "main.kr"], PROGRAM);
    let flags = [
        "-O1",
        "-g",
        "-fsanitize=address,undefined",
        "-fno-sanitize-recover=undefined",
    ];
    assert_eq!(text(folder.run_c("checked", &source, &flags)), EXPECTED);
}

/// A program could have a slow SHA-256 of its own without anybody seeing it, because the hashes are right.
#[test]
fn programs_use_the_instructions_of_the_processor() {
    let folder = Folder::new("fast");
    let small = "import \"std/hash\"\n\nfn main() { print(hash.sha256_hex(\"abc\".bytes())) }\n";
    // So many functions that the compiler builds the program in several parts.
    let mut large = String::from("import \"std/hash\"\n\n");
    let mut sum = String::from("0");
    for i in 0..80 {
        large += &format!("fn f{i}(x: int) -> int {{ return x * {i} }}\n");
        sum += &format!(" + f{i}(0)");
    }
    large += &format!(
        "fn main() {{\n    print(hash.sha256_hex(\"abc\".bytes()))\n    assert({sum} == 0)\n}}\n"
    );

    for (name, source) in [("small", small), ("large", &large)] {
        for mode in ["--release", "--debug"] {
            folder.kraken(&["build", mode, "main.kr", "-o", "program"], source);
            let hash = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad\n";
            assert_eq!(folder.run("program"), hash, "{name} {mode}");
            let steps = fast_steps(&fs::read(folder.0.join("program")).unwrap());
            let least = if mode == "--release" { 16 } else { 1 };
            assert!(
                steps >= least,
                "{name} {mode}: the program has only {steps} of the instructions"
            );
        }
    }

    // It has them. Now the slow way ends the program, so it must not go there.
    let source = folder.kraken(&["emit-c", "main.kr"], PROGRAM);
    let slow = "    kr_sha256_blocks_plain(state, p, count);\n";
    assert_eq!(
        source.matches(slow).count(),
        1,
        "the place where the runtime goes the slow way"
    );
    if processor_has_them() {
        let out = folder.run_c(
            "never_slow",
            &source.replace(slow, "    abort();\n"),
            &["-O3"],
        );
        assert!(
            out.status.success(),
            "it does not use them: {:?}",
            out.status
        );
        assert_eq!(text(out), EXPECTED);
    } else {
        eprintln!("skipped one part, because this processor has no instructions for SHA-256");
    }
}

/// Each version has a list with 64 numbers that begins with this one.
#[test]
fn the_library_has_only_one_sha256() {
    let folder = Folder::new("one");
    let source = folder
        .kraken(&["emit-c", "main.kr"], PROGRAM)
        .to_lowercase();
    let lists = |c: &str| c.matches("0x428a2f98").count() + c.matches("1116352408").count();
    // The other one is `Plain`, in the program itself.
    assert_eq!(lists(&source), 2);
    let source = folder.kraken(
        &["emit-c", "main.kr"],
        "import \"std/crypto\"\nimport \"std/hash\"\n\nfn main() {\n    let salt = [1u8]\n    \
         print(hash.hmac_sha256(&salt, &[])[0], hash.sha256(&salt)[0], hash.Sha256.new().finish()[0])\n    \
         let a = crypto.pbkdf2_hmac_sha256(&salt, &salt, 2, 9) else _ { return }\n    \
         let b = crypto.hkdf_sha256(&salt, &salt, &salt, 9) else _ { return }\n    \
         print(a.len(), b.len(), crypto.hmac_sha256(&salt, &a)[0])\n}\n",
    );
    assert_eq!(lists(&source.to_lowercase()), 1);
}

#[test]
fn bytes_as_text_and_back() {
    let src = r#"
import { decode_base64, decode_base64_url, decode_hex, encode_base64, encode_base64_url, encode_hex } from "std/encoding"

fn show(bytes: [u8]?) -> str {
    let found = bytes else { return str("none") }
    return encode_hex(&found)
}

fn main() {
    for text in ["", "f", "fo", "foo", "foob"] { print(encode_hex(text.bytes()), encode_base64(text.bytes())) }
    print(encode_base64(&[0xfb, 0xff]), encode_base64_url(&[0xfb, 0xff]))
    print(show(decode_hex("00aBCdef")), show(decode_base64("+/8=")), show(decode_base64_url("-_8")))
    for text in ["0", "0g", " 00", "00 "] { print("hex", text, show(decode_hex(text))) }
    for text in ["Zg", "Zg=", "Zg===", "Zh==", "Zm 9", "-_8=", "====", "Z", "Zm8=\n"] { print("base64", show(decode_base64(text))) }
    for text in ["Zg==", "Zh", "+/8", "Z"] { print("url", show(decode_base64_url(text))) }

    let mut data: [u8] = []
    for i in 0..200 {
        let hex = decode_hex(&encode_hex(&data)) else { return }
        let normal = decode_base64(&encode_base64(&data)) else { return }
        let url = decode_base64_url(&encode_base64_url(&data)) else { return }
        if hex != data || normal != data || url != data { print("not the same bytes again:", i) }
        data.push((i * 7 % 256) as u8)
    }
    print("there and back:", data.len())
}
"#;
    let none = |name: &str, count: usize| format!("{name} none\n").repeat(count);
    let expected = format!(
        "\
\x20\n66 Zg==\n666f Zm8=\n666f6f Zm9v\n666f6f62 Zm9vYg==\n+/8= -_8\n00abcdef fbff fbff\n\
hex 0 none\nhex 0g none\nhex  00 none\nhex 00  none\n{}{}there and back: 200\n",
        none("base64", 9),
        none("url", 4)
    );
    let folder = Folder::new("text");
    assert_eq!(folder.kraken(&["run", "main.kr"], src), expected);
    let source = folder.kraken(&["emit-c", "main.kr"], src);
    let flags = [
        "-O1",
        "-g",
        "-fsanitize=address,undefined",
        "-fno-sanitize-recover=undefined",
    ];
    assert_eq!(text(folder.run_c("checked", &source, &flags)), expected);
}
