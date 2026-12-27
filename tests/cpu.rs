//! `--cpu=<name>`, the processor that a release build is for.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::{env, fs, process};

/// A processor that has more than every processor of its kind, among other things one step for `a * b + c`.
const NEWER: &str = if cfg!(target_arch = "x86_64") { "x86-64-v3" } else { "neoverse-v1" };

/// A folder of its own, also for the cache.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path = env::temp_dir().join(format!("kraken_cpu_{name}_{}", process::id()));
        fs::create_dir_all(&path).expect("creates the folder");
        Self(path)
    }

    fn write(&self, name: &str, source: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, source).expect("writes the program");
        path
    }

    fn kraken(&self, args: &[&str], file: &Path) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_kraken"));
        command.args(args).arg(file).env("XDG_CACHE_HOME", self.0.join("cache"));
        command.output().expect("starts kraken")
    }

    /// The program that `kraken build` makes with `args`.
    fn build(&self, args: &[&str], file: &Path) -> Vec<u8> {
        // The same name each time, because it is in the program on macOS.
        let program = self.0.join("program");
        let args = [&["build", "-o", program.to_str().expect("a path in UTF-8")], args].concat();
        let built = self.kraken(&args, file);
        assert!(built.status.success(), "{args:?}: {}", String::from_utf8_lossy(&built.stderr));
        fs::read(&program).expect("reads the program")
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn wrong_names_and_a_debug_build() {
    let folder = Folder::new("names");
    let file = folder.write("main.kr", "fn main() { print(1) }\n");
    let unknown = |name: &str| format!("error: clang knows no processor `{name}` for this kind of computer\n");
    let missing = "error: `--cpu` requires the name of a processor, or `native` for this one\n".to_string();
    for (args, wanted) in [
        (&["--cpu=no-such-thing"][..], unknown("no-such-thing")),
        (&["--cpu", "no-such-thing"], unknown("no-such-thing")),
        (&["--cpu=nativ"], unknown("nativ") + "help: did you mean `native`? "),
        (&["--cpu=help"], unknown("help")),
        (&["--cpu="], missing),
        (&["--cpu=native", "--debug"], "error: `--cpu` only works for a release build\n".to_string()),
    ] {
        for command in ["run", "build"] {
            let output = folder.kraken(&[&[command], args].concat(), &file);
            let errors = String::from_utf8_lossy(&output.stderr);
            assert!(errors.starts_with(&wanted), "{command} {args:?}: {errors}");
            assert_eq!(output.status.code(), Some(1), "{command} {args:?}");
        }
    }
    let output = folder.kraken(&["build", "--cpu=no-such-thing", "--error-format=json"], &file);
    let json = String::from_utf8_lossy(&output.stdout);
    assert!(json.contains(r#""code":"unknown-cpu""#), "{json}");
}

/// Some processors work out `a * b + c` in one step and round once. Kraken rounds twice on all of them, as Rust does.
#[test]
fn numbers_stay_the_same() {
    let folder = Folder::new("numbers");
    let source = "fn fold(xs: &[float], ys: &[float], start: float) -> [float] {
    let mut out: [float] = []
    for i in 0..xs.len() { out.push(xs[i] * ys[i] + start) }
    return out
}

fn main() {
    let mut xs: [float] = []
    let mut ys: [float] = []
    for i in 1..40 {
        xs.push(0.1 * (i as float))
        ys.push(1.0 / (i as float))
    }
    for x in &fold(&xs, &ys, -0.1) { print(x) }
}
";
    let file = folder.write("main.kr", source);
    let numbers = (1..40).map(|i| (0.1 * f64::from(i), 1.0 / f64::from(i)));
    let twice: Vec<f64> = numbers.clone().map(|(x, y)| x * y + -0.1).collect();
    let once: Vec<f64> = numbers.map(|(x, y)| x.mul_add(y, -0.1)).collect();
    assert_ne!(twice, once, "the numbers have to show the difference");
    for args in [&["run"][..], &["run", "--cpu=native"]] {
        let output = folder.kraken(args, &file);
        let text = String::from_utf8_lossy(&output.stdout);
        let found: Vec<f64> = text.lines().map(|line| line.parse().expect("a number")).collect();
        assert_eq!(found, twice, "{args:?} {}", String::from_utf8_lossy(&output.stderr));
    }
}

/// A program in one file, and one that is built in parts, which stay in the cache.
#[test]
fn each_processor_has_parts_of_its_own_in_the_cache() {
    let folder = Folder::new("cache");
    let part = |i: usize| {
        format!(
            "fn sum{i}(xs: &[float]) -> float {{
    let mut out: [float] = []
    for x in xs {{ out.push(x * {i}.5 + 1.0) }}
    return out.len() == 0 ? 0.0 : out[out.len() - 1]
}}
"
        )
    };
    for count in [1, 80] {
        let parts: String = (0..count).map(part).collect();
        let calls: String = (0..count).map(|i| format!("    print(sum{i}(&xs))\n")).collect();
        let file = folder.write("main.kr", &format!("{parts}\nfn main() {{\n    let xs = [1.0, 2.0, 3.0]\n{calls}}}\n"));
        let usual = folder.build(&[], &file);
        let newer = folder.build(&[&format!("--cpu={NEWER}")], &file);
        assert!(usual != newer, "{count} functions: the processor makes no difference");
        assert!(usual == folder.build(&[], &file), "{count} functions: a usual build has parts for another processor");
        assert!(newer == folder.build(&["--release", "--cpu", NEWER], &file), "{count} functions: another program");
    }
}

/// The system only ends such a program, so `kraken run` has to say why.
#[test]
fn a_program_for_another_processor() {
    // For these, clang uses instructions that few computers have. On one that has them, the program just runs.
    let name = if cfg!(target_arch = "x86_64") { "sapphirerapids" } else { "neoverse-v1" };
    let folder = Folder::new("other");
    let source = "fn main() {
    let mut xs: [float] = []
    for i in 0..1000 { xs.push(i as float) }
    let mut ys: [float] = []
    for x in &xs { ys.push(x * 0.5 + 1.0) }
    for i in 0..ys.len() { ys[i] = ys[i] * xs[i] }
    print(ys[999])
}
";
    let file = folder.write("main.kr", source);
    let output = folder.kraken(&["run", &format!("--cpu={name}")], &file);
    if output.status.success() {
        assert_eq!(output.stdout, b"499999.5\n");
    } else {
        let wanted = format!("error: the processor in this computer can't run a program for `{name}`\n");
        let errors = String::from_utf8_lossy(&output.stderr);
        assert!(errors.starts_with(&wanted), "{errors}");
    }
}
