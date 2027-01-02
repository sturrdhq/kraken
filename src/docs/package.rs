//! `kraken docs --json`: everything about a library that its page on the website shows, with the public names of its
//! modules. Nothing of the library runs here, and no C file is built.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use super::libraries::{Text, private_values, whole};
use crate::ast::{self, FnDecl, Item, Program};
use crate::diagnostics::why_unreadable;
use crate::json::Json;
use crate::libraries;
use crate::lsp::comment_at_the_start;
use crate::manifest::{self, From, Manifest, Problem, SOURCES};
use crate::modules::{self, LoadedFile, Module, Project, Unsaved};
use crate::names::{self, Named};
use crate::reach;
use crate::releases::{self, Pack, Unpacked};
use crate::span::{Diagnostic, Span};
use crate::store::NewFolder;
use crate::versions::{Address, Version};

/// A new key can come at any time. This only changes if an old one gets another meaning.
const FORM: usize = 1;
/// The website takes no longer answer.
const LONGEST: usize = 1_000_000;

/// What is not in the files with the code.
#[derive(Default)]
struct Around {
    /// Nothing for a folder.
    address: Option<String>,
    commit: Option<String>,
    checksum: Option<String>,
    readme: String,
    license_text: String,
    left_out: Vec<String>,
    needs: Vec<(Address, Version)>,
}

/// The library in this folder. `manifest` is its `kraken.toml`, and its files were checked.
pub fn in_folder(manifest: &Manifest) -> Result<String, Problem> {
    let toml = manifest.root.join(manifest::FILE);
    let wrong = |why: String| libraries::problem("library-files", &toml, why);
    if manifest.entry.is_some() {
        return Err(wrong(format!("`{}` is a program, and only a library has public names for others", manifest.name)));
    }
    let first = libraries::first_file(manifest).ok_or_else(|| wrong(format!("the library `{}` has no code in `{SOURCES}`", manifest.name)))?;
    let project = modules::load_with_libraries(&first, &Unsaved::new());
    let mut project = project.map_err(|err| wrong(format!("could not read `{}`: {}", first.display(), why_unreadable(&err))))?;
    if let Some(problem) = project.library_problem.take() {
        return Err(*problem);
    }
    let text = |path: PathBuf| fs::read(path).map(|text| String::from_utf8_lossy(&text).into_owned()).unwrap_or_default();
    let mut top: Vec<String> = fs::read_dir(manifest::here(&manifest.root)).into_iter().flatten().flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
    top.sort();
    let licenses = top.iter().filter(|name| is_license(name)).map(|name| text(manifest.root.join(name)));
    let readme = top.iter().find(|name| name.eq_ignore_ascii_case("README.md"));
    let readme = readme.map(|name| text(manifest.root.join(name))).unwrap_or_default();
    let around = Around { readme, license_text: joined(licenses), ..Around::default() };
    let (program, items) = checked(&mut project)?;
    Library { project: &project, manifest, at: None, addresses: &HashMap::new(), program: &program, items: &items }.json(&around)
}

/// The first library in a file with packs. Each starts with a line that says what it is:
/// `github.com/ada/colors 1.2.3 7ce055894717dd1b012b79dac26d80aaafc49f7f 2285`, where the last number is its length.
pub fn in_packs(file: &str) -> Result<String, Problem> {
    let wrong = |why: String| libraries::problem("library-files", Path::new(file), why);
    let data = fs::read(file).map_err(|err| wrong(format!("could not read `{file}`: {}", why_unreadable(&err))))?;
    let packs = packs(&data).map_err(|why| wrong(format!("`{file}` can't be read: {why}")))?;
    let folder = NewFolder(std::env::temp_dir().join(format!("kraken-packs-{}", std::process::id())));
    fs::create_dir(&folder.0).map_err(|err| wrong(format!("could not make a folder for it: {}", why_unreadable(&err))))?;
    let Unpacked { manifest, commit, checksum, readme, files, left_out, libraries, addresses, needs } = releases::from_packs(&packs, &folder.0)?;
    let licenses = files.iter().filter(|(path, _)| is_license(path)).map(|(_, text)| String::from_utf8_lossy(text).into_owned());
    let license_text = joined(licenses);
    let (first, version) = (&packs[0].address, &packs[0].version);
    let is_first = |library: &libraries::Library| library.release == Some((first.key(), version.clone()));
    let Some(at) = libraries.iter().position(is_first) else {
        return Err(wrong(format!("{first} {version} needs a library that needs a newer version of {first}")));
    };
    let mut project = modules::load_libraries(libraries);
    // Without all libraries, almost everything could be a mistake.
    let (program, items) = match needs.is_empty() {
        true => checked(&mut project)?,
        false => {
            let (program, items, _) = names::join_with_names(&project, false);
            (program, items)
        }
    };
    let around = Around { address: Some(first.to_string()), commit: Some(commit), checksum, readme, license_text, left_out, needs };
    Library { project: &project, manifest: &manifest, at: Some(at), addresses: &addresses, program: &program, items: &items }.json(&around)
}

