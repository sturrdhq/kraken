//! The libraries of a program: the folders that `[dependencies]` in its `kraken.toml` names, and the ones that those
//! libraries name in turn.
//!
//! Nothing of a library runs here, and nothing outside of its folder is read. Its files follow rules that hold on every
//! system: no links, and no names that a Mac can't tell apart. Its C code is in folders of its own, and every file in them
//! belongs to it.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::Arc;
use std::{fs, io};
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

use crate::ast::Item;
use crate::c_code::Settings;
use crate::diagnostics::why_unreadable;
use crate::git::{Entry, Kind, MAX_ENTRIES};
use crate::manifest::{self, Dependency, From, Manifest, Problem, SOURCES, in_file};
use crate::reach;
use crate::releases::{self, Asked, Built, Found, WithC};
use crate::span::{Diagnostic, Span};
use crate::versions::{Chosen, Release};
use crate::{lexer, parser};

/// The words that `import` can use for libraries. Each leads to its place in `Project::libraries`, or to `None` for the
/// opened project itself, if that is a library which another one needs in turn.
pub type Words = BTreeMap<String, Option<usize>>;

#[derive(Debug, Clone)]
pub struct Library {
    /// The word that leads to it.
    pub name: String,
    /// The folder with its `kraken.toml`.
    pub folder: PathBuf,
    pub version: String,
    /// The Kraken that it was written for, such as `0.4`.
    pub kraken: String,
    /// What the paths of its modules start with inside of the compiler: `colors/0colors`, or `colors/0colors/0util` for
    /// the `util` that `colors` needs. No module can have a name with a digit in front, so this is never the path of
    /// another one. It only depends on the words, so it is the same on every computer.
    pub path: String,
    /// What it calls itself. In its own files, this leads to the ones directly in `src`.
    pub own_name: String,
    pub words: Words,
    /// Which one it is, if it comes from git.
    pub release: Option<Release>,
    /// What it can reach outside of a program, as `kraken.lock` says.
    pub uses: Option<Vec<reach::Kind>>,
    pub texts: Arc<Texts>,
    /// Its C code, which is built with these settings alone.
    pub c: Settings,
}

impl Library {
    /// Whether it brings C code itself, and not only through another library.
    pub fn has_c(&self) -> bool {
        has_c(&self.c, &self.texts)
    }
}

fn has_c(c: &Settings, texts: &Texts) -> bool {
    !c.entries.is_empty() || texts.values().any(|text| !headers_in(text).is_empty())
}

/// The `.kr` files of a library by their paths below `src`. They were checked, so they are never read from the disk again.
pub type Texts = BTreeMap<PathBuf, String>;

/// At most this many libraries in one program.
const MAX_LIBRARIES: usize = 500;

/// Which library it is. Two paths can lead to one folder, also with other capitals on a Mac.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Id {
    Folder(u64, u64),
    Git(Release),
}

fn id_of(folder: &Path) -> Option<Id> {
    fs::metadata(folder.join(".")).ok().map(|about| Id::Folder(about.dev(), about.ino()))
}

/// A library that was read and checked, but has no path in the program yet.
struct Opened {
    manifest: Manifest,
    texts: Texts,
    /// What the words in its `kraken.toml` lead to.
    needs: Vec<(String, Id)>,
}

/// The libraries in folders that a project needs, with the ones that they need, and everything from git that one of them
/// or the project asks for.
struct Folders {
    /// The project itself, if it is a library. Another one can need it in turn.
    own: Option<Id>,
    opened: HashMap<Id, Opened>,
    /// What the words of the project lead to.
    first: Vec<(String, Id)>,
    from_git: Vec<Asked>,
}

/// What the project and its libraries in folders ask for from git.
pub fn asked_from_git(project: &Manifest) -> Result<Vec<Asked>, (String, Problem)> {
    folders(project).map(|found| found.from_git)
}

