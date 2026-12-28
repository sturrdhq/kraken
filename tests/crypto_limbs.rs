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

/// All of this only starts with the bytes of the base point in RFC 8032, and never uses the table to check the table.
const TABLE: &str = r#"
/// `p + q`.
fn sum(p: &GeP3, q: &GeP3) -> GeP3 { return ge_p1p1_to_p3(&ge_add(p, &ge_p3_to_cached(q))) }

/// `n * p`, one bit after the other.
fn slow_times(n: &[u8; 32], p: &GeP3) -> GeP3 {
    let mut all = ge_p3_zero()
    for i in 0usize..256 {
        all = sum(&all, &all)
        if n[31 - i / 8] >> (7 - i % 8) as u8 & 1 == 1 { all = sum(&all, p) }
    }
    return all
}

fn is_same(what: &str, got: &[u64; 5], want: &[u64; 5]) -> bool {
    for limb in got { if limb > FE_MASK51 { print(what, "has a limb of", limb); return false } }
    if fe_to_bytes(got) != fe_to_bytes(want) { print(what, "is wrong"); return false }
    return true
}

pub fn wrong_points() -> int {
    let mut bytes = [0x66u8; 32]
    bytes[0] = 0x58
    let base = ge_frombytes_vartime(&bytes) else { return -1 }
    let mut wrong = 0
    let mut first = base.copy()
    for i in 0usize..32 {
        let zero = ge_madd(&first, &select_base(&BASE[i], 0))
        if ge_p3_to_bytes(&ge_p1p1_to_p3(&zero)) != ge_p3_to_bytes(&first) { print("0 times row", i); wrong += 1 }
        let mut point = first.copy()
        for j in 0usize..8 {
            let recip = fe_invert(&point.z)
            let x = fe_mul(&point.x, &recip)
            let y = fe_mul(&point.y, &recip)
            let both = fe_mul(&fe_mul(&x, &y), &FE_D)
            if !is_same("y + x", &BASE[i][j][0], &fe_add(&y, &x)) { wrong += 1 }
            if !is_same("y - x", &BASE[i][j][1], &fe_sub(&y, &x)) { wrong += 1 }
            if !is_same("2dxy", &BASE[i][j][2], &fe_add(&both, &both)) { wrong += 1 }
            let digit = j as i8 + 1
            let plus = ge_p1p1_to_p3(&ge_madd(&first, &select_base(&BASE[i], digit)))
            if ge_p3_to_bytes(&plus) != ge_p3_to_bytes(&sum(&first, &point)) { print(digit, "times row", i); wrong += 1 }
            let minus = ge_p1p1_to_p3(&ge_madd(&first, &select_base(&BASE[i], -digit)))
            if ge_p3_to_bytes(&minus) != ge_p3_to_bytes(&sum(&first, &ge_p3_neg(&point))) { print(-digit, "times row", i); wrong += 1 }
            point = sum(&point, &first)
        }
        for _ in 0..8 { first = sum(&first, &first) }
    }
    // Digits at their limits, with a carry through all of them and with none, and then any number below 2^255.
    let mut numbers: [[u8; 32]] = []
    for byte in [0x00u8, 0x01, 0x07, 0x08, 0x70, 0x77, 0x78, 0x7f, 0x80, 0x87, 0x88, 0x8f, 0xf0, 0xf7, 0xf8, 0xff] {
        let mut number = [byte; 32]
        number[31] &= 0x7f
        numbers.push(number)
        number[0] = 0x08
        numbers.push(number)
    }
    let mut next = 1u64
    for _ in 0..32 {
        let mut number = [0u8; 32]
        for i in 0usize..32 {
            next = next.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407)
            number[i] = (next >> 56) as u8
        }
        number[31] &= 0x7f
        numbers.push(number)
    }
    for number in &numbers {
        if ge_p3_to_bytes(&ge_scalarmult_base(&number)) != ge_p3_to_bytes(&slow_times(&number, &base)) {
            print("wrong for", number)
            wrong += 1
        }
    }
    return wrong
}
"#;

