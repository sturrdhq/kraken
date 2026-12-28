//! A place in a list, an array or a text can be a `u128` or an `i128`. A number that doesn't fit into 64 bits is no place in
//! there, also if its lower 64 bits are one: 2^64 must not be the first item.

mod common;

use common::{Source, text};

const PROGRAM: &str = r#"import "std/sync"

struct Both { items: [int], fixed: [int; 3] }

fn three() -> [int; 3] { return [1, 2, 3] }

fn a_both() -> Both { return Both(items: [1, 2, 3], fixed: [1, 2, 3]) }

fn put(item: &mut int) { *item = 9 }

fn stops(what: &str, n: WIDE, got: bool) {
    if got { print("doesn't stop:", what, n) }
}

fn none_there(what: &str, n: WIDE, got: bool) {
    if got { print("has an item:", what, n) }
}

fn outside(n: WIDE, zero: WIDE) {
    let list = [1, 2, 3]
    let array = three()
    let both = a_both()
    let lists: [[int]] = [[1, 2, 3], [4], [5]]
    let abc = str("abc")
    let lines = str("a\nb\nc")
    let view = list[..]
    let bytes: [u8] = [1, 2, 3, 4]
    let head: [u8; 4] = [1, 2, 3, 4]

    // Reading.
    stops("list[n]", n, sync.catch_panic(|| list[n]) != none)
    stops("list[n + zero]", n, sync.catch_panic(|| list[n + zero]) != none)
    stops("array[n]", n, sync.catch_panic(|| array[n]) != none)
    stops("array[n + zero]", n, sync.catch_panic(|| array[n + zero]) != none)
    stops("view[n]", n, sync.catch_panic(|| view[n]) != none)
    stops("both.items[n]", n, sync.catch_panic(|| both.items[n]) != none)
    stops("both.fixed[n]", n, sync.catch_panic(|| both.fixed[n]) != none)
    stops("lists[n][0]", n, sync.catch_panic(|| lists[n][0]) != none)
    stops("lists[0][n]", n, sync.catch_panic(|| lists[0][n]) != none)
    stops("abc.bytes()[n]", n, sync.catch_panic(|| abc.bytes()[n]) != none)
    stops("bytes.read_u16_le(n)", n, sync.catch_panic(|| bytes.read_u16_le(n)) != none)
    stops("bytes.read_u16_le(n + zero)", n, sync.catch_panic(|| bytes.read_u16_le(n + zero)) != none)
    stops("head.read_u16_be(n)", n, sync.catch_panic(|| head.read_u16_be(n)) != none)
    stops("lines.lines()[n]", n, sync.catch_panic(|| lines.lines()[n].len()) != none)
    stops("lines.split(..)[n]", n, sync.catch_panic(|| lines.split("\n")[n].len()) != none)
    none_there("list.get(n)", n, list.get(n) != none)
    none_there("list.get(n + zero)", n, list.get(n + zero) != none)
    none_there("array.get(n)", n, array.get(n) != none)
    none_there("array.get(n + zero)", n, array.get(n + zero) != none)
    none_there("view.get(n)", n, view.get(n) != none)
    none_there("abc.byte(n)", n, abc.byte(n) != none)
    none_there("abc.byte(n + zero)", n, abc.byte(n + zero) != none)

    // Parts.
    stops("list[n..]", n, sync.catch_panic(|| list[n..].len()) != none)
    stops("list[..n]", n, sync.catch_panic(|| list[..n].len()) != none)
    stops("array[n..]", n, sync.catch_panic(|| array[n..].len()) != none)
    stops("abc[n..]", n, sync.catch_panic(|| abc[n..].len()) != none)
    stops("abc[..n]", n, sync.catch_panic(|| abc[..n].len()) != none)
    none_there("list.slice(n, 3)", n, list.slice(n, 3) != none)
    none_there("list.slice(0, n)", n, list.slice(0, n) != none)

    // Writing.
    stops("list[n] = 9", n, sync.catch_panic(|| { let mut list = [1, 2, 3]; list[n] = 9; return list }) != none)
    stops("list[n] += 1", n, sync.catch_panic(|| { let mut list = [1, 2, 3]; list[n] += 1; return list }) != none)
    stops("array[n] = 9", n, sync.catch_panic(|| { let mut array = three(); array[n] = 9; return array }) != none)
    stops("array[n] += 1", n, sync.catch_panic(|| { let mut array = three(); array[n] += 1; return array }) != none)
    stops("both.items[n] = 9", n, sync.catch_panic(|| { let mut both = a_both(); both.items[n] = 9; return both.items[0] }) != none)
    stops("both.fixed[n] = 9", n, sync.catch_panic(|| { let mut both = a_both(); both.fixed[n] = 9; return both.items[0] }) != none)
    stops("lists[0][n] = 9", n, sync.catch_panic(|| { let mut lists = [[1, 2, 3]]; lists[0][n] = 9; return lists }) != none)
    stops("put(&mut list[n])", n, sync.catch_panic(|| { let mut list = [1, 2, 3]; put(&mut list[n]); return list }) != none)
    stops("put(&mut array[n])", n, sync.catch_panic(|| { let mut array = three(); put(&mut array[n]); return array }) != none)
    stops("list.swap(n, 0)", n, sync.catch_panic(|| { let mut list = [1, 2, 3]; list.swap(n, 0); return list }) != none)
    stops("list.swap(0, n)", n, sync.catch_panic(|| { let mut list = [1, 2, 3]; list.swap(0, n); return list }) != none)
    stops("array.swap(n, 0)", n, sync.catch_panic(|| { let mut array = three(); array.swap(n, 0); return array }) != none)
    stops("list.insert(n, 9)", n, sync.catch_panic(|| { let mut list = [1, 2, 3]; list.insert(n, 9); return list }) != none)

    stops("bytes.write_u16_le(n, 1)", n, sync.catch_panic(|| { let mut bytes: [u8] = [1, 2, 3, 4]; bytes.write_u16_le(n, 1); return bytes }) != none)
    stops("head.write_u16_be(n, 1)", n, sync.catch_panic(|| { let mut head: [u8; 4] = [1, 2, 3, 4]; head.write_u16_be(n, 1); return head }) != none)

    // Changing without a stop.
    let mut list = [1, 2, 3]
    none_there("list.remove(n)", n, list.remove(n) != none)
    if n > 0 {
        list.truncate(n)
        stops("list.reserve(n)", n, sync.catch_panic(|| { let mut list = [1, 2, 3]; list.reserve(n); return list }) != none)
    }
    if list != [1, 2, 3] { print("changed by", n, list) }

    // In loops, where one check before the loop can be enough.
    stops("for i in n..n + 1", n, sync.catch_panic(|| {
        let mut sum = 0
        for i in n..n + 1 { sum += list[i] + array[i] }
        return sum
    }) != none)
    stops("list[n + i]", n, sync.catch_panic(|| {
        let mut sum = 0
        for i in zero..zero + 1 { sum += list[n + i] }
        return sum
    }) != none)
    stops("bytes.read_u16_le(n + 2 * i)", n, sync.catch_panic(|| {
        let mut sum = 0u64
        for i in zero..zero + 1 { sum += bytes.read_u16_le(n + 2 * i) as u64 }
        return sum
    }) != none)
    stops("bytes.read_u16_le(at) in a while", n, sync.catch_panic(|| {
        let mut at = n
        while n + 1 - at >= 1 { at += 1; return bytes.read_u16_le(at - 1) }
        return 0
    }) != none)
    stops("list[i] = 9 in a loop", n, sync.catch_panic(|| {
        let mut list = [1, 2, 3]
        for i in n..n + 1 { list[i] = 9 }
        return list
    }) != none)
}

