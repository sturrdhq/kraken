//! Finds names of C that the linker would mix up. All object files of a program share their names. So if two libraries have
//! a function `open_image`, one of them could call the one of the other, and nobody would notice it.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::diagnostics::Failure;
use crate::objects::Binary;

/// The project itself, or one of its libraries.
pub struct Part<'a> {
    /// The name of the library. None for the project.
    library: Option<String>,
    /// The object of each of its C files, with what a message calls that file.
    sources: Vec<(&'a PathBuf, &'a str)>,
    /// The objects with the small functions that call C for its Kraken files.
    small: Vec<&'a PathBuf>,
    /// The C functions that the program calls by their own names for it.
    called: HashSet<String>,
}

/// What the C files of the libraries have for others: each name with its library and the file.
#[derive(Debug, Default)]
pub struct Given(HashMap<String, (String, String)>);

/// A C file: the number of its part, and what a message calls it.
type File<'a> = (usize, &'a str);

/// How clang starts the names of what it makes for blocks and protocols in Objective-C. Every file has its own copy, and
/// they are all the same. Each class has a second name too, which would only count it twice.
const NOT_COMPARED: [&str; 5] = ["__block_descriptor_", "__copy_helper_block_", "__destroy_helper_block_", "_OBJC_", "OBJC_METACLASS_$_"];

/// How the error starts if it is about Kraken itself.
const BY_KRAKEN: &str = "Kraken itself needs ";

impl<'a> Part<'a> {
    pub fn new(
        library: Option<String>,
        sources: impl Iterator<Item = (&'a PathBuf, &'a str)>,
        small: impl Iterator<Item = &'a PathBuf>,
        called: impl Iterator<Item = String>,
    ) -> Self {
        Part { library, sources: sources.collect(), small: small.collect(), called: called.collect() }
    }

    /// `the library `colors``, or `this program`.
    fn shown(&self) -> String {
        self.library.as_ref().map_or("this program".to_string(), |library| format!("the library `{library}`"))
    }
}

/// An object that can't be read would only hide a mistake, so this is an error.
fn read(object: &Path) -> Result<Binary, String> {
    let binary = fs::read(object).ok().and_then(Binary::read);
    binary.ok_or_else(|| format!("the object file `{}` can't be read", object.display()))
}

/// Compares the names of all parts. This is only about libraries: a project knows its own C files.
pub fn compare(parts: &[Part]) -> Result<Given, Failure> {
    if parts.iter().all(|part| part.library.is_none() || part.sources.is_empty()) {
        return Ok(Given::default());
    }
    let unreadable = |why: String| Failure::new("c-names", why);
    // Each name with the file that has it.
    let mut given: HashMap<String, File> = HashMap::new();
    let mut twice: Vec<(String, [File; 2])> = Vec::new();
    let mut needed: Vec<HashSet<String>> = Vec::new();
    for (at, part) in parts.iter().enumerate() {
        let mut needs = part.called.clone();
        for (object, file) in &part.sources {
            let object = read(object).map_err(unreadable)?;
            needs.extend(object.needed().into_iter().map(str::to_string));
            for name in object.given().into_iter().filter(|name| !NOT_COMPARED.iter().any(|start| name.starts_with(start))) {
                match given.get(name) {
                    // The linker says this, because its author sees it without any other library.
                    Some((other, _)) if *other == at => {}
                    Some(other) => twice.push((name.to_string(), [*other, (at, file)])),
                    None => _ = given.insert(name.to_string(), (at, file)),
                }
            }
        }
        for object in &part.small {
            needs.extend(read(object).map_err(unreadable)?.needed().into_iter().map(str::to_string));
        }
        needed.push(needs);
    }
    twice.sort();
    if let Some((name, files @ [first, second])) = twice.first() {
        let more = match twice.iter().filter(|(_, others)| others.map(|(at, _)| at) == files.map(|(at, _)| at)).count() {
            1 => String::new(),
            all => format!(". These two have {all} such names"),
        };
        let message = format!("{} is there twice: in {} and in {}{more}", shown_name(name, "the C name "), in_part(parts, first), in_part(parts, second));
        let help = match (&parts[first.0].library, &parts[second.0].library) {
            (Some(first), Some(second)) => format!("a program can't have both yet. Use only one of `{first}` and `{second}`, or ask their authors for other names in the C code"),
            _ => "give it another name in the C file of this program, or write `static` in front of it".to_string(),
        };
        return Err(Failure::new("c-names", message).with_help(help));
    }
    let mut wrong: Vec<(&String, usize, File)> = Vec::new();
    for (at, needs) in needed.iter().enumerate() {
        wrong.extend(needs.iter().filter_map(|name| Some((name, at, *given.get(name).filter(|(owner, _)| *owner != at)?))));
    }
    wrong.sort();
    if let Some((name, by, owner)) = wrong.first() {
        let message = format!("the C code of {} needs {}, and would get the one in {}", parts[*by].shown(), shown_name(name, ""), in_part(parts, owner));
        let help = "only the C code of one library or program can share a name. If it comes from a C library, name that in `link` in `[c]`. \
                    Otherwise one of the two needs another name";
        return Err(Failure::new("c-names", message).with_help(help));
    }
    let of_libraries = given.into_iter().filter_map(|(name, (at, file))| Some((name, (parts[at].library.clone()?, file.to_string()))));
    // The program calls these on purpose.
    let called: HashSet<&String> = parts.iter().flat_map(|part| &part.called).collect();
    // There is a better message for a second `main`, see `CParts::explain_main`.
    Ok(Given(of_libraries.filter(|(name, _)| !called.contains(name) && name != "main").collect()))
}

/// A name as its author wrote it: `open_image`, or ``the Objective-C class `Window` ``.
fn shown_name(name: &str, kind: &str) -> String {
    match name.strip_prefix("OBJC_CLASS_$_") {
        Some(class) => format!("the Objective-C class `{class}`"),
        None => format!("{kind}`{name}`"),
    }
}

/// The file with a name: `c/names.c` of the library `colors`.
fn in_part(parts: &[Part], (at, file): &File) -> String {
    if parts[*at].library.is_some() { file.to_string() } else { format!("{file} of this program") }
}

impl Given {
    /// Whether an object of the program itself, without its C code, needs one of these names.
    pub fn compare_with(&self, objects: &[&Path]) -> Result<(), String> {
        if self.0.is_empty() {
            return Ok(());
        }
        let mut wrong: Vec<(String, &String)> = Vec::new();
        for object in objects {
            let object = read(object)?;
            let names = object.needed().into_iter().chain(object.given());
            wrong.extend(names.filter_map(|name| Some((name.to_string(), &self.0.get(name)?.1))));
        }
        wrong.sort();
        match wrong.first() {
            Some((name, file)) => Err(format!("{BY_KRAKEN}`{name}`, and would get the one in {file}")),
            None => Ok(()),
        }
    }
}

/// The error for a message of `compare_with`.
pub fn explain(message: &str) -> Option<Failure> {
    let help = "this name belongs to the system or to Kraken. In the C file, give it another name or write `static` in front of it";
    message.starts_with(BY_KRAKEN).then(|| Failure::new("c-names", message).with_help(help))
}
