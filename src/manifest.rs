//! `kraken.toml`: finds the project that a command is run in, and reads its settings.

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::{env, iter};

use crate::OverflowMode;
use crate::ast::Program;
use crate::c_code;
use crate::diagnostics::{Failure, suggest_similar, to_json, why_unreadable};
use crate::json::Json;
use crate::lint::{Severity, Style};
use crate::modules::{LoadedFile, Project, wrong_name};
use crate::scaffold;
use crate::span::{Diagnostic, SourceFile, Span};
use crate::store::Files;
use crate::versions::{Address, Version};

pub mod edit;

pub const FILE: &str = "kraken.toml";
const DEFAULT_ENTRY: &str = "src/main.kr";
/// The folder with the code of a library.
pub const SOURCES: &str = "src";
/// The most letters in the `description` of a library.
const MAX_DESCRIPTION: usize = 300;
/// How the names of C++ files end, and of files with C++ and Objective-C in them.
const CPP: &[&str] = &["cpp", "cc", "cxx", "C", "mm", "M"];

/// What a `kraken.toml` says. The paths start from the current folder.
#[derive(Debug)]
pub struct Manifest {
    /// The folder that it is in. Empty for the current folder.
    pub root: PathBuf,
    pub name: String,
    pub version: String,
    /// The oldest Kraken that it works with, such as `0.4`. A library always says this.
    pub kraken: Option<String>,
    pub about: About,
    /// The folder that imports start from.
    pub top: PathBuf,
    /// The file with `fn main`. A library has none.
    pub entry: Option<PathBuf>,
    pub overflow: Option<OverflowMode>,
    pub c: c_code::Settings,
    /// Its libraries, in the order of their names.
    pub dependencies: Vec<Dependency>,
}

/// What `[package]` says for people who look for a library.
#[derive(Debug, Clone, PartialEq)]
pub struct About {
    pub description: String,
    /// Such as `MIT`.
    pub license: String,
    /// `listed = false` takes the library out of the list on the website.
    pub listed: bool,
}

impl Manifest {
    /// What a library is called in `import`, if nobody gives it another name.
    pub fn word(&self) -> String {
        word_of(&self.name)
    }

    /// The word for the project itself, if this is for a file that uses it as a library.
    pub fn own_word(&self) -> Option<String> {
        let is_used = self.entry.as_ref().is_some_and(|entry| entry.as_os_str().is_empty());
        is_used.then(|| self.word())
    }

    /// The project for a file that is in the folder of a library, but not in `src`, such as `examples/show.kr`. It uses the
    /// library as every program does, by its name. For all other files, it is this project itself.
    pub fn for_file(mut self, is_in_library: bool) -> Manifest {
        if self.entry.is_some() || is_in_library {
            return self;
        }
        self.dependencies.push(Dependency { name: self.word(), from: From::Folder(self.root.clone()), span: Span::new(0, 0) });
        self.entry = Some(PathBuf::new());
        self
    }
}

/// A library in `[dependencies]`.
#[derive(Debug, Clone)]
pub struct Dependency {
    /// The word for it in `import`.
    pub name: String,
    pub from: From,
    /// Where it is in the `kraken.toml`.
    pub span: Span,
}

/// Where a library comes from.
#[derive(Debug, Clone, PartialEq)]
pub enum From {
    Folder(PathBuf),
    /// At least this version.
    Git(Address, Version),
}

/// Whose `kraken.toml` it is.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind<'a> {
    Project,
    /// A library in a folder, with the word for it.
    Library(&'a str),
    /// One from git. The folder of its author isn't on this computer.
    FromGit(&'a str),
}

/// The folder of the project that the current folder is in, such as `..`. Empty for the current folder.
pub fn find_root() -> Option<PathBuf> {
    let here = env::current_dir().ok()?;
    let up = here.ancestors().position(|folder| folder.join(FILE).is_file())?;
    Some(iter::repeat_n("..", up).collect())
}

/// The folder of the project that a file is in. The path is short if that is the project of the current folder.
pub fn root_of(file: &Path) -> Option<PathBuf> {
    let folder = file.parent().filter(|folder| !folder.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let folder = folder.canonicalize().ok()?;
    let root = folder.ancestors().find(|folder| folder.join(FILE).is_file())?;
    let here = find_root().filter(|here| Path::new(".").join(here).canonicalize().is_ok_and(|here| here == *root));
    here.or_else(|| Some(root.to_path_buf()))
}

/// Why a project can't be used.
#[derive(Debug)]
pub enum Problem {
    /// Mistakes in a `kraken.toml`, or in a file of a library. It is the only file of this `Project`.
    InManifest(Box<Project>, Vec<Diagnostic>),
    /// Something without a place in the text.
    Other {
        code: &'static str,
        /// The `kraken.toml`.
        file: String,
        message: String,
        help: Option<String>,
    },
}

impl Problem {
    /// The first mistake in a text that is not in the file, so nobody can look at its place. None if it isn't even TOML.
    pub fn without_a_place(self, file: &Path) -> Option<Problem> {
        let mistake = match self {
            Problem::InManifest(_, mistakes) => mistakes.into_iter().next()?,
            other => return Some(other),
        };
        let code = mistake.code.filter(|code| !matches!(*code, "invalid-toml" | "duplicate-key"))?;
        Some(Problem::Other { code, file: file.display().to_string(), message: mistake.message, help: mistake.help })
    }

    /// The same form as for mistakes in a program.
    pub fn render(&self, style: &Style) -> String {
        match self {
            Problem::InManifest(project, mistakes) => {
                mistakes.iter().map(|mistake| project.render_with(mistake, style) + "\n\n").collect()
            }
            Problem::Other { code, file, message, help } => failure(code, file, message, help).render(),
        }
    }

    /// Whether the project was written for a newer Kraken. Nothing else about it counts then.
    pub fn is_newer_kraken(&self) -> bool {
        matches!(self, Problem::InManifest(_, mistakes) if mistakes.iter().any(|mistake| mistake.code == Some(TOO_NEW)))
    }

    /// The first message, with the file and the line.
    pub fn message(&self) -> String {
        match self {
            Problem::InManifest(project, mistakes) => match mistakes.first() {
                Some(first) => format!("{}: {}", project.place(first.span.start), first.message),
                None => String::new(),
            },
            Problem::Other { message, .. } => message.clone(),
        }
    }

    pub fn to_json(&self) -> Vec<Json> {
        match self {
            Problem::InManifest(project, mistakes) => {
                let json = |mistake| to_json(mistake, Severity::Error, None, project);
                mistakes.iter().map(json).collect()
            }
            Problem::Other { code, file, message, help } => vec![failure(code, file, message, help).to_json()],
        }
    }
}

fn failure(code: &'static str, file: &str, message: &str, help: &Option<String>) -> Failure {
    let mut failure = Failure::new(code, message).in_file(file);
    failure.help = help.clone();
    failure
}

/// Reads the `kraken.toml` in the folder that `find_root` found.
pub fn load(root: PathBuf) -> Result<Manifest, Problem> {
    load_as(root, Kind::Project)
}

/// Reads a text that is not in the `kraken.toml` of this folder yet.
pub fn load_text(root: PathBuf, text: &str) -> Result<Manifest, Problem> {
    read(root, text, Kind::Project)
}

/// Reads the `kraken.toml` of a library that another one names. `word` is what it is called there.
pub fn load_library(root: PathBuf, word: &str) -> Result<Manifest, Problem> {
    load_as(root, Kind::Library(word))
}

/// The same for a library from git, with the text of its `kraken.toml` and all of its files. They don't have to be in the
/// folder `root` yet.
pub fn read_from_git(root: PathBuf, files: &Files, text: &str, word: &str) -> Result<Manifest, Problem> {
    read_with(root, text, Kind::FromGit(word), Some(files))
}

/// The folders with the C code of a library, such as `c`, before anything else about it is known. What can't be right is
/// left out here, and `read_from_git` refuses it.
pub fn c_folders(text: &str) -> BTreeSet<String> {
    let (toml, _) = parse(text);
    let Some(Value::Table(c) | Value::Inline(c)) = toml[0].get("c").map(|entry| &entry.value) else { return BTreeSet::new() };
    let texts = |name: &str| match toml[*c].get(name).map(|entry| &entry.value) {
        Some(Value::List(items)) => items.iter().filter_map(|(item, _)| if let Value::Str(text) = item { Some(text.to_string()) } else { None }).collect(),
        _ => Vec::new(),
    };
    let sources = texts("sources").into_iter().filter_map(|file| Some(inside(&file)?.rsplit_once('/')?.0.to_string()));
    sources.chain(texts("include").iter().filter_map(|folder| inside(folder))).filter(|folder| !folder.is_empty()).collect()
}

/// A path in the `[c]` of a library: `c/webgpu` for `./c/webgpu/`. Empty for its own folder. None if it leads out of it, or
/// has a name that a library can't have. So nothing in there can be an option for clang.
fn inside(written: &str) -> Option<String> {
    let mut parts = Vec::new();
    for part in Path::new(written).components() {
        match part {
            Component::CurDir => {}
            Component::Normal(name) => parts.push(name.to_str().filter(|name| !name.starts_with(['.', '-']) && is_plain(name))?),
            _ => return None,
        }
    }
    Some(parts.join("/"))
}

/// Whether a folder has a `.kr` file, or one of the folders in it does. Moving all files out can leave an empty one behind.
fn has_modules(folder: &Path) -> bool {
    let is_folder = |entry: &fs::DirEntry| entry.file_type().is_ok_and(|kind| kind.is_dir());
    let mut entries = fs::read_dir(folder).into_iter().flatten().flatten();
    entries.any(|entry| if is_folder(&entry) { has_modules(&entry.path()) } else { entry.path().extension().is_some_and(|end| end == "kr") })
}

/// Whether a name has only letters, digits, `_`, `-` and `.`.
pub fn is_plain(name: &str) -> bool {
    name.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
}

/// What a version of a library from git needs itself, and which version it says that it is. Nothing else counts as long
/// as it isn't part of the program, so it can also be one for a newer Kraken.
pub fn needs(root: PathBuf, text: &str, word: &str) -> Result<(Option<Version>, Vec<Dependency>), Problem> {
    let path = root.join(FILE);
    let (toml, mistake) = parse(text);
    let mistake = mistake.map(|mistake| too_new(text, &toml, Kind::FromGit(word)).unwrap_or(*mistake));
    let file = SourceFile::new(path.display().to_string(), text);
    let mut reader = Reader { toml: &toml, file: &file, mistakes: Vec::from_iter(mistake), kind: Kind::FromGit(word), is_library: true, files: None };
    let version = reader.table("package").and_then(|package| reader.string(package, "version")).and_then(|(text, _)| Version::parse(text));
    let needs = reader.table("dependencies").map(|table| reader.dependencies(&root, table)).unwrap_or_default();
    if reader.mistakes.is_empty() { Ok((version, needs)) } else { Err(in_file(root, path, text, reader.mistakes)) }
}

fn load_as(root: PathBuf, kind: Kind) -> Result<Manifest, Problem> {
    let path = root.join(FILE).display().to_string();
    match fs::read_to_string(&path) {
        Ok(text) => read(root, &text, kind),
        Err(err) => Err(Problem::Other {
            code: "unreadable-file",
            message: format!("could not read `{path}`: {}", why_unreadable(&err)),
            file: path,
            help: None,
        }),
    }
}

/// Mistakes in one file, to show them like the ones in a program.
pub fn in_file(root: PathBuf, path: PathBuf, text: &str, mistakes: Vec<Diagnostic>) -> Problem {
    let file = LoadedFile {
        source: SourceFile::new(path.display().to_string(), text),
        path,
        start: 0,
        module: 0,
        program: Program {
            imports: Vec::new(),
            items: Vec::new(),
            lengths: Vec::new(),
            file_starts: Vec::new(),
            renamed: Default::default(),
        },
        imports: Vec::new(),
        errors: Vec::new(),
    };
    let project = Project {
        top: root,
        files: vec![file],
        ..Project::default()
    };
    Problem::InManifest(Box::new(project), mistakes)
}

/// The error for parts of a project that can only be built on a Mac.
pub fn only_on_a_mac(root: PathBuf, mut parts: Vec<Diagnostic>) -> Problem {
    parts.sort_by_key(|part| part.span.start);
    let text = fs::read_to_string(root.join(FILE)).unwrap_or_default();
    let path = root.join(FILE);
    in_file(root, path, &text, parts)
}

fn read(root: PathBuf, text: &str, kind: Kind) -> Result<Manifest, Problem> {
    read_with(root, text, kind, None)
}

fn read_with(root: PathBuf, text: &str, kind: Kind, files: Option<&Files>) -> Result<Manifest, Problem> {
    let path = root.join(FILE);
    let shown = path.display().to_string();
    let (toml, mistake) = parse(text);
    // A file for a newer Kraken can have anything else that this one doesn't know.
    if let Some(mistake) = too_new(text, &toml, kind) {
        return Err(in_file(root, path, text, vec![mistake]));
    }
    let is_library = kind != Kind::Project || is_library(&root, &toml);
    let file = SourceFile::new(shown.clone(), text);
    let mut mistakes = Vec::from_iter(mistake.map(|mistake| *mistake));
    let mut settings = None;
    if mistakes.is_empty() {
        let mut reader = Reader { toml: &toml, file: &file, mistakes, kind, is_library, files };
        settings = reader.settings(&root);
        mistakes = reader.mistakes;
        mistakes.sort_by_key(|mistake| mistake.span.start);
    }
    let Some(settings) = settings.filter(|_| mistakes.is_empty()) else {
        return Err(in_file(root, path, text, mistakes));
    };
    let manifest = |top: PathBuf, entry| Manifest {
        name: settings.name.to_string(),
        version: settings.version.to_string(),
        kraken: settings.kraken.map(str::to_string),
        about: settings.about,
        overflow: settings.overflow,
        c: settings.c,
        dependencies: settings.dependencies,
        top,
        entry,
        root: root.clone(),
    };
    if is_library {
        return Ok(manifest(root.join(SOURCES), None));
    }

    // One that is written in the manifest was checked together with the rest.
    let entry = path_of(&root, settings.entry.unwrap_or(DEFAULT_ENTRY));
    let path = entry.display();
    let (message, help) = if entry.is_dir() {
        (is_a_folder(&entry), None)
    } else if !entry.is_file() && settings.entry.is_none() && settings.kraken.is_some() {
        // A program can have this line too, so nobody knows what it will be. The first file decides that.
        let word = word_of(settings.name);
        let word = if wrong_word(&word).is_some() { possible_word(&word) } else { word };
        let first = path_of(&root, &format!("{SOURCES}/{word}.kr"));
        let help = format!("for a library, create a file such as `{}`. For a program, create `{path}`", first.display());
        (format!("there is no code in `{}` yet", root.join(SOURCES).display()), Some(help))
    } else if !entry.is_file() {
        let mut help = format!("create `{path}`, or set `entry` in `[package]` inside `{FILE}`");
        if settings.entry.is_none() && has_code(&root.join(SOURCES)) {
            help += &format!(". For a library, add `kraken = \"{}\"` there", this_middle());
        }
        (format!("cannot find default entry file `{path}`"), Some(help))
    } else {
        let top = entry.parent().unwrap_or(Path::new("")).to_path_buf();
        return Ok(manifest(top, Some(entry)));
    };
    Err(Problem::Other {
        code: "entry-file",
        file: shown,
        message,
        help,
    })
}

/// A project without a file for `fn main` is a library, if it has other files in `src` and says which Kraken it needs.
fn is_library(root: &Path, toml: &[Table]) -> bool {
    let has = |key: &str| {
        toml[0].get("package").is_some_and(|package| match package.value {
            Value::Table(i) | Value::Inline(i) => toml[i].get(key).is_some(),
            _ => false,
        })
    };
    has("kraken") && !has("entry") && !root.join(DEFAULT_ENTRY).exists() && has_code(&root.join(SOURCES))
}

/// Whether this text names libraries, in any way that TOML has for it. It can have mistakes.
pub fn has_libraries(text: &str) -> bool {
    let (toml, mistake) = parse(text);
    // After a mistake in the TOML itself, the rest wasn't read.
    let is_named = |line: &str| line.trim_start_matches(|c: char| c == '[' || c.is_whitespace()).starts_with("dependencies");
    toml[0].get("dependencies").is_some() || mistake.is_some() && text.lines().any(is_named)
}

/// This version without the last number, as in `kraken = "0.4"`.
fn this_middle() -> &'static str {
    THIS_KRAKEN.rsplit_once('.').map_or(THIS_KRAKEN, |(middle, _)| middle)
}

/// Whether there is a `.kr` file in this folder, or in one below it.
fn has_code(folder: &Path) -> bool {
    let mut folders = Vec::new();
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') {
            continue;
        }
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => folders.push(entry.path()),
            _ if name.ends_with(".kr") => return true,
            _ => {}
        }
    }
    folders.iter().any(|folder| has_code(folder))
}