fn inside(n: WIDE, zero: WIDE) {
    let mut list = [1, 2, 3]
    let mut array: [int; 3] = [1, 2, 3]
    let abc = str("abc")
    let mut bytes: [u8] = [1, 2, 3, 4]
    bytes.write_u16_be(n, bytes.read_u16_le(n))
    print(bytes)
    print(list[n], list[n + zero], array[n], list.get(n) else &-1, array.get(n) else &-1, abc.byte(n) else 0, abc.lines()[zero])
    list[n] += 10
    array[n] = 9
    list.swap(n, zero)
    print(list, array, list[n..], list[..n])
    let mut sum = 0
    for i in n..3 { sum += list[i] * array[i] }
    for i in zero..list.len() as WIDE { sum += list[i] }
    print(sum)
}

fn main() {
    let numbers: [WIDE] = [NUMBERS]
    let zero = numbers.len() as WIDE - numbers.len() as WIDE
    for n in &numbers { outside(n, zero) }
    inside(zero, zero)
    inside(zero + 2, zero)
    print("end")
}
"#;

fn only_items_that_are_there(wide: &str, numbers: &str) {
    let code = PROGRAM.replace("WIDE", wide).replace("NUMBERS", numbers);
    let source = Source::new(wide, &code);
    for mode in [&["run"][..], &["run", "--release"]] {
        let out = source.kraken(mode);
        let wanted = "[2, 1, 3, 4]\n1 1 1 1 1 97 abc\n[11, 2, 3] [9, 2, 3] [11, 2, 3] []\n128\n\
                      [1, 2, 4, 3]\n3 3 3 3 3 99 abc\n[13, 2, 1] [1, 2, 9] [1] [13, 2]\n25\nend\n";
        assert_eq!(text(&out.stdout), wanted, "{wide} {mode:?}\n{}", text(&out.stderr));
    }
}

#[test]
fn a_u128_beyond_64_bits_is_no_place() {
    // 2^64, one more, two more, 2^127, and the largest but one, because the loops go up to `n + 1`.
    let numbers = "18446744073709551616, 18446744073709551617, 18446744073709551618, \
                   170141183460469231731687303715884105728, 340282366920938463463374607431768211454";
    only_items_that_are_there("u128", numbers);
}

#[test]
fn an_i128_beyond_64_bits_or_below_0_is_no_place() {
    let numbers = "18446744073709551616, 18446744073709551617, -1, -18446744073709551616, -18446744073709551615, \
                   170141183460469231731687303715884105726, -170141183460469231731687303715884105728";
    only_items_that_are_there("i128", numbers);
}
