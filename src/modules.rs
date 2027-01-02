//! Finds and reads the files of a program.
//!
//! `import "net/http"` leads to the folder `net/http` below the program's top folder, whichever file
//! it is written in. All `.kr` files in that folder are one module. A file directly in the top folder
//! is a module by itself, so running one file never reads the ones next to it.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::{fs, io};

use crate::ast::{Ident, Import, Item, Program, TypeExpr, TypeKind};
use crate::c_code::Settings;
use crate::diagnostics::{self, ColorMode, suggest_similar, why_unreadable};
use crate::lint::Style;
use crate::names::{EXAMPLE, Named};
use crate::libraries::{self, Library, Words};
use crate::manifest::Manifest;
use crate::reach::{self, Part};
use crate::{checker, examples, lexer, manifest, names, parser, slips, stdlib};
use crate::span::{Diagnostic, LabelStyle, SourceFile, Span};
use crate::token::{Token, TokenKind};
use crate::types::TypeRegistry;

/// Text that is used in place of what is on disk, such as a file that isn't saved yet in the editor.
/// The paths have to start the same way as the path of the opened file.
pub type Unsaved = HashMap<PathBuf, String>;

/// Every file that a program needs.
#[derive(Debug, Default)]
pub struct Project {
    /// The folder that the paths after `import` start from.
    pub top: PathBuf,
    /// The opened file is the first one.
    pub files: Vec<LoadedFile>,
    /// The module of the opened file is the first one.
    pub modules: Vec<Module>,
    /// What the `kraken.toml` of the project names, and what those libraries need. Empty if nothing imports one.
    pub libraries: Vec<Library>,
    /// The words for libraries in the files of the project itself.
    pub words: Words,
    /// What the project calls itself, if it is a library.
    pub own_name: Option<String>,
    /// Why the libraries can't be used. Every import of one is a mistake then.
    pub library_problem: Option<Box<manifest::Problem>>,
}

#[derive(Debug)]
pub struct LoadedFile {
    pub path: PathBuf,
    pub source: SourceFile,
    /// The position of its first byte. All files share one range of positions, so a `Span` also says
    /// which file it is in. The opened file starts at 0. There is a gap between two files, so the end
    /// of one is never the start of the next.
    pub start: usize,
    /// Where its module is in `Project::modules`.
    pub module: usize,
    /// The file as it is written. After a mistake, it holds the part that could be read.
    pub program: Program,
    /// The module that each of `program.imports` leads to, if it was found.
    pub imports: Vec<Option<usize>>,
    /// Mistakes in how the file is written and in what it imports.
    pub errors: Vec<Diagnostic>,
}

#[derive(Debug)]
pub struct Module {
    /// The path that `import` uses for it, such as `net/http`. In a library, `Library::path` is in front.
    pub path: String,
    /// Where its files are in `Project::files`, in the order of their names.
    pub files: Vec<usize>,
    /// Where its library is in `Project::libraries`. None for the project itself and for the standard library.
    pub library: Option<usize>,
}

impl Module {
    /// Its path for a reader, such as `util/names` for one of a library `util`.
    pub fn shown(&self) -> &str {
        names::shown_path(&self.path)
    }
}

impl Project {
    /// The file that a position is in.
    pub fn file_at(&self, position: usize) -> &LoadedFile {
        // Files are added one after the other, so their starts are in order.
        let after = self.files.partition_point(|f| f.start <= position);
        &self.files[after.saturating_sub(1)]
    }

    pub fn errors(&self) -> impl Iterator<Item = &Diagnostic> {
        self.files.iter().flat_map(|f| &f.errors)
    }

    /// The modules with an `impl` for a type from somewhere else that come with this one, which can be the module itself. Such
    /// an `impl` counts in the whole program, also in a file that has nothing to do with it.
    pub fn with_impls_for_others(&self, module: usize) -> Vec<usize> {
        let mut found = vec![module];
        let mut next = 0;
        while let Some(&module) = found.get(next) {
            next += 1;
            let files = self.modules[module].files.iter().map(|&file| &self.files[file]);
            for to in files.flat_map(|file| file.imports.iter().flatten()) {
                if !found.contains(to) {
                    found.push(*to);
                }
            }
        }
        found.retain(|&module| self.has_impl_for_others(module));
        found.sort_unstable();
        found
    }

    fn has_impl_for_others(&self, module: usize) -> bool {
        let items = || self.modules[module].files.iter().flat_map(|&file| &self.files[file].program.items);
        let is_own = |ty: &TypeExpr| {
            let declares = |item: &Item| match item {
                Item::Struct(s) => Some(s.name.name.as_str()) == ty.item_name(),
                Item::Enum(e) => Some(e.name.name.as_str()) == ty.item_name(),
                _ => false,
            };
            // `colors.Color` is the one of `colors`, also if this module has a `Color` too.
            !matches!(ty.kind, TypeKind::Qualified { .. }) && items().any(declares)
        };
        items().any(|item| matches!(item, Item::Impl(i) if !is_own(&i.ty)))
    }

    /// Checks all files as one program, and returns that program too. The mistakes are the ones that
    /// loading didn't report. With mistakes in `errors()`, they can be a consequence of those.
    ///
    /// A function of the standard library that the program can't call is only known by its first line. So the lowered program is
    /// only complete after `remove_unused_std`.
    pub fn check(&self) -> (Program, TypeRegistry, Vec<Diagnostic>) {
        self.check_with(true)
    }

    /// The same, with everything that is in the functions of the standard library.
    pub fn check_all(&self) -> (Program, TypeRegistry, Vec<Diagnostic>) {
        self.check_with(false)
    }

    fn check_with(&self, only_used: bool) -> (Program, TypeRegistry, Vec<Diagnostic>) {
        let has_list = self.libraries.iter().any(|library| library.uses.is_some());
        if !has_list && !self.files.iter().any(|file| file.path.starts_with("<std>")) {
            let (program, errors) = names::join(self);
            return self.check_joined(program, errors);
        }
        let (mut program, items, errors) = names::join_with_names(self, false);
        if only_used {
            program.left_out = Some(names::left_out(self, &items));
        }
        // Most programs don't need the names after this, so their memory is free for the check.
        let items = has_list.then_some(items);
        let (program, registry, mut errors) = self.check_joined(program, errors);
        // With mistakes, the lists could have gaps.
        if let Some(items) = items.filter(|_| errors.is_empty() && self.errors().next().is_none()) {
            errors = self.reaches_more(&items).into_iter().map(|(_, error)| error).collect();
        }
        (program, registry, errors)
    }

    /// What libraries can reach without a word about it in `kraken.lock`. The files are the ones that were checked when
    /// it was written, so somebody changed it by hand, or this Kraken finds more. Each comes with its place in `libraries`.
    fn reaches_more(&self, items: &[Named]) -> Vec<(usize, Diagnostic)> {
        let mut errors = Vec::new();
        for list in reach::lists(self, items, &Settings::default()) {
            let Part::Library(library) = list.part else { continue };
            let Library { name, version, uses: Some(uses), .. } = &self.libraries[library] else { continue };
            for kind in list.kinds().into_iter().filter(|kind| !uses.contains(kind)) {
                let Some(found) = list.reaches.iter().find(|found| found.kind == kind) else { continue };
                // What only its `kraken.toml` names has no place in a file of the program.
                let first = self.files.iter().find(|file| self.modules[file.module].library == Some(library));
                let place = found.places.first().copied().or_else(|| Some(first?.start)).unwrap_or_default();
                let place = Span::new(place, place);
                let message = format!("`kraken.lock` doesn't say that `{name}` {version} can reach {}", kind.shown());
                let note = "either somebody changed `kraken.lock`, or this Kraken finds more than the one that wrote it";
                let help = "run `kraken add`, which asks before it changes that";
                let error = Diagnostic::error(message, place).with_code("library-reach").with_note(note).with_help(help);
                errors.push((library, error));
            }
        }
        errors
    }

    /// The same without the types, for the editor. None if a mistake is in the way.
    pub fn more_than_in_lock(&self) -> Option<Vec<(usize, Diagnostic)>> {
        let (_, items, errors) = names::join_with_names(self, false);
        (errors.is_empty() && self.errors().next().is_none()).then(|| self.reaches_more(&items))
    }

    /// The same as `check`, and all items with the names in them, for `reach::lists`. `with_tests` adds the tests of every file to
    /// them, and the mistakes in the names there.
    pub fn check_with_names(&self, with_tests: bool) -> (Program, TypeRegistry, Vec<Named>, Vec<Diagnostic>) {
        let (program, items, errors) = names::join_with_names(self, with_tests);
        let (program, registry, errors) = self.check_joined(program, errors);
        (program, registry, items, errors)
    }

    fn check_joined(&self, mut program: Program, mut errors: Vec<Diagnostic>) -> (Program, TypeRegistry, Vec<Diagnostic>) {
        let (mut registry, mut found) = checker::check_with_recovery(&program);
        if let Some(missed) = &registry.missed {
            names::note_missed(missed);
            program.left_out = None;
            (registry, found) = checker::check_with_recovery(&program);
        }
        errors.extend(found);
        checker::drop_consequences(&mut errors);
        let files: Vec<_> = self.files.iter().map(|file| (&file.source, file.start)).collect();
        for error in &mut errors {
            names::show(self, error);
            names::show_types_as_written(error, |position| {
                let file = self.file_at(position);
                (file.source.src.as_str(), file.start)
            });
            // Nobody can change a line in a library.
            let in_library = |at: usize| {
                let file = self.file_at(at);
                file.path.starts_with("<std>") || self.modules[file.module].library.is_some()
            };
            if error.change.iter().any(|(place, _)| in_library(place.start)) {
                error.change.clear();
            }
            checker::without_semicolon(error, |position| {
                let file = self.file_at(position);
                (file.source.src.as_str(), file.start)
            });
            diagnostics::show_change(error, &files);
            self.show_own_code_first(error);
        }
        let mut seen = HashSet::new();
        errors.retain(|error| seen.insert((error.span, error.message.clone())));
        self.say_written_for(errors.iter_mut().map(|error| (self.file_at(error.span.start).module, error)));
        (program, registry, errors)
    }

    /// A mistake in the generic code of a library comes from a line outside of it, which has types that don't fit. That line is
    /// the one to change, so it is shown first.
    fn show_own_code_first(&self, error: &mut Diagnostic) {
        let library = |at: usize| {
            let file = self.file_at(at);
            (file.path.starts_with("<std>"), self.modules[file.module].library)
        };
        let there = error.span;
        let Some(origin) = error.origin.filter(|origin| library(origin.start) != library(there.start)) else { return };
        if library(there.start) == (false, None) || library(origin.start).0 {
            return;
        }
        for label in &mut error.labels {
            label.style = if label.span == origin { LabelStyle::Primary } else { LabelStyle::Secondary };
        }
        if error.labels.iter().all(|label| label.span != there) {
            *error = std::mem::replace(error, Diagnostic::error("", there)).with_label(there, "needed here in the library");
        }
        (error.span, error.origin) = (origin, None);
    }

