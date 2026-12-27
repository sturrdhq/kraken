//! The libraries of a program: the folders that `[dependencies]` in its `kraken.toml` names, and the ones that those
//! libraries name in turn.
//!
//! Nothing of a library runs here, and nothing outside of its folder is read. Its files follow rules that hold on every
//! system: no links, no names that a Mac can't tell apart, and no C.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crate::ast::Item;
use crate::diagnostics::why_unreadable;
use crate::manifest::{self, Dependency, Manifest, Problem, SOURCES, in_file};
use crate::span::Diagnostic;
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
    /// What the paths of its modules start with inside of the compiler: `colors`, or `colors/0util` for the `util` that
    /// `colors` needs. No module can have a name with a digit in front, so this is never the path of another one. It only
    /// depends on the words, so it is the same on every computer.
    pub path: String,
    /// What it calls itself. In its own files, this leads to the ones directly in `src`.
    pub own_name: String,
    pub words: Words,
}

/// At most this many libraries in one program.
const MAX_LIBRARIES: usize = 500;

/// Finds all libraries of a project. If several ways lead to one, the shortest gives it its path, and of those the first
/// in the alphabet. After a problem, it says which word of the project leads there.
pub fn of(project: &Manifest) -> Result<(Words, Vec<Library>), (String, Problem)> {
    let mut words = Words::new();
    let mut libraries: Vec<Library> = Vec::new();
    // Two paths can lead to one folder, also with other capitals on a Mac.
    let mut known: HashMap<(u64, u64), Option<usize>> = HashMap::new();
    if project.entry.is_none() {
        known.extend(id(&project.root).map(|id| (id, None)));
    }
    // Who needs it, the word of the project that leads there, and what is needed.
    let needs = |by: Option<usize>, first: Option<&str>, all: &[Dependency]| {
        let need = |one: &Dependency| (by, first.unwrap_or(&one.name).to_string(), one.clone());
        all.iter().map(need).collect::<Vec<_>>()
    };
    let mut left = VecDeque::from(needs(None, None, &project.dependencies));
    while let Some((by, first, Dependency { name, folder, .. })) = left.pop_front() {
        let id = id(&folder);
        let found = match id.and_then(|id| known.get(&id)) {
            Some(found) => *found,
            None => {
                let new = Some(libraries.len());
                let (library, more) = open(&name, folder, by.map(|by| &libraries[by])).map_err(|problem| (first.clone(), problem))?;
                known.extend(id.map(|id| (id, new)));
                left.extend(needs(new, Some(&first), &more));
                libraries.push(library);
                new
            }
        };
        if libraries.len() > MAX_LIBRARIES {
            let message = format!("this program needs more than {MAX_LIBRARIES} libraries");
            return Err((first, problem("too-many-libraries", &project.root.join(manifest::FILE), message)));
        }
        match by {
            Some(by) => libraries[by].words.insert(name, found),
            None => words.insert(name, found),
        };
    }
    Ok((words, libraries))
}

fn id(folder: &Path) -> Option<(u64, u64)> {
    fs::metadata(folder.join(".")).ok().map(|about| (about.dev(), about.ino()))
}

/// Reads the `kraken.toml` of a library and checks its files.
fn open(word: &str, folder: PathBuf, by: Option<&Library>) -> Result<(Library, Vec<Dependency>), Problem> {
    no_link(&folder.join(manifest::FILE))?;
    let main = folder.join(SOURCES).join("main.kr");
    let is_program = fs::symlink_metadata(&main).is_ok();
    let manifest = manifest::load_library(folder.clone(), word).map_err(|problem| {
        // The `kraken.toml` of a program can miss what only a library needs.
        if is_program && !problem.is_newer_kraken() { is_a_program(&folder, &main) } else { problem }
    })?;
    check(&manifest)?;
    let library = Library {
        name: word.to_string(),
        version: manifest.version,
        kraken: manifest.kraken.unwrap_or_default(),
        path: by.map_or(word.to_string(), |by| format!("{}/0{word}", by.path)),
        own_name: manifest.name,
        folder: manifest.root,
        words: Words::new(),
    };
    Ok((library, manifest.dependencies))
}

/// The first file of a library, to open it with all others.
pub fn first_file(library: &Manifest) -> Option<PathBuf> {
    fn first_in(folder: &Path) -> Option<PathBuf> {
        let entries = fs::read_dir(folder).into_iter().flatten().flatten();
        let mut paths: Vec<PathBuf> = entries.map(|entry| entry.path()).collect();
        paths.retain(|path| !path.file_name().is_some_and(|name| name.to_string_lossy().starts_with('.')));
        paths.sort();
        let is_code = |path: &&PathBuf| path.extension().is_some_and(|end| end == "kr") && path.is_file();
        let direct = paths.iter().find(is_code).cloned();
        direct.or_else(|| paths.iter().filter(|path| path.is_dir()).find_map(|folder| first_in(folder)))
    }
    first_in(&library.top)
}

/// The most files and bytes that a library can have.
const MAX_FILES: usize = 2000;
const MAX_BYTES: u64 = 20_000_000;

