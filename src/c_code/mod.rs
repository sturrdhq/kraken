//! The parts of a program that are written in C: the C files of the project, and a small C function for each one in
//! an `extern "C"` block.
//!
//! The program itself never includes a C header, because the names in it could be in the way. It calls the small
//! functions, which only exist here. They include the header, so clang compares each declaration with the real one.
//! A function that takes or gives a struct is called by its name instead, if clang says that this is the same. Its small
//! function is then only there for the comparison, see `TypeRegistry::calls_itself`.

mod ask;
mod callbacks;
mod compare;
mod layouts;
mod private;
mod unions;

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use std::{env, fs, iter, process, thread};

use crate::codegen_c::clang_version_string;
use crate::diagnostics::{Failure, to_json};
use crate::ir::{IrCallee, IrInst, IrModule};
use crate::json::Json;
use crate::libraries::Library;
use crate::lint::{Severity, Style};
use crate::manifest::{self, Manifest};
use crate::modules::Project;
use crate::parallel_build::{APART, clang_not_run, explain, not_written};
use crate::sha256::Sha256;
use crate::span::Diagnostic;
use crate::types::TypeRegistry;
use crate::{cache, clang, ir};

pub use ask::ask;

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
    /// The names of frameworks, such as `Cocoa`.
    pub frameworks: Vec<String>,
    /// The packages of Homebrew, and of Debian and Ubuntu, that have the libraries in `link`.
    pub brew: Vec<String>,
    pub apt: Vec<String>,
    /// The error for each part that only a Mac can build.
    pub only_on_a_mac: Vec<Diagnostic>,
    /// Every entry that brings C code into the program, and where it is, for `kraken reach`: `the library sqlite3` and
    /// `kraken.toml:7:9`.
    pub entries: Vec<(String, String)>,
    /// Whether they are those of a library. All of its headers are in `include` then, and never next to a `.kr` file.
    pub is_library: bool,
    /// Whether the `kraken.toml` of a library has `folders` that don't count here, because they are only for its own tests and
    /// examples.
    pub has_own_folders: bool,
    /// All files in the folders with the C code of a library, as they were checked. None as long as nobody has looked.
    pub files: Option<BTreeSet<PathBuf>>,
}

/// For every Objective-C file. With modules, clang writes into the object file which frameworks it uses, and the
/// linker takes them from there. So they don't have to be in `frameworks`.
const OBJECTIVE_C: &[&str] = &["-fobjc-arc", "-fmodules"];

/// For the linker. It has what clang calls for `@autoreleasepool` and for each object, also without a framework.
const LINK_OBJECTIVE_C: &str = "-lobjc";

pub fn is_objective_c(source: &Path) -> bool {
    source.extension().is_some_and(|end| end == "m")
}

impl Settings {
    /// How to get the C libraries in `link`, or the headers that belong to them.
    fn how_to_install(&self) -> Option<String> {
        if cfg!(target_os = "macos") {
            return (!self.brew.is_empty()).then(|| format!("install it: `brew install {}`", self.brew.join(" ")));
        }
        (!self.apt.is_empty()).then(|| format!("install it. On Debian and Ubuntu: `sudo apt install {}`", self.apt.join(" ")))
    }

    /// The folders of its packages from Homebrew with this name, `include` or `lib`. Clang doesn't look there by itself on
    /// a Mac with ARM, and for some packages on no Mac.
    fn in_homebrew(&self, folder: &str) -> Vec<PathBuf> {
        let tops = if cfg!(target_os = "macos") { &HOMEBREW[..] } else { &[] };
        let of = |package: &String| tops.iter().map(|top| Path::new(top).join(package).join(folder)).find(|folder| folder.is_dir());
        self.brew.iter().filter_map(of).collect()
    }
}

/// Where Homebrew has a folder for each package, with ARM and with Intel.
const HOMEBREW: [&str; 2] = ["/opt/homebrew/opt", "/usr/local/opt"];

/// The settings for each part of a program.
struct AllSettings {
    /// Those of the project.
    own: Settings,
    /// Those of each library in `Project::libraries`.
    libraries: Vec<Settings>,
}

impl AllSettings {
    fn of(project: &Project) -> Result<AllSettings, Problem> {
        let own = settings_of(project)?;
        let is_used = |library: usize| project.files.iter().any(|file| project.modules[file.module].library == Some(library));
        let mut libraries = Vec::new();
        for (at, library) in project.libraries.iter().enumerate() {
            let mut c = library.c.clone();
            if !cfg!(target_os = "macos") && !c.only_on_a_mac.is_empty() && is_used(at) {
                return Err(Problem::InManifest(manifest::only_on_a_mac(library.folder.clone(), c.only_on_a_mac)));
            }
            // Somebody can have a C library in a folder that its author doesn't know.
            c.include.extend(own.include.iter().filter(|folder| !library.c.include.contains(folder)).cloned());
            libraries.push(c);
        }
        Ok(AllSettings { own, libraries })
    }

    /// `library` is the place in `Project::libraries`, or none for the project itself.
    fn part(&self, library: Option<usize>) -> &Settings {
        library.map_or(&self.own, |library| &self.libraries[library])
    }
}

/// What the linker needs for the C parts of a program.
#[derive(Debug, Default)]
pub struct CParts {
    /// The small functions.
    objects: Vec<PathBuf>,
    sources: Vec<Source>,
    /// What the linker gets. First comes what the project names, and then each library.
    link: Vec<Link>,
    /// The C functions that the program calls, each with its header.
    functions: Vec<(String, String)>,
    /// What only the C files of a library have, each with the name of that library.
    of_libraries: HashMap<String, String>,
}

/// A C file of the project or of a library.
#[derive(Debug)]
struct Source {
    object: PathBuf,
    /// Its path in a message.
    shown: String,
    is_objective_c: bool,
}

/// What one part of a program needs from the system.
#[derive(Debug)]
struct Link {
    /// The name of the library, or none for the project itself.
    library: Option<String>,
    /// Whether the program is a test or an example of this library, so both have the same `kraken.toml`.
    is_own: bool,
    settings: Settings,
}

