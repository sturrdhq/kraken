//! Clang may read everything that a `&` points to as long as the function runs (`static 1`, see `param` in src/codegen_c.rs). So
//! nothing that a program frees in that time may be read too early.

mod common;

use std::path::PathBuf;
use std::process::{Command, Output};
use std::{env, fs, process};

use common::limit::InTime;
use common::text;

/// The C compiler with the settings of a release build. With `-fno-inline`, every function keeps its parameters.
const CLANG: [&str; 11] = [
    "-std=c11",
    "-fwrapv",
    "-fexceptions",
    "-w",
    "-O3",
    "-fno-inline",
    "-mllvm",
    "-unroll-threshold=600",
    "-mllvm",
    "-unroll-full-max-count=16",
    "-DKR_PLAIN_MALLOC",
];

const MANIFEST: &str = "[package]
name = \"gives\"
version = \"0.1.0\"

[c]
sources = [\"c/gives.c\"]
include = [\"c\"]
";

/// A folder that is removed at the end.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str, files: &[(&str, &str)]) -> Self {
        let folder = Self(env::temp_dir().join(format!("kraken_early_reads_{name}_{}", process::id())));
        for (path, text) in files {
            let path = folder.0.join(path);
            fs::create_dir_all(path.parent().expect("a folder")).expect("a new folder");
            fs::write(path, text).expect("a new file");
        }
        folder
    }

    fn run(&self, command: &mut Command) -> Output {
        command.current_dir(&self.0).output_in_time().expect("it starts")
    }

    fn kraken(&self, args: &[&str]) -> String {
        let out = self.run(Command::new(env!("CARGO_BIN_EXE_kraken")).args(args));
        assert!(out.status.success(), "{args:?}: {}", text(&out.stderr));
        text(&out.stdout)
    }

    /// Runs `code` where every freed block is locked: the exit code, if it wasn't ended by a signal, and what it printed.
    fn run_fenced(&self, code: &str) -> (Option<i32>, String) {
        fs::write(self.0.join("main.c"), code).expect("the C code");
        let files = ["-include", "fence.h", "main.c", "-lm", "-pthread", "-o", "main"];
        let built = self.run(Command::new("clang").args(CLANG).args(files));
        assert!(built.status.success(), "{}", text(&built.stderr));
        let ran = self.run(&mut Command::new(self.0.join("main")));
        (ran.status.code(), text(&ran.stdout))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const FENCE: (&str, &str) = ("fence.h", include_str!("early_reads/fence.h"));

#[test]
fn a_freed_value_is_not_read_early() {
    let folder = Folder::new("freed", &[FENCE, ("main.kr", include_str!("early_reads/main.kr"))]);
    let code = folder.kraken(&["emit-c", "main.kr"]);
    assert!(code.contains("kr_fn_cut(KrS_Node v0[restrict static 1], bool v1)"));
    assert!(code.contains("kr_fn_with_other_owner(KrS_Room const v0[static 1], "));
    // The panic in there is caught, but the exit code still tells about it.
    let want = "1\n3 -1 3\n0 0\n3\n5\ncloses 10\n10\n1\ncloses 4\ntrue\ncloses 6\ncloses 2\n";
    assert_eq!(folder.run_fenced(&code), (Some(1), want.to_string()));
}

/// Without this, the test above could be right only because the fence sees nothing. The read is in a loop, because clang
/// moves it in front of the loop for every processor. Without the loop, it keeps the branch for x86-64.
#[test]
fn the_fence_finds_an_early_read() {
    let program = |promise: &str| {
        format!(
            "#include <stdio.h>
struct pair {{ long a, b; }};
static long frees(struct pair const v[{promise}], int const* all, int count) {{
    long sum = 7;
    free((void*)v);
    for (int i = 0; i < count; i++) {{ if (all[i] > 5) sum += v->b; }}
    return sum;
}}
int main(int argc, char** argv) {{
    (void)argv;
    struct pair* one = malloc(sizeof *one);
    one->a = 1, one->b = 2;
    printf(\"%ld\\n\", frees(one, &argc, argc));
}}
"
        )
    };
    let folder = Folder::new("fence", &[FENCE]);
    assert_eq!(folder.run_fenced(&program("")), (Some(0), "7\n".to_string()));
    assert_eq!(folder.run_fenced(&program("static 1")), (None, String::new()));
}

#[test]
fn c_can_free_what_it_gave_during_the_call() {
    let files = [
        ("kraken.toml", MANIFEST),
        ("c/gives.h", include_str!("early_reads/c/gives.h")),
        ("c/gives.c", include_str!("early_reads/c/gives.c")),
        ("src/main.kr", include_str!("early_reads/gives.kr")),
    ];
    let folder = Folder::new("gives", &files);
    for mode in ["--debug", "--release"] {
        assert_eq!(folder.kraken(&["run", mode]), "1\n2\n3\n4\n5\n", "{mode}");
    }
}
