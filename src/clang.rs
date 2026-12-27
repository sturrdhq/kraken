//! Starts clang.
//!
//! On macOS, `/usr/bin/clang` is only a small program that looks for the real clang and its headers. That takes longer
//! than the start of clang itself, and it happens again for each file. So if nothing special is set, this does the same
//! once, and then starts the real one.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

/// A command that runs `clang`.
pub fn clang() -> Command {
    static REAL: OnceLock<Option<Real>> = OnceLock::new();
    match REAL.get_or_init(Real::find) {
        Some(real) => real.command(),
        None => Command::new("clang"),
    }
}

/// The clang that belongs to the developer tools of the Mac, and its headers.
struct Real {
    program: PathBuf,
    headers: PathBuf,
}

/// `/usr/bin/clang` reads the first three and sets the others.
const SPECIAL: [&str; 5] = ["DEVELOPER_DIR", "TOOLCHAINS", "SDKROOT", "CPATH", "LIBRARY_PATH"];

impl Real {
    fn find() -> Option<Self> {
        if !cfg!(target_os = "macos") || SPECIAL.iter().any(|name| std::env::var_os(name).is_some()) {
            return None;
        }
        let path = std::env::var_os("PATH")?;
        let first = std::env::split_paths(&path).map(|folder| folder.join("clang")).find(|file| file.is_file())?;
        if first != Path::new("/usr/bin/clang") {
            return None;
        }
        // The tools that `xcode-select` chose: those of Xcode, or the smaller ones for the command line.
        let tools = std::fs::read_link("/var/db/xcode_select_link").ok()?;
        [("Toolchains/XcodeDefault.xctoolchain/usr/bin/clang", "Platforms/MacOSX.platform/Developer/SDKs/MacOSX.sdk"),
            ("usr/bin/clang", "SDKs/MacOSX.sdk")]
        .into_iter()
        .map(|(program, headers)| Self { program: tools.join(program), headers: tools.join(headers) })
        .find(|real| real.program.is_file() && real.headers.is_dir())
    }

    fn command(&self) -> Command {
        let mut command = Command::new(&self.program);
        command.env("SDKROOT", &self.headers);
        command.env("CPATH", "/usr/local/include").env("LIBRARY_PATH", "/usr/local/lib");
        command
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// If this fails after an update of macOS, the real clang needs something else now.
    #[test]
    fn the_real_clang_does_the_same() {
        let Some(real) = Real::find() else { return };
        let commands = |mut clang: Command| {
            let out = clang.args(["-###", "-O3", "a.c", "b.o", "-o", "program", "-lm"]).output().unwrap();
            let text = String::from_utf8(out.stderr).unwrap();
            // The names of files between two steps are random.
            let words = text.split_whitespace().filter(|word| !word.contains("/T/a-"));
            words.map(str::to_string).collect::<Vec<_>>()
        };
        let wanted = commands(Command::new("/usr/bin/clang"));
        assert!(wanted.len() > 20, "{wanted:?}");
        assert_eq!(commands(real.command()), wanted);
    }
}