/// The files that clang has read, each with its size and times. Nothing for one that changed while clang was reading.
type FilesRead = Vec<(String, Option<String>)>;

/// Where the answers of clang come from, see [`ask`]. The small C functions have to come from the same headers.
#[derive(Debug, Default, Clone)]
pub struct Answered {
    read: FilesRead,
    /// Their lists in the cache.
    lists: Vec<PathBuf>,
}

impl Answered {
    /// After this, the next build asks clang again.
    fn forget(&self) {
        self.lists.iter().for_each(|list| drop(fs::remove_file(list)));
    }

    /// A file that was not the same for the answers and for all objects.
    fn changed<'a>(&'a self, objects: &'a [Kept]) -> Option<&'a str> {
        if self.read.is_empty() {
            return None;
        }
        let mut known = HashMap::new();
        let mut all = self.read.iter().chain(objects.iter().flat_map(|object| &object.read));
        let is_other = |(file, about): &&'a (String, Option<String>)| {
            known.insert(file, about).is_some_and(|before| before != about || about.is_none())
        };
        all.find(is_other).map(|(file, _)| file.as_str())
    }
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

/// Builds the C parts of a program, or finds them in the cache. Without `extern "C"`, these are only the files that
/// `kraken.toml` names for the program of the project, because they can also do something by themselves.
/// `module` gets the names for the linker of what it calls.
pub fn build(project: &Project, registry: &TypeRegistry, module: &mut IrModule, release: bool) -> Result<CParts, Problem> {
    let calls_c = !registry.c_functions.is_empty() || !registry.c_structs.is_empty();
    if !calls_c && !is_own_program(project) {
        return Ok(CParts::default());
    }
    let all = AllSettings::of(project)?;
    if !calls_c && all.own.sources.is_empty() {
        return Ok(CParts::default());
    }
    let used = functions_used(module, registry);
    let mut files = compare::files(project, registry, &used);
    files.retain(compare::CFile::has_object);
    let functions = files.iter().flat_map(compare::CFile::functions_used).collect();
    let answered = &registry.c_answered;
    let made = in_parallel(&files, |file| file.build(all.part(file.library), answered, release));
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
    let parts = parts_with_c(project, &files, &all);
    let wanted: Vec<(Option<usize>, &PathBuf)> = parts.iter().flat_map(|part| all.part(*part).sources.iter().map(|source| (*part, source))).collect();
    let mut sources = Vec::new();
    let name = |part: &Option<usize>| part.map(|at| project.libraries[at].name.clone());
    let small = objects.len();
    let made = in_parallel(&wanted, |(part, source)| build_source(source, all.part(*part), part.map(|at| &project.libraries[at]), release));
    for (made, (part, source)) in made.into_iter().zip(&wanted) {
        let made = made?;
        let shown = shown_source(source, part.map(|at| &project.libraries[at]));
        sources.push(Source { object: made.path.clone(), shown, is_objective_c: is_objective_c(source) });
        objects.push(made);
    }
    if let Some(file) = answered.changed(&objects) {
        answered.forget();
        let changed = Failure::new("c-header", format!("`{file}` changed while the program was built"));
        return Err(Problem::Other(changed.in_file(file).with_help("build it again")));
    }
    objects.truncate(small);
    let mut objects: Vec<PathBuf> = objects.into_iter().map(|object| object.path).collect();
    let all_parts = parts.iter().map(|part| {
        let small = files.iter().zip(&objects).filter(|(file, _)| file.library == *part).map(|(_, object)| object);
        let own = sources.iter().zip(&wanted).filter(|(_, (of, _))| of == part).map(|(source, _)| source);
        let called = files.iter().filter(|file| file.library == *part).flat_map(compare::CFile::called_themselves);
        private::Part {
            library: part.map(|at| &project.libraries[at]),
            sources: own.map(|source| (&source.object, &source.shown[..])).collect(),
            small: small.collect(),
            called: called.map(|(_, name)| name.to_string()).collect(),
        }
    });
    let separated = private::separate(&all_parts.collect::<Vec<_>>()).map_err(Problem::Other)?;
    let mut of_libraries = HashMap::new();
    for (part, separated) in parts.iter().zip(separated) {
        let own = sources.iter_mut().zip(&wanted).filter(|(_, (of, _))| of == part).map(|(source, _)| &mut source.object);
        own.zip(separated.sources).for_each(|(object, new)| *object = new);
        let small = files.iter().zip(&mut objects).filter(|(file, _)| file.library == *part).map(|(_, object)| object);
        small.zip(separated.small).for_each(|(object, new)| *object = new);
        let Some(library) = part.map(|at| &project.libraries[at]) else { continue };
        let called = files.iter().filter(|file| file.library == *part).flat_map(compare::CFile::called_themselves);
        let called = called.filter(|(_, name)| separated.names.contains(*name));
        module.c_names.extend(called.map(|(full, name)| (full.to_string(), private::private_name(&library.path, name))));
        of_libraries.extend(separated.names.into_iter().map(|name| (name, library.name.clone())));
    }
    let own = (!parts.contains(&None)).then_some(None);
    let root = manifest::root_of(&project.files[0].path);
    let is_own = |part: &Option<usize>| part.is_some_and(|at| root.as_ref() == Some(&project.libraries[at].folder));
    let link = own.iter().chain(&parts).map(|part| Link { library: name(part), is_own: is_own(part), settings: all.part(*part).clone() }).collect();
    Ok(CParts { objects, sources, link, functions, of_libraries })
}

