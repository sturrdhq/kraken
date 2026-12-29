//! Maps: what they do, how much memory they take, and that no loop over them gets slow.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("kraken_maps_{name}_{}", std::process::id()));
        fs::create_dir_all(&dir).expect("create the folder");
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The C code of a program.
fn c_code(dir: &Path, program: &str) -> String {
    let file = dir.join("maps.kr");
    fs::write(&file, program).expect("write the program");
    let out = Command::new(env!("CARGO_BIN_EXE_kraken")).arg("emit-c").arg(&file).output().expect("run kraken");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).expect("C code")
}

fn build(dir: &Path, name: &str, code: &str, flags: &[&str]) -> PathBuf {
    let (file, program) = (dir.join(format!("{name}.c")), dir.join(name));
    fs::write(&file, code).expect("write the C code");
    let out = Command::new("clang")
        .args(["-std=gnu11", "-fwrapv", "-fexceptions", "-w"])
        .args(flags)
        .arg(&file)
        .arg("-o")
        .arg(&program)
        .arg("-lm")
        .output()
        .expect("run clang");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    program
}

fn run(program: &Path, args: &[&str]) -> String {
    run_with(program, args, "")
}

/// Runs a program that has the address sanitizer. New memory is first full of 0, and then of 255. For a mark of a map,
/// these mean "full" and "empty", so a mark that nobody wrote is noticed.
fn run_checked(program: &Path) -> String {
    let [zeros, ones] = ["0", "255"].map(|byte| {
        run_with(program, &[], &format!("max_malloc_fill_size=1000000000:malloc_fill_byte={byte}"))
    });
    assert_eq!(zeros, ones);
    zeros
}

fn run_with(program: &Path, args: &[&str], sanitizer: &str) -> String {
    let out = Command::new(program).args(args).env("ASAN_OPTIONS", sanitizer).output().expect("run the program");
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(out.status.success(), "{text}\n{}", String::from_utf8_lossy(&out.stderr));
    text
}

const START: &str = r#"import "std/os"

struct Tree {
    n: int
    sub: [str: Tree]
}

struct Empty {}

fn next(x: u64) -> u64 {
    let mut x = x ^ (x << 13)
    x = x ^ (x >> 7)
    return x ^ (x << 17)
}
"#;

/// Thousands of random steps with one kind of map. A plain list does the same, and both must agree.
const KIND: &str = r#"
struct Pair_NAME {
    k: KEY
    v: VAL
}

fn key_NAME(n: int) -> KEY { return MAKE_KEY }
fn val_NAME(n: int) -> VAL { return MAKE_VAL }

fn find_NAME(pairs: &[Pair_NAME], k: &KEY) -> usize? {
    for i in 0..pairs.len() {
        if pairs[i].k == *k { return i }
    }
    return none
}

fn check_NAME(m: &[KEY: VAL], pairs: &[Pair_NAME]) {
    assert(m.len() == pairs.len())
    let mut seen = 0usize
    for k, v in m {
        seen += 1
        let i = find_NAME(pairs, KREF) else { os.exit(3) }
        assert(VSTARv == pairs[i].v)
    }
    assert(seen == pairs.len())
    for p in pairs {
        let got = m.get(AMPp.k) else { os.exit(4) }
        assert(*got == p.v)
    }
}

fn test_NAME(keys: u64) {
    let mut m: [KEY: VAL] = [:]
    let mut pairs: [Pair_NAME] = []
    let mut x = 88172645463325252u64
    for step in 0..6000 {
        x = next(x)
        let n = ((x >> 20) % keys) as int
        let k = key_NAME(n)
        let at = find_NAME(&pairs, &k)
        if (x >> 8) % 4 == 0 {
            // A new key gets the value. One that is there keeps its own, and what comes back can change it.
            let made = val_NAME(n + step)
            if (x >> 12) % 2 == 0 { m.get_or_insert(KCOPY, made) } else { m.get_or_insert(key_NAME(n), made) }
            let i = at else pairs.len()
            if at.is_none() { pairs.push(Pair_NAME(k: key_NAME(n), v: val_NAME(n + step))) }
            if (x >> 13) % 2 == 0 {
                *m.get_or_insert(KCOPY, val_NAME(0)) = val_NAME(step)
                pairs[i].v = val_NAME(step)
            }
            // First it mostly fills, then it mostly empties, and so on.
        } else if (x % 10) as int < ((step / 700) % 2 == 0 ? 7 : 3) {
            m[key_NAME(n)] = val_NAME(n + step)
            let new = Pair_NAME(k: key_NAME(n), v: val_NAME(n + step))
            if at.is_some() { pairs[at else 0] = new } else { pairs.push(new) }
        } else {
            let gone = m.remove(AMPk)
            assert(gone.is_some() == at.is_some())
            if at.is_some() {
                let old = pairs.remove(at else 0) else { os.exit(5) }
                assert((gone else { os.exit(6) }) == old.v)
            }
        }
        if step > 3000 && x % 61 == 0 {
            m.reserve(((x >> 40) % 200) as int - 20)
            check_NAME(&m, &pairs)
        }
        assert(m.contains(AMPk) == find_NAME(&pairs, &k).is_some())
        if step % 101 == 0 {
            check_NAME(&m, &pairs)
            let c = m.copy()
            check_NAME(&c, &pairs)
            assert(c == m)
            let mut other: [KEY: VAL] = [:]
            for k, v in &c { other[KCOPY] = VCOPY }
            check_NAME(&other, &pairs)
            assert(other == m)
            if m.len() > 0 {
                let first = pairs[0].KCOPY
                let _ = other.remove(AMPfirst)
                assert(other != m)
            }
        }
    }
    print("NAME", m.len())
}

