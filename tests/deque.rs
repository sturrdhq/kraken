//! A slot of a `Deque` is as large as its value. If the value has only numbers in it, nothing in an empty slot says that
//! it is empty: only `head` and `count` do. So here the empty slots are full of junk, and reading one would show.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const STEPS: (&str, &str) = (include_str!("deque/steps.kr"), include_str!("deque/steps.txt"));

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> TempDir {
        let path = std::env::temp_dir().join(format!("kraken_deque_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        TempDir(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn kraken(dir: &Path, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_kraken")).args(args).current_dir(dir).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

fn clang(dir: &Path, args: &[&str]) {
    let flags = ["-std=c11", "-fwrapv", "-ffp-contract=off", "-fexceptions", "-w"];
    let out = Command::new("clang").args(flags).args(args).current_dir(dir).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

fn prints_the_steps(dir: &Path, program: &str) {
    let out = Command::new(dir.join(program)).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stderr), "", "{program}");
    assert_eq!(String::from_utf8_lossy(&out.stdout), STEPS.1, "{program}");
    assert!(out.status.success(), "{program}");
}

#[test]
fn no_way_to_read_a_deque_reads_an_empty_slot() {
    let dir = &TempDir::new("steps").0;
    fs::write(dir.join("main.kr"), STEPS.0).unwrap();
    fs::write(dir.join("main.c"), kraken(dir, &["emit-c", "main.kr"])).unwrap();
    let checked = ["-O1", "-fsanitize=address,undefined", "-fno-sanitize-recover=undefined", "-DKR_JUNK_IN_SLOTS"];
    let ways: [(&str, &[&str]); 3] =
        [("checked", &checked), ("junk", &["-O3", "-DKR_JUNK_IN_SLOTS"]), ("fast", &["-O3"])];
    std::thread::scope(|scope| {
        for (name, flags) in ways {
            scope.spawn(move || {
                clang(dir, &[flags, &["main.c", "-o", name, "-lm", "-lpthread"]].concat());
                prints_the_steps(dir, name);
            });
        }
        // These have more than one C file, and a debug build puts the junk in by itself.
        for (name, flag) in [("release", "--release"), ("debug", "--debug")] {
            scope.spawn(move || {
                kraken(dir, &["build", flag, "main.kr", "-o", name]);
                prints_the_steps(dir, name);
            });
        }
    });
}

#[test]
fn a_slot_is_as_large_as_its_value() {
    let dir = &TempDir::new("sizes").0;
    fs::write(dir.join("main.kr"), STEPS.0).unwrap();
    let mut c = kraken(dir, &["emit-c", "main.kr"]);
    // How the type of `T` is called in C, and in the name of the slot.
    let types = [
        ("int64_t", "i64", 8),
        ("uint8_t", "u8", 1),
        ("double", "f64", 8),
        ("unsigned __int128", "u128", 16),
        ("bool", "bool", 1),
        ("KrS_Point", "Point", 16),
        ("KrStr", "str", 24),
        ("KrS_Named", "Named", 32),
        ("KrE_Shape", "Shape", 16),
        ("KrOpt_i64", "i64_O", 16),
    ];
    for (ty, name, size) in types {
        let slot = format!("KrSG_std_Fcollections_K_KRingSlot_L{name}_R");
        assert!(c.contains(&format!("struct {slot} {{")), "{slot}");
        c += &format!("_Static_assert(sizeof({ty}) == {size} && sizeof({slot}) == {size}, \"{name}\");\n");
    }
    fs::write(dir.join("main.c"), c).unwrap();
    clang(dir, &["-fsyntax-only", "main.c"]);
}

/// Builds `program` with so many functions more that it is compiled in parts, and checks what it prints. The C code of each
/// part.
fn parts_of(dir: &Path, program: &str, prints: &str) -> Vec<String> {
    use std::os::unix::fs::PermissionsExt;

    let mut program = program.to_string();
    program.extend((0..70).map(|i| format!("fn f{i}(n: int) -> int {{ return n + {i} }}\n")));
    fs::write(dir.join("main.kr"), program).unwrap();
    // A `clang` that keeps the C files, which are gone after the build.
    let (bin, parts) = (dir.join("bin"), dir.join("parts"));
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(&parts).unwrap();
    let script = "#!/bin/sh\nfor a in \"$@\"; do case \"$a\" in *.c) cp \"$a\" \"$PARTS\";; esac; done\nPATH=\"${PATH#*:}\"\nexec clang \"$@\"\n";
    fs::write(bin.join("clang"), script).unwrap();
    fs::set_permissions(bin.join("clang"), fs::Permissions::from_mode(0o755)).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_kraken"))
        .args(["build", "--release", "main.kr", "-o", "program"])
        .current_dir(dir)
        .env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()))
        .env("PARTS", &parts)
        .env("XDG_CACHE_HOME", dir.join("cache"))
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));

    let out = Command::new(dir.join("program")).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), prints);
    fs::read_dir(&parts).unwrap().map(|file| fs::read_to_string(file.unwrap().path()).unwrap()).collect()
}

/// The line that starts the function `name` in the C code of a part, if this part has it.
fn start_of<'a>(part: &'a str, name: &str) -> Option<&'a str> {
    part.lines().find(|line| line.contains(name) && line.ends_with(") {") && !line.starts_with(' '))
}