/// Finds all libraries of a project. If several ways lead to one, the shortest gives it its path, and of those the first
/// in the alphabet. After a problem, it says which word of the project leads there.
pub fn of(project: &Manifest) -> Result<(Words, Vec<Library>), (String, Problem)> {
    if project.dependencies.is_empty() {
        return Ok(Default::default());
    }
    // First the folders, because they can need more libraries from git.
    let folders = folders(project)?;
    let found = if folders.from_git.is_empty() { None } else { Some(releases::locked(project, &folders.from_git)?) };
    Ok(join(folders, found))
}

/// The same with these ones from git, for a `kraken.lock` that isn't written yet.
pub fn with(project: &Manifest, found: Found) -> Result<(Words, Vec<Library>), (String, Problem)> {
    Ok(join(folders(project)?, Some(found)))
}

fn join(folders: Folders, found: Option<Found>) -> (Words, Vec<Library>) {
    let Folders { own, mut opened, first, .. } = folders;
    let mut chosen = Chosen::default();
    let mut uses: HashMap<Release, Vec<reach::Kind>> = HashMap::new();
    if let Some(found) = found {
        chosen = found.chosen;
        for Built { release, manifest, texts, uses: known } in found.built {
            uses.extend(known.map(|known| (release.clone(), known)));
            let needs = manifest.dependencies.iter().filter_map(|one| match &one.from {
                From::Git(address, version) => Some((one.name.clone(), Id::Git((address.key(), version.clone())))),
                From::Folder(_) => None,
            });
            let needs = needs.collect();
            opened.insert(Id::Git(release), Opened { manifest, texts, needs });
        }
    }

    // Then the paths, from the project on.
    let mut words = Words::new();
    let mut libraries: Vec<Library> = Vec::new();
    let mut known: HashMap<Id, Option<usize>> = own.into_iter().map(|own| (own, None)).collect();
    let mut left: VecDeque<(Option<usize>, String, Id)> = first.into_iter().map(|(word, id)| (None, word, id)).collect();
    while let Some((by, word, id)) = left.pop_front() {
        let id = match id {
            Id::Git(release) => chosen.instead_of(&release).map_or(Id::Git(release), Id::Git),
            folder => folder,
        };
        let found = match known.get(&id) {
            Some(found) => *found,
            None => {
                let Some(Opened { manifest, texts, needs }) = opened.remove(&id) else { continue };
                let new = Some(libraries.len());
                // Without the `0`, a file such as `tests/colors.kr` would be the same module as the library `colors`.
                let path = format!("{}/0{word}", by.map_or(&word, |by| &libraries[by].path));
                left.extend(needs.into_iter().map(|(word, id)| (new, word, id)));
                known.insert(id.clone(), new);
                libraries.push(Library {
                    own_name: manifest.word(),
                    name: word.clone(),
                    version: manifest.version,
                    kraken: manifest.kraken.unwrap_or_default(),
                    path,
                    folder: manifest.root,
                    words: Words::new(),
                    uses: if let Id::Git(release) = &id { uses.remove(release) } else { None },
                    release: if let Id::Git(release) = id { Some(release) } else { None },
                    texts: Arc::new(texts),
                    c: manifest.c,
                });
                new
            }
        };
        match by {
            Some(by) => libraries[by].words.insert(word, found),
            None => words.insert(word, found),
        };
    }
    (words, libraries)
}

fn folders(project: &Manifest) -> Result<Folders, (String, Problem)> {
    let own = if project.entry.is_none() { id_of(&project.root) } else { None };
    let mut opened: HashMap<Id, Opened> = HashMap::new();
    let mut from_git: Vec<Asked> = Vec::new();
    let mut needs = |first: Option<&str>, all: &[Dependency], left: &mut VecDeque<(String, String, Id, PathBuf)>| {
        let mut ids = Vec::new();
        for Dependency { name, from, .. } in all {
            let first = first.unwrap_or(name).to_string();
            ids.push((name.clone(), match from {
                From::Folder(folder) => {
                    let id = id_of(folder).unwrap_or(Id::Folder(0, 0));
                    left.push_back((first, name.clone(), id.clone(), folder.clone()));
                    id
                }
                From::Git(address, version) => {
                    let release = (address.key(), version.clone());
                    from_git.push(Asked { first, address: address.clone(), version: version.clone() });
                    Id::Git(release)
                }
            }));
        }
        ids
    };
    let mut left = VecDeque::new();
    let first = needs(None, &project.dependencies, &mut left);
    while let Some((first, word, id, folder)) = left.pop_front() {
        if own.as_ref() == Some(&id) || opened.contains_key(&id) {
            continue;
        }
        let (manifest, texts) = open(&word, folder).map_err(|problem| (first.clone(), problem))?;
        let needs = needs(Some(&first), &manifest.dependencies, &mut left);
        opened.insert(id, Opened { manifest, texts, needs });
        if opened.len() > MAX_LIBRARIES {
            return Err((first, too_many(project)));
        }
    }
    Ok(Folders { own, opened, first, from_git })
}