/// Many maps that never get large. A table with fewer than 8 slots can be full, and grows in another way than larger ones.
fn small_NAME() {
    let mut x = 1181783497276652981u64
    let mut entries = 0usize
    for round in 0..1200 {
        let mut m: [KEY: VAL] = [:]
        let mut pairs: [Pair_NAME] = []
        x = next(x)
        let keys = 1 + (x >> 30) % 11
        for step in 0..(x >> 40) % 20 {
            x = next(x)
            let n = ((x >> 20) % keys) as int
            let at = find_NAME(&pairs, &key_NAME(n))
            let new = val_NAME(round + step as int)
            when x % 12 {
                0 | 1 {
                    let gone = m.remove(AMPkey_NAME(n))
                    assert(gone.is_some() == at.is_some())
                    if at.is_some() { let _ = pairs.remove(at else 0) }
                }
                2 | 3 {
                    m.get_or_insert(key_NAME(n), new)
                    if at.is_none() { pairs.push(Pair_NAME(k: key_NAME(n), v: val_NAME(round + step as int))) }
                }
                4 { m.reserve(((x >> 40) % 9) as int) }
                5 { m = m.copy() }
                _ {
                    m[key_NAME(n)] = new
                    let pair = Pair_NAME(k: key_NAME(n), v: val_NAME(round + step as int))
                    if at.is_some() { pairs[at else 0] = pair } else { pairs.push(pair) }
                }
            }
            check_NAME(&m, &pairs)
            for n in 0..11 { assert(m.contains(AMPkey_NAME(n)) == find_NAME(&pairs, &key_NAME(n)).is_some()) }
        }
        entries += m.len()
    }
    print("small NAME", entries)
}

/// A map literal makes the table for all its entries at once. The map has to be the same as one that grew.
fn same_NAME(from: [KEY: VAL], keys: &[int]) -> usize {
    let mut m = from
    let mut pairs: [Pair_NAME] = []
    for i in 0..keys.len() + 9 {
        let n = if i < keys.len() { keys[i] } else { 20 + i as int }
        if i >= keys.len() { m[key_NAME(n)] = val_NAME(i as int) }
        let pair = Pair_NAME(k: key_NAME(n), v: val_NAME(i as int))
        let at = find_NAME(&pairs, &key_NAME(n))
        if at.is_some() { pairs[at else 0] = pair } else { pairs.push(pair) }
        if i + 1 >= keys.len() { check_NAME(&m, &pairs) }
    }
    return m.len()
}

fn literals_NAME() {
    let mut entries = 0usize
LITERALS    print("literals NAME", entries)
}
"#;

/// Literals of many lengths, one of each without a key that comes twice, and one with some.
fn literals(name: &str) -> String {
    let mut lines = String::new();
    for len in [1, 2, 3, 4, 5, 7, 8, 9, 14, 15, 17, 28, 29, 40] {
        for different in [len, len / 2 + 1] {
            let keys: Vec<String> = (0..len).map(|i| (i % different).to_string()).collect();
            let pairs: Vec<String> =
                keys.iter().enumerate().map(|(i, n)| format!("key_{name}({n}): val_{name}({i})")).collect();
            lines += &format!("    entries += same_{name}([{}], &[{}])\n", pairs.join(", "), keys.join(", "));
        }
    }
    lines
}