/// Checks that each part that uses the function `name` also has it. How many use it.
fn parts_with(parts: &[String], name: &str) -> usize {
    let uses: Vec<&String> = parts.iter().filter(|c| c.contains(name)).collect();
    assert!(uses.iter().all(|c| start_of(c, name).is_some()), "{name}");
    uses.len()
}

/// Without a copy of the small functions for a slot, each part of a large program would really call them, and `==` on two
/// queues was twice as slow.
#[test]
fn each_part_of_a_program_has_the_functions_for_a_slot() {
    // The functions that need the system are in one part, and with them were the functions for a slot.
    let program = "\
import \"std/os\"
import { Deque } from \"std/collections\"
fn main() {
    let mut a: Deque[int] = Deque.new()
    for i in 0..os.args().len() + 2 { a.push_back(i as int); a.push_front(1) }
    a.pop_back()
    let first = a.get_mut(0) else { return }
    *first = f0(5)
    print(a == a.copy(), a.pop_front())
}
";
    let parts = parts_of(&TempDir::new("parts").0, program, "true 5\n");
    for function in ["put__in", "take__out", "look__at", "look__at__mut"] {
        assert!(parts_with(&parts, &format!("kr_g_std_Fcollections_K_K{function}_Li64_R(")) > 0, "{function}");
    }
}

/// The search in a node of a `BTreeMap` asks if the keys are texts, and the compiler answers. The way to the next node is
/// never a part of a loop. If one of the two functions gets another name in the library, this fails.
#[test]
fn a_sorted_map_knows_its_keys_and_its_loop_is_short() {
    let program = "\
import { BTreeMap } from \"std/collections\"
fn of_numbers(n: int) -> int {
    let mut m = BTreeMap[int, int].new()
    for i in 0..n { m.insert(i, i) }
    let mut sum = m.remove(&3) else 0
    for e in m.iter() { sum += *e.key }
    return m.contains(&3) ? 0 : sum
}
fn of_texts(n: int) -> int {
    let mut m = BTreeMap[str, int].new()
    for i in 0..n { m.insert(f\"{i}\", i) }
    return m.remove(\"3\") else 0
}
fn of_views(text: &str) -> int {
    let mut m = BTreeMap[&str, int].new()
    for word in text.split(\" \") { m.insert(word, 1) }
    return m.len() as int
}
fn main() { print(of_numbers(100), of_texts(100), of_views(\"a b a\"), f0(5)) }
";
    let parts = parts_of(&TempDir::new("sorted").0, program, "4950 3 2 5\n");
    for (key, answer) in [("i64", false), ("str", true), ("_Bstr", true)] {
        let name = format!("kr_g_std_Fcollections_K_Kis__text_L{key}_R(");
        assert!(parts_with(&parts, &name) > 0, "{key}");
        for part in &parts {
            let Some(start) = start_of(part, &name) else { continue };
            let body = part.split(start).nth(1).unwrap().split("\n}").next().unwrap();
            assert!(body.contains(&format!("return {answer};")), "{key}: {body}");
        }
    }
    let next = "kr_g_std_Fcollections_K_Knext__above_Li64_";
    let starts: Vec<&str> = parts.iter().filter_map(|part| start_of(part, next)).collect();
    assert!(starts.len() == 1 && starts[0].starts_with("KR_NOINLINE KR_COLD "), "{starts:?}");
}

/// In a large program, the loops over a `BTreeMap` are in other parts than its iterator. With more than 800 characters in C,
/// `next` was too long for a copy there, and a loop took 2.8 ns a key instead of 1.0.
#[test]
fn each_part_with_a_loop_over_a_sorted_map_has_its_iterator() {
    let mut program = "import { BTreeMap } from \"std/collections\"\n".to_string();
    for i in 0..12 {
        program += &format!(
            "fn sum{i}(m: &BTreeMap[int, int]) -> int {{\n    let mut sum = 0\n    for e in m.iter() {{ sum += *e.key * {i} }}\n    \
             return sum\n}}\n"
        );
    }
    program += "fn main() {\n    let mut m = BTreeMap[int, int].new()\n    for i in 0..100 { m.insert(i, i) }\n    let mut sum = 0\n";
    program.extend((0..12).map(|i| format!("    sum += sum{i}(&m)\n")));
    program.extend((0..30).map(|i| format!("    sum += long{i}(&[1, 2, {i}], 3)\n")));
    program += "    print(sum, m.contains(&3), f0(5))\n}\n";
    // Long functions after the loops, so that the code of the library is in another part.
    for i in 0..30 {
        let line = |k: usize| format!("    for x in xs {{ if x % {} == {} {{ t += x * {k} }} else {{ t -= k }} }}\n", k + 2, i % 3);
        let lines: String = (0..8).map(line).collect();
        program += &format!("fn long{i}(xs: &[int], k: int) -> int {{\n    let mut t = k\n{lines}    return t\n}}\n");
    }
    let parts = parts_of(&TempDir::new("loops").0, &program, "329865 true 5\n");
    assert!(parts_with(&parts, "kr_g_std_Fcollections_K_KBTreeIter_Li64_C_Si64_R_Mnext(") > 1);
}