fn too_many(project: &Manifest) -> Problem {
    let message = format!("this program needs more than {MAX_LIBRARIES} libraries");
    problem("too-many-libraries", &project.root.join(manifest::FILE), message)
}

/// Reads a library in a folder and checks it.
fn open(word: &str, folder: PathBuf) -> Result<(Manifest, Texts), Problem> {
    no_link(&folder.join(manifest::FILE))?;
    let main = folder.join(SOURCES).join("main.kr");
    let is_program = fs::symlink_metadata(&main).is_ok();
    let mut manifest = manifest::load_library(folder.clone(), word).map_err(|problem| {
        // The `kraken.toml` of a program can miss what only a library needs.
        if is_program && !problem.is_newer_kraken() { is_a_program(&folder, &main) } else { problem }
    })?;
    let (texts, c_files) = check(&manifest)?;
    manifest.c.files = Some(c_files);
    Ok((manifest, texts))
}

/// The libraries in folders that a project needs and that have C code, each with its folder.
pub fn folders_with_c(project: &Manifest) -> Result<BTreeMap<PathBuf, WithC>, Problem> {
    let folders = folders(project).map_err(|(_, problem)| problem)?;
    let with_c = |(id, opened): (&Id, &Opened)| {
        let direct = folders.first.iter().find(|(_, other)| other == id).map(|(word, _)| word.clone());
        let by = folders.opened.values().find(|by| by.needs.iter().any(|(_, other)| other == id)).map(|by| by.manifest.word());
        let by = by.filter(|_| direct.is_none());
        (opened.manifest.root.clone(), WithC { name: direct.unwrap_or_else(|| opened.manifest.word()), by, update: None })
    };
    Ok(folders.opened.iter().filter(|(_, opened)| has_c(&opened.manifest.c, &opened.texts)).map(with_c).collect())
}

/// The first file of a library, to open it with all others.
pub fn first_file(library: &Manifest) -> Option<PathBuf> {
    let entries = walk(library, SOURCES).ok()?;
    let counts = |entry: &&Entry| matches!(entry.kind, Kind::File(_)) && entry.path.ends_with(".kr") && !is_hidden(&entry.path);
    let files = entries.iter().filter(counts);
    // The ones directly in `src` come first.
    let first = files.min_by_key(|entry| (entry.path.contains('/'), entry.path.clone()))?;
    Some(library.root.join(SOURCES).join(&first.path))
}

/// The most files and bytes that a library can have.
pub const MAX_FILES: usize = 2000;
pub const MAX_BYTES: u64 = 20_000_000;