/// The parts whose C code belongs to the program. That of the project always does in its own program, because it can also do
/// something by itself. That of a library only does if the program uses a file of it that calls C.
fn parts_with_c(project: &Project, files: &[compare::CFile], all: &AllSettings) -> Vec<Option<usize>> {
    let calls_c = |part: Option<usize>| files.iter().any(|file| file.library == part);
    let libraries: Vec<usize> = (0..project.libraries.len()).filter(|library| calls_c(Some(*library))).collect();
    // An example in the folder of a library has the same `kraken.toml` as that library, and its C files belong there.
    let is_there = libraries.iter().any(|library| !all.own.sources.is_empty() && all.own.sources == project.libraries[*library].c.sources);
    let own = (calls_c(None) || is_own_program(project)) && !is_there;
    own.then_some(None).into_iter().chain(libraries.into_iter().map(Some)).collect()
}

/// A C file in a message: `c/names.c`, or `c/names.c` of the library `colors`.
fn shown_source(source: &Path, library: Option<&Library>) -> String {
    match library {
        Some(library) => format!("`{}` of the library `{}`", source.strip_prefix(&library.folder).unwrap_or(source).display(), library.name),
        None => format!("`{}`", source.display()),
    }
}

/// Whether this is the program of its `kraken.toml`, and not another file near it, such as a small tool or a test.
fn is_own_program(project: &Project) -> bool {
    let file = &project.files[0].path;
    let entry = manifest::root_of(file).and_then(|root| manifest::load(root).ok()?.entry);
    entry.is_some_and(|entry| {
        entry.canonicalize().is_ok_and(|entry| file.canonicalize().is_ok_and(|file| file == entry))
    })
}

fn settings_of(project: &Project) -> Result<Settings, Problem> {
    match manifest::root_of(&project.files[0].path).map(manifest::load) {
        Some(Ok(Manifest { c, root, .. })) if !cfg!(target_os = "macos") && !c.only_on_a_mac.is_empty() => {
            Err(Problem::InManifest(manifest::only_on_a_mac(root, c.only_on_a_mac)))
        }
        Some(Ok(Manifest { c, .. })) => Ok(c),
        Some(Err(problem)) => Err(Problem::InManifest(problem)),
        None => Ok(Settings::default()),
    }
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
    let in_homebrew = settings.in_homebrew("include");
    let folders = header_folders(settings, own_folder).chain(in_homebrew.iter().map(PathBuf::as_path));
    flags.extend(folders.map(|folder| format!("-I{}", folder.display())));
    flags
}

/// The folders where clang looks for a header first, in this order.
fn header_folders<'a>(settings: &'a Settings, own_folder: Option<&'a Path>) -> impl Iterator<Item = &'a Path> {
    let folders = own_folder.into_iter().filter(|_| !settings.is_library).chain(settings.include.iter().map(PathBuf::as_path));
    folders.map(|folder| if folder.as_os_str().is_empty() { Path::new(".") } else { folder })
}

/// The file that clang takes for a header in `extern "C" from`, written in a file in `folder`. `None` if it comes from
/// the system, or isn't there.
pub fn header_file(header: &str, folder: &Path, settings: &Settings) -> Option<PathBuf> {
    // A library from git can be one that isn't on this computer yet.
    let is_there = |file: &PathBuf| settings.files.as_ref().map_or_else(|| file.is_file(), |files| files.contains(file));
    header_folders(settings, Some(folder)).map(|folder| folder.join(header)).find(is_there)
}

fn build_source(source: &Path, settings: &Settings, library: Option<&Library>, release: bool) -> Result<Kept, Problem> {
    let mut flags = flags(settings, None);
    let level: &[&str] = if release { &["-O2"] } else { &["-O0", "-g"] };
    let apart = if release { APART } else { &[] };
    let language = if is_objective_c(source) { OBJECTIVE_C } else { &[] };
    flags.extend(level.iter().chain(apart).chain(language).map(|flag| flag.to_string()));
    if let Some(library) = library {
        // On Linux, a C library of the system would otherwise call a function of this one that has the same name as its own.
        flags.push("-fvisibility=hidden".to_string());
        // The place on this computer doesn't belong into a program.
        flags.push(format!("-fmacro-prefix-map={}/={}/", library.folder.display(), library.name));
    }
    let shown = source.display().to_string();
    let object = Object::new(&flags, &shown, source.parent())?;
    if let Some(kept) = object.find() {
        return Ok(kept);
    }
    object.make(&flags, source)?.map_err(|errors| {
        let language = if is_objective_c(source) { "Objective-C" } else { "C" };
        let message = format!("could not build the {language} file {}:\n{}", shown_source(source, library), errors.trim_end());
        let failure = Failure::new("c-source", message).in_file(&shown);
        let help = missing_header(&errors).and_then(|_| settings.how_to_install());
        Problem::Other(match help {
            Some(help) => failure.with_help(help),
            None => failure,
        })
    })
}

/// The header that clang didn't find, from a message such as `'raylib.h' file not found`.
fn missing_header(said: &str) -> Option<&str> {
    let before = &said[..said.find("' file not found")?];
    Some(&before[before.rfind('\'')? + 1..])
}

/// Compiles a small Objective-C program in this folder and runs it, to see whether this computer can do that.
pub fn try_objective_c(folder: &Path) -> Result<(), String> {
    let [source, program] = ["try.m", "try"].map(|name| folder.join(name));
    let text = "#import <Foundation/Foundation.h>\nint main(void) { @autoreleasepool { return @\"Kraken\".length != 6; } }\n";
    fs::write(&source, text).map_err(|err| not_written(&source, &err))?;
    let mut clang = Command::new("clang");
    clang.args(flags(&Settings::default(), None)).args(OBJECTIVE_C).arg(&source).args([LINK_OBJECTIVE_C, "-o"]).arg(&program);
    let run = |command: &mut Command| {
        let out = command.output().map_err(|err| err.to_string())?;
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        if out.status.success() { Ok(()) } else { Err(if said.trim().is_empty() { out.status.to_string() } else { said }) }
    };
    run(&mut clang)?;
    run(&mut Command::new(&program))
}

/// How long before clang started a file must have changed last. Some systems only write down every other second.
const SETTLED: Duration = Duration::from_secs(2);

