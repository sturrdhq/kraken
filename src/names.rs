//! Puts the files of a program together into one, by replacing every name with its full name.
//!
//! `http.Client`, an imported `Client`, and `Client` inside the module itself all become
//! `net/http::Client`. After that, the checker and everything behind it see one ordinary program and
//! need to know nothing about files or imports. `::` can't be written in a program, so a full name
//! never clashes with another name. The opened file's module keeps its plain names, so a program in
//! one file comes out as it was.
//!
//! Local variables are followed, because `http.get()` is a method call if `http` is a variable. A name
//! that isn't found becomes a full name too, so it can't lead to something in another module by
//! accident. The checker reports it.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write;
use std::path::Path;
use std::sync::Arc;

use crate::ast::*;
use crate::checker::{BUILTIN_ASSERT, also_calls, is_builtin_function, is_builtin_type};
use crate::diagnostics::suggest_similar;
use crate::modules::{LANGUAGE_MODULE, LANGUAGE_TRAITS, LoadedFile, Module, Project};
use crate::reach;
use crate::span::{Diagnostic, Span};
use crate::stdlib;
use crate::types::{EQUALS, EQUATABLE, FROM, FloatType, IntType, REPLACE, SAME_PLACE};

/// The modules of examples in comments have this name with a number behind it. No import can have it.
pub const EXAMPLE: &str = "example ";

/// For the `fn main` of a program 0, and for the one of an example its number.
pub fn main_number(key: &str) -> Option<usize> {
    match key.strip_suffix("main")? {
        "" => Some(0),
        module => module.strip_prefix(EXAMPLE)?.strip_suffix("::")?.parse().ok(),
    }
}

/// Stands in the place of a name that was reported here. The checker says nothing more about it.
pub const REPORTED: &str = "<error>";

/// An item with the names in it that lead somewhere: to another item, or to something built in.
#[derive(Debug)]
pub struct Named {
    /// Where its file is in `Project::files`.
    pub file: usize,
    /// Its full name. A test has none. An `impl` has the name of its type if both are in the same module. Any other one
    /// runs for whoever has such a value and knows the module, so it belongs to `impls_in` its module.
    pub item: Option<String>,
    pub is_test: bool,
    /// Whether it is a function, or has functions with a body.
    pub has_code: bool,
    /// Full names, each with the place where it is written.
    pub names: Vec<(String, Span)>,
    /// Where its functions are.
    pub functions: Vec<Span>,
}

/// Puts all files together. After a mistake, the program is still there for further checks.
pub fn join(project: &Project) -> (Program, Vec<Diagnostic>) {
    join_and_note(project, None, false)
}

/// The same as `join`, with all items of the program and the names in each. `with_tests` adds the tests of every file to
/// them, and the mistakes in those. Every name is noted where it gets its full name. The checker finds nothing without one, so there is nothing that is
/// used and not here. What needs no name are the functions of an `impl`. So each file is in the list once more, for
/// `impls_in` its module, with the modules that it imports.
pub fn join_with_names(project: &Project, with_tests: bool) -> (Program, Vec<Named>, Vec<Diagnostic>) {
    let mut noted = Vec::new();
    let (program, errors) = join_and_note(project, Some(&mut noted), with_tests);
    for (at, file) in project.files.iter().enumerate() {
        let imports = file.program.imports.iter().zip(&file.imports);
        let names = imports.filter_map(|(import, module)| Some((impls_in(project, (*module)?), import.path.span)));
        let item = Some(impls_in(project, file.module));
        noted.push(Named { file: at, item, is_test: false, has_code: false, names: names.collect(), functions: Vec::new() });
    }
    (program, noted, errors)
}

/// The functions of the standard library that the program can't call. To call one, some code has to name it, or the type
/// that it belongs to, or something else that leads there. An `impl` away from its type runs for whoever has such a value,
/// so its functions always count. So does the module with the traits of the language, which the compiler uses by itself.
pub fn left_out(project: &Project, items: &[Named]) -> HashSet<Span> {
    let in_std: Vec<bool> = project.files.iter().map(|file| file.path.starts_with("<std>")).collect();
    let mut by_name: HashMap<&str, Vec<usize>> = HashMap::new();
    for (at, item) in items.iter().enumerate() {
        by_name.entry(item.item.as_deref().unwrap_or_default()).or_default().push(at);
    }
    let always = |name: &String| name.ends_with("::impl") || module_of(name) == LANGUAGE_MODULE;
    let is_start = |item: &Named| !in_std[item.file] || item.item.as_ref().is_none_or(always);
    let mut open: Vec<usize> = (0..items.len()).filter(|&at| is_start(&items[at])).collect();
    let mut is_reached = vec![false; items.len()];
    open.iter().for_each(|&at| is_reached[at] = true);
    while let Some(at) = open.pop() {
        let others = also_calls(items[at].item.as_deref().unwrap_or_default());
        for name in items[at].names.iter().map(|(name, _)| name).chain(&others) {
            for &next in by_name.get(&name[..]).into_iter().flatten() {
                if !std::mem::replace(&mut is_reached[next], true) {
                    open.push(next);
                }
            }
        }
    }
    let others = items.iter().zip(is_reached).filter(|(_, is_reached)| !is_reached);
    others.flat_map(|(item, _)| &item.functions).copied().collect()
}

/// Says that the program needs `function` after all, although `left_out` has it. Then it is checked again with all
/// functions, so nothing but time is lost. But that should never happen: a debug build stops here, and the scripts with many
/// programs give a file in `KRAKEN_MISSED`, which gets the name.
pub fn note_missed(function: &str) {
    if let Some(path) = std::env::var_os("KRAKEN_MISSED") {
        let file = std::fs::OpenOptions::new().create(true).append(true).open(path);
        // Without the file, the script finds out by itself.
        let _ = file.and_then(|mut file| std::io::Write::write_all(&mut file, format!("{function}\n").as_bytes()));
    }
    debug_assert!(false, "the program needs `{function}`, but `names::left_out` has it");
}

/// Stands for every `impl` in a module that isn't next to its type. No item can have this name.
fn impls_in(project: &Project, module: usize) -> String {
    format!("{}::impl", project.modules[module].path)
}

fn join_and_note(project: &Project, mut noted: Option<&mut Vec<Named>>, with_tests: bool) -> (Program, Vec<Diagnostic>) {
    let items: Vec<Items> = (0..project.modules.len()).map(|m| items_of(project, m)).collect();
    let mut program = Program {
        imports: Vec::new(),
        items: Vec::new(),
        lengths: Vec::new(),
        file_starts: project.files.iter().map(|file| file.start).collect(),
        renamed: HashSet::new(),
        text_goes_to: HashMap::new(),
        left_out: None,
    };
    let mut errors = Vec::new();
    let mut opened = BTreeMap::new();
    let c_items = c_items_of(project);
    for (file_idx, file) in project.files.iter().enumerate() {
        let mut names = Names {
            project,
            items: &items,
            c_items: &c_items,
            module: file.module,
            file: file_idx,
            is_bundled: file.path.starts_with("<std>"),
            in_trait: false,
            impl_for: None,
            imports: HashMap::new(),
            type_params: Vec::new(),
            limited: Vec::new(),
            scopes: Vec::new(),
            in_length: false,
            lengths: Vec::new(),
            opened: BTreeMap::new(),
            renamed: HashSet::new(),
            noted: noted.is_some().then(Vec::new),
            errors: Vec::new(),
        };
        for (import, module) in file.program.imports.iter().zip(&file.imports) {
            names.import(import, *module);
        }
        for (name, declared) in declared_c(file_idx, file) {
            names.add_c_item(name, declared);
        }
        names.add_language_traits();
        for item in &file.program.items {
            // Only tests in the opened file belong to this compilation unit.
            let is_test = matches!(item, Item::Test(_));
            let is_left_out = file_idx > 0 && is_test;
            if is_left_out && !with_tests {
                continue;
            }
            // After this, C functions and structs are ordinary items with a name of their own.
            for part in with_c_items(std::slice::from_ref(item)) {
                let mut part = part.clone();
                names.item(&mut part);
                if let (Some(noted), Some(own)) = (&mut noted, &mut names.noted) {
                    let module = if file.module == 0 { "" } else { &project.modules[file.module].path };
                    let is_here = |ty: &str| !is_builtin_type(ty) && module_of(ty) == module;
                    let item = match &part {
                        Item::Impl(i) if !i.type_name().is_some_and(is_here) => Some(impls_in(project, file.module)),
                        Item::Impl(i) => i.type_name().map(String::from),
                        _ => item_name(&part).map(|name| name.name.clone()),
                    };
                    let has_code = matches!(part, Item::Fn(_)) || !part.functions().is_empty();
                    let functions = part.functions().iter().map(|f| f.span).collect();
                    noted.push(Named { file: file_idx, item, is_test, has_code, names: std::mem::take(own), functions });
                }
                if !is_left_out && !is_reported(&part) {
                    program.items.push(part);
                }
            }
        }
        errors.append(&mut names.errors);
        program.lengths.append(&mut names.lengths);
        program.renamed.extend(names.renamed);
        if names.is_bundled {
            program.text_goes_to.extend(goes_to(&file.source.src).map(|(at, name)| (file.start + at, name)));
        }
        opened.append(&mut names.opened);
    }
    open_traits(&mut program, opened);
    (program, errors)
}

/// Adds the trait `From[ParseError]` for each type that stands in the brackets somewhere: `From` with that type in place of
/// its `X`. After this it is a trait like any other, so a type can have several of them. `opened` has their names.
fn open_traits(program: &mut Program, opened: BTreeMap<String, TypeExpr>) {
    let is_from = |item: &&Item| matches!(item, Item::Trait(t) if t.name.name == FROM);
    let Some(Item::Trait(from)) = program.items.iter().find(is_from).cloned() else { return };
    program.items.extend(opened.into_iter().map(|(name, ty)| {
        let mut t = from.clone();
        t.name.name = name;
        for param in std::mem::take(&mut t.type_params) {
            let types =
                t.functions.iter_mut().flat_map(|f| f.params.iter_mut().map(|p| &mut p.ty).chain(&mut f.return_type));
            types.for_each(|written| written.replace(&param.name, &ty));
        }
        Item::Trait(t)
    }));
}

/// The full name of the trait `From` for an error of this type, such as `std/traits::From[std/json::ParseError]`. A
/// type that has two names gets only one of them.
pub fn from_trait(error: &TypeExpr) -> String {
    let is_letter = |c: char| c.is_alphanumeric() || c == '_';
    let written = fmt_type(error);
    let mut out = format!("{FROM}[");
    let mut rest = written.as_str();
    while let Some(start) = rest.find(is_letter) {
        let end = rest[start..].find(|c| !is_letter(c)).map_or(rest.len(), |len| start + len);
        out.push_str(&rest[..start]);
        out.push_str(one_name(&rest[start..end]));
        rest = &rest[end..];
    }
    out + rest + "]"
}

/// Writes the full names in a message the way a reader knows them: `Client` in a message about the
/// module `net/http`, and `net/http.Client` in one about another module. A label in another file uses
/// the same names as the message, so one thing never has two names.
pub fn show(project: &Project, diagnostic: &mut Diagnostic) {
    let here = project.file_at(diagnostic.span.start).module;
    let labels = diagnostic.labels.iter_mut().map(|label| &mut label.message);
    let remarks = diagnostic.notes.iter_mut().chain(&mut diagnostic.help);
    for text in std::iter::once(&mut diagnostic.message).chain(remarks).chain(labels) {
        *text = shown_names(text, |module, name| {
            let is_built_in = module == "__builtin" || module.is_empty() && [REPLACE, SAME_PLACE].contains(&&*format!("::{name}"));
            if is_built_in {
                return Some(name.to_string());
            }
            if let Some(file) = c_file(module) {
                let found = project.files.get(file)?.module;
                let shown = (found != here).then(|| project.modules[found].shown());
                return Some(shown.map_or(name.to_string(), |shown| format!("{shown}.{name}")));
            }
            if module == LANGUAGE_MODULE {
                return Some(name.to_string());
            }
            let found = project.modules.iter().position(|m| m.path == module)?;
            // A type parameter only means something inside its module, and so does a wrong name.
            let is_item = |&f: &usize| {
                project.files[f]
                    .program
                    .items
                    .iter()
                    .any(|item| item_name(item).is_some_and(|n| n.name == name))
            };
            let elsewhere = found != here && project.modules[found].files.iter().any(is_item);
            if !elsewhere {
                return Some(name.to_string());
            }
            // Two libraries can have the same name.
            let shown = project.modules[found].shown();
            let is_same = |m: &Module| m.path != module && m.shown() == shown && m.files.iter().any(is_item);
            Some(match way_to(module) {
                Some(way) if project.modules.iter().any(is_same) => format!("{shown}.{name} of {way}"),
                _ => format!("{shown}.{name}"),
            })
        });
    }
}