/// For `ed25519_verify`: its two tables, and that `sc_half` gives an odd `c` and `d = c * k` modulo 8 * L. That is checked with a
/// point that has a part of order 8, so it would be wrong if `d` were only right modulo L.
const VERIFY: &str = r#"
fn bytes_of(limbs: &[u64; 4]) -> [u8; 32] {
    let mut out = [0u8; 32]
    for i in 0usize..4 { out.write_u64_le(i * 8, limbs[i]) }
    return out
}

fn is_row(what: &str, row: &[[u64; 5]; 3], point: &GeP3) -> bool {
    let recip = fe_invert(&point.z)
    let x = fe_mul(&point.x, &recip)
    let y = fe_mul(&point.y, &recip)
    let both = fe_mul(&fe_mul(&x, &y), &FE_D)
    let sums = is_same(what, &row[0], &fe_add(&y, &x)) && is_same(what, &row[1], &fe_sub(&y, &x))
    return sums && is_same(what, &row[2], &fe_add(&both, &both))
}

/// Whether the digits are zero or odd, small enough, and give `n` again.
fn is_naf_of(n: &[u64; 4], width: u64) -> bool {
    let digits = wnaf_digits(n, width)
    let mut all = [0u64; 4]
    for j in 0usize..256 {
        let digit = digits[255 - j] as i64
        u256_double(&mut all)
        if digit > 0 { u256_add(&mut all, &[digit as u64, 0u64, 0u64, 0u64]) }
        if digit < 0 { u256_sub(&mut all, &[-digit as u64, 0u64, 0u64, 0u64]) }
        if digit != 0 && (digit % 2 == 0 || digit.abs() >= 1 << (width - 1) as i64) { return false }
    }
    return all == *n
}

pub fn wrong_in_verify() -> int {
    let mut bytes = [0x66u8; 32]
    bytes[0] = 0x58
    let base = ge_frombytes_vartime(&bytes) else { return -1 }
    let mut wrong = 0
    let mut high = base.copy()
    for _ in 0..128 { high = sum(&high, &high) }
    for table in 0..2 {
        let first = table == 0 ? base.copy() : high.copy()
        let twice = sum(&first, &first)
        let mut point = first.copy()
        for j in 0usize..64 {
            let row = table == 0 ? &VERIFY_B[j] : &VERIFY_B128[j]
            if !is_row(f"{table} {j}", row, &point) { wrong += 1 }
            point = sum(&point, &twice)
        }
    }
    // B and a point of order 8.
    let order_8 = decode_hex("26e8958fc2b227b045c3f489f2ef98f0d5dfac05d3c63339b13802886d53fc05") else { return -1 }
    let mut eight = [0u8; 32]
    for i in 0usize..32 { eight[i] = order_8[i] }
    let small = ge_frombytes_vartime(&eight) else { return -1 }
    let point = sum(&base, &small)
    let mut numbers: [[u64; 4]] = [
        [0u64, 0u64, 0u64, 0u64],
        [1u64, 0u64, 0u64, 0u64],
        [2u64, 0u64, 0u64, 0u64],
        [0u64, 0u64, 1u64, 0u64],
        [0xffff_ffff_ffff_ffffu64, 0x7fff_ffff_ffff_ffffu64, 0u64, 0u64],
        [SC_L0 - 1, SC_L1, SC_L2, SC_L3],
        [SC_L0 - 2, SC_L1, SC_L2, SC_L3],
        [0u64, 0u64, 0u64, 0x0800_0000_0000_0000u64],
    ]
    let mut next = 7u64
    for _ in 0..40 {
        let mut wide = [0u8; 64]
        for i in 0usize..64 {
            next = next.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407)
            wide[i] = (next >> 56) as u8
        }
        let k = sc_reduce(&wide)
        numbers.push([k.read_u64_le(0), k.read_u64_le(8), k.read_u64_le(16), k.read_u64_le(24)])
    }
    // Carries that go through a whole limb. No signature of a test gets there by chance.
    let full = 0xffff_ffff_ffff_ffffu64
    let carries: [[u64; 4]; 4] = [[full, 0u64, 0u64, 0u64], [full, full, 0u64, 0u64], [full - 14, full, full, 0u64], [full - 100, full, 0u64, 0u64]]
    for n in carries {
        if !is_naf_of(&n, 5u64) || !is_naf_of(&n, 8u64) { print("digits of", n); wrong += 1 }
    }
    let mut long = 0
    for at, k in numbers {
        let half = sc_half(&k)
        // [k]B - [k]B is zero, and [k]B - [k + 1]B isn't. For L - 1 and L - 2, d has 252 bits.
        let mut more = k
        u256_add(&mut more, &[1u64, 0u64, 0u64, 0u64])
        if !ge_verify_vartime(&bytes_of(&k), &base, &ge_p3_zero(), &bytes_of(&k)) { print("refused", at); wrong += 1 }
        if ge_verify_vartime(&bytes_of(&more), &base, &ge_p3_zero(), &bytes_of(&k)) { print("accepted", at); wrong += 1 }
        if (half.c[0] & 1u64) == 0u64 { print("even", at); wrong += 1 }
        let times_c = slow_times(&bytes_of(&half.c), &point)
        let times_d = slow_times(&bytes_of(&half.d), &point)
        let want = half.d_is_negative ? ge_p3_neg(&times_d) : times_d
        if ge_p3_to_bytes(&slow_times(&bytes_of(&k), &times_c)) != ge_p3_to_bytes(&want) { print("not c * k", at); wrong += 1 }
        // Random ones are all about 128 bits long.
        if at >= 8 && (half.c[2] | half.c[3] | half.d[2] | half.d[3]) >> 8 != 0u64 { long += 1 }
    }
    if long > 0 { print(long, "longer than 136 bits") }
    return wrong
}
"#;

