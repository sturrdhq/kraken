//! Programs that are nested very deeply.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A folder for one test, which is removed at the end.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Folder {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let path = env::temp_dir().join(format!("kraken_cli_json_{}_{count}", std::process::id()));
        fs::create_dir_all(&path).expect("creates the folder");
        Folder(path)
    }

    fn with(files: &[(&str, &str)]) -> Folder {
        let folder = Folder::new();
        for (name, text) in files {
            let path = folder.0.join(name);
            fs::create_dir_all(path.parent().expect("has a parent")).expect("creates the folder");
            fs::write(path, text).expect("writes the file");
        }
        folder
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Said {
    code: Option<i32>,
    out: String,
    err: String,
}

fn said(command: &mut Command) -> Said {
    let output = command.output().expect("starts kraken");
    let text = |bytes| String::from_utf8(bytes).expect("is UTF-8");
    Said {
        code: output.status.code(),
        out: text(output.stdout),
        err: text(output.stderr),
    }
}

fn kraken(folder: &Path, args: &[&str]) -> Said {
    let mut command = Command::new(env!("CARGO_BIN_EXE_kraken"));
    said(command.args(args).current_dir(folder))
}

/// A sum is as deep as it is long, because each `+` has everything before it inside.
#[test]
fn a_sum_of_3000_parts() {
    let sum = vec!["x"; 3000].join(" + ");
    let folder = Folder::with(&[("main.kr", &format!("fn main() {{\n    let x = 1\n    print({sum})\n}}\n"))]);
    let run = |args: &[&str]| {
        let said = kraken(&folder.0, args);
        assert_eq!(said.code, Some(0), "{args:?}: {}", said.err);
        said.out
    };
    assert_eq!(run(&["check", "main.kr"]), "ok: main.kr (0 structs, 0 enums, 1 functions)\n");
    assert_eq!(run(&["lint", "main.kr"]), "1 file checked, no problems\n");
    assert_eq!(run(&["run", "main.kr"]), "3000\n");
    for command in ["ast", "ir", "emit-c", "fmt"] {
        assert!(!run(&[command, "main.kr"]).is_empty());
    }
    assert_eq!(run(&["check", "main.kr"]), "ok: main.kr (0 structs, 0 enums, 1 functions)\n");
}
