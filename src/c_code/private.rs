//! Gives the C code of each library names of its own. All object files of a program share their names, so if two libraries
//! both have a copy of `stb_image.h`, one of them would call the functions of the other. Nobody would notice that.
//!
//! So everything that the C files of a library have for others gets another name in their object files, and in those of the
//! small functions that call them. The C files of the program itself keep their names, because a C library can want to
//! find something in them.
//!
//! One thing stays as in C: a library can offer a default with `__attribute__((weak))`, and a program replaces it with a
//! function or a variable of the same name. So such a name stays as it is in a library if the C files of the program have it.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use super::{About, Temporary};
use crate::cache;
use crate::diagnostics::Failure;
use crate::objects::{self, Binary};
use crate::sha256::Sha256;

/// The project itself, or one of its libraries.
pub struct Part<'a> {
    /// None for the project.
    pub library: Option<&'a crate::libraries::Library>,
    /// The object of each of its C files, with what a message calls that file.
    pub sources: Vec<(&'a PathBuf, &'a str)>,
    /// The objects with the small functions that call C for its Kraken files.
    pub small: Vec<&'a PathBuf>,
    /// The C functions that the program calls by their own names for it.
    pub called: HashSet<String>,
}

/// The same part, after its C code has names of its own.
#[derive(Debug, Default)]
pub struct Separated {
    pub sources: Vec<PathBuf>,
    pub small: Vec<PathBuf>,
    /// What had to get another name, as its author wrote it. Nothing for the project.
    pub names: HashSet<String>,
}

/// How clang starts the names of what it makes for blocks and protocols in Objective-C. Every file has its own copy, and
/// they are all the same.
const SAME_IN_ALL: [&str; 4] = ["__block_descriptor_", "__copy_helper_block_", "__destroy_helper_block_", "_OBJC_"];

/// How the names for classes start. The system finds a class by its name in a text, so another name here wouldn't help.
const CLASS: &str = "OBJC_CLASS_$_";
const OF_CLASSES: &str = "OBJC_";

/// The name for the linker: `kr_c.colors.colors.open_image`.
pub fn private_name(library: &str, name: &str) -> String {
    format!("kr_c.{}.{name}", library.replace("/0", ".").replace('/', "."))
}

fn unreadable(object: &Path) -> Failure {
    Failure::new("c-names", format!("the object file `{}` can't be read", object.display()))
}

fn read(object: &Path) -> Result<Binary, Failure> {
    fs::read(object).ok().and_then(Binary::read).ok_or_else(|| unreadable(object))
}

/// What the C files of a part have and need.
#[derive(Default)]
struct Found {
    given: HashSet<String>,
    /// What is more than a default in one of its files.
    strong: HashSet<String>,
    needs: HashSet<String>,
}

