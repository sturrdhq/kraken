//! `std/uuid` in a program that is compiled in parts, and as the key of a map. The rest is in `stdlib/test_uuid.kr`.

use std::path::PathBuf;
use std::process::{Command, Output};

/// A folder that is removed when the test ends.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("kraken_uuid_{name}_{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Folder(path)
    }

    fn run(&self, way: &str, source: &str) -> Output {
        let file = self.0.join("main.kr");
        std::fs::write(&file, source).unwrap();
        Command::new(env!("CARGO_BIN_EXE_kraken")).args(["run", way]).arg(file).output().unwrap()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 80 functions in several parts of the program make ids, one after the other and in tasks. There is only one last time
/// for all of them, so no time comes twice, and each id comes after the one before it.
#[test]
fn all_parts_of_a_program_count_together() {
    let folder = Folder::new("parts");
    let functions: String = (0..80)
        .map(|i| format!("fn make{i}(all: &mut [uuid.Uuid]) {{\n    for _ in 0..50 {{ all.push(uuid.v7()) }}\n}}\n\n"))
        .collect();
    let calls: String = (0..80).map(|i| format!("    make{i}(&mut all)\n")).collect();
    let source = format!(
        r#"import "std/sync"
import "std/uuid"

{functions}fn make() -> [uuid.Uuid] {{
    let mut all: [uuid.Uuid] = []
{calls}    return all
}}

fn main() {{
    let mut tasks: [sync.Task[[uuid.Uuid]]] = []
    for _ in 0..4 {{ tasks.push(sync.spawn(|| make())) }}
    let mut times: [u128: bool] = [:]
    let mut in_order = true
    for all in sync.wait_each(tasks) {{
        for i in 0..all.len() {{
            in_order = in_order && (i == 0 || all[i - 1].is_before(&all[i]))
            times[all[i].number() >> 64] = true
        }}
    }}
    print(in_order, times.len())
}}
"#
    );
    for way in ["--release", "--debug"] {
        let out = folder.run(way, &source);
        assert_eq!(String::from_utf8_lossy(&out.stdout), "true 16000\n", "{way}: {}", String::from_utf8_lossy(&out.stderr));
    }
}

/// A `Uuid` can't be the key of a map, and the message says what can.
#[test]
fn the_message_for_a_map_names_the_number() {
    let source = "import { Uuid } from \"std/uuid\"\n\nstruct Users { names: [Uuid: str] }\n\nfn main() {}\n";
    let out = Folder::new("key").run("--release", source);
    let error = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success() && error.contains("`std/uuid.Uuid` cannot be used as a map key"), "{error}");
    assert!(error.contains("`&str`, such as a number that says which `Uuid` it is"), "{error}");
}