/// The version of this compiler, such as `0.4.0`.
pub const THIS_KRAKEN: &str = env!("CARGO_PKG_VERSION");

/// The numbers in `0.4` or `0.4.1`.
fn kraken_numbers(version: &str) -> Option<[u32; 3]> {
    let parts: Vec<&str> = version.split('.').collect();
    let is_number = |part: &&str| {
        (1..=9).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_digit()) && (*part == "0" || !part.starts_with('0'))
    };
    if !(2..=3).contains(&parts.len()) || !parts.iter().all(is_number) {
        return None;
    }
    let number = |i: usize| parts.get(i).map_or(0, |part| part.parse().expect("at most 9 digits"));
    Some([number(0), number(1), number(2)])
}

/// Whether something was written for a Kraken with a smaller number in the middle, or in front.
pub fn is_older(kraken: &str) -> bool {
    let this = kraken_numbers(THIS_KRAKEN).expect("a version with three numbers");
    kraken_numbers(kraken).is_some_and(|written_for| written_for[..2] < this[..2])
}

/// Whether the project of this file was written for a Kraken before `version`, as its `kraken.toml` says.
pub fn is_written_before(file: &Path, version: &str) -> bool {
    let Some(text) = root_of(file).and_then(|root| fs::read_to_string(root.join(FILE)).ok()) else { return false };
    let written_for = needed_kraken(&text, &parse(&text).0).and_then(|(needed, _)| kraken_numbers(&needed));
    written_for.is_some_and(|written_for| Some(written_for) < kraken_numbers(version))
}

/// The mistake of a `kraken.toml` that needs a newer Kraken than this one.
const TOO_NEW: &str = "needs-newer-kraken";

fn too_new(text: &str, toml: &[Table], kind: Kind) -> Option<Diagnostic> {
    let (needed, span) = needed_kraken(text, toml)?;
    if kraken_numbers(&needed)? <= kraken_numbers(THIS_KRAKEN)? {
        return None;
    }
    let who = match kind {
        Kind::Project => "this project".to_string(),
        Kind::Library(word) | Kind::FromGit(word) => format!("the library `{word}`"),
    };
    let message = format!("{who} needs Kraken {needed}, and this is Kraken {THIS_KRAKEN}");
    Some(Diagnostic::error(message, span).with_code(TOO_NEW).with_help("install a newer Kraken"))
}

/// What `kraken` in `[package]` says. After a mistake in the file, this looks for the line in the rest of it.
fn needed_kraken(text: &str, toml: &[Table]) -> Option<(String, Span)> {
    let package = toml[0].get("package");
    if let Some(Value::Table(i) | Value::Inline(i)) = package.map(|package| &package.value)
        && let Some(Entry { value: Value::Str(needed), span, .. }) = toml[*i].get("kraken")
    {
        return Some((needed.clone(), *span));
    }
    let mut at = 0;
    let mut is_package = false;
    for line in text.split_inclusive('\n') {
        let start = at;
        at += line.len();
        if line.trim_start().starts_with('[') {
            is_package = line.trim().starts_with("[package]");
        }
        let Some(value) = line.trim_start().strip_prefix("kraken").and_then(|rest| rest.trim_start().strip_prefix('=')) else {
            continue;
        };
        let mut parts = value.split(['"', '\'']);
        if let (true, Some(before), Some(needed), Some(_)) = (is_package, parts.next(), parts.next(), parts.next())
            && before.trim().is_empty()
        {
            let start = start + (line.len() - value.len()) + before.len();
            return Some((needed.to_string(), Span::new(start, start + needed.len() + 2)));
        }
    }
    None
}

/// The path of a file in the project, without the `.` parts that `entry` can have.
pub fn path_of(root: &Path, entry: &str) -> PathBuf {
    let parts = Path::new(entry).components().filter(|part| *part != Component::CurDir);
    root.join(parts.collect::<PathBuf>())
}

/// The same folder, but the current one is `.` and not empty.
pub fn here(folder: &Path) -> &Path {
    if folder.as_os_str().is_empty() { Path::new(".") } else { folder }
}

/// Leaves out every `..` with the folder in front of it, so that one folder has one path: `/a/c` for `/a/b/../c`. This is
/// only done if it leads to the same folder, because `b` can be a link.
fn short(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir if matches!(out.components().next_back(), Some(Component::Normal(_))) => _ = out.pop(),
            _ => out.push(part),
        }
    }
    let id = |path: &Path| fs::metadata(path.join(".")).ok().map(|about| (about.dev(), about.ino()));
    if id(&out) == id(path) { out } else { path.to_path_buf() }
}

/// The name of a library can have a `-`, as `my-colors`. In a program, that would be a minus, so there it is `my_colors`.
pub fn word_of(name: &str) -> String {
    name.replace('-', "_")
}