#[test]
fn maps_do_the_same_as_a_plain_list() {
    // Name, key, value, how to make both from a number, and how many keys there are.
    let kinds = [
        ("numbers", "int", "int", "n", "n * 3", 300),
        ("texts", "str", "str", "f\"key {n}\"", "f\"value {n}\"", 300),
        ("bytes", "u8", "bool", "(n % 256) as u8", "n % 3 == 0", 256),
        ("chars", "char", "[int]", "(97 + n % 26) as u8 as char", "[n, n + 1]", 26),
        ("large", "u128", "float", "n as u128 * 1000000007", "n as float * 0.5", 300),
        ("only_numbers", "int", "Empty", "n", "Empty()", 300),
        ("only_texts", "str", "Empty", "f\"key {n}\"", "Empty()", 300),
        ("trees", "str", "Tree", "f\"{n}\"", "Tree(n: n, sub: [f\"a{n}\": Tree(n: 1, sub: [:]), f\"b{n}\": Tree(n: 2, sub: [:])])", 300),
    ];
    let mut program = START.to_string();
    let mut main = "\nfn main() {\n".to_string();
    for (name, key, val, make_key, make_val, keys) in kinds {
        let (key_is_text, val_is_small) = (key == "str", matches!(val, "int" | "bool" | "float"));
        program += &KIND
            .replace("MAKE_KEY", make_key)
            .replace("MAKE_VAL", make_val)
            .replace("LITERALS", &literals(name))
            .replace("NAME", name)
            .replace("KEY", key)
            .replace("VSTAR", if val_is_small { "" } else { "*" })
            .replace("VAL", val)
            .replace("KREF", if key_is_text { "k" } else { "&k" })
            .replace("KCOPY", if key_is_text { "k.copy()" } else { "k" })
            .replace("VCOPY", if val_is_small { "v" } else { "v.copy()" })
            .replace("AMP", if key_is_text { "&" } else { "" });
        main += &format!("    test_{name}({keys})\n    small_{name}()\n    literals_{name}()\n");
    }
    let dir = TempDir::new("list");
    let code = c_code(&dir.0, &(program + &main + "}\n"));
    let checks = ["-O1", "-DKR_PLAIN_MALLOC", "-fsanitize=address,undefined", "-fno-sanitize-recover=all"];
    // These maps are small. In the second program, all tables with 16 slots or more have a salt, as large ones do.
    for code in [&code, &with_salts_from(&code, "16")] {
        let out = run_checked(&build(&dir.0, "checked", code, &checks));
        assert_eq!(out.lines().count(), kinds.len() * 3, "{out}");
    }
}

const COUNTED: &str = r#"import "std/os"

fn main() {
    let args = os.args()
    let n = args[2].parse_int() else 0
    let mut m: [int: int] = [:]
    for i in 0..n { m[i * 7919] = i }
    if args[1] == "loop" {
        let mut other: [int: int] = [:]
        for k, v in &m { other[k] = v }
        assert(other.len() == m.len())
    }
    if args[1] == "copy" {
        let mut other = m.copy()
        for i in 0..n { other[i * 7919 + 1] = i }
        assert(other.len() == 2 * m.len())
    }
    if args[1] == "remove" {
        // As many are always there, but always others.
        for i in 0..n {
            let _ = m.remove(i * 7919)
            m[(n + i) * 7919] = i
        }
        for i in 0..n { assert(!m.contains(i * 7919)) }
    }
}
"#;

/// Counts how many groups of slots a program reads, and how large the largest table is.
fn counted(code: &str) -> String {
    let mut code = code.to_string();
    for (old, new) in [
        ("    uint64_t group;\n    memcpy(&group", "    kr_groups++;\n    uint64_t group;\n    memcpy(&group"),
        ("{ return cap * entry + kr_map_marks(cap); }", "{ size_t all = cap * entry + kr_map_marks(cap); if (all > kr_largest) kr_largest = all; return all; }"),
        ("#define KR_MAP\n", "#define KR_MAP\nstatic size_t kr_groups, kr_largest;\n"),
    ] {
        assert_eq!(code.matches(old).count(), 1, "{old}");
        code = code.replace(old, new);
    }
    code + "\n__attribute__((destructor)) static void kr_say(void) { printf(\"%zu %zu\\n\", kr_groups, kr_largest); }\n"
}

/// The most groups that one step reads, in the middle, of all these sizes.
fn most_groups(program: &Path, how: &str) -> f64 {
    let mut most = 0.0f64;
    for slots in [4096, 32768, 262144] {
        for full in (45..88).step_by(3) {
            let n = slots * full / 100;
            let out = run(program, &[how, &n.to_string()]);
            let groups: f64 = out.split(' ').next().and_then(|n| n.parse().ok()).expect("a number");
            most = most.max(groups / n as f64);
        }
    }
    most
}

#[test]
fn no_loop_over_a_map_takes_quadratic_time() {
    let dir = TempDir::new("steps");
    let code = counted(&c_code(&dir.0, COUNTED));
    let program = build(&dir.0, "counted", &code, &["-O2"]);
    for (how, limit) in [("loop", 16.0), ("copy", 16.0), ("remove", 22.0)] {
        let most = most_groups(&program, how);
        println!("{how}: {most:.1}");
        assert!(most < limit, "{how}: {most:.1} groups for each entry");
    }
    // Without the salt of the table in the hash, the loop reads far more. So this test does find it.
    assert_eq!(code.matches("    x ^= salt;\n").count(), 1);
    let wrong = build(&dir.0, "wrong", &code.replace("    x ^= salt;\n", ""), &["-O2"]);
    let most = most_groups(&wrong, "loop");
    println!("wrong: {most:.1}");
    assert!(most > 24.0, "only {most:.1}");
}