/// The variables with more folders for clang to look in, separated by `:`.
const MORE_FOLDERS: &[&str] = &["CPATH", "C_INCLUDE_PATH", "OBJC_INCLUDE_PATH"];

/// Other variables that change what clang makes of a file.
const FOR_CLANG: &[&str] = &["SDKROOT", "MACOSX_DEPLOYMENT_TARGET"];

/// Where clang looks before `/usr/include`, and where libraries that somebody has built by hand are installed.
const BEFORE_SYSTEM: &str = "/usr/local/include";

/// In a list, the start of a line with a header that clang didn't read, but that has the name of one that it read.
const SAME_NAME: &str = "same-name";

/// Where the cache keeps a compiled C file, and a list of all files that clang read for it, each with its size and
/// times, because a header can change as well. Another header with the same name is in the list too: if a new one
/// appears, clang may find that one first.
///
/// One change isn't seen: `__has_include("x.h")` in C, if `x.h` appears later. Clang doesn't say what it looked for.
struct Object {
    /// How the names of both files start.
    start: PathBuf,
    /// How the name of the compiled file ends.
    end: &'static str,
    /// Where clang looks before the folders of the system: the one of the file itself, the ones in `include`, and the
    /// ones that it knows without Kraken.
    folders: Vec<String>,
}

/// A file in the cache.
struct Kept {
    path: PathBuf,
    /// What clang has read for it.
    read: FilesRead,
}

/// What clang has just made, before it is in the cache.
struct Compiled {
    object: Temporary,
    /// Its warnings.
    said: String,
    read: FilesRead,
    /// Nothing if it is only for this build.
    list: Option<String>,
}

impl Object {
    /// `what` is everything that decides what is in it, apart from the flags and the files that clang reads.
    /// `folder` is the one of a file in the project.
    fn new(flags: &[String], what: &str, folder: Option<&Path>) -> Result<Object, String> {
        let mut key = Sha256::new();
        let here = env::current_dir().unwrap_or_default();
        // The number is for the form of the list.
        let parts = ["2", clang_version_string()?, &here.to_string_lossy(), what];
        let variables: Vec<String> = MORE_FOLDERS.iter().chain(FOR_CLANG).map(|name| {
            format!("{name}={}", env::var_os(name).unwrap_or_default().to_string_lossy())
        }).collect();
        for part in parts.into_iter().chain(flags.iter().chain(&variables).map(String::as_str)) {
            key.update(part.as_bytes());
            key.update(b"\0");
        }
        let mut folders: Vec<String> = flags.iter().filter_map(|flag| flag.strip_prefix("-I")).map(as_clang_writes).collect();
        let more = MORE_FOLDERS.iter().filter_map(env::var_os).collect::<Vec<_>>();
        let more = more.iter().flat_map(env::split_paths);
        let more = folder.map(Path::to_path_buf).into_iter().chain(more);
        folders.extend(more.map(|folder| as_clang_writes(&folder.display().to_string())));
        folders.push(BEFORE_SYSTEM.to_string());
        Ok(Object { start: cache::folder()?.join(format!("c-{}", key.hex_digest())), end: "o", folders })
    }

    fn list(&self) -> PathBuf {
        self.start.with_extension("txt")
    }

    /// The object that was made from the files in `list`. The name has the list in it, so an object can't be taken
    /// for another one, even if a build is stopped halfway or two builds run at once.
    fn made_from(&self, list: &str) -> PathBuf {
        let mut key = Sha256::new();
        key.update(list.as_bytes());
        PathBuf::from(format!("{}-{}.{}", self.start.display(), key.hex_digest(), self.end))
    }

    /// The object of an earlier build, if no file has changed since.
    fn find(&self) -> Option<Kept> {
        let list = fs::read_to_string(self.list()).ok()?;
        let object = self.made_from(&list);
        if !cache::has(&self.list()) || !cache::has(&object) {
            return None;
        }
        let (mut files, mut known, mut read) = (Vec::new(), HashSet::new(), Vec::new());
        for line in list.lines() {
            match line.split_once(' ')? {
                (SAME_NAME, file) => _ = known.insert(file),
                (about, file) if About::new(file)?.text == about => {
                    files.push(file);
                    read.push((file.to_string(), Some(about.to_string())));
                }
                _ => return None,
            }
        }
        let is_same = self.same_names(&files).iter().all(|file| known.contains(file.as_str()));
        is_same.then_some(Kept { path: object, read })
    }