/// What is wrong with this word for a library, and what to write instead.
pub fn wrong_word(word: &str) -> Option<(String, Option<String>)> {
    if word == "std" || word == "main" {
        return Some((format!("a library can't be called `{word}`"), None));
    }
    if word.len() > MAX_WORD {
        return Some((format!("the name of a library can have at most {MAX_WORD} letters"), None));
    }
    wrong_name(word).map(|(why, help)| (why, help.map(str::to_string)))
}

/// A word close to this one that a library can have.
pub fn possible_word(word: &str) -> String {
    let plain: String = word.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).take(MAX_WORD / 2).collect();
    if plain != word && wrong_word(&plain).is_none() { plain } else { format!("my_{plain}") }
}

/// The longest word for a library. It is a part of many names in the program.
const MAX_WORD: usize = 64;

fn is_a_folder(entry: &Path) -> String {
    format!("entry path `{}` is a folder, not a file", entry.display())
}

struct Settings<'a> {
    name: &'a str,
    version: &'a str,
    kraken: Option<&'a str>,
    about: About,
    entry: Option<&'a str>,
    overflow: Option<OverflowMode>,
    c: c_code::Settings,
    dependencies: Vec<Dependency>,
}

/// Looks for the settings in the tables, and collects everything that is wrong with them.
struct Reader<'a> {
    toml: &'a [Table],
    file: &'a SourceFile,
    mistakes: Vec<Diagnostic>,
    kind: Kind<'a>,
    /// Also for a project that is a library itself.
    is_library: bool,
    /// What is in the library, if it comes from git.
    files: Option<&'a Files>,
}

impl<'a> Reader<'a> {
    fn wrong(&mut self, code: &'static str, message: impl Into<String>, span: Span) {
        self.mistakes.push(Diagnostic::error(message, span).with_code(code));
    }

    /// Returns `None` if something that every project needs is missing.
    fn settings(&mut self, root: &Path) -> Option<Settings<'a>> {
        if self.toml[0].get("package").is_none() {
            let mistake = Diagnostic::error("missing `[package]` table", Span::new(0, 0));
            let help = "add a `[package]` table with `name` and `version`";
            self.mistakes.push(mistake.with_code("missing-table").with_help(help));
        }
        self.check_top();
        let package = self.table("package");
        let build = self.table("build");
        let dependencies = self.table("dependencies").map(|table| self.dependencies(root, table)).unwrap_or_default();
        if let Some(build) = build.filter(|_| self.is_library) {
            self.wrong("library-setting", "a library can't have `[build]`, because the program decides this", build.key);
        }

        let mut overflow = None;
        if let Some(build) = build {
            self.check_keys(build, "build", &["overflow"]);
            if let Some((text, span)) = self.string(build, "overflow") {
                match OverflowMode::parse(text) {
                    Ok(mode) => overflow = Some(mode),
                    Err(err) => self.wrong("wrong-value", err, span),
                }
            }
        }

        let c = self.table("c").map(|c| self.c_settings(root, c)).unwrap_or_default();
        let c = c_code::Settings { is_library: self.is_library, ..c };