fn packs(data: &[u8]) -> Result<Vec<Pack<'_>>, String> {
    let (mut found, mut rest) = (Vec::new(), data);
    while !rest.is_empty() {
        let end = rest.iter().position(|&b| b == b'\n').ok_or("the line before a pack has no end")?;
        let line = std::str::from_utf8(&rest[..end]).map_err(|_| "the line before a pack is no text")?;
        let wrong = || format!("the line `{}` before a pack is wrong", line.escape_debug());
        let &[address, version, tag, length] = &line.split(' ').collect::<Vec<_>>()[..] else { return Err(wrong()) };
        let (address, version) = (Address::parse(address)?, Version::parse(version).ok_or_else(wrong)?);
        let length: usize = length.parse().map_err(|_| wrong())?;
        let pack = rest[end + 1..].get(..length).filter(|_| crate::git::is_commit(tag)).ok_or_else(wrong)?;
        found.push(Pack { address, version, tag, pack });
        rest = &rest[end + 1 + length..];
    }
    if found.is_empty() { Err("it has no pack".to_string()) } else { Ok(found) }
}

fn is_license(path: &str) -> bool {
    ["LICENSE", "COPYING"].iter().any(|start| path.starts_with(start))
}

/// Some libraries have two licenses, and everybody can choose one.
fn joined(texts: impl Iterator<Item = String>) -> String {
    texts.map(|text| text.trim_end().to_string() + "\n").collect::<Vec<_>>().join("\n")
}

/// The whole program with the names in it, if nothing in it is wrong.
fn checked(project: &mut Project) -> Result<(Program, Vec<Named>), Problem> {
    let mut errors: Vec<Diagnostic> = project.errors().cloned().collect();
    if errors.is_empty() {
        let (program, _, items, found) = project.check_with_names(true);
        if found.is_empty() {
            return Ok((program, items));
        }
        errors = found;
    }
    Err(Problem::InManifest(Box::new(std::mem::take(project)), errors))
}

/// The library that the answer is about, in a program with all others that it needs.
struct Library<'p> {
    project: &'p Project,
    manifest: &'p Manifest,
    /// Where it is in `Project::libraries`. None if it is the project itself.
    at: Option<usize>,
    addresses: &'p HashMap<String, Address>,
    /// The joined program, where every name is a full one.
    program: &'p Program,
    items: &'p [Named],
}

/// What a name in the code of an item leads to, for each public one: the file that has it.
type Places<'p> = HashMap<String, &'p LoadedFile>;