    /// Adds to the first mistake in each library that it was written for an older Kraken.
    fn say_written_for<'a>(&self, errors: impl Iterator<Item = (usize, &'a mut Diagnostic)>) {
        let mut said = HashSet::new();
        for (module, error) in errors {
            let Some(library) = self.modules[module].library.filter(|library| said.insert(*library)) else { continue };
            let Library { name, version, kraken, .. } = &self.libraries[library];
            if manifest::is_older(kraken) {
                let this = manifest::THIS_KRAKEN;
                let note = format!("the library `{name}` {version} was written for Kraken {kraken}, and this is Kraken {this}");
                error.notes.push(note);
            }
        }
    }

    /// What an `import` in the module `from` writes to get the module `to`. None if it can't.
    pub fn import_path(&self, from: usize, to: usize) -> Option<String> {
        let (from, to) = (self.modules[from].library, &self.modules[to]);
        let Some(library) = to.library else {
            let first = to.path.split('/').next().unwrap_or_default();
            let is_possible = from.is_none() && !self.words.contains_key(first);
            return (is_possible || to.path.starts_with("std/")).then(|| to.path.clone());
        };
        let rest = to.path[self.libraries[library].path.len()..].trim_start_matches('/');
        let own = &self.libraries[library].own_name;
        if from == Some(library) {
            return Some(if rest.is_empty() { own.clone() } else { rest.to_string() });
        }
        let words = from.map_or(&self.words, |from| &self.libraries[from].words);
        let (word, _) = words.iter().find(|(_, found)| **found == Some(library))?;
        Some(if rest.is_empty() { word.clone() } else { format!("{word}/{rest}") })
    }

    /// Writes a mistake out with the file and line it is on, and with every other place it points at.
    #[allow(dead_code)]
    pub fn render(&self, diagnostic: &Diagnostic) -> String {
        self.render_with(diagnostic, &ColorMode::Never.style(false))
    }

    /// The same, in the colours of a terminal.
    pub fn render_with(&self, diagnostic: &Diagnostic, style: &Style) -> String {
        let files: Vec<_> = self.files.iter().map(|file| (&file.source, file.start)).collect();
        diagnostics::render(diagnostic, &files, style)
    }

    /// The files with the names that a running program shows, each with the position of its first byte.
    ///
    /// The program can run on another computer. So in a project, a name starts from the folder of the project, and
    /// it is never the full path.
    pub fn shown_sources(&self) -> Vec<(SourceFile, usize)> {
        let in_project = self.top.ancestors().find(|folder| folder.join(manifest::FILE).is_file());
        let shown = |file: &LoadedFile| {
            let path = file.path.as_path();
            if let Ok(bundled) = path.strip_prefix("<std>") {
                return Path::new("std").join(bundled);
            }
            if let Some(path) = self.in_library(file) {
                return path;
            }
            let folder = in_project.or(path.is_absolute().then_some(&self.top));
            folder.and_then(|folder| path.strip_prefix(folder).ok()).unwrap_or(path).to_path_buf()
        };
        let named = |file: &LoadedFile| {
            let mut source = file.source.clone();
            source.name = shown(file).to_string_lossy().into_owned();
            (source, file.start)
        };
        self.files.iter().map(named).collect()
    }

    /// The path of a file in a library: `colors/src/names.kr`.
    pub fn in_library(&self, file: &LoadedFile) -> Option<PathBuf> {
        let library = &self.libraries[self.modules.get(file.module)?.library?];
        Some(Path::new(&library.name).join(file.path.strip_prefix(&library.folder).ok()?))
    }

    /// `src/main.kr:3:5`.
    pub fn place(&self, position: usize) -> String {
        let file = self.file_at(position);
        file.source.place(position - file.start)
    }
}

/// Reads a file and everything it imports.
///
/// Only a problem with reading that first file is returned as an error. Everything else is in
/// `LoadedFile::errors`, and the rest of the program is still loaded.
pub fn load(path: &Path, unsaved: &Unsaved) -> io::Result<Project> {
    Ok(start(path, unsaved)?.finish())
}

/// The same for a program. If its `kraken.toml` was read just now, it isn't read again.
pub fn load_program(path: &Path, manifest: Option<&Manifest>) -> io::Result<Project> {
    let unsaved = Unsaved::new();
    let mut loader = start(path, &unsaved)?;
    loader.manifest = manifest;
    Ok(loader.finish())
}

/// Reads the same files as `load`, and then every other `.kr` file below the top folder. A folder
/// with its own `main.kr` is another program, so it is left out.
#[allow(dead_code)]
pub fn load_all(path: &Path, unsaved: &Unsaved) -> io::Result<Project> {
    let mut loader = start(path, unsaved)?;
    loader.follow_imports();
    loader.add_the_rest();
    Ok(loader.finish())
}

/// Reads the same files as `load_all`, and then all files of the libraries.
pub fn load_with_libraries(path: &Path, unsaved: &Unsaved) -> io::Result<Project> {
    let mut loader = start(path, unsaved)?;
    loader.follow_imports();
    loader.add_the_rest();
    loader.look_for_libraries();
    loader.add_libraries(|_| true);
    Ok(loader.finish())
}

/// Where an example would be if it were a file.
pub const EXAMPLES: &str = "target/example";

/// Reads examples in the comments of a library, and what they import. Each is a file of its own, in a folder that isn't there, so
/// no other file is beside it. With its text comes the file that the comment is in, and `library` is the project for a file that
/// uses it.
pub fn load_examples(examples: Vec<(&str, String)>, library: &Manifest) -> Project {
    let unsaved = Unsaved::new();
    let mut loader = Loader::new(&unsaved);
    loader.manifest = Some(library);
    let folder = library.root.join(EXAMPLES);
    for (i, (shown, text)) in examples.into_iter().enumerate() {
        let name = format!("{EXAMPLE}{i}");
        let module = loader.start_module(Place::of_project(name.clone()));
        let mut file = loader.parse_as(folder.join(name + ".kr"), text, module, examples::parse);
        file.source.name = shown.to_string();
        loader.project.modules[module].files = vec![loader.project.files.len()];
        loader.project.files.push(file);
    }
    loader.project.top = folder;
    loader.finish()
}

/// All files of the ones from git, without a program that uses them. The first file is an empty one.
pub fn load_libraries(libraries: Vec<Library>) -> Project {
    let unsaved = Unsaved::new();
    let mut loader = Loader::new(&unsaved);
    loader.looked_for_libraries = true;
    loader.project.libraries = libraries;
    let opened = loader.parse(PathBuf::new(), String::new(), 0);
    loader.project.files.push(opened);
    loader.add_module(Place::of_project(String::new()), Vec::new());
    // Somebody can still be working on one in a folder.
    loader.add_libraries(|library| library.release.is_some());
    loader.finish()
}

fn start<'a>(path: &Path, unsaved: &'a Unsaved) -> io::Result<Loader<'a>> {
    let mut loader = Loader::new(unsaved);
    let text = loader.read(path)?;
    let opened = loader.parse(path.to_path_buf(), text, 0);
    let folder = path.parent().unwrap_or(Path::new("")).to_path_buf();
    // A file with `fn main` is a program of its own. Only in a library, all files belong together.
    let above = match has_main(&opened.program) {
        false => loader.top_above(&folder),
        true if path.ends_with("main.kr") || manifest::root_of(path).is_none() => None,
        true => loader.top_above(&folder).filter(|above| above.own_name.is_some()),
    };
    loader.project.own_name = above.as_ref().and_then(|above| above.own_name.clone());
    let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    loader.project.files.push(opened);
    match above {
        Some(Above { top, module, own_name }) if !module.is_empty() || own_name.is_some() => {
            loader.project.top = top;
            let files = loader.sources_in(&folder);
            loader.add_module(Place::of_project(module), files);
        }
        _ => {
            loader.project.top = folder;
            loader.add_module(Place::of_project(stem), Vec::new());
        }
    }
    Ok(loader)
}

/// The module with the traits that belong to the language, and the names that every file knows from it. It is loaded if
/// a file has one of these words.
pub const LANGUAGE_MODULE: &str = "std/traits";
pub const LANGUAGE_TRAITS: [&str; 4] = ["Debug", "From", "Equatable", "Hashable"];

/// True if `word` stands somewhere in this text by itself.
fn has_word(text: &str, word: &str) -> bool {
    let is_part = |c: char| c.is_alphanumeric() || c == '_';
    let mut places = text.match_indices(word);
    places.any(|(at, _)| !text[..at].ends_with(is_part) && !text[at + word.len()..].starts_with(is_part))
}

fn has_main(program: &Program) -> bool {
    let is_main = |item: &Item| matches!(item, Item::Fn(f) if f.name.name == "main");
    program.items.iter().any(is_main)
}

/// The names in a folder, with true for the ones that are folders themselves.
type Names = BTreeMap<String, bool>;

/// The folder above a file that imports start from.
struct Above {
    top: PathBuf,
    /// The path from there to the folder of the file.
    module: String,
    /// What the project calls itself, if it is a library.
    own_name: Option<String>,
}

/// Whose files an import is looked for in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Home {
    /// The project of the opened file.
    Project,
    /// One of `Project::libraries`.
    Library(usize),
    /// The standard library.
    Std,
}

/// A module, by the files that it belongs to and the path from there. The path is empty for the files directly in `src`
/// of a library.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Place {
    home: Home,
    path: String,
}

impl Place {
    fn of_project(path: String) -> Place {
        Place { home: Home::Project, path }
    }
}

struct Loader<'a> {
    unsaved: &'a Unsaved,
    project: Project,
    /// This is only done when a file imports something that isn't in the standard library.
    looked_for_libraries: bool,
    /// What an example or a test calls the library that it belongs to.
    own_word: Option<String>,
    /// Why the `kraken.toml` of the project can't be used, if it doesn't name libraries. That only matters for a module that
    /// isn't there, because it can be the library that an example belongs to.
    refused: Option<Box<manifest::Problem>>,
    /// The project, if it is known already.
    manifest: Option<&'a Manifest>,
    /// The places of `project.modules`.
    places: Vec<Place>,
    by_path: HashMap<String, usize>,
    /// Indices in `project.modules` that came from the bundled standard library.
    bundled: HashSet<usize>,
    folders: HashMap<PathBuf, Names>,
    /// What each module imports, or None if there is no such module. Only filled for suggestions.
    imports: HashMap<Place, Option<Vec<Place>>>,
    /// The position of the first byte of the next file.
    next_start: usize,
    /// How many files had their imports looked up.
    followed: usize,
}

/// Why a module isn't there.
enum Why {
    /// There is a file and a folder with this name.
    Ambiguous(String),
    /// There is a library with this name, and also this file or folder.
    AlsoLibrary { library: String, found: String },
    /// The libraries can't be used.
    NoLibraries,
    /// The own name of a library is in front of the path of one of its modules.
    OwnName(String),
    /// It is one file of a module.
    PartOf { module: String, source: String },
    /// This part of the path is a file, so nothing can be in it.
    FileNotFolder(String),
    /// Only upper and lower case are different. `fixed` is the path with the name that was found.
    OtherCase { found: String, fixed: String },
    /// This part of the path isn't in the folder.
    Missing { folder: PathBuf, part: usize },
    /// The folder has no `.kr` files.
    Empty(PathBuf),
}

impl<'a> Loader<'a> {
    fn new(unsaved: &'a Unsaved) -> Self {
        Loader {
            unsaved,
            project: Project::default(),
            looked_for_libraries: false,
            own_word: None,
            refused: None,
            manifest: None,
            places: Vec::new(),
            by_path: HashMap::new(),
            bundled: HashSet::new(),
            folders: HashMap::new(),
            imports: HashMap::new(),
            next_start: 0,
            followed: 0,
        }
    }
}