const LEARNED: &str = r#"import "std/os"

/// What a server can do: it puts what a stranger sent into a map, and answers in the order of the map.
fn answer(keys: &[KEY]) -> [KEY] {
    let mut m: [KEY: int] = [:]
    for k in keys { m[k.copy()] = 1 }
    let mut out: [KEY] = []
    for k, _ in m { out.push(k.copy()) }
    return out
}

fn begin() { print("begin") }

fn main() {
    let slots = os.args()[1].parse_int() else 0
    // The first ones of each answer are close to each other in the table. The stranger keeps only these.
    let mut next = 0
    let mut learned: [KEY] = []
    while (learned.len() as int) < slots * 8 / 10 {
        let mut keys: [KEY] = []
        for _ in 0..slots * 6 / 10 {
            next += 1
            keys.push(MAKE_KEY)
        }
        let order = answer(&keys)
        for i in 0..8 { learned.push(order[i].copy()) }
    }
    begin()
    assert(answer(&learned).len() == learned.len())
}
"#;

#[test]
fn a_stranger_cannot_make_a_map_slow_with_its_order() {
    let dir = TempDir::new("learned");
    for (key, make_key) in [("int", "next"), ("str", "f\"{next}\"")] {
        let code = counted(&c_code(&dir.0, &LEARNED.replace("MAKE_KEY", make_key).replace("KEY", key)));
        let [good, bad] = with_and_without_salts(&dir.0, &code).map(|program| groups_from_begin(&program, "8192") / 6560.0);
        println!("{key}: {good:.1}, with the same salt {bad:.1}");
        assert!(good < 8.0, "{key}: {good:.1} groups for each key");
        assert!(bad > 40.0, "{key}: only {bad:.1}");
    }
}

/// The code with another limit for the tables that have a salt of their own.
fn with_salts_from(code: &str, slots: &str) -> String {
    let limit = "#define KR_MAP_SALTED ((size_t)1024)";
    assert_eq!(code.matches(limit).count(), 1);
    code.replace(limit, &format!("#define KR_MAP_SALTED ((size_t)({slots}))"))
}

/// A program as it is, and one in which all tables of a size have the same salt, as small ones do.
fn with_and_without_salts(dir: &Path, code: &str) -> [PathBuf; 2] {
    let start = "static void kr_fn_begin(void) {\n";
    assert_eq!(code.matches(start).count(), 1);
    let code = code.replace(start, &format!("{start}    kr_groups = 0;\n"));
    let same = with_salts_from(&code, "SIZE_MAX / 2u");
    [build(dir, "salts", &code, &["-O2"]), build(dir, "same_salts", &same, &["-O2"])]
}

/// How many groups of slots a program reads after it has called `begin`.
fn groups_from_begin(program: &Path, size: &str) -> f64 {
    run(program, &[size]).split_whitespace().nth(1).and_then(|n| n.parse().ok()).expect("a number")
}

const FIRST_PARTS: &str = r#"import "std/os"

fn begin() { print("begin") }

fn main() {
    let n = os.args()[1].parse_int() else 0
    let mut maps: [[int: int]] = []
    for p in 0..4 {
        let mut m: [int: int] = [:]
        for i in 0..n { m[p * n + i] = i }
        maps.push(m)
    }
    begin()
    // The first quarter of each. The new map gets as many slots as each of the others.
    let mut out: [int: int] = [:]
    for m in &maps {
        let mut left = n / 4
        for k, v in m {
            if left == 0 { break }
            out[k] = v
            left -= 1
        }
    }
    assert(out.len() as int == n)
}
"#;

#[test]
fn the_first_parts_of_several_maps_make_a_new_one_quickly() {
    let dir = TempDir::new("parts");
    let code = counted(&c_code(&dir.0, FIRST_PARTS));
    let [good, bad] = with_and_without_salts(&dir.0, &code).map(|program| groups_from_begin(&program, "14000") / 14000.0);
    println!("first parts: {good:.1}, with the same salt {bad:.1}");
    assert!(good < 10.0, "{good:.1} groups for each entry");
    assert!(bad > 40.0, "only {bad:.1}");
}

const FIRST_OF_SMALL: &str = r#"import "std/os"

fn begin() { print("begin") }