    /// The headers that have the name of one of these files, in the folders where clang could find them for it:
    /// `a/x/y.h` for `b/x/y.h`.
    fn same_names(&self, files: &[&str]) -> BTreeSet<String> {
        // Such as `x/y.h`. Nothing for a header of the system.
        let in_project = |file: &str| {
            let names = self.folders.iter().filter_map(|folder| match folder.as_str() {
                "." => (!file.starts_with('/')).then_some(file),
                folder => file.strip_prefix(folder)?.strip_prefix('/'),
            });
            names.max_by_key(|name| name.len()).map(str::len).map(|len| file.len() - len)
        };
        // For `#include "y.h"`, clang looks in the folder of the file with this line first.
        let mut folders: BTreeSet<&str> = self.folders.iter().map(String::as_str).collect();
        folders.extend(files.iter().filter(|file| in_project(file).is_some()).filter_map(|file| Some(file.rsplit_once('/')?.0)));
        let mut inside: HashMap<String, Vec<&str>> = HashMap::from([("..".to_string(), folders.iter().copied().collect())]);
        for folder in &folders {
            let names = fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.file_name());
            // On many disks, `Num.h` and `num.h` are the same file.
            let names = names.filter_map(|name| Some(name.into_string().ok()?.to_lowercase()));
            names.for_each(|name| inside.entry(name).or_default().push(folder));
        }
        let mut found = BTreeSet::new();
        for file in files {
            let name = in_project(file).map_or_else(|| name_in_system(file), |start| file[start..].into());
            // What is written in C can be any end of it.
            for end in iter::successors(Some(&*name), |end| Some(end.split_once('/')?.1)) {
                let first = end.split('/').next().unwrap_or(end).to_lowercase();
                let others = inside.get(&first).into_iter().flatten().map(|folder| format!("{folder}/{end}"));
                found.extend(others.filter(|other| other != file && Path::new(other).is_file()));
            }
        }
        found
    }

    /// Compiles it for the cache. The inner error is what clang says about mistakes.
    fn make(&self, flags: &[String], source: &Path) -> Result<Result<Kept, String>, String> {
        match self.compile(flags, source)? {
            Ok(made) => self.keep(made).map(Ok),
            Err(errors) => Ok(Err(errors)),
        }
    }

    fn compile(&self, flags: &[String], source: &Path) -> Result<Result<Compiled, String>, String> {
        let object = Temporary::with_end("o")?;
        let rule = Temporary(object.0.with_extension("d"));
        let mut clang = Command::new("clang");
        clang.args(flags).args(["-fno-color-diagnostics", "-MD", "-MF"]).arg(&rule.0);
        if source.parent() == self.start.parent() {
            // Then `__FILE__` is the same in every build.
            clang.arg(format!("-fmacro-prefix-map={}=kraken.c", source.display()));
        }
        let started = SystemTime::now();
        let done = clang.arg("-c").arg(source).arg("-o").arg(&object.0).output().map_err(|err| clang_not_run(&err))?;
        let said = String::from_utf8_lossy(&done.stderr).into_owned();
        if let Some(why) = clang::stopped("clang", &done) {
            return Err(why);
        }
        if !done.status.success() {
            return Ok(Err(said));
        }
        let rule = fs::read_to_string(&rule.0).ok();
        let mut files = files_read(rule.as_deref().unwrap_or_default());
        // The files with the small functions are in the cache folder too, and only there while clang reads them.
        files.retain(|file| Path::new(file).parent() != self.start.parent());
        let mut ways = HashMap::new();
        let files: Vec<_> = files.into_iter().map(|file| { let about = About::with_way(&file, &mut ways); (file, about) }).collect();
        let list = rule.and_then(|_| self.list_of(&files, started));
        let now = SystemTime::now();
        let read = files.into_iter().map(|(file, about)| {
            // A time after `now` is only a wrong clock.
            let about = about.filter(|about| about.changed_any < started || about.changed_any > now);
            (file, about.map(|about| about.text))
        });
        Ok(Ok(Compiled { object, said, read: read.collect(), list }))
    }

    /// Puts it into the cache, for the next builds or only for this one.
    fn keep(&self, made: Compiled) -> Result<Kept, String> {
        let Compiled { object, read, list, .. } = made;
        let failed = |err| not_written(&self.start, &err);
        let path = match list {
            Some(list) => {
                let path = self.made_from(&list);
                let new = Temporary(object.0.with_extension("txt"));
                fs::rename(&object.0, &path).and_then(|()| fs::write(&new.0, list)).map_err(failed)?;
                fs::rename(&new.0, self.list()).map_err(failed)?;
                path
            }
            None => {
                let name = object.0.file_stem().unwrap_or_default().display();
                let path = PathBuf::from(format!("{}-{name}.{}", self.start.display(), self.end));
                fs::rename(&object.0, &path).map_err(failed)?;
                path
            }
        };
        cache::wrote(&path);
        Ok(Kept { path, read })
    }

    /// The list for the files that clang read. Nothing if clang may have read an older version of one of them.
    fn list_of(&self, files: &[(String, Option<About>)], started: SystemTime) -> Option<String> {
        let is_settled = |about: &About| about.changed + SETTLED < started;
        let read = files.iter().map(|(file, about)| {
            about.as_ref().filter(|about| is_settled(about)).map(|about| format!("{} {file}\n", about.text))
        });
        let read = read.collect::<Option<String>>()?;
        let files: Vec<&str> = files.iter().map(|(file, _)| file.as_str()).collect();
        // A new one may have appeared after clang looked for it.
        let others = self.same_names(&files).into_iter();
        let mut ways = HashMap::new();
        let others = others.map(|file| {
            About::with_way(&file, &mut ways).filter(is_settled).map(|_| format!("{SAME_NAME} {file}\n"))
        });
        Some(read + &others.collect::<Option<String>>()?)
    }
}

/// A folder as it is in the names of the files that clang has read: without `./` at the start. An empty one is the
/// current folder, which is `.` here and nothing in those names.
fn as_clang_writes(mut folder: &str) -> String {
    while let Some(rest) = folder.strip_prefix("./") {
        folder = rest.trim_start_matches('/');
    }
    if folder.is_empty() { ".".to_string() } else { folder.trim_end_matches('/').to_string() }
}

/// How a header of the system is written in C: `sys/types.h` for `/usr/include/sys/types.h`, and `Metal/Metal.h` for
/// `/Library/Frameworks/Metal.framework/Headers/Metal.h`.
fn name_in_system(file: &str) -> Cow<'_, str> {
    if let Some((framework, inside)) = file.rsplit_once(".framework/")
        && let Some((_, name)) = inside.split_once("Headers/")
    {
        return format!("{}/{name}", framework.rsplit('/').next().unwrap_or(framework)).into();
    }
    file.rsplit_once("/include/").map_or(file, |(_, name)| name).into()
}

/// What shows that a file has changed.
struct About {
    /// Its size, the time of its content, the time of the last change of any kind, and its number on the disk. A
    /// program can set the time of the content back, but not the other one.
    text: String,
    /// The later one of both times.
    changed: SystemTime,
    /// The time of the last change of any kind.
    changed_any: SystemTime,
}

impl About {
    fn new(file: &str) -> Option<About> {
        let about = fs::metadata(file).ok()?;
        let since = |time: SystemTime| time.duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
        let content = about.modified().ok()?;
        let any = any_change(&about);
        let text = format!("{}:{}:{}:{}", about.len(), since(content), since(any), about.ino());
        Some(About { text, changed: content.max(any), changed_any: any })
    }

