//! Every example program must work, not only pass `kraken check`: the ones in the repository, and every program in the
//! docs that `kraken check` accepts.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const REPO: &str = env!("CARGO_MANIFEST_DIR");

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> TempDir {
        let path =
            std::env::temp_dir().join(format!("kraken_examples_{name}_{}", std::process::id()));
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

fn kraken(args: &[&Path]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_kraken"));
    command.args(args).output().unwrap()
}

/// The errors in the C code for this program. It doesn't make a program from it, so it is fast.
fn errors_in_c(file: &Path) -> String {
    let c = kraken(&[Path::new("emit-c"), file]);
    if !c.status.success() {
        return format!(
            "{}:\n{}\n",
            file.display(),
            String::from_utf8_lossy(&c.stderr)
        );
    }
    let mut clang = Command::new("clang")
        .args([
            "-std=c11",
            "-fwrapv",
            "-fexceptions",
            "-Wall",
            "-Wextra",
            "-Werror",
            "-fsyntax-only",
            "-x",
            "c",
            "-",
        ])
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    clang.stdin.take().unwrap().write_all(&c.stdout).unwrap();
    let out = clang.wait_with_output().unwrap();
    if out.status.success() {
        return String::new();
    }
    format!(
        "{}:\n{}\n",
        file.display(),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn files_in(folder: &str, ending: &str) -> Vec<PathBuf> {
    let files = fs::read_dir(Path::new(REPO).join(folder)).unwrap();
    let files = files.map(|file| file.unwrap().path());
    let mut files: Vec<PathBuf> = files
        .filter(|path| path.to_string_lossy().ends_with(ending))
        .collect();
    files.sort();
    files
}

#[test]
fn the_examples_run() {
    let dir = TempDir::new("files");
    let files = [
        files_in("examples", ".kr"),
        files_in("site/examples", ".kr"),
    ]
    .concat();
    assert!(files.len() > 5);
    let program = dir.0.join("program");
    for file in &files {
        // It shows an error of the compiler.
        if file.ends_with("site/examples/moved.kr") {
            continue;
        }
        let name = file.display();
        let out = kraken(&[Path::new("build"), file, Path::new("-o"), &program]);
        assert!(
            out.status.success(),
            "{name}:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let out = Command::new(&program).current_dir(&dir.0).output().unwrap();
        assert!(
            out.status.success() && !out.stdout.is_empty(),
            "{name}: {out:?}"
        );
    }
    assert_eq!(
        errors_in_c(&Path::new(REPO).join("docker/sandbox/libraries.kr")),
        ""
    );
}

/// The blocks of code in a page that are marked as Kraken: the line that each starts at, and its text.
fn blocks(page: &str) -> Vec<(usize, String)> {
    let mut all = Vec::new();
    let mut lines = page.lines().enumerate();
    while let Some((number, line)) = lines.next() {
        let Some(language) = line.strip_prefix("```") else {
            continue;
        };
        let code: Vec<&str> = lines
            .by_ref()
            .map(|(_, line)| line)
            .take_while(|line| *line != "```")
            .collect();
        if language.trim() == "kraken" {
            all.push((number + 2, code.join("\n") + "\n"));
        }
    }
    all
}

#[test]
fn programs_in_the_docs_compile() {
    let dir = TempDir::new("docs");
    let mut files = Vec::new();
    for page in files_in("docs", ".md") {
        let name = page.file_stem().unwrap().to_string_lossy().into_owned();
        for (line, mut code) in blocks(&fs::read_to_string(&page).unwrap()) {
            if !code.contains("fn main(") {
                code += "\nfn main() {}\n";
            }
            let file = dir.0.join(format!("{name}_line_{line}.kr"));
            fs::write(&file, code).unwrap();
            files.push(file);
        }
    }
    let built_and_problems = std::thread::scope(|s| {
        let parts = files.chunks(files.len().div_ceil(3)).map(|part| {
            s.spawn(move || {
                let (mut built, mut problems) = (0, String::new());
                for file in part {
                    // Some only show an error, or a part of a program.
                    if kraken(&[Path::new("check"), file]).status.success() {
                        built += 1;
                        problems += &errors_in_c(file);
                    }
                }
                (built, problems)
            })
        });
        let parts: Vec<_> = parts.collect();
        parts
            .into_iter()
            .map(|part| part.join().unwrap())
            .collect::<Vec<_>>()
    });
    let problems: String = built_and_problems
        .iter()
        .map(|(_, problems)| problems.as_str())
        .collect();
    assert!(problems.is_empty(), "{problems}");
    let built: usize = built_and_problems.iter().map(|(built, _)| built).sum();
    assert!(built > 80, "only {built} of {} programs", files.len());
}