/// Checks the files below `src` of a library in a folder, and the ones with its C code. Returns the texts of the first, and
/// the paths of the others. This is also done in its own folder, so whoever writes it sees the mistakes first.
pub fn check(library: &Manifest) -> Result<(Texts, BTreeSet<PathBuf>), Problem> {
    // First only the names. No file is read before it is clear that all of them belong to the library.
    let names = |folder: &str, which: Which| {
        let top = library.root.join(folder);
        let place = |path: &str| if path.is_empty() { top.clone() } else { top.join(path) };
        let entries = walk(library, folder)?;
        let files = check_names(&library.root.display().to_string(), folder, &entries, which).map_err(|(path, why)| {
            problem("library-files", &place(&path), why.replace(SHOWN, &place(&path).display().to_string()))
        })?;
        Ok(files.into_iter().map(str::to_string).collect::<Vec<_>>())
    };
    let files = names(SOURCES, Which::Kraken)?;
    let mut c_files = BTreeSet::new();
    for folder in outermost(c_folders(library)) {
        let inside = library.root.join(&folder);
        c_files.extend(names(&folder, Which::All)?.iter().map(|file| inside.join(file)));
    }
    let inside = c_files.iter().filter_map(|file| file.strip_prefix(&library.root).ok()?.to_str());
    if let Some(why) = same_on_a_mac([SOURCES].into_iter().chain(inside)) {
        return Err(problem("library-files", &library.root.join(manifest::FILE), why));
    }
    // A Mac also finds `c/names.c` if it is called `c/Names.c`, and Linux doesn't.
    if let Some(source) = library.c.sources.iter().find(|source| !c_files.contains(*source)) {
        let message = format!("the file `{}` in `sources` does not exist", source.display());
        return Err(problem("wrong-value", &library.root.join(manifest::FILE), message));
    }
    let mut texts = Texts::new();
    for file in files {
        let path = library.root.join(SOURCES).join(&file);
        let text = fs::read_to_string(&path).map_err(|err| {
            problem("library-files", &path, format!("could not read `{}`: {}", path.display(), why_unreadable(&err)))
        })?;
        check_headers(&library.root, path, &text)?;
        texts.insert(PathBuf::from(file), text);
    }
    Ok((texts, c_files))
}

/// The folders with the C code of a library, such as `c`.
fn c_folders(library: &Manifest) -> BTreeSet<String> {
    let folders = library.c.sources.iter().filter_map(|file| file.parent()).chain(library.c.include.iter().map(PathBuf::as_path));
    folders.filter_map(|folder| Some(folder.strip_prefix(&library.root).ok()?.to_str()?.to_string())).collect()
}

/// These folders without the ones that are in another of them.
pub fn outermost(folders: BTreeSet<String>) -> Vec<String> {
    let is_in = |folder: &str, other: &str| folder.strip_prefix(other).is_some_and(|rest| rest.starts_with('/'));
    folders.iter().filter(|folder| !folders.iter().any(|other| is_in(folder, other))).cloned().collect()
}

/// Everything below a folder of a library that isn't from git, such as `src`, without what is in hidden folders.
fn walk(library: &Manifest, folder: &str) -> Result<Vec<Entry>, Problem> {
    let sources = library.root.join(folder);
    no_link(&library.root.join(manifest::FILE))?;
    // Each folder on the way counts, such as `c` for `c/webgpu`.
    for end in folder.match_indices('/').map(|(at, _)| at).chain([folder.len()]) {
        no_link(&library.root.join(&folder[..end]))?;
    }
    let about = fs::symlink_metadata(&sources);
    if !about.is_ok_and(|about| about.is_dir()) {
        let message = format!("the library `{}` has no folder `{folder}`", library.name);
        return Err(problem("library-files", &library.root.join(manifest::FILE), message));
    }
    let mut found: Vec<Entry> = Vec::new();
    let mut folders = vec![String::new()];
    while let Some(below) = folders.pop() {
        let folder = sources.join(&below);
        let unreadable = |path: &Path, err: &io::Error| {
            problem("library-files", path, format!("could not read `{}`: {}", path.display(), why_unreadable(err)))
        };
        for entry in fs::read_dir(&folder).map_err(|err| unreadable(&folder, &err))? {
            let entry = entry.map_err(|err| unreadable(&folder, &err))?;
            // This is about the entry itself, and doesn't follow a link.
            let about = entry.metadata().map_err(|err| unreadable(&entry.path(), &err))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_hidden = name.starts_with('.');
            let path = if below.is_empty() { name } else { format!("{below}/{name}") };
            let kind = match about.file_type() {
                kind if kind.is_symlink() => Kind::Link,
                kind if kind.is_dir() => Kind::Folder,
                kind if kind.is_file() => Kind::File(about.len()),
                _ => Kind::Other,
            };
            if kind == Kind::Folder && !is_hidden {
                folders.push(path.clone());
            }
            found.push(Entry::new(path, kind));
            if found.len() > MAX_ENTRIES {
                let message = format!("the library `{}` has more than {MAX_ENTRIES} files and folders", library.name);
                return Err(problem("library-files", &sources, message));
            }
        }
    }
    found.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(found)
}