    /// The same, but also with the changes on the way to the file, see `way_changed`.
    fn with_way(file: &str, ways: &mut HashMap<PathBuf, SystemTime>) -> Option<About> {
        let about = About::new(file)?;
        let way = way_changed(Path::new(file), ways);
        Some(About { changed: about.changed.max(way), changed_any: about.changed_any.max(way), ..about })
    }
}

/// The time of the last change of any kind.
fn any_change(about: &fs::Metadata) -> SystemTime {
    UNIX_EPOCH + Duration::new(about.ctime().try_into().unwrap_or(0), about.ctime_nsec().try_into().unwrap_or(0))
}

/// When a link on the way to this file has last changed, or when a folder on it was last moved. After that, there can be
/// another file with this name, and it can be old. `brew upgrade` changes such links. `known` has what was asked before.
fn way_changed(path: &Path, known: &mut HashMap<PathBuf, SystemTime>) -> SystemTime {
    if let Some(time) = known.get(path) {
        return *time;
    }
    // A link can lead to itself.
    known.insert(path.to_path_buf(), UNIX_EPOCH);
    let folder = path.parent().unwrap_or(Path::new(""));
    let mut last = if folder == path { UNIX_EPOCH } else { way_changed(folder, known) };
    if let Ok(about) = fs::symlink_metadata(path) {
        let any = any_change(&about);
        if about.is_symlink() {
            last = last.max(any);
            if let Ok(target) = fs::read_link(path) {
                last = last.max(way_changed(&folder.join(target), known));
            }
        } else if about.is_dir() && about.modified().is_ok_and(|content| content != any) {
            // A new file in a folder changes both of its times.
            last = last.max(any);
        }
    }
    known.insert(path.to_path_buf(), last);
    last
}

/// The files in a rule for `make`, such as `x.o: a.c \` with ` b\ c.h` in the next line.
fn files_read(rule: &str) -> Vec<String> {
    let rule = rule.replace("\\\n", " ");
    let files = rule.split_once(": ").map_or("", |(_, files)| files).replace("\\ ", "\0");
    files.split_whitespace().map(|file| file.replace('\0', " ").replace("$$", "$").replace("\\#", "#")).collect()
}

impl CParts {
    /// Whether the program calls no C at all.
    pub fn is_empty(&self) -> bool {
        self.objects.is_empty() && self.sources.is_empty()
    }

    /// What to add at the end of the command that links the program.
    pub fn link(&self, command: &mut Command) {
        command.args(&self.objects).args(self.sources.iter().map(|source| &source.object));
        // The folders of the project count for all libraries too, and come first.
        let folders = self.link.iter().flat_map(|part| part.settings.folders.iter().cloned());
        for folder in folders.chain(self.link.iter().flat_map(|part| part.settings.in_homebrew("lib"))) {
            command.arg("-L").arg(folder);
        }
        let mut known = HashSet::new();
        for name in self.link.iter().flat_map(|part| &part.settings.link).filter(|name| known.insert(*name)) {
            command.arg(format!("-l{name}"));
        }
        let mut known = HashSet::new();
        for name in self.link.iter().flat_map(|part| &part.settings.frameworks).filter(|name| known.insert(*name)) {
            command.args(["-framework", name]);
        }
        if self.sources.iter().any(|source| source.is_objective_c) {
            command.arg(LINK_OBJECTIVE_C);
        }
    }

    /// What the linker says, with `mac/window.m` in place of the name that it has in the cache.
    pub fn with_file_names(&self, message: &str) -> String {
        let mut message = message.to_string();
        for Source { object, shown, .. } in &self.sources {
            let (Some(folder), Some(name)) = (object.parent(), object.file_name()) else {
                continue;
            };
            let shown = shown.replace('`', "");
            let (folder, name) = (folder.display(), name.to_string_lossy());
            // On macOS, the linker writes the real path of a folder such as `/var/folders`.
            for written in [format!("/private{folder}/{name}"), format!("{folder}/{name}"), name.to_string()] {
                message = message.replace(&written, &shown);
            }
        }
        message
    }

    /// The error for a linker that didn't find something of C, or found a second `main` in it. Nothing if it is about
    /// something else.
    pub fn explain(&self, message: &str) -> Option<Failure> {
        if let Some(failure) = self.explain_main(message) {
            return Some(failure);
        }
        let message = &self.with_file_names(message);
        let has = |forms: &[String]| forms.iter().any(|form| message.contains(form));
        let is_missing = |name: &str| {
            has(&[format!("library '{name}' not found"), format!("cannot find -l{name}:"), format!("not found for -l{name}")])
                || message.lines().any(|line| line.ends_with(&format!("-l{name}")) && line.contains("find"))
        };
        // The library of Kraken that needs it.
        let by = |link: &Link| link.library.as_ref().map(|library| format!(", and the library `{library}` needs it")).unwrap_or_default();
        if let Some((link, name)) = self.link.iter().flat_map(|link| link.settings.link.iter().map(move |name| (link, name))).find(|(_, name)| is_missing(name)) {
            let here = if link.library.is_some() && !link.is_own { "the `kraken.toml` of this program" } else { "`kraken.toml`" };
            let help = link.settings.how_to_install().unwrap_or_else(|| "install it".to_string());
            let mut help = format!("{help}, or add the folder that it is in to `folders` in `[c]` inside {here}");
            if let Some(library) = link.library.as_ref().filter(|_| link.settings.has_own_folders && !link.is_own) {
                help += &format!(". The `folders` of `{library}` are only for its own tests and examples");
            }
            return Some(Failure::new("c-link", format!("the C library `{name}` wasn't found{}", by(link))).with_help(help));
        }
        let no_framework = |name: &str| has(&[format!("framework '{name}' not found"), format!("framework not found {name}\n")]);
        if let Some((link, name)) = self.link.iter().flat_map(|link| link.settings.frameworks.iter().map(move |name| (link, name))).find(|(_, name)| no_framework(name)) {
            let help = "check its name: a framework of macOS is called like its folder in /System/Library/Frameworks";
            return Some(Failure::new("c-link", format!("the framework `{name}` wasn't found{}", by(link))).with_help(help));
        }
        let is_undefined = |name: &str| {
            has(&[format!("\"_{name}\", referenced"), format!("undefined reference to `{name}'"), format!("undefined symbol: {name}\n")])
        };
        if let Some((name, library)) = self.of_libraries.iter().filter(|(name, _)| is_undefined(name)).min() {
            let message = format!("C code of this program needs `{name}`, and only the library `{library}` has it");
            let help = "the C functions of a library are only for the library itself. Call it from Kraken, or name the C library that has this function in `link` in `[c]`";
            return Some(Failure::new("c-names", message).with_help(help));
        }
        let missing: Vec<&(String, String)> = self.functions.iter().filter(|(name, _)| is_undefined(name)).collect();
        let Some((_, header)) = missing.first() else {
            return self.explain_undefined(message);
        };
        let names: Vec<String> = missing.iter().map(|(name, _)| format!("`{name}`")).collect();
        let message = match &names[..] {
            [name] => format!("the code of the C function {name} wasn't found, only its declaration in \"{header}\""),
            _ => format!("the code of these C functions wasn't found, only their declarations: {}", names.join(", ")),
        };
        let framework = header.split_once('/').map(|(framework, _)| framework).filter(|name| is_framework(name));
        let help = match framework {
            Some(name) => format!("add its framework to `kraken.toml`: `frameworks = [\"{name}\"]` in `[c]`"),
            None => "add its library to `link`, or its C file to `sources`, in `[c]` inside `kraken.toml`".to_string(),
        };
        Some(Failure::new("c-link", message).with_help(help))
    }