fn main() {
    let args = os.args()
    let from = args[1].parse_int() else 0
    let to = args[2].parse_int() else 0
    let wanted = to * 3 / 4
    let mut next = 0
    let mut keys: [int] = []
    // The first ones of many maps with `from` slots. They are close to each other there.
    while (keys.len() as int) < wanted {
        let mut m: [int: int] = [:]
        for _ in 0..from * 5 / 8 {
            next += 1
            m[next] = next
        }
        let mut left = from / 16
        for k, _ in m {
            if left == 0 || keys.len() as int == wanted { break }
            keys.push(k)
            left -= 1
        }
    }
    begin()
    let mut m: [int: int] = [:]
    m.reserve(keys.len())
    for k in keys { m[k] = k }
    assert(m.len() == keys.len())
}
"#;

/// The most groups that a new key reads, in the middle of five runs, for two different sizes below 1024 slots.
fn most_for_two_sizes(program: &Path) -> f64 {
    let sizes = [16, 32, 64, 128, 256, 512];
    let pairs = sizes.iter().flat_map(|from| sizes.iter().map(move |to| (from, to))).filter(|(from, to)| from != to);
    let middle = |(from, to): (&i32, &i32)| {
        let mut groups: Vec<f64> = (0..5)
            .map(|_| {
                let out = run(program, &[&from.to_string(), &to.to_string()]);
                out.split_whitespace().nth(1).and_then(|n| n.parse().ok()).expect("a number")
            })
            .collect();
        groups.sort_by(f64::total_cmp);
        groups[2] / f64::from(to * 3 / 4)
    };
    pairs.map(middle).fold(0.0, f64::max)
}

/// Tables with less than 1024 slots have no secret salt. So from 16 slots on, each size needs another one than the others.
/// This sees two sizes with the same salt from 64 slots on. With 16 and 32 slots, a table has only 2 and 4 groups, and then
/// the same order costs too little to tell it from chance.
#[test]
fn small_tables_of_two_sizes_have_another_order() {
    let dir = TempDir::new("small");
    let code = counted(&c_code(&dir.0, FIRST_OF_SMALL));
    let (start, salt) = ("static void kr_fn_begin(void) {\n", "return cap >> 4;");
    assert_eq!((code.matches(start).count(), code.matches(salt).count()), (1, 1));
    let code = code.replace(start, &format!("{start}    kr_groups = 0;\n"));
    let good = most_for_two_sizes(&build(&dir.0, "good", &code, &["-O2"]));
    // The weakest mistake that this has to see: 64 slots have the salt of 32. With larger sizes it is 6 to 10 groups.
    let same = code.replace(salt, "return cap == 64u ? 2u : cap >> 4;");
    let bad = most_for_two_sizes(&build(&dir.0, "same", &same, &["-O2"]));
    println!("small tables: {good:.2}, with the same salt for two sizes {bad:.2}");
    assert!(good < 3.2, "{good:.2} groups for each key");
    assert!(bad > 3.2, "only {bad:.2}");
}

#[test]
fn a_map_takes_one_byte_for_each_slot() {
    let dir = TempDir::new("memory");
    let program = build(&dir.0, "counted", &counted(&c_code(&dir.0, COUNTED)), &["-O2"]);
    // Up to 7 of 8 slots can be full, and all of a table with fewer. Each has a key and a value of 8 bytes, and its mark.
    // 8 marks are the fewest.
    for (n, slots) in [(1, 1), (2, 2), (3, 4), (4, 4), (5, 8), (7, 8), (8, 16), (14, 16), (15, 32), (100_000, 131_072), (114_688, 131_072), (114_689, 262_144)] {
        let out = run(&program, &["nothing", &n.to_string()]);
        // A large table also has a number of 8 bytes.
        let bytes = slots * 16 + slots.max(8) + if slots < 1024 { 0 } else { 8 };
        assert_eq!(out.split_whitespace().nth(1), Some(&*bytes.to_string()), "{n} entries");
    }
}

#[test]
fn a_set_only_stores_its_values() {
    let dir = TempDir::new("set");
    let set = r#"import "std/os"
import { Set } from "std/collections"

fn main() {
    let args = os.args()
    let n = args[2].parse_int() else 0
    let mut s: Set[int] = Set.new()
    for i in 0..n {
        assert(s.insert(i * 7919))
        assert(!s.insert(i * 7919))
    }
    assert(s.len() == n as usize)
}
"#;
    let program = build(&dir.0, "counted", &counted(&c_code(&dir.0, set)), &["-O2"]);
    // 8 bytes for the number and one mark for each slot.
    for (n, slots) in [(3, 4), (7, 8), (14, 16), (100_000, 131_072)] {
        let out = run(&program, &["nothing", &n.to_string()]);
        let bytes = slots * 8 + slots.max(8) + if slots < 1024 { 0 } else { 8 };
        assert_eq!(out.split_whitespace().nth(1), Some(&*bytes.to_string()), "{n} values");
    }
}