/// Calls the types in a message as the program calls them: `int` and `i64` are the same type, and so are `float` and `f64`.
/// `file_at` gives the text of the file that a place is in, and where that file starts.
pub fn show_types_as_written<'a>(diagnostic: &mut Diagnostic, file_at: impl Fn(usize) -> (&'a str, usize)) {
    let mut places = vec![diagnostic.span];
    places.extend(diagnostic.labels.iter().map(|label| label.span));
    let sources: Vec<(&str, usize, usize)> = places
        .iter()
        .map(|span| {
            let (src, start) = file_at(span.start);
            let at = |position: usize| position.saturating_sub(start).min(src.len());
            (src, at(span.start), at(span.end))
        })
        .collect();
    let marked: Vec<&str> = sources.iter().map(|(src, from, to)| &src[*from..*to]).collect();
    let line = |(src, from, to): &(&'_ str, usize, usize)| {
        let start = src[..*from].rfind('\n').map_or(0, |at| at + 1);
        start..src[*to..].find('\n').map_or(src.len(), |at| to + at)
    };
    let lines: Vec<&str> = sources.iter().map(|source| &source.0[line(source)]).collect();
    let file = [sources[0].0];
    for (name, short) in [("i64", "int"), ("f64", "float")] {
        // The marked places say it best, then the lines that are shown, and then the file.
        let said = [&marked[..], &lines, &file].into_iter().find_map(|texts| {
            let has = |word: &str| texts.iter().any(|text| with_word(text, word, |_| true).is_some());
            let (long, short) = (has(name), has(short));
            (long != short).then_some(long)
        });
        if said == Some(true) {
            continue;
        }
        let labels = diagnostic.labels.iter_mut().map(|label| &mut label.message);
        let remarks = diagnostic.notes.iter_mut().chain(&mut diagnostic.help);
        for text in std::iter::once(&mut diagnostic.message).chain(remarks).chain(labels) {
            while let Some(at) = with_word(text, name, |at| text[..at].matches('`').count() % 2 == 1) {
                text.replace_range(at..at + name.len(), short);
            }
        }
        for (_, text) in &mut diagnostic.change {
            while let Some(at) = with_word(text, name, |_| true) {
                text.replace_range(at..at + name.len(), short);
            }
        }
    }
}

/// Where `word` is in `text`, not as a part of a longer one, at a place that `fits`.
fn with_word(text: &str, word: &str, fits: impl Fn(usize) -> bool) -> Option<usize> {
    let is_part = |c: char| c.is_alphanumeric() || c == '_';
    text.match_indices(word).map(|(at, _)| at).find(|at| {
        let (before, after) = (&text[..*at], &text[at + word.len()..]);
        !before.ends_with(is_part) && !after.starts_with(is_part) && fits(*at)
    })
}

/// The path of a module without the libraries that lead to its own one: `util/names` for `colors/0colors/0util/names`.
/// No name has a digit in front, so this is the only way to get `/0`.
pub fn shown_path(path: &str) -> &str {
    path.rfind("/0").map_or(path, |at| &path[at + 2..])
}

/// The library that needs the one with this module: `colors` for `colors/0colors/0util/names`. None if the project itself
/// needs it, as in `colors/0colors/names`.
pub fn way_to(path: &str) -> Option<&str> {
    let by = &path[..path.rfind("/0")?];
    by.contains("/0").then(|| shown_path(by))
}

/// The same as `shown_path` for each path in the name of a function.
pub fn with_shown_paths(name: &str) -> String {
    let in_path = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '/';
    let mut out = String::new();
    let mut rest = name;
    while let Some(at) = rest.find("/0") {
        out.push_str(rest[..at].trim_end_matches(in_path));
        rest = &rest[at + 2..];
    }
    out + rest
}

/// Leaves out the modules in a name, for what `print` writes: `<Client>`.
pub fn without_modules(name: &str) -> String {
    shown_names(name, |_, name| Some(name.to_string()))
}

/// The names in a type as code in the module `here` writes them after `import "std/json"`: `json.ParseError`.
pub fn as_written(ty: &str, here: &str) -> String {
    shown_names(ty, |module, name| {
        // Only `show` knows the module of something in C.
        if is_c_name(module) {
            return None;
        }
        let last = shown_path(module).rsplit('/').next().filter(|_| module != here && module != LANGUAGE_MODULE);
        Some(last.map_or(name.to_string(), |last| format!("{last}.{name}")))
    })
}

/// Replaces every `module::name` in a text by what `show` gives for it.
fn shown_names(text: &str, show: impl Fn(&str, &str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("::") {
        let in_path = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '/';
        let start = rest[..at].trim_end_matches(in_path).len();
        let after = &rest[at + 2..];
        let end = after.find(|c: char| !c.is_alphanumeric() && c != '_').unwrap_or(after.len());
        out.push_str(&rest[..start]);
        match show(&rest[start..at], &after[..end]) {
            Some(name) => out.push_str(&name),
            None => out.push_str(&rest[start..at + 2 + end]),
        }
        rest = &after[end..];
    }
    out + rest
}

/// The function that somebody has written, for one that the compiler has made inside of it: `main` for
/// `closure 1 in task 1 in main`.
pub fn outermost(mut name: &str) -> &str {
    const MADE: [&str; 4] = ["closure ", "task ", "start of task ", "catch "];
    while let Some((made, rest)) = name.split_once(" in ")
        && MADE.iter().any(|start| made.starts_with(start))
    {
        name = rest;
    }
    name
}

/// True for something that is written in the standard library.
pub fn is_std(full: &str) -> bool {
    module_of(full).starts_with("std/")
}

/// Functions of types in the library that have a new name, as (before, now). The old name stays valid: it leads to the
/// same function, and `kraken lint --fix` changes it.
const RENAMED: [(&str, &str); 1] = [("clone_handle", "share")];

pub fn name_now(old: &str) -> Option<&'static str> {
    RENAMED.iter().find(|(before, _)| *before == old).map(|(_, now)| *now)
}

pub fn name_before(now: &str) -> Option<&'static str> {
    RENAMED.iter().find(|(_, name)| *name == now).map(|(before, _)| *before)
}

/// A line of the library above a function that took a finished JSON text until now, and takes a `Json` since then. A text
/// becomes a `Json` too, so an old program would send the text in quotes. So the checker refuses a text there, and names the
/// function that takes it: `// kraken: a text goes to json_text`. The line can go when nobody has old programs any more.
const TEXT_GOES_TO: &str = "// kraken: a text goes to ";

/// For each of these lines in `text`, the place where the name of the function below it starts, and the other function.
fn goes_to(text: &str) -> impl Iterator<Item = (usize, String)> + '_ {
    text.match_indices(TEXT_GOES_TO).filter_map(|(at, mark)| {
        let (name, _) = text[at + mark.len()..].split_once('\n')?;
        let function = at + text[at..].find("pub fn ")? + "pub fn ".len();
        Some((function, name.trim().to_string()))
    })
}

/// The module in a full name. Empty for the module of the opened file. Only the part before the
/// brackets counts: `Stack[net/http::Client]` can belong to the opened file.
pub fn module_of(full: &str) -> &str {
    // A function of an `impl` belongs to the module of the `impl`, not to the one of the type.
    if let Some((_, rest)) = full.split_once(IN_MODULE) {
        return rest.split_once("::").map_or("", |(module, _)| module);
    }
    let name = full.split('[').next().unwrap_or(full);
    name.split_once("::").map_or("", |(module, _)| module)
}

#[derive(Clone, Copy, PartialEq)]
enum ItemKind {
    Struct,
    /// Only in C.
    Union,
    Enum,
    Fn,
    Const,
    Trait,
}

impl ItemKind {
    fn is_type(self) -> bool {
        matches!(self, ItemKind::Struct | ItemKind::Union | ItemKind::Enum)
    }

    fn name(self) -> &'static str {
        match self {
            ItemKind::Struct => "struct",
            ItemKind::Union => "union",
            ItemKind::Enum => "enum",
            ItemKind::Fn => "function",
            ItemKind::Const => "constant",
            ItemKind::Trait => "trait",
        }
    }
}

/// What the brackets after something hold.
enum Brackets {
    /// `Stack[int]` and `first[int]`.
    Types,
    /// `handlers[0]`, after a variable.
    Index,
    /// `r.handlers[i]` and `r.map[T]`: only the checker knows whether that is a field or a method.
    Either,
}

/// Something that a module declares.
#[derive(Clone, Copy)]
struct Declared {
    kind: ItemKind,
    is_pub: bool,
    /// The file, if this is something of C.
    c_file: Option<usize>,
    /// Where its name is.
    span: Span,
}

/// What a module declares, by name.
type Items = HashMap<String, Declared>;

fn item_name(item: &Item) -> Option<&Ident> {
    match item {
        Item::Struct(s) => Some(&s.name),
        Item::Enum(e) => Some(&e.name),
        Item::Fn(f) => Some(&f.name),
        Item::Const(c) => Some(&c.name),
        Item::Trait(t) => Some(&t.name),
        Item::Test(_) | Item::Extern(_) | Item::Impl(_) => None,
    }
}

/// Whether the name of an item, or the trait or the type of an `impl`, was reported here.
fn is_reported(item: &Item) -> bool {
    match item {
        Item::Impl(i) => [i.trait_name(), i.type_name()].contains(&Some(REPORTED)),
        _ => item_name(item).is_some_and(|name| name.name == REPORTED),
    }
}

/// Gives the functions of an `impl` the type as their owner, and a name that no other function of that
/// type has: `shapes/Shape@app::area` for the trait `shapes::Shape` and an `impl` in the module `app`.
/// After that, they are found like the methods of the type, and `module_of` says what they can use.
///
/// The `equals` of an `impl Equatable` keeps its name: it is the same as an `equals` that the type has itself, and it
/// stands in the same module.
pub fn name_functions(i: &mut ImplDecl) {
    let (Some(of_trait), Some(owner)) = (i.trait_name(), owner_of_impl(i)) else {
        return;
    };
    let before = format!("{}{IN_MODULE}{}::", as_path(of_trait), i.module);
    let of_equatable = of_trait == EQUATABLE;
    let owner = owner.to_string();
    for f in &mut i.functions {
        let is_equals = of_equatable && f.name.name == EQUALS;
        if !f.name.name.contains(IN_MODULE) && !is_equals {
            f.name.name.insert_str(0, &before);
        }
        f.owner = Some(owner.clone());
        // They can be used wherever the trait can.
        f.is_pub = true;
    }
}

/// The full name of a trait as one word, without anything that means something in the name of a function.
fn as_path(of_trait: &str) -> String {
    let mut out = String::new();
    for c in of_trait.replace("::", "/").chars() {
        match c {
            '[' => out.push('/'),
            ']' => {}
            c if c.is_alphanumeric() || c == '_' || c == '/' => out.push(c),
            c => write!(out, "_{:x}_", c as u32).unwrap(),
        }
    }
    out
}

/// Stands between the trait and the module in the name of a function of an `impl`.
pub const IN_MODULE: char = '@';

/// The one name for a built-in type that has two: `i64` for `int`.
fn one_name(ty: &str) -> &str {
    let int = IntType::from_name(ty).map(IntType::as_str);
    int.or_else(|| FloatType::from_name(ty).map(FloatType::as_str)).unwrap_or(ty)
}

/// The name that a function of the trait `of_trait` with a body has for each type that doesn't write its own. It can use
/// what the module of the trait can.
pub fn name_in_trait(of_trait: &str, name: &str) -> String {
    format!("{}{IN_MODULE}{}::{name}", as_path(of_trait), module_of(of_trait))
}

/// The name of the type of an `impl`, as its functions have it.
pub fn owner_of_impl(i: &ImplDecl) -> Option<&str> {
    i.type_name().map(one_name)
}

/// Leaves out where a function of an `impl` is written: `area` for `shapes/Shape@app::area`.
pub fn without_impl(name: &str) -> &str {
    name.split_once(IN_MODULE).and_then(|(_, rest)| rest.split_once("::")).map_or(name, |(_, name)| name)
}

/// The same for every such name in a text.
pub fn without_impls(text: &str) -> Option<String> {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(IN_MODULE) {
        let in_path = |c: char| c.is_alphanumeric() || c == '_' || c == '/';
        let module = &rest[at + 1..];
        let end = module.find(|c| !in_path(c)).unwrap_or(module.len());
        if module[end..].starts_with("::") {
            out.push_str(rest[..at].trim_end_matches(in_path));
            rest = &module[end + 2..];
        } else {
            out.push_str(&rest[..at + 1]);
            rest = module;
        }
    }
    (!out.is_empty()).then(|| out + rest)
}

