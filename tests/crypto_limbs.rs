//! `std/crypto` multiplies the limbs of a number by 19 and 38 in 64 bits. That has to fit for the largest limbs there can
//! be, and the results have to stay right. Only functions of `std/crypto` itself see limbs, so the test adds a file to a
//! copy.

mod common;

use std::fs;
use std::path::Path;

use common::{Source, text};

/// The largest limb after a multiplication, and the most of them that are added before the next one. See `fe_mul`.
const LIMBS: &str = r#"
const REDUCED: u64 = 0x8_0000_0000_0000 + 855
const MOST: u64 = 3 * REDUCED

/// `a * b` with only additions.
fn slow_mul(a: &[u64; 5], b: &[u64; 5]) -> [u64; 5] {
    let mut all = FE_ZERO
    for i in 0usize..5 {
        for _ in 0..51 { all = fe_reduce(fe_add(&all, &all)) }
        let mut part = FE_ZERO
        for bit in 0u64..64 {
            part = fe_reduce(fe_add(&part, &part))
            if b[4 - i] >> (63 - bit) & 1 == 1 { part = fe_reduce(fe_add(&part, a)) }
        }
        all = fe_reduce(fe_add(&all, &part))
    }
    return all
}

fn check(what: &str, got: &[u64; 5], want: &[u64; 5]) -> int {
    for limb in got { if limb > REDUCED { print(what, "gives a limb of", limb); return 1 } }
    if fe_to_bytes(got) != fe_to_bytes(want) { print(what, "is wrong:", *got); return 1 }
    return 0
}

/// Every limb is the largest or 0, and then any up to the largest.
pub fn wrong_ones() -> int {
    let mut numbers: [[u64; 5]] = []
    for which in 0u64..32 {
        let mut number = FE_ZERO
        for i in 0usize..5 { if which >> i as u64 & 1 == 1 { number[i] = MOST } }
        numbers.push(number)
    }
    let mut next = 1u64
    for _ in 0..32 {
        let mut number = FE_ZERO
        for i in 0usize..5 {
            next = next.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407)
            number[i] = (next >> 11) % (MOST + 1)
        }
        numbers.push(number)
    }
    let mut wrong = 0
    for a in &numbers {
        wrong += check("a square", &fe_sq(&a), &slow_mul(&a, &a))
        wrong += check("121665 times", &fe_mul_a24(&a), &slow_mul(&a, &[121665, 0, 0, 0, 0]))
        for b in &numbers {
            wrong += check("a product", &fe_mul(&a, &b), &slow_mul(&a, &b))
            wrong += check("a difference", &fe_sub(&a, &b), &fe_reduce(fe_add(&a, &slow_mul(&b, &fe_neg(&FE_ONE)))))
        }
    }
    return wrong
}

/// The square of the largest number.
pub fn largest() -> [u8; 32] { return fe_to_bytes(&fe_mul(&[MOST; 5], &[MOST; 5])) }
"#;

const MAIN: &str = r#"
import "limbs"
import "std/encoding"

fn main() {
    print("wrong:", limbs.wrong_ones())
    print(encoding.encode_hex(limbs.largest()[..]))
}
"#;

#[test]
fn the_largest_limbs_fit_and_give_the_right_numbers() {
    let source = Source::new("crypto_limbs", MAIN);
    let folder = source.0.join("limbs");
    fs::create_dir_all(&folder).unwrap();
    for file in fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("stdlib/crypto")).unwrap() {
        let file = file.unwrap();
        fs::copy(file.path(), folder.join(file.file_name())).unwrap();
    }
    fs::write(folder.join("largest_limbs.kr"), LIMBS).unwrap();
    // A debug build stops if a multiplication doesn't fit.
    for mode in [&["run"][..], &["run", "--release"]] {
        let out = source.kraken(mode);
        // The second line is from Python.
        assert_eq!(text(&out.stdout), "wrong: 0\n047a481e00000051a9b900000068790804000040421d12000000cab51f000000\n", "{mode:?}: {}", text(&out.stderr));
    }
}