        let package = package?;
        self.check_keys(package, "package", &["name", "version", "edition", "kraken", "entry", "description", "license", "listed"]);
        for required in ["name", "version"] {
            if package.get(required).is_none() {
                self.wrong("missing-key", format!("missing `{required}` in `[package]`"), package.key);
            }
        }
        let version = self.string(package, "version");
        if let Some((version, span)) = version
            && let Err((message, help)) = check_version(version)
        {
            let mistake = Diagnostic::error(message, span).with_code("invalid-version");
            self.mistakes.push(mistake.with_some_help(help));
        }
        if let Some((edition, span)) = self.string(package, "edition")
            && edition != "2026"
        {
            self.wrong("unsupported-edition", format!("unsupported edition `{edition}` (expected `2026`)"), span);
        }
        let kraken = self.string(package, "kraken");
        let this = this_middle();
        if let Some((_, span)) = kraken.filter(|(kraken, _)| kraken_numbers(kraken).is_none()) {
            let mistake = Diagnostic::error("`kraken` must be a version such as `0.4`", span).with_code("wrong-value");
            self.mistakes.push(mistake.with_help(format!("write `\"{this}\"` for this Kraken")));
        } else if self.is_library && package.get("kraken").is_none() {
            let mistake = Diagnostic::error("missing `kraken` in `[package]`", package.key).with_code("missing-key");
            let help = format!("a library says which Kraken it needs: add `kraken = \"{this}\"`");
            self.mistakes.push(mistake.with_help(help));
        }
        let about = self.about(package);
        let entry = self.string(package, "entry");
        if let Some((entry, span)) = entry {
            match self.is_library {
                true => self.wrong("library-setting", "a library can't have an `entry`, because it is not a program", span),
                false => self.check_entry(root, entry, span),
            }
        }
        let (name, span) = self.string(package, "name")?;
        if let Err(err) = scaffold::check_name(name, "package") {
            self.wrong("invalid-name", err, span);
        }
        if self.is_library {
            self.check_own_name(root, &word_of(name), &dependencies);
        }
        Some(Settings {
            name,
            version: version?.0,
            kraken: kraken.map(|(kraken, _)| kraken),
            about,
            dependencies,
            entry: entry.map(|(entry, _)| entry),
            overflow,
            c,
        })
    }

    /// What somebody reads in a list of libraries.
    fn about(&mut self, package: &'a Table) -> About {
        let [description, license] = ["description", "license"].map(|name| self.string(package, name));
        let mut wrong = |message: &str, help: &str, span: Span| {
            self.mistakes.push(Diagnostic::error(message, span).with_code("wrong-value").with_help(help));
        };
        if let Some((text, span)) = description
            && (text.chars().count() > MAX_DESCRIPTION || text.contains(char::is_control))
        {
            wrong(&format!("`description` must be one line with at most {MAX_DESCRIPTION} letters"), "the README has room for more", span);
        }
        if let Some((text, span)) = license
            && (text.is_empty() || text.len() > 100 || !text.bytes().all(|b| b.is_ascii_alphanumeric() || b" -.+()".contains(&b)))
        {
            wrong("`license` must be the short name of a license", "write a name such as `\"MIT\"` or `\"MIT OR Apache-2.0\"`", span);
        }
        let listed = package.get("listed").map(|entry| (self.file.slice(entry.span), entry.span));
        if let Some((value, span)) = listed
            && !["true", "false"].contains(&value)
        {
            wrong("`listed` must be `true` or `false`", "without it, the library is in the list after `kraken publish`", span);
        }
        About {
            description: description.map(|(text, _)| text.to_string()).unwrap_or_default(),
            license: license.map(|(text, _)| text.to_string()).unwrap_or_default(),
            listed: listed.is_none_or(|(value, _)| value != "false"),
        }
    }

    /// The libraries in `[dependencies]`.
    fn dependencies(&mut self, root: &Path, table: &'a Table) -> Vec<Dependency> {
        let mut found = Vec::new();
        for entry in &table.entries {
            let name = &entry.name;
            if let Some((why, help)) = wrong_word(name) {
                let mistake = Diagnostic::error(why, entry.key).with_code("library-name");
                self.mistakes.push(mistake.with_some_help(help));
                continue;
            }
            let (Value::Table(i) | Value::Inline(i)) = entry.value else {
                let mistake = Diagnostic::error(format!("`{name}` has to say where the library is"), entry.span);
                let help = format!("write `{name} = {{ path = \"../{name}\" }}`");
                self.mistakes.push(mistake.with_code("wrong-value").with_help(help));
                continue;
            };
            let library = &self.toml[i];
            if library.get("git").is_some() || library.get("version").is_some() {
                found.extend(self.git_library(library, entry));
                continue;
            }
            self.check_keys(library, &format!("dependencies.{name}"), &["path", "git", "version"]);
            if library.get("path").is_none() {
                self.wrong("missing-key", format!("missing `git` or `path` in `{name}`"), entry.key);
            }
            let Some((path, span)) = self.string(library, "path") else { continue };
            let folder = short(&path_of(root, path));
            let shown = folder.display();
            let is_own = |own: &Path| folder.join(".").canonicalize().is_ok_and(|to| own.canonicalize().is_ok_and(|own| to.starts_with(own)));
            let own = if root.as_os_str().is_empty() { Path::new(".") } else { root };
            let why = if matches!(self.kind, Kind::FromGit(_)) {
                "a library from git can't need a folder, because that is only on the computer of its author".to_string()
            } else if path.is_empty() || Path::new(path).is_absolute() {
                format!("`path` must start at the folder of this `{FILE}`, such as `../{name}`")
            } else if !folder.join(".").is_dir() {
                format!("the folder `{shown}` does not exist")
            } else if !folder.join(FILE).is_file() {
                format!("the folder `{shown}` has no `{FILE}`, so it is not a library")
            } else if is_own(&own.join(SOURCES)) {
                format!("the library `{name}` can't be inside of `{SOURCES}`")
            } else {
                found.push(Dependency { name: name.clone(), from: From::Folder(folder), span: entry.key });
                continue;
            };
            self.wrong("library-path", why, span);
        }
        found.sort_by(|a, b| a.name.cmp(&b.name));
        found
    }

    /// `{ git = "example.com/ada/colors", version = "1.4.0" }`.
    fn git_library(&mut self, library: &'a Table, entry: &Entry) -> Option<Dependency> {
        let name = &entry.name;
        self.check_keys(library, &format!("dependencies.{name}"), &["git", "version", "path"]);
        if let Some(path) = library.get("path") {
            self.wrong("wrong-value", format!("`{name}` can have `path` or `git`, but not both"), path.key);
            return None;
        }
        for (key, example) in [("git", "example.com/ada/colors"), ("version", "1.4.0")] {
            if library.get(key).is_none() {
                let mistake = Diagnostic::error(format!("missing `{key}` in `{name}`"), entry.key).with_code("missing-key");
                self.mistakes.push(mistake.with_help(format!("add `{key} = \"{example}\"`")));
            }
        }
        let address = self.string(library, "git").map(|(text, span)| (Address::parse(text), span));
        let version = self.string(library, "version").map(|(text, span)| (Version::parse(text), text, span));
        if let Some((Err(why), span)) = &address {
            self.wrong("library-address", why.clone(), *span);
        }
        if let Some((None, text, span)) = &version {
            let mistake = Diagnostic::error(format!("`{text}` is not a version"), *span).with_code("invalid-version");
            self.mistakes.push(mistake.with_help("a version has three numbers, such as `1.4.0`"));
        }
        let from = From::Git(address?.0.ok()?, version?.0?);
        Some(Dependency { name: name.clone(), from, span: entry.key })
    }

    /// Inside of a library, its name leads to the files directly in `src`. So nothing else can have that name.
    fn check_own_name(&mut self, root: &Path, name: &str, dependencies: &[Dependency]) {
        if let Some(same) = dependencies.iter().find(|other| other.name.eq_ignore_ascii_case(name)) {
            self.wrong("library-name", format!("`{}` is the name of this library itself", same.name), same.span);
        }
        let names: Vec<String> = match self.files {
            Some(files) => {
                let inside = files.keys().filter_map(|path| path.strip_prefix(SOURCES)?.strip_prefix('/')).filter(|path| path.ends_with(".kr"));
                inside.filter_map(|path| Some(path.split_once('/')?.0.to_string())).collect()
            }
            None => {
                let folders = fs::read_dir(root.join(SOURCES)).into_iter().flatten().flatten();
                let folders = folders.filter(|entry| entry.path().is_dir() && has_modules(&entry.path()));
                folders.map(|entry| entry.file_name().to_string_lossy().into_owned()).collect()
            }
        };
        if let Some(folder) = names.iter().find(|folder| folder.eq_ignore_ascii_case(name)) {
            let message = format!("the folder `{SOURCES}/{folder}` has the name of the library itself");
            let mistake = Diagnostic::error(message, self.table("package").map_or(Span::new(0, 0), |package| package.key));
            self.mistakes.push(mistake.with_code("library-name").with_help("give the folder another name"));
        }
    }

    /// What `[c]` says about the C code in a program.
    fn c_settings(&mut self, root: &Path, table: &'a Table) -> c_code::Settings {
        self.check_keys(table, "c", &["link", "sources", "include", "folders", "frameworks", "brew", "apt"]);
        if let Some(folders) = table.get("folders").filter(|_| self.is_library) {
            let message = "a library can't have `folders` in `[c]`, because it can't bring C libraries that are built already";
            let mistake = Diagnostic::error(message, folders.key).with_code("library-setting");
            let help = "leave it out, and say how to install the C library: `brew = [\"raylib\"]` and `apt = [\"libraylib-dev\"]`";
            self.mistakes.push(mistake.with_help(help));
        }
        let [brew, apt] = ["brew", "apt"].map(|key| self.packages(table, key));
        let mut entries = Vec::new();
        let mut link = Vec::new();
        for (name, span) in self.strings(table, "link") {
            let short = name.strip_prefix("lib").unwrap_or(name).split('.').next().unwrap_or(name);
            if name.is_empty() || name.starts_with('-') || name.contains(['/', '\\', '.', '@', ',']) || name.contains(char::is_whitespace) {
                let mistake = Diagnostic::error("`link` needs only the name of a library", span).with_code("wrong-value");
                let help = (name.contains('.') && !short.is_empty() && !short.contains('/')).then(|| format!("write `\"{short}\"`"));
                self.mistakes.push(mistake.with_help(help.unwrap_or("write a name such as `\"sqlite3\"`".to_string())));
            }
            link.push(name.to_string());
            entries.push((format!("the library {name}"), self.file.place(span.start)));
        }
        let on_a_mac = |message: String, span: Span| {
            Diagnostic::error(message, span).with_code("only-on-a-mac").with_help("`kraken check` works on every computer")
        };
        let mut only_on_a_mac = Vec::new();
        let mut frameworks = Vec::new();
        for (name, span) in self.strings(table, "frameworks") {
            let is_odd = |c: char| !c.is_alphanumeric() && !matches!(c, '_' | '-' | '+');
            if name.is_empty() || name.starts_with('-') || name.contains(is_odd) {
                let short = name.trim_end_matches('/').rsplit('/').next().unwrap_or(name).trim_end_matches(".framework");
                let is_fine = !short.is_empty() && !short.starts_with('-') && !short.contains(is_odd);
                let help = if is_fine { format!("write `\"{short}\"`") } else { "write a name such as `\"Cocoa\"`".to_string() };
                let mistake = Diagnostic::error("`frameworks` needs only the name of a framework", span);
                self.mistakes.push(mistake.with_code("wrong-value").with_help(help));
            }
            only_on_a_mac.push(on_a_mac(format!("the framework `{name}` is a part of macOS, so this can only be built on a Mac"), span));
            frameworks.push(name.to_string());
            entries.push((format!("the framework {name}"), self.file.place(span.start)));
        }
        let mut paths = |key: &str, is_folder: bool| {
            let mut found = Vec::new();
            for (written, span) in self.strings(table, key) {
                let mut path = path_of(root, written);
                if self.is_library {
                    match self.c_path(key, written, span) {
                        // The one key that it can't have was refused above.
                        _ if key == "folders" => continue,
                        Some(inside) => path = root.join(inside),
                        None => continue,
                    }
                }
                // The folder of the project itself.
                if path.as_os_str().is_empty() && !written.is_empty() {
                    path = PathBuf::from(".");
                }
                let shown = path.display();
                if written.is_empty() || is_folder && !self.has_folder(root, &path) {
                    self.wrong("wrong-value", format!("the folder `{shown}` in `{key}` does not exist"), span);
                } else if !is_folder && !self.has_file(root, &path) {
                    self.wrong("wrong-value", format!("the file `{shown}` in `{key}` does not exist"), span);
                } else if !is_folder && path.extension().is_none_or(|end| end != "c" && end != "m") {
                    let mistake = Diagnostic::error(format!("`{key}` can only have `.c` and `.m` files"), span);
                    let is_cpp = path.extension().and_then(|end| end.to_str()).is_some_and(|end| CPP.contains(&end));
                    let help = is_cpp.then(|| "Kraken can't build C++: make a library of it, and add that to `link`".to_string());
                    self.mistakes.push(mistake.with_code("wrong-value").with_some_help(help));
                } else if !is_folder && c_code::is_objective_c(&path) {
                    only_on_a_mac.push(on_a_mac(format!("`{shown}` is Objective-C, which can only be built on a Mac"), span));
                }
                if !is_folder {
                    entries.push((shown.to_string(), self.file.place(span.start)));
                }
                found.push(path);
            }
            found
        };
        let [sources, include, folders] = [("sources", false), ("include", true), ("folders", true)].map(|(key, is_folder)| paths(key, is_folder));
        c_code::Settings { link, sources, include, folders, frameworks, brew, apt, only_on_a_mac, entries, ..Default::default() }
    }

    /// The packages that `brew` or `apt` name. A message shows them in a command for the terminal, so nothing else can be in
    /// there.
    fn packages(&mut self, table: &'a Table, key: &str) -> Vec<String> {
        let mut found = Vec::new();
        for (name, span) in self.strings(table, key) {
            let is_fine = name.starts_with(|c: char| c.is_ascii_alphanumeric()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-.+@".contains(&b));
            if !is_fine {
                let mistake = Diagnostic::error(format!("`{key}` needs only the name of a package"), span).with_code("wrong-value");
                let example = if key == "brew" { "raylib" } else { "libraylib-dev" };
                self.mistakes.push(mistake.with_help(format!("write a name such as `\"{example}\"`")));
            }
            found.push(name.to_string());
        }
        found
    }

    /// The path of a C file or a folder of a library, from its own folder on.
    fn c_path(&mut self, key: &str, written: &str, span: Span) -> Option<String> {
        let found = inside(written).filter(|_| !written.is_empty());
        let (message, help) = match &found {
            None => (
                format!("`{}` in `{key}` can't be a part of a library", written.escape_debug()),
                "its C code has to be in its own folder, as in `c/names.c`, with names of only letters, digits, `_`, `-` and `.`",
            ),
            Some(path) if path.is_empty() || key == "sources" && !path.contains('/') => (
                format!("the C code of a library needs a folder of its own, and `{}` is not in one", written.escape_debug()),
                "move it to a folder such as `c`. Everything in there becomes a part of the library",
            ),
            Some(_) => return found,
        };
        self.mistakes.push(Diagnostic::error(message, span).with_code("library-with-c").with_help(help));
        None
    }

    fn has_file(&self, root: &Path, path: &Path) -> bool {
        match self.files {
            Some(files) => path.strip_prefix(root).ok().and_then(Path::to_str).is_some_and(|path| files.contains_key(path)),
            None => path.is_file(),
        }
    }

    fn has_folder(&self, root: &Path, path: &Path) -> bool {
        match self.files {
            Some(files) => path.strip_prefix(root).is_ok_and(|folder| files.keys().any(|file| Path::new(file).starts_with(folder))),
            None => path.is_dir(),
        }
    }

    fn check_entry(&mut self, root: &Path, entry: &str, span: Span) {
        let is_inside = |part| matches!(part, Component::Normal(_) | Component::CurDir);
        let path = path_of(root, entry);
        if entry.is_empty() || !Path::new(entry).components().all(is_inside) {
            self.wrong("entry-file", "`entry` must be a path inside the project folder", span);
        } else if path.is_dir() {
            let mistake = Diagnostic::error(is_a_folder(&path), span).with_code("entry-file");
            self.mistakes.push(mistake.with_help(format!("point `entry` to a `.kr` file, such as `{DEFAULT_ENTRY}`")));
        } else if path.extension().is_none_or(|extension| extension != "kr") {
            self.wrong("entry-file", "`entry` must be a `.kr` file", span);
        } else if !path.is_file() {
            self.wrong("entry-file", format!("entry file `{}` does not exist", path.display()), span);
        }
    }

    /// The table with this name at the top of the file.
    fn table(&mut self, name: &str) -> Option<&'a Table> {
        let toml = self.toml;
        let entry = toml[0].get(name)?;
        match entry.value {
            Value::Table(i) | Value::Inline(i) => Some(&toml[i]),
            _ => {
                self.wrong("wrong-value", format!("`{name}` must be a table"), entry.span);
                None
            }
        }
    }

    /// A text in a table, and where it is.
    fn string(&mut self, table: &'a Table, name: &str) -> Option<(&'a str, Span)> {
        let entry = table.get(name)?;
        match &entry.value {
            Value::Str(text) => Some((text, entry.span)),
            _ => {
                self.wrong("wrong-value", format!("`{name}` must be a string"), entry.span);
                None
            }
        }
    }

    /// The texts in a list, each with its place.
    fn strings(&mut self, table: &'a Table, name: &str) -> Vec<(&'a str, Span)> {
        let Some(entry) = table.get(name) else {
            return Vec::new();
        };
        let Value::List(items) = &entry.value else {
            self.wrong("wrong-value", format!("`{name}` must be a list of strings, such as `[\"a\", \"b\"]`"), entry.span);
            return Vec::new();
        };
        let mut texts = Vec::new();
        for (item, span) in items {
            match item {
                Value::Str(text) => texts.push((&text[..], *span)),
                _ => self.wrong("wrong-value", format!("`{name}` can only have strings"), *span),
            }
        }
        texts
    }

    // A setting with a typing mistake in its name would have no effect, so unknown names are mistakes.

    fn check_top(&mut self) {
        let known = ["package", "build", "c", "dependencies"];
        for entry in &self.toml[0].entries {
            if known.contains(&entry.name.as_str()) {
                continue;
            }
            let name = key_text(std::slice::from_ref(&entry.name));
            let has_header = match entry.value {
                Value::Table(i) => self.toml[i].made != Made::Dots,
                Value::Tables(_) => true,
                _ => false,
            };
            let similar = suggest_similar(&entry.name, known);
            let (what, similar) = match has_header {
                true => (format!("unknown table `[{name}]`"), similar.map(|name| format!("[{name}]"))),
                false => (format!("unknown key `{name}`"), similar),
            };
            self.unknown(what, entry.key, similar);
        }
    }

    fn check_keys(&mut self, table: &Table, section: &str, known: &[&str]) {
        for entry in &table.entries {
            if !known.contains(&entry.name.as_str()) {
                let name = key_text(std::slice::from_ref(&entry.name));
                let similar = suggest_similar(&entry.name, known.iter().copied());
                self.unknown(format!("unknown key `{name}` in `[{section}]`"), entry.key, similar);
            }
        }
    }

    fn unknown(&mut self, what: String, span: Span, similar: Option<String>) {
        let help = similar.map(|similar| format!("did you mean `{similar}`?"));
        self.mistakes.push(Diagnostic::error(what, span).with_code("unknown-key").with_some_help(help));
    }
}