/// Checks the files below `src` of a library. This is also done in its own folder, so whoever writes it sees the
/// mistakes first.
pub fn check(library: &Manifest) -> Result<(), Problem> {
    let sources = library.root.join(SOURCES);
    no_link(&library.root.join(manifest::FILE))?;
    no_link(&sources)?;
    let about = fs::symlink_metadata(&sources);
    if !about.is_ok_and(|about| about.is_dir()) {
        let message = format!("the library `{}` has no folder `{SOURCES}`", library.name);
        return Err(problem("library-files", &library.root.join(manifest::FILE), message));
    }
    // First only the names. No file is read before it is clear that all of them belong to the library.
    let (mut files, mut bytes) = (Vec::new(), 0);
    let mut folders = vec![sources];
    while let Some(folder) = folders.pop() {
        let entries = fs::read_dir(&folder).and_then(Iterator::collect::<Result<Vec<_>, _>>);
        let entries = entries.map_err(|err| {
            problem("library-files", &folder, format!("could not read `{}`: {}", folder.display(), why_unreadable(&err)))
        })?;
        let mut names = Vec::new();
        for entry in entries {
            let path = entry.path();
            // This is about the entry itself, and doesn't follow a link.
            let about = entry.metadata().map_err(|err| {
                problem("library-files", &path, format!("could not read `{}`: {}", path.display(), why_unreadable(&err)))
            })?;
            if about.is_symlink() {
                return Err(is_a_link(&path));
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_code = about.is_file() && name.ends_with(".kr");
            if name.ends_with(".kr") && !is_code && !about.is_dir() {
                let message = format!("`{}` is not an ordinary file", path.display());
                return Err(problem("library-files", &path, message));
            }
            if name.starts_with('.') || !is_code && !about.is_dir() {
                continue;
            }
            if name == "main.kr" {
                return Err(is_a_program(&library.root, &path));
            }
            if about.is_dir() {
                folders.push(path);
            } else {
                files.push(path);
                bytes += about.len();
            }
            names.push(name);
        }
        if let Some(why) = wrong_names(names) {
            return Err(problem("library-files", &folder, format!("{why} in `{}`", folder.display())));
        }
        if files.len() > MAX_FILES || bytes > MAX_BYTES {
            let most = format!("{MAX_FILES} files and {} MB", MAX_BYTES / 1_000_000);
            let message = format!("the library `{}` is too large: it can have at most {most} in `{SOURCES}`", library.name);
            return Err(problem("library-files", &library.root.join(SOURCES), message));
        }
    }
    files.sort();
    files.into_iter().try_for_each(|file| refuse_c(&library.root, file))
}

/// Looks for names in one folder that aren't the same on every system.
fn wrong_names(mut names: Vec<String>) -> Option<String> {
    let is_plain = |name: &&String| name.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b));
    if let Some(name) = names.iter().find(|name| !is_plain(name)) {
        let name = name.escape_debug();
        return Some(format!("a library can't have the name `{name}`, only letters, digits, `_`, `-` and `.`,"));
    }
    // `names.kr` and `names/` would be the same module in a program.
    let module = |name: &str| name.strip_suffix(".kr").unwrap_or(name).to_ascii_lowercase();
    names.sort_by_key(|name| (module(name), name.clone()));
    let same = names.windows(2).find(|two| module(&two[0]) == module(&two[1]))?;
    Some(format!("a library can't have both `{}` and `{}`", same[0], same[1]))
}

/// Reports `extern "C"`, also in a file that nobody imports.
fn refuse_c(root: &Path, file: PathBuf) -> Result<(), Problem> {
    let text = fs::read_to_string(&file).map_err(|err| {
        problem("library-files", &file, format!("could not read `{}`: {}", file.display(), why_unreadable(&err)))
    })?;
    if !text.contains("extern") {
        return Ok(());
    }
    let (tokens, _) = lexer::lex_with_recovery(&text);
    let (program, _) = parser::parse_with_recovery(&tokens);
    let mut blocks = program.items.iter().filter_map(|item| match item {
        Item::Extern(block) => Some(block.span),
        _ => None,
    });
    let Some(span) = blocks.next() else { return Ok(()) };
    let mistake = Diagnostic::error("a library can't use C yet", span).with_code("library-with-c");
    let help = "move this file into the program, and give the library what it needs as an argument";
    Err(in_file(root.to_path_buf(), file, &text, vec![mistake.with_help(help)]))
}

fn is_a_program(root: &Path, main: &Path) -> Problem {
    let message = format!("`{}` is a program and not a library, because it has a `main.kr`", root.display());
    problem("library-files", main, message)
}

fn no_link(path: &Path) -> Result<(), Problem> {
    let is_link = fs::symlink_metadata(path).is_ok_and(|about| about.is_symlink());
    if is_link { Err(is_a_link(path)) } else { Ok(()) }
}

fn is_a_link(path: &Path) -> Problem {
    let message = format!("`{}` is a link, and a library can't have links", path.display());
    problem("library-files", path, message)
}

fn problem(code: &'static str, file: &Path, message: String) -> Problem {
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
