//! Finds and reads the files of a program.
//!
//! `import "net/http"` leads to the folder `net/http` below the program's top folder, whichever file
//! it is written in. All `.kr` files in that folder are one module. A file directly in the top folder
//! is a module by itself, so running one file never reads the ones next to it.

use std::collections::{BTreeMap, HashMap};
use std::path::{Component, Path, PathBuf};
use std::{fs, io};

use crate::ast::{Import, Item, Program};
use crate::diagnostics::{self, ColorMode};
use crate::lint::Style;
use crate::{checker, lexer, names, parser};
use crate::span::{Diagnostic, SourceFile, Span};
use crate::token::TokenKind;
use crate::types::TypeRegistry;

/// Text that is used in place of what is on disk, such as a file that isn't saved yet in the editor.
/// The paths have to start the same way as the path of the opened file.
pub type Unsaved = HashMap<PathBuf, String>;

/// Every file that a program needs.
#[derive(Debug)]
pub struct Project {
    /// The folder that the paths after `import` start from.
    pub top: PathBuf,
    /// The opened file is the first one.
    pub files: Vec<LoadedFile>,
    /// The module of the opened file is the first one.
    pub modules: Vec<Module>,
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
    /// The path that `import` uses for it, such as `net/http`.
    pub path: String,
    /// Where its files are in `Project::files`, in the order of their names.
    pub files: Vec<usize>,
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

    /// Checks all files as one program, and returns that program too. The mistakes are the ones that
    /// loading didn't report. With mistakes in `errors()`, they can be a consequence of those.
    pub fn check(&self) -> (Program, TypeRegistry, Vec<Diagnostic>) {
        let (program, mut errors) = names::join(self);
        let (registry, found) = checker::check_with_recovery(&program);
        errors.extend(found);
        checker::drop_consequences(&mut errors);
        errors.iter_mut().for_each(|error| names::show(self, error));
        (program, registry, errors)
    }

    /// Writes a mistake out with the file and line it is on, and with every other place it points at.
    #[allow(dead_code)]
    pub fn render(&self, diagnostic: &Diagnostic) -> String {
        self.render_with(diagnostic, &ColorMode::Never.style(false))
    }

    /// The same, in the colours of a terminal.
    pub fn render_with(&self, diagnostic: &Diagnostic, style: &Style) -> String {
        let files: Vec<_> = self.files.iter().map(|file| (&file.source, file.start)).collect();
        let origin = diagnostic.origin.map(|origin| self.place(origin.start));
        diagnostics::render(diagnostic, &files, origin, style)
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

/// Reads the same files as `load`, and then every other `.kr` file below the top folder. A folder
/// with its own `main.kr` is another program, so it is left out.
#[allow(dead_code)]
pub fn load_all(path: &Path, unsaved: &Unsaved) -> io::Result<Project> {
    let mut loader = start(path, unsaved)?;
    loader.follow_imports();
    loader.add_the_rest();
    Ok(loader.finish())
}

fn start<'a>(path: &Path, unsaved: &'a Unsaved) -> io::Result<Loader<'a>> {
    let mut loader = Loader {
        unsaved,
        project: Project {
            top: PathBuf::new(),
            files: Vec::new(),
            modules: Vec::new(),
        },
        by_path: HashMap::new(),
        folders: HashMap::new(),
        next_start: 0,
        followed: 0,
    };
    let text = loader.read(path)?;
    let opened = loader.parse(path.to_path_buf(), text, 0);
    let folder = path.parent().unwrap_or(Path::new("")).to_path_buf();
    let above = if has_main(&opened.program) { None } else { loader.top_above(&folder) };
    let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    loader.project.files.push(opened);
    match above {
        Some((top, module)) if !module.is_empty() => {
            loader.project.top = top;
            let files = loader.sources_in(&folder);
            loader.add_module(module, files);
        }
        _ => {
            loader.project.top = folder;
            loader.add_module(stem, Vec::new());
        }
    }
    Ok(loader)
}

fn has_main(program: &Program) -> bool {
    let is_main = |item: &Item| matches!(item, Item::Fn(f) if f.name.name == "main");
    program.items.iter().any(is_main)
}

/// The names in a folder, with true for the ones that are folders themselves.
type Names = BTreeMap<String, bool>;

struct Loader<'a> {
    unsaved: &'a Unsaved,
    project: Project,
    by_path: HashMap<String, usize>,
    folders: HashMap<PathBuf, Names>,
    /// The position of the first byte of the next file.
    next_start: usize,
    /// How many files had their imports looked up.
    followed: usize,
}

