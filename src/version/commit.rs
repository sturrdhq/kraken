//! The commit that a compiler is built from.

use std::path::Path;
use std::process::{Command, Stdio};

/// Everything that a compiler is made of. A commit that changes only other files, such as tests, gives the same one.
const PARTS: [&str; 5] = ["src", "stdlib", "Cargo.toml", "Cargo.lock", "build.rs"];

/// The last commit that changed the compiler in `folder`, and its date: `d9cdaff0, 2026-12-27`. With changes that are in
/// no commit yet, it is `d9cdaff0 with changes, 2026-12-27`.
///
/// None without git, and if the source isn't a git folder of its own, such as a copy inside of another project.
pub fn of(folder: &Path) -> Option<String> {
    if !folder.join(".git").exists() {
        return None;
    }
    let last = ["log", "-1", "--first-parent", "--no-show-signature", "--abbrev=8", "--date=short", "--format=%h %cd"];
    let last = git(folder, &last)?;
    let (commit, date) = last.trim().split_once(' ')?;
    let is_changed = !git(folder, &["status", "--porcelain", "--untracked-files=normal"])?.is_empty();
    Some(format!("{commit}{}, {date}", if is_changed { " with changes" } else { "" }))
}

/// What git says about the parts of the compiler.
fn git(folder: &Path, args: &[&str]) -> Option<String> {
    let mut command = Command::new("git");
    // Without this, `git status` can hold up another git command in the same folder, and start a program that stays.
    command.args(["--no-optional-locks", "-c", "core.fsmonitor=false"]);
    command.current_dir(folder).args(args).arg("--").args(PARTS);
    // Git sets these for its hooks, and then they count more than the folder.
    for name in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"] {
        command.env_remove(name);
    }
    let said = command.stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    said.status.success().then(|| String::from_utf8(said.stdout).ok())?
}
