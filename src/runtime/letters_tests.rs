//! Makes the table of all letters, and checks it.

use super::tests::TempDir;
use std::fmt::Write;

/// The number of each row among the different ones, and these in the order in which they first come.
fn unique<T: PartialEq + Clone>(rows: &[T]) -> (Vec<usize>, Vec<T>) {
    let mut all: Vec<T> = Vec::new();
    let numbers = rows.iter().map(|row| {
        all.iter().position(|other| other == row).unwrap_or_else(|| {
            all.push(row.clone());
            all.len() - 1
        })
    });
    (numbers.collect(), all)
}

/// `letters_table.h` for the version of Unicode that this Rust has.
///
/// 128 characters have 128 bits, 8 of these make a block, and `groups` says which block 1024 characters have. The same
/// ones are only there once: many have no letter at all, or nothing else.
fn table() -> String {
    let word = |i: u32| (0..64).filter(|k| char::from_u32(i * 64 + k).is_some_and(char::is_alphabetic)).fold(0u64, |bits, k| bits | 1 << k);
    let last = (0..=0x10ffff).rev().filter_map(char::from_u32).find(|c| c.is_alphabetic()).expect("a letter") as u32;
    let bits: Vec<[u64; 2]> = (0..(last / 1024 + 1) * 8).map(|i| [word(i * 2), word(i * 2 + 1)]).collect();
    let (numbers, bits) = unique(&bits);
    let (groups, blocks) = unique(&numbers.chunks(8).map(<[usize]>::to_vec).collect::<Vec<_>>());
    assert!(bits.len() <= 256 && blocks.len() <= 256, "a `uint8_t` is too small for the numbers");
    let bytes = groups.len() + blocks.len() * 8 + bits.len() * 16;
    let (major, minor, patch) = char::UNICODE_VERSION;

    let mut out = format!("/* Made by `the_table_of_all_letters` from Unicode {major}.{minor}.{patch}. Don't change it by hand. {bytes} bytes. */\n\n");
    let mut array = |start: &str, items: Vec<String>, in_line: usize| {
        writeln!(out, "KR_LETTERS {start} = {{").unwrap();
        for line in items.chunks(in_line) {
            writeln!(out, "    {},", line.join(", ")).unwrap();
        }
        out.push_str("};\n");
    };
    array(&format!("uint8_t kr_letter_groups[{}]", groups.len()), groups.iter().map(usize::to_string).collect(), 24);
    let blocks: Vec<_> = blocks.iter().map(|b| format!("{{{}}}", b.iter().map(usize::to_string).collect::<Vec<_>>().join(", "))).collect();
    array(&format!("uint8_t kr_letter_blocks[{}][8]", blocks.len()), blocks, 3);
    let bits: Vec<_> = bits.iter().map(|[a, b]| format!("{{0x{a:x}u, 0x{b:x}u}}")).collect();
    array(&format!("uint64_t kr_letter_bits[{}][2]", bits.len()), bits, 2);
    out
}

/// To make it again with a newer Unicode: `KR_WRITE_LETTERS=1 cargo test the_table_of_all_letters`.
#[test]
fn the_table_of_all_letters() {
    let table = table();
    if std::env::var_os("KR_WRITE_LETTERS").is_some() {
        let place = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/runtime/letters_table.h");
        std::fs::write(place, &table).expect("the table can be written");
        return;
    }
    let (major, minor, patch) = char::UNICODE_VERSION;
    if super::KRAKEN_LETTERS_TABLE_H.contains(&format!("Unicode {major}.{minor}.{patch}.")) {
        assert_eq!(super::KRAKEN_LETTERS_TABLE_H, table);
    }
}

/// Every `char` gets the answer that Rust has, in a program of one file and in one of several parts.
#[test]
fn all_chars_have_the_answers_of_rust() {
    let dir = TempDir::new("letters");
    let main = r#"
int main(void) {
    int last = -1;
    for (uint32_t c = 0; c <= 0x10FFFFu; c++) {
        int now = kr_is_letter(c) + 2 * kr_is_space(c);
        if (now != last) printf("%u %d\n", c, now);
        last = now;
    }
    return kr_is_letter(UINT32_MAX) || kr_is_space(UINT32_MAX);
}
"#;
    let (mut wanted, mut last) = (String::new(), None);
    for c in 0..=0x10ffffu32 {
        // A `char` is never one of the numbers that Unicode leaves out.
        let now = char::from_u32(c).map_or(0, |c| i32::from(c.is_alphabetic()) + 2 * i32::from(c.is_whitespace()));
        if last != Some(now) {
            writeln!(wanted, "{c} {now}").unwrap();
        }
        last = Some(now);
    }
    let head = "#include \"kraken_rt.h\"\n";
    let (table, code) = (super::KRAKEN_LETTERS_TABLE_H, super::KRAKEN_LETTERS_H);
    let part = dir.0.join("part.c");
    std::fs::write(&part, format!("{head}#define KR_LETTERS const\n{table}")).unwrap();
    let one = format!("{head}#define KR_LETTERS static const\n{table}{code}{main}");
    let parts = format!("{head}#define KR_LETTERS_PARTS 1\n{code}{main}");
    let part = part.to_str().unwrap();
    for (name, source, flags) in [("one", &one, &["-O1", "-fsanitize=address,undefined"][..]), ("parts", &parts, &["-O2", part][..])] {
        let given = super::tests::run(&dir.build(name, source, flags), &[]);
        // Another version of Unicode has other letters.
        if table.contains(&format!("Unicode {}.{}.", char::UNICODE_VERSION.0, char::UNICODE_VERSION.1)) {
            assert_eq!(given, wanted, "{name}");
        }
    }
}