impl Loader<'_> {
    fn finish(mut self) -> Project {
        self.follow_imports();
        self.add_files_together();
        self.report_loops();
        let mut errors: Vec<_> = self.project.files.iter_mut().map(|file| std::mem::take(&mut file.errors)).collect();
        let modules = self.project.files.iter().map(|file| file.module);
        let all = modules.zip(&mut errors).flat_map(|(module, errors)| errors.iter_mut().map(move |error| (module, error)));
        self.project.say_written_for(all);
        let sources: Vec<_> = self.project.files.iter().map(|file| (&file.source, file.start)).collect();
        for (file, errors) in self.project.files.iter().zip(&mut errors) {
            // Nobody can change a line in a library.
            let is_library = file.path.starts_with("<std>") || self.project.modules[file.module].library.is_some();
            for error in errors {
                if is_library {
                    error.change.clear();
                }
                diagnostics::show_change(error, &sources);
            }
        }
        self.project.files.iter_mut().zip(errors).for_each(|(file, errors)| file.errors = errors);
        self.project
    }

    // --- files and folders ---

    fn read(&self, path: &Path) -> io::Result<String> {
        if let Some((library, inside)) = self.in_library(path)
            && let Some(text) = library.texts.get(inside)
            && (library.release.is_some() || !self.unsaved.contains_key(path))
        {
            return Ok(text.clone());
        }
        match self.unsaved.get(path) {
            Some(text) => Ok(text.clone()),
            None => fs::read_to_string(path),
        }
    }

    /// The library that a file or folder is in, and its path below the `src` there.
    fn in_library<'b>(&self, path: &'b Path) -> Option<(&Library, &'b Path)> {
        let inside = |library: &Library| path.strip_prefix(library.folder.join(manifest::SOURCES)).ok();
        self.project.libraries.iter().find_map(|library| Some((library, inside(library)?)))
    }

    /// What is in a folder. Empty if it isn't there or can't be read.
    ///
    /// Names are compared with this list. A Mac opens `HTTP/a.kr` for `http/a.kr`, but Linux doesn't,
    /// and a program has to mean the same on both.
    fn names_in(&mut self, folder: &Path) -> &Names {
        let mut unsaved = Some(self.unsaved);
        // The files of a library were checked, and one that wasn't there at that time doesn't count.
        let checked = self.in_library(folder).filter(|_| !self.folders.contains_key(folder)).map(|(library, inside)| {
            unsaved = unsaved.filter(|_| library.release.is_none());
            let mut names = Names::new();
            for rest in library.texts.keys().filter_map(|path| path.strip_prefix(inside).ok()) {
                let mut parts = rest.components();
                if let Some(Component::Normal(name)) = parts.next() {
                    names.insert(name.to_string_lossy().into_owned(), parts.next().is_some());
                }
            }
            names
        });
        self.folders.entry(folder.to_path_buf()).or_insert_with(|| {
            let is_checked = checked.is_some();
            let mut names = checked.unwrap_or_default();
            for entry in fs::read_dir(on_disk(folder)).into_iter().filter(|_| !is_checked).flatten().flatten() {
                if let Ok(name) = entry.file_name().into_string() {
                    let is_folder = entry.path().is_dir();
                    names.insert(name, is_folder);
                }
            }
            for path in unsaved.into_iter().flat_map(|unsaved| unsaved.keys()) {
                if path.starts_with("<std>") {
                    continue;
                }
                let Ok(rest) = path.strip_prefix(folder) else {
                    continue;
                };
                let mut parts = rest.components();
                if let Some(Component::Normal(name)) = parts.next() {
                    let is_folder = parts.next().is_some();
                    names.entry(name.to_string_lossy().into_owned()).or_insert(is_folder);
                }
            }
            names
        })
    }

    /// The `.kr` files directly in a folder, in the order of their names.
    fn sources_in(&mut self, folder: &Path) -> Vec<PathBuf> {
        let is_source = |name: &str| name.ends_with(".kr") && !name.starts_with('.');
        let names = self.names_in(folder).iter();
        names.filter(|(name, is_folder)| !**is_folder && is_source(name)).map(|(name, _)| folder.join(name)).collect()
    }

    /// Finds the nearest folder with a `main.kr`, or a `kraken.toml` whose entry folder contains
    /// `folder`, starting with this one and going up. Returns it with the path from there to here.
    /// The search ends at a folder with `.git`.
    fn top_above(&mut self, folder: &Path) -> Option<Above> {
        let mut top = folder.to_path_buf();
        let mut below: Vec<String> = Vec::new();
        loop {
            if self.names_in(&top).get("main.kr") == Some(&false) {
                below.reverse();
                return Some(Above { top, module: below.join("/"), own_name: None });
            }
            if self.names_in(&top).get("kraken.toml") == Some(&false)
                && let Ok(manifest) = crate::manifest::load(top.clone())
            {
                let entry_dir = &manifest.top;
                let mut abs_folder = top.clone();
                for part in below.iter().rev() {
                    abs_folder.push(part);
                }
                if let Ok(rest) = abs_folder.strip_prefix(entry_dir) {
                    let prefix: Vec<String> = rest
                        .components()
                        .filter_map(|c| match c {
                            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
                            _ => None,
                        })
                        .collect();
                    let own_name = manifest.entry.is_none().then(|| manifest.word());
                    return Some(Above { top: manifest.top, module: prefix.join("/"), own_name });
                }
            }
            if top.join(".git").exists() {
                return None;
            }
            if !matches!(top.components().next_back(), Some(Component::Normal(_))) {
                // `src/..` and an empty path don't say what the folder is called.
                top = fs::canonicalize(on_disk(&top)).ok()?;
            }
            below.push(top.file_name()?.to_string_lossy().into_owned());
            top.pop();
        }
    }

    fn parse(&mut self, path: PathBuf, text: String, module: usize) -> LoadedFile {
        self.parse_as(path, text, module, parser::parse_with_recovery)
    }

    fn parse_as(&mut self, path: PathBuf, text: String, module: usize, read: fn(&[Token]) -> (Program, Vec<Diagnostic>)) -> LoadedFile {
        let start = self.next_start;
        self.next_start += text.len() + 1;
        let (mut tokens, mut errors) = lexer::lex_with_recovery(&text);
        let mut repair = lexer::repair(&text, &errors);
        for token in &mut tokens {
            token.span = token.span.moved(start);
        }
        let of_new_text = match &mut repair {
            lexer::Repair::StillWrong(wrong) => &mut wrong[..],
            _ => &mut [],
        };
        for error in errors.iter_mut().chain(of_new_text) {
            error.each_place(|span| *span = span.moved(start));
        }
        let (program, mut wrong) = read(&tokens);
        slips::explain(&tokens, &mut wrong);
        let errors = lexer::to_show(errors, &wrong, &repair);
        LoadedFile {
            source: SourceFile::new(path.to_string_lossy(), text),
            path,
            start,
            module,
            imports: Vec::new(),
            program,
            errors,
        }
    }

    /// Adds a module and reads its files. The opened file is in the first module, and was read before.
    fn add_module(&mut self, place: Place, mut files: Vec<PathBuf>) -> usize {
        let module = self.start_module(place);
        let opened = self.project.files[0].path.clone();
        if module == 0 && !files.contains(&opened) {
            // On a Mac, it can be opened with the wrong upper and lower case.
            let real = fs::canonicalize(&opened).ok();
            files.retain(|file| real.is_none() || fs::canonicalize(file).ok() != real);
            files.push(opened.clone());
        }
        let mut found = Vec::new();
        for path in files {
            if module == 0 && path == opened {
                found.push(0);
                continue;
            }
            let file = match self.read(&path) {
                Ok(text) => self.parse(path, text, module),
                Err(err) => {
                    let mut file = self.parse(path, String::new(), module);
                    let place = Span::new(file.start, file.start);
                    let message = format!("could not read this file: {}", why_unreadable(&err));
                    file.errors.push(Diagnostic::error(message, place).with_code("unreadable-file"));
                    file
                }
            };
            found.push(self.project.files.len());
            self.project.files.push(file);
        }
        self.project.modules[module].files = found;
        module
    }

    /// Adds a module that has no files yet.
    fn start_module(&mut self, place: Place) -> usize {
        let module = self.project.modules.len();
        let path = self.full_path(&place);
        self.by_path.insert(path.clone(), module);
        let library = match place.home {
            Home::Library(library) => Some(library),
            Home::Project | Home::Std => None,
        };
        self.project.modules.push(Module { path, files: Vec::new(), library });
        self.places.push(place);
        module
    }

    /// The path of a module in the whole program.
    fn full_path(&self, place: &Place) -> String {
        let before = match place.home {
            Home::Project if place.path.is_empty() => return self.project.own_name.clone().unwrap_or_default(),
            Home::Project => return place.path.clone(),
            Home::Library(library) => &self.project.libraries[library].path,
            Home::Std => "std",
        };
        if place.path.is_empty() { before.to_string() } else { format!("{before}/{}", place.path) }
    }

    /// Adds a bundled standard library module and parses its embedded files.
    fn add_std_module(&mut self, name: &str) -> usize {
        let module = self.start_module(Place { home: Home::Std, path: name.to_string() });
        self.bundled.insert(module);
        let mut found = Vec::new();
        for (file_name, source) in stdlib::files(name) {
            if stdlib::TOGETHER.iter().any(|(module, file, _)| (*module, *file) == (name, file_name)) {
                continue;
            }
            let path = stdlib::virtual_path(name, file_name);
            let file = self.parse(path, source.to_string(), module);
            found.push(self.project.files.len());
            self.project.files.push(file);
        }
        self.project.modules[module].files = found;
        module
    }

    /// Adds the files of the library that are for two modules together, if both are there.
    fn add_files_together(&mut self) {
        for (name, file_name, other) in stdlib::TOGETHER {
            let known = |name: &str| self.by_path.get(&format!("std/{name}")).copied();
            let (Some(module), Some(_)) = (known(name), known(other)) else { continue };
            let Some((_, source)) = stdlib::files(name).find(|(file, _)| *file == file_name) else { continue };
            let path = stdlib::virtual_path(name, file_name);
            let file = self.parse(path, source.to_string(), module);
            self.project.modules[module].files.push(self.project.files.len());
            self.project.files.push(file);
        }
        self.follow_imports();
    }

    // --- imports ---

    /// Loads what the files import, and what those files import in turn.
    fn follow_imports(&mut self) {
        while self.followed < self.project.files.len() {
            let i = self.followed;
            self.followed += 1;
            let imports = self.project.files[i].program.imports.clone();
            for import in &imports {
                let found = self.module_for(import, self.project.files[i].module);
                let file = &mut self.project.files[i];
                file.imports.push(found.as_ref().ok().copied());
                file.errors.extend(found.err().map(|error| *error));
            }
            let text = &self.project.files[i].source.src;
            if !self.by_path.contains_key(LANGUAGE_MODULE) && LANGUAGE_TRAITS.iter().any(|name| has_word(text, name)) {
                self.add_std_module(LANGUAGE_MODULE.trim_start_matches("std/"));
            }
        }
    }

    fn module_for(&mut self, import: &Import, own: usize) -> Result<usize, Box<Diagnostic>> {
        let path = &import.path;
        let name = &path.name;
        if let Some(mut problem) = wrong_path(path) {
            if let Some(help) = self.help_with_library(name, own) {
                problem.help = Some(help);
            }
            return Err(Box::new(match name.strip_suffix(".kr") {
                Some(module) => self.without_kr(problem, module, own),
                None => problem,
            }));
        }
        if name == "std" {
            return Err(Box::new(std_root_error(path)));
        }
        if let Some(sub) = name.strip_prefix("std/") {
            return self.std_module_for(sub, path, own);
        }
        if self.bundled.contains(&own) {
            return self.std_module_for(name, path, own);
        }
        let place = match self.place_of(name, self.places[own].home) {
            Ok(place) => place,
            Err(why) => return Err(Box::new(self.explain(why, path, None, own))),
        };
        if let Some(&module) = self.by_path.get(&self.full_path(&place)) {
            if module != own {
                return Ok(module);
            }
            return Err(Box::new(self.self_import_error(name, path.span, own)));
        }
        match self.find(&place) {
            Ok(files) => Ok(self.add_module(place, files)),
            Err(why) => Err(Box::new(self.explain(why, path, Some(&place), own))),
        }
    }

    // --- libraries ---

    /// Reads which libraries the project has, from the closest `kraken.toml` above the opened file.
    fn look_for_libraries(&mut self) {
        if std::mem::replace(&mut self.looked_for_libraries, true) {
            return;
        }
        let mut folder = self.project.files[0].path.parent().unwrap_or(Path::new("")).to_path_buf();
        while !folder.join(manifest::FILE).is_file() {
            if !matches!(folder.components().next_back(), Some(Component::Normal(_))) {
                let Ok(whole) = fs::canonicalize(on_disk(&folder)) else { return };
                folder = whole;
            }
            if !folder.pop() {
                return;
            }
        }
        let known = self.manifest.filter(|known| known.root == folder);
        let read = match known.is_none().then(|| manifest::load(folder.clone())).transpose() {
            Ok(read) => read.map(|read| read.for_file(self.project.own_name.is_some())),
            // Without libraries, one file of a project can still be checked by itself.
            Err(problem) => {
                let text = fs::read_to_string(folder.join(manifest::FILE)).unwrap_or_default();
                let problem = Some(Box::new(problem));
                match manifest::has_libraries(&text) {
                    true => self.project.library_problem = problem,
                    false => self.refused = problem,
                }
                return;
            }
        };
        let Some(manifest) = known.or(read.as_ref()) else { return };
        self.own_word = manifest.own_word();
        match libraries::of(manifest) {
            Ok((words, libraries)) => (self.project.words, self.project.libraries) = (words, libraries),
            Err((_, problem)) => {
                self.project.words = manifest.dependencies.iter().map(|one| (one.name.clone(), None)).collect();
                self.project.library_problem = Some(Box::new(problem));
            }
        }
    }

    /// What to write for a library whose name can't be used like this.
    fn help_with_library(&mut self, name: &str, own: usize) -> Option<String> {
        let home = self.places[own].home;
        if home == Home::Std {
            return None;
        }
        self.look_for_libraries();
        let words = match home {
            Home::Library(library) => &self.project.libraries[library].words,
            _ => &self.project.words,
        };
        let word = manifest::word_of(name);
        if !words.contains_key(&word) {
            return None;
        }
        // Only the own library of an example can have a name that is no word, such as `fn`.
        let is_possible = manifest::wrong_word(&word).is_none();
        Some(if is_possible { format!("write `\"{word}\"`") } else { format!("change `name` in `{}` to `{}`", manifest::FILE, manifest::possible_word(name)) })
    }

    /// The place that `path` leads to if it is imported in this home. There may be nothing.
    fn place_of(&mut self, path: &str, from: Home) -> Result<Place, Why> {
        if let Some(sub) = path.strip_prefix("std/") {
            return Ok(Place { home: Home::Std, path: sub.to_string() });
        }
        if from == Home::Std {
            return Ok(Place { home: from, path: path.to_string() });
        }
        self.look_for_libraries();
        let (first, rest) = path.split_once('/').unwrap_or((path, ""));
        let (words, own_name) = match from {
            Home::Library(library) => {
                let library = &self.project.libraries[library];
                (&library.words, Some(&library.own_name))
            }
            _ => (&self.project.words, self.project.own_name.as_ref()),
        };
        if own_name.is_some_and(|own| own == first) {
            return if rest.is_empty() { Ok(Place { home: from, path: String::new() }) } else { Err(Why::OwnName(rest.to_string())) };
        }
        let Some(&library) = words.get(first) else {
            return Ok(Place { home: from, path: path.to_string() });
        };
        let source = format!("{first}.kr");
        let top = self.top_of(from);
        let is_library = self.is_library(from);
        // The first test of the library `colors` is often `tests/colors.kr`, and nothing else has to import that.
        let is_own = from == Home::Project && self.own_word.as_deref() == Some(first);
        let mut names = self.names_in(&top).iter();
        let same = |(name, is_folder): &(&String, &bool)| {
            if **is_folder { name.eq_ignore_ascii_case(first) } else { !is_library && name.eq_ignore_ascii_case(&source) }
        };
        if let Some((found, _)) = names.find(same).filter(|_| !is_own) {
            return Err(Why::AlsoLibrary { library: first.to_string(), found: shown(&top.join(found)) });
        }
        if self.project.library_problem.is_some() {
            return Err(Why::NoLibraries);
        }
        Ok(Place { home: library.map_or(Home::Project, Home::Library), path: rest.to_string() })
    }

    /// The folder that the paths of modules start from.
    fn top_of(&self, home: Home) -> PathBuf {
        match home {
            Home::Library(library) => self.project.libraries[library].folder.join(manifest::SOURCES),
            _ => self.project.top.clone(),
        }
    }

    /// In a library, all files directly in `src` are one module.
    fn is_library(&self, home: Home) -> bool {
        matches!(home, Home::Library(_)) || home == Home::Project && self.project.own_name.is_some()
    }

    fn std_module_for(&mut self, sub: &str, path: &Ident, own: usize) -> Result<usize, Box<Diagnostic>> {
        if !stdlib::has_module(sub) {
            return Err(Box::new(unknown_std_error(sub, path)));
        }
        let canonical = format!("std/{sub}");
        if let Some(&module) = self.by_path.get(&canonical) {
            if module != own {
                return Ok(module);
            }
            return Err(Box::new(self.self_import_error(&canonical, path.span, own)));
        }
        Ok(self.add_std_module(sub))
    }

    fn self_import_error(&self, name: &str, span: Span, own: usize) -> Diagnostic {
        let error = |message: String| Diagnostic::error(message, span).with_code("self-import");
        match self.project.modules[own].files.len() {
            1 => error(format!("module \"{name}\" cannot import itself")),
            _ => error(format!("this file is already part of module \"{name}\""))
                .with_note(format!("all files in \"{name}\" share their items without an import")),
        }
    }

    /// Adds what to write for a path that ends with `.kr`. `module` is the path without that.
    fn without_kr(&mut self, mut problem: Diagnostic, module: &str, own: usize) -> Diagnostic {
        let mut module = module.to_string();
        if let Some(sub) = module.strip_prefix("std/") {
            if let Some((whole, file)) = std_part_of(sub) {
                let full = format!("std/{whole}");
                problem = problem.with_note(part_of(&full, &file));
                module = full;
            }
        } else if module != "std"
            && let Ok(place) = self.place_of(&module, self.places[own].home)
            && let Err(Why::PartOf { module: whole, source }) = self.find(&place)
        {
            let whole = self.written(&place, &whole, own);
            problem = problem.with_note(part_of(&whole, &source));
            module = whole;
        }
        match self.can_import(&module, own) {
            true => problem.with_help(format!("write `\"{module}\"`")),
            false => problem,
        }
    }

    /// How an import in the module `own` writes another path in the same home as `place`.
    fn written(&self, place: &Place, path: &str, own: usize) -> String {
        let own = self.places[own].home;
        let words = match (own, place.home) {
            _ if own == place.home => None,
            (Home::Library(own), _) => Some(&self.project.libraries[own].words),
            _ => Some(&self.project.words),
        };
        let library = match place.home {
            Home::Library(library) => Some(library),
            _ => None,
        };
        let word = words.and_then(|words| words.iter().find(|(_, found)| **found == library)).map(|(word, _)| word);
        let own_name = || match own {
            Home::Library(own) => Some(&self.project.libraries[own].own_name),
            _ => self.project.own_name.as_ref(),
        };
        match (word, path) {
            (Some(word), "") => word.clone(),
            (Some(word), _) => format!("{word}/{path}"),
            (None, "") => own_name().cloned().unwrap_or_default(),
            (None, _) => path.to_string(),
        }
    }

    /// Finds the files of a module.
    fn find(&mut self, place: &Place) -> Result<Vec<PathBuf>, Why> {
        let mut folder = self.top_of(place.home);
        let is_library = self.is_library(place.home);
        let parts: Vec<&str> = if place.path.is_empty() { Vec::new() } else { place.path.split('/').collect() };
        for (i, part) in parts.iter().enumerate() {
            let is_last = i + 1 == parts.len();
            let source = format!("{part}.kr");
            let names = self.names_in(&folder);
            let has_folder = names.get(*part) == Some(&true);
            let has_file = names.get(&source) == Some(&false);
            if i == 0 && has_folder && has_file && !is_library {
                return Err(Why::Ambiguous(part.to_string()));
            }
            if has_folder {
                folder.push(part);
                continue;
            }
            if i == 0 && is_last && has_file && !is_library {
                return Ok(vec![folder.join(source)]);
            }
            let same = |name: &&String| name.eq_ignore_ascii_case(part) || name.eq_ignore_ascii_case(&source);
            return Err(match names.keys().find(same) {
                Some(other) if *other == source && is_last => Why::PartOf {
                    module: parts[..i].join("/"),
                    source,
                },
                Some(other) if *other == source => Why::FileNotFolder(part.to_string()),
                Some(other) => Why::OtherCase {
                    fixed: with_part(&parts, i, other.strip_suffix(".kr").unwrap_or(other)),
                    found: other.clone(),
                },
                None => Why::Missing { folder, part: i },
            });
        }
        let sources = self.sources_in(&folder);
        if sources.is_empty() { Err(Why::Empty(folder)) } else { Ok(sources) }
    }

    /// The mistake to show for an import of a module that isn't there.
    fn explain(&mut self, mut why: Why, path: &Ident, place: Option<&Place>, own: usize) -> Diagnostic {
        let is_of_project = place.is_some_and(|place| place.home == Home::Project);
        if matches!(why, Why::Missing { part: 0, .. }) && is_of_project && self.refused.is_some() {
            self.project.library_problem = self.refused.take();
            why = Why::NoLibraries;
        }
        let error = |message: String| Diagnostic::error(message, path.span);
        let missing = unknown_module(path);
        let written = |loader: &Self, path: &str| place.map_or(path.to_string(), |place| loader.written(place, path, own));
        match why {
            Why::AlsoLibrary { library, found } => {
                error(format!("ambiguous module \"{library}\": it is a library in `{}`, and `{found}` exists too", manifest::FILE))
                    .with_code("ambiguous-module")
                    .with_help(format!("rename `{found}`, or use another word for the library in `[dependencies]`"))
            }
            Why::NoLibraries => {
                let problem = self.project.library_problem.as_ref().map(|problem| problem.message());
                error("the libraries of this project can't be used".to_string())
                    .with_code("broken-library")
                    .with_note(problem.unwrap_or_default())
            }
            Why::OwnName(rest) => {
                missing.with_help(format!("inside of the library, write `import \"{rest}\"`"))
            }
            Why::Ambiguous(name) => {
                error(format!("ambiguous module \"{name}\": both `{name}.kr` and `{name}/` exist"))
                    .with_code("ambiguous-module")
                    .with_help(format!("rename one of them, or move `{name}.kr` into `{name}/`"))
            }
            Why::PartOf { module, source } => {
                let module = written(self, &module);
                self.with_import(missing.with_note(part_of(&module, &source)), &module, own)
            }
            Why::FileNotFolder(name) => missing.with_note(format!("`{name}.kr` is a file, not a folder")),
            Why::OtherCase { found, fixed } => {
                let note = format!("module names are case-sensitive; found `{found}` on disk");
                let fixed = written(self, &fixed);
                self.with_import(missing.with_note(note), &fixed, own)
            }
            Why::Missing { folder, part } => {
                let Some(place) = place else { return missing };
                if part == 0
                    && let Some(why) = self.not_of_library(place, own)
                {
                    return missing.with_note(why);
                }
                if let Some(why) = self.hidden_by_own_name(path, own) {
                    return missing.with_note(why);
                }
                if let Some(better) = self.similar(place, &folder, part, own) {
                    return missing.with_help(format!("did you mean `\"{better}\"`?"));
                }
                let parts: Vec<&str> = place.path.split('/').collect();
                let place = shown(&folder.join(parts[part]));
                missing.with_note(match parts.len() {
                    1 => format!("no file `{place}.kr` or folder `{place}`"),
                    _ => format!("no folder `{place}`"),
                })
            }
            Why::Empty(folder) => {
                let message = format!("folder `{}` has no `.kr` files", shown(&folder));
                let problem = error(message).with_code("empty-module");
                let inside = self.folders_in(&folder).into_iter().map(|name| format!("{}/{name}", path.name));
                match inside.collect::<Vec<_>>().iter().find(|module| self.can_import(module, own)) {
                    Some(module) => problem
                        .with_help(format!("import a module inside it instead, such as `import \"{module}\"`")),
                    None => problem,
                }
            }
        }
    }

    fn with_import(&mut self, problem: Diagnostic, module: &str, own: usize) -> Diagnostic {
        match self.can_import(module, own) {
            true => problem.with_help(format!("write `import \"{module}\"`")),
            false => problem,
        }
    }

    /// In examples/ and tests/ of the library `colors`, `import "colors/help"` never means the folder `colors` next to
    /// the file.
    fn hidden_by_own_name(&mut self, path: &Ident, own: usize) -> Option<String> {
        let first = path.name.split('/').next().filter(|first| self.own_word.as_deref() == Some(first))?;
        if self.places[own].home != Home::Project {
            return None;
        }
        let top = self.project.top.clone();
        let is_folder = self.names_in(&top).get(first) == Some(&true);
        is_folder.then(|| format!("`{first}` is the library itself, not the folder `{}`", shown(&top.join(first))))
    }

    /// Why a library can't import this, if the program or the library that needs it could.
    fn not_of_library(&mut self, place: &Place, own: usize) -> Option<String> {
        let Home::Library(library) = self.places[own].home else { return None };
        if place.home != self.places[own].home {
            return None;
        }
        let first = place.path.split('/').next().unwrap_or_default().to_string();
        let name = self.project.libraries[library].name.clone();
        let in_program = self.names_in(&self.project.top.clone());
        let is_in_program = in_program.get(&first) == Some(&true) || in_program.get(&format!("{first}.kr")) == Some(&false);
        let mut others = self.project.libraries.iter().map(|library| &library.words).chain([&self.project.words]);
        if others.any(|words| words.contains_key(&first)) {
            return Some(format!("the library `{name}` can only use the libraries in its own `{}`", manifest::FILE));
        }
        is_in_program.then(|| format!("\"{first}\" belongs to the program, and the library `{name}` can only import its own modules"))
    }

    /// A module with almost the same path, where only this part of it is written differently.
    fn similar(&mut self, place: &Place, folder: &Path, part: usize, own: usize) -> Option<String> {
        let parts: Vec<&str> = place.path.split('/').collect();
        let is_library = self.is_library(place.home);
        // A file is only a module by itself in the top folder.
        let as_part = |(name, is_folder): (&String, &bool)| match is_folder {
            true => Some(name.clone()),
            false if parts.len() == 1 && !is_library => name.strip_suffix(".kr").map(str::to_string),
            false => None,
        };
        let mut close: Vec<String> = self.names_in(folder).iter().filter_map(as_part).collect();
        if part == 0 && place.home == self.places[own].home {
            close.extend(match place.home {
                Home::Library(library) => self.project.libraries[library].words.keys().cloned().collect::<Vec<_>>(),
                _ => self.project.words.keys().cloned().collect(),
            });
        }
        // Looking for a cycle takes long in a big program, so only the closest names are tried.
        for _ in 0..MAX_TRIES {
            let name = suggest_similar(parts[part], close.iter().map(String::as_str))?;
            let better = self.written(place, &with_part(&parts, part, &name), own);
            if self.can_import(&better, own) {
                return Some(better);
            }
            close.retain(|other| *other != name);
        }
        None
    }

    /// True if there is a module with this path, and a file of `own` can import it without a cycle.
    fn can_import(&mut self, path: &str, own: usize) -> bool {
        let own = self.places[own].clone();
        if wrong_path(&Ident::new(path.to_string(), Span::default())).is_some() || path == "std" {
            return false;
        }
        let Ok(first) = self.place_of(path, own.home) else { return false };
        if self.imports_of(&first).is_none() {
            return false;
        }
        let mut seen = HashSet::from([first.clone()]);
        let mut left = vec![first];
        while let Some(module) = left.pop() {
            if module == own {
                return false;
            }
            let imports = self.imports_of(&module).into_iter().flatten();
            left.extend(imports.filter(|import| seen.insert((*import).clone())).cloned());
        }
        true
    }

    /// What the files of a module import. The module isn't added to the program.
    fn imports_of(&mut self, place: &Place) -> Option<&Vec<Place>> {
        if !self.imports.contains_key(place) {
            let names = |program: &Program| program.imports.iter().map(|import| import.path.name.clone()).collect::<Vec<_>>();
            let parse = |text: &str| parser::parse_with_recovery(&lexer::lex_with_recovery(text).0).0;
            let found: Option<Vec<String>> = if let Some(&module) = self.by_path.get(&self.full_path(place)) {
                let files = self.project.modules[module].files.iter();
                Some(files.flat_map(|&f| names(&self.project.files[f].program)).collect())
            } else if place.home == Home::Std {
                let files = stdlib::has_module(&place.path).then(|| stdlib::files(&place.path));
                files.map(|files| files.flat_map(|(_, text)| names(&parse(text))).collect())
            } else {
                let files = self.find(place).ok();
                files.map(|files| files.iter().flat_map(|file| names(&parse(&self.read(file).unwrap_or_default()))).collect())
            };
            let is_path = |path: &String| path != "std" && wrong_path(&Ident::new(path.clone(), Span::default())).is_none();
            let found = found.map(|paths| {
                let paths = paths.iter().filter(|path| is_path(path));
                paths.filter_map(|path| self.place_of(path, place.home).ok()).collect()
            });
            self.imports.insert(place.clone(), found);
        }
        self.imports[place].as_ref()
    }

    /// The names of the folders in a folder, without hidden ones.
    fn folders_in(&mut self, folder: &Path) -> Vec<String> {
        let names = self.names_in(folder).iter();
        names.filter(|(name, is_folder)| **is_folder && !name.starts_with('.')).map(|(name, _)| name.clone()).collect()
    }

    /// Reports modules that import each other in a cycle.
    fn report_loops(&mut self) {
        let project = &self.project;
        // For every module, the modules it imports, each with the file and place of the import.
        let imports: Vec<Vec<(usize, usize, Span)>> = project
            .modules
            .iter()
            .map(|module| {
                let of_file = |&f: &usize| {
                    let file = &project.files[f];
                    let found = file.imports.iter().zip(&file.program.imports);
                    found.filter_map(move |(to, import)| to.map(|to| (to, f, import.span)))
                };
                module.files.iter().flat_map(of_file).collect()
            })
            .collect();

        #[derive(Clone, Copy, PartialEq)]
        enum State {
            New,
            Open,
            Done,
        }
        let mut states = vec![State::New; imports.len()];
        let mut errors = Vec::new();
        for first in 0..imports.len() {
            if states[first] != State::New {
                continue;
            }
            // The modules on the way here, each with the number of its next import.
            let mut way = vec![(first, 0)];
            states[first] = State::Open;
            while let Some((module, next)) = way.last_mut() {
                let Some(&(to, file, _)) = imports[*module].get(*next) else {
                    states[*module] = State::Done;
                    way.pop();
                    continue;
                };
                *next += 1;
                match states[to] {
                    State::Done => {}
                    State::New => {
                        states[to] = State::Open;
                        way.push((to, 0));
                    }
                    State::Open => {
                        let first = way.iter().position(|(m, _)| *m == to).unwrap_or(0);
                        let steps: Vec<(usize, usize, Span)> = way[first..]
                            .iter()
                            .map(|&(module, next)| {
                                let (to, _, span) = imports[module][next - 1];
                                (module, to, span)
                            })
                            .collect();
                        errors.push((file, cycle(project, &steps)));
                    }
                }
            }
        }
        for (file, error) in errors {
            self.project.files[file].errors.push(error);
        }
    }

    // --- everything below the top folder ---

    /// Adds all files of the libraries that count.
    fn add_libraries(&mut self, counts: impl Fn(&Library) -> bool) {
        for library in 0..self.project.libraries.len() {
            let Some(Library { folder, texts, .. }) = Some(&self.project.libraries[library]).filter(|library| counts(library)) else {
                continue;
            };
            let top = folder.join(manifest::SOURCES);
            let folders: BTreeSet<PathBuf> = texts.keys().filter_map(|path| path.parent()).map(Path::to_path_buf).collect();
            for folder in folders {
                let place = Place { home: Home::Library(library), path: folder.to_string_lossy().into_owned() };
                if !self.by_path.contains_key(&self.full_path(&place)) {
                    let files = self.sources_in(&top.join(&folder));
                    self.add_module(place, files);
                }
            }
        }
    }

    fn add_the_rest(&mut self) {
        let top = self.project.top.clone();
        let is_library = self.is_library(Home::Project);
        let direct = self.sources_in(&top);
        let own = Place::of_project(String::new());
        if is_library && !direct.is_empty() && !self.by_path.contains_key(&self.full_path(&own)) {
            self.add_module(own, direct.clone());
        }
        for file in direct.into_iter().filter(|_| !is_library) {
            let module = file.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            if module != "std" && !self.by_path.contains_key(&module) {
                self.add_module(Place::of_project(module), vec![file]);
            }
        }
        let mut folders = vec![(top, String::new())];
        while let Some((folder, path)) = folders.pop() {
            for name in self.folders_in(&folder) {
                let inside = folder.join(&name);
                // A link back to a folder above would never end.
                let is_link = fs::symlink_metadata(&inside).is_ok_and(|m| m.is_symlink());
                // In a library, an import can lead to every folder.
                if is_link
                    || (name == "target" && !is_library)
                    || (path.is_empty() && name == "std")
                    || self.names_in(&inside).contains_key("main.kr")
                {
                    continue;
                }
                let module = if path.is_empty() { name } else { format!("{path}/{name}") };
                let files = self.sources_in(&inside);
                if !self.by_path.contains_key(&module) && !files.is_empty() {
                    self.add_module(Place::of_project(module.clone()), files);
                }
                folders.push((inside, module));
            }
        }
    }
}