/// Checks the rules of Semantic Versioning 2.0.0. Returns what is wrong, and what to write instead.
fn check_version(version: &str) -> Result<(), (String, Option<String>)> {
    let help = |text: &str| Some(text.to_string());
    if version.is_empty() {
        return Err(("package version cannot be empty".to_string(), help(VERSION_FORM)));
    }
    let wrong = |why: &str| format!("invalid package version `{}`: {why}", version.escape_debug());
    if let Some(rest) = version.strip_prefix(['v', 'V']) {
        let better = match check_version(rest) {
            Ok(()) => Some(format!("write `\"{rest}\"`")),
            Err(_) => help(VERSION_FORM),
        };
        return Err((wrong("do not start with `v`"), better));
    }

    let (rest, build) = split_at_first(version, '+');
    let (numbers, pre_release) = split_at_first(rest, '-');
    let numbers: Vec<&str> = numbers.split('.').collect();
    let is_number = |part: &&str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    if numbers.len() != 3 || !numbers.iter().all(is_number) {
        let better = "use semantic versioning, such as `0.1.0` or `1.0.0-beta.1`";
        return Err((wrong("expected `major.minor.patch`"), help(better)));
    }
    let has_zero = |part: &&str| part.len() > 1 && part.starts_with('0');
    let zeroes = || (wrong("numeric parts cannot have leading zeroes"), None);
    if numbers.iter().any(has_zero) {
        return Err(zeroes());
    }
    let is_word = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    if ![pre_release, build].into_iter().flatten().all(|words| words.split('.').all(is_word)) {
        let better = "pre-release and build parts use only ASCII letters, digits, `-`, and `.`";
        return Err((wrong("invalid pre-release or build metadata"), help(better)));
    }
    // A build part such as `+001` is only a text, so it can start with a zero.
    if pre_release.is_some_and(|words| words.split('.').any(|part| is_number(&part) && has_zero(&part))) {
        return Err(zeroes());
    }
    Ok(())
}

const VERSION_FORM: &str = "use `major.minor.patch`, such as `0.1.0`";

fn split_at_first(text: &str, mark: char) -> (&str, Option<&str>) {
    text.split_once(mark).map_or((text, None), |(before, after)| (before, Some(after)))
}

// --- TOML ---
//
// This follows TOML 1.0, with the same rules as `stdlib/toml/parse.kr`. Only texts, lists and tables
// keep their value, because no setting is anything else.

/// Tables and arrays inside each other. More could overflow the stack.
const MAX_LEVEL: usize = 128;

#[derive(Debug)]
struct Table {
    made: Made,
    /// How many tables and arrays this one is in, with itself.
    level: usize,
    entries: Vec<Entry>,
    /// Its header, or the key that makes it.
    key: Span,
}

impl Table {
    fn get(&self, name: &str) -> Option<&Entry> {
        self.entries.iter().find(|entry| entry.name == name)
    }
}

/// How a table was made. This decides what can still be added to it.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Made {
    /// Only by a longer header: `[a.b]` also makes `a`. There can still be one `[a]`.
    Around,
    /// By its own header, or by `{`.
    Header,
    /// By a key with dots: `a.b = 1` makes `a`. More keys with dots can add to it, but no `[a]`.
    Dots,
}

#[derive(Debug)]
struct Entry {
    name: String,
    /// The whole key that makes it, such as `a.b`, or the header, such as `[a.b]`.
    key: Span,
    value: Value,
    /// The value, or the same as `key` if it is a table with a header.
    span: Span,
}

#[derive(Debug, Clone, PartialEq)]
enum Value {
    Str(String),
    /// Where the table is in the list of all tables.
    Table(usize),
    /// The last table of an array that is made with `[[name]]`.
    Tables(usize),
    /// `{ a = 1 }`, to which nothing can be added.
    Inline(usize),
    /// `[1, 2]`, with the place of each value.
    List(Vec<(Value, Span)>),
    /// A number, a date, `true` or `false`.
    Other,
}

/// A key with all of its parts, such as `a."b c".d`.
struct Key {
    parts: Vec<String>,
    span: Span,
}

/// Returns all tables. The first one is the file itself. After a mistake, they are the ones in front of it.
fn parse(text: &str) -> (Vec<Table>, Option<Box<Diagnostic>>) {
    let mut parser = Parser {
        text,
        at: 0,
        tables: Vec::new(),
    };
    parser.start_table(Made::Header, 0, Span::new(0, 0));
    let mistake = parser.file().err();
    (parser.tables, mistake)
}

struct Parser<'a> {
    text: &'a str,
    at: usize,
    tables: Vec<Table>,
}

type Parsed<T> = Result<T, Box<Diagnostic>>;

fn mistake(message: impl Into<String>, span: Span) -> Box<Diagnostic> {
    Box::new(Diagnostic::error(message, span).with_code("invalid-toml"))
}

