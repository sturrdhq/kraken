//! The parts of a program that are written in C: the C files of the project, and a small C function for each one in
//! an `extern "C"` block.
//!
//! The program itself never includes a C header, because the names in it could be in the way. It calls the small
//! functions, which only exist here. They include the header, so clang compares each declaration with the real one.

mod compare;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::UNIX_EPOCH;
use std::{env, fs, process, thread};

use crate::codegen_c::clang_version_string;
use crate::diagnostics::{Failure, to_json};
use crate::ir::{IrCallee, IrInst, IrModule};
use crate::json::Json;
use crate::lint::{Severity, Style};
use crate::manifest::{self, Manifest};
use crate::modules::Project;
use crate::parallel_build::{Sha256, clang_not_run, explain, not_written};
use crate::span::Diagnostic;
use crate::types::TypeRegistry;
use crate::{cache, ir};

/// The folder with headers that a computer often has, but where clang doesn't look.
const OTHER_FOLDERS: &[&str] = &["/opt/homebrew/include", "/usr/local/include", "/opt/local/include"];

/// What `[c]` in a `kraken.toml` says. The paths start from the current folder.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Settings {
    /// The names of libraries, such as `sqlite3`.
    pub link: Vec<String>,
    /// C files that are built with the program.
    pub sources: Vec<PathBuf>,
    /// Folders with headers.
    pub include: Vec<PathBuf>,
    /// Folders with libraries.
    pub folders: Vec<PathBuf>,
}

/// What the linker needs for the C parts of a program.
#[derive(Debug, Default)]
pub struct CParts {
    objects: Vec<PathBuf>,
    settings: Settings,
    /// The C functions that the program calls, each with its header.
    functions: Vec<(String, String)>,
}

/// Why the C parts of a program can't be built.
pub enum Problem {
    /// Mistakes in declarations.
    InProgram(Vec<Diagnostic>),
    InManifest(manifest::Problem),
    Other(Failure),
}

impl Problem {
    /// The text for the terminal.
    pub fn render(&self, project: &Project, style: &Style) -> String {
        match self {
            Problem::InProgram(mistakes) => {
                mistakes.iter().map(|mistake| project.render_with(mistake, style) + "\n\n").collect()
            }
            Problem::InManifest(problem) => problem.render(style),
            Problem::Other(failure) => failure.render(),
        }
    }

    pub fn to_json(&self, project: &Project) -> Vec<Json> {
        match self {
            Problem::InProgram(mistakes) => {
                mistakes.iter().map(|mistake| to_json(mistake, Severity::Error, None, project)).collect()
            }
            Problem::InManifest(problem) => problem.to_json(),
            Problem::Other(failure) => vec![failure.to_json()],
        }
    }
}

impl From<String> for Problem {
    fn from(message: String) -> Self {
        Problem::Other(explain(message))
    }
}

/// Builds the C parts of a program, or finds them in the cache. For a program without `extern "C"`, there are none.
pub fn build(project: &Project, registry: &TypeRegistry, module: &IrModule, release: bool) -> Result<CParts, Problem> {
    if registry.c_functions.is_empty() && registry.c_structs.is_empty() {
        return Ok(CParts::default());
    }
    let top = &project.files[0].path;
    let settings = match manifest::root_of(top).map(manifest::load) {
        Some(Ok(Manifest { c, .. })) => c,
        Some(Err(problem)) => return Err(Problem::InManifest(problem)),
        None => Settings::default(),
    };

    let used = functions_used(module, registry);
    let files = compare::files(project, registry, &used);
    let functions = files.iter().flat_map(compare::CFile::functions_used).collect();
    let made = in_parallel(&files, |file| file.build(&settings));
    let mut objects = Vec::new();
    let mut mistakes = Vec::new();
    for made in made {
        match made {
            Ok(object) => objects.push(object),
            Err(Problem::InProgram(found)) => mistakes.extend(found),
            Err(other) => return Err(other),
        }
    }
    if !mistakes.is_empty() {
        return Err(Problem::InProgram(mistakes));
    }
    for object in in_parallel(&settings.sources, |source| build_source(source, &settings, release)) {
        objects.push(object?);
    }
    Ok(CParts { objects, settings, functions })
}

/// The full names of the C functions that something calls.
fn functions_used<'a>(module: &'a IrModule, registry: &TypeRegistry) -> HashSet<&'a str> {
    let functions = module.functions.iter().chain(module.tests.iter().map(|test| &test.func));
    let insts = functions.flat_map(|f: &ir::IrFunction| &f.blocks).flat_map(|block| &block.insts);
    insts
        .filter_map(|inst| match inst {
            IrInst::Call { callee: IrCallee::Function(name), .. } => Some(name.as_str()),
            _ => None,
        })
        .filter(|name| registry.c_functions.contains(*name))
        .collect()
}