/// How many similar names are tried for a module that isn't there.
const MAX_TRIES: usize = 3;

/// A cycle with more modules than this isn't shown completely.
const MAX_CYCLE: usize = 6;

/// The mistake for a cycle. Each step is a module, the one it imports, and where it does that. The last
/// step leads back to the first module.
fn cycle(project: &Project, steps: &[(usize, usize, Span)]) -> Diagnostic {
    let name = |module: usize| format!("\"{}\"", project.modules[module].shown());
    let (&(from, to, span), others) = steps.split_last().expect("a cycle has a step");
    let message = format!("import cycle: {} leads back to {}", name(to), name(from));
    let mut problem = Diagnostic::error(message, span)
        .with_code("import-cycle")
        .with_primary_label("completes the cycle");
    let others = &others[..others.len().min(MAX_CYCLE - 1)];
    for &(_, next, span) in others {
        problem = problem.with_label(span, format!("imports {}", name(next)));
    }
    if steps.len() < 3 {
        return problem;
    }
    let mut chain: Vec<String> = others.iter().map(|&(module, ..)| name(module)).collect();
    if steps.len() > MAX_CYCLE {
        chain.push("...".to_string());
    }
    chain.extend([name(from), name(to)]);
    problem.with_note(format!("cycle: {}", chain.join(" -> ")))
}

