//! Finds what the parts of a program can reach outside of it: files, the network, other programs, C code and the
//! environment variables, with the places in the code.
//!
//! A part is a library, or a module of the program. It reaches what the items that it names can reach, also if one of
//! them is only passed on as a value. The names are enough, without any types: a value whose method is called comes from
//! a function or a type that the part names, or somebody else gave it. Then that one decided it. So the list of a library
//! is the same in every program.

use std::collections::{HashMap, VecDeque};

use crate::ast::Item;
use crate::c_code::{self, Settings};
use crate::libraries::Library;
use crate::modules::{LoadedFile, Project};
use crate::names::{self, Named, is_c_name, module_of};
use crate::span::Diagnostic;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Files,
    Network,
    Programs,
    C,
    Environment,
}

impl Kind {
    pub const ALL: [Kind; 5] = [Kind::Files, Kind::Network, Kind::Programs, Kind::C, Kind::Environment];

    /// The word for it in `kraken.lock` and after `--allow`.
    pub fn word(self) -> &'static str {
        match self {
            Kind::Files => "files",
            Kind::Network => "net",
            Kind::Programs => "programs",
            Kind::C => "c",
            Kind::Environment => "env",
        }
    }

    pub fn from_word(word: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|kind| kind.word() == word)
    }

    /// How a message calls it.
    pub fn shown(self) -> &'static str {
        match self {
            Kind::Files => "files",
            Kind::Network => "the network",
            Kind::Programs => "other programs",
            Kind::C => "C code",
            Kind::Environment => "environment variables",
        }
    }
}

/// What has a list of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// One module of the project itself.
    Module(usize),
    /// Everything that was opened, if that is a library.
    Opened,
    /// One of `Project::libraries`.
    Library(usize),
}

/// Something outside of the program that a part can reach.
#[derive(Debug, Clone, PartialEq)]
pub struct Reached {
    pub kind: Kind,
    /// What the part names for it: a module as its `import` has it, `read_file`, or a C header.
    pub through: String,
    /// Every place where it does, in the order of the files. Empty for an entry in `kraken.toml`.
    pub places: Vec<usize>,
    /// The place of such an entry: `kraken.toml:7:9`.
    pub entry: Option<String>,
    /// Whether only its tests reach this kind.
    pub in_tests: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct List {
    pub part: Part,
    pub reaches: Vec<Reached>,
}

/// What a function, or a type with its functions, does outside of the program, if the runtime has the code for it. The
/// bodies in the file of such a module are only there for the checker, so nothing can be found in them. A test compares
/// this with the functions of the system that the code really calls.
///
/// If a later Kraken finds more in a library than the one that wrote `kraken.lock`, each project with this library stops
/// until somebody allows it. So for what is there already, this and `by_itself` may only find more in a version such as
/// 0.5.0, and not in 0.4.1, and `CHANGELOG.md` says it. The one exception is a hole through which a library reaches
/// something without the question. That is repaired at once, and `CHANGELOG.md` says that too.
fn by_runtime(module: &str, item: &str) -> Option<Kind> {
    match (module, item) {
        // It only puts quotes around a text.
        ("sqlite", "fts5_quote") => None,
        // Any open database can attach other files.
        ("fs" | "sqlite", _) => Some(Kind::Files),
        // They only end the servers of this program.
        ("net", "stop" | "stopping" | "stopping_ms" | "stop_on_signals") => None,
        ("net" | "tls", _) => Some(Kind::Network),
        ("exec", _) => Some(Kind::Programs),
        // They read any place in memory.
        ("c", "read_text" | "read_bytes") => Some(Kind::C),
        ("os", "env" | "env_all") => Some(Kind::Environment),
        // After it, a short path leads to another file, also for the rest of the program.
        ("os", "chdir") => Some(Kind::Files),
        _ => None,
    }
}

/// Functions that reach more than their type. A `Response` has a place for a function that gets the connection of a
/// visitor, and only these put one there. So they count, and a `Response` alone doesn't, or every library that makes a page
/// would reach the network. They have no `self`, so the type is always written in front of them.
const BY_FUNCTION: [(&str, Kind); 2] =
    [("std/http::Response.take_over", Kind::Network), ("std/http::Response.stream", Kind::Network)];

/// The full name of `function` of the type `ty`, if it is one of those. `is_any` says that `ty` is a type parameter, which
/// can stand for each of their types.
pub fn with_more_than_its_type(ty: &str, function: &str, is_any: bool) -> Option<&'static str> {
    BY_FUNCTION
        .iter()
        .map(|(name, _)| *name)
        .find(|name| name.rsplit_once('.').is_some_and(|(owner, last)| last == function && (is_any || owner == ty)))
}

/// Whether `item` names `other` only because of that place.
fn is_only_for_those(item: &str, other: &str) -> bool {
    item == "std/http::Response" && matches!(other, "std/http::Connection" | "std/http::Leaving")
}

/// What an item reaches by itself, and not through another one.
fn by_itself(name: &str, has_code: bool) -> Option<Kind> {
    if let Some((_, kind)) = BY_FUNCTION.iter().find(|(function, _)| *function == name) {
        return Some(*kind);
    }
    if name == "read_file" {
        return Some(Kind::Files);
    }
    let module = module_of(name);
    if is_c_name(module) {
        return Some(Kind::C);
    }
    let item = name.rsplit("::").next().unwrap_or(name);
    by_runtime(module.strip_prefix("std/")?, item).filter(|_| has_code)
}

/// The items of a program, and what each one names.
struct Graph<'a> {
    numbers: HashMap<&'a str, usize>,
    /// What each item reaches.
    kinds: Vec<Vec<Kind>>,
}

impl<'a> Graph<'a> {
    fn new(items: &'a [Named]) -> Self {
        let mut graph = Graph { numbers: HashMap::new(), kinds: Vec::new() };
        // For each item, the ones that name it.
        let mut named_by: Vec<Vec<usize>> = Vec::new();
        let mut open = VecDeque::new();
        let mut has_code = HashMap::new();
        for item in items {
            let Some(name) = &item.item else { continue };
            *has_code.entry(name.as_str()).or_insert(false) |= item.has_code;
        }
        let mut number = |name: &'a str, graph: &mut Self, named_by: &mut Vec<Vec<usize>>| {
            *graph.numbers.entry(name).or_insert_with(|| {
                let own = by_itself(name, has_code.get(name).copied().unwrap_or(false));
                open.extend(own.map(|kind| (named_by.len(), kind)));
                graph.kinds.push(own.into_iter().collect());
                named_by.push(Vec::new());
                named_by.len() - 1
            })
        };
        for item in items {
            // Nobody can name a test, but what it names has to be known too.
            let own = item.item.as_ref().map(|name| number(name, &mut graph, &mut named_by));
            for (other, _) in &item.names {
                let place = number(other, &mut graph, &mut named_by);
                let is_left_out = item.item.as_deref().is_some_and(|name| is_only_for_those(name, other));
                named_by[place].extend(own.filter(|_| !is_left_out));
            }
        }
        while let Some((item, kind)) = open.pop_front() {
            for &other in &named_by[item] {
                if !graph.kinds[other].contains(&kind) {
                    graph.kinds[other].push(kind);
                    open.push_back((other, kind));
                }
            }
        }
        graph
    }

    fn kinds(&self, name: &str) -> &[Kind] {
        self.numbers.get(name).map_or(&[], |&number| &self.kinds[number])
    }
}