fn in_parallel<T: Sync, R: Send>(jobs: &[T], run: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let done = Mutex::new(Vec::new());
    let next = AtomicUsize::new(0);
    let work = || {
        while let Some((at, job)) = Some(next.fetch_add(1, Ordering::Relaxed)).and_then(|at| Some((at, jobs.get(at)?))) {
            let result = run(job);
            done.lock().unwrap().push((at, result));
        }
    };
    let workers = thread::available_parallelism().map_or(4, |n| n.get()).min(16).min(jobs.len());
    if workers < 2 {
        work();
    } else {
        thread::scope(|scope| (0..workers).for_each(|_| drop(scope.spawn(work))));
    }
    let mut done = done.into_inner().unwrap();
    done.sort_by_key(|(at, _)| *at);
    done.into_iter().map(|(_, result)| result).collect()
}

/// The flags for every C file, in front of the ones for the file itself.
fn flags(settings: &Settings, own_folder: Option<&Path>) -> Vec<String> {
    let mut flags = vec!["-std=gnu11".to_string()];
    // A function with large arrays must not move past the end of the stack of its task.
    if cfg!(target_os = "linux") {
        flags.push("-fstack-clash-protection".to_string());
    }
    for folder in own_folder.into_iter().chain(settings.include.iter().map(PathBuf::as_path)) {
        let folder = if folder.as_os_str().is_empty() { Path::new(".") } else { folder };
        flags.push(format!("-I{}", folder.display()));
    }
    flags
}

fn build_source(source: &Path, settings: &Settings, release: bool) -> Result<PathBuf, Problem> {
    let mut flags = flags(settings, None);
    let level: &[&str] = if release { &["-O2"] } else { &["-O0", "-g"] };
    flags.extend(level.iter().map(|flag| flag.to_string()));
    let shown = source.display().to_string();
    let object = Object::new(&flags, &shown)?;
    if object.is_there() {
        return Ok(object.path);
    }
    object.make(&flags, source)?.map_err(|errors| {
        let message = format!("could not build the C file `{shown}`:\n{}", errors.trim_end());
        Problem::Other(Failure::new("c-source", message).in_file(&shown))
    })?;
    Ok(object.path)
}

/// A compiled C file in the cache. Next to it is a list of all files that clang read for it, each with its size and
/// time, because a header can change as well.
struct Object {
    path: PathBuf,
    list: PathBuf,
}

impl Object {
    /// `what` is everything that decides what is in it, apart from the flags and the files that clang reads.
    fn new(flags: &[String], what: &str) -> Result<Object, String> {
        let mut key = Sha256::new();
        let here = env::current_dir().unwrap_or_default();
        let parts = [clang_version_string()?, &here.to_string_lossy(), what];
        for part in parts.into_iter().chain(flags.iter().map(String::as_str)) {
            key.update(part.as_bytes());
            key.update(b"\0");
        }
        let key = key.hex_digest();
        let folder = cache::folder()?;
        Ok(Object { path: folder.join(format!("c-{key}.o")), list: folder.join(format!("c-{key}.txt")) })
    }

    fn is_there(&self) -> bool {
        let is_same = |line: &str| {
            let Some((about, path)) = line.split_once(' ') else {
                return false;
            };
            about_file(Path::new(path)).is_some_and(|now| now == about)
        };
        cache::has(&self.path)
            && cache::has(&self.list)
            && fs::read_to_string(&self.list).is_ok_and(|list| list.lines().all(is_same))
    }

    /// Compiles it. The inner error is what clang says about mistakes.
    fn make(&self, flags: &[String], source: &Path) -> Result<Result<(), String>, String> {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let name = format!("tmp_c_{}_{}", process::id(), COUNT.fetch_add(1, Ordering::Relaxed));
        let [object, read] = ["o", "d"].map(|end| self.path.with_file_name(&name).with_extension(end));
        let mut clang = Command::new("clang");
        clang.args(flags).args(["-fno-color-diagnostics", "-MD", "-MF"]).arg(&read);
        let done = clang.arg("-c").arg(source).arg("-o").arg(&object).output().map_err(|err| clang_not_run(&err));
        let clean_up = || [&object, &read].map(|file| drop(fs::remove_file(file)));
        match done {
            Ok(done) if done.status.success() => {}
            Ok(done) => {
                clean_up();
                return Ok(Err(String::from_utf8_lossy(&done.stderr).into_owned()));
            }
            Err(err) => {
                clean_up();
                return Err(err);
            }
        }
        let files = files_read(&fs::read_to_string(&read).unwrap_or_default());
        let about = |file: String| Some(format!("{} {file}\n", about_file(Path::new(&file))?));
        let list: String = files.into_iter().filter(|file| Path::new(file) != source || !is_temporary(source)).filter_map(about).collect();
        let kept = fs::write(&read, list)
            .and_then(|()| fs::rename(&read, &self.list))
            .and_then(|()| fs::rename(&object, &self.path));
        kept.map_err(|err| {
            clean_up();
            not_written(&self.path, &err)
        })?;
        Ok(Ok(()))
    }
}