fn std_part_of(sub: &str) -> Option<(&str, String)> {
    let (module, file) = sub.split_once('/')?;
    if file.contains('/') || !stdlib::has_module(module) {
        return None;
    }
    let source = format!("{file}.kr");
    stdlib::files(module).any(|(f, _)| f == source).then_some((module, source))
}

fn std_root_error(path: &Ident) -> Diagnostic {
    let mut problem = Diagnostic::error("`std` is the standard library, not a module", path.span)
        .with_code("not-a-module")
        .with_note(format!("available standard library modules: {}", stdlib::available_list()));
    if let Some(&first) = stdlib::module_names().first() {
        problem = problem.with_help(format!(
            "import a module inside it instead, such as `import \"std/{first}\"`"
        ));
    }
    problem
}

fn unknown_module(path: &Ident) -> Diagnostic {
    let found = Diagnostic::error(format!("cannot find module \"{}\"", path.name), path.span).with_code("unknown-module");
    if !stdlib::has_module(&path.name) {
        return found;
    }
    found.with_help("the libraries that come with Kraken start with `std/`").with_change(path.span, format!("\"std/{}\"", path.name))
}

fn unknown_std_error(sub: &str, path: &Ident) -> Diagnostic {
    let problem = unknown_module(path);
    if let Some((module, source)) = std_part_of(sub) {
        let full = format!("std/{module}");
        return problem
            .with_note(part_of(&full, &source))
            .with_help(format!("write `import \"{full}\"`"));
    }
    match suggest_similar(sub, stdlib::module_names()) {
        Some(better) => problem.with_help(format!("did you mean `\"std/{better}\"`?")),
        None => problem.with_note(format!("available standard library modules: {}", stdlib::available_list())),
    }
}

fn part_of(module: &str, source: &str) -> String {
    format!("`{module}/{source}` is part of module \"{module}\", not a separate module")
}

/// A path with one of its parts replaced.
fn with_part(parts: &[&str], at: usize, part: &str) -> String {
    let mut parts = parts.to_vec();
    parts[at] = part;
    parts.join("/")
}

/// What is wrong with the text after `import`, if it can't be a path at all.
fn wrong_path(path: &Ident) -> Option<Diagnostic> {
    let Ident { name, span, .. } = path;
    let wrong = |message: &str, span: Span| Diagnostic::error(message, span).with_code("module-path");
    let error = |message: &str| Some(wrong(message, *span));
    if name.is_empty() {
        return error("empty module path");
    }
    if name.ends_with(".kr") {
        return error("module path cannot end with `.kr`");
    }
    let dots = name.split('/').find(|part| matches!(*part, "." | ".."));
    let outside = match dots {
        _ if name.starts_with('/') => Some("module path cannot start with `/`".to_string()),
        Some(part) => Some(format!("module path cannot contain `{part}`")),
        None => None,
    };
    if let Some(message) = outside {
        return Some(error(&message)?.with_note("module paths always start from the program's top folder"));
    }
    let mut at = 0;
    for part in name.split('/') {
        if part.is_empty() {
            return error("module path needs a name on both sides of every `/`");
        }
        // With an escape in the path, its text isn't as long as what is written.
        let is_as_written = span.end - span.start == name.len() + 2;
        let start = span.start + 1 + at;
        let here = if is_as_written { Span::new(start, start + part.len()) } else { *span };
        at += part.len() + 1;
        if let Some((message, help)) = wrong_name(part) {
            return Some(wrong(&message, here).with_some_help(help.map(str::to_string)));
        }
    }
    None
}

