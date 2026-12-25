//! `kraken new`: makes the folder and the first files of a new project.

use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};

const USAGE: &str = "usage: kraken new <name>";

/// `kraken build` makes the first, and `kraken build src/main.kr` the second. `--debug` adds the last on macOS.
const IGNORED: &str = "/target/
/main
*.dSYM/
";

/// Makes a project in the current folder and says what to do next. Returns the exit code.
pub fn run(args: &[String]) -> i32 {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        say(USAGE);
        return 0;
    }
    let option = args.iter().find(|arg| arg.starts_with('-'));
    let result = match (option, args) {
        (Some(option), _) => Err(format!("error: unknown option `{option}`\n{USAGE}")),
        (None, [name]) => create(name).map(|()| name).map_err(|err| format!("error: {err}")),
        (None, []) => Err(USAGE.to_string()),
        (None, _) => Err(format!("error: expected a single project name\n{USAGE}")),
    };
    match result {
        Ok(name) => {
            say(&next_steps(name));
            0
        }
        Err(message) => {
            eprintln!("{message}");
            1
        }
    }
}

/// Prints a line. The reader may close early, as `head` does, and that is fine.
fn say(text: &str) {
    let _ = writeln!(io::stdout(), "{text}");
}

fn next_steps(name: &str) -> String {
    format!(
        "Created Kraken project `{name}`

  {name}/kraken.toml
  {name}/src/main.kr
  {name}/.gitignore

Next steps:
  cd {name}
  kraken run"
    )
}

fn manifest(name: &str) -> String {
    format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2026\"\n\n[dependencies]\n")
}

fn program(name: &str) -> String {
    format!("fn main() {{\n    print(\"Hello from {name}\")\n}}\n")
}

/// A good name can't be a path, and needs no quotes in a shell, in TOML or in Kraken. `what` is the kind of
/// name for the message, such as `project`.
pub fn check_name(name: &str, what: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err(format!("{what} name cannot be empty"));
    }
    if name.contains(['/', '\\']) || name == "." || name == ".." {
        return Err(format!("invalid {what} name `{name}`: must be a single name, not a path"));
    }
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        return Err(format!(
            "invalid {what} name `{name}`: use only ASCII letters, digits, `_`, and `-`"
        ));
    }
    Ok(())
}

/// Makes the project. If that fails, nothing of it stays.
fn create(name: &str) -> Result<(), String> {
    check_name(name, "project")?;
    let mut made = Vec::new();
    let result = write_all(Path::new(name), name, &mut made);
    if result.is_err() {
        // A folder is only removed if it is empty, so nobody else's files can get lost.
        for path in made.iter().rev() {
            let _ = fs::remove_file(path).or_else(|_| fs::remove_dir(path));
        }
    }
    result
}

/// Adds everything that it makes to `made`.
fn write_all(folder: &Path, name: &str, made: &mut Vec<PathBuf>) -> Result<(), String> {
    match fs::create_dir(folder) {
        Ok(()) => made.push(folder.to_path_buf()),
        Err(err) if err.kind() == ErrorKind::AlreadyExists => check_empty(folder)?,
        Err(err) => return Err(not_created(folder, &err)),
    }
    let src = folder.join("src");
    fs::create_dir(&src).map_err(|err| not_created(&src, &err))?;
    made.push(src.clone());

    for (path, text) in [
        (folder.join("kraken.toml"), manifest(name)),
        (folder.join(".gitignore"), IGNORED.to_string()),
        (src.join("main.kr"), program(name)),
    ] {
        // This never replaces a file.
        let file = OpenOptions::new().write(true).create_new(true).open(&path);
        let mut file = file.map_err(|err| not_created(&path, &err))?;
        made.push(path.clone());
        file.write_all(text.as_bytes()).map_err(|err| not_created(&path, &err))?;
    }
    Ok(())
}

fn check_empty(folder: &Path) -> Result<(), String> {
    if !folder.is_dir() {
        return Err(format!("`{}` already exists and is a file, not a folder", folder.display()));
    }
    let mut entries = fs::read_dir(folder).map_err(|err| not_created(folder, &err))?;
    match entries.next() {
        None => Ok(()),
        Some(_) => Err(format!(
            "folder `{}` already exists and is not empty\nChoose a different project name, or remove the existing files first.",
            folder.display()
        )),
    }
}

fn not_created(path: &Path, err: &io::Error) -> String {
    format!("could not create `{}`: {err}", path.display())
}