/// Stands for the place in a message of `check_names`.
pub const SHOWN: &str = "\u{0}";

/// Which files in a folder belong to a library.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Which {
    /// The `.kr` files, in `src`.
    Kraken,
    /// All of them, in a folder with C code. Nobody knows which ones a C file includes.
    All,
}

/// Checks the names below a folder of a library, and returns the files that belong to it. An error has the path, and a message
/// with [`SHOWN`] for it.
pub fn check_names<'a>(library: &str, top: &str, entries: &'a [Entry], which: Which) -> Result<Vec<&'a str>, (String, String)> {
    // What is in a hidden folder is never used, but the folder itself could be a link.
    let seen = entries.iter().filter(|entry| !entry.path.rsplit_once('/').is_some_and(|(folder, _)| is_hidden(folder)));
    let seen: Vec<&Entry> = seen.collect();
    let find = |kind: Kind| seen.iter().find(|entry| entry.kind == kind);
    if let Some(link) = find(Kind::Link) {
        return Err((link.path.clone(), format!("`{SHOWN}` is a link, and a library can't have links")));
    }
    if let Some(other) = find(Kind::Submodule) {
        return Err((other.path.clone(), format!("`{SHOWN}` is another repository (a submodule), and a library can't have one in `{top}`")));
    }
    let belongs = |path: &str| which == Which::All || path.ends_with(".kr");
    let counts = |entry: &&&Entry| !is_hidden(&entry.path) && (entry.kind == Kind::Folder || belongs(&entry.path));
    let (mut files, mut bytes) = (Vec::new(), 0);
    let mut folders: BTreeMap<&str, BTreeSet<(&str, bool)>> = BTreeMap::new();
    for entry in seen.iter().filter(counts) {
        match entry.kind {
            _ if which == Which::Kraken && entry.path.rsplit('/').next() == Some("main.kr") => return Err((entry.path.clone(), is_no_library(library))),
            Kind::File(length) => {
                files.push(&entry.path[..]);
                bytes += length;
            }
            Kind::Folder => {}
            _ => return Err((entry.path.clone(), format!("`{SHOWN}` is not an ordinary file"))),
        }
        // In a commit that somebody made by hand, a folder can be in a path without an entry of its own.
        let (mut path, mut is_folder) = (&entry.path[..], entry.kind == Kind::Folder);
        while !path.is_empty() {
            let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
            folders.entry(folder).or_default().insert((name, is_folder));
            (path, is_folder) = (folder, true);
        }
    }
    for (folder, names) in folders {
        if let Some(why) = wrong_names(names.into_iter().map(|(name, _)| name.to_string()).collect()) {
            return Err((folder.to_string(), format!("{why} in `{SHOWN}`")));
        }
    }
    if files.len() > MAX_FILES || bytes > MAX_BYTES {
        let most = format!("{MAX_FILES} files and {} MB", MAX_BYTES / 1_000_000);
        return Err((String::new(), format!("`{SHOWN}` is too large, because a library can have at most {most} there")));
    }
    Ok(files)
}

/// `SHOWN` is the `main.kr`. In its own folder, the library has no name here.
fn is_no_library(library: &str) -> String {
    let library = if library.is_empty() { "this".to_string() } else { format!("`{library}`") };
    format!("{library} is a program and not a library, because it has `{SHOWN}`")
}

fn is_hidden(path: &str) -> bool {
    path.split('/').any(|part| part.starts_with('.'))
}

/// Looks for names in one folder that aren't the same on every system.
pub fn wrong_names(mut names: Vec<String>) -> Option<String> {
    if let Some(name) = names.iter().find(|name| !manifest::is_plain(name)) {
        let name = name.escape_debug();
        return Some(format!("a library can't have the name `{name}`, only letters, digits, `_`, `-` and `.`,"));
    }
    // `names.kr` and `names/` would be the same module in a program.
    let module = |name: &str| name.strip_suffix(".kr").unwrap_or(name).to_ascii_lowercase();
    names.sort_by_key(|name| (module(name), name.clone()));
    let same = names.windows(2).find(|two| module(&two[0]) == module(&two[1]))?;
    Some(format!("a library can't have both `{}` and `{}`", same[0], same[1]))
}

