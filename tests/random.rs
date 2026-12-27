//! `std/random` in whole programs. What the numbers are like is tested in `stdlib/test_random.kr`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A folder that is removed when the test ends.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("kraken_random_{name}_{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Folder(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run(folder: &Path, way: &str, source: &str) -> Output {
    let file = folder.join("main.kr");
    std::fs::write(&file, source).unwrap();
    Command::new(env!("CARGO_BIN_EXE_kraken")).args(["run", way]).arg(file).output().unwrap()
}

/// So many functions that the program is compiled in parts. All of them use the numbers of the thread.
fn many_functions() -> String {
    let one = |i: usize| format!("fn number{i}(high: int) -> int {{\n    return random.int(0, high) + random.int({i}, {i})\n}}\n");
    let all: String = (0..80).map(one).collect();
    let calls: String = (0..80).map(|i| format!("    sum += number{i}(0)\n")).collect();
    format!("{all}\nfn sum_of_all() -> int {{\n    let mut sum = 0\n{calls}    return sum\n}}\n")
}

#[test]
fn programs_in_parts_have_random_numbers_with_and_without_tasks() {
    let folder = Folder::new("parts");
    let functions = many_functions();
    let alone = format!(
        "import \"std/random\"\n\n{functions}\nfn main() {{\n    print(sum_of_all(), random.shuffled([1, 1]), random.float() < 1.0)\n}}\n"
    );
    let with_tasks = format!(
        "import \"std/random\"\nimport \"std/sync\"\n\n{functions}\nfn main() {{\n    \
         let sum = sync.spawn(sum_of_all)\n    print(sum.wait(), random.shuffled([1, 1]), random.float() < 1.0)\n}}\n"
    );
    for source in [alone, with_tasks] {
        for way in ["--debug", "--release"] {
            let out = run(&folder.0, way, &source);
            assert!(out.status.success(), "{way}: {}", String::from_utf8_lossy(&out.stderr));
            assert_eq!(String::from_utf8_lossy(&out.stdout), "3160 [1, 1] true\n", "{way}");
        }
    }
}

#[test]
fn a_wrong_range_shows_the_line_of_the_program() {
    let folder = Folder::new("range");
    let calls = [
        ("random.int(6, 1)", "`low` is above `high` in `int(low, high)`"),
        ("random.Random.with_seed(1).int(6, 1)", "`low` is above `high` in `int(low, high)`"),
    ];
    for (call, panic) in calls {
        for way in ["--debug", "--release"] {
            let out = run(&folder.0, way, &format!("import \"std/random\"\n\nfn main() {{\n    print({call})\n}}\n"));
            let err = String::from_utf8_lossy(&out.stderr);
            assert!(!out.status.success() && err.contains(panic) && err.contains("main.kr:4:"), "{call} {way}: {err}");
        }
    }
}