/// `tests/maps/nothing.kr` and `nothing.rs` have to print the same: when such a value closes, and what sets do.
#[test]
fn values_with_nothing_in_them_do_the_same_as_in_rust() {
    let dir = TempDir::new("nothing");
    let programs = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/maps");
    let rust = dir.0.join("rust");
    let built = Command::new("rustc")
        .args(["-O", "--edition", "2024", "-o"])
        .arg(&rust)
        .arg(programs.join("nothing.rs"))
        .output()
        .expect("rustc is needed for this test");
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));

    let code = c_code(&dir.0, &fs::read_to_string(programs.join("nothing.kr")).expect("the program"));
    let checked = ["-O1", "-g", "-DKR_PLAIN_MALLOC", "-fsanitize=address,undefined", "-fno-sanitize-recover=undefined"];
    assert_eq!(run_checked(&build(&dir.0, "kraken", &code, &checked)), run(&rust, &[]));

    // All entries share one value, so tasks with maps of their own would write to it at the same time.
    let start = code.find("kr_fn_new_one(KrS_Bell v0[restrict KR_READABLE]) {").expect("the function in C");
    let body = code[start..].split("\n}").next().unwrap();
    assert!(body.contains("(*v1)") && !body.contains("(*v1) ="), "{body}");
}

#[test]
fn the_order_of_a_small_map_is_random() {
    let dir = TempDir::new("order");
    let program = "fn main() {\n    let mut m: [int: int] = [:]\n    for i in 0..5 { m[i] = i }\n    for k, _ in m { print(k) }\n}\n";
    let program = build(&dir.0, "order", &c_code(&dir.0, program), &["-O1"]);
    let orders: std::collections::HashSet<String> = (0..30).map(|_| run(&program, &[])).collect();
    // A run chooses one of 8 orders. The chance that 30 runs only have 1 or 2 of them is 1 to 40,000,000,000,000,000.
    assert!(orders.len() >= 3, "{orders:?}");
}

const LOOPS: &str = r#"
fn pairs(a: &[int: int], b: &[str: int]) -> int {
    let mut sum = 0
    for k, v in a {
        for text, w in b { sum += k * v + w * text.len() as int }
    }
    return sum
}

// Leaves the inner loop early, and starts it again each time.
fn first_ones(a: &[int: int], b: &[int: int]) -> int {
    let mut sum = 0
    for k, _ in a {
        let mut n = 0
        for _, v in b {
            n += 1
            if n == 3 { break }
            sum += v
        }
        if k < 0 { continue }
        assert(n == (b.len() < 3 ? b.len() as int : 3))
    }
    return sum
}

fn keys(m: &[int: int], start: usize) -> int {
    let mut at = start
    let mut n = 0
    while true {
        let k = m.next_key(&mut at) else { return n }
        assert(m.contains(*k))
        n += 1
    }
}

fn main() {
    for size in 0..40 {
        let mut a: [int: int] = [:]
        let mut b: [str: int] = [:]
        let mut same: [int: int] = [:]
        for i in 0..size {
            a[i] = i
            b[f"{i}"] = 1
            same[i] = 1
        }
        let mut squares = 0
        let mut lens = 0
        for i in 0..size {
            squares += i * i
            lens += i < 10 ? 1 : 2
        }
        assert(pairs(&a, &b) == size * squares + size * lens)
        assert(first_ones(&a, &same) == size * (size < 2 ? size : 2))

        // Every number is allowed as a start, and only 0 gives all keys for sure.
        assert(keys(&a, 0) == size)
        for start in 1..200usize { assert(keys(&a, start) <= size) }
        for shift in 3..64usize { assert(keys(&a, (1usize << shift) - 1) <= size) }
        assert(keys(&a, 18446744073709551615usize) == 0)

        // The map gets smaller and larger while the program goes through its keys.
        let mut at = 0usize
        for i in 0..100 {
            let found = a.next_key(&mut at).is_some()
            if i % 3 == 0 { let _ = a.remove(i) } else { a[i * 50] = i }
            if i == 50 { a = [:] }
            assert(at > 0 || !found)
        }
    }
    print("right")
}
"#;

#[test]
fn loops_and_next_key_stay_inside_the_table() {
    let dir = TempDir::new("loops");
    let code = c_code(&dir.0, LOOPS);
    let checks = ["-O1", "-DKR_PLAIN_MALLOC", "-fsanitize=address,undefined", "-fno-sanitize-recover=all"];
    assert_eq!(run_checked(&build(&dir.0, "checked", &code, &checks)), "right\n");
    assert_eq!(run(&build(&dir.0, "fast", &code, &["-O3"]), &[]), "right\n");
}