/// Looks for two paths that lead to the same place on a Mac, such as `C/red.c` and `c/red.c`, and says so.
pub fn same_on_a_mac<'a>(paths: impl Iterator<Item = &'a str>) -> Option<String> {
    let mut known: BTreeMap<String, &str> = BTreeMap::new();
    for path in paths {
        for end in path.match_indices('/').map(|(at, _)| at).chain([path.len()]) {
            let first = *known.entry(path[..end].to_ascii_lowercase()).or_insert(&path[..end]);
            if *first != path[..end] {
                return Some(format!("a library can't have both `{first}` and `{}`, because they are the same on a Mac", &path[..end]));
            }
        }
    }
    None
}

/// The headers after `extern "C" from` in a file, each with its place.
fn headers_in(text: &str) -> Vec<(String, Span)> {
    if !text.contains("extern") {
        return Vec::new();
    }
    let (tokens, _) = lexer::lex_with_recovery(text);
    let (program, _) = parser::parse_with_recovery(&tokens);
    let header = |item: Item| if let Item::Extern(block) = item { Some((block.header.name, block.header.span)) } else { None };
    program.items.into_iter().filter_map(header).collect()
}

/// Reports a header that leads out of the library, also in a file that nobody imports.
pub fn check_headers(root: &Path, file: PathBuf, text: &str) -> Result<(), Problem> {
    let is_inside = |header: &str| Path::new(header).components().all(|part| matches!(part, Component::Normal(_) | Component::CurDir));
    let Some((header, span)) = headers_in(text).into_iter().find(|(header, _)| !is_inside(header)) else { return Ok(()) };
    let message = format!("the C header \"{}\" can't be a part of a library", header.escape_debug());
    let help = "name it from one of the folders in `include` in `[c]`, or from a folder of the system";
    let mistake = Diagnostic::error(message, span).with_code("library-with-c").with_help(help);
    Err(in_file(root.to_path_buf(), file, text, vec![mistake]))
}

fn is_a_program(root: &Path, main: &Path) -> Problem {
    problem("library-files", main, is_no_library(&root.display().to_string()).replace(SHOWN, &main.display().to_string()))
}

fn no_link(path: &Path) -> Result<(), Problem> {
    let is_link = fs::symlink_metadata(path).is_ok_and(|about| about.is_symlink());
    if is_link { Err(is_a_link(path)) } else { Ok(()) }
}

fn is_a_link(path: &Path) -> Problem {
    let message = format!("`{}` is a link, and a library can't have links", path.display());
    problem("library-files", path, message)
}

pub fn problem(code: &'static str, file: &Path, message: String) -> Problem {
    Problem::Other { code, file: file.display().to_string(), message, help: None }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_are_the_same_on_a_mac() {
        let wrong = |names: &[&str]| wrong_names(names.iter().map(|name| name.to_string()).collect());
        assert_eq!(wrong(&["a.kr", "b.kr", "a_b", "x-1.kr", "c"]), None);
        for names in [&["a.kr", "A.kr"][..], &["names", "x.kr", "Names"], &["names.kr", "names"], &["B", "a", "b.kr"]] {
            assert!(wrong(names).is_some_and(|why| why.starts_with("a library can't have both")), "{names:?}");
        }
        // The order on the disk doesn't matter.
        assert_eq!(wrong(&["a.kr", "A.kr"]), wrong(&["A.kr", "a.kr"]));
        for name in ["é.kr", "e\u{301}.kr", "a b", "a\nb.kr", "a\\b.kr", "\u{202e}rk.a", "a\u{1b}[2J.kr"] {
            let why = wrong(&["a.kr", name]).expect(name);
            assert!(!why.contains(char::is_control) && why.contains("only letters, digits"), "{why}");
        }
    }
}