impl Parser<'_> {
    fn file(&mut self) -> Parsed<()> {
        if self.text.starts_with('\u{feff}') {
            return Err(self.error("invalid character in TOML"));
        }
        let mut current = 0;
        while self.at < self.text.len() {
            self.skip_spaces();
            let mut before = "";
            match self.next() {
                Some(b'[') => {
                    current = self.header()?;
                    before = "unexpected text after table header";
                }
                None | Some(b'#' | b'\r' | b'\n') => {}
                Some(_) => {
                    self.entry(current)?;
                    before = UNEXPECTED;
                }
            }
            self.skip_spaces();
            self.comment()?;
            if self.at < self.text.len() && !self.skip_line_end() {
                return Err(self.error_until(before, "\r\n#"));
            }
        }
        Ok(())
    }

    /// Reads `[name]` or `[[name]]`, and returns the table that the next lines belong to.
    fn header(&mut self) -> Parsed<usize> {
        let start = self.at;
        self.skip(b'[');
        let is_item = self.skip(b'[');
        let mut key = self.key("invalid table header")?;
        if !self.skip(b']') || is_item && !self.skip(b']') {
            return Err(self.error("expected `]` to close table header"));
        }
        key.span = Span::new(start, self.at);
        let (name, around) = key.parts.split_last().expect("a key has a part");
        let mut table = 0;
        for (i, part) in around.iter().enumerate() {
            table = match self.value_of(table, part) {
                None => self.add_table(table, &key, i, Made::Around)?,
                Some(Value::Table(index) | Value::Tables(index)) => *index,
                Some(_) => return Err(self.twice(table, &key, i, false)),
            };
        }
        match self.value_of(table, name) {
            None if !is_item => self.add_table(table, &key, around.len(), Made::Header),
            None => self.add_item(table, &key),
            Some(Value::Tables(_)) if is_item => self.add_item(table, &key),
            Some(&Value::Table(index)) if !is_item && self.tables[index].made == Made::Around => {
                self.tables[index].made = Made::Header;
                self.tables[index].key = key.span;
                Ok(index)
            }
            Some(value) => {
                let is_table = !matches!(value, Value::Str(_) | Value::List(_) | Value::Other);
                Err(self.twice(table, &key, around.len(), is_table))
            }
        }
    }

    /// Reads `key = value` into a table.
    fn entry(&mut self, table: usize) -> Parsed<()> {
        let key = self.key("invalid key name")?;
        let (name, around) = key.parts.split_last().expect("a key has a part");
        let mut table = table;
        for (i, part) in around.iter().enumerate() {
            table = match self.value_of(table, part) {
                None => self.add_table(table, &key, i, Made::Dots)?,
                Some(&Value::Table(index)) if self.tables[index].made != Made::Header => {
                    self.tables[index].made = Made::Dots;
                    index
                }
                Some(_) => return Err(self.twice(table, &key, i, false)),
            };
        }
        if self.value_of(table, name).is_some() {
            return Err(self.twice(table, &key, around.len(), false));
        }
        if !self.skip(b'=') {
            return Err(self.error("expected `=` after key"));
        }
        self.skip_spaces();
        if let None | Some(b'#' | b'\r' | b'\n') = self.next() {
            return Err(self.error("expected a value after `=`"));
        }
        let start = self.at;
        let value = self.value(self.tables[table].level)?;
        self.tables[table].entries.push(Entry {
            name: name.clone(),
            key: key.span,
            value,
            span: Span::new(start, self.at),
        });
        Ok(())
    }

    /// Reads a key and the spaces around it. `invalid` is the message for something that isn't a key.
    fn key(&mut self, invalid: &str) -> Parsed<Key> {
        self.skip_spaces();
        let start = self.at;
        let mut parts = Vec::new();
        loop {
            self.skip_spaces();
            if let Some(b'"' | b'\'') = self.next() {
                parts.push(self.string(false)?);
            } else {
                let from = self.at;
                while self.next().is_some_and(is_bare) {
                    self.at += 1;
                }
                if self.at == from {
                    return Err(self.error_until(invalid, " \t\r\n#=.,]}"));
                }
                parts.push(self.text[from..self.at].to_string());
            }
            let end = self.at;
            self.skip_spaces();
            if !self.skip(b'.') {
                let span = Span::new(start, end);
                return Ok(Key { parts, span });
            }
        }
    }

    fn value_of(&self, table: usize, name: &str) -> Option<&Value> {
        self.tables[table].get(name).map(|entry| &entry.value)
    }

    fn start_table(&mut self, made: Made, level: usize, key: Span) -> usize {
        self.tables.push(Table {
            made,
            level,
            entries: Vec::new(),
            key,
        });
        self.tables.len() - 1
    }

    /// Makes the table for part `i` of the key, inside the table `parent`.
    fn add_table(&mut self, parent: usize, key: &Key, i: usize, made: Made) -> Parsed<usize> {
        let level = self.tables[parent].level + 1;
        self.check_level(level, key.span)?;
        let index = self.start_table(made, level, key.span);
        self.tables[parent].entries.push(Entry {
            name: key.parts[i].clone(),
            key: key.span,
            value: Value::Table(index),
            span: key.span,
        });
        Ok(index)
    }

    /// Makes the next table of an array of tables, which is in the table `parent`.
    fn add_item(&mut self, parent: usize, key: &Key) -> Parsed<usize> {
        let level = self.tables[parent].level + 2;
        self.check_level(level, key.span)?;
        let index = self.start_table(Made::Header, level, key.span);
        let name = key.parts.last().expect("a key has a part");
        let entries = &mut self.tables[parent].entries;
        match entries.iter_mut().find(|entry| entry.name == *name) {
            Some(entry) => entry.value = Value::Tables(index),
            None => entries.push(Entry {
                name: name.clone(),
                key: key.span,
                value: Value::Tables(index),
                span: key.span,
            }),
        }
        Ok(index)
    }

    /// Reads a value. `level` is how many arrays and tables are around it.
    fn value(&mut self, level: usize) -> Parsed<Value> {
        match self.next() {
            Some(b'"' | b'\'') => Ok(Value::Str(self.string(true)?)),
            Some(b'[') => self.items(level + 1),
            Some(b'{') => self.inline_table(level + 1),
            _ => self.word(),
        }
    }

    fn items(&mut self, level: usize) -> Parsed<Value> {
        self.check_level(level, self.here())?;
        let open = self.here();
        self.skip(b'[');
        let mut items = Vec::new();
        loop {
            let from = self.at;
            self.skip_lines()?;
            if self.skip(b']') {
                return Ok(Value::List(items));
            }
            if self.is_unclosed(from) {
                return Err(mistake("unclosed `[`", open));
            }
            let start = self.at;
            let value = self.value(level)?;
            items.push((value, Span::new(start, self.at)));
            let from = self.at;
            self.skip_lines()?;
            if self.skip(b']') {
                return Ok(Value::List(items));
            }
            if !self.skip(b',') {
                let is_header = self.next() == Some(b'[') && self.text[from..self.at].contains('\n');
                return Err(match is_header || self.is_unclosed(from) {
                    true => mistake("unclosed `[`", open),
                    false => self.error_until(UNEXPECTED, "\r\n#,]"),
                });
            }
        }
    }

    /// Whether the file ends here, or the next setting starts on a new line after `from`.
    fn is_unclosed(&self, from: usize) -> bool {
        let mut ahead = Parser {
            text: self.text,
            at: self.at,
            tables: Vec::new(),
        };
        let is_new_line = self.text[from..self.at].contains('\n');
        self.next().is_none() || is_new_line && ahead.key("").is_ok() && ahead.skip(b'=')
    }

    /// A table in `{ }` has to be on one line.
    fn inline_table(&mut self, level: usize) -> Parsed<Value> {
        self.check_level(level, self.here())?;
        let open = self.here();
        let index = self.start_table(Made::Header, level, open);
        self.skip(b'{');
        self.skip_spaces();
        if self.skip(b'}') {
            return Ok(Value::Inline(index));
        }
        let is_unclosed = |parser: &Self| matches!(parser.next(), None | Some(b'#' | b'\r' | b'\n'));
        loop {
            self.skip_spaces();
            if is_unclosed(self) {
                return Err(mistake("unclosed `{`", open));
            }
            self.entry(index)?;
            self.skip_spaces();
            if self.skip(b'}') {
                return Ok(Value::Inline(index));
            }
            if is_unclosed(self) {
                return Err(mistake("unclosed `{`", open));
            }
            if !self.skip(b',') {
                return Err(self.error_until(UNEXPECTED, "\r\n#,}"));
            }
        }
    }

    /// Reads a text in single or double quotes. Only a value can have three of them, and then it can go
    /// over several lines.
    fn string(&mut self, is_value: bool) -> Parsed<String> {
        let quote = self.next().expect("there is a quote");
        let one = if quote == b'"' { "\"" } else { "'" };
        let three = one.repeat(3);
        let is_long = is_value && self.rest().starts_with(&three);
        let start = self.at;
        self.at += if is_long { 3 } else { 1 };
        if is_long {
            self.skip_line_end();
        }
        let mut out = String::new();
        while let Some(c) = self.rest().chars().next() {
            if self.rest().starts_with(if is_long { &three } else { one }) {
                self.at += if is_long { 3 } else { 1 };
                if is_long {
                    // Up to two more quotes belong to the text: `""""a"""""` is `"a""`.
                    for _ in 0..2 {
                        if self.skip(quote) {
                            out.push_str(one);
                        }
                    }
                }
                return Ok(out);
            }
            if c == '\\' && quote == b'"' {
                if !is_long || !self.skip_joined_lines() {
                    out.push(self.escape()?);
                }
                continue;
            }
            if is_long && self.skip_line_end() {
                out.push('\n');
                continue;
            }
            if !is_long && (c == '\n' || c == '\r') {
                break;
            }
            if is_control(c) {
                return Err(self.error(CONTROL));
            }
            out.push(c);
            self.at += c.len_utf8();
        }
        // A text over several lines can be very long, so that one only gets marks where it starts.
        let end = if is_long { start + 3 } else { self.at };
        Err(mistake("unclosed string literal", Span::new(start, end)))
    }

    /// Skips a backslash at the end of a line, and all spaces and empty lines after it. Returns `false` if
    /// this isn't one.
    fn skip_joined_lines(&mut self) -> bool {
        let start = self.at;
        self.at += 1;
        self.skip_spaces();
        if !self.skip_line_end() {
            self.at = start;
            return false;
        }
        while self.skip(b' ') || self.skip(b'\t') || self.skip_line_end() {}
        true
    }

    /// Reads a backslash and what is after it.
    fn escape(&mut self) -> Parsed<char> {
        let start = self.at;
        self.at += 1;
        let c = self.rest().chars().next().filter(|c| !matches!(c, '\r' | '\n'));
        if c.is_some_and(is_control) {
            return Err(self.error(CONTROL));
        }
        self.at += c.map_or(0, char::len_utf8);
        let size = match c {
            Some('"') => return Ok('"'),
            Some('\\') => return Ok('\\'),
            Some('b') => return Ok('\u{8}'),
            Some('f') => return Ok('\u{c}'),
            Some('n') => return Ok('\n'),
            Some('r') => return Ok('\r'),
            Some('t') => return Ok('\t'),
            Some('u') => 4,
            Some('U') => 8,
            _ => 0,
        };
        let digits = self.rest().bytes().take(size).take_while(u8::is_ascii_hexdigit).count();
        self.at += digits;
        let span = Span::new(start, self.at);
        if c.is_none() || digits < size {
            return Err(mistake("incomplete escape sequence", span));
        }
        let code = u32::from_str_radix(&self.text[self.at - digits..self.at], 16);
        code.ok().and_then(char::from_u32).ok_or_else(|| {
            let escape = &self.text[start..self.at];
            let message = match size {
                0 => format!("unknown escape sequence `{escape}`"),
                _ => format!("invalid Unicode escape `{escape}`"),
            };
            mistake(message, span)
        })
    }

    /// Reads a value without quotes or brackets: `true`, a number or a date.
    fn word(&mut self) -> Parsed<Value> {
        let start = self.at;
        self.skip_word();
        let is_date = is_digits(&self.text[start..self.at], 0, 4) && self.text[start + 4..].starts_with('-');
        // There can be a space between a date and a time.
        if is_date && self.at == start + 10 && self.next() == Some(b' ') {
            let digit = self.text.as_bytes().get(self.at + 1);
            if digit.is_some_and(u8::is_ascii_digit) {
                self.at += 1;
                self.skip_word();
            }
        }
        if self.at == start || !is_value(&self.text[start..self.at], is_date) {
            self.at = start;
            let mistake = self.error_until("invalid TOML value", " \t\r\n#,]}");
            return Err(Box::new(mistake.with_help("put text values in quotes")));
        }
        Ok(Value::Other)
    }

    /// Moves past all characters that a number or a date can have.
    fn skip_word(&mut self) {
        while self.next().is_some_and(|c| is_bare(c) || matches!(c, b'+' | b'.' | b':')) {
            self.at += 1;
        }
    }

    fn comment(&mut self) -> Parsed<()> {
        if !self.skip(b'#') {
            return Ok(());
        }
        while let Some(c) = self.rest().chars().next() {
            if c == '\n' || self.rest().starts_with("\r\n") {
                break;
            }
            if is_control(c) {
                return Err(self.error(CONTROL));
            }
            self.at += c.len_utf8();
        }
        Ok(())
    }

    /// Skips spaces, comments and the ends of lines.
    fn skip_lines(&mut self) -> Parsed<()> {
        loop {
            self.skip_spaces();
            self.comment()?;
            if !self.skip_line_end() {
                return Ok(());
            }
        }
    }

    fn skip_line_end(&mut self) -> bool {
        if self.rest().starts_with("\r\n") {
            self.at += 2;
            return true;
        }
        self.skip(b'\n')
    }

    fn skip_spaces(&mut self) {
        while self.skip(b' ') || self.skip(b'\t') {}
    }

    /// Moves past `c` if it is next.
    fn skip(&mut self, c: u8) -> bool {
        let is_next = self.next() == Some(c);
        self.at += usize::from(is_next);
        is_next
    }

    fn next(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    fn rest(&self) -> &str {
        &self.text[self.at..]
    }

    fn check_level(&self, level: usize, span: Span) -> Parsed<()> {
        if level > MAX_LEVEL {
            return Err(mistake("arrays and tables cannot be nested more than 128 levels deep", span));
        }
        Ok(())
    }

    /// The mistake of a key whose part `i` is there already, and can't be there again or get more in it.
    fn twice(&self, table: usize, key: &Key, i: usize, is_table: bool) -> Box<Diagnostic> {
        let first = self.tables[table].get(&key.parts[i]).expect("is there already");
        let first = match first.value {
            Value::Table(index) => self.tables[index].key,
            _ => first.key,
        };
        let name = key_text(&key.parts[..=i]);
        let message = match is_table {
            true => format!("duplicate table `[{name}]`"),
            false => format!("duplicate key `{name}`"),
        };
        let mistake = Diagnostic::error(message, key.span)
            .with_code("duplicate-key")
            .with_primary_label("defined again here");
        Box::new(mistake.with_label(first, "first defined here"))
    }

    /// The next character, or nothing at the end of a line.
    fn here(&self) -> Span {
        let next = self.rest().chars().next().filter(|c| !matches!(c, '\r' | '\n'));
        Span::new(self.at, self.at + next.map_or(0, char::len_utf8))
    }

    fn error(&self, message: &str) -> Box<Diagnostic> {
        mistake(message, self.here())
    }

    /// Marks everything before one of the characters in `ends`, but at least one character.
    fn error_until(&self, message: &str, ends: &str) -> Box<Diagnostic> {
        if self.rest().starts_with(is_control) && !self.rest().starts_with(['\r', '\n']) || self.is_lone_return() {
            return mistake(CONTROL, Span::new(self.at, self.at + 1));
        }
        let end = self.rest().find(|c| ends.contains(c)).unwrap_or(self.rest().len());
        let text = self.rest()[..end].trim_end();
        let span = if text.is_empty() { self.here() } else { Span::new(self.at, self.at + text.len()) };
        mistake(message, span)
    }

    fn is_lone_return(&self) -> bool {
        self.rest().starts_with('\r') && !self.rest().starts_with("\r\n")
    }
}

