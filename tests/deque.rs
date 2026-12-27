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