/// Whether a file came with the compiler.
fn is_bundled(file: &LoadedFile) -> bool {
    file.path.starts_with("<std>")
}

/// What each part of a program can reach. With mistakes in the program, there is no list, because it could have a gap.
pub fn of(project: &Project, c: &Settings) -> Result<Vec<List>, Vec<Diagnostic>> {
    let errors: Vec<Diagnostic> = project.errors().cloned().collect();
    if !errors.is_empty() {
        return Err(errors);
    }
    let (.., items, errors) = project.check_with_names(true);
    if errors.is_empty() { Ok(lists(project, &items, c)) } else { Err(errors) }
}

/// The same with the items from `Project::check_with_names`, if there was no mistake.
pub fn lists(project: &Project, items: &[Named], c: &Settings) -> Vec<List> {
    let graph = Graph::new(items);
    // Nothing for a file of the standard library.
    let part_of = |file: &LoadedFile| match project.modules[file.module].library {
        _ if is_bundled(file) => None,
        Some(library) => Some(Part::Library(library)),
        None if project.own_name.is_some() => Some(Part::Opened),
        None => Some(Part::Module(file.module)),
    };
    let parts: Vec<Option<Part>> = project.files.iter().map(part_of).collect();
    let file_of: HashMap<&str, usize> = items.iter().filter_map(|item| Some((item.item.as_deref()?, item.file))).collect();
    let mut lists: Vec<List> = Vec::new();
    for part in parts.iter().flatten() {
        if lists.iter().all(|list| list.part != *part) {
            lists.push(List { part: *part, reaches: Vec::new() });
        }
    }
    lists.sort_by_key(|list| matches!(list.part, Part::Library(_)));
    let mut add = |part: Part, kind: Kind, through: &str, place: usize, in_tests: bool| {
        let Some(list) = lists.iter_mut().find(|list| list.part == part) else { return };
        let is_same = |known: &&mut Reached| known.kind == kind && known.through == through && known.in_tests == in_tests;
        match list.reaches.iter_mut().find(is_same) {
            Some(known) => known.places.push(place),
            None => list.reaches.push(Reached { kind, through: through.to_string(), places: vec![place], entry: None, in_tests }),
        }
    };
    for item in items {
        let Some(part) = parts[item.file] else { continue };
        for (name, span) in &item.names {
            let kinds = graph.kinds(name);
            // A name of C is in the file whose `extern` block has it. With `pub`, other modules can use it too.
            let c_file = || names::c_file(module_of(name));
            let function = BY_FUNCTION.iter().find(|(function, _)| function == name);
            let owner = function.and_then(|(function, _)| Some(function.rsplit_once('.')?.0));
            let other = file_of.get(owner.unwrap_or(name)).copied().or_else(c_file);
            // What the part has itself is in its list anyway, and so is the header of a C function.
            if kinds.is_empty() || other.is_some_and(|other| parts[other] == Some(part)) {
                continue;
            }
            let through = other.map(|other| {
                let (from, to) = (project.files[item.file].module, project.files[other].module);
                project.import_path(from, to).unwrap_or_else(|| project.modules[to].shown().to_string())
            });
            // Nobody has to import `std/http` for `T.take_over`.
            let through = through.as_deref().unwrap_or(if function.is_some() { module_of(name) } else { name });
            kinds.iter().for_each(|&kind| add(part, kind, through, span.start, item.is_test));
        }
    }
    let settings_of = |part: Part| if let Part::Library(library) = part { &project.libraries[library].c } else { c };
    // In a library, a path starts at its folder, and not at the place where this computer keeps it.
    let shown = |part: Part, path: &str| match part {
        Part::Library(library) => {
            let folder = format!("{}/", project.libraries[library].folder.display());
            path.strip_prefix(&folder).unwrap_or(path).to_string()
        }
        _ => path.to_string(),
    };
    // The code in a header runs even if nothing calls it.
    for (file, part) in project.files.iter().zip(&parts) {
        let Some(part) = part else { continue };
        for item in &file.program.items {
            let Item::Extern(block) = item else { continue };
            let folder = file.path.parent().unwrap_or(&file.path);
            let header = match c_code::header_file(&block.header.name, folder, settings_of(*part)) {
                Some(path) => shown(*part, &path.display().to_string()),
                None => format!("{} of the system", block.header.name),
            };
            add(*part, Kind::C, &header, block.header.span.start, false);
        }
    }
    // This code is a part of the program too, even if no `extern "C"` block names it. So it belongs to the library whose
    // `kraken.toml` has it, or to the module that was opened.
    for (at, list) in lists.iter_mut().enumerate() {
        let part = list.part;
        if at > 0 && !matches!(part, Part::Library(_)) {
            continue;
        }
        let entries = settings_of(part).entries.iter().map(|(through, place)| (shown(part, through), Some(shown(part, place))));
        let kind = Kind::C;
        list.reaches.extend(entries.map(|(through, entry)| Reached { kind, through, places: Vec::new(), entry, in_tests: false }));
    }
    for list in &mut lists {
        let kinds = list.kinds();
        list.reaches.retain(|found| !found.in_tests || !kinds.contains(&found.kind));
        list.reaches.iter_mut().for_each(|found| found.places.sort_unstable());
        list.reaches.sort_by_key(|found| (found.in_tests, found.kind, found.places.first().copied()));
    }
    lists
}

impl Part {
    /// How a list calls it. Two libraries can have the same name if they come with different ones.
    pub fn name(self, project: &Project) -> String {
        let Part::Library(library) = self else {
            let module = if let Part::Module(module) = self { module } else { 0 };
            return project.own_name.clone().unwrap_or_else(|| visible(&project.modules[module].path));
        };
        let Library { name, version, path, .. } = &project.libraries[library];
        let is_double = project.libraries.iter().filter(|other| other.name == *name).count() > 1;
        match names::way_to(path).filter(|_| is_double) {
            Some(way) => format!("{name} {version} of {way}"),
            None => format!("{name} {version}"),
        }
    }

    /// A place in it. In a library, it starts at its folder: `src/names.kr:3:5`.
    fn place(self, project: &Project, position: usize) -> String {
        let place = project.place(position);
        let folder = match self {
            Part::Library(library) => &project.libraries[library].folder,
            _ => return place,
        };
        place.strip_prefix(&format!("{}/", folder.display())).map(String::from).unwrap_or(place)
    }
}

