//! What the tests about JSON share: a folder with a program in it.

#[path = "../common/limit.rs"]
mod limit;

use std::fmt::Write;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

use limit::InTime;

/// A folder with a program, which is removed in the end.
pub struct Folder(PathBuf);

impl Folder {
    /// Writes files as `name: text` in a new folder.
    pub fn new(files: &[(&str, &str)]) -> Self {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let number = COUNT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("kraken_json_{}_{number}", std::process::id()));
        for (name, text) in files {
            let file = path.join(name);
            fs::create_dir_all(file.parent().expect("a folder")).expect("create a folder");
            fs::write(file, text).expect("write a file");
        }
        Self(path)
    }

    pub fn kraken(&self, args: &[&str]) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_kraken"));
        command.args(args).current_dir(&self.0).output_in_time().expect("kraken runs")
    }

    /// The errors of `kraken check main.kr`, each with its labels and its help behind it.
    pub fn errors(&self) -> Vec<String> {
        let out = self.kraken(&["check", "main.kr"]);
        let text = String::from_utf8(out.stderr).expect("text");
        let mut found: Vec<String> = Vec::new();
        for line in text.lines() {
            if let Some(message) = line.strip_prefix("error: ") {
                found.push(message.to_string());
            } else if let Some(all) = found.last_mut() {
                let marks = line.split_once('|').map_or("", |(_, code)| code.trim_start());
                let label = marks.trim_start_matches(['^', '-']).trim();
                if marks.starts_with(['^', '-']) && !label.is_empty() {
                    write!(all, " | {label}").expect("a string");
                }
                if let Some(help) = line.trim_start().strip_prefix("= help: ") {
                    write!(all, " | help: {help}").expect("a string");
                }
            }
        }
        assert_eq!(out.status.success(), found.is_empty(), "{text}");
        found
    }

    /// What a program prints, and what it writes about a panic.
    pub fn output(&self, how: &str) -> (String, String) {
        let built = self.kraken(&["build", "main.kr", how, "-o", "program"]);
        assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
        let out = Command::new(self.0.join("program")).output_in_time().expect("the program runs");
        let text = |bytes| String::from_utf8(bytes).expect("text");
        (text(out.stdout), text(out.stderr))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