impl Library<'_> {
    fn json(&self, around: &Around) -> Result<String, Problem> {
        let Library { project, manifest, .. } = self;
        let text = |text: &str| Json::from(text);
        let texts = |all: &[String]| Json::Arr(all.iter().map(|one| text(one)).collect());
        let or_null = |one: &Option<String>| one.as_deref().map_or(Json::Null, text);
        let library = |name: Option<&str>, address: Option<&Address>, version: Option<&Version>| {
            let mut entries: Vec<(String, Json)> = name.map(|name| ("name".to_string(), text(name))).into_iter().collect();
            entries.push(("address".to_string(), address.map_or(Json::Null, |address| address.to_string().into())));
            entries.push(("version".to_string(), version.map_or(Json::Null, |version| version.to_string().into())));
            Json::Obj(entries)
        };
        let dependencies = manifest.dependencies.iter().map(|one| match &one.from {
            From::Git(address, version) => library(Some(&one.name), Some(address), Some(version)),
            From::Folder(_) => library(Some(&one.name), None, None),
        });
        let uses_c = self.own_files().any(|file| file.program.items.iter().any(|item| matches!(item, Item::Extern(_))));
        let c = &manifest.c;
        let paths = |paths: &[PathBuf]| {
            let inside = paths.iter().map(|path| path.strip_prefix(&manifest.root).unwrap_or(path).display().to_string());
            Json::Arr(inside.map(Json::from).collect())
        };
        let c = (uses_c || !c.entries.is_empty()).then(|| {
            Json::obj([
                ("sources", paths(&c.sources)),
                ("include", paths(&c.include)),
                ("link", texts(&c.link)),
                ("frameworks", texts(&c.frameworks)),
                ("brew", texts(&c.brew)),
                ("apt", texts(&c.apt)),
                ("extern", uses_c.into()),
            ])
        });
        let reach = around.needs.is_empty().then(|| {
            let found: HashSet<reach::Kind> = reach::lists(project, self.items, &manifest.c).iter().flat_map(|list| list.kinds()).collect();
            Json::Arr(reach::Kind::ALL.iter().filter(|kind| found.contains(kind)).map(|kind| text(kind.word())).collect())
        });
        let json = Json::obj([
            ("form", FORM.into()),
            ("name", text(&manifest.name)),
            ("version", text(&manifest.version)),
            ("description", text(&manifest.about.description)),
            ("license", text(&manifest.about.license)),
            ("kraken", text(manifest.kraken.as_deref().unwrap_or_default())),
            ("listed", manifest.about.listed.into()),
            ("address", or_null(&around.address)),
            ("commit", or_null(&around.commit)),
            ("checksum", or_null(&around.checksum.as_ref().map(|sum| format!("sha256:{sum}")))),
            ("dependencies", Json::Arr(dependencies.collect())),
            ("reach", reach.unwrap_or(Json::Null)),
            ("c", c.unwrap_or(Json::Null)),
            ("readme", text(&around.readme)),
            ("license_text", text(&around.license_text)),
            ("left_out", texts(&around.left_out)),
            ("modules", self.modules()),
            ("needs", Json::Arr(around.needs.iter().map(|(address, version)| library(None, Some(address), Some(version))).collect())),
        ]);
        let json = json.to_string() + "\n";
        if json.len() > LONGEST && around.address.is_some() {
            let why = format!("its page would have more than {} MB of text", LONGEST / 1_000_000);
            return Err(libraries::problem("library-files", Path::new(manifest::FILE), why));
        }
        Ok(json)
    }

    fn is_own(&self, module: &Module) -> bool {
        module.library == self.at && !module.path.starts_with("std/")
    }

    fn own_files(&self) -> impl Iterator<Item = &LoadedFile> {
        self.project.files.iter().filter(|file| self.is_own(&self.project.modules[file.module]) && !file.path.as_os_str().is_empty())
    }

    /// The modules that have something public, or say something about themselves.
    fn modules(&self) -> Json {
        let places = self.places();
        let traits = self.traits();
        let mut found = BTreeMap::new();
        for module in self.project.modules.iter().filter(|module| self.is_own(module)) {
            let files: Vec<&LoadedFile> = module.files.iter().map(|&file| &self.project.files[file]).collect();
            let private = private_values(&files);
            let abouts = files.iter().map(|file| comment_at_the_start(&file.source.src));
            let about = abouts.into_iter().find(|text| !text.is_empty()).unwrap_or_default();
            let items = files.iter().flat_map(|file| {
                let of_file = OfFile { library: self, file, text: Text(file, &private), places: &places, names: self.names_in(file) };
                of_file.items(&traits)
            });
            let items: Vec<Json> = items.collect();
            if items.is_empty() && about.is_empty() {
                continue;
            }
            let word = self.manifest.word();
            // The files directly in `src` have the name of the library. No folder can have that.
            let import = match self.at.map_or(&module.path[..], |at| module.path[self.project.libraries[at].path.len()..].trim_start_matches('/')) {
                "" => word,
                own if own == word => word,
                inside => format!("{word}/{inside}"),
            };
            found.insert(import.clone(), Json::obj([("import", import.into()), ("text", about.into()), ("items", items.into())]));
        }
        Json::Arr(found.into_values().collect())
    }

    /// The file of each public item in the program, by its full name.
    fn places(&self) -> Places<'_> {
        let mut places = HashMap::new();
        for (at, file) in self.project.files.iter().enumerate() {
            for item in &file.program.items {
                let is_c = matches!(item, Item::Extern(_));
                for name in ast::with_c_items(std::slice::from_ref(item)).filter_map(public_name) {
                    places.insert(if is_c { names::c_name(at, name) } else { self.full(file, name) }, file);
                }
            }
        }
        places
    }

    fn full(&self, file: &LoadedFile, name: &str) -> String {
        if file.module == 0 { name.to_string() } else { format!("{}::{name}", self.project.modules[file.module].path) }
    }

    /// The traits that each type has because of an `impl` in this library, as they are written there.
    fn traits(&self) -> HashMap<&str, Vec<Json>> {
        let mut traits: HashMap<&str, Vec<Json>> = HashMap::new();
        for item in &self.program.items {
            let Item::Impl(i) = item else { continue };
            let file = self.project.file_at(i.span.start);
            if let Some(ty) = i.type_name().filter(|_| self.is_own(&self.project.modules[file.module])) {
                traits.entry(ty).or_default().push(Text(file, &HashMap::new()).code(i.of_trait.span).into());
            }
        }
        traits
    }

    /// Every name in a file with the place where it is written.
    fn names_in(&self, file: &LoadedFile) -> Vec<(&str, Span)> {
        let of_file = self.items.iter().filter(|item| std::ptr::eq(&self.project.files[item.file], file));
        of_file.flat_map(|item| item.names.iter().map(|(name, span)| (&name[..], *span))).collect()
    }

    /// Where a file is for somebody on another computer: `github.com/ada/colors/src/names.kr`, or `std/http`.
    fn shown(&self, file: &LoadedFile) -> String {
        let module = &self.project.modules[file.module];
        let Some(library) = module.library.map(|at| &self.project.libraries[at]) else {
            let inside = file.path.strip_prefix(&self.manifest.root).unwrap_or(&file.path);
            return if module.path.starts_with("std/") { module.path.clone() } else { inside.display().to_string() };
        };
        let address = library.release.as_ref().map(|(key, _)| self.addresses.get(key).map_or(key.clone(), Address::to_string));
        let inside = file.path.strip_prefix(&library.folder).unwrap_or(&file.path);
        format!("{}/{}", address.as_ref().unwrap_or(&library.name), inside.display())
    }
}