impl Reached {
    /// `std/net, in src/report.kr:9:15`.
    fn where_it_is(&self, part: Part, project: &Project) -> String {
        let place = self.entry.clone().or_else(|| Some(part.place(project, *self.places.first()?)));
        visible(&format!("{}, in {}", self.through, place.unwrap_or_default()))
    }
}

impl List {
    /// What it reaches, without its tests, each kind once and in the order of `Kind::ALL`.
    pub fn kinds(&self) -> Vec<Kind> {
        let is_reached = |kind: &Kind| self.reaches.iter().any(|found| found.kind == *kind && !found.in_tests);
        Kind::ALL.into_iter().filter(is_reached).collect()
    }

    /// The kinds that aren't in `known`, each with its first place: `the network (std/net, in src/report.kr:9:15)`. And
    /// their words, as `--allow` takes them: `files,net`. None if there is nothing new.
    pub fn more_than(&self, known: &[Kind], project: &Project) -> Option<(String, String)> {
        let new: Vec<Kind> = self.kinds().into_iter().filter(|kind| !known.contains(kind)).collect();
        let first = |kind: &Kind| self.reaches.iter().find(|found| found.kind == *kind);
        let text = |found: &Reached| format!("{} ({})", found.kind.shown(), found.where_it_is(self.part, project));
        let texts: Vec<String> = new.iter().filter_map(first).map(text).collect();
        let words: Vec<&str> = new.iter().map(|kind| kind.word()).collect();
        (!new.is_empty()).then(|| (all_of(&texts), words.join(",")))
    }

    /// One line for each kind and what it goes through.
    pub fn lines(&self, project: &Project) -> String {
        let line = |found: &Reached| {
            let only = if found.in_tests { ", only in tests" } else { "" };
            let more = match found.places.len().saturating_sub(1) {
                0 => String::new(),
                1 => ", and in 1 more place".to_string(),
                more => format!(", and in {more} more places"),
            };
            format!("  {}{only}: {}{more}\n", found.kind.shown(), found.where_it_is(self.part, project))
        };
        self.reaches.iter().map(line).collect()
    }
}

/// A file can have any name. With control characters in it, it could delete a line of the list in the terminal, or add one.
fn visible(text: &str) -> String {
    let show = |c: char| if matches!(c, '\'' | '"') { c.to_string() } else { c.escape_debug().to_string() };
    text.chars().map(show).collect()
}