impl Loader<'_> {
    fn finish(mut self) -> Project {
        self.follow_imports();
        self.report_loops();
        self.project
    }

    // --- files and folders ---

    fn read(&self, path: &Path) -> io::Result<String> {
        match self.unsaved.get(path) {
            Some(text) => Ok(text.clone()),
            None => fs::read_to_string(path),
        }
    }

    /// What is in a folder. Empty if it isn't there or can't be read.
    ///
    /// Names are compared with this list. A Mac opens `HTTP/a.kr` for `http/a.kr`, but Linux doesn't,
    /// and a program has to mean the same on both.
    fn names_in(&mut self, folder: &Path) -> &Names {
        let unsaved = self.unsaved;
        self.folders.entry(folder.to_path_buf()).or_insert_with(|| {
            let mut names = Names::new();
            for entry in fs::read_dir(on_disk(folder)).into_iter().flatten().flatten() {
                if let Ok(name) = entry.file_name().into_string() {
                    let is_folder = entry.path().is_dir();
                    names.insert(name, is_folder);
                }
            }
            for path in unsaved.keys() {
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

    /// Finds the nearest folder with a `main.kr`, starting with this one and going up. Returns it with
    /// the path from there to here. The search ends at a folder with `.git`.
    fn top_above(&mut self, folder: &Path) -> Option<(PathBuf, String)> {
        let mut top = folder.to_path_buf();
        let mut below: Vec<String> = Vec::new();
        loop {
            if self.names_in(&top).get("main.kr") == Some(&false) {
                below.reverse();
                return Some((top, below.join("/")));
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
        let start = self.next_start;
        self.next_start += text.len() + 1;
        let (mut tokens, mut errors) = lexer::lex_with_recovery(&text);
        for token in &mut tokens {
            token.span = token.span.moved(start);
        }
        for error in &mut errors {
            error.span = error.span.moved(start);
        }
        let (program, wrong) = parser::parse_with_recovery(&tokens);
        // A character that can't be read makes the parser stumble too, and says more by itself.
        if errors.is_empty() {
            errors = wrong;
        }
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
    fn add_module(&mut self, path: String, mut files: Vec<PathBuf>) -> usize {
        let module = self.project.modules.len();
        self.by_path.insert(path.clone(), module);
        self.project.modules.push(Module {
            path,
            files: Vec::new(),
        });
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
                    file.errors.push(Diagnostic::error(format!("could not read this file: {err}"), place));
                    file
                }
            };
            found.push(self.project.files.len());
            self.project.files.push(file);
        }
        self.project.modules[module].files = found;
        module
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
        }
    }

    fn module_for(&mut self, import: &Import, own: usize) -> Result<usize, Box<Diagnostic>> {
        let path = &import.path;
        let error = |message: String| Err(Box::new(Diagnostic::error(message, path.span)));
        if let Some(problem) = wrong_path(&path.name) {
            return error(problem);
        }
        if let Some(&module) = self.by_path.get(&path.name) {
            if module != own {
                return Ok(module);
            }
            return error(match self.project.modules[own].files.len() {
                1 => format!("this file is the module \"{}\", so it can't import it", path.name),
                _ => format!(
                    "this file is part of the module \"{}\" already, so it can use everything in it without an import",
                    path.name
                ),
            });
        }
        let files = match self.find(&path.name) {
            Ok(files) => files,
            Err((message, note)) => {
                let mut problem = Diagnostic::error(message, path.span);
                problem.notes.extend(note);
                return Err(Box::new(problem));
            }
        };
        Ok(self.add_module(path.name.clone(), files))
    }

    /// Finds the files of a module. The error is a message with an optional note.
    fn find(&mut self, path: &str) -> Result<Vec<PathBuf>, (String, Option<String>)> {
        let parts: Vec<&str> = path.split('/').collect();
        let mut folder = self.project.top.clone();
        for (i, part) in parts.iter().enumerate() {
            let is_last = i + 1 == parts.len();
            let source = format!("{part}.kr");
            let names = self.names_in(&folder);
            let has_folder = names.get(*part) == Some(&true);
            let has_file = names.get(&source) == Some(&false);
            if i == 0 && has_folder && has_file {
                return Err((
                    format!("the file `{source}` and the folder `{part}` are both called \"{part}\""),
                    Some("rename one of them, or move the file into the folder".to_string()),
                ));
            }
            if has_folder {
                folder.push(part);
                continue;
            }
            if i == 0 && is_last && has_file {
                return Ok(vec![folder.join(source)]);
            }
            let missing = format!("there is no module \"{path}\"");
            let same = |name: &&String| name.eq_ignore_ascii_case(part) || name.eq_ignore_ascii_case(&source);
            if let Some(other) = names.keys().find(same) {
                let inside = parts[..i].join("/");
                if *other == source && !is_last {
                    return Err((missing, Some(format!("`{part}` is a file here, not a folder"))));
                }
                if *other == source {
                    return Err((
                        missing,
                        Some(format!(
                            "`{inside}/{source}` is part of the module \"{inside}\", so write `import \"{inside}\"`"
                        )),
                    ));
                }
                return Err((
                    missing,
                    Some(format!("upper and lower case have to match, and this is called `{other}`")),
                ));
            }
            let place = shown(&folder.join(part));
            let note = match i {
                0 if is_last => format!("there is no file `{place}.kr` and no folder `{place}`"),
                _ => format!("there is no folder `{place}`"),
            };
            return Err((missing, Some(note)));
        }
        let sources = self.sources_in(&folder);
        if sources.is_empty() {
            let mut inside = self.folders_in(&folder).into_iter();
            let module = inside.find(|name| !self.sources_in(&folder.join(name)).is_empty());
            let note = module.map(|m| format!("the folder inside it is a module by itself: `import \"{path}/{m}\"`"));
            return Err((format!("there are no `.kr` files directly in the folder `{}`", shown(&folder)), note));
        }
        Ok(sources)
    }

    /// The names of the folders in a folder, without hidden ones.
    fn folders_in(&mut self, folder: &Path) -> Vec<String> {
        let names = self.names_in(folder).iter();
        names.filter(|(name, is_folder)| **is_folder && !name.starts_with('.')).map(|(name, _)| name.clone()).collect()
    }

    /// Reports modules that import each other in a circle.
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
                let Some(&(to, file, span)) = imports[*module].get(*next) else {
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
                        let from = way.iter().position(|(m, _)| *m == to).unwrap_or(0);
                        let steps: Vec<String> = way[from..]
                            .iter()
                            .map(|&(m, next)| {
                                let (to, _, span) = imports[m][next - 1];
                                let name = |m: usize| &project.modules[m].path;
                                format!("\"{}\" imports \"{}\" at {}", name(m), name(to), project.place(span.start))
                            })
                            .collect();
                        let message = format!(
                            "modules can't import each other in a circle, and \"{}\" leads back here",
                            project.modules[to].path
                        );
                        errors.push((file, Diagnostic::error(message, span).with_note(steps.join(", and "))));
                    }
                }
            }
        }
        for (file, error) in errors {
            self.project.files[file].errors.push(error);
        }
    }

    // --- everything below the top folder ---

    fn add_the_rest(&mut self) {
        let top = self.project.top.clone();
        for file in self.sources_in(&top) {
            let module = file.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            if !self.by_path.contains_key(&module) {
                self.add_module(module, vec![file]);
            }
        }
        let mut folders = vec![(top, String::new())];
        while let Some((folder, path)) = folders.pop() {
            for name in self.folders_in(&folder) {
                let inside = folder.join(&name);
                // A link back to a folder above would never end.
                let is_link = fs::symlink_metadata(&inside).is_ok_and(|m| m.is_symlink());
                if is_link || name == "target" || self.names_in(&inside).contains_key("main.kr") {
                    continue;
                }
                let module = if path.is_empty() { name } else { format!("{path}/{name}") };
                let files = self.sources_in(&inside);
                if !self.by_path.contains_key(&module) && !files.is_empty() {
                    self.add_module(module.clone(), files);
                }
                folders.push((inside, module));
            }
        }
    }
}