fn public_name(item: &Item) -> Option<&str> {
    let (name, is_pub) = match item {
        Item::Struct(s) => (&s.name, s.is_pub),
        Item::Enum(e) => (&e.name, e.is_pub),
        Item::Fn(f) => (&f.name, f.is_pub),
        Item::Const(c) => (&c.name, c.is_pub),
        Item::Trait(t) => (&t.name, t.is_pub),
        Item::Test(_) | Item::Extern(_) | Item::Impl(_) => return None,
    };
    is_pub.then_some(&name.name[..])
}

/// The items of one file.
struct OfFile<'p> {
    library: &'p Library<'p>,
    file: &'p LoadedFile,
    text: Text<'p>,
    places: &'p Places<'p>,
    names: Vec<(&'p str, Span)>,
}

impl OfFile<'_> {
    fn items(&self, traits: &HashMap<&str, Vec<Json>>) -> Vec<Json> {
        let mut found = Vec::new();
        for item in &self.file.program.items {
            let header = if let Item::Extern(block) = item { Some(&block.header.name) } else { None };
            for item in ast::with_c_items(std::slice::from_ref(item)) {
                let Some(name) = public_name(item) else { continue };
                let methods = |methods: &[FnDecl]| methods.iter().filter(|f| f.is_pub).map(|f| self.method(f)).collect::<Vec<_>>();
                let (kind, at, code, parts) = match item {
                    Item::Fn(f) => ("fn", f.span, self.text.head_of(f), Vec::new()),
                    Item::Const(c) => ("const", c.span, self.code(c.span), Vec::new()),
                    Item::Struct(s) => {
                        let mut parts: Vec<Json> = s.fields.iter().filter(|field| field.is_pub).map(|field| self.part("field", &field.name.name, field.span, whole(field))).collect();
                        parts.extend(methods(&s.methods));
                        ("struct", s.span, self.text.head(s.span), parts)
                    }
                    Item::Enum(e) => {
                        let mut parts: Vec<Json> = e.variants.iter().map(|one| self.part("variant", &one.name.name, one.span, one.span)).collect();
                        parts.extend(methods(&e.methods));
                        ("enum", e.span, self.text.head(e.span), parts)
                    }
                    Item::Trait(t) => ("trait", t.span, self.text.head(t.span), t.functions.iter().map(|f| self.method(f)).collect()),
                    Item::Test(_) | Item::Extern(_) | Item::Impl(_) => continue,
                };
                // The names in the fields and functions belong to those.
                let end = match item {
                    Item::Fn(f) => Text::end_of_head(f),
                    Item::Const(c) => c.span.end,
                    _ => at.start + self.source(at).find('{').unwrap_or(at.end - at.start),
                };
                let mut entries = vec![("kind", kind.into()), ("name", name.into()), ("file", self.inside().into()), ("line", self.line(at).into()), ("code", code.into())];
                entries.push(("text", self.text.comment_as_written(at).into()));
                entries.extend(header.map(|header| ("header", header.as_str().into())));
                let of_type = traits.get(&self.library.full(self.file, name)[..]).cloned().unwrap_or_default();
                entries.extend([("traits", Json::Arr(of_type)), ("types", self.types(Span::new(at.start, end))), ("parts", Json::Arr(parts))]);
                found.push(Json::Obj(entries.into_iter().map(|(key, value)| (key.to_string(), value)).collect()));
            }
        }
        found
    }

    fn inside(&self) -> String {
        let root = self.library.at.map_or(&self.library.manifest.root, |at| &self.library.project.libraries[at].folder);
        self.file.path.strip_prefix(root).unwrap_or(&self.file.path).display().to_string()
    }

    fn method(&self, f: &FnDecl) -> Json {
        let whole = Span::new(f.span.start, Text::end_of_head(f));
        self.part(if f.has_self { "method" } else { "fn" }, &f.name.name, f.span, whole)
    }

    fn part(&self, kind: &str, name: &str, at: Span, whole: Span) -> Json {
        Json::obj([
            ("kind", kind.into()),
            ("name", name.into()),
            ("line", self.line(at).into()),
            ("code", self.code(whole).into()),
            ("text", self.text.comment_as_written(at).into()),
            ("types", self.types(whole)),
        ])
    }

    fn code(&self, span: Span) -> String {
        self.text.code(span)
    }

    fn line(&self, span: Span) -> usize {
        self.file.source.line_col(span.start - self.file.start).0
    }

    fn source(&self, span: Span) -> &str {
        &self.file.source.src[span.start - self.file.start..span.end - self.file.start]
    }

    /// Where the public types and other names in this piece of code are from. A name has its module in front if the code
    /// says it like that.
    fn types(&self, code: Span) -> Json {
        let mut types = BTreeMap::new();
        for (full, span) in self.names.iter().filter(|(_, span)| code.start <= span.start && span.end <= code.end) {
            let Some(place) = self.places.get(*full) else { continue };
            let before = self.source(Span::new(code.start, span.start));
            let is_word = |c: char| c.is_alphanumeric() || c == '_';
            let module = before.strip_suffix('.').map(|before| &before[before.trim_end_matches(is_word).len()..]);
            let name = self.source(*span);
            if name == "self" {
                continue;
            }
            types.insert(module.map_or(name.to_string(), |module| format!("{module}.{name}")), Json::from(self.library.shown(place)));
        }
        Json::Obj(types.into_iter().collect())
    }
}
