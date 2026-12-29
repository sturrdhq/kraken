//! `kraken doctor`: checks that this computer has everything that Kraken needs, and says what to do if not.

use std::io::{self, IsTerminal, Write};
use std::path::Path;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};
use std::{env, fs, process};

use crate::c_code::{self, CParts};
use crate::cpu::Cpu;
use crate::diagnostics::ColorMode;
use crate::lint::Style;
use crate::modules::{self, Unsaved};
use crate::{VERSION, cache, codegen_c, ir, stdlib, store};

/// The program that is compiled and run, and what it prints.
const PROGRAM: &str = "fn main() {
    let mut total = 0
    for n in [20, 22] { total += n }
    print(f\"Kraken works: {total}\")
}
";
const PRINTS: &str = "Kraken works: 42";

const INSTALL: &str = "
Kraken needs clang to compile native executables. Install it with:
  macOS:          xcode-select --install
  Ubuntu/Debian:  sudo apt install clang
  Fedora:         sudo dnf install clang";

const LINKING: &str = "
Check that clang can link C11 programs on this machine, then run `kraken doctor` again.";

/// Checks everything and prints the results. Returns the exit code: 0 if all is well.
pub fn run() -> i32 {
    let mut report = Report {
        style: ColorMode::Auto.style(io::stdout().is_terminal()),
        problems: 0,
    };
    report.ok(&format!("kraken {VERSION}"));

    let clang = clang_version();
    match &clang {
        Ok(version) => report.ok(&format!("clang: {version}")),
        Err(NoClang { why, .. }) => report.fail(&format!("clang: {why}")),
    }

    match stdlib::module_names().len() {
        0 => report.fail("stdlib: no bundled modules found"),
        1 => report.ok("stdlib: 1 bundled module"),
        n => report.ok(&format!("stdlib: {n} bundled modules")),
    }

    match cache::folder_if_there() {
        None => report.ok("cache: empty"),
        Some(Ok(root)) => {
            report.ok(&format!("cache: {} MB in {}", cache::size(&root).div_ceil(1_000_000), root.display()));
            if let Some(folder) = store::folder_if_there() {
                let (count, size) = store::size(&folder);
                report.ok(&format!("libraries: {count} from git, {} MB in {}", size.div_ceil(1_000_000), folder.display()));
            }
        }
        Some(Err(problem)) => {
            report.fail(&format!("cache: {problem}"));
            say(&cache::help(&problem).map_or(String::new(), |help| format!("\nFor the cache, {help}.")));
        }
    }

    // This one takes a moment, so the results above are already on the screen.
    match clang {
        Err(NoClang { is_missing: true, .. }) => {
            report.skip("smoke test: skipped because clang was not found");
            say(INSTALL);
        }
        Err(_) => {
            report.skip("smoke test: skipped because clang could not run");
            say(INSTALL);
        }
        Ok(_) => match smoke_test() {
            Ok(()) => {
                report.ok("smoke test: compiled and ran a test program");
                // Most programs don't need it, so it isn't a problem.
                if cfg!(target_os = "macos") {
                    match in_a_folder(c_code::try_objective_c) {
                        Ok(()) => report.ok("Objective-C: compiled and ran a `.m` file"),
                        Err(err) => report.skip(&with_details("Objective-C: `.m` files can't be built here", &err)),
                    }
                }
            }
            Err(problem) => {
                report.fail(&format!("smoke test: {problem}"));
                say(LINKING);
            }
        },
    }

    say("");
    match report.problems {
        0 => say("All checks passed. Ready to build and run Kraken programs."),
        1 => say("Doctor found 1 problem."),
        n => say(&format!("Doctor found {n} problems.")),
    }
    i32::from(report.problems > 0)
}

/// Prints a line. The reader may close early, as `head` does, and that is fine.
fn say(text: &str) {
    let _ = writeln!(io::stdout(), "{text}");
}

struct Report {
    style: Style,
    problems: usize,
}

impl Report {
    fn ok(&self, text: &str) {
        say(&format!("{}  {text}", self.style.quiet("  ok")));
    }

    fn skip(&self, text: &str) {
        say(&format!("{}  {text}", self.style.warning("skip")));
    }

    fn fail(&mut self, text: &str) {
        self.problems += 1;
        say(&format!("{}  {text}", self.style.error("fail")));
    }
}

struct NoClang {
    why: String,
    /// False if there is one that doesn't work, such as the one of macOS before its tools are installed.
    is_missing: bool,
}