/// The full name of a C function or struct, with the file that declares it: `__c2::sqlite3_open`. If it is `pub`, other
/// files use it under the same name, so clang compares it with the header only once.
pub fn c_name(file: usize, name: &str) -> String {
    format!("__c{file}::{name}")
}

/// The file that declares something of C, from the part before the `::` in its full name.
pub fn c_file(module: &str) -> Option<usize> {
    module.strip_prefix("__c")?.parse().ok()
}

/// Whether this comes before the `::` in the full name of a C function or struct.
pub fn is_c_name(module: &str) -> bool {
    c_file(module).is_some()
}

fn c_items_in(program: &Program) -> impl Iterator<Item = &Item> {
    program.items.iter().flat_map(|item| match item {
        Item::Extern(block) => &block.items[..],
        _ => &[],
    })
}

/// The C functions and structs that only one file can use, each with the first place that declares it.
fn c_items_of(project: &Project) -> Items {
    let mut found = Items::new();
    for (at, file) in project.files.iter().enumerate() {
        for (name, declared) in declared_c(at, file).filter(|(_, declared)| !declared.is_pub) {
            found.entry(name.name.clone()).or_insert(declared);
        }
    }
    found
}

/// What the blocks of C in a file declare.
fn declared_c(at: usize, file: &LoadedFile) -> impl Iterator<Item = (&Ident, Declared)> {
    let found = c_items_in(&file.program).filter_map(declared);
    found.map(move |(name, declared)| (name, Declared { c_file: Some(at), ..declared }))
}

/// Whether the name means something built in, so that nothing of C can have it.
fn is_built_in(name: &str) -> bool {
    is_builtin_type(name) || is_builtin_function(name)
}

/// What an item declares, with its name.
fn declared(item: &Item) -> Option<(&Ident, Declared)> {
    let (kind, is_pub) = match item {
        Item::Struct(s) if s.c.as_ref().is_some_and(|c| c.is_union) => (ItemKind::Union, s.is_pub),
        Item::Struct(s) => (ItemKind::Struct, s.is_pub),
        Item::Enum(e) => (ItemKind::Enum, e.is_pub),
        Item::Fn(f) => (ItemKind::Fn, f.is_pub),
        Item::Const(c) => (ItemKind::Const, c.is_pub),
        Item::Trait(t) => (ItemKind::Trait, t.is_pub),
        Item::Test(_) | Item::Extern(_) | Item::Impl(_) => return None,
    };
    let name = item_name(item)?;
    Some((name, Declared { kind, is_pub, c_file: None, span: name.span }))
}

fn items_of(project: &Project, module: usize) -> Items {
    let mut items = Items::new();
    for &f in &project.modules[module].files {
        for item in &project.files[f].program.items {
            if let Some((name, declared)) = declared(item) {
                items.entry(name.name.clone()).or_insert(declared);
            }
        }
    }
    // The name of something in Kraken comes first. `add_c_item` reports the one of C then.
    for &f in &project.modules[module].files {
        let public = declared_c(f, &project.files[f]).filter(|(name, found)| found.is_pub && !is_built_in(&name.name));
        for (name, declared) in public {
            items.entry(name.name.clone()).or_insert(declared);
        }
    }
    items
}

/// What a name in a file was imported for.
#[derive(Clone)]
enum Imported {
    Module(usize),
    /// The full name of an item.
    Item(String, Declared),
    /// The import was wrong, and that is reported.
    Wrong,
}

impl Imported {
    fn is_same(&self, other: &Imported) -> bool {
        match (self, other) {
            (Imported::Module(a), Imported::Module(b)) => a == b,
            (Imported::Item(a, _), Imported::Item(b, _)) => a == b,
            _ => false,
        }
    }
}

/// Where a name is written.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    Type,
    /// After `impl`, or in `T: Shape`.
    Trait,
    /// Before `(`.
    Call,
    Value,
}

impl Place {
    fn is_wrong(self, kind: ItemKind) -> bool {
        match self {
            Place::Type => !kind.is_type(),
            Place::Trait => kind != ItemKind::Trait,
            Place::Call | Place::Value => false,
        }
    }
}

struct Names<'a> {
    project: &'a Project,
    /// For every module.
    items: &'a [Items],
    /// The C functions and structs of all files.
    c_items: &'a Items,
    /// The module of this file.
    module: usize,
    file: usize,
    /// Whether this file is a part of the standard library.
    is_bundled: bool,
    /// Whether this is inside a trait or an `impl`, where `Self` stands for a type.
    in_trait: bool,
    /// The full name of the type of the `impl` around this place.
    impl_for: Option<String>,
    /// Each with the place of its name in the `import`.
    imports: HashMap<String, (Imported, Span)>,
    type_params: Vec<String>,
    /// Which of `type_params` have a limit, such as `T: Shape`.
    limited: Vec<usize>,
    /// The local variables in each block around this place.
    scopes: Vec<HashSet<String>>,
    /// Whether this is inside the length of an array, where only constants count.
    in_length: bool,
    lengths: Vec<Arc<ConstLen>>,
    /// The types that stand in the brackets of `From`, each with the name of the trait for it.
    opened: BTreeMap<String, TypeExpr>,
    /// See `Program::renamed`.
    renamed: HashSet<usize>,
    /// The names in the item that is being read, if somebody wants to know them.
    noted: Option<Vec<(String, Span)>>,
    errors: Vec<Diagnostic>,
}

