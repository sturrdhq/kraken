//! The processor that a release build is for: `--cpu=native` or `--cpu=<name>`, as `target-cpu` in Rust.
//!
//! Without it, a program only uses what every processor of its kind has, so it runs on all of them. With it, clang can use
//! everything that this one processor has. The results are the same: `-ffp-contract=off` stays, so also a processor that can
//! work out `a * b + c` in one step rounds twice.
//!
//! SQLite, AWS-LC, libdeflate and the C files of the user are built as always. AWS-LC and libdeflate find out what the
//! processor has while they run. In C files of the user, clang would make one step out of `a * b + c`.

use std::os::unix::process::ExitStatusExt;
use std::process::{Command, ExitStatus};

use crate::clang::stopped;
use crate::diagnostics::{Failure, suggest_similar};
use crate::parallel_build;

/// What clang calls the setting for this kind of processor.
const FLAG: &str = if cfg!(target_arch = "x86_64") { "-march" } else { "-mcpu" };

/// The signal for an instruction that the processor doesn't have, on macOS and Linux.
const SIGILL: i32 = 4;

/// The default is for every processor of this kind.
#[derive(Debug, Default)]
pub struct Cpu {
    name: String,
    flags: Vec<String>,
    /// What clang understands by the name. For `native`, that is different on each computer.
    pub(crate) meaning: String,
}

impl Cpu {
    /// The processor that clang calls `name`, or this one for `native`.
    pub fn named(name: &str) -> Result<Self, Failure> {
        let flag = format!("{FLAG}={name}");
        // With `-v`, clang shows the whole setting. There is nothing to compile.
        let args = ["-v", "-fsyntax-only", "-x", "c", "/dev/null", &flag];
        let run = Command::new("clang").env("LC_ALL", "C").args(args).output();
        let output = run.map_err(|err| parallel_build::explain(err.to_string()))?;
        if let Some(why) = stopped("clang", &output) {
            return Err(parallel_build::explain(why));
        }
        let text = String::from_utf8_lossy(&output.stderr);
        // `help` only shows a list.
        if !output.status.success() || name == "help" {
            return Err(unknown(name));
        }
        let mut words = text.split([' ', '\n']).map(|word| word.trim_matches('"'));
        let mut meaning = String::new();
        while let Some(word) = words.next() {
            if matches!(word, "-target-cpu" | "-target-feature" | "-tune-cpu") {
                meaning.push_str(words.next().unwrap_or_default());
                meaning.push(' ');
            }
        }
        Ok(Self { name: name.to_string(), flags: vec![flag], meaning })
    }

    pub(crate) fn flags(&self) -> impl Iterator<Item = &str> {
        self.flags.iter().map(String::as_str)
    }

    /// Why a program for this processor stopped on this computer, if the processor was the reason. The system says nothing
    /// to the user then.
    pub fn why_stopped(&self, status: ExitStatus) -> Option<Failure> {
        let is_other = !self.name.is_empty() && self.name != "native";
        (is_other && status.signal() == Some(SIGILL)).then(|| {
            let message = format!("the processor in this computer can't run a program for `{}`", self.name);
            Failure::new("other-cpu", message).with_help("use `--cpu=native`, or leave `--cpu` out")
        })
    }
}

fn unknown(name: &str) -> Failure {
    if name == "native" {
        let found = Failure::new("unknown-cpu", "clang can't tell which processor this computer has");
        return found.with_help("give its name: `clang --print-supported-cpus` lists all names");
    }
    let known = Command::new("clang").arg("--print-supported-cpus").output();
    let known = known.map(|output| String::from_utf8_lossy(&output.stderr).into_owned()).unwrap_or_default();
    let names = known.lines().filter_map(|line| line.strip_prefix('\t')).map(str::trim);
    let similar = suggest_similar(name, names.chain(["native"]));
    let similar = similar.map(|name| format!("did you mean `{name}`? ")).unwrap_or_default();
    Failure::new("unknown-cpu", format!("clang knows no processor `{name}` for this kind of computer"))
        .with_help(format!("{similar}`native` is the one in this computer, and `clang --print-supported-cpus` lists all names"))
}
