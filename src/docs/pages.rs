//! `kraken docs --html`: the pages about a library, on the computer of its author.
//!
//! The library `std/docs` makes them, which the website uses too. So this builds a small Kraken program once for each version
//! of Kraken, and gives it what `kraken docs --json` says.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::package;
use crate::cache;
use crate::diagnostics::why_unreadable;
use crate::libraries;
use crate::manifest::{self, Manifest, Problem};
use crate::sha256::Sha256;
use crate::stdlib;
use crate::store::NewFolder;

/// Takes a file with the JSON and a folder that is there.
const PROGRAM: &str = "import package_pages from \"std/docs\"
import \"std/fs\"
import \"std/os\"

fn main() fails str {
    let args = os.args()
    let json = try fs.read_file(&args[1])
    for name, html in try package_pages(&json) {
        try fs.write_file(f\"{args[2]}/{name}\", html)
    }
}
";

/// Writes all pages and gives the path of the first one.
pub fn write(project: &Manifest) -> Result<PathBuf, Problem> {
    let json = package::in_folder(project)?;
    let toml = project.root.join(manifest::FILE);
    let wrong = |why: String| libraries::problem("library-files", &toml, why);
    let io = |what: &'static str| {
        let toml = &toml;
        move |err: std::io::Error| libraries::problem("library-files", toml, format!("could not {what}: {}", why_unreadable(&err)))
    };
    let program = program().map_err(wrong)?;
    let target = project.root.join("target");
    // Otherwise the folder `docs` where it leads would be replaced, with everything in it.
    for path in [target.clone(), target.join("docs")] {
        if fs::symlink_metadata(&path).is_ok_and(|about| about.is_symlink()) {
            return Err(wrong(format!("`{}` is a link. The pages only replace a folder inside of the library, so remove the link first", path.display())));
        }
    }
    fs::create_dir_all(&target).map_err(io("make the folder `target`"))?;
    // A page of a module that is gone doesn't stay.
    let new = NewFolder(target.join(format!("docs-{}", std::process::id())));
    fs::create_dir(&new.0).map_err(io("make a folder in `target`"))?;
    let input = new.0.join("json");
    fs::write(&input, json).map_err(io("write into `target`"))?;
    let said = Command::new(&program).arg(&input).arg(&new.0).output().map_err(io("start the program that makes the pages"))?;
    if !said.status.success() {
        let why = String::from_utf8_lossy(&said.stderr);
        return Err(wrong(format!("could not make the pages: {}", why.trim().trim_start_matches("error: "))));
    }
    fs::remove_file(&input).map_err(io("write into `target`"))?;
    let docs = target.join("docs");
    if docs.exists() {
        fs::remove_dir_all(&docs).map_err(io("replace `target/docs`"))?;
    }
    fs::rename(&new.0, &docs).map_err(io("write `target/docs`"))?;
    Ok(docs.join("index.html"))
}

/// The program, from the cache or new.
fn program() -> Result<PathBuf, String> {
    let mut key = Sha256::new();
    for text in [env!("CARGO_PKG_VERSION"), PROGRAM] {
        key.update(text.as_bytes());
    }
    for module in stdlib::module_names() {
        stdlib::files(module).for_each(|(_, text)| key.update(text.as_bytes()));
    }
    let program = cache::folder()?.join(format!("docs-{}", key.hex_digest()));
    if cache::has(&program) {
        return Ok(program);
    }
    eprintln!("building the program that makes the pages (once for each version of Kraken)");
    let source = program.with_extension(format!("{}.kr", std::process::id()));
    let new = program.with_extension(std::process::id().to_string());
    let unwritable = |path: &Path| {
        let path = path.display().to_string();
        move |err: std::io::Error| format!("could not write `{path}`: {}", why_unreadable(&err))
    };
    fs::write(&source, PROGRAM).map_err(unwritable(&source))?;
    let kraken = env::current_exe().map_err(|err| format!("could not find Kraken itself: {err}"))?;
    let built = Command::new(kraken).arg("build").arg(&source).arg("-o").arg(&new).output();
    let _ = fs::remove_file(&source);
    match built {
        Ok(built) if built.status.success() => fs::rename(&new, &program).map_err(unwritable(&program))?,
        Ok(built) => return Err(format!("could not build the program that makes the pages:\n{}", String::from_utf8_lossy(&built.stderr).trim())),
        Err(err) => return Err(format!("could not start Kraken: {}", why_unreadable(&err))),
    }
    cache::wrote(&program);
    Ok(program)
}