/// `files`, `files and the network`, or `files, the network and C code`.
fn all_of(texts: &[String]) -> String {
    match texts {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

/// The text for the terminal.
pub fn render(lists: &[List], project: &Project) -> String {
    let names: Vec<String> = lists.iter().map(|list| list.part.name(project)).collect();
    let width = names.iter().map(|name| name.chars().count()).max().unwrap_or(0);
    let mut out = String::new();
    for (list, name) in lists.iter().zip(names) {
        let kinds: Vec<_> = list.kinds().into_iter().map(|kind| kind.shown().to_string()).collect();
        let all = if kinds.is_empty() { "nothing outside of the program".to_string() } else { all_of(&kinds) };
        out += &format!("{name:width$}  {all}\n{}", list.lines(project));
    }
    out
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
    use std::process::Command;
    use std::{env, fs, process};

    use super::{Graph, Kind};
    use crate::ast::Item;
    use crate::c_code::Settings;
    use crate::modules::Project;
    use crate::modules::tests::project_in;
    use crate::{codegen_c, ir, names, stdlib};

    /// What the list says about `colors`, one line for each kind, after a check that the program is right.
    fn colors(files: &str) -> String {
        let project = project_in(files);
        let lists = super::of(&project, &Settings::default()).unwrap_or_else(|mistakes| {
            let mistakes: Vec<String> = mistakes.iter().map(|mistake| project.render(mistake)).collect();
            panic!("{}", mistakes.join("\n"))
        });
        let colors = lists.iter().find(|list| list.part.name(&project) == "colors").expect("the program has it");
        let lines = colors.reaches.iter().map(|found| {
            let only = if found.in_tests { " only in tests" } else { "" };
            let places: Vec<String> = found.places.iter().map(|&place| project.place(place).replace("/no-such-folder/colors/c.kr:", "")).collect();
            format!("{}{only}: {} {}", found.kind.shown(), found.through, places.join(" "))
        });
        lines.collect::<Vec<_>>().join("\n")
    }

    /// The same for a module `colors` with only this file, next to these others.
    fn colors_with(file: &str, others: &str) -> String {
        colors(&format!("--- main.kr\nimport \"colors\"\nfn main() {{}}\n--- colors/c.kr\n{file}\n{others}"))
    }

    #[test]
    fn nothing_hides_it() {
        let cases = [
            // Without any import.
            ("fn a() -> str { return read_file(\"x\") else _ { return \"\" } }", "files: read_file 1:24"),
            ("fn a() { let f = || { print(read_file(\"x\") else _ { return }) }\n f() }", "files: read_file 1:29"),
            // Under another name.
            ("import exists as is_red from \"std/fs\"\nfn a() -> bool { return is_red(\"x\") }", "files: std/fs 2:25"),
            ("import \"std/fs\" as paint\nfn a() -> bool { return paint.exists(\"x\") }", "files: std/fs 2:31"),
            // As a value.
            ("import \"std/fs\"\nfn a() -> bool { let f = fs.exists\n return f(\"x\") }", "files: std/fs 2:29"),
            ("import \"std/fs\"\nfn a() -> [fn(&str) -> bool] { return [fs.exists] }", "files: std/fs 2:43"),
            ("import \"std/fs\"\nstruct Red { f: fn(&str) -> bool }\nfn a() -> Red { return Red(f: fs.exists) }", "files: std/fs 3:34"),
            ("import \"std/fs\"\nfn b(f: fn(&str) -> bool) -> bool { return f(\"x\") }\nfn a() -> bool { return b(fs.exists) }", "files: std/fs 3:30"),
            // Everywhere in the code, also where nobody calls it.
            ("import \"std/fs\"\nfn a() { let f = |x: &str| fs.exists(x)\n print(f(\"x\")) }", "files: std/fs 2:31"),
            ("import \"std/fs\"\nfn a() -> str { return f\"{fs.exists(\"x\")}\" }", "files: std/fs 2:30"),
            ("import \"std/fs\"\nfn a(b: bool) -> bool { return if b { true } else { fs.exists(\"x\") } }", "files: std/fs 2:56"),
            ("import \"std/fs\"\nstruct Red { x: int\n fn a(&self) -> bool { return fs.exists(\"x\") } }", "files: std/fs 3:34"),
            ("import \"std/fs\"\npub struct Red { x: int\n auto fn close(self) { print(fs.exists(\"x\")) } }", "files: std/fs 3:33"),
            ("import \"std/fs\"\npub trait Red { fn a(&self) -> bool { return fs.exists(\"x\") } }", "files: std/fs 2:49"),
            // Only the type is named, so somebody can hand one over.
            ("import \"std/sqlite\"\npub fn a(db: &sqlite.Db) -> int { return db.changes() }", "files: std/sqlite 2:22"),
            ("import { Db } from \"std/sqlite\"\npub struct Red { db: Db }", "files: std/sqlite 2:22"),
            // A page that is only a text reaches nothing, but this one keeps an open connection.
            (
                "import { Response } from \"std/http\"\nfn a() -> Response { return Response.take_over(\"x\", |conn| { let _ = conn.peer_port() }) }",
                "the network: std/http 2:29",
            ),
            (
                "import { Response } from \"std/http\"\nfn a() { let f = Response.take_over\n let _ = f(\"x\", |conn| {}) }",
                "the network: std/http 2:18",
            ),
            (
                "import { Response as Page } from \"std/http\"\nfn a() -> Page { return Page.take_over(\"x\", |conn| {}) }",
                "the network: std/http 2:25",
            ),
            (
                "import Response from \"std/http\"\nfn a() -> Response { return Response.take_over(\"x\", |conn| {}) }",
                "the network: std/http 2:29",
            ),
            (
                "import Response as Page from \"std/http\"\nfn a() -> Page { return Page.take_over(\"x\", |conn| {}) }",
                "the network: std/http 2:25",
            ),
            (
                "import \"std/http\" as web\nfn a() -> web.Response { return web.Response.take_over(\"x\", |conn| {}) }",
                "the network: std/http 2:33",
            ),
            (
                "import \"std/http\"\nfn a() -> http.Response { return (http.Response).take_over(\"x\", |conn| {}) }",
                "the network: std/http 2:34",
            ),
            (
                "import { Response } from \"std/http\"\ntrait Red { fn a(&self) -> Response }\n\
                 impl Red for Response { fn a(&self) -> Response { return Self.take_over(\"x\", |conn| {}) } }",
                "the network: std/http 3:58",
            ),
            (
                "import { Response } from \"std/http\"\nfn a() -> Response { return Response.stream(\"text/plain\", |conn| {}) }",
                "the network: std/http 2:29",
            ),
            ("import \"std/http\"\nfn a() { let _ = http.Response.stream }", "the network: std/http 2:18"),
            // `T` can stand for `Response`, and nothing else has to say so in this library.
            ("fn a[T](x: T) -> T { return T.take_over(\"x\", |conn| {}) }", "the network: std/http 1:29"),
            ("fn a[T](x: T) { let f = T.take_over }", "the network: std/http 1:25"),
            (
                "import { Response } from \"std/http\"\nfn a[T = Response]() -> T { return T.take_over(\"x\", |conn| {}) }",
                "the network: std/http 2:36",
            ),
            (
                "import { Response } from \"std/http\"\nfn a[T]() -> T { return T.take_over(\"x\", |conn| {}) }\n\
                 fn b() -> Response { return a[Response]() }",
                "the network: std/http 2:25",
            ),
            (
                "struct Red[T] { x: T\n fn a(&self) -> T { return T.take_over(\"x\", |conn| {}) } }",
                "the network: std/http 2:28",
            ),
            (
                "struct Red[T] { x: T }\ntrait Blue { fn a(&self) }\n\
                 impl Blue for Red[T] { fn a(&self) { let f = T.take_over } }",
                "the network: std/http 3:46",
            ),
            ("import { Connection } from \"std/http\"\npub fn a(conn: &Connection) {}", "the network: std/http 2:17"),
            // Every kind, and more than one.
            ("import \"std/tls\"\npub fn a(s: &tls.TlsStream) {}", "the network: std/tls 2:18"),
            ("import \"std/exec\"\nfn a() { let _ = exec.run }", "other programs: std/exec 2:23"),
            ("import \"std/os\"\nfn a() { print(os.env(\"x\"), os.env_all) }", "environment variables: std/os 2:19 2:32"),
            ("import \"std/os\"\nfn a() { let _ = os.chdir }", "files: std/os 2:21"),
            ("import \"std/c\"\nfn a(p: *u8) -> str? { return c.read_text(p) }", "C code: std/c 2:33"),
            ("extern \"C\" from \"math.h\" { fn sqrt(x: f64) -> f64 }", "C code: math.h of the system 1:17"),
            (
                "import \"std/fs\"\nimport \"std/http\"\nfn a() -> bool { return fs.exists(\"x\") }\nfn b() { let _ = http.Server.new }",
                "files: std/fs 3:28\nthe network: std/http 4:23",
            ),
            // The code of a test runs only if somebody tests this module.
            ("import \"std/fs\"\ntest \"red\" { assert(fs.exists(\"x\")) }", "files only in tests: std/fs 2:24"),
            ("test \"red\" { print(read_file(\"x\") else _ { return }) }", "files only in tests: read_file 1:20"),
            ("import \"std/fs\"\nfn a() -> bool { return fs.exists(\"x\") }\ntest \"red\" { assert(fs.exists(\"x\")) }", "files: std/fs 2:28"),
        ];
        let found = cases.iter().map(|(file, want)| (file, colors_with(file, ""), want));
        let wrong: Vec<_> = found.filter(|(_, found, want)| found != *want).collect();
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn it_is_found_behind_other_modules() {
        let save = "--- save/s.kr\nimport \"std/fs\"\npub fn red() -> bool { return fs.exists(\"x\") }\npub fn blue() -> int { return 1 }\n\
                    pub struct Tool { pub f: fn(&str) -> bool }\npub fn tool() -> Tool { return Tool(f: fs.exists) }\n\
                    pub struct Pen { pub x: int\n pub fn draw(&self) -> bool { return fs.exists(\"x\") } }\n\
                    pub fn pen() -> Pen { return Pen(x: 1) }\npub fn show[T](x: T) -> bool { return fs.exists(\"x\") }\n";
        let cases = [
            ("import \"save\"\nfn a() -> bool { return save.red() }", "files: save 2:30"),
            ("import \"save\"\nfn a() -> bool { let t = save.tool()\n return (t.f)(\"x\") }", "files: save 2:31"),
            ("import \"save\"\nfn a() -> bool { return save.pen().draw() }", "files: save 2:30"),
            ("import \"save\"\nfn a() -> bool { return save.show(1) }", "files: save 2:30"),
            ("import \"save\"\nfn a() -> [save.Pen] { return [] }", "files: save 2:17"),
            // Through one more module.
            ("import \"between\"\nfn a() -> bool { return between.red() }", "files: between 2:33"),
            // Only the parts that need no files.
            ("import \"save\"\nfn a() -> int { return save.blue() }", ""),
            ("import \"between\"\nfn a() -> int { return between.blue() }", ""),
            // A page that keeps an open connection, and next to it one that is only a text.
            ("import \"pages\"\nfn a() { let _ = pages.live }", "the network: pages 2:24"),
            ("import \"pages\"\nfn a() { pages.live_as_value() }", "the network: pages 2:16"),
            ("import \"pages\"\nfn a() { let _ = pages.plain() }", ""),
            ("import \"pages\"\nfn a() { let _ = pages.any(pages.plain()) }", "the network: pages 2:24"),
        ];
        let pages = "--- pages/p.kr\nimport { Response, Status } from \"std/http\"\n\
                     pub fn live() -> Response { return Response.take_over(\"x\", |conn| {}) }\n\
                     pub fn live_as_value() { let _ = Response.take_over }\n\
                     pub fn any[T](x: T) -> T { return T.take_over(\"x\", |conn| {}) }\n\
                     pub fn plain() -> Response { return Response.html(Status.Ok, \"<h1>x</h1>\") }\n";
        let between = "--- between/b.kr\nimport \"save\"\npub fn red() -> bool { return save.red() }\npub fn blue() -> int { return save.blue() }\n";
        for (file, want) in cases {
            assert_eq!(colors_with(file, &format!("{save}{between}{pages}")), want, "{file}");
        }
        let c = "--- save/s.kr\nextern \"C\" from \"math.h\" { fn sqrt(x: f64) -> f64 }\npub fn root(x: float) -> float { return sqrt(x) }";
        assert_eq!(colors_with("import \"save\"\nfn a() -> float { return save.root(4.0) }", c), "C code: save 2:31");
    }

    /// Nobody writes the name of an `impl`.
    #[test]
    fn it_is_found_in_an_impl() {
        let show = "--- show/s.kr\npub trait Show { fn show(&self) -> bool }\n";
        let for_int = "impl Show for int { fn show(&self) -> bool { return fs.exists(\"x\") } }\n";
        let in_show = format!("--- show/s.kr\nimport \"std/fs\"\npub trait Show {{ fn show(&self) -> bool }}\n{for_int}");
        let elsewhere = format!("{show}--- more/m.kr\nimport \"std/fs\"\nimport \"show\"\nimpl show.{for_int}--- even/e.kr\nimport \"more\"\n")
            .replace("impl show.impl Show", "impl show.Show");
        let use_it = "import Show from \"show\"\nfn a(x: int) -> bool { return x.show() }";
        assert_eq!(colors_with(use_it, &in_show), "files: show 1:18");
        assert_eq!(colors_with(&format!("import \"more\"\n{use_it}"), &elsewhere), "files: more 1:8");
        assert_eq!(colors_with(&format!("import \"even\"\n{use_it}"), &elsewhere), "files: even 1:8");

        // Next to its type, it belongs to the type.
        let pen = "--- pen/p.kr\nimport \"std/fs\"\nimport Show from \"show\"\npub struct Pen { pub x: int }\npub fn blue() -> int { return 1 }\n\
                   impl Show for Pen { fn show(&self) -> bool { return fs.exists(\"x\") } }\n";
        let other = format!("{show}{pen}");
        let use_pen = "import \"pen\"\nimport \"show\"\nfn a() -> bool { return pen.Pen(x: 1).show() }";
        assert_eq!(colors_with(use_pen, &other), "files: pen 3:29");
        assert_eq!(colors_with("import \"pen\"\nfn a() -> int { return pen.blue() }", &other), "");
    }

    /// The same library must have the same list in every program.
    #[test]
    fn the_program_changes_nothing() {
        let files = "import \"std/fs\"\nimport \"colors\"\ntrait Save { fn save(&self) -> bool }\n\
                     impl Save for colors.Red { fn save(&self) -> bool { return fs.exists(\"x\") } }\n\
                     impl Save for int { fn save(&self) -> bool { return fs.exists(\"x\") } }\n\
                     struct T { x: int\n fn a(&self) -> bool { return fs.exists(\"x\") } }\nfn helper() -> bool { return fs.exists(\"x\") }\n\
                     fn main() { print(colors.Red(x: 1).save(), 1.save(), colors.run(|| fs.exists(\"x\"))) }";
        let red = "pub struct Red { pub x: int }\npub fn a() -> Red { return Red(x: 1) }\npub fn run(f: fn() -> bool) -> bool { return f() }\n\
                   pub fn same[T](x: T) -> T { return x }\nfn b(helper: int) -> int { return same(helper) }";
        assert_eq!(colors(&format!("--- main.kr\n{files}\n--- colors/c.kr\n{red}")), "");
    }

    #[test]
    fn no_false_alarms() {
        let cases = [
            "// read_file, and fs.exists from std/fs\nfn a() -> str { return \"import std/fs, read_file(x)\" }",
            "struct Fs { x: int\n fn exists(&self, name: &str) -> bool { return name.len() > 0 } }\nfn a(fs: &Fs) -> bool { return fs.exists(\"x\") }",
            "import \"std/fs\"\nfn a() {}",
            "import { Request, Response, Status, percent_encode } from \"std/http\"\nfn a(r: &Request) -> Response { return Response.text(Status.Ok, &percent_encode(\"x\")) }",
            "import { Response, Status } from \"std/http\"\nfn a() -> Response { return Response.html(Status.Ok, \"<h1>x</h1>\") }",
            // Another type with the same names.
            "struct Response { x: int\n fn take_over() -> int { return 1 } }\nfn a() -> int { return Response.take_over() }",
            // The limit says whose function that is.
            "trait Red { fn take_over() -> int }\nfn a[T: Red](x: T) -> int { return T.take_over() }",
            "trait Red { fn take_over() -> int }\nstruct Blue[T: Red] { x: T\n fn a(&self) -> int { return T.take_over() } }",
            "import \"std/json\"\nimport \"std/csv\"\nimport \"std/regex\"\nimport \"std/template\"\nfn a(j: &json.Json) {}",
            "import \"std/sqlite\"\nfn a() -> str { return sqlite.fts5_quote(\"x\") }",
            "import \"std/net\"\nfn a() -> bool { return net.stopping() }",
            "import \"std/net\"\nfn a() -> int? { return net.stopping_ms() }",
            "import \"std/os\"\nfn a() { print(os.args().len(), os.pid(), os.cpu_count()) }",
            "import \"std/c\"\nfn a() -> bool { return c.text(\"x\").is_some() }",
        ];
        for file in cases {
            assert_eq!(colors_with(file, ""), "", "{file}");
        }
    }

    /// Otherwise each library that calls a web service would need `--allow files`.
    #[test]
    fn a_call_reaches_only_the_network() {
        let calls = [
            "http.get(\"x\")",
            "http.Call.post(\"x\").bearer(\"key\").json(&5).max_bytes(5usize).send()",
            "http.Call.get(\"x\").read_json[int]()",
            "http.Call.get(\"x\").open()",
            "(try http.Call.get(\"x\").open()).next_event()",
        ];
        for call in calls {
            let found = colors_with(&format!("import \"std/http\"\nfn a() fails http.CallError {{ let _x = try {call} }}"), "");
            assert!(found.starts_with("the network: std/http ") && !found.contains('\n'), "{call}: {found}");
        }
        let save = "import \"std/http\"\nfn a() fails http.CallError { try http.save(&http.Call.get(\"x\"), \"y\") }";
        assert_eq!(colors_with(save, ""), "files: std/http 2:40\nthe network: std/http 2:40 2:51");
    }

    #[test]
    fn a_mistake_gives_no_list() {
        for file in ["fn a() -> str { return red_file(\"x\") }", "import \"std/fs\"\ntest \"red\" { print(fs.exist(\"x\")) }", "import \"std/fz\"", "fn a( {}"] {
            let project = project_in(&format!("--- main.kr\nimport \"colors\"\nfn main() {{}}\n--- colors/c.kr\n{file}\n"));
            assert!(super::of(&project, &Settings::default()).is_err(), "{file}");
        }
    }

    #[test]
    fn what_is_new() {
        let project = project_in(
            "--- main.kr\nimport \"std/fs\"\nimport \"std/net\"\nimport \"std/os\"\nfn main() { print(fs.exists(\"x\"), os.env(\"y\")) }\n\
             fn a(s: &net.TcpStream) {}\ntest \"b\" { let _ = os.env_all }\n",
        );
        let list = &super::of(&project, &Settings::default()).expect("is right")[0];
        assert_eq!(list.kinds(), [Kind::Files, Kind::Network, Kind::Environment]);
        let new = |known: &[Kind]| list.more_than(known, &project).map(|(text, words)| (text.replace("/no-such-folder/", ""), words));
        assert_eq!(new(&Kind::ALL), None);
        assert_eq!(new(&[Kind::Files, Kind::Environment]), Some(("the network (std/net, in main.kr:5:14)".into(), "net".into())));
        let two = "files (std/fs, in main.kr:4:22) and environment variables (std/os, in main.kr:4:38)";
        assert_eq!(new(&[Kind::Network, Kind::C]), Some((two.into(), "files,env".into())));
        assert!(Kind::ALL.into_iter().all(|kind| Kind::from_word(kind.word()) == Some(kind)));
        assert_eq!(Kind::from_word("network"), None);
    }

    /// What a function of the system, or of SQLite, stands for. Others are fine: they need something that one of
    /// these made, or reach nothing outside.
    fn by_system(function: &str) -> Option<Kind> {
        // On Linux also `open64`.
        Some(match plain(function).trim_end_matches("64") {
            "open" | "openat" | "creat" | "fopen" | "freopen" | "stat" | "lstat" | "fstatat" | "statx" | "statfs" | "access"
            | "faccessat" | "opendir" | "fdopendir" | "readdir" | "scandir" | "glob" | "ftw" | "nftw" | "realpath" | "readlink"
            | "readlinkat" | "chmod" | "fchmod" | "chown" | "fchown" | "lchown" | "chdir" | "fchdir" | "chroot" | "flock"
            | "truncate" | "ftruncate" | "fsync" | "mkdir" | "mkdirat" | "mkdtemp" | "mkstemp" | "tmpfile" | "mkfifo" | "mknod"
            | "rmdir" | "remove" | "rename" | "renameat" | "link" | "linkat" | "symlink" | "symlinkat" | "unlink" | "unlinkat"
            | "utime" | "utimes" | "utimensat" | "futimens" | "copyfile" | "clonefile" | "sqlite3_open" | "sqlite3_open_v2"
            | "sqlite3_exec" | "sqlite3_prepare_v2" | "sqlite3_prepare_v3" | "sqlite3_step" | "sqlite3_load_extension"
            | "X509_STORE_load_locations" => {
                Kind::Files
            }
            "socket" | "socketpair" | "connect" | "bind" | "listen" | "accept" | "accept4" | "getaddrinfo" | "gethostbyname"
            | "recvfrom" | "sendto" | "recvmsg" | "sendmsg" | "SSL_connect" | "SSL_accept" | "SSL_do_handshake" | "SSL_read"
            | "SSL_write" => Kind::Network,
            "fork" | "vfork" | "posix_spawn" | "posix_spawnp" | "execv" | "execve" | "execvp" | "execvpe" | "execl" | "execlp"
            | "fexecve" | "system" | "popen" | "kill" | "killpg" | "ptrace" => Kind::Programs,
            "dlopen" | "dlsym" => Kind::C,
            "getenv" | "secure_getenv" | "environ" | "__environ" | "setenv" | "unsetenv" | "putenv" | "clearenv" => {
                Kind::Environment
            }
            _ => return None,
        })
    }

    /// The names after an `@` in LLVM's text.
    fn names_in(line: &str) -> impl Iterator<Item = &str> {
        line.split('@').skip(1).map(|rest| match rest.strip_prefix('"') {
            Some(quoted) => quoted.split('"').next().unwrap_or(quoted),
            None => rest.split(|c: char| !c.is_alphanumeric() && !"_.$".contains(c)).next().unwrap_or(rest),
        })
    }

    /// The line without what is in its texts, such as the `@media` of a style sheet. LLVM writes a `"` in a text as `\22`.
    fn without_texts(line: &str) -> String {
        let mut parts = line.split(" c\"");
        let first = parts.next().unwrap_or_default().to_string();
        parts.fold(first, |kept, part| kept + part.split_once('"').map_or("", |(_, rest)| rest))
    }

    /// The functions and variables of a C program, each with the ones in it.
    fn uses_in_c(code: &str) -> HashMap<String, HashSet<String>> {
        let folder = env::temp_dir().join(format!("kraken_reach_{}", process::id()));
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("std.c"), code).unwrap();
        let flags = "-std=c11 -fexceptions -w -O0 -Xclang -disable-llvm-passes -femit-all-decls -S -emit-llvm std.c -o std.ll";
        let done = Command::new("clang").current_dir(&folder).args(flags.split(' ')).output().expect("clang runs");
        assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
        let text = fs::read_to_string(folder.join("std.ll")).unwrap();
        fs::remove_dir_all(&folder).unwrap();
        let mut uses: HashMap<String, HashSet<String>> = HashMap::new();
        let mut open = None;
        for line in text.lines() {
            let line = without_texts(line);
            let mut names = names_in(&line).map(String::from);
            if line.starts_with('@') && line.contains(" external ") {
                // A variable of the system, such as `environ`.
            } else if line.starts_with("define ") || line.starts_with('@') {
                let name = names.next().expect("it has a name");
                open = line.starts_with("define ").then(|| name.clone());
                uses.entry(name).or_default().extend(names);
            } else if line == "}" {
                open = None;
            } else if let Some(open) = &open {
                uses.get_mut(open).expect("its first line was there").extend(names);
            }
        }
        uses
    }

    /// The other functions of the system that the runtime uses. They only work with something that is open already, or
    /// with memory, threads, time and errors.
    const HARMLESS: &str = "
        __darwin_check_fd_set_overflow __errno_location __error __fpending __gcc_personality_v0 __isoc23_strtoll
        __isoc23_strtoull __memcpy_chk __memmove_chk __memset_chk __sched_cpucount __snprintf_chk __srget __stderrp
        __stdinp __stdoutp __swbuf _exit _longjmp _setjmp _tlv_atexit abort acos arc4random_buf asin
        ASN1_STRING_get0_data ASN1_STRING_length atan atan2 atan2f atexit BIO_clear_retry_flags BIO_free BIO_get_data
        BIO_get_new_index BIO_meth_new BIO_meth_set_ctrl BIO_meth_set_read BIO_meth_set_write BIO_new BIO_new_mem_buf
        BIO_set_data BIO_set_init BIO_set_retry_read BIO_set_retry_write calloc cbrt CFArrayAppendValue
        CFArrayCreateMutable CFDataCreate CFErrorGetCode CFRelease CFStringCreateWithCString clearerr clock_gettime
        clock_gettime_nsec_np close closedir cos cosf cosh CRYPTO_BUFFER_data CRYPTO_BUFFER_len dup2 d2i_X509 epoll_create1
        epoll_ctl epoll_wait ERR_clear_error ERR_get_error ERR_peek_last_error eventfd EVP_PKEY_free exit exp exp2
        expf fclose fcntl ferror fflush fgetc fileno flockfile fmod fprintf fread free freeaddrinfo fseek fstat ftell
        ftrylockfile funlockfile fwrite GENERAL_NAME_get0_value GENERAL_NAMES_free getauxval getc_unlocked getcwd
        gethostname
        getpeername getpid getrandom getrlimit getsockname getsockopt htonl htons hypot hypotf in6addr_any inet_ntop
        inet_pton ioctl kCFTypeArrayCallBacks kevent kqueue log log10 log2 logf lseek mach_task_self_ mach_vm_remap
        madvise malloc memchr memcmp mmap mprotect munmap nanosleep nextafter ntohs OPENSSL_sk_num OPENSSL_sk_value
        pause PEM_read_bio_PrivateKey PEM_read_bio_X509 pipe pipe2 poll posix_spawn_file_actions_addchdir_np
        posix_spawn_file_actions_addclosefrom_np posix_spawn_file_actions_adddup2 posix_spawn_file_actions_destroy
        posix_spawn_file_actions_init posix_spawnattr_destroy posix_spawnattr_init posix_spawnattr_setflags
        posix_spawnattr_setpgroup posix_spawnattr_setsigdefault posix_spawnattr_setsigmask pow powf qsort raise read
        realloc recv rewind sched_getaffinity sched_yield SecCertificateCreateWithData SecPolicyCreateSSL
        SecTrustCreateWithCertificates SecTrustEvaluateWithError SecTrustSetNetworkFetchAllowed send setpgid setrlimit
        setsockopt setvbuf shutdown sigaction sigaddset sigaltstack sigdelset sigemptyset sigfillset sigismember
        signal sigpending sigprocmask sigtimedwait sin sinf sinh snprintf sqlite3_bind_blob64 sqlite3_bind_double
        sqlite3_bind_int64 sqlite3_bind_null sqlite3_bind_parameter_count sqlite3_bind_parameter_index
        sqlite3_bind_text64 sqlite3_busy_timeout sqlite3_changes64 sqlite3_clear_bindings sqlite3_close
        sqlite3_column_blob sqlite3_column_bytes sqlite3_column_count sqlite3_column_double sqlite3_column_int64
        sqlite3_column_name sqlite3_column_text sqlite3_column_type sqlite3_data_count sqlite3_db_config
        sqlite3_db_mutex sqlite3_db_readonly sqlite3_errmsg sqlite3_errstr sqlite3_finalize sqlite3_get_autocommit
        sqlite3_initialize sqlite3_last_insert_rowid sqlite3_mutex_enter sqlite3_mutex_leave sqlite3_reset
        SSL_CTX_add0_chain_cert SSL_CTX_check_private_key SSL_CTX_free SSL_CTX_get0_certificate SSL_CTX_get0_param
        SSL_CTX_get_cert_store SSL_CTX_new SSL_CTX_set_alpn_select_cb SSL_CTX_set_cert_verify_callback SSL_CTX_set_custom_verify
        SSL_CTX_set_default_read_buffer_len SSL_CTX_set_min_proto_version SSL_CTX_set_mode SSL_CTX_set_read_ahead
        SSL_CTX_set_session_cache_mode
        SSL_CTX_set_tlsext_servername_arg SSL_CTX_set_tlsext_servername_callback SSL_CTX_set_verify
        SSL_CTX_use_certificate SSL_CTX_use_PrivateKey SSL_free SSL_get0_alpn_selected SSL_get0_param
        SSL_get0_peer_certificates SSL_get_error SSL_get_rbio SSL_get_servername SSL_get_verify_result SSL_new
        SSL_peek SSL_set1_host SSL_set_accept_state SSL_set_alpn_protos SSL_set_bio SSL_set_connect_state
        SSL_set_default_read_buffer_len SSL_set_SSL_CTX SSL_set_tlsext_host_name SSL_shutdown stderr stdin stdout strchr
        strcmp strerror_r strlen strncmp strrchr strstr syscall sysconf sysctlbyname tan tanf tanh TLS_client_method
        TLS_server_method waitid waitpid write writev X509_free X509_get_ext_d2i X509_get_issuer_name
        X509_get_subject_name X509_NAME_get0_der X509_STORE_add_cert X509_STORE_CTX_free X509_STORE_CTX_get0_cert
        X509_STORE_CTX_get0_param X509_STORE_CTX_get0_untrusted X509_STORE_CTX_get_error X509_STORE_CTX_init
        X509_STORE_CTX_new X509_STORE_CTX_set_error X509_VERIFY_PARAM_set1 X509_VERIFY_PARAM_set1_ip
        X509_VERIFY_PARAM_set_flags X509_VERIFY_PARAM_set_hostflags X509_verify_cert
    ";

    fn is_harmless(function: &str) -> bool {
        let starts = ["llvm.", "pthread_", "libdeflate_", "_Unwind_", "__sinc"];
        let name = plain(function);
        starts.iter().any(|start| name.starts_with(start)) || HARMLESS.split_whitespace().any(|known| known == name)
    }

    /// The name without what a system adds to it: on the Mac `\01_open` and `realpath$DARWIN_EXTSN`. Also without what
    /// Kraken adds in its own copies of C libraries.
    fn plain(function: &str) -> &str {
        let name = function.trim_start_matches("\\01_").split('$').next().unwrap_or(function);
        name.strip_prefix(crate::objects::OWN_COPY).unwrap_or(name)
    }

    /// What the runtime needs to know about the system. These functions only read files with a fixed name, and most of
    /// them only on Linux: how much memory and how many processors a container may use, how many stacks the system
    /// allows, random bytes from the system, and the list of certificates.
    const ABOUT_THE_SYSTEM: [&str; 5] =
        ["kr_sys_memory", "kr_os_cpu_count", "kr_tasks_most_normal", "kr_random_bytes", "kr_tls_trust_list"];

    fn kinds_in_c(uses: &HashMap<String, HashSet<String>>, function: &str) -> BTreeSet<Kind> {
        let mut seen = HashSet::from([function]);
        seen.extend(ABOUT_THE_SYSTEM);
        let mut open = vec![function];
        let mut kinds = BTreeSet::new();
        while let Some(next) = open.pop() {
            kinds.extend(by_system(next).filter(|_| !uses.contains_key(next)));
            open.extend(uses.get(next).into_iter().flatten().map(String::as_str).filter(|name| seen.insert(name)));
        }
        kinds
    }

    /// A program that has the whole library.
    fn all_of_std() -> Project {
        let imports = stdlib::module_names().into_iter().map(|name| format!("import \"std/{name}\" as {name}_\n"));
        project_in(&format!("--- main.kr\n{}fn main() {{}}\n", imports.collect::<String>()))
    }

    /// Follows every function of the library down to the functions of the system, and compares that with the list.
    #[test]
    fn the_list_is_what_the_c_code_does() {
        let project = all_of_std();
        // The C code of functions that nobody uses as well.
        let (program, registry, errors) = project.check_all();
        assert!(errors.is_empty(), "{errors:?}");
        let mut module = ir::lower(&program, &registry);
        // Otherwise the C code for TLS is left out, because this `main` doesn't call it.
        module.functions.retain(|f| f.name != "main");
        let code = codegen_c::emit_c(&module, &registry);
        let uses = uses_in_c(&code);
        let gone: Vec<&str> = ABOUT_THE_SYSTEM.into_iter().filter(|name| !uses.contains_key(*name)).collect();
        assert!(gone.is_empty(), "these functions have another name now: {gone:?}");
        let mut in_c: BTreeMap<String, BTreeSet<Kind>> = BTreeMap::new();
        for function in module.functions.iter().filter(|f| f.name.starts_with("std/")) {
            let c_name = codegen_c::c_fn_name(&function.name);
            assert!(uses.contains_key(&c_name), "{c_name} isn't in the C code");
            // `std/fs::File.read` belongs to the type, and `std/http::run[fn(..)]` is the function `run` for one type.
            let (module, rest) = function.name.split_once("::").expect("it has a module");
            let item = rest.split(['.', '[']).next().unwrap_or(rest);
            in_c.entry(format!("{module}::{item}")).or_default().extend(kinds_in_c(&uses, &c_name));
        }
        assert!(in_c.len() > 300, "only {} functions and types were found", in_c.len());
        // Somebody could use a new function in the runtime that reads files, and nobody would notice.
        let called: BTreeSet<&str> = uses.values().flatten().map(String::as_str).filter(|name| !name.is_empty()).collect();
        let is_unknown = |name: &&str| !uses.contains_key(*name) && by_system(name).is_none() && !is_harmless(name);
        let unknown: Vec<&str> = called.into_iter().filter(is_unknown).collect();
        assert!(unknown.is_empty(), "is one of these for files, the network or programs? {unknown:?}");
        // With this function, a number says what the system does, and none of these numbers is for one of the kinds.
        for call in code.split("syscall(").skip(1) {
            let known = ["SYS_close_range,", "SYS_rt_sigaction,"].iter().any(|number| call.starts_with(number));
            assert!(known, "is this for files, the network or programs? syscall({}", call.lines().next().unwrap_or(""));
        }

        let (_, items, errors) = names::join_with_names(&project, false);
        assert!(errors.is_empty(), "{errors:?}");
        let graph = Graph::new(&items);
        // What the C code does as well, and why the list doesn't have it.
        let more_in_c = [
            // A program gets the variables of this one, and is looked for in the folders of `PATH`.
            ("std/exec::run", Kind::Environment),
            ("std/exec::run", Kind::Files),
            ("std/exec::run_with_input", Kind::Environment),
            ("std/exec::run_with_input", Kind::Files),
            // `TMPDIR` says where such folders belong.
            ("std/fs::make_temp_dir", Kind::Environment),
            // Only the file of its own socket.
            ("std/net::UnixListener", Kind::Files),
            // Only what is in BY_FUNCTION, and that counts by itself.
            ("std/http::Response", Kind::Network),
            // They close what they hold, such as the open connections of `std/http`. Whoever puts a connection in has it
            // from a module that counts by itself.
            ("std/sync::Mutex", Kind::Network),
            ("std/sync::Shared", Kind::Network),
            // The same for what was meant for a task that can't start, because all others wait for each other. Only on the Mac:
            // closing a connection reads what is still waiting there with `recvmsg`.
            ("std/sync::spawn1", Kind::Network),
            ("std/sync::spawn2", Kind::Network),
        ];
        // What the list has although the C code calls nothing for it.
        let more_in_list = [
            ("std/c::read", Kind::C),
            ("std/c::read_bytes", Kind::C),
            ("std/c::read_text", Kind::C),
            // Somebody who has one can read it.
            ("std/fs::File", Kind::Files),
            // They are only of use for a connection.
            ("std/net::Sending", Kind::Network),
            ("std/tls::Trust", Kind::Network),
        ];
        let is_public = |name: &str| {
            program.items.iter().any(|item| match item {
                Item::Fn(f) => f.is_pub && f.name.name == name,
                Item::Struct(s) => s.is_pub && s.name.name == name,
                Item::Enum(e) => e.is_pub && e.name.name == name,
                _ => false,
            })
        };
        let mut wrong = Vec::new();
        for (name, in_c) in &in_c {
            let in_list = graph.kinds(name);
            for kind in Kind::ALL {
                let is_known = |known: &[(&str, Kind)]| known.contains(&(name.as_str(), kind));
                match (in_c.contains(&kind), in_list.contains(&kind)) {
                    (true, false) if !is_known(&more_in_c) => wrong.push(format!("{name} reaches {kind:?}, and isn't in the list")),
                    // Private types and functions can hold a `Server` that they never call.
                    (false, true) if !is_known(&more_in_list) && is_public(name) => {
                        wrong.push(format!("{name} is in the list for {kind:?}, and the C code doesn't reach it"));
                    }
                    _ => {}
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}