const FEW: &str = r#"
fn numbers(maps: int, entries: int) {
    for _ in 0..maps {
        let mut m: [int: int] = [:]
        for i in 0..entries { m[i] = i }
        for i in 0..entries { assert(m[i] == i) }
    }
}

fn texts(entries: int) {
    let mut m: [str: int] = [:]
    for i in 0..entries { m[f"{i}"] = i }
    for i in 0..entries { assert(m[&f"{i}"] == i) }
}

fn small(entries: int) {
    let mut m: [i32: i32] = [:]
    for i in 0..entries { m[i as i32] = 1 }
    assert(m.len() as int == entries)
}

fn main() {
    numbers(2, 2)
    numbers(2, 3)
    numbers(1, 2)
    texts(2)
    texts(5)
    texts(2)
    small(5)
}
"#;

/// Maps with two entries have a table with 2 slots, until one with entries of the same size gets a third one. Then the table
/// after the first one has 4 slots at once, so that maps with more entries don't need one more table each.
#[test]
fn a_table_with_two_slots_is_only_for_maps_that_stay_small() {
    let dir = TempDir::new("few");
    let old = "    uint8_t* entries = (uint8_t*)kr_xmalloc(kr_map_bytes(cap, entry));\n    uint64_t marks = ~0ULL;\n";
    let first = "    uint8_t* entries = (uint8_t*)kr_xmalloc_on(st, kr_map_bytes(cap, entry));\n";
    let mut code = c_code(&dir.0, FEW);
    for place in [first, old] {
        assert_eq!(code.matches(place).count(), 1);
        code = code.replace(place, &format!("    printf(\"%zu \", cap);\n{place}"));
    }
    let slots = "1 2 1 2 1 2 4 1 4 1 4 1 2 1 2 4 8 1 4 4 8 ";
    let checks = ["-O1", "-DKR_PLAIN_MALLOC", "-fsanitize=address,undefined", "-fno-sanitize-recover=all"];
    assert_eq!(run_checked(&build(&dir.0, "checked", &code, &checks)), slots);
}

const LEARNS: &str = r#"
fn numbers(maps: int, entries: int) {
    for n in 0..maps {
        let mut m: [int: int] = [:]
        for i in 0..entries { m[n + i] = i }
        assert(m.len() as int == entries)
        for i in 0..entries { assert(m[n + i] == i) }
    }
}

/// `large` of 10 maps have 3 entries, the others 1.
fn some(maps: int, large: int) {
    for n in 0..maps { numbers(1, if n * 7 % 10 < large { 3 } else { 1 }) }
}

/// Copies that grow, next to maps with 1 entry.
fn copies(maps: int) {
    let first: [int: int] = [0: 0]
    for n in 0..maps {
        let mut m = first.copy()
        for i in 1..3 { m[i] = i }
        for i in 0..3 { assert(m[i] == i) }
        numbers(1, 1)
    }
}

/// Copies keep all entries, and one with 1 entry has 1 slot.
fn small_copies(maps: int) {
    for n in 0..maps {
        let mut m: [int: int] = [:]
        m[n] = 1
        let mut one = m.copy()
        assert(one.len() == 1 && one[n] == 1)
        one[n + 1] = 2
        let two = one.copy()
        assert(two.len() == 2 && two[n] == 1 && two[n + 1] == 2 && m.len() == 1)
    }
}

fn main() {
    numbers(2000, 1)
    numbers(60000, 2)
    numbers(60000, 1)
    numbers(60000, 3)
    some(60000, 5)
    some(60000, 8)
    numbers(60000, 1)
    copies(60000)
    numbers(60000, 3)
    small_copies(3000)
}
"#;