const CONTROL: &str = "control character is not allowed in TOML";
const UNEXPECTED: &str = "unexpected text after value";

/// A key as it is written in TOML.
fn key_text(parts: &[String]) -> String {
    let part = |part: &String| match !part.is_empty() && part.bytes().all(is_bare) {
        true => part.clone(),
        false => Json::from(part.as_str()).to_string(),
    };
    parts.iter().map(part).collect::<Vec<_>>().join(".")
}

/// Whether `c` can be in a key without quotes.
fn is_bare(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'-'
}

fn is_control(c: char) -> bool {
    c < ' ' && c != '\t' || c == '\u{7f}'
}

/// Whether this is a value that is written without quotes. `word` only has characters of one byte.
fn is_value(word: &str, is_date: bool) -> bool {
    if is_date || word.as_bytes().get(2) == Some(&b':') {
        return is_date_time(word);
    }
    let number = word.strip_prefix(['+', '-']).unwrap_or(word);
    let has_sign = number.len() < word.len();
    let sign = if word.starts_with('-') { "-" } else { "" };
    word == "true" || word == "false" || number == "inf" || number == "nan" || is_number(number, sign, has_sign)
}

/// `sign` is `-` or empty, and `has_sign` is true for a `+` as well.
fn is_number(number: &str, sign: &str, has_sign: bool) -> bool {
    let base = match number.get(..2) {
        Some("0x") => 16,
        Some("0o") => 8,
        Some("0b") => 2,
        _ => 10,
    };
    let from = if base == 10 { 0 } else { 2 };
    let whole = digits_end(number, from, base);
    if whole == from || base != 10 && has_sign || base == 10 && whole > 1 && number.starts_with('0') {
        return false;
    }
    let clean = format!("{sign}{}", number[from..].replace('_', ""));
    if whole == number.len() {
        return i64::from_str_radix(&clean, base).is_ok();
    }

    let next = |at: usize| number.as_bytes().get(at).copied();
    let mut end = whole;
    if next(end) == Some(b'.') {
        let from = end + 1;
        end = digits_end(number, from, 10);
        if end == from {
            return false;
        }
    }
    if let Some(b'e' | b'E') = next(end) {
        let from = end + 1 + usize::from(matches!(next(end + 1), Some(b'+' | b'-')));
        end = digits_end(number, from, 10);
        if end == from {
            return false;
        }
    }
    base == 10 && end == number.len() && clean.parse().is_ok_and(f64::is_finite)
}

/// Where the digits that start at `at` end. There can be a single `_` between two digits.
fn digits_end(text: &str, at: usize, base: u32) -> usize {
    let is_digit = |at: usize| text.as_bytes().get(at).is_some_and(|c| (*c as char).is_digit(base));
    let mut end = at;
    while is_digit(end) {
        end += 1;
        if text.as_bytes().get(end) == Some(&b'_') && is_digit(end + 1) {
            end += 1;
        }
    }
    end
}

/// Whether this is a date, a time or both, and they exist.
fn is_date_time(text: &str) -> bool {
    let Some(b'-') = text.as_bytes().get(4) else {
        return is_time(text);
    };
    if !text.get(..10).is_some_and(is_date) {
        return false;
    }
    if text.len() == 10 {
        return true;
    }
    if !matches!(text.as_bytes()[10], b'T' | b't' | b' ') {
        return false;
    }
    let time = &text[11..];
    let end = time.find(['Z', 'z', '+', '-']).unwrap_or(time.len());
    is_time(&time[..end]) && is_offset(&time[end..])
}

fn is_date(text: &str) -> bool {
    let (Some(year), Some(month), Some(day)) = (number(text, 0, 4), number(text, 5, 2), number(text, 8, 2))
    else {
        return false;
    };
    let is_leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        2 if is_leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => 0,
    };
    text.as_bytes()[7] == b'-' && (1..=days).contains(&day)
}

fn is_time(text: &str) -> bool {
    let (Some(hour), Some(minute), Some(second)) = (number(text, 0, 2), number(text, 3, 2), number(text, 6, 2))
    else {
        return false;
    };
    // Some years have one more second.
    let exists = hour <= 23 && minute <= 59 && second <= 60;
    let bytes = text.as_bytes();
    let has_colons = bytes[2] == b':' && bytes[5] == b':';
    let has_part = bytes.len() == 8 || bytes[8] == b'.' && is_digits(text, 9, bytes.len() - 9);
    exists && has_colons && has_part
}

fn is_offset(text: &str) -> bool {
    match text.as_bytes() {
        [] | [b'Z' | b'z'] => true,
        [b'+' | b'-', _, _, b':', _, _] => {
            number(text, 1, 2).is_some_and(|hours| hours <= 23)
                && number(text, 4, 2).is_some_and(|minutes| minutes <= 59)
        }
        _ => false,
    }
}

/// Whether there are `count` digits at `at`, and at least one.
fn is_digits(text: &str, at: usize, count: usize) -> bool {
    let digits = text.as_bytes().get(at..at + count);
    count > 0 && digits.is_some_and(|digits| digits.iter().all(u8::is_ascii_digit))
}