/// What is wrong with the name of a module, and what to do about it.
pub fn wrong_name(name: &str) -> Option<(String, Option<&'static str>)> {
    let is_name = name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if name.is_empty() || !is_name || name.starts_with(|c: char| c.is_ascii_digit()) {
        let help = "use only letters, digits, and `_`, and do not start with a digit";
        return Some((format!("`{}` is not a valid module name", name.escape_debug()), Some(help)));
    }
    TokenKind::keyword(name).map(|_| (format!("`{name}` is a keyword and cannot be used as a module name"), None))
}

/// The current folder has an empty path, which can't be opened.
fn on_disk(folder: &Path) -> &Path {
    if folder.as_os_str().is_empty() { Path::new(".") } else { folder }
}

fn shown(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Loads a program from `tests/programs`, where a line such as `--- net/http/a.kr` starts each file.
    pub(crate) fn project_in(text: &str) -> Project {
        let split = |file: &str| {
            let (path, text) = file.split_once('\n').unwrap_or((file, ""));
            (path.to_string(), text.to_string())
        };
        let files: Vec<(String, String)> = format!("\n{text}").split("\n--- ").skip(1).map(split).collect();
        let files: Vec<(&str, &str)> = files.iter().map(|(path, text)| (path.as_str(), text.as_str())).collect();
        project(&files)
    }

    /// Loads files that are only in memory. The first one is opened.
    fn project(files: &[(&str, &str)]) -> Project {
        load(&at(files[0].0), &unsaved(files)).expect("the first file is there")
    }

    fn at(path: &str) -> PathBuf {
        Path::new("/no-such-folder").join(path)
    }

    fn unsaved(files: &[(&str, &str)]) -> Unsaved {
        files.iter().map(|(path, text)| (at(path), text.to_string())).collect()
    }

    /// The modules, each with its files.
    fn modules(project: &Project) -> Vec<String> {
        let name = |&f: &usize| shown(project.files[f].path.strip_prefix("/no-such-folder").expect("inside"));
        let files = |m: &Module| m.files.iter().map(name).collect::<Vec<_>>().join(" ");
        project.modules.iter().map(|m| format!("{}: {}", m.path, files(m))).collect()
    }

    fn messages(project: &Project) -> Vec<String> {
        project.errors().map(|d| d.message.clone()).collect()
    }

    /// The only mistake in a program, with its note and help.
    fn mistake(files: &[(&str, &str)]) -> String {
        let project = project(files);
        let errors: Vec<_> = project.errors().collect();
        assert_eq!(errors.len(), 1, "{errors:?}");
        let note: String = errors[0].notes.iter().map(|n| format!(" | {n}")).collect();
        let help: String = errors[0].help.iter().map(|h| format!(" | help: {h}")).collect();
        errors[0].message.clone() + &note + &help
    }

    #[test]
    fn files_and_folders_are_modules() {
        let project = project(&[
            ("main.kr", "import \"net/http\"\nimport { sum } from \"math\"\nfn main() {}"),
            ("math.kr", "import \"net/http\" as web"),
            ("unused.kr", "this isn't read, so it can hold anything"),
            ("net/other.kr", "nor is this"),
            ("net/http/b.kr", "import \"net/http/deep\""),
            ("net/http/a.kr", ""),
            ("net/http/.hidden.kr", "nor this"),
            ("net/http/notes.txt", "nor this"),
            ("net/http/deep/c.kr", ""),
        ]);
        assert_eq!(messages(&project), [""; 0]);
        assert_eq!(
            modules(&project),
            [
                "main: main.kr",
                "net/http: net/http/a.kr net/http/b.kr",
                "math: math.kr",
                "net/http/deep: net/http/deep/c.kr"
            ]
        );
        let imports: Vec<_> = project.files.iter().map(|f| f.imports.clone()).collect();
        assert_eq!(imports, [vec![Some(1), Some(2)], vec![], vec![Some(3)], vec![Some(1)], vec![]]);
    }

    #[test]
    fn positions_say_which_file_they_are_in() {
        let project = project(&[("main.kr", "import \"a\"\nfn main() {}"), ("a.kr", "\nfn f() { ? }"), ("b.kr", "")]);
        assert_eq!(project.files[0].start, 0);
        for (i, file) in project.files.iter().enumerate() {
            let end = file.start + file.source.src.len();
            for position in [file.start, end] {
                assert_eq!(project.file_at(position).path, project.files[i].path);
            }
        }
        let text = project.render(project.errors().next().expect("`?` isn't an expression"));
        assert!(text.contains("--> /no-such-folder/a.kr:2:10\n"), "{text}");
        assert!(text.contains("2 | fn f() { ? }\n  |          ^"), "{text}");
    }

    #[test]
    fn a_mistake_can_point_at_other_files() {
        let project = project(&[
            ("main.kr", "import \"a\"\nimport \"b\"\nfn main() {}"),
            ("a.kr", "\nfn one() {}"),
            ("b.kr", "fn two() {}"),
        ]);
        let span = |file: usize, text: &str| {
            let file = &project.files[file];
            let start = file.start + file.source.src.find(text).expect("the text is there");
            Span::new(start, start + text.len())
        };
        let diagnostic = Diagnostic::error("headline", span(1, "one"))
            .with_label(span(2, "two"), "last")
            .with_label(span(0, "main"), "first")
            .with_note("note");
        let expected = "error: headline
 --> /no-such-folder/a.kr:2:4
  |
2 | fn one() {}
  |    ^^^
  |
 ::: /no-such-folder/main.kr:3:4
  |
3 | fn main() {}
  |    ---- first
  |
 ::: /no-such-folder/b.kr:1:4
  |
1 | fn two() {}
  |    --- last
  = note: note";
        assert_eq!(project.render(&diagnostic), expected);
        let colored = project.render_with(&diagnostic, &ColorMode::Always.style(false));
        assert!(colored.contains("\x1b[") && !expected.contains('\x1b'), "{colored}");
    }

    #[test]
    fn the_top_folder() {
        let files = [
            ("src/net/http/client.kr", "import \"math\""),
            ("src/net/http/headers.kr", ""),
            ("src/main.kr", "import \"net/http\"\nfn main() {}"),
            ("src/math.kr", ""),
            ("src/net/http/try.kr", "import \"math\"\nfn main() {}"),
        ];
        // A file without `main` belongs to the program above it.
        let client = project(&files);
        assert_eq!(client.top, at("src"));
        assert_eq!(
            modules(&client)[0],
            "net/http: src/net/http/client.kr src/net/http/headers.kr src/net/http/try.kr"
        );
        assert_eq!(client.files[0].path, at(files[0].0));

        // A file with `main` can be run, so it is a program by itself.
        let alone = load(&at(files[4].0), &unsaved(&files)).expect("loads");
        assert_eq!(alone.top, at("src/net/http"));
        assert_eq!(messages(&alone), ["cannot find module \"math\""]);

        let library = project(&[("lib/a.kr", ""), ("lib/b.kr", "")]);
        assert_eq!(library.top, at("lib"));
        assert_eq!(modules(&library), ["a: lib/a.kr"]);
    }

    #[test]
    fn load_all_finds_the_files_that_import_the_open_one() {
        let files = [
            ("http/client.kr", ""),
            ("main.kr", "import \"http\"\nfn main() {}"),
            ("http/headers.kr", ""),
            ("my-notes/x.kr", ""),
            ("tools/main.kr", "fn main() {}"),
            ("tools/more/y.kr", ""),
            ("target/z.kr", ""),
        ];
        let project = load_all(&at(files[0].0), &unsaved(&files)).expect("loads");
        assert_eq!(
            modules(&project),
            ["http: http/client.kr http/headers.kr", "main: main.kr", "my-notes: my-notes/x.kr"]
        );
        let main = &project.files[project.modules[1].files[0]];
        assert_eq!((main.imports.clone(), project.files[0].start), (vec![Some(0)], 0));
        assert_eq!(messages(&project), [""; 0]);
    }

    #[test]
    fn wrong_imports() {
        let with = |import: &str| mistake(&[("main.kr", &format!("import {import}\nfn main() {{}}")), ("net/a.kr", ""), ("net/http/b.kr", ""), ("only/folders/c.kr", ""), ("both.kr", ""), ("both/d.kr", ""), ("Upper.kr", ""), ("list.kr", "")]);
        for (import, expected) in [
            ("\"\"", "empty module path"),
            ("\"/net\"", "module path cannot start with `/` | module paths always start from the program's top folder"),
            ("\"../net\"", "module path cannot contain `..` | module paths always start from the program's top folder"),
            ("\"net/./http\"", "module path cannot contain `.` | module paths always start from the program's top folder"),
            ("\"net//http\"", "module path needs a name on both sides of every `/`"),
            ("\"net/\"", "module path needs a name on both sides of every `/`"),
            ("\"net/a.kr\"", "module path cannot end with `.kr` | `net/a.kr` is part of module \"net\", not a separate module | help: write `\"net\"`"),
            ("\"list.kr\"", "module path cannot end with `.kr` | help: write `\"list\"`"),
            ("\"net/http.kr\"", "module path cannot end with `.kr` | help: write `\"net/http\"`"),
            // Without `.kr`, these are wrong too.
            ("\"nope.kr\"", "module path cannot end with `.kr`"),
            ("\"main.kr\"", "module path cannot end with `.kr`"),
            ("\".kr\"", "module path cannot end with `.kr`"),
            ("\"my-net\"", "`my-net` is not a valid module name | help: use only letters, digits, and `_`, and do not start with a digit"),
            ("\"2d\"", "`2d` is not a valid module name | help: use only letters, digits, and `_`, and do not start with a digit"),
            ("\"net\\nx\"", "`net\\nx` is not a valid module name | help: use only letters, digits, and `_`, and do not start with a digit"),
            ("\"net/for\"", "`for` is a keyword and cannot be used as a module name"),
            ("\"std/http.kr\"", "module path cannot end with `.kr` | help: write `\"std/http\"`"),
            ("\"std/nope.kr\"", "module path cannot end with `.kr`"),
            ("\"std.kr\"", "module path cannot end with `.kr`"),
            ("\"main\"", "module \"main\" cannot import itself"),
            ("\"nope\"", "cannot find module \"nope\" | no file `/no-such-folder/nope.kr` or folder `/no-such-folder/nope`"),
            ("\"net/nope\"", "cannot find module \"net/nope\" | no folder `/no-such-folder/net/nope`"),
            ("\"net/a\"", "cannot find module \"net/a\" | `net/a.kr` is part of module \"net\", not a separate module | help: write `import \"net\"`"),
            ("\"list/x\"", "cannot find module \"list/x\" | `list.kr` is a file, not a folder"),
            ("\"NET\"", "cannot find module \"NET\" | module names are case-sensitive; found `net` on disk | help: write `import \"net\"`"),
            ("\"upper\"", "cannot find module \"upper\" | module names are case-sensitive; found `Upper.kr` on disk | help: write `import \"Upper\"`"),
            ("\"NET/http\"", "cannot find module \"NET/http\" | module names are case-sensitive; found `net` on disk | help: write `import \"net/http\"`"),
            ("\"NET/nope\"", "cannot find module \"NET/nope\" | module names are case-sensitive; found `net` on disk"),
            ("\"both\"", "ambiguous module \"both\": both `both.kr` and `both/` exist | help: rename one of them, or move `both.kr` into `both/`"),
            ("\"only\"", "folder `/no-such-folder/only` has no `.kr` files | help: import a module inside it instead, such as `import \"only/folders\"`"),
            ("\"lsit\"", "cannot find module \"lsit\" | help: did you mean `\"list\"`?"),
            ("\"lists\"", "cannot find module \"lists\" | help: did you mean `\"list\"`?"),
            ("\"net/htp\"", "cannot find module \"net/htp\" | help: did you mean `\"net/http\"`?"),
            ("\"nett/http\"", "cannot find module \"nett/http\" | help: did you mean `\"net/http\"`?"),
            ("\"onli/folders\"", "cannot find module \"onli/folders\" | help: did you mean `\"only/folders\"`?"),
        ] {
            assert_eq!(with(import), expected, "import {import}");
        }
    }

    #[test]
    fn a_wrong_part_of_a_path_is_marked() {
        for (import, marked) in [
            ("\"net/my-lib/x\"", "my-lib"),
            ("\"net/when\"", "when"),
            // The text of this path isn't as long as what is written.
            ("\"net/a\\tb\"", "\"net/a\\tb\""),
            ("\"../net\"", "\"../net\""),
        ] {
            let text = format!("import {import}\nfn main() {{}}");
            let project = project(&[("main.kr", &text)]);
            let error = project.errors().next().expect("a wrong path");
            assert_eq!(&text[error.span.start..error.span.end], marked, "{import}");
        }
    }

    /// A module is only suggested if importing it would work.
    #[test]
    fn a_module_that_leads_back_is_not_suggested() {
        let with = |import: &str| {
            let of_net = format!("import \"{import}\"");
            mistake(&[
                ("main.kr", "import \"net\"\nfn main() {}"),
                ("net/a.kr", &of_net),
                ("net/part/b.kr", "import \"net\""),
                ("other.kr", "import \"between\""),
                ("between.kr", "import \"net\""),
                ("fine.kr", "import \"list\""),
                ("list.kr", ""),
            ])
        };
        for (import, expected) in [
            ("fien", "help: did you mean `\"fine\"`?"),
            ("finee", "help: did you mean `\"fine\"`?"),
            ("others", "no file `/no-such-folder/others.kr` or folder `/no-such-folder/others`"),
            ("nett", "no file `/no-such-folder/nett.kr` or folder `/no-such-folder/nett`"),
            ("mains", "no file `/no-such-folder/mains.kr` or folder `/no-such-folder/mains`"),
            ("net/parts", "no folder `/no-such-folder/net/parts`"),
            ("NET", "module names are case-sensitive; found `net` on disk"),
            ("net/a", "`net/a.kr` is part of module \"net\", not a separate module"),
        ] {
            assert_eq!(with(import), format!("cannot find module \"{import}\" | {expected}"));
        }
        assert_eq!(
            with("net/a.kr"),
            "module path cannot end with `.kr` | `net/a.kr` is part of module \"net\", not a separate module"
        );
    }

    #[test]
    fn a_module_cannot_import_itself_or_go_in_a_cycle() {
        let own = mistake(&[("main.kr", "import \"a\"\nfn main() {}"), ("a/x.kr", "import \"a\""), ("a/y.kr", "")]);
        assert_eq!(own, "this file is already part of module \"a\" | all files in \"a\" share their items without an import");
        let shown = |files: &[(&str, &str)]| {
            let project = project(files);
            let errors: Vec<_> = project.errors().map(|e| project.render(e)).collect();
            errors.join("\n\n").replace("/no-such-folder/", "")
        };
        assert_eq!(
            shown(&[("main.kr", "import \"a\"\nfn main() {}"), ("a.kr", "import \"b\""), ("b.kr", "\nimport \"a\"")]),
            "error: import cycle: \"a\" leads back to \"b\"
 --> b.kr:2:1
  |
2 | import \"a\"
  | ^^^^^^^^^^ completes the cycle
  |
 ::: a.kr:1:1
  |
1 | import \"b\"
  | ---------- imports \"b\""
        );
        assert_eq!(
            shown(&[
                ("main.kr", "import \"a\"\nfn main() {}"),
                ("a.kr", "import \"b\""),
                ("b.kr", "import \"c\""),
                ("c.kr", "import \"a\""),
            ]),
            "error: import cycle: \"a\" leads back to \"c\"
 --> c.kr:1:1
  |
1 | import \"a\"
  | ^^^^^^^^^^ completes the cycle
  |
 ::: a.kr:1:1
  |
1 | import \"b\"
  | ---------- imports \"b\"
  |
 ::: b.kr:1:1
  |
1 | import \"c\"
  | ---------- imports \"c\"
  = note: cycle: \"a\" -> \"b\" -> \"c\" -> \"a\""
        );
        // Two ways to the same module aren't a cycle.
        let shared = project(&[
            ("main.kr", "import \"a\"\nimport \"b\"\nfn main() {}"),
            ("a.kr", "import \"c\""),
            ("b.kr", "import \"c\"\nimport \"a\""),
            ("c.kr", ""),
        ]);
        assert_eq!(messages(&shared), [""; 0]);
    }

    #[test]
    fn a_long_chain_of_modules_loads() {
        let count = 3000;
        let mut files = vec![("main.kr".to_string(), "import \"m1\"\nfn main() {}".to_string())];
        for i in 1..=count {
            files.push((format!("m{i}.kr"), format!("import \"m{}\"", if i == count { 1 } else { i + 1 })));
        }
        let unsaved: Unsaved = files.iter().map(|(path, text)| (at(path), text.clone())).collect();
        let project = load(&at("main.kr"), &unsaved).expect("loads");
        assert_eq!((project.modules.len(), messages(&project).len()), (count + 1, 1));
        // Only a part of a cycle this long is shown.
        let error = project.errors().next().expect("a cycle");
        assert_eq!(error.message, "import cycle: \"m1\" leads back to \"m3000\"");
        assert_eq!(error.labels.len(), MAX_CYCLE);
        let chain = "cycle: \"m1\" -> \"m2\" -> \"m3\" -> \"m4\" -> \"m5\" -> ... -> \"m3000\" -> \"m1\"";
        assert_eq!(error.notes, [chain]);
    }

    #[test]
    fn a_half_written_file_still_loads() {
        let project = project(&[
            ("main.kr", "import \"http\"\nfn main() {}"),
            ("http/a.kr", "pub fn done() {}\npub fn half("),
            ("http/b.kr", "pub fn other() {}"),
        ]);
        let items: Vec<usize> = project.files.iter().map(|f| f.program.items.len()).collect();
        assert_eq!(items, [1, 1, 1]);
        assert!(project.files[0].errors.is_empty() && !project.files[1].errors.is_empty());
    }

    /// Real files, because a missing or unreadable one can't be tried in memory.
    #[test]
    fn files_on_disk() {
        let top = std::env::temp_dir().join(format!("kraken_modules_{}", std::process::id()));
        fs::create_dir_all(top.join("Net")).expect("a new folder");
        fs::write(top.join("main.kr"), "import \"Net\"\nimport \"net\"\nfn main() {}").expect("writes");
        fs::write(top.join("Net/a.kr"), [0xff, 0xfe]).expect("writes");
        fs::write(top.join("Net/b.kr"), "pub fn f() {}").expect("writes");
        let project = load(&top.join("main.kr"), &Unsaved::new());
        let missing = load(&top.join("nope.kr"), &Unsaved::new());
        fs::remove_dir_all(&top).expect("removes its own folder");

        assert!(missing.is_err());
        let project = project.expect("loads");
        let found = messages(&project);
        assert_eq!(found.len(), 2, "{found:?}");
        assert_eq!(found[0], "cannot find module \"net\"");
        assert!(found[1].starts_with("could not read this file: "), "{found:?}");
        assert_eq!(project.modules[1].files.len(), 2);
    }

    #[test]
    fn bundled_stdlib_loads_and_deduplicates() {
        let project = project(&[(
            "main.kr",
            "import \"std/path\"\nimport \"std/http\"\nimport \"std/docs\"\nfn main() {}",
        )]);
        assert_eq!(messages(&project), [""; 0]);

        // `std/path` is imported by main, `std/http` (`mime.kr`), and `std/docs`, and must share one module index.
        let path_mods: Vec<usize> = project
            .modules
            .iter()
            .enumerate()
            .filter(|(_, m)| m.path == "std/path")
            .map(|(i, _)| i)
            .collect();
        assert_eq!(path_mods.len(), 1, "std/path must be deduplicated: {:?}", project.modules);
        let path_mod = path_mods[0];
        assert_eq!(project.files[0].imports[0], Some(path_mod));

        let mime = project
            .files
            .iter()
            .find(|f| f.path == Path::new("<std>/http/mime.kr"))
            .expect("bundled mime.kr loaded");
        assert_eq!(mime.imports, [Some(path_mod)]);

        let docs = project
            .files
            .iter()
            .find(|f| f.path == Path::new("<std>/docs/docs.kr"))
            .expect("bundled docs.kr loaded");
        assert!(docs.imports.contains(&Some(path_mod)));

        // Transitive sibling `std/markdown` is shared by both `std/docs` and `std/template`.
        let md_mods: Vec<usize> = project
            .modules
            .iter()
            .enumerate()
            .filter(|(_, m)| m.path == "std/markdown")
            .map(|(i, _)| i)
            .collect();
        assert_eq!(md_mods.len(), 1);

        // Reverse order: transitive import before direct import still deduplicates to one module.
        let reverse = project_in("--- main.kr\nimport \"std/http\"\nimport \"std/path\"\nfn main() {}");
        assert_eq!(messages(&reverse), [""; 0]);
        let rev_paths: Vec<usize> = reverse
            .modules
            .iter()
            .enumerate()
            .filter(|(_, m)| m.path == "std/path")
            .map(|(i, _)| i)
            .collect();
        assert_eq!(rev_paths.len(), 1);
    }

    #[test]
    fn bundled_stdlib_coexists_with_local_module_of_same_name() {
        let project = project(&[
            ("main.kr", "import \"path\" as local_path\nimport mime_type from \"std/http\"\nfn main() { print(local_path.tag(), mime_type(\"a.css\")) }"),
            ("path.kr", "pub fn tag() -> &str { return \"local\" }"),
        ]);
        assert_eq!(messages(&project), [""; 0]);
        let (_, _, errors) = project.check();
        assert!(errors.is_empty(), "{errors:?}");
        let paths: Vec<&str> = project.modules.iter().map(|m| m.path.as_str()).collect();
        assert!(paths.contains(&"path") && paths.contains(&"std/path"), "{paths:?}");
    }

    #[test]
    fn bundled_stdlib_errors_and_suggestions() {
        let avail = stdlib::available_list();
        let first = stdlib::module_names()[0];
        let with = |import: &str| {
            mistake(&[
                ("main.kr", &format!("import {import}\nfn main() {{}}")),
                // Even if a user creates `std/foo.kr`, `"std/..."` never loads from disk.
                ("std/foo.kr", "pub fn nope() {}"),
            ])
        };
        assert_eq!(
            with("\"std\""),
            format!(
                "`std` is the standard library, not a module | available standard library modules: {avail} | help: import a module inside it instead, such as `import \"std/{first}\"`"
            )
        );
        assert_eq!(
            with("\"std/foo\""),
            format!("cannot find module \"std/foo\" | available standard library modules: {avail}")
        );
        assert_eq!(
            with("\"std/website\""),
            format!("cannot find module \"std/website\" | available standard library modules: {avail}")
        );
        assert_eq!(
            with("\"std/htp\""),
            "cannot find module \"std/htp\" | help: did you mean `\"std/http\"`?"
        );
        assert_eq!(
            with("\"std/HTTP\""),
            "cannot find module \"std/HTTP\" | help: did you mean `\"std/http\"`?"
        );
        assert_eq!(
            with("\"std/http/mime\""),
            "cannot find module \"std/http/mime\" | `std/http/mime.kr` is part of module \"std/http\", not a separate module | help: write `import \"std/http\"`"
        );
        assert_eq!(
            with("\"std/http/mime.kr\""),
            "module path cannot end with `.kr` | `std/http/mime.kr` is part of module \"std/http\", not a separate module | help: write `\"std/http\"`"
        );
    }

    /// A running program never shows the full path of the computer that it was built on.
    #[test]
    fn a_running_program_shows_short_names_of_files() {
        let project = project(&[("main.kr", "import \"std/json\"\nimport \"shop\"\n"), ("shop/cart.kr", "")]);
        let shown = project.shown_sources();
        let names: Vec<&str> = shown.iter().map(|(file, _)| file.name.as_str()).collect();
        assert!(names.contains(&"main.kr") && names.contains(&"shop/cart.kr"), "{names:?}");
        assert!(names.contains(&"std/json/parse.kr"), "{names:?}");
        assert!(names.iter().all(|name| !name.contains("no-such-folder") && !name.contains('<')), "{names:?}");
    }

    #[test]
    fn bundled_stdlib_virtual_paths_render_and_lint_cleanly() {
        let project = project(&[(
            "main.kr",
            "import sort from \"std/collections\"\nstruct Boxed { x: int }\nfn main() {\n    let mut xs = [Boxed(x: 1)]\n    sort(&mut xs)\n}\n",
        )]);
        assert_eq!(messages(&project), [""; 0]);
        // Trigger a generic type error inside `<std>/collections/sort.kr` to verify virtual path rendering.
        let (_, _, errors) = project.check();
        assert!(!errors.is_empty());
        let rendered = project.render(&errors[0]);
        assert!(rendered.contains("<std>/collections/sort.kr:"), "{rendered}");
        assert_eq!(project.place(errors[0].span.start), "/no-such-folder/main.kr:5:5");

        // Valid stdlib usage produces zero errors in `analysis` and `lint`.
        let clean = project_in(
            "--- main.kr\nimport { BTreeMap } from \"std/collections\"\nimport { parse } from \"std/json\"\nfn main() {\n    let mut m = BTreeMap[int, str].new()\n    m.insert(1, str(\"ok\"))\n    let v = parse(\"[1, 2]\") else { return }\n    print(m.len(), v.to_text())\n}\n",
        );
        assert_eq!(messages(&clean), [""; 0]);
        let analysis = crate::analysis::Analysis::of_project(&clean, &clean.files[0].program, |f| f.module == 0);
        let lints = crate::lint::check_project(&clean, &analysis);
        assert!(lints.is_empty(), "{lints:?}");
    }

    /// The names in a program lead to all functions of a type, but only the ones that something calls are checked.
    #[test]
    fn a_function_of_the_library_is_checked_once_something_calls_it() {
        let checked = |rest: &str| {
            let project = project_in(&format!("--- main.kr\nimport {{ Json }} from \"std/json\"\nimport \"std/json\"\n{rest}"));
            let (program, registry, errors) = project.check();
            assert!(errors.is_empty(), "{errors:?}");
            // The last stage looks at everything that the program runs.
            let mut module = crate::ir::lower(&program, &registry);
            assert!(crate::unused::remove_unused_std(&mut module, &registry), "{rest}");
            move |name: &str| !registry.left_out.contains(&format!("std/json::{name}"))
        };
        let read = checked("fn main() {\n    let data = json.parse(\"[1]\") else _ { return }\n    print(data.to_text())\n}");
        assert!(read("Json.to_text") && read("write") && read("any_value") && read("syntax_error"));
        for other in ["Json.set", "Json.remove", "wrong_kind", "Json.equals", "are_equal", "object_of", "Parser.variant"] {
            assert!(!read(other), "{other}");
        }
        let set = checked("fn change(data: &mut Json) { data.set(\"a\", 1) }\nfn main() {}");
        assert!(set("Json.set") && set("wrong_kind") && set("int_of") && !set("Json.add") && !set("are_equal") && !set("any_value"));
        // Each of these compares two of them.
        for compares in [
            "fn same(a: &Json, b: &Json) -> bool { return *a == *b }",
            "fn alike[T: Equatable](a: &T, b: &T) -> bool { return a == b }\nfn same(a: &Json, b: &Json) -> bool { return alike(a, b) }",
            "fn same(a: &Json?, b: &Json?) -> bool { return a != b }",
            "fn same(a: &[Json], b: &Json) -> bool { return a.contains(b) }",
            "fn same(a: &[Json], b: &Json) -> bool { return (a.index_of(b) else 9) == 9 }",
            "fn same(a: &[Json; 2], b: &Json) -> bool { return a.contains(b) }",
            "fn same(a: &[str: Json], b: &[str: Json]) -> bool { return a == b }",
            "struct Two { one: Json, two: [Json] }\nfn same(a: &Two, b: &Two) -> bool { return a == b }",
            "fn is_in[T: Equatable](all: &[T], one: &T) -> bool { return all.contains(one) }\nfn same(a: &[Json], b: &Json) -> bool { return is_in(a, b) }",
        ] {
            let has = checked(&format!("{compares}\nfn main() {{}}"));
            assert!(has("Json.equals") && has("are_equal") && has("equal_slowly") && !has("Json.set"), "{compares}");
        }
        // With `none`, nothing is compared.
        let gone = checked("fn is_gone(data: &Json) -> bool { return data.get(\"a\") == none || none != data.at(1) }\nfn main() {}");
        assert!(gone("Json.get") && gone("Json.at") && !gone("Json.equals"));
        // A function counts also as a value.
        let value = checked("fn main() {\n    let show: fn(&Json) -> str = Json.to_pretty\n    print(show(&Json.Null))\n}");
        assert!(value("write_pretty") && !value("Json.set"));
    }

    /// The same for programs in which nothing is generic and nothing has an `impl`: these take another way through the checker.
    #[test]
    fn a_call_counts_in_a_program_without_anything_generic() {
        for program in [
            "fn main() { print(path.join(\"a\", \"b\")) }",
            "fn main() {}\ntest \"joined\" { assert(path.join(\"a\", \"b\") == \"a/b\") }",
            "fn main() {\n    let both: fn(&str, &str) -> str = path.join\n    print(both(\"a\", \"b\"))\n}",
            "fn main() {\n    let inside = |name: &str| path.join(\"a\", name)\n    print(inside(\"b\"))\n}",
            "struct Folder {\n    name: str\n    fn with(&self, name: &str) -> str { return path.join(&self.name, name) }\n}\nfn main() { print(Folder(name: \"a\").with(\"b\")) }",
            "struct Folder {\n    name: str\n    auto fn close(self) { print(path.join(&self.name, \"b\")) }\n}\nfn main() { let _folder = Folder(name: \"a\") }",
            "fn or_none(name: &str) -> str? {\n    if name == \"\" { return none }\n    return path.join(\"a\", name)\n}\nfn main() { print(or_none(\"b\") else \"\") }",
        ] {
            let project = project_in(&format!("--- main.kr\nimport \"std/path\"\n{program}"));
            let (program_of, registry, errors) = project.check();
            assert!(errors.is_empty(), "{program}: {errors:?}");
            let mut module = crate::ir::lower(&program_of, &registry);
            assert!(crate::unused::remove_unused_std(&mut module, &registry), "{program}");
            let left_out = |name: &str| registry.left_out.contains(&format!("std/path::{name}"));
            assert!(!left_out("join") && left_out("dirname"), "{program}");
        }
    }

    /// A program is only checked with the functions of the library that it can call, so a mistake in another one is found here.
    #[test]
    fn every_function_of_the_library_is_right() {
        let modules = stdlib::module_names();
        assert!(modules.len() > 20, "{modules:?}");
        let imports: String = modules.iter().map(|name| format!("import \"std/{name}\"\n")).collect();
        let project = project_in(&format!("--- main.kr\n{imports}fn main() {{}}"));
        let (program, registry, errors) = project.check_all();
        assert!(errors.is_empty() && project.errors().next().is_none(), "{errors:?}");
        assert!(program.left_out.is_none() && registry.left_out.is_empty());
        // The same program without them leaves out nearly everything.
        let (program, ..) = project.check();
        let all: usize = program.items.iter().map(|item| item.functions().len()).sum();
        let left_out = program.left_out.map_or(0, |functions| functions.len());
        assert!(left_out > all / 2, "{left_out} of {all}");
    }

    /// If nothing leads from the public names of the library to one of its functions, only the compiler can call that one. Then
    /// `also_calls` has to know it.
    #[test]
    fn every_function_of_the_library_has_a_way_to_it() {
        let imports: String = stdlib::module_names().iter().map(|name| format!("import \"std/{name}\"\n")).collect();
        let project = project_in(&format!("--- main.kr\n{imports}fn main() {{}}"));
        let (program, mut items, _) = names::join_with_names(&project, false);
        let public = program.items.iter().filter_map(|item| match item {
            Item::Fn(f) => f.is_pub.then_some(&f.name),
            Item::Struct(s) => s.is_pub.then_some(&s.name),
            Item::Enum(e) => e.is_pub.then_some(&e.name),
            Item::Trait(t) => t.is_pub.then_some(&t.name),
            Item::Const(c) => c.is_pub.then_some(&c.name),
            _ => None,
        });
        let public: HashSet<&str> = public.map(|name| &name.name[..]).collect();
        // As if the program had each of them.
        for item in items.iter_mut().filter(|item| item.item.as_deref().is_some_and(|name| public.contains(name))) {
            item.file = 0;
        }
        let left_out = names::left_out(&project, &items);
        let functions = program.items.iter().flat_map(Item::functions).filter(|f| left_out.contains(&f.span));
        let functions: Vec<_> = functions.map(|f| names::with_shown_paths(&f.key())).collect();
        assert_eq!(functions, [""; 0]);
    }

    /// The program with every function of the library left out, also the ones that it calls.
    fn with_too_much_left_out(rest: &str) -> (Program, TypeRegistry) {
        let project = project_in(&format!("--- main.kr\n{rest}"));
        let (mut program, items, errors) = names::join_with_names(&project, false);
        let in_library = items.iter().filter(|item| project.files[item.file].path.starts_with("<std>"));
        program.left_out = Some(in_library.flat_map(|item| &item.functions).copied().collect());
        let (program, registry, errors) = project.check_joined(program, errors);
        assert!(errors.is_empty(), "{errors:?}");
        (program, registry)
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "the program needs `std/collections::sort[i64]`")]
    fn a_version_that_was_left_out_is_noticed() {
        with_too_much_left_out("import { sort } from \"std/collections\"\nfn main() {\n    let mut a = [2, 1]\n    sort(&mut a)\n}");
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "the program needs `std/path::basename`")]
    fn an_ordinary_function_that_was_left_out_is_noticed() {
        let (program, registry) = with_too_much_left_out("import \"std/path\"\nfn main() { print(path.basename(\"a/b\")) }");
        let mut module = crate::ir::lower(&program, &registry);
        let _ = crate::unused::remove_unused_std(&mut module, &registry);
    }

    #[test]
    fn only_what_the_program_can_call_is_checked() {
        let left_out = |rest: &str| {
            let (program, registry, errors) = project_in(&format!("--- main.kr\n{rest}")).check();
            assert!(errors.is_empty() && registry.missed.is_none(), "{errors:?}");
            let left_out = program.left_out.as_ref().expect("the program imports something");
            let functions = program.items.iter().flat_map(Item::functions).filter(|f| left_out.contains(&f.span));
            functions.map(|f| names::with_shown_paths(&f.key())).collect::<Vec<_>>()
        };
        let sort = left_out("import { sort } from \"std/collections\"\nfn main() {\n    let mut a = [2, 1]\n    sort(&mut a)\n}");
        let has = |name: &str| sort.iter().any(|f| f.ends_with(name));
        assert!(has("BTreeMap.insert") && has("Deque.new") && has("sort_by") && !has(".sort") && !has("sift_down"), "{sort:?}");
        // A type counts with all its functions, and with the types in its fields.
        let set = left_out("import { Set } from \"std/collections\"\nfn all(s: &Set[int]) -> usize { return s.len() }\nfn main() {}");
        assert!(!set.iter().any(|f| f.contains("Set.")) && set.iter().any(|f| f.contains("BTreeMap.")), "{set:?}");
        // The `Mutex` stands only in types of the module that this program doesn't use.
        let method = left_out("import { Method } from \"std/http\"\nfn main() { print(Method.Get) }");
        assert!(method.iter().any(|f| f.ends_with("Mutex.close")), "{method:?}");
        // The checker picks these by the types, and nothing else has their names.
        left_out("import \"std/sync\"\nfn work() {}\nfn risky() fails str {}\nfn one(n: int) {}\nfn main() {\n    sync.spawn(work)\n    sync.wait_each([sync.spawn(work)])\n    sync.wait_each([sync.spawn(risky)]) else e { print(e) }\n    print(sync.catch_panic(one, 1))\n}");
    }

    /// The file with the traits of the language has some things that no other file can have, such as `trait From[X]`.
    #[test]
    fn the_file_with_the_traits_can_be_opened_itself() {
        let (file, text) = stdlib::files("traits").next().unwrap();
        let path = Path::new("/no-such-folder/traits").join(file);
        let project = load(&path, &[(path.clone(), text.to_string())].into()).expect("loads");
        let errors = project.check().2;
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[test]
    fn kraken_toml_custom_entry_sets_module_root() {
        let root = std::env::temp_dir().join(format!(
            "kraken_modules_custom_entry_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        for (rel, body) in [
            (
                "kraken.toml",
                "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nentry = \"app/server.kr\"\n",
            ),
            ("app/server.kr", "import \"net/http\"\nfn main() { print(http.code()) }\n"),
            (
                "app/net/http/http.kr",
                "import \"util\"\npub fn code() -> int { return util.answer() }\n",
            ),
            ("app/util/util.kr", "pub fn answer() -> int { return 42 }\n"),
        ] {
            let path = root.join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, body).unwrap();
        }
        let http_file = root.join("app/net/http/http.kr");
        let loaded = load(&http_file, &Unsaved::new()).expect("load nested module under custom entry");
        let errs = messages(&loaded);
        let (_, _, check_errs) = loaded.check();
        let _ = fs::remove_dir_all(&root);
        assert_eq!(errs, [""; 0]);
        assert!(check_errs.is_empty(), "{check_errs:?}");
    }
}