/// What is wrong with the text after `import`, if it can't be a path at all.
fn wrong_path(path: &str) -> Option<String> {
    if path.is_empty() {
        return Some("write a module between the quotes, such as `\"net/http\"`".to_string());
    }
    if let Some(module) = path.strip_suffix(".kr") {
        return Some(format!("write a module without `.kr`, as in `\"{}\"`", module.escape_debug()));
    }
    if path.starts_with('/') || path.split('/').any(|part| part == "." || part == "..") {
        return Some(
            "a module's path starts at the program's top folder, so it can't have `.`, `..` or a `/` at the start"
                .to_string(),
        );
    }
    for part in path.split('/') {
        if part.is_empty() {
            return Some("a module's path needs a name on both sides of every `/`".to_string());
        }
        let is_name = part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !is_name || part.starts_with(|c: char| c.is_ascii_digit()) {
            let part = part.escape_debug();
            return Some(format!(
                "`{part}` can't be part of a module's path: use letters, digits and `_`, and don't start with a digit"
            ));
        }
        if TokenKind::keyword(part).is_some() {
            return Some(format!("`{part}` is a keyword, so a module can't be called that"));
        }
    }
    if path == "std" || path.starts_with("std/") {
        return Some("`std` is kept for the standard library, which isn't there yet".to_string());
    }
    None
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

    /// The only mistake in a program, with its note.
    fn mistake(files: &[(&str, &str)]) -> String {
        let project = project(files);
        let errors: Vec<_> = project.errors().collect();
        assert_eq!(errors.len(), 1, "{errors:?}");
        let note: String = errors[0].notes.iter().map(|n| format!(" | {n}")).collect();
        errors[0].message.clone() + &note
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
            .with_note("note")
            .with_origin(span(0, "\"b\""));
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
  = note: note, because of /no-such-folder/main.kr:2:8";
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
        assert_eq!(messages(&alone), ["there is no module \"math\""]);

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
            ("\"\"", "write a module between the quotes, such as `\"net/http\"`"),
            ("\"/net\"", "a module's path starts at the program's top folder, so it can't have `.`, `..` or a `/` at the start"),
            ("\"../net\"", "a module's path starts at the program's top folder, so it can't have `.`, `..` or a `/` at the start"),
            ("\"net//http\"", "a module's path needs a name on both sides of every `/`"),
            ("\"net/\"", "a module's path needs a name on both sides of every `/`"),
            ("\"net/a.kr\"", "write a module without `.kr`, as in `\"net/a\"`"),
            ("\"my-net\"", "`my-net` can't be part of a module's path: use letters, digits and `_`, and don't start with a digit"),
            ("\"2d\"", "`2d` can't be part of a module's path: use letters, digits and `_`, and don't start with a digit"),
            ("\"net\\nx\"", "`net\\nx` can't be part of a module's path: use letters, digits and `_`, and don't start with a digit"),
            ("\"net/for\"", "`for` is a keyword, so a module can't be called that"),
            ("\"std/http\"", "`std` is kept for the standard library, which isn't there yet"),
            ("\"main\"", "this file is the module \"main\", so it can't import it"),
            ("\"nope\"", "there is no module \"nope\" | there is no file `/no-such-folder/nope.kr` and no folder `/no-such-folder/nope`"),
            ("\"net/nope\"", "there is no module \"net/nope\" | there is no folder `/no-such-folder/net/nope`"),
            ("\"net/a\"", "there is no module \"net/a\" | `net/a.kr` is part of the module \"net\", so write `import \"net\"`"),
            ("\"list/x\"", "there is no module \"list/x\" | `list` is a file here, not a folder"),
            ("\"NET\"", "there is no module \"NET\" | upper and lower case have to match, and this is called `net`"),
            ("\"upper\"", "there is no module \"upper\" | upper and lower case have to match, and this is called `Upper.kr`"),
            ("\"both\"", "the file `both.kr` and the folder `both` are both called \"both\" | rename one of them, or move the file into the folder"),
            ("\"only\"", "there are no `.kr` files directly in the folder `/no-such-folder/only` | the folder inside it is a module by itself: `import \"only/folders\"`"),
        ] {
            assert_eq!(with(import), expected, "import {import}");
        }
    }

    #[test]
    fn a_module_cannot_import_itself_or_go_in_a_circle() {
        let own = mistake(&[("main.kr", "import \"a\"\nfn main() {}"), ("a/x.kr", "import \"a\""), ("a/y.kr", "")]);
        assert_eq!(
            own,
            "this file is part of the module \"a\" already, so it can use everything in it without an import"
        );
        let circle = mistake(&[
            ("main.kr", "import \"a\"\nfn main() {}"),
            ("a.kr", "import \"b\""),
            ("b.kr", "\nimport \"c\""),
            ("c.kr", "import \"a\""),
        ]);
        assert_eq!(
            circle,
            "modules can't import each other in a circle, and \"a\" leads back here | \"a\" imports \"b\" at /no-such-folder/a.kr:1:1, and \"b\" imports \"c\" at /no-such-folder/b.kr:2:1, and \"c\" imports \"a\" at /no-such-folder/c.kr:1:1"
        );
        // Two ways to the same module aren't a circle.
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
        assert_eq!(found[0], "there is no module \"net\"");
        assert!(found[1].starts_with("could not read this file: "), "{found:?}");
        assert_eq!(project.modules[1].files.len(), 2);
    }
}