fn number(text: &str, at: usize, count: usize) -> Option<u32> {
    is_digits(text, at, count).then(|| text[at..at + count].parse().ok())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagnostics::ColorMode;

    /// Every mistake in a manifest: the message, the marked text between `>` and `<`, and the help.
    fn mistakes(text: &str) -> String {
        let Err(Problem::InManifest(_, mistakes)) = read(PathBuf::from("/no-such-folder"), text, Kind::Project) else {
            return "no mistakes".to_string();
        };
        let line = |mistake: &Diagnostic| {
            let help = mistake.help.as_ref().map_or(String::new(), |help| format!(" ({help})"));
            let marked = &text[mistake.span.start..mistake.span.end];
            format!("{} >{marked}<{help}", mistake.message)
        };
        mistakes.iter().map(line).collect::<Vec<_>>().join("\n")
    }

    const PACKAGE: &str = "[package]\nname = \"a\"\nversion = \"0.1.0\"\n";

    #[test]
    fn what_a_manifest_says() {
        for (text, expected) in [
            ("", "missing `[package]` table >< (add a `[package]` table with `name` and `version`)"),
            ("[build]", "missing `[package]` table >< (add a `[package]` table with `name` and `version`)"),
            (
                "[package]",
                "missing `name` in `[package]` >[package]<\nmissing `version` in `[package]` >[package]<",
            ),
            ("package = 1", "`package` must be a table >1<"),
            ("[[package]]", "`package` must be a table >[[package]]<"),
            (
                "package = { name = 1, version = 2.0 }",
                "`name` must be a string >1<\n`version` must be a string >2.0<",
            ),
            (
                "[package]\nversion = \"0.1.0\"\nname = \"\"\nedition = 2026",
                "package name cannot be empty >\"\"<\n`edition` must be a string >2026<",
            ),
            (
                "[package]\nversion = \"0.1.0\"\nname = 'a/b'\nedition = '2027'",
                "invalid package name `a/b`: must be a single name, not a path >'a/b'<
unsupported edition `2027` (expected `2026`) >'2027'<",
            ),
            (
                "[package]\nversion = \"0.1.0\"\nname = 'a b'",
                "invalid package name `a b`: use only ASCII letters, digits, `_`, and `-` >'a b'<",
            ),
            (
                "tool = 1\nbiuld.x = 1\n[package]\nname = 'a'\nversion = '0.1.0'",
                "unknown key `tool` >tool<\nunknown key `biuld` >biuld.x< (did you mean `build`?)",
            ),
        ] {
            assert_eq!(mistakes(text), expected, "{text}");
        }
        for (more, expected) in [
            ("entry = true", "`entry` must be a string >true<"),
            ("entry = ''", "`entry` must be a path inside the project folder >''<"),
            ("entry = '/main.kr'", "`entry` must be a path inside the project folder >'/main.kr'<"),
            ("entry = 'a/../../b.kr'", "`entry` must be a path inside the project folder >'a/../../b.kr'<"),
            ("entry = 'src/main.rs'", "`entry` must be a `.kr` file >'src/main.rs'<"),
            ("entry = 'a.kr'", "entry file `/no-such-folder/a.kr` does not exist >'a.kr'<"),
            ("entyr = 'a.kr'", "unknown key `entyr` in `[package]` >entyr< (did you mean `entry`?)"),
            ("\"a b\" = 1", "unknown key `\"a b\"` in `[package]` >\"a b\"<"),
            (
                "[build]\noverflow = 'chek'",
                "invalid overflow mode `chek` (expected `auto`, `check`, or `wrap`) >'chek'<",
            ),
            ("[build]\noverflow = true", "`overflow` must be a string >true<"),
            (
                "[build]\noverfow = 1",
                "unknown key `overfow` in `[build]` >overfow< (did you mean `overflow`?)",
            ),
            ("[biuld]", "unknown table `[biuld]` >[biuld]< (did you mean `[build]`?)"),
            ("[tool.x]", "unknown table `[tool]` >[tool.x]<"),
            ("[[tool]]", "unknown table `[tool]` >[[tool]]<"),
            ("[dependencies]\nhttp = '1'", "`http` has to say where the library is >'1'< (write `http = { path = \"../http\" }`)"),
            ("[dependencies.http]", "missing `git` or `path` in `http` >[dependencies.http]<"),
            ("[c]\nlink = 'z'", "`link` must be a list of strings, such as `[\"a\", \"b\"]` >'z'<"),
            ("[c]\nlink = ['z', 1]", "`link` can only have strings >1<"),
            ("[c]\nlink = ['-lz']", "`link` needs only the name of a library >'-lz'< (write a name such as `\"sqlite3\"`)"),
            ("[c]\nlink = ['libz.a']", "`link` needs only the name of a library >'libz.a'< (write `\"z\"`)"),
            ("[c]\nlink = ['']", "`link` needs only the name of a library >''< (write a name such as `\"sqlite3\"`)"),
            ("[c]\nsources = ['a.c']", "the file `/no-such-folder/a.c` in `sources` does not exist >'a.c'<"),
            ("[c]\ninclude = ['a']", "the folder `/no-such-folder/a` in `include` does not exist >'a'<"),
            ("[c]\nfolders = ['a']", "the folder `/no-such-folder/a` in `folders` does not exist >'a'<"),
            ("[c]\nlibs = ['z']", "unknown key `libs` in `[c]` >libs<"),
            ("[c]\nframework = ['Cocoa']", "unknown key `framework` in `[c]` >framework< (did you mean `frameworks`?)"),
            ("[c]\nframeworks = 'Cocoa'", "`frameworks` must be a list of strings, such as `[\"a\", \"b\"]` >'Cocoa'<"),
            (
                "[c]\nframeworks = ['Cocoa', '/a/Metal.framework/']",
                "`frameworks` needs only the name of a framework >'/a/Metal.framework/'< (write `\"Metal\"`)",
            ),
            (
                "[c]\nframeworks = ['-x', '']",
                "`frameworks` needs only the name of a framework >'-x'< (write a name such as `\"Cocoa\"`)\n\
                 `frameworks` needs only the name of a framework >''< (write a name such as `\"Cocoa\"`)",
            ),
        ] {
            assert_eq!(mistakes(&format!("{PACKAGE}{more}")), expected, "{more}");
        }
    }

    #[test]
    fn whether_it_names_libraries() {
        for text in ["[dependencies]", " [ dependencies ]\n", "dependencies.a.path = '../a'", "'dependencies' = {}", "[dependencies.a]", "x = \n[ dependencies]"] {
            assert!(has_libraries(text), "{text}");
        }
        for text in ["", "[package]\nname = 'dependencies'", "x = \n[c]", "[c.dependencies]"] {
            assert!(!has_libraries(text), "{text}");
        }
    }

    #[test]
    fn versions() {
        for version in [
            "0.0.0",
            "0.1.0",
            "1.2.3",
            "10.20.30",
            "99999999999999999999999.999999999999999999.99999999999999999",
            "1.0.0-alpha",
            "1.0.0-beta.1",
            "1.0.0-0",
            "1.0.0-0a.00b",
            "1.0.0--",
            "1.0.0-x-y-z.--",
            "1.0.0+001",
            "1.0.0+20130313144700",
            "1.0.0-rc.1+build-7.01",
            "1.0.0+a-b",
        ] {
            assert_eq!(check_version(version), Ok(()), "{version}");
        }

        let form = "(use `major.minor.patch`, such as `0.1.0`)";
        let semantic = "(use semantic versioning, such as `0.1.0` or `1.0.0-beta.1`)";
        let words = "(pre-release and build parts use only ASCII letters, digits, `-`, and `.`)";
        let v = "do not start with `v`";
        let parts = "expected `major.minor.patch`";
        let zeroes = "numeric parts cannot have leading zeroes";
        let extra = "invalid pre-release or build metadata";
        for (version, why, help) in [
            ("v0.1.0", v, "(write `\"0.1.0\"`)"),
            ("V1.0.0-rc.1", v, "(write `\"1.0.0-rc.1\"`)"),
            ("v1", v, form),
            ("v01.0.0", v, form),
            ("vv1.0.0", v, form),
            ("v", v, form),
            ("one", parts, semantic),
            ("1", parts, semantic),
            ("0.1", parts, semantic),
            ("1.2.3.4", parts, semantic),
            ("1.2.", parts, semantic),
            ("1..2", parts, semantic),
            ("01.0", parts, semantic),
            ("1.2.x", parts, semantic),
            ("1.2-rc.3", parts, semantic),
            (" 1.2.3", parts, semantic),
            ("1.2.3 ", parts, semantic),
            ("-1.2.3", parts, semantic),
            ("+1.2.3", parts, semantic),
            ("1,2,3", parts, semantic),
            ("\u{661}.0.0", parts, semantic),
            ("01.0.0", zeroes, ""),
            ("0.00.0", zeroes, ""),
            ("1.0.010-a_b", zeroes, ""),
            ("1.0.0-01", zeroes, ""),
            ("1.0.0-rc.007", zeroes, ""),
            ("1.0.0-", extra, words),
            ("1.0.0+", extra, words),
            ("1.0.0-a_b", extra, words),
            ("1.0.0-a..b", extra, words),
            ("1.0.0-a.", extra, words),
            ("1.0.0-01.a_b", extra, words),
            ("1.0.0+a+b", extra, words),
            ("1.0.0-\u{e9}", extra, words),
        ] {
            let help = if help.is_empty() { String::new() } else { format!(" {help}") };
            let expected = format!("invalid package version `{version}`: {why} >\"{version}\"<{help}");
            assert_eq!(mistakes(&format!("[package]\nname = \"a\"\nversion = \"{version}\"")), expected);
        }
        let empty = format!("package version cannot be empty >\"\"< {form}");
        assert_eq!(mistakes("[package]\nname = \"a\"\nversion = \"\""), empty);
        // A line break would tear the message apart.
        let (message, _) = check_version("1.0\n").expect_err("has a line break");
        assert_eq!(message, format!("invalid package version `1.0\\n`: {parts}"));
    }

    #[test]
    fn mistakes_in_toml() {
        for (text, expected) in [
            ("name", "expected `=` after key ><"),
            ("name \"a\"", "expected `=` after key >\"<"),
            ("name = # a", "expected a value after `=` >#<"),
            ("name =\r\n", "expected a value after `=` ><"),
            ("a = 'b\nc = 1", "unclosed string literal >'b<"),
            ("a = \"b", "unclosed string literal >\"b<"),
            ("a = '''b\nc", "unclosed string literal >'''<"),
            ("a = [1, 2", "unclosed `[` >[<"),
            ("a = [1,\n\nb = 2", "unclosed `[` >[<"),
            ("a = [1\nb.c = 2", "unclosed `[` >[<"),
            ("a = [1 # x\n[b]", "unclosed `[` >[<"),
            ("a = [1 2]", "unexpected text after value >2<"),
            ("a = [\n1\n2]", "unexpected text after value >2<"),
            ("a = {b = 1", "unclosed `{` >{<"),
            ("a = {b = 1,\nc = 2}", "unclosed `{` >{<"),
            ("a = {b = 1 c = 2}", "unexpected text after value >c = 2<"),
            ("a = {b = 1, }", "invalid key name >}<"),
            ("a = 1 b = 2 # c", "unexpected text after value >b = 2<"),
            ("[a] b = 2", "unexpected text after table header >b = 2<"),
            (r#"a = "\q""#, r"unknown escape sequence `\q` >\q<"),
            (r#"a = "\ud800""#, r"invalid Unicode escape `\ud800` >\ud800<"),
            (r#"a = "\U00110000""#, r"invalid Unicode escape `\U00110000` >\U00110000<"),
            (r#"a = "\u12""#, r"incomplete escape sequence >\u12<"),
            ("a = \"b\\", r"incomplete escape sequence >\<"),
            ("a = 1\nb = 2\na = 3", "duplicate key `a` >a<"),
            ("a.b = 1\na.b.c = 3", "duplicate key `a.b` >a.b.c<"),
            ("a = {}\na.b = 3", "duplicate key `a` >a.b<"),
            ("[a]\n[a.b]\n[a.b]", "duplicate table `[a.b]` >[a.b]<"),
            ("a = 1\n[a]", "duplicate key `a` >[a]<"),
            ("[[a]]\n[a]", "duplicate table `[a]` >[a]<"),
            ("= 1", "invalid key name >=<"),
            ("a.!b = 1", "invalid key name >!b<"),
            ("[a", "expected `]` to close table header ><"),
            ("[[a]", "expected `]` to close table header ><"),
            ("[]", "invalid table header >]<"),
            ("[a.!]", "invalid table header >!<"),
            ("a = 'b\u{7}'", "control character is not allowed in TOML >\u{7}<"),
            ("a = 1 # \u{0}", "control character is not allowed in TOML >\u{0}<"),
            ("a = 1\rb = 2", "control character is not allowed in TOML >\r<"),
            ("a = \"\\\u{1b}\"", "control character is not allowed in TOML >\u{1b}<"),
            ("\u{feff}a = 1", "invalid character in TOML >\u{feff}<"),
        ] {
            assert_eq!(mistakes(text), expected, "{text}");
        }
        for (text, word) in [
            ("name = hello world", "hello"),
            ("version = 0.1.0 # x", "0.1.0"),
            ("name = \u{e9}t\u{e9}", "\u{e9}t\u{e9}"),
            ("a = [1, b]", "b"),
            ("a = 2026-02-30", "2026-02-30"),
            ("a = 012", "012"),
            ("a = 9223372036854775808", "9223372036854775808"),
        ] {
            let expected = format!("invalid TOML value >{word}< (put text values in quotes)");
            assert_eq!(mistakes(text), expected, "{text}");
        }
        let deep = |n| format!("a = {}{}", "[".repeat(n), "]".repeat(n));
        assert_eq!(mistakes(&deep(129)), "arrays and tables cannot be nested more than 128 levels deep >[<");
        assert_eq!(mistakes(&deep(128)), "missing `[package]` table >< (add a `[package]` table with `name` and `version`)\nunknown key `a` >a<");
    }

    /// Both places of something that is there twice are shown.
    #[test]
    fn how_a_mistake_looks() {
        let text = "[build]\noverflow = \"wrap\"\n[build]\n";
        let Err(problem) = read(PathBuf::from(".."), text, Kind::Project) else {
            panic!("this is a mistake");
        };
        assert_eq!(
            problem.render(&ColorMode::Never.style(false)),
            "error: duplicate table `[build]`
 --> ../kraken.toml:3:1
  |
1 | [build]
  | ------- first defined here
2 | overflow = \"wrap\"
3 | [build]
  | ^^^^^^^ defined again here

"
        );
        let json = problem.to_json();
        let [json] = json.as_slice() else {
            panic!("one mistake gives one item: {json:?}");
        };
        assert_eq!((json.get("file").as_str(), json.get("line").as_usize()), (Some("../kraken.toml"), Some(3)));
        assert_eq!(json.get("labels").as_arr().len(), 2);
    }

    /// Every kind of value can be read, also those that no setting has.
    #[test]
    fn values() {
        let text = r#"# everything
"a" = "\"\\\b\f\n\r\t\u00e9\U0001F419" # comment
b.'c d' = 'C:\x'
b.e = """
one \
    two""""
n = [ 1_000, -1, +1.5e-3, inf, 1979-05-27 07:32:00.5-08:00, 07:32:00, [true, false,], ]
n2 = 0xdead_beef
t = { x.y = 'z', w = {} }
[p.q]
[p]
r = '''
'a'''
[[l]]
[[l.m]]
[[l]]
k = 'last'
"#;
        let (all, mistake) = parse(text);
        assert!(mistake.is_none(), "{mistake:?}");
        let find = |path: &str| {
            path.split('/').fold(Value::Table(0), |value, name| match value {
                Value::Table(i) | Value::Tables(i) | Value::Inline(i) => {
                    all[i].get(name).unwrap_or_else(|| panic!("no {name}")).value.clone()
                }
                _ => panic!("{name} isn't in a table"),
            })
        };
        for (path, text) in [
            ("a", "\"\\\u{8}\u{c}\n\r\t\u{e9}\u{1f419}"),
            ("b/c d", "C:\\x"),
            ("b/e", "one two\""),
            ("t/x/y", "z"),
            ("p/r", "'a"),
            ("l/k", "last"),
        ] {
            assert_eq!(find(path), Value::Str(text.to_string()), "{path}");
        }
        let Value::List(values) = find("n") else { panic!("`n` is a list") };
        assert_eq!(values.len(), 7);
        assert!(matches!(&values[6].0, Value::List(inner) if inner.len() == 2));
        assert!(values[..6].iter().all(|(value, _)| *value == Value::Other));
        assert_eq!(find("n2"), Value::Other);
        assert!(matches!((find("p/q"), find("t/w")), (Value::Table(_), Value::Inline(_))));
    }
}