    /// The error for C files that have a `main` as well, as in each project of Xcode.
    fn explain_main(&self, message: &str) -> Option<Failure> {
        let mut is_after = false;
        let about_main = message.lines().filter(|line| {
            let is_start = line.contains("duplicate symbol '_main'") || line.trim_end().ends_with("duplicate symbol: main");
            is_after = is_start || is_after && line.starts_with([' ', '>']);
            is_after || line.contains("in function `main'") || line.contains("multiple definition of `main'")
        });
        let about_main: Vec<&str> = about_main.collect();
        if !about_main.iter().any(|line| line.contains("duplicate symbol") || line.contains("multiple definition")) {
            return None;
        }
        // The name of an object is in no other one, but `n.c` is also in `main.c`.
        let is_named = |object: &Path| {
            let name = object.file_name().unwrap_or_default().to_string_lossy();
            about_main.iter().any(|line| line.contains(&*name))
        };
        let names: Vec<String> = self.sources.iter().filter(|source| is_named(&source.object)).map(|source| source.shown.clone()).collect();
        let (last, others) = names.split_last()?;
        let (files, have) = if others.is_empty() { (last.clone(), "has") } else { (format!("{} and {last}", others.join(", ")), "have") };
        let message = format!("{files} {have} a `main` too, but the program starts in the one of Kraken");
        let help = "give it another name, or take the file out of `sources` in `[c]` inside `kraken.toml`";
        Some(Failure::new("c-link", message).with_help(help))
    }

    /// The error for something that only the C files of the project use.
    fn explain_undefined(&self, message: &str) -> Option<Failure> {
        let has = |forms: &[&str]| forms.iter().any(|form| message.contains(form));
        let is_undefined = has(&["Undefined symbols for architecture", "undefined reference to ", "undefined symbol: "]);
        // The functions of Kraken itself.
        let is_own = has(&["\"_kr_", "undefined reference to `kr_", "undefined symbol: kr_"]);
        if !is_undefined || is_own || self.sources.is_empty() {
            return None;
        }
        let help = if cfg!(target_os = "macos") {
            "add its library to `link`, its framework to `frameworks`, or its `.c` or `.m` file to `sources`, in `[c]` inside `kraken.toml`"
        } else {
            "add its library to `link`, or its C file to `sources`, in `[c]` inside `kraken.toml`"
        };
        let said = message.trim_start_matches("`clang` failed:\n").trim_end();
        Some(Failure::new("c-link", format!("something that the C code uses wasn't found:\n{said}")).with_help(help))
    }
}

/// Whether macOS has a framework with this name.
fn is_framework(name: &str) -> bool {
    cfg!(target_os = "macos") && Path::new("/System/Library/Frameworks").join(format!("{name}.framework")).is_dir()
}

/// The first folder with this header where clang doesn't look by itself.
fn folder_with(header: &str) -> Option<PathBuf> {
    let packages = fs::read_dir("/opt/homebrew/opt").into_iter().flatten().flatten().map(|entry| entry.path().join("include"));
    let folders = OTHER_FOLDERS.iter().map(PathBuf::from).chain(packages);
    let mut found: Vec<PathBuf> = folders.filter(|folder| folder.join(header).is_file()).collect();
    found.sort_by_key(|folder| !OTHER_FOLDERS.iter().any(|known| Path::new(known) == folder));
    found.into_iter().next()
}

/// A file with this text for clang, which goes away with this value. It is in the cache folder, because nobody else
/// can put something there under the same name, or a header that clang would find first.
struct Temporary(PathBuf);

impl Temporary {
    fn new(text: &str) -> Result<Temporary, String> {
        let file = Temporary::with_end("c")?;
        fs::write(&file.0, text).map_err(|err| not_written(&file.0, &err))?;
        Ok(file)
    }