/// If most maps with entries of one size grow, new ones begin with more slots. About every 128th still begins with 1 slot, so
/// that this ends when the maps stay small again. Copies that grow don't count, as nobody counted when they began.
#[test]
fn new_maps_begin_with_as_many_slots_as_the_last_ones_needed() {
    let dir = TempDir::new("learns");
    let code = c_code(&dir.0, LEARNS);
    let first = "    uint8_t* entries = (uint8_t*)kr_xmalloc_on(st, kr_map_bytes(cap, entry));\n";
    let copy = "    out.cap = kr_map_copy_cap(marks, v.cap, v.len, sizeof(KrMapEntry_i64__i64));\n";
    assert_eq!((code.matches(first).count(), code.matches(copy).count()), (1, 1));
    let code = code.replace(first, &format!("{first}    printf(\"%zu \", cap);\n"));
    let code = code.replace(copy, &format!("{copy}    printf(\"c%zu \", out.cap);\n"));
    let checks = ["-O1", "-DKR_PLAIN_MALLOC", "-fsanitize=address,undefined", "-fno-sanitize-recover=all"];
    let out = run_checked(&build(&dir.0, "checked", &code, &checks));
    // Each map has one first table, so they tell which step is which. Copies have a `c` in front.
    let (copies, first): (Vec<&str>, Vec<&str>) = out.split_whitespace().partition(|slots| slots.starts_with('c'));
    let mut next = 0;
    // How many of the last 20,000 maps of a step begin with so many slots.
    let mut share = |maps: usize, slots: &str| {
        next += maps;
        first[next - maps.min(20_000)..next].iter().filter(|n| **n == slots).count()
    };
    assert_eq!(share(2_000, "1"), 2_000);
    let two = share(60_000, "2");
    assert_eq!(share(60_000, "1"), 20_000);
    let three = share(60_000, "4");
    assert_eq!(share(60_000, "1"), 20_000);
    let most = share(60_000, "4");
    assert_eq!(share(60_000, "1"), 20_000);
    assert_eq!(share(60_001, "1"), 20_000);
    let last = share(60_000, "4");
    for larger in [two, three, most, last] {
        assert!((19_700..19_950).contains(&larger), "{two} {three} {most} {last}");
    }
    assert_eq!(first.len(), next + 3_000);
    let small = &copies[60_000..];
    let copies = |slots: &str| small.iter().filter(|n| **n == slots).count();
    assert_eq!((copies("c1"), copies("c4"), copies("c2")), (3000, 3000, 0));
}

/// A program with 60 functions or more is built in parts, and those have a header of their own. It doesn't have the
/// allocator, so `map.h` must not need more than it shows. The same goes for `malloc` and for the sanitizers.
#[test]
fn maps_work_however_the_program_is_built() {
    let dir = TempDir::new("ways");
    let more: String = (0..70).map(|i| format!("fn more{i}(x: int) -> int {{ return x + {i} }}\n")).collect();
    let calls: String = (0..70).map(|i| format!("    sum += more{i}(1)\n")).collect();
    let end = "    small_copies(3000)\n}\n";
    let done = "    small_copies(3000)\n    print(\"done\")\n}\n";
    assert_eq!(LEARNS.matches(end).count(), 1);
    let small = LEARNS.replace(end, done);
    let large = small.replace(done, &format!("    let mut sum = 0\n{calls}    print(sum)\n{done}")) + &more;
    let tasks = "    small_copies(3000)\n    for _ in 0..4 { waiting.push(sync.spawn(|| counted(20000))) }\n    \
                 for _ in sync.wait_each(waiting) {}\n";
    let first = "    let mut waiting: [sync.Task[int]] = []\n";
    let counted = "fn counted(maps: int) -> int {\n    numbers(maps, 3)\n    return maps\n}\n";
    let with_tasks = format!("import \"std/sync\"\n{large}{counted}")
        .replace("fn main() {\n", &format!("fn main() {{\n{first}"))
        .replacen("    small_copies(3000)\n", tasks, 1);
    let code = &c_code(&dir.0, &small);

    std::thread::scope(|s| {
        for (name, program) in [("large", &large), ("tasks", &with_tasks)] {
            for mode in ["--debug", "--release"] {
                let dir = dir.0.join(format!("{name}{mode}"));
                s.spawn(move || {
                    fs::create_dir_all(&dir).expect("create the folder");
                    let (file, bin, cache) = (dir.join("maps.kr"), dir.join("maps"), dir.join("cache"));
                    fs::write(&file, program).expect("write the program");
                    let mut kraken = Command::new(env!("CARGO_BIN_EXE_kraken"));
                    let out = kraken.args(["build", mode]).arg(&file).arg("-o").arg(&bin).env("XDG_CACHE_HOME", &cache).output();
                    let out = out.expect("run kraken");
                    assert!(out.status.success(), "{name} {mode}: {}", String::from_utf8_lossy(&out.stderr));
                    assert_eq!(run(&bin, &[]), "2485\ndone\n", "{name} {mode}");
                    let parts = fs::read_dir(cache.join("kraken/shards")).expect("the parts").count();
                    assert!(parts > 1, "{name} {mode} was built in one part");
                });
            }
        }
        for (name, flags) in [
            ("plain", ["-O2", "-DKR_PLAIN_MALLOC"]),
            ("sizes", ["-O1", "-DKR_CHECK_ALLOC_SIZE"]),
            ("address", ["-O1", "-fsanitize=address,undefined"]),
            ("threads", ["-O1", "-fsanitize=thread"]),
            ("usual", ["-O2", "-DKR_FAST_ALLOC"]),
        ] {
            let dir = &dir.0;
            s.spawn(move || {
                // `build` has `-w`, and these come after it.
                let flags = [&flags[..], &["-Wunused-variable", "-Werror"]].concat();
                assert_eq!(run(&build(dir, name, code, &flags), &[]), "done\n", "{name}");
            });
        }
    });
}