impl Names<'_> {
    fn note(&mut self, full: &str, span: Span) {
        if let Some(noted) = &mut self.noted {
            noted.push((full.to_string(), span));
        }
    }

    fn full(&self, module: usize, name: &str) -> String {
        if let Some(file) = self.items[module].get(name).and_then(|item| item.c_file) {
            return c_name(file, name);
        }
        if module == 0 || name == REPORTED {
            return name.to_string();
        }
        // Bundled `std/fs` exports `read_file` alongside the legacy global builtin.
        if self.project.modules[module].path == "std/fs" && name == "read_file" {
            return format!("{}::{name}", self.project.modules[module].path);
        }
        // The checker refuses a declaration with the name of something built in.
        if is_builtin_type(name) || is_builtin_function(name) {
            return name.to_string();
        }
        if name == "assert" && !self.items[module].contains_key("assert") {
            return if self.items[0].contains_key("assert") {
                BUILTIN_ASSERT.to_string()
            } else {
                "assert".to_string()
            };
        }
        format!("{}::{name}", self.project.modules[module].path)
    }

    /// The full name of a function. Such as `random.int`, it can be called like a built-in type, and it is still another
    /// thing than the type.
    fn full_fn(&self, module: usize, name: &str) -> String {
        if module > 0 && is_builtin_type(name) && !is_builtin_function(name) {
            return format!("{}::{name}", self.project.modules[module].path);
        }
        self.full(module, name)
    }

    fn has_fn(&self, module: usize, name: &str) -> bool {
        self.items[module].get(name).is_some_and(|item| item.kind == ItemKind::Fn)
    }

    // --- imports ---

    fn import(&mut self, import: &Import, module: Option<usize>) {
        match &import.kind {
            ImportKind::Module { alias } => {
                let name = alias.clone().unwrap_or_else(|| {
                    let last = import.path.name.rsplit('/').next().unwrap_or_default();
                    Ident::new(last, import.path.span)
                });
                self.add_import(&name, module.map_or(Imported::Wrong, Imported::Module));
            }
            ImportKind::Names { names, .. } => {
                for ImportName { name, alias } in names {
                    let found = match module {
                        Some(module) => self.item_in(module, name),
                        None => None,
                    };
                    let found = found.map_or(Imported::Wrong, |(full, item)| Imported::Item(full, item));
                    self.add_import(alias.as_ref().unwrap_or(name), found);
                }
            }
        }
    }

    fn add_import(&mut self, name: &Ident, found: Imported) {
        self.refuse_self(name);
        let text = &name.name;
        let is_std_read_file = text == "read_file"
            && matches!(&found, Imported::Item(full, _) if full == "std/fs::read_file");
        let mut is_same = false;
        let problem = if !is_std_read_file && (is_builtin_type(text) || is_builtin_function(text)) {
            let message = format!("`{text}` is built in, so an import cannot use that name");
            Some(Diagnostic::error(message, name.span))
        } else if let Some(item) = self.items[self.module].get(text) {
            let message = format!("this module already has a {} called `{text}`", item.kind.name());
            Some(Diagnostic::error(message, name.span).with_label(item.span, "already defined here"))
        } else if let Some((earlier, first)) = self.imports.get(text) {
            is_same = earlier.is_same(&found);
            let message = format!("`{text}` is already imported in this file");
            Some(Diagnostic::error(message, name.span).with_label(*first, "first imported here"))
        } else {
            None
        };
        match (problem, &found) {
            (None, _) => {
                self.imports.insert(text.clone(), (found, name.span));
            }
            // This import is reported already, and another name wouldn't help.
            (Some(_), Imported::Wrong) => {}
            (Some(problem), _) => self.errors.push(problem.with_help(match is_same {
                true => "remove the duplicate import",
                false => "give the import another name with `as`",
            })),
        }
    }

    /// Adds the traits that every file knows, such as `Debug`. A name that the file has already comes first.
    fn add_language_traits(&mut self) {
        let Some(module) = self.project.modules.iter().position(|m| m.path == LANGUAGE_MODULE) else {
            return;
        };
        for name in LANGUAGE_TRAITS {
            let is_taken = self.items[self.module].contains_key(name) || self.imports.contains_key(name);
            if let Some(found) = self.items[module].get(name).filter(|_| !is_taken) {
                let item = Imported::Item(self.full(module, name), *found);
                self.imports.insert(name.to_string(), (item, found.span));
            }
        }
    }

    /// Adds a C function or struct that this file declares.
    fn add_c_item(&mut self, name: &Ident, declared: Declared) {
        let (text, kind) = (&name.name, declared.kind.name());
        let in_module = self.items[self.module].get(text).copied().filter(|item| item.span != name.span);
        let (in_file, imported) = match self.imports.get(text) {
            Some((Imported::Item(_, item), span)) => (Some(*item).filter(|item| item.c_file == Some(self.file)), Some(*span)),
            Some((_, span)) => (None, Some(*span)),
            None => (None, None),
        };
        // What C has with this name in another place of this module.
        let of_c = in_module.or(in_file).filter(|item| item.c_file.is_some());
        let earlier = in_module.map(|item| item.span).or(imported);
        let mut problem = if let Some(other) = of_c.filter(|item| item.c_file != Some(self.file)) {
            let message = format!("another file of this module already declares the C {} `{text}`", other.kind.name());
            Diagnostic::error(message, name.span).with_label(other.span, "declared here with `pub`")
        } else if let Some(earlier) = earlier {
            let is_here = self.project.file_at(earlier.start).start == self.project.files[self.file].start;
            let place = if is_here { "file" } else { "module" };
            let message = format!("the name of the C {kind} `{text}` is already used in this {place}");
            Diagnostic::error(message, name.span).with_label(earlier, "also used here")
        } else if is_built_in(text) {
            // The uses of it aren't reported again.
            self.imports.insert(text.clone(), (Imported::Wrong, name.span));
            Diagnostic::error(format!("the C {kind} `{text}` has the name of something built in"), name.span)
        } else {
            let found = Imported::Item(c_name(self.file, text), declared);
            self.imports.insert(text.clone(), (found, name.span));
            return;
        };
        if earlier.is_none() {
            problem = problem.with_help(match declared.kind {
                ItemKind::Struct => {
                    format!("give it another name in a header of your own: `typedef {text} my_{text};`")
                }
                ItemKind::Const => "write a small C function with another name that gives it".to_string(),
                _ => "write a small C function with another name that calls it".to_string(),
            });
        }
        if let Some(other) = of_c {
            // C has other names for structs than for functions: `struct stat` and `stat()`.
            if other.kind.is_type() != declared.kind.is_type() {
                problem = problem.with_help(format!("put this {kind} in another module, with `pub` in front of it"));
            } else if other.c_file != Some(self.file) {
                problem = problem.with_help("remove this one: the other one can be used in every file of this module");
            }
        }
        self.errors.push(problem);
    }

    /// Finds an item of another module, and reports it if it isn't there or is private.
    fn item_in(&mut self, module: usize, name: &Ident) -> Option<(String, Declared)> {
        let Module { path, library, .. } = &self.project.modules[module];
        let written = self.project.import_path(self.module, module);
        let written = written.as_deref().unwrap_or(path);
        // Nobody should change a library of somebody else, or the standard library.
        let is_own = library.is_none() || *library == self.project.modules[self.module].library;
        let can_change = is_own && !path.starts_with("std/");
        let text = &name.name;
        let private_c = || {
            let files = self.project.modules[module].files.iter();
            let mut own = files.flat_map(|&at| declared_c(at, &self.project.files[at]));
            own.find(|(name, _)| name.name == *text).map(|(_, found)| found)
        };
        match self.items[module].get(text).copied().or_else(private_c) {
            // The library has functions that only it can use, such as `show`.
            Some(found) if path == LANGUAGE_MODULE && found.kind == ItemKind::Fn && !self.is_like_std() => {
                let message = format!("`{text}` can only be used in the standard library");
                self.errors.push(
                    Diagnostic::error(message, name.span)
                        .with_code("only-in-std")
                        .with_help("a `string` can give back any text, such as `return f\"{self.x}\"`"),
                );
            }
            Some(found) if found.is_pub => {
                let full = if found.kind == ItemKind::Fn { self.full_fn(module, text) } else { self.full(module, text) };
                return Some((full, found));
            }
            // The modules of the library share functions that nobody else sees.
            Some(found) if found.kind == ItemKind::Fn && path.starts_with("std/") && self.is_in_std() => {
                return Some((self.full_fn(module, text), found));
            }
            Some(found) => {
                let kind = found.kind.name();
                let keyword = match found.kind {
                    ItemKind::Fn => "fn",
                    ItemKind::Const => "const",
                    ItemKind::Struct => "struct",
                    ItemKind::Union => "union",
                    ItemKind::Enum => "enum",
                    ItemKind::Trait => "trait",
                };
                let help = format!("make it public in \"{written}\" with `pub {keyword} {text}`");
                self.errors.push(
                    Diagnostic::error(format!("{kind} `{text}` is private to \"{written}\""), name.span)
                        .with_code("private-item")
                        .with_primary_label(format!("private {kind}"))
                        .with_label(found.span, "defined here without `pub`")
                        .with_some_help(can_change.then_some(help)),
                );
            }
            None => {
                let mut problem = Diagnostic::error(format!("\"{written}\" has nothing called `{text}`"), name.span);
                let public = self.items[module].iter().filter(|(_, found)| found.is_pub);
                if let Some(better) = suggest_similar(text, public.map(|(name, _)| name.as_str())) {
                    problem = problem
                        .with_label(self.items[module][&better].span, "defined here")
                        .with_help(format!("did you mean `{better}`?"));
                }
                self.errors.push(problem);
            }
        }
        None
    }

    /// True in the standard library, and in a copy of one of its modules, such as `collections/set.kr` next to a program.
    /// Somebody can also open such a file itself. This opens the private functions of the library, so a name says nothing:
    /// only the same text is a copy. Otherwise a program could have its own `net/net.kr` and use them.
    fn is_in_std(&self) -> bool {
        self.is_copy_of_std(|copy, own, source| copy == (own, source))
    }

    /// The same, but the text can be another one, so that somebody can change such a file and try it. This is only for what
    /// does no harm anywhere: a trait with type parameters, and functions such as `show`, which the checker only allows in
    /// the `string` of an `impl Debug`.
    fn is_like_std(&self) -> bool {
        self.is_copy_of_std(|(known, _), own, _| known == own)
    }

    /// `is_same` gets a file of the library, and the name and the text of one in this module.
    fn is_copy_of_std(&self, is_same: impl Fn((&str, &str), &str, &str) -> bool) -> bool {
        let module = &self.project.modules[self.module];
        let name = |path: &Path| path.file_name().and_then(|name| name.to_str()).map(String::from);
        let is_copy = |&file: &usize| {
            let LoadedFile { path, source, .. } = &self.project.files[file];
            let (Some(own), Some(folder)) = (name(path), path.parent().and_then(name)) else { return false };
            stdlib::has_module(&folder) && stdlib::files(&folder).any(|copy| is_same(copy, &own, &source.src))
        };
        module.path.starts_with("std/") || module.library.is_none() && module.files.iter().all(is_copy)
    }

    // --- names ---

    fn is_local(&self, name: &str) -> bool {
        self.scopes.iter().any(|scope| scope.contains(name))
    }

    /// Reports a declaration that is called `Self`.
    fn refuse_self(&mut self, name: &Ident) {
        if name.name == SELF {
            let found = Diagnostic::error("nothing can be called `Self`", name.span)
                .with_help("it stands for the type in a trait or an `impl`, so choose another name");
            self.errors.push(found);
        }
    }

    fn add_local(&mut self, name: &Ident) {
        self.refuse_self(name);
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name.name.clone());
        }
    }

    /// The full name of something that isn't a local variable.
    fn name(&mut self, name: &str, span: Span, place: Place) -> String {
        let full = self.find_name(name, span, place);
        self.note(&full, span);
        full
    }

    fn find_name(&mut self, name: &str, span: Span, place: Place) -> String {
        if self.type_params.iter().any(|p| p == name) {
            return self.full(self.module, name);
        }
        if self.in_trait && name == SELF {
            return name.to_string();
        }
        match self.imports.get(name).cloned() {
            Some((Imported::Item(full, item), _)) => {
                if place.is_wrong(item.kind) {
                    self.wrong_kind(name, span, item, place);
                    return REPORTED.to_string();
                }
                if full.rsplit("::").next() != Some(name) {
                    self.renamed.insert(span.end);
                }
                full
            }
            Some((Imported::Module(_), import)) => {
                let message = match place {
                    Place::Type => format!("`{name}` is a module, not a type"),
                    Place::Trait => format!("`{name}` is a module, not a trait"),
                    Place::Call => format!("`{name}` is a module and cannot be called"),
                    Place::Value => format!("`{name}` is a module, not a value"),
                };
                self.errors.push(
                    Diagnostic::error(message, span)
                        .with_label(import, "imported here")
                        .with_help(format!("use `{name}.<name>` to access something inside it")),
                );
                REPORTED.to_string()
            }
            Some((Imported::Wrong, _)) => REPORTED.to_string(),
            // The built-in one, and not a function with that name in the first module.
            None if matches!(name, "replace" | "same_place")
                && place != Place::Type
                && !self.items[self.module].contains_key(name) =>
            {
                format!("::{name}")
            }
            None if !self.items[self.module].contains_key(name) && self.c_items.contains_key(name) => {
                let item = self.c_items[name];
                let message = format!("the C {} `{name}` can only be used in the file that declares it", item.kind.name());
                self.errors.push(
                    Diagnostic::error(message, span)
                        .with_code("c-in-another-file")
                        .with_label(item.span, "declared here without `pub`")
                        .with_help("write `pub` in front of it, or call it from a Kraken function in that file"),
                );
                REPORTED.to_string()
            }
            // The function `int` of this module. One of the first module isn't meant in another one.
            None if matches!(place, Place::Call | Place::Value)
                && (self.has_fn(self.module, name) || self.has_fn(0, name)) =>
            {
                self.full_fn(self.module, name)
            }
            None => self.full(self.module, name),
        }
    }

    /// Reports a function where a type has to be, or a type where a trait has to be.
    fn wrong_kind(&mut self, name: &str, span: Span, item: Declared, place: Place) {
        let wanted = if place == Place::Trait { "trait" } else { "type" };
        let article = if item.kind == ItemKind::Enum { "an" } else { "a" };
        let message = format!("`{name}` is {article} {}, not a {wanted}", item.kind.name());
        let problem = Diagnostic::error(message, span);
        self.errors.push(problem.with_label(item.span, "defined here"));
    }

    /// The full name for `http.Client`, or None if `http` isn't an imported module.
    fn name_in(&mut self, module: &str, name: &Ident, place: Place) -> Option<String> {
        let found = match &self.imports.get(module)?.0 {
            Imported::Module(found) => *found,
            Imported::Wrong => return Some(REPORTED.to_string()),
            Imported::Item(..) => return None,
        };
        Some(match self.item_in(found, name) {
            Some((_, item)) if place.is_wrong(item.kind) => {
                self.wrong_kind(&format!("{module}.{}", name.name), name.span, item, place);
                REPORTED.to_string()
            }
            Some((full, _)) => {
                self.note(&full, name.span);
                if module_of(&full).rsplit('/').next() != Some(module) {
                    self.renamed.insert(name.span.end);
                }
                full
            }
            None => REPORTED.to_string(),
        })
    }

    /// Reports the `http` in `http.Client` if it isn't an imported module.
    fn not_a_module(&mut self, name: &Ident) -> String {
        let Ident { name, span, .. } = name;
        let message = |kind: ItemKind| {
            let article = if kind == ItemKind::Enum { "an" } else { "a" };
            format!("`{name}` is {article} {}, not a module", kind.name())
        };
        let problem = match (self.imports.get(name), self.items[self.module].get(name)) {
            (Some((Imported::Item(_, item), _)), _) if item.c_file == Some(self.file) => {
                Diagnostic::error(message(item.kind), *span).with_label(item.span, "declared here")
            }
            (Some((Imported::Item(full, item), import)), _) => {
                // Items of the opened file's module have no module in their full name, and the ones of C have their file.
                let module = match module_of(full) {
                    "" => &self.project.modules[0].path,
                    module => match c_file(module) {
                        Some(file) => &self.project.modules[self.project.files[file].module].path,
                        None => module,
                    },
                };
                let modules = &self.project.modules;
                let found = modules.iter().position(|m| m.path == *module).and_then(|m| self.project.import_path(self.module, m));
                let module = found.as_deref().unwrap_or(module);
                Diagnostic::error(message(item.kind), *span)
                    .with_label(*import, "imported here")
                    .with_help(format!("to use other items from \"{module}\", write `import \"{module}\"`"))
            }
            (_, Some(item)) => {
                Diagnostic::error(message(item.kind), *span).with_label(item.span, "defined here")
            }
            _ => self.no_such_import(name, *span),
        };
        self.errors.push(problem);
        REPORTED.to_string()
    }

    fn no_such_import(&self, name: &str, span: Span) -> Diagnostic {
        let problem = Diagnostic::error(format!("cannot find import `{name}` in this file"), span);
        let modules = self.imports.iter().filter(|(_, (found, _))| matches!(found, Imported::Module(_)));
        if let Some(better) = suggest_similar(name, modules.map(|(name, _)| name.as_str())) {
            let (_, import) = self.imports[&better];
            return problem
                .with_label(import, "imported here")
                .with_help(format!("did you mean `{better}`?"));
        }
        // Only a module with exactly this name, and only if the import would be allowed.
        let is_imported = |m: usize| self.imports.values().any(|(i, _)| matches!(i, Imported::Module(i) if *i == m));
        let could_be_it = |(m, path): &(usize, String)| {
            path.rsplit('/').next() == Some(name) && !is_imported(*m) && !self.needs(*m, self.module)
        };
        let paths = (0..self.project.modules.len()).filter_map(|m| Some((m, self.project.import_path(self.module, m)?)));
        let mut found = paths.filter(could_be_it);
        match (found.next(), found.next()) {
            (Some((_, path)), None) => problem.with_help(format!("add `import \"{path}\"` at the top of this file")),
            _ => problem,
        }
    }

    /// True if a module is `other`, or imports it, directly or through others.
    fn needs(&self, module: usize, other: usize) -> bool {
        let mut seen = HashSet::from([module]);
        let mut left = vec![module];
        while let Some(module) = left.pop() {
            if module == other {
                return true;
            }
            let files = self.project.modules[module].files.iter();
            let imports = files.flat_map(|&f| self.project.files[f].imports.iter().flatten());
            left.extend(imports.copied().filter(|&m| seen.insert(m)));
        }
        false
    }

    // --- declarations ---

    fn item(&mut self, item: &mut Item) {
        self.check_public(item);
        // `function` looks at the name of a function.
        item_name(item).filter(|_| !matches!(item, Item::Fn(_))).iter().for_each(|name| self.refuse_self(name));
        match item {
            Item::Struct(s) => {
                let outer = self.add_type_params(&mut s.type_params, &mut s.type_limits);
                for field in &mut s.fields {
                    self.refuse_self(&field.name);
                    self.type_expr(&mut field.ty);
                    if let Some(value) = &mut field.default {
                        self.expr(value);
                    }
                }
                s.methods.iter_mut().for_each(|m| self.function(m));
                self.type_params.truncate(outer);
                s.name.name = if s.c.is_some() { self.c_full(&s.name) } else { self.full(self.module, &s.name.name) };
            }
            Item::Enum(e) => {
                let outer = self.add_type_params(&mut e.type_params, &mut e.type_limits);
                e.variants.iter().for_each(|v| self.refuse_self(&v.name));
                for field in e.variants.iter_mut().flat_map(|v| &mut v.fields) {
                    self.type_expr(&mut field.ty);
                }
                e.methods.iter_mut().for_each(|m| self.function(m));
                self.type_params.truncate(outer);
                e.name.name = self.full(self.module, &e.name.name);
            }
            Item::Fn(f) => {
                self.function(f);
                f.name.name = if f.is_c { self.c_full(&f.name) } else { self.full_fn(self.module, &f.name.name) };
            }
            Item::Const(c) => {
                if let Some(ty) = &mut c.ty {
                    self.type_expr(ty);
                }
                match &mut c.value {
                    Some(value) => {
                        self.expr(value);
                        c.name.name = self.full(self.module, &c.name.name);
                    }
                    None => c.name.name = self.c_full(&c.name),
                }
            }
            Item::Test(t) => {
                self.block(&mut t.body);
            }
            Item::Extern(_) => {}
            Item::Trait(t) => {
                if let Some(first) = t.type_params.first().filter(|_| !self.is_like_std()) {
                    self.errors.push(Diagnostic::error("a trait can't have type parameters yet", first.span));
                }
                self.in_trait = true;
                let outer = self.add_type_params(&mut t.type_params, &mut TypeLimits::new());
                t.functions.iter_mut().for_each(|f| self.function(f));
                self.type_params.truncate(outer);
                self.in_trait = false;
                t.seen_in = Some(self.files_with(&t.name.name));
                t.name.name = self.full(self.module, &t.name.name);
            }
            Item::Impl(i) => {
                let outer = self.type_params.len();
                for param in &i.type_params {
                    // The checker reports the name of a type here, as in `impl Shape for Box1[int]`.
                    let is_item =
                        self.items[self.module].contains_key(&param.name) || self.imports.contains_key(&param.name);
                    if !is_item && !is_builtin_type(&param.name) {
                        self.type_params.push(param.name.clone());
                    }
                }
                self.note_limits(outer, &i.type_limits);
                self.trait_name(&mut i.of_trait);
                i.type_limits.iter_mut().for_each(|(_, limit)| self.trait_name(limit));
                // Each `self` has this type too, and one report for a mistake in it is enough.
                let ty = std::mem::replace(&mut i.ty.kind, TypeKind::Named(REPORTED.to_string()));
                i.set_self_type();
                i.ty.kind = ty;
                self.type_expr(&mut i.ty);
                if let TypeKind::Generic { args, .. } = &i.ty.kind {
                    for (param, arg) in i.type_params.iter_mut().zip(args) {
                        param.name = arg.item_name().unwrap_or(REPORTED).to_string();
                    }
                }
                self.in_trait = true;
                self.impl_for = i.type_name().map(String::from);
                i.functions.iter_mut().for_each(|f| self.function(f));
                self.impl_for = None;
                self.in_trait = false;
                self.type_params.truncate(outer);
                if self.module > 0 {
                    i.module.clone_from(&self.project.modules[self.module].path);
                }
                i.set_self_type();
                i.replace_self();
                name_functions(i);
            }
        }
    }

    /// The full name of the trait after `impl`, or in a limit such as `T: Shape`.
    fn trait_name(&mut self, ty: &mut TypeExpr) {
        match &mut ty.kind {
            TypeKind::Generic { name, args } => {
                name.name = self.name(&name.name, ty.span, Place::Trait);
                if let ([error], FROM) = (&mut args[..], name.name.as_str()) {
                    self.type_expr(error);
                    ty.kind = self.open_from(error);
                }
            }
            TypeKind::Named(name) => *name = self.name(name, ty.span, Place::Trait),
            TypeKind::Qualified { module, item } => {
                let Some(name) = item.item_name() else { return };
                let found = self.name_in(&module.name, &Ident::new(name, item.span), Place::Trait);
                ty.kind = TypeKind::Named(found.unwrap_or_else(|| self.not_a_module(module)));
            }
            _ => {}
        }
    }

    /// The trait `From[error]`, which `open_traits` adds to the program.
    fn open_from(&mut self, error: &TypeExpr) -> TypeKind {
        if self.type_params.iter().any(|param| error.mentions(&self.full(self.module, param))) {
            let message = "a type parameter can't stand in the brackets of `From` yet";
            let found = Diagnostic::error(message, error.span).with_code("open-from");
            self.errors.push(found.with_help("write an `impl` for each type of error"));
            return TypeKind::Named(REPORTED.to_string());
        }
        let name = from_trait(error);
        self.opened.entry(name.clone()).or_insert_with(|| error.clone());
        TypeKind::Named(name)
    }

    /// The files in which the trait `name` of this module can be used on a value: the ones of this module,
    /// and those that import the trait or the module.
    fn files_with(&self, name: &str) -> Vec<Span> {
        let has_it = |file: &&LoadedFile| {
            let mut imports = file.program.imports.iter().zip(&file.imports).filter(|(_, m)| **m == Some(self.module));
            file.module == self.module
                || self.project.modules[self.module].path == LANGUAGE_MODULE
                || imports.any(|(import, _)| match &import.kind {
                    ImportKind::Module { .. } => true,
                    ImportKind::Names { names, .. } => names.iter().any(|n| n.name.name == name),
                })
        };
        let files = self.project.files.iter().filter(has_it);
        files.map(|file| Span::new(file.start, file.start + file.source.src.len())).collect()
    }

    /// The full name of a C function or struct of this file. One that was refused has no full name.
    fn c_full(&self, name: &Ident) -> String {
        match self.imports.get(&name.name) {
            Some((Imported::Item(full, _), span)) if *span == name.span => full.clone(),
            _ => REPORTED.to_string(),
        }
    }

    /// Reports private types in what other modules can see of an item. A value from another module
    /// always has a type that can be written down.
    fn check_public(&mut self, item: &Item) {
        let mut shown: Vec<(&TypeExpr, String)> = Vec::new();
        let (is_pub, name) = match item {
            Item::Struct(s) => (s.is_pub, &s.name.name),
            Item::Enum(e) => (e.is_pub, &e.name.name),
            Item::Fn(f) => (f.is_pub, &f.name.name),
            Item::Const(c) => (c.is_pub, &c.name.name),
            Item::Trait(t) => (t.is_pub, &t.name.name),
            Item::Test(_) | Item::Extern(_) | Item::Impl(_) => return,
        };
        if !is_pub {
            return;
        }
        if let Item::Const(c) = item
            && let Some(ty) = &c.ty
        {
            shown.push((ty, name.clone()));
        }
        if let Item::Struct(s) = item {
            let fields = s.fields.iter().filter(|f| f.is_pub || s.c.is_some());
            shown.extend(fields.map(|f| (&f.ty, format!("{name}.{}", f.name.name))));
        }
        if let Item::Enum(e) = item {
            for v in &e.variants {
                shown.extend(v.fields.iter().map(|f| (&f.ty, format!("{name}.{}", v.name.name))));
            }
        }
        // Every function of a trait is as public as the trait.
        let of_trait = if let Item::Trait(t) = item { &t.functions[..] } else { &[] };
        for f in item.functions().iter().filter(|f| f.is_pub).chain(of_trait) {
            let types = f.params.iter().map(|p| &p.ty).chain(&f.return_type).chain(&f.error_type);
            let place = if of_trait.is_empty() { f.key() } else { format!("{name}.{}", f.name.name) };
            shown.extend(types.map(|ty| (ty, place.clone())));
        }
        let is_c = match item {
            Item::Struct(s) => s.c.is_some(),
            Item::Fn(f) => f.is_c,
            _ => false,
        };
        for (ty, place) in shown {
            self.check_shown(ty, &place, is_c);
        }
    }

    /// Whether a C pointer leads to a struct of C, and not to a number.
    fn leads_to_c(&self, ty: &TypeExpr) -> bool {
        match &ty.kind {
            TypeKind::CPtr { inner, .. } | TypeKind::Optional(inner) => self.leads_to_c(inner),
            TypeKind::Qualified { .. } => true,
            TypeKind::Named(name) => match self.imports.get(name) {
                Some((Imported::Item(_, item), _)) => item.c_file.is_some(),
                _ => self.items[self.module].get(name).is_some_and(|item| item.c_file.is_some()),
            },
            _ => false,
        }
    }

    /// Something of C can have any pointer in it, if the struct behind the pointer is `pub` too.
    fn check_shown(&mut self, ty: &TypeExpr, place: &str, is_c: bool) {
        let name = match &ty.kind {
            TypeKind::Named(name) => name,
            TypeKind::Generic { name, args } => {
                args.iter().for_each(|a| self.check_shown(a, place, is_c));
                &name.name
            }
            // The item itself comes from another module, so it is `pub`.
            TypeKind::Qualified { item, .. } => {
                if let TypeKind::Generic { args, .. } = &item.kind {
                    args.iter().for_each(|a| self.check_shown(a, place, is_c));
                }
                return;
            }
            TypeKind::CPart { .. } => return,
            TypeKind::CPtr { inner, .. } => {
                if is_c || self.leads_to_c(inner) {
                    self.check_shown(inner, place, is_c);
                } else if !self.is_bundled {
                    self.errors.push(
                        Diagnostic::error(format!("`{place}` is `pub`, but it has a C pointer in it"), ty.span)
                            .with_code("c-pointer-in-public")
                            .with_primary_label("C pointer")
                            .with_help("put the pointer in a private field of a struct, and make the struct `pub`"),
                    );
                }
                return;
            }
            TypeKind::List(inner)
            | TypeKind::Array { elem: inner, .. }
            | TypeKind::Ref { inner, .. }
            | TypeKind::Optional(inner) => return self.check_shown(inner, place, is_c),
            TypeKind::Map(k, v) | TypeKind::Fails { ok: k, err: v } => {
                self.check_shown(k, place, is_c);
                return self.check_shown(v, place, is_c);
            }
            TypeKind::Fn(f) => return f.types().for_each(|t| self.check_shown(t, place, is_c)),
        };
        if let Some((Imported::Item(_, item), _)) = self.imports.get(name)
            && item.c_file == Some(self.file)
        {
            if !item.is_pub {
                let kind = item.kind.name();
                let help = match is_c {
                    true => format!("make it public with `pub {kind} {name}`"),
                    false => format!(
                        "make it public with `pub {kind} {name}`, or put it in a private field of a struct, and make that struct `pub`"
                    ),
                };
                self.errors.push(
                    Diagnostic::error(format!("`{place}` is `pub`, but the C {kind} `{name}` in it is private"), ty.span)
                        .with_code("private-type-in-public")
                        .with_primary_label(format!("private {kind}"))
                        .with_label(item.span, "declared here without `pub`")
                        .with_help(help),
                );
            }
            return;
        }
        if let Some(found) = self.items[self.module].get(name)
            && !found.is_pub
            && found.kind.is_type()
        {
            let kind = found.kind.name();
            let message = format!("`{place}` is `pub`, but the {kind} `{name}` in it is private");
            let help = format!("make `{name}` public with `pub {kind} {name}`, or remove `pub` from `{place}`");
            self.errors.push(
                Diagnostic::error(message, ty.span)
                    .with_code("private-type-in-public")
                    .with_primary_label(format!("private {kind}"))
                    .with_label(found.span, "defined here without `pub`")
                    .with_help(help),
            );
        }
    }

    /// Returns how many there were before.
    fn add_type_params(&mut self, params: &mut [Ident], limits: &mut TypeLimits) -> usize {
        let outer = self.type_params.len();
        for param in params {
            self.refuse_self(param);
            if let Some((_, import)) = self.imports.get(&param.name) {
                let message = format!("type parameter `{}` has the same name as an import", param.name);
                let problem = Diagnostic::error(message, param.span);
                self.errors.push(problem.with_label(*import, "imported here"));
            }
            self.type_params.push(param.name.clone());
            param.name = self.full(self.module, &param.name);
        }
        self.note_limits(outer, limits);
        limits.iter_mut().for_each(|(_, limit)| self.trait_name(limit));
        outer
    }

    /// `outer` is how many type parameters there were before the ones with these limits.
    fn note_limits(&mut self, outer: usize, limits: &TypeLimits) {
        self.limited.retain(|param| *param < outer);
        self.limited.extend(limits.iter().map(|(param, _)| outer + param));
    }

    /// Whether `ty` is a type parameter that can stand for every type.
    fn is_any_type(&self, ty: &str) -> bool {
        let found = self.type_params.iter().rposition(|param| ty == self.full(self.module, param));
        found.is_some_and(|param| !self.limited.contains(&param))
    }

    /// The name of a method stays as it is, and so do the names after `from`.
    fn function(&mut self, f: &mut FnDecl) {
        let outer = self.add_type_params(&mut f.type_params, &mut f.type_limits);
        if let Some(owner) = &mut f.owner {
            *owner = self.full(self.module, owner);
        }
        let types = f.params.iter_mut().map(|p| &mut p.ty).chain(f.type_defaults.iter_mut().map(|(_, ty)| ty));
        types.chain(&mut f.return_type).chain(&mut f.error_type).for_each(|ty| self.type_expr(ty));
        self.refuse_self(&f.name);
        f.params.iter().for_each(|p| self.refuse_self(&p.name));
        // A default value stands outside of the function, so it doesn't see the other parameters.
        f.params.iter_mut().filter_map(|p| p.default.as_mut()).for_each(|value| self.expr(value));
        self.scopes.push(f.params.iter().map(|p| p.name.name.clone()).collect());
        self.block(&mut f.body);
        self.scopes.pop();
        self.type_params.truncate(outer);
    }

    fn type_expr(&mut self, ty: &mut TypeExpr) {
        match &mut ty.kind {
            TypeKind::Named(name) => *name = self.name(name, ty.span, Place::Type),
            TypeKind::CPart { .. } => {}
            TypeKind::Generic { name, args } => {
                name.name = self.name(&name.name, name.span, Place::Type);
                args.iter_mut().for_each(|a| self.type_expr(a));
            }
            TypeKind::Qualified { module, item } => {
                let (name, span) = match &item.kind {
                    TypeKind::Generic { name, .. } => (name.name.clone(), name.span),
                    TypeKind::Named(name) => (name.clone(), item.span),
                    _ => return,
                };
                let found = self.name_in(&module.name, &Ident::new(name, span), Place::Type);
                let full = found.unwrap_or_else(|| self.not_a_module(module));
                ty.kind = match &mut item.kind {
                    TypeKind::Generic { args, .. } => {
                        args.iter_mut().for_each(|a| self.type_expr(a));
                        TypeKind::Generic {
                            name: Ident::new(full, ty.span),
                            args: std::mem::take(args),
                        }
                    }
                    _ => TypeKind::Named(full),
                };
            }
            TypeKind::Array { elem, len } => {
                self.type_expr(elem);
                self.length(len);
            }
            TypeKind::List(inner)
            | TypeKind::Ref { inner, .. }
            | TypeKind::CPtr { inner, .. }
            | TypeKind::Optional(inner) => self.type_expr(inner),
            TypeKind::Map(k, v) | TypeKind::Fails { ok: k, err: v } => {
                self.type_expr(k);
                self.type_expr(v);
            }
            TypeKind::Fn(f) => f.types_mut().for_each(|t| self.type_expr(t)),
        }
    }

    /// Goes through the length of an array. The checker works it out later, without any function around it.
    fn length(&mut self, len: &mut ArrayLen) {
        let ArrayLen::Constant(len) = len else {
            return;
        };
        let before = self.errors.len();
        let own = Arc::make_mut(len);
        own.reset();
        let expr = &mut own.expr;
        let outer = std::mem::replace(&mut self.in_length, true);
        self.expr(expr);
        self.in_length = outer;
        if self.errors.len() > before {
            expr.kind = ExprKind::Ident(REPORTED.to_string());
        }
        self.lengths.push(len.clone());
    }

    /// Reports a name in the length of an array that isn't a constant.
    fn not_a_length(&mut self, name: &str, span: Span) -> bool {
        let found = if !self.in_length {
            return false;
        } else if self.is_local(name) {
            Diagnostic::error(format!("the length of an array must be a constant, but `{name}` is a variable"), span)
                .with_code("array-length")
                .with_help(format!("use a list such as `[int]`, or make `{name}` a `const` outside the function"))
        } else if self.type_params.iter().any(|p| p == name) {
            Diagnostic::error(format!("the length of an array can't be the type parameter `{name}`"), span)
                .with_code("array-length")
                .with_help("use a list, or a slice such as `&[int]`, for any number of items")
        } else {
            return false;
        };
        self.errors.push(found);
        true
    }

    // --- function bodies ---

    fn block(&mut self, block: &mut Block) {
        self.block_with(block, &[]);
    }

    /// Goes through a block with these variables in it.
    fn block_with(&mut self, block: &mut Block, locals: &[Ident]) {
        locals.iter().for_each(|name| self.refuse_self(name));
        self.scopes.push(locals.iter().map(|l| l.name.clone()).collect());
        block.stmts.iter_mut().for_each(|s| self.stmt(s));
        self.scopes.pop();
    }

    fn stmt(&mut self, stmt: &mut Stmt) {
        match &mut stmt.kind {
            StmtKind::Let { name, ty, value, .. } => {
                if let Some(ty) = ty {
                    self.type_expr(ty);
                }
                // In `let x = x()`, the second `x` isn't the new variable yet.
                self.expr(value);
                self.add_local(name);
            }
            StmtKind::Assign { target, value, .. } => {
                self.expr(target);
                self.expr(value);
            }
            StmtKind::Return(Some(e)) | StmtKind::Fail(e) | StmtKind::Expr { expr: e, .. } => self.expr(e),
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
            StmtKind::While { cond, body } => {
                self.expr(cond);
                self.block(body);
            }
            StmtKind::For {
                binding,
                value,
                iter,
                body,
            } => {
                self.expr(iter);
                let locals: Vec<Ident> = std::iter::once(&*binding).chain(value.as_ref()).cloned().collect();
                self.block_with(body, &locals);
            }
        }
    }

    fn expr(&mut self, expr: &mut Expr) {
        self.without_ref(expr, None);
        let span = expr.span;
        match &mut expr.kind {
            ExprKind::Literal(_) => {}
            ExprKind::Format(parts) => {
                for part in parts {
                    if let FormatPart::Value { expr: e, .. } = part {
                        self.expr(e);
                    }
                }
            }
            ExprKind::Ident(name) => {
                if !self.not_a_length(name, span) && !self.is_local(name) {
                    *name = self.name(name, span, Place::Value);
                }
            }
            ExprKind::Field { object, field } => {
                if let Some(full) = self.item_of_module(object, field, Place::Value) {
                    expr.kind = ExprKind::Ident(full);
                    return;
                }
                // `int.max` belongs to the type, also in a module with a function `int`.
                let is_type = matches!(&object.kind, ExprKind::Ident(name) if is_builtin_type(name) && !self.is_local(name));
                if !is_type {
                    self.expr(object);
                }
                if let ExprKind::Ident(ty) = &object.kind
                    && self.noted.is_some()
                {
                    let ty = self.impl_for.as_ref().filter(|_| ty == SELF).unwrap_or(ty);
                    if let Some(function) = reach::with_more_than_its_type(ty, &field.name, self.is_any_type(ty)) {
                        self.note(function, span);
                    }
                }
            }
            ExprKind::Index { object, index } => {
                let brackets = self.brackets_after(object);
                self.expr(object);
                // Nothing but a call can have types after a value: `r.map[int](x)`.
                match brackets {
                    Brackets::Types => self.expr_as_type(index, false),
                    Brackets::Index | Brackets::Either => self.expr(index),
                }
            }
            ExprKind::TypeArgs { object, args } => {
                self.expr(object);
                args.iter_mut().for_each(|a| self.type_expr(a));
            }
            ExprKind::Call { callee, args } => {
                self.callee(callee);
                // The names of the arguments belong to what is called.
                for arg in args {
                    self.without_ref(&mut arg.value, Some(span));
                    self.expr(&mut arg.value);
                }
            }
            ExprKind::List(items) => items.iter_mut().for_each(|e| self.expr(e)),
            ExprKind::ArrayRepeat { value, len } => {
                self.expr(value);
                self.length(len);
            }
            ExprKind::Unary { expr: e, .. } | ExprKind::Try(e) => self.expr(e),
            ExprKind::Map(entries) => {
                for (k, v) in entries {
                    self.expr(k);
                    self.expr(v);
                }
            }
            ExprKind::Binary { left: a, right: b, .. }
            | ExprKind::ElseValue { expr: a, fallback: b } => {
                self.expr(a);
                self.expr(b);
            }
            ExprKind::Range { start, end, .. } => start.iter_mut().chain(end).for_each(|e| self.expr(e)),
            ExprKind::Cast { expr: e, ty } => {
                self.expr(e);
                self.type_expr(ty);
            }
            ExprKind::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                self.expr(cond);
                self.expr(then_expr);
                self.expr(else_expr);
            }
            ExprKind::Let { ty, value, .. } => {
                if let Some(ty) = ty {
                    self.type_expr(ty);
                }
                self.expr(value);
            }
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => {
                self.expr(cond);
                match &cond.kind {
                    ExprKind::Let { name, .. } => self.block_with(then_branch, std::slice::from_ref(name)),
                    _ => self.block(then_branch),
                }
                match else_branch.as_deref_mut() {
                    Some(ElseBranch::If(e)) => self.expr(e),
                    Some(ElseBranch::Block(b)) => self.block(b),
                    Some(ElseBranch::Named(name, b)) => self.block_with(b, std::slice::from_ref(name)),
                    None => {}
                }
            }
            ExprKind::When { scrutinee, arms } => {
                self.expr(scrutinee);
                for arm in arms {
                    let mut bindings = self.pattern(&mut arm.pattern);
                    for other in &mut arm.others {
                        for name in self.pattern(other) {
                            if bindings.iter().all(|b| b.name != name.name) {
                                bindings.push(name);
                            }
                        }
                    }
                    self.block_with(&mut arm.body, &bindings);
                }
            }
            ExprKind::ElseBlock {
                expr: e,
                binding,
                block,
            } => {
                self.expr(e);
                self.block_with(block, binding.as_slice());
            }
            ExprKind::Block(block) => self.block(block),
            ExprKind::Closure(closure) => {
                closure.params.iter_mut().filter_map(|p| p.ty.as_mut()).for_each(|ty| self.type_expr(ty));
                let params: Vec<Ident> = closure.params.iter().map(|p| p.name.clone()).collect();
                self.block_with(&mut closure.body, &params);
            }
        }
        if matches!(expr.kind, ExprKind::TypeArgs { .. }) {
            drop_brackets(expr);
        }
    }

    /// Reports a `&` before a closure, and leaves it out for the checker. `call` is the call that gets the closure.
    fn without_ref(&mut self, expr: &mut Expr, call: Option<Span>) {
        let ExprKind::Unary { op: op @ (UnaryOp::Ref | UnaryOp::RefMut), expr: inner } = &mut expr.kind else { return };
        let ExprKind::Closure(closure) = &inner.kind else { return };
        let file = &self.project.files[self.file];
        let text = |from: usize, to: usize| &file.source.src[from - file.start..to - file.start];
        let own = inner.span;
        // In `(&|x| x + 1)`, the whole starts at the parenthesis.
        let start = expr.span.start + text(expr.span.start, own.start).find('&').unwrap_or(0);
        let body = if closure.is_block { closure.body.span } else { closure.body.stmts[0].span };
        let head = text(own.start, body.start).trim_end();

        let fits = |code: &String| code.len() <= 60 && !code.contains('\n');
        let whole = call.map(|call| format!("{}{}", text(call.start, start), text(own.start, call.end)));
        let code = whole.filter(fits).or_else(|| Some(text(own.start, own.end).to_string()).filter(fits));
        let code = code.unwrap_or_else(|| format!("{head} .."));
        let sign = if *op == UnaryOp::RefMut { "&mut" } else { "&" };
        let found = Diagnostic::error(
            format!("a closure is passed without `{sign}`"),
            Span::new(start, own.start + head.len()),
        )
        .with_code("closure-ref")
        .with_help(format!("leave it out: `{code}`"));
        self.errors.push(found);
        let nothing = Expr { kind: ExprKind::Ident(REPORTED.to_string()), span: own };
        *expr = std::mem::replace(&mut **inner, nothing);
    }

    /// Goes through what is called: a function, or a value such as `handlers[0]`.
    fn callee(&mut self, callee: &mut Expr) {
        let span = callee.span;
        match &mut callee.kind {
            ExprKind::Ident(name) if !self.is_local(name) => *name = self.name(name, span, Place::Call),
            ExprKind::Index { object, index } => {
                let is_const = self.item_named(object) == Some(ItemKind::Const);
                let unknown = !is_const && matches!(&object.kind, ExprKind::Ident(name) if !self.is_local(name));
                let brackets = if unknown { Brackets::Types } else { self.brackets_after(object) };
                self.callee(object);
                match brackets {
                    Brackets::Types => self.expr_as_type(index, false),
                    Brackets::Index => self.expr(index),
                    Brackets::Either => self.expr_as_type(index, true),
                }
            }
            ExprKind::TypeArgs { object, args } => {
                self.callee(object);
                args.iter_mut().for_each(|a| self.type_expr(a));
            }
            _ => self.expr(callee),
        }
        drop_brackets(callee);
    }

    /// What can stand in brackets after `object`.
    fn brackets_after(&self, object: &Expr) -> Brackets {
        match self.item_named(object) {
            Some(ItemKind::Const) => return Brackets::Index,
            Some(_) => return Brackets::Types,
            None => {}
        }
        match &object.kind {
            // `Stack[int].map[str]`
            ExprKind::Field { object, .. } => {
                let owner = match &object.kind {
                    ExprKind::Index { object, .. } | ExprKind::TypeArgs { object, .. } => object,
                    _ => object,
                };
                match self.item_named(owner) {
                    Some(kind) if kind.is_type() => Brackets::Types,
                    _ => Brackets::Either,
                }
            }
            _ => Brackets::Index,
        }
    }

    fn is_module(&self, expr: &Expr) -> bool {
        let ExprKind::Ident(name) = &expr.kind else {
            return false;
        };
        !self.is_local(name) && matches!(self.imports.get(name), Some((Imported::Module(_), _)))
    }

    /// The kind of the item that `Client` or `http.Client` names.
    fn item_named(&self, expr: &Expr) -> Option<ItemKind> {
        match &expr.kind {
            ExprKind::Ident(name) if !self.is_local(name) => match self.imports.get(name) {
                Some((Imported::Item(_, item), _)) => Some(item.kind),
                Some(_) => None,
                None => self.items[self.module].get(name).map(|found| found.kind),
            },
            ExprKind::Field { object, field } => match &object.kind {
                ExprKind::Ident(module) if !self.is_local(module) => match self.imports.get(module) {
                    Some((Imported::Module(m), _)) => self.items[*m].get(&field.name).map(|found| found.kind),
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        }
    }

    /// The full name for `http.get`, if this is something in an imported module.
    fn item_of_module(&mut self, object: &Expr, field: &Ident, place: Place) -> Option<String> {
        match &object.kind {
            ExprKind::Ident(module) if place == Place::Type || !self.is_local(module) => {
                self.name_in(module, field, place)
            }
            _ => None,
        }
    }

    /// Goes through a type that was read as an expression: `[int]` in `Stack[[int]]`. The checker
    /// turns it into a type later.
    ///
    /// Variables only count with `or_index`, for the `i` in `r.handlers[i](x)`. That could also be a
    /// type, if `handlers` were a method.
    fn expr_as_type(&mut self, expr: &mut Expr, or_index: bool) {
        let span = expr.span;
        match &mut expr.kind {
            ExprKind::Ident(name) if or_index && self.is_local(name) => {}
            ExprKind::Ident(name) => *name = self.name(name, span, Place::Type),
            ExprKind::Field { object, .. } if or_index && self.item_named(object).is_none() && !self.is_module(object) => {
                self.expr(expr);
            }
            ExprKind::Field { object, field } => {
                if let Some(full) = self.item_of_module(object, field, Place::Type) {
                    expr.kind = ExprKind::Ident(full);
                }
            }
            ExprKind::List(items) => items.iter_mut().for_each(|e| self.expr_as_type(e, or_index)),
            ExprKind::ArrayRepeat { value, len } => {
                self.expr_as_type(value, or_index);
                self.length(len);
            }
            ExprKind::Unary { expr: e, .. } => self.expr_as_type(e, or_index),
            ExprKind::Map(entries) => {
                for (k, v) in entries {
                    self.expr_as_type(k, or_index);
                    self.expr_as_type(v, or_index);
                }
            }
            ExprKind::Index { object, index } => {
                self.expr_as_type(object, or_index);
                self.expr_as_type(index, or_index);
            }
            ExprKind::TypeArgs { object, args } => {
                self.expr_as_type(object, or_index);
                args.iter_mut().for_each(|a| self.type_expr(a));
            }
            _ => self.expr(expr),
        }
        drop_brackets(expr);
    }

    /// The full name that the constant `MAX`, or `limits.MAX` for the module `limits`, has or would have.
    fn constant(&mut self, module: Option<&Ident>, name: &Ident) -> Option<String> {
        match module {
            Some(module) if self.is_local(&module.name) => None,
            // A variant has the name of its enum in front of it, so this can only be a constant.
            Some(module) => self.name_in(&module.name, name, Place::Value),
            None => {
                let full = match self.imports.get(&name.name) {
                    Some((Imported::Item(full, _), _)) => full.clone(),
                    Some((Imported::Wrong, _)) => REPORTED.to_string(),
                    // Most arms are variants. Where nothing has this name, `name` alone finds no constant either.
                    _ if self.module == 0 => return None,
                    _ if [self.module, 0].iter().all(|&m| !self.items[m].contains_key(&name.name)) => return None,
                    _ => self.full(self.module, &name.name),
                };
                (full != name.name && !self.is_local(&name.name)).then_some(full)
            }
        }
    }

    /// Replaces the enum in a pattern such as `http.Status.Ok`, and returns the new variables.
    fn pattern(&mut self, pattern: &mut Pattern) -> Vec<Ident> {
        if let Pattern::Range { start, end, .. } = pattern {
            let mut names = self.pattern(start);
            names.append(&mut self.pattern(end));
            return names;
        }
        let Pattern::Variant {
            module,
            qualifier,
            name,
            bindings,
            constant,
            ..
        } = pattern
        else {
            return Vec::new();
        };
        if module.is_none() && bindings.is_empty() {
            *constant = self.constant(qualifier.as_ref(), name).map(String::into_boxed_str);
            if let (Some(full), Some(module)) = (constant, qualifier.as_mut()) {
                if **full == *REPORTED {
                    module.name = REPORTED.to_string();
                }
                return Vec::new();
            }
        }
        if let Some(name) = qualifier {
            name.name = match module.take() {
                Some(module) => {
                    let found = self.name_in(&module.name, name, Place::Type);
                    found.unwrap_or_else(|| self.not_a_module(&module))
                }
                None => self.name(&name.name, name.span, Place::Type),
            };
        }
        bindings.clone()
    }
}

/// Makes `Secret[int]` just `Secret` if that name is wrong, because that was reported.
fn drop_brackets(expr: &mut Expr) {
    if let ExprKind::Index { object, .. } | ExprKind::TypeArgs { object, .. } = &expr.kind
        && matches!(&object.kind, ExprKind::Ident(name) if name == REPORTED)
    {
        expr.kind = ExprKind::Ident(REPORTED.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checker::tests::programs;
    use crate::modules::tests::project_in;

    /// The mistakes that `project.check()` finds, each with its place.
    fn found(project: &Project, errors: &[Diagnostic]) -> Vec<String> {
        let place = |e: &Diagnostic| project.place(e.span.start).replace("/no-such-folder/", "");
        errors.iter().map(|e| format!("{} {}", place(e), e.message)).collect()
    }

    #[test]
    fn what_the_compiler_makes_belongs_to_the_function_around_it() {
        for made in
            ["closure 1", "closure 2 of a function", "catch 1", "task 3", "start of task 3", "closure 1 in task 1"]
        {
            assert_eq!(outermost(&format!("{made} in std/http::Server.run")), "std/http::Server.run");
            assert_eq!(outermost(&format!("{made} in main")), "main");
        }
        // This one is made for a closure, and not in it.
        let version = "std/http::Leaver.start for closure 1 in main";
        assert_eq!(outermost(version), version);
    }

    #[test]
    fn wrong_programs_in_several_files() {
        let mut all = programs(include_str!("../tests/programs/modules_refused.txt"));
        all.extend(programs(include_str!("../tests/programs/lengths_refused.txt")));
        all.extend(programs(include_str!("../tests/programs/constants_refused.txt")));
        all.extend(programs(include_str!("../tests/programs/traits_refused.txt")));
        all.extend(programs(include_str!("../tests/programs/limits_refused.txt")));
        all.extend(programs(include_str!("../tests/programs/debug_refused.txt")));
        all.extend(programs(include_str!("../tests/programs/try_refused.txt")));
        all.extend(programs(include_str!("../tests/programs/self_refused.txt")));
        all.extend(programs(include_str!("../tests/programs/c_modules_refused.txt")));
        all.extend(programs(include_str!("../tests/programs/defaults_files_refused.txt")));
        assert!(all.len() > 120);
        for (name, src, want) in all {
            let project = project_in(&src);
            let mut errors: Vec<Diagnostic> = project.errors().cloned().collect();
            if errors.is_empty() {
                errors = project.check().2;
            }
            assert_eq!(found(&project, &errors).join("\n"), want, "{name}");
        }
    }

    /// Only the text says that a file is one of the library and can use its private functions, and never its name.
    #[test]
    fn the_name_of_a_file_opens_nothing_private() {
        let main = |module: &str| format!("--- main.kr\nimport \"{module}\"\n\nfn main() {{}}\n");
        let of_program = |module: &str, file: &str, src: &str| {
            let project = project_in(&format!("{}--- {module}/{file}\n{src}\n", main(module)));
            found(&project, &project.check().2)
        };
        for (module, file) in [("net", "net.kr"), ("http", "connection.kr"), ("mine", "net.kr")] {
            let src = "import { stream_of, TcpStream } from \"std/net\"\n\npub fn steal() -> TcpStream { return stream_of(3) }";
            let want = format!("{module}/{file}:1:10 function `stream_of` is private to \"std/net\"");
            assert_eq!(of_program(module, file, src), [want]);
        }

        // Somebody can still open the files of the library themselves, and change what needs nothing private.
        for (module, needs_private) in [("http", true), ("traits", false), ("collections", false)] {
            let mistakes = |more: &str| {
                // `std/http` needs `path`, and finds it next to itself.
                let needed = ["path"].into_iter().filter(|_| module == "http");
                let files = [module].into_iter().chain(needed).flat_map(|module| {
                    stdlib::files(module).map(move |(file, src)| format!("--- {module}/{file}\n{src}{more}"))
                });
                // `project_in` takes the end of the line before each `---` away.
                let project = project_in(&(main(module) + &files.collect::<Vec<_>>().join("\n")));
                let errors: Vec<String> = project.errors().map(|e| e.message.clone()).collect();
                assert_eq!(errors, [""; 0], "{module}");
                found(&project, &project.check().2)
            };
            assert_eq!(mistakes(""), [""; 0], "{module}");
            assert_eq!(!mistakes("// changed\n").is_empty(), needs_private, "{module}");
        }
    }

    /// Nothing changes in a program that has one file.
    #[test]
    fn one_file_stays_as_it_is() {
        let files = [
            include_str!("../tests/programs/methods_run.txt"),
            include_str!("../tests/programs/generics_run.txt"),
            include_str!("../tests/programs/methods_refused.txt"),
            include_str!("../tests/programs/generics_refused.txt"),
        ];
        for (name, src, _) in files.into_iter().flat_map(programs) {
            let project = project_in(&format!("--- main.kr\n{src}"));
            assert_eq!(join(&project), (project.files[0].program.clone(), vec![]), "{name}");
        }
    }

    /// The editor checks types after a wrong import too. What came from it is left alone.
    #[test]
    fn a_wrong_import_has_no_consequences() {
        let project = project_in(
            "--- main.kr
import \"nope\"
import { A, B, get } from \"nope/x\"
import C from \"there\"
struct S { a: A, b: nope.B? }
fn f(a: A, b: &nope.B, c: [C]) -> nope.L[B] {
    nope.go(a)
    let x = A(1)
    let y = A.new().z
    let w = nope.S.One
    get(x)
    when x { B.One { print(1) } nope.E.Two { } _ {} }
    let s = S(a: A(2), b: none)
    let z: int = \"wrong\"
    let k = [A(1), none, nope.L[int](none)]
    let m = B[int, str].new([none])
    print(nope.M[A, nope.B](), nope.M[A], k[0], B[[int]](1))
    return nope.L[int].new()
}
fn main() {}
--- there.kr
",
        );
        assert_eq!(project.errors().count(), 2);
        let errors = project.check().2;
        assert_eq!(
            found(&project, &errors),
            [
                "main.kr:3:8 \"there\" has nothing called `C`",
                "main.kr:13:18 type mismatch: expected `int`, found `&str`"
            ]
        );
    }

    #[test]
    fn modules_in_names() {
        assert_eq!(module_of("net/http::Client.get"), "net/http");
        assert_eq!(module_of("Stack[net/http::Client]"), "");
        assert_eq!(module_of("a::Stack[b::X].push"), "a");
        assert_eq!(without_modules("[a::B: &net/http::C[a::D]?]"), "[B: &C[D]?]");
        let keep = |_: &str, _: &str| None;
        assert_eq!(shown_names("a::b and c::", keep), "a::b and c::");
    }

    /// What `kraken check` writes for the only mistake in a program.
    fn shown(program: &str) -> String {
        let project = project_in(program);
        let errors = project.check().2;
        assert_eq!(errors.len(), 1, "{errors:?}");
        project.render(&errors[0]).replace("/no-such-folder/", "")
    }

    /// `int` and `i64` are one type. A message says what stands at the places that it shows, or else what the file says.
    #[test]
    fn numbers_have_the_name_from_the_program() {
        let first = |code: &str| shown(&format!("--- main.kr\n{code}")).lines().next().unwrap().to_string();
        for (code, wanted) in [
            ("fn main() { let a: int = true; print(a) }", "expected `int`, found `bool`"),
            ("fn main() { let a: i64 = 1; let b: bool = a; print(b) }", "expected `bool`, found `i64`"),
            // Nothing says a name.
            ("fn main() { let a: bool = 1; print(a) }", "expected `bool`, found `int`"),
            ("fn main() { let a: bool = 1.5; print(a) }", "expected `bool`, found `float`"),
            // The place that is marked counts more than the rest.
            ("fn f(a: int) { print(a) }\nfn g(a: i64) { f(a); g(true) }\nfn main() { g(1) }", "expected `i64`, found `bool`"),
            ("fn g(a: i64) { print(a) }\nfn f(a: int) { g(a); f(true) }\nfn main() { f(1) }", "expected `int`, found `bool`"),
            ("fn main() { let a: i32 = 1; let b: [i32] = [a]; let c: [int] = b; print(c) }", "expected `[int]`, found `[i32]`"),
        ] {
            assert_eq!(first(code), format!("error: type mismatch: {wanted}"), "{code}");
        }
        // A name with it inside stays as it is.
        let found = first("fn as_i64() {}\nfn main() { as_i64(1) }");
        assert_eq!(found, "error: `as_i64` takes 0 arguments, found 1");
    }

    #[test]
    fn a_wrong_name_shows_what_was_meant() {
        let private = "--- main.kr
import \"net/http\"

fn main() {
    http.build_headers()
}
--- net/http/client.kr
fn build_headers() -> &str {
    return \"Accept: */*\"
}
";
        assert_eq!(
            shown(private),
            "error: function `build_headers` is private to \"net/http\"
 --> main.kr:4:10
  |
4 |     http.build_headers()
  |          ^^^^^^^^^^^^^ private function
  |
 ::: net/http/client.kr:1:4
  |
1 | fn build_headers() -> &str {
  |    ------------- defined here without `pub`
  = help: make it public in \"net/http\" with `pub fn build_headers`"
        );
        let misspelled = "--- main.kr
import { Cleint } from \"web\"
fn main() {}
--- web.kr
struct Clint {}
pub struct Client {}
";
        assert_eq!(
            shown(misspelled),
            "error: \"web\" has nothing called `Cleint`
 --> main.kr:1:10
  |
1 | import { Cleint } from \"web\"
  |          ^^^^^^
  |
 ::: web.kr:2:12
  |
2 | pub struct Client {}
  |            ------ defined here
  = help: did you mean `Client`?"
        );
    }

    /// Every label and help of the mistakes in a program, with the place of each label.
    fn labels_and_help(program: &str) -> String {
        let project = project_in(program);
        let mut lines = Vec::new();
        for error in project.check().2 {
            let place = |span: Span| project.place(span.start).replace("/no-such-folder/", "");
            lines.push(format!("{} {}", place(error.span), error.message));
            lines.extend(error.labels.iter().map(|l| format!("  {} {}", place(l.span), l.message)));
            lines.extend(error.help.iter().map(|help| format!("  help: {help}")));
            assert!(error.notes.is_empty(), "{error:?}");
        }
        lines.join("\n")
    }

    #[test]
    fn clashing_names_show_the_first_one() {
        let program = "--- main.kr
import x from \"a\"
import x from \"b\"
import own from \"a\"
import own as print from \"a\"
import { missing, nope as str } from \"a\"
import missing from \"b\"
fn own() {}
fn f[x](t: int) {}
fn main() {}
--- a.kr
pub fn x() {}
pub fn own() {}
--- b.kr
pub fn x() {}
";
        // The names that aren't there say nothing about a clash, because `as` wouldn't help.
        assert_eq!(
            labels_and_help(program),
            "main.kr:2:8 `x` is already imported in this file
  main.kr:1:8 first imported here
  help: give the import another name with `as`
main.kr:3:8 this module already has a function called `own`
  main.kr:7:4 already defined here
  help: give the import another name with `as`
main.kr:4:15 `print` is built in, so an import cannot use that name
  help: give the import another name with `as`
main.kr:5:10 \"a\" has nothing called `missing`
main.kr:5:19 \"a\" has nothing called `nope`
main.kr:6:8 \"b\" has nothing called `missing`
main.kr:8:6 type parameter `x` has the same name as an import
  main.kr:1:8 imported here"
        );
    }

    #[test]
    fn the_same_import_twice_is_removed() {
        let program = "--- main.kr
import \"a\"
import \"a\"
import { x, x } from \"a\"
import x from \"a\"
import x as y from \"a\"
import z as y from \"a\"
import \"b\" as a
fn main() {}
--- a.kr
pub fn x() {}
pub fn z() {}
--- b.kr
pub fn x() {}
";
        let twice = |place: &str, name: &str, first: &str, help: &str| {
            format!("main.kr:{place} `{name}` is already imported in this file\n  main.kr:{first} first imported here\n  help: {help}")
        };
        let (same, other) = ("remove the duplicate import", "give the import another name with `as`");
        let expected = [
            twice("2:8", "a", "1:8", same),
            twice("3:13", "x", "3:10", same),
            twice("4:8", "x", "3:10", same),
            twice("6:13", "y", "5:13", other),
            twice("7:15", "a", "1:8", other),
        ];
        assert_eq!(labels_and_help(program), expected.join("\n"));
    }

    #[test]
    fn names_of_the_wrong_kind_show_what_they_are() {
        let program = "--- main.kr
import \"net/http\"
import { go, Client } from \"net/http\"
struct Own { x: int }
fn f(a: go, b: http.go, c: http) {}
fn g(a: Client.X, b: Own.X) {}
fn main() {
    http()
    print(http)
}
--- net/http/a.kr
pub fn go() {}
struct Hidden { x: int }
pub struct Client { pub inner: Hidden }
";
        assert_eq!(
            labels_and_help(program),
            "main.kr:4:9 `go` is a function, not a type
  net/http/a.kr:1:8 defined here
main.kr:4:21 `http.go` is a function, not a type
  net/http/a.kr:1:8 defined here
main.kr:4:28 `http` is a module, not a type
  main.kr:1:8 imported here
  help: use `http.<name>` to access something inside it
main.kr:5:9 `Client` is a struct, not a module
  main.kr:2:14 imported here
  help: to use other items from \"net/http\", write `import \"net/http\"`
main.kr:5:22 `Own` is a struct, not a module
  main.kr:3:8 defined here
main.kr:7:5 `http` is a module and cannot be called
  main.kr:1:8 imported here
  help: use `http.<name>` to access something inside it
main.kr:8:11 `http` is a module, not a value
  main.kr:1:8 imported here
  help: use `http.<name>` to access something inside it
net/http/a.kr:3:32 `Client.inner` is `pub`, but the struct `Hidden` in it is private
  net/http/a.kr:3:32 private struct
  net/http/a.kr:2:8 defined here without `pub`
  help: make `Hidden` public with `pub struct Hidden`, or remove `pub` from `Client.inner`"
        );
    }

    /// An import is only suggested if it is the only one with that name, and if it would work.
    #[test]
    fn a_missing_import_is_suggested() {
        let program = "--- main.kr
import \"a\"
import \"net/socket\" as wire
fn f(x: wrie.X, y: http.X, z: twice.X, w: htp.X, v: socket.X) {}
fn main() {}
--- a.kr
import \"net/http\"
import \"one/twice\"
import \"two/twice\" as other
--- net/http/x.kr
fn f(x: a.X) {}
--- net/socket/x.kr
--- one/twice/x.kr
--- two/twice/x.kr
";
        assert_eq!(
            labels_and_help(program),
            "main.kr:3:9 cannot find import `wrie` in this file
  main.kr:2:24 imported here
  help: did you mean `wire`?
main.kr:3:20 cannot find import `http` in this file
  help: add `import \"net/http\"` at the top of this file
main.kr:3:31 cannot find import `twice` in this file
main.kr:3:43 cannot find import `htp` in this file
main.kr:3:53 cannot find import `socket` in this file
net/http/x.kr:1:9 cannot find import `a` in this file"
        );
    }

    /// `::` can't be written in a program, so it is never in anything that is shown.
    #[test]
    fn every_part_of_a_mistake_has_short_names() {
        let project = project_in(
            "--- main.kr
import \"a/b\"
fn main() {}
--- a/b/c.kr
pub struct Client {}
",
        );
        let text = "`a/b::Client`";
        let shown_at = |start: usize| {
            let mut diagnostic = Diagnostic::error(text, Span::new(start, start))
                .with_note(text)
                .with_help(text)
                .with_primary_label(text)
                .with_label(Span::new(0, 1), text);
            show(&project, &mut diagnostic);
            let labels = diagnostic.labels.into_iter().map(|label| label.message);
            let mut texts = vec![diagnostic.message];
            texts.extend(diagnostic.notes.into_iter().chain(diagnostic.help).chain(labels));
            texts
        };
        assert_eq!(shown_at(0), ["`a/b.Client`"; 5]);
        assert_eq!(shown_at(project.files[1].start), ["`Client`"; 5]);
    }

    /// Every file of a module sees the same items, but has its own imports.
    #[test]
    fn imports_count_for_one_file() {
        let project = project_in(
            "--- main.kr
import \"a\"
fn main() { a.f() }
--- a/x.kr
import \"b\"
pub fn f() { b.g(); h() }
--- a/y.kr
fn h() { b.g() }
--- b.kr
pub fn g() {}
",
        );
        assert_eq!(found(&project, &project.check().2), ["a/y.kr:1:10 cannot find variable `b`"]);
    }

    #[test]
    fn mistakes_with_the_built_in_replace_show_its_name() {
        let project = project_in(
            "--- main.kr
import \"other\"
fn replace(a: int) -> int { return a }
fn main() { other.change() }
--- other.kr
pub fn change() {
    let mut n = 1
    let f = replace
    replace[int](&mut n, 2)
}
",
        );
        let expected = [
            "other.kr:3:13 `replace` is built in, so it can only be called",
            "other.kr:4:5 `replace` is not generic and takes no type arguments",
        ];
        assert_eq!(found(&project, &project.check().2), expected);
    }

    #[test]
    fn assert_can_be_shadowed_per_module_without_breaking_builtin() {
        // Imported `assert` shadows built-in in `main.kr`, while `other.kr` still uses built-in `assert`.
        let imported = project_in(
            "--- main.kr
import { assert } from \"helper\"
import \"other\"
fn main() {
    let n: int = assert(41)
    other.check(n == 42)
}
--- helper.kr
pub fn assert(x: int) -> int { return x + 1 }
--- other.kr
pub fn check(ok: bool) { assert(ok, \"bad\") }
",
        );
        assert_eq!(found(&imported, &imported.check().2), [""; 0]);

        // Root module defines `fn assert`, while another module still calls built-in `assert`.
        let root_shadow = project_in(
            "--- main.kr
import \"other\"
fn assert(x: int) -> int { return x * 2 }
fn main() {
    let n: int = assert(21)
    other.check(n == 42)
}
--- other.kr
pub fn check(ok: bool) { assert(ok) }
",
        );
        assert_eq!(found(&root_shadow, &root_shadow.check().2), [""; 0]);
    }

    /// `random.int`, `random.float` and `random.bool` are called like types.
    #[test]
    fn a_function_can_be_called_like_a_built_in_type() {
        let apart = [
            // Next to a function of the program, and next to one of another module.
            "--- main.kr
import \"std/random\"
import \"read\"
fn int(text: &str) -> int { return text.parse_int() else 0 }
fn main() { print(int(\"5\"), random.int(2, 2), read.bool(\"yes\"), random.bool()) }
--- read.kr
pub fn bool(text: &str) -> bool { return text == \"yes\" }
",
            // The program has a `random` of its own.
            "--- main.kr
import \"random\"
import \"std/random\" as chance
fn main() { print(random.int(\"6\"), chance.int(2, 2)) }
--- random.kr
pub fn int(text: &str) -> int { return int.max }
",
        ];
        for src in apart {
            let project = project_in(src);
            assert_eq!(found(&project, &project.check().2), [""; 0], "{src}");
        }
        let elsewhere = project_in(
            "--- main.kr
import \"game\"
fn bool() -> int { return 1 }
fn main() { print(int(3, 3), float(), bool(), game.dice()) }
--- game.kr
import \"std/random\"
pub fn dice() -> int { return random.int(1, 1) + bool() }
",
        );
        let expected = [
            "main.kr:3:19 cannot find function `int`",
            "main.kr:3:30 cannot find function `float`",
            "game.kr:2:50 cannot find function `bool`",
        ];
        assert_eq!(found(&elsewhere, &elsewhere.check().2), expected);
    }
}