/// The files with the small functions are only there while clang reads them.
fn is_temporary(source: &Path) -> bool {
    source.starts_with(env::temp_dir())
}

/// The size of a file and when it changed. Nothing if it is gone.
fn about_file(file: &Path) -> Option<String> {
    let about = fs::metadata(file).ok()?;
    let changed = about.modified().ok()?.duration_since(UNIX_EPOCH).unwrap_or_default();
    Some(format!("{}:{}", about.len(), changed.as_nanos()))
}

/// The files in a rule for `make`, such as `x.o: a.c \` with ` b\ c.h` in the next line.
fn files_read(rule: &str) -> Vec<String> {
    let rule = rule.replace("\\\n", " ");
    let files = rule.split_once(": ").map_or("", |(_, files)| files).replace("\\ ", "\0");
    files.split_whitespace().map(|file| file.replace('\0', " ").replace("$$", "$").replace("\\#", "#")).collect()
}

impl CParts {
    /// What to add at the end of the command that links the program.
    pub fn link(&self, command: &mut Command) {
        command.args(&self.objects);
        for folder in &self.settings.folders {
            command.arg("-L").arg(folder);
        }
        command.args(self.settings.link.iter().map(|name| format!("-l{name}")));
    }

    /// The error for a linker that didn't find something of C. Nothing if it is about something else.
    pub fn explain(&self, message: &str) -> Option<Failure> {
        let has = |forms: &[String]| forms.iter().any(|form| message.contains(form));
        let is_missing = |name: &str| {
            has(&[format!("library '{name}' not found"), format!("cannot find -l{name}:"), format!("not found for -l{name}")])
                || message.lines().any(|line| line.ends_with(&format!("-l{name}")) && line.contains("find"))
        };
        if let Some(name) = self.settings.link.iter().find(|name| is_missing(name)) {
            let help = "install it, or add the folder that it is in to `folders` in `[c]` inside `kraken.toml`";
            return Some(Failure::new("c-link", format!("the C library `{name}` wasn't found")).with_help(help));
        }
        let is_undefined = |name: &str| {
            has(&[format!("\"_{name}\", referenced"), format!("`{name}'"), format!("undefined symbol: {name}\n")])
        };
        let missing: Vec<&(String, String)> = self.functions.iter().filter(|(name, _)| is_undefined(name)).collect();
        let (_, header) = missing.first()?;
        let names: Vec<String> = missing.iter().map(|(name, _)| format!("`{name}`")).collect();
        let message = match &names[..] {
            [name] => format!("the code of the C function {name} wasn't found, only its declaration in \"{header}\""),
            _ => format!("the code of these C functions wasn't found, only their declarations: {}", names.join(", ")),
        };
        let help = "add its library to `link`, or its C file to `sources`, in `[c]` inside `kraken.toml`";
        Some(Failure::new("c-link", message).with_help(help))
    }
}

/// The first folder with this header where clang doesn't look by itself.
fn folder_with(header: &str) -> Option<PathBuf> {
    let packages = fs::read_dir("/opt/homebrew/opt").into_iter().flatten().flatten().map(|entry| entry.path().join("include"));
    let folders = OTHER_FOLDERS.iter().map(PathBuf::from).chain(packages);
    let mut found: Vec<PathBuf> = folders.filter(|folder| folder.join(header).is_file()).collect();
    found.sort_by_key(|folder| !OTHER_FOLDERS.iter().any(|known| Path::new(known) == folder));
    found.into_iter().next()
}

/// A file with this text for clang, which goes away with this value.
struct Temporary(PathBuf);

impl Temporary {
    fn new(text: &str) -> Result<Temporary, String> {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let path = env::temp_dir().join(format!("kraken_c_{}_{count}.c", process::id()));
        fs::write(&path, text).map_err(|err| not_written(&path, &err))?;
        Ok(Temporary(path))
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rule_for_make_gives_the_files() {
        let rule = "tmp_c_1.o: /tmp/a.c \\\n  my\\ folder/b.h /usr/include/zlib.h \\\n  x$$y.h\n";
        assert_eq!(files_read(rule), ["/tmp/a.c", "my folder/b.h", "/usr/include/zlib.h", "x$y.h"]);
        assert!(files_read("").is_empty());
    }
}