const VERIFY_MAIN: &str = r#"
import "limbs"

fn main() { print("wrong:", limbs.wrong_in_verify()) }
"#;

const TABLE_MAIN: &str = r#"
import "limbs"

fn main() { print("wrong:", limbs.wrong_points()) }
"#;

/// A program with a copy of `std/crypto` as `limbs`, and one file more in it.
fn with_a_file_in_crypto(name: &str, main: &str, file: &str) -> Source {
    let source = Source::new(name, main);
    let folder = source.0.join("limbs");
    fs::create_dir_all(&folder).unwrap();
    for file in fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("stdlib/crypto")).unwrap() {
        let file = file.unwrap();
        fs::copy(file.path(), folder.join(file.file_name())).unwrap();
    }
    fs::write(folder.join("added.kr"), file).unwrap();
    source
}

#[test]
fn the_largest_limbs_fit_and_give_the_right_numbers() {
    let source = with_a_file_in_crypto("crypto_limbs", MAIN, LIMBS);
    // A debug build stops if a multiplication doesn't fit.
    for mode in [&["run"][..], &["run", "--release"]] {
        let out = source.kraken(mode);
        // The second line is from Python.
        assert_eq!(text(&out.stdout), "wrong: 0\n047a481e00000051a9b900000068790804000040421d12000000cab51f000000\n", "{mode:?}: {}", text(&out.stderr));
    }
}

#[test]
fn the_tables_and_the_short_scalars_for_verify_are_right() {
    let source = with_a_file_in_crypto("crypto_verify", VERIFY_MAIN, &format!("import {{ decode_hex }} from \"std/encoding\"\n{TABLE}{VERIFY}"));
    for mode in [&["run"][..], &["run", "--release"]] {
        let out = source.kraken(mode);
        assert_eq!(text(&out.stdout), "wrong: 0\n", "{mode:?}: {}", text(&out.stderr));
    }
}

#[test]
fn the_table_is_right() {
    let source = with_a_file_in_crypto("crypto_table", TABLE_MAIN, TABLE);
    for mode in [&["run"][..], &["run", "--release"]] {
        let out = source.kraken(mode);
        assert_eq!(text(&out.stdout), "wrong: 0\n", "{mode:?}: {}", text(&out.stderr));
    }
}