/// Gives each library its own names. A mistake is what can't be solved like that.
pub fn separate(parts: &[Part]) -> Result<Vec<Separated>, Failure> {
    let as_it_is = |part: &Part| Separated {
        sources: part.sources.iter().map(|(object, _)| object.to_path_buf()).collect(),
        small: part.small.iter().map(|object| object.to_path_buf()).collect(),
        names: HashSet::new(),
    };
    if parts.iter().all(|part| part.library.is_none() || part.sources.is_empty()) {
        return Ok(parts.iter().map(as_it_is).collect());
    }
    let mut classes: HashMap<String, (usize, &str)> = HashMap::new();
    let mut of_program: HashMap<String, &str> = HashMap::new();
    let mut all_found = Vec::new();
    for (at, part) in parts.iter().enumerate() {
        let mut found = Found { needs: part.called.clone(), ..Found::default() };
        for (object, file) in &part.sources {
            let object = read(object)?;
            found.needs.extend(object.needed().into_iter().map(str::to_string));
            let defaults = object.defaults();
            for name in object.given() {
                if let Some(class) = name.strip_prefix(CLASS) {
                    // The linker says it if both are in the same part.
                    let before = classes.insert(class.to_string(), (at, file)).filter(|(other, _)| *other != at);
                    if let Some((other, before)) = before {
                        let [before, file] = [(other, before), (at, *file)].map(|(at, file)| in_part(&parts[at], file));
                        let message = format!("the Objective-C class `{class}` is there twice: in {before} and in {file}");
                        let help = "macOS finds a class by its name, so a program can only have one with this name. One of the two needs another name";
                        return Err(Failure::new("c-names", message).with_help(help));
                    }
                }
                if part.library.is_none() {
                    of_program.insert(name.to_string(), file);
                } else if !name.starts_with(OF_CLASSES) && !SAME_IN_ALL.iter().any(|start| name.starts_with(start)) {
                    found.given.insert(name.to_string());
                    if !defaults.contains(name) {
                        found.strong.insert(name.to_string());
                    }
                }
            }
        }
        for object in &part.small {
            found.needs.extend(read(object)?.needed().into_iter().map(str::to_string));
        }
        found.needs.retain(|name| !found.given.contains(name));
        all_found.push(found);
    }
    let mut all = Vec::new();
    let mut needed = Vec::new();
    for (part, Found { given, strong, needs }) in parts.iter().zip(all_found) {
        // Now all names of the program are known.
        let (replaced, names): (HashSet<String>, HashSet<String>) =
            given.into_iter().partition(|name| !strong.contains(name) && of_program.contains_key(name));
        needed.push(needs);
        all.push(match part.library {
            Some(library) if !names.is_empty() => rename(&library.path, part, names, &BTreeSet::from_iter(replaced))?,
            _ => as_it_is(part),
        });
    }
    // It wants the one of a C library. Nothing says that the program has the same.
    let wrong = parts.iter().zip(&needed).filter_map(|(part, needs)| Some((part.library?, needs)));
    let wrong = wrong.flat_map(|(library, needs)| needs.iter().filter_map(|name| Some((name, &library.name, of_program.get(name)?))));
    if let Some((name, library, file)) = wrong.min() {
        let message = format!("the C code of the library `{library}` needs `{name}`, and would get the one in {file} of this program");
        let help = "give it another name in the C file of this program, or write `static` in front of it";
        return Err(Failure::new("c-names", message).with_help(help));
    }
    Ok(all)
}

/// The file with a name: `c/names.c` of the library `colors`.
fn in_part(part: &Part, file: &str) -> String {
    if part.library.is_some() { file.to_string() } else { format!("{file} of this program") }
}

/// Makes the objects of a library with the new names, or finds them in the cache. What the program replaces keeps its name.
fn rename(library: &str, part: &Part, names: HashSet<String>, replaced: &BTreeSet<String>) -> Result<Separated, Failure> {
    let objects: Vec<&PathBuf> = part.sources.iter().map(|(object, _)| *object).chain(part.small.iter().copied()).collect();
    let mut key = Sha256::new();
    // The number is for the form of the names.
    for text in ["1", library] {
        key.update(text.as_bytes());
        key.update(b"\0");
    }
    // The same library can be in another program, which replaces something else.
    for name in replaced {
        key.update(name.as_bytes());
        key.update(b"\0");
    }
    for object in &objects {
        // The name alone isn't enough: one that is only for a single build can come again with something else in it.
        let about = object.to_str().and_then(About::new).ok_or_else(|| unreadable(object))?;
        key.update(format!("{}\0{}\0", object.display(), about.text).as_bytes());
    }
    let start = cache::folder().map_err(|why| Failure::new("c-names", why))?.join(format!("c-{}", key.hex_digest()));
    let new_name = |name: &str| names.contains(name).then(|| private_name(library, name));
    let mut made = Vec::new();
    for (i, object) in objects.iter().enumerate() {
        let path = PathBuf::from(format!("{}-{i}.o", start.display()));
        if !cache::has(&path) {
            let data = fs::read(object).ok().and_then(|data| objects::renamed(data, new_name)).ok_or_else(|| unreadable(object))?;
            let written = Temporary::with_end("o").and_then(|new| {
                fs::write(&new.0, data).and_then(|()| fs::rename(&new.0, &path)).map_err(|err| super::not_written(&path, &err))
            });
            written.map_err(|why| Failure::new("c-names", why))?;
            cache::wrote(&path);
        }
        made.push(path);
    }
    let small = made.split_off(part.sources.len());
    Ok(Separated { sources: made, small, names })
}