/// The first line of `clang --version`.
fn clang_version() -> Result<String, NoClang> {
    let broken = |err: &str| NoClang {
        why: format!("could not run clang --version ({err})"),
        is_missing: false,
    };
    let output = match Command::new("clang").arg("--version").output() {
        Ok(output) => output,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return Err(NoClang {
                why: "not found in PATH".to_string(),
                is_missing: true,
            });
        }
        Err(err) => return Err(broken(&err.to_string())),
    };
    if !output.status.success() {
        return Err(broken(&first_line(&output.stderr).unwrap_or_else(|| output.status.to_string())));
    }
    first_line(&output.stdout).ok_or_else(|| broken("it printed nothing"))
}

fn first_line(bytes: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(bytes);
    let line = text.lines().map(str::trim).find(|line| !line.is_empty());
    line.map(str::to_string)
}

/// Compiles a small program and runs it.
fn smoke_test() -> Result<(), String> {
    in_a_folder(compile_and_run)
}

/// Runs something in a folder of its own, which is removed again.
fn in_a_folder(run: fn(&Path) -> Result<(), String>) -> Result<(), String> {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_nanos());
    let folder = env::temp_dir().join(format!("kraken_doctor_{}_{nanos}", process::id()));
    fs::create_dir(&folder).map_err(|err| not_compiled(&cannot_write(&folder, &err)))?;
    let result = run(&folder);
    let _ = fs::remove_dir_all(&folder);
    result
}

fn compile_and_run(folder: &Path) -> Result<(), String> {
    let program = folder.join("main");
    let c_source = translate(&folder.join("main.kr")).map_err(|err| not_compiled(&err))?;
    codegen_c::compile_c(&c_source, &program, true, false, &CParts::default(), &Cpu::default(), None).map_err(|err| not_compiled(&err))?;

    let not_run = |err: &str| with_details("compiled binary failed to run", err);
    let output = Command::new(&program).output().map_err(|err| not_run(&err.to_string()))?;
    if !output.status.success() {
        let said = String::from_utf8_lossy(&output.stderr);
        return Err(not_run(&format!("{}\n{said}", output.status)));
    }
    let got = String::from_utf8_lossy(&output.stdout);
    let got = got.trim_end();
    if got != PRINTS {
        let got = got.escape_debug();
        return Err(format!("unexpected output from test program (expected `{PRINTS}`, got `{got}`)"));
    }
    Ok(())
}

/// Turns the test program into C, in the same way as `kraken build`.
fn translate(path: &Path) -> Result<String, String> {
    fs::write(path, PROGRAM).map_err(|err| cannot_write(path, &err))?;
    let project = modules::load(path, &Unsaved::new())
        .map_err(|err| format!("could not read `{}`: {err}", path.display()))?;
    // Nothing takes the unused functions of the library out here.
    let (program, registry, errors) = project.check_all();
    if let Some(error) = project.errors().chain(&errors).next() {
        return Err(error.message.clone());
    }
    let module = ir::lower(&program, &registry);
    ir::verify(&module).map_err(|errors| errors.join("\n"))?;
    Ok(codegen_c::emit_c(&module, &registry))
}

fn cannot_write(path: &Path, err: &io::Error) -> String {
    format!("could not write `{}`: {err}", path.display())
}

fn not_compiled(err: &str) -> String {
    with_details("failed to compile test program", err)
}

/// `what (first line of err)`, and the other lines of it below, such as all that clang said.
fn with_details(what: &str, err: &str) -> String {
    let mut lines = err.trim().lines();
    let first = lines.next().unwrap_or_default().trim_end_matches(':');
    let rest = lines.filter(|line| !line.trim().is_empty()).map(|line| format!("\n      {line}"));
    format!("{what} ({first}){}", rest.collect::<String>())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_of_one_or_more_lines() {
        assert_eq!(with_details("failed", "exit status: 1\n"), "failed (exit status: 1)");
        assert_eq!(
            with_details("failed", "`clang` failed:\nld: library 'm' not found\n\n  more\n"),
            "failed (`clang` failed)\n      ld: library 'm' not found\n        more"
        );
    }

    #[test]
    fn the_first_line_with_text() {
        assert_eq!(first_line(b"\n  clang version 18.1.3 \nTarget: x\n").as_deref(), Some("clang version 18.1.3"));
        assert_eq!(first_line(b" \n"), None);
    }
}