    /// One that isn't there yet. No other one has the same name, also with another end.
    fn with_end(end: &str) -> Result<Temporary, String> {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        Ok(Temporary(cache::folder()?.join(format!("tmp_c_{}_{count}.{end}", process::id()))))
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

    /// The words of lld, which is the linker of some systems.
    #[test]
    fn only_a_second_main_is_one() {
        let sources = ["c/a.c", "c/b.c", "c/m.c"].map(PathBuf::from).to_vec();
        let objects = ["/k/c-1.o", "/k/c-2.o", "/k/c-3.o"].map(PathBuf::from).to_vec();
        let source = |(object, source): (PathBuf, PathBuf)| Source { object, shown: shown_source(&source, None), is_objective_c: false };
        let parts = CParts { sources: objects.into_iter().zip(sources).map(source).collect(), ..CParts::default() };
        let twice = |name: &str, files: [&str; 2]| {
            let [a, b] = files.map(|file| format!(">>> defined at x.c\n>>>            {file}:({name})\n"));
            format!("ld.lld: error: duplicate symbol: {name}\n{a}{b}\n")
        };
        let menu = twice("main_menu", ["/k/c-1.o", "/k/c-2.o"]);
        assert!(parts.explain_main(&menu).is_none());
        let both = menu + &twice("main", ["/k/c-3.o", "/tmp/program.o"]);
        let failure = parts.explain_main(&both).expect("a second main");
        assert_eq!(failure.message, "`c/m.c` has a `main` too, but the program starts in the one of Kraken");
    }

    #[test]
    fn folders_as_clang_writes_them() {
        for (folder, want) in [
            ("src", "src"), ("./src/", "src"), (".//src", "src"), ("././a/../b", "a/../b"), ("/usr/include//", "/usr/include"),
            ("", "."), (".", "."), ("./", "."), ("..", ".."), ("./..", ".."), (".hidden", ".hidden"),
        ] {
            assert_eq!(as_clang_writes(folder), want, "{folder}");
        }
    }

    #[test]
    fn a_rule_for_make_gives_the_files() {
        let rule = "tmp_c_1.o: /tmp/a.c \\\n  my\\ folder/b.h /usr/include/zlib.h \\\n  x$$y.h\n";
        assert_eq!(files_read(rule), ["/tmp/a.c", "my folder/b.h", "/usr/include/zlib.h", "x$y.h"]);
        assert!(files_read("").is_empty());
    }

    #[test]
    fn a_file_that_changes_during_a_build_is_not_in_a_list() {
        let object = Object { start: PathBuf::from("/cache/c-1"), end: "o", folders: Vec::new() };
        let file = env::temp_dir().join(format!("kraken_c_list_{}.h", process::id()));
        fs::write(&file, "int f(void);\n").unwrap();
        let name = file.to_str().unwrap().to_string();
        let now = SystemTime::now();
        // The header, and one that is gone.
        let files = [name.clone(), "/no/such/file.h".to_string()].map(|file| { let about = About::new(&file); (file, about) });
        let after = |seconds| object.list_of(&files[..1], now + Duration::from_secs(seconds));
        let list = after(60).expect("a list");
        assert!(list.starts_with("13:") && list.ends_with(&format!(" {name}\n")) && list.lines().count() == 1, "{list}");
        assert_eq!(after(0), None);
        assert_eq!(object.list_of(&files, now + Duration::from_secs(60)), None);
        assert_ne!(object.made_from(&list), object.made_from(""));
        fs::remove_file(&file).unwrap();
    }

    /// The file itself is old, but its name leads to it only since a moment ago.
    #[test]
    fn links_and_moved_folders_on_the_way_count() {
        let folder = std::env::temp_dir().join(format!("kraken_way_{}", process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(folder.join("v1/in")).unwrap();
        fs::write(folder.join("v1/in/a.h"), "").unwrap();
        std::os::unix::fs::symlink("v1", folder.join("last")).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        let start = SystemTime::now();
        std::thread::sleep(Duration::from_millis(50));
        let is_new = |file: &str| {
            let about = About::with_way(folder.join(file).to_str().unwrap(), &mut HashMap::new()).expect("it is there");
            [about.changed > start, about.changed_any > start]
        };
        fs::write(folder.join("v1/in/b.h"), "").unwrap();
        assert_eq!(is_new("v1/in/a.h"), [false; 2], "another file in the folder is new");
        assert_eq!(is_new("last/in/a.h"), [false; 2]);
        // Two links one after the other, and only the first one is new.
        std::os::unix::fs::symlink("last", folder.join("first")).unwrap();
        assert_eq!(is_new("first/in/a.h"), [true; 2]);
        assert_eq!(is_new("last/in/a.h"), [false; 2]);
        fs::rename(folder.join("v1"), folder.join("v2")).unwrap();
        assert_eq!(is_new("v2/in/a.h"), [true; 2]);
        // A link that leads to itself has no end.
        std::os::unix::fs::symlink("round", folder.join("round")).unwrap();
        way_changed(&folder.join("round"), &mut HashMap::new());
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_file_that_two_parts_saw_differently_is_found() {
        let read = |files: &[(&str, &str)]| -> FilesRead {
            files.iter().map(|(file, about)| (file.to_string(), Some(about.to_string()).filter(|about| about != "?"))).collect()
        };
        let changed = |answers: &[(&str, &str)], objects: &[&[(&str, &str)]]| {
            let answered = Answered { read: read(answers), lists: Vec::new() };
            let objects: Vec<Kept> = objects.iter().map(|files| Kept { path: PathBuf::new(), read: read(files) }).collect();
            answered.changed(&objects).map(str::to_string)
        };
        assert_eq!(changed(&[("a.h", "1"), ("b.h", "2")], &[&[("a.h", "1")], &[("b.h", "2"), ("c.h", "?")]]), None);
        assert_eq!(changed(&[("a.h", "1")], &[&[("b.h", "2")], &[("a.h", "3")]]), Some("a.h".to_string()));
        assert_eq!(changed(&[("a.h", "1")], &[&[("b.h", "2")], &[("b.h", "3")]]), Some("b.h".to_string()));
        // It changed while clang was reading, so nobody knows which one clang has read.
        assert_eq!(changed(&[("a.h", "?")], &[&[("a.h", "?")]]), Some("a.h".to_string()));
        // Without answers of clang, there is nothing to compare.
        assert_eq!(changed(&[], &[&[("a.h", "1")], &[("a.h", "2")]]), None);
    }
}
