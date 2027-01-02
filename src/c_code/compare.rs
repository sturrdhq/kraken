//! Compares `extern "C"` blocks with the C headers.
//!
//! For each Kraken file with such blocks there is one C file, with a small C function for each declaration. In it,
//! every part of a declaration has a line of its own. So the line in a message of clang tells which part is wrong.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

use super::callbacks::{self, Callback};
use super::{Answered, Kept, Object, Problem, Settings, Temporary, flags, folder_with, missing_header};
use crate::ast::{ConstDecl, ExternDecl, FnDecl, Ident, Item, Param, StructDecl, TypeExpr, TypeKind, fmt_type};
use crate::clang::stopped;
use crate::codegen_c::c_fn_name;
use crate::modules::{LoadedFile, Project};
use crate::names::{c_name, without_modules};
use crate::diagnostics::Failure;
use crate::parallel_build::clang_not_run;
use crate::span::{Diagnostic, Span};
use crate::types::{CLayout, CWay, ConstVal, FloatType, FnSig, IntType, Type, TypeRegistry};

/// The rules for the comparison. They only count after the headers, which can break them.
const RULES: &[&str] = &[
    "conversion",
    "sign-conversion",
    "float-conversion",
    "int-conversion",
    "incompatible-pointer-types",
    "incompatible-pointer-types-discards-qualifiers",
    "pointer-sign",
    "implicit-function-declaration",
];

/// What clang calls the check that a function has no result.
pub const NO_RESULT: &str = "kraken-no-result";

/// What helps with a function that Kraken can't call.
const OWN_FUNCTION: &str =
    "write a small C function for it, in a file that `sources` in `[c]` inside `kraken.toml` names";

/// What clang calls the check that two headers mean the same struct.
const OTHER_STRUCT: &str = "kraken-other-struct";

/// What clang calls the check that a header says which parameters a function has.
const NO_PARAMETERS: &str = "kraken-no-parameters";

/// What `return` is called in the macros of C. There, it leaves the function that uses the macro. Here, that would only be
/// the small one that calls it for Kraken, and the program would go on.
const RETURN: &str = "kr_return_in_macro";

/// The C blocks of one Kraken file.
pub struct CFile<'a> {
    /// The folder of the Kraken file.
    pub folder: PathBuf,
    /// Its library in `Project::libraries`. None for a file of the project itself.
    pub library: Option<usize>,
    /// The `extern` blocks as they are written.
    written: Vec<&'a str>,
    /// Each header once, because it can have no guard against being included twice.
    headers: Vec<&'a Ident>,
    pub consts: Vec<CConst<'a>>,
    /// First the ones of this file, then the ones of other files that the declarations here use.
    pub structs: Vec<OneStruct<'a>>,
    functions: Vec<Function<'a>>,
}

pub struct CConst<'a> {
    pub decl: &'a ConstDecl,
    pub full_name: String,
    pub ty: Type,
    /// `InC` until clang has said it.
    pub value: &'a ConstVal,
    pub header: &'a Ident,
}

pub struct OneStruct<'a> {
    pub decl: &'a StructDecl,
    pub full_name: String,
    /// The types of its fields. Without fields, only C knows what is in it.
    pub fields: &'a [(String, Type, Span)],
    /// Where C has them. Empty until clang has said it.
    pub layout: Option<&'a CLayout>,
    pub header: &'a Ident,
    /// How it goes to the small functions as an argument, and back as a result.
    ways: [CWay; 2],
    /// If another file declares it, the place where this file uses it first, such as the `files.stat` in `*mut files.stat`.
    pub used_as: Option<&'a TypeExpr>,
    /// If another file declares it, everything that is in it.
    pub parts: Vec<CPart<'a>>,
}

/// A field of a struct, or of a struct that is in it: `at.x`, or `corners[0].x` for all items of a list.
pub struct CPart<'a> {
    pub path: String,
    pub ty: &'a Type,
    pub at: usize,
    pub size: usize,
}

struct Function<'a> {
    decl: &'a FnDecl,
    sig: &'a FnSig,
    header: &'a Ident,
    is_used: bool,
    /// The program calls it itself, so the small function is only there for the comparison.
    is_called_itself: bool,
    /// For each parameter, the function that C calls if it is one.
    callbacks: Vec<Option<Callback>>,
}

/// The part of a declaration that a line of the C file is for. The numbers say which function, and which parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Place {
    Header,
    /// The check that C still says the same as in the answers of clang. The number is that of the question.
    Same(usize),
    Const(usize),
    Struct(usize),
    /// A struct, and one of its fields.
    Field(usize, usize),
    /// A struct with everything that is in it.
    Whole(usize),
    Function(usize),
    Param(usize, usize),
    Result(usize),
    /// The check that a function has no result.
    NoResult(usize),
    /// What C gives to a function that it calls: which function, which parameter of it, and which parameter of that one.
    Given(usize, usize, usize),
    /// What the function that C calls gives back.
    Gives(usize, usize),
    /// The question whether a program can call the function by its name.
    ByName(usize),
}

impl Place {
    /// The function that the line belongs to.
    fn function(self) -> Option<usize> {
        match self {
            Place::Header | Place::Same(_) | Place::Const(_) => None,
            Place::Struct(_) | Place::Field(..) | Place::Whole(_) => None,
            Place::Function(i) | Place::NoResult(i) | Place::Result(i) | Place::ByName(i) => Some(i),
            Place::Param(i, _) | Place::Given(i, ..) | Place::Gives(i, _) => Some(i),
        }
    }
}

/// What is known about the C types that a declaration can mean. A `*u8` can be a `char *` or an `unsigned char *`.
#[derive(Default)]
pub struct Guesses {
    /// The structs that need a word in front of them, such as `struct stat`.
    words: HashMap<String, &'static str>,
    /// Which of the possible types is the right one. The first one, if it isn't in here.
    choices: HashMap<Place, usize>,
    /// The functions that only exist as a macro.
    macros: HashSet<usize>,
    /// The macros that are a statement, such as `do { .. } while (0)`. So they have no result.
    statements: HashSet<usize>,
    /// What the functions look like that C calls: which function gets them, and as which parameter.
    called: HashMap<(usize, usize), CSignature>,
    /// The structs of other files that the headers of this one have only by name, or not at all.
    only_names: HashSet<usize>,
    /// The answers that depend on the place in the C file, such as `__LINE__`, or on the time. Nothing can check those.
    unchecked: HashSet<usize>,
    /// The functions that a program can't call by their name.
    pub not_by_name: HashSet<usize>,
}

pub struct CError {
    /// Nothing if it is in a header.
    pub place: Option<Place>,
    pub message: String,
    /// The whole line, with the name of the file.
    line: String,
    /// The name that clang thinks was meant.
    pub similar: Option<String>,
}

impl CError {
    /// Whether a macro got another number of parameters than it has.
    fn is_about_macro(&self) -> bool {
        self.message.contains("macro invocation")
    }

    /// The name that C doesn't know, if that is the mistake.
    fn says_undeclared(&self) -> Option<&str> {
        let rest =
            ["use of undeclared ", "call to undeclared "].iter().find_map(|start| self.message.strip_prefix(start))?;
        rest.split('\'').nth(1)
    }

    /// Whether clang stopped at a line such as `@interface Window : NSObject`. No line of C starts like that.
    fn is_in_objective_c(&self) -> bool {
        let mut parts = self.line.splitn(3, ':');
        let (Some(file), Some(Ok(line))) = (parts.next(), parts.next().map(str::parse::<usize>)) else {
            return false;
        };
        let text = fs::read(file).unwrap_or_default();
        let line = line.checked_sub(1).and_then(|before| text.split(|byte| *byte == b'\n').nth(before));
        line.is_some_and(|line| line.trim_ascii_start().starts_with(b"@"))
    }
}

/// The structs in a type, each with the place where it is written. Without one, that is `whole`.
fn structs_in<'a>(ty: &'a Type, written: &'a TypeExpr, found: &mut Vec<(&'a str, &'a TypeExpr)>) {
    match (ty, &written.kind) {
        (Type::Struct(name), _) => found.push((name, written)),
        (
            Type::CPtr { inner, .. } | Type::Optional(inner) | Type::Ref { inner, .. } | Type::Array(inner, _),
            TypeKind::CPtr { inner: written, .. }
            | TypeKind::Optional(written)
            | TypeKind::Ref { inner: written, .. }
            | TypeKind::Array { elem: written, .. },
        ) => structs_in(inner, written, found),
        (Type::Fn(f), TypeKind::Fn(written)) => {
            f.params.iter().zip(&written.params).for_each(|(ty, written)| structs_in(ty, &written.ty, found));
            if let Some(written) = &written.return_type {
                structs_in(&f.return_type, written, found);
            }
        }
        _ => {}
    }
}

/// Adds the fields of the struct `name`, which starts at the byte `start`, and those of the structs in it.
fn add_parts<'a>(registry: &'a TypeRegistry, name: &str, path: &str, start: usize, parts: &mut Vec<CPart<'a>>) {
    let (Some(layout), Some(known)) = (registry.c_layouts.get(name), registry.structs.get(name)) else { return };
    for ((field, ty, _), place) in known.fields.iter().zip(&layout.fields) {
        let (mut path, at) = (format!("{path}{field}"), start + place.at);
        let (mut ty, mut size) = (ty, place.size);
        parts.push(CPart { path: path.clone(), ty, at, size });
        // All items of a list are the same, so the first one is enough.
        while let Type::Array(inner, len) = ty {
            (ty, size) = (inner, size / (*len).max(1));
            path += "[0]";
            parts.push(CPart { path: path.clone(), ty, at, size });
        }
        if let Type::Struct(name) = ty {
            add_parts(registry, name, &format!("{path}."), at, parts);
        }
    }
}

pub fn files<'a>(project: &'a Project, registry: &'a TypeRegistry, used: &HashSet<&str>) -> Vec<CFile<'a>> {
    let blocks_of = |items: &'a [Item]| {
        items.iter().filter_map(|item| match item {
            Item::Extern(block) => Some(block),
            _ => None,
        })
    };
    let one_struct = |at: usize, decl: &'a StructDecl, header: &'a Ident, used_as: Option<&'a TypeExpr>| {
        let full_name = c_name(at, &decl.name.name);
        let layout = registry.c_layouts.get(&full_name);
        let fields = layout.and(registry.structs.get(&full_name)).map_or(&[][..], |s| &s.fields);
        let mut parts = Vec::new();
        if used_as.is_some() {
            add_parts(registry, &full_name, "", 0, &mut parts);
        }
        let ways = match layout {
            Some(layout) if layout.size > 0 => [registry.way_to_c(&full_name), registry.way_from_c(&full_name)],
            _ => [CWay::Itself; 2],
        };
        OneStruct { decl, full_name, fields, layout, header, ways, used_as, parts }
    };
    // What other files can use, with the number of its file.
    let mut public: HashMap<String, (usize, &'a StructDecl, &'a Ident)> = HashMap::new();
    for (at, file) in project.files.iter().enumerate() {
        for block in blocks_of(&file.program.items) {
            public.extend(block.items.iter().filter_map(|item| match item {
                Item::Struct(decl) if decl.is_pub => Some((c_name(at, &decl.name.name), (at, decl, &block.header))),
                _ => None,
            }));
        }
    }
    let file = |(at, file): (usize, &'a LoadedFile)| {
        let blocks: Vec<&ExternDecl> = blocks_of(&file.program.items).collect();
        let mut headers: Vec<&Ident> = Vec::new();
        for block in &blocks {
            if !headers.iter().any(|header| header.name == block.header.name) {
                headers.push(&block.header);
            }
        }
        let mut found = CFile {
            folder: file.path.parent().unwrap_or(&file.path).to_path_buf(),
            library: project.modules[file.module].library,
            written: blocks
                .iter()
                .map(|b| &file.source.src[b.span.start - file.start..b.span.end - file.start])
                .collect(),
            headers,
            consts: Vec::new(),
            structs: Vec::new(),
            functions: Vec::new(),
        };
        for (block, item) in blocks.iter().flat_map(|block| block.items.iter().map(move |item| (block, item))) {
            match item {
                Item::Const(decl) => {
                    let full_name = c_name(at, &decl.name.name);
                    let known = registry.consts.get(&full_name)?;
                    let (ty, value) = (known.ty.clone(), &known.value);
                    found.consts.push(CConst { decl, full_name, ty, value, header: &block.header });
                }
                Item::Struct(decl) => {
                    found.structs.push(one_struct(at, decl, &block.header, None));
                }
                Item::Fn(decl) => {
                    let name = c_name(at, &decl.name.name);
                    let is_used = used.contains(name.as_str());
                    let sig = registry.functions.get(&name)?;
                    let params = sig.params.iter().zip(&decl.params);
                    let callbacks = params.map(|((_, ty, _), written)| Callback::new(ty, &written.ty)).collect();
                    let is_called_itself = registry.calls_itself(&name);
                    found.functions.push(Function {
                        decl,
                        sig,
                        header: &block.header,
                        is_used,
                        is_called_itself,
                        callbacks,
                    });
                }
                _ => {}
            }
        }
        let mut inside = Vec::new();
        for Function { decl, sig, .. } in &found.functions {
            sig.params.iter().zip(&decl.params).for_each(|((_, ty, _), written)| structs_in(ty, &written.ty, &mut inside));
            if let Some(written) = &decl.return_type {
                structs_in(&sig.return_type, written, &mut inside);
            }
        }
        for s in &found.structs {
            s.fields.iter().zip(&s.decl.fields).for_each(|((_, ty, _), field)| structs_in(ty, &field.ty, &mut inside));
        }
        for (name, written) in inside {
            if let Some((from, decl, header)) = public.get(name)
                && !found.structs.iter().any(|s| s.full_name == name)
            {
                found.structs.push(one_struct(*from, decl, header, Some(written)));
            }
        }
        (!found.headers.is_empty()).then_some(found)
    };
    project.files.iter().enumerate().filter_map(file).collect()
}

/// The text of a C file, and what each line is for.
#[derive(Default)]
pub struct Lines {
    pub text: String,
    places: Vec<Option<Place>>,
}

impl Lines {
    pub fn add(&mut self, place: Option<Place>, line: &str) {
        self.text.push_str(line);
        self.text.push('\n');
        self.places.push(place);
    }
}

impl CFile<'_> {
    pub fn functions_used(&self) -> impl Iterator<Item = (String, String)> {
        let used = self.functions.iter().filter(|f| f.is_used);
        used.map(|f| (f.decl.name.name.clone(), f.header.name.clone()))
    }

    /// The ones of them that the program calls by their own names: the full name in Kraken, and the one in C.
    pub fn called_themselves(&self) -> impl Iterator<Item = (&str, &str)> {
        self.functions.iter().filter(|f| f.is_used && f.is_called_itself).map(|f| (&f.sig.name[..], &f.decl.name.name[..]))
    }

    /// Whether the program needs a C file for it. Constants are only values in the code of Kraken.
    pub fn has_object(&self) -> bool {
        !self.functions.is_empty() || !self.structs.is_empty()
    }

    /// The functions that clang has to say more about, with their numbers.
    fn asked_functions(&self) -> impl Iterator<Item = (usize, &Function<'_>)> {
        self.functions.iter().enumerate().filter(|(_, f)| f.is_asked())
    }

    pub fn has_asked_functions(&self) -> bool {
        self.asked_functions().next().is_some()
    }

    pub fn ask_for_functions(&self, lines: &mut Lines, guesses: &Guesses) {
        lines.add(None, "#define KR_TEXT(kr_x) #kr_x");
        lines.add(None, "#define KR_WITH(kr_start, kr_x) KR_TEXT(kr_start) #kr_x");
        lines.add(None, "#define KR_NAME(kr_x) KR_WITH(__USER_LABEL_PREFIX__, kr_x)");
        for (i, f) in self.asked_functions().filter(|(i, _)| !guesses.not_by_name.contains(i)) {
            f.add_question(lines, i);
        }
    }

    /// For each function that clang was asked about, its full name and whether a program can call it by its name in C.
    /// `types` are the ones that clang has shown, and `needed` is what the object file with the questions needs from others:
    /// a function with its code in the header isn't in there.
    pub fn called_by_name(&self, types: &HashMap<usize, String>, needed: &HashSet<&str>) -> Vec<(String, bool)> {
        let is = |(i, f): (usize, &Function)| {
            let is_right = types.get(&i).is_some_and(|ty| f.has_type(ty)) && needed.contains(&f.decl.name.name[..]);
            (f.sig.name.clone(), is_right)
        };
        self.asked_functions().map(is).collect()
    }

    pub fn build(&self, settings: &Settings, answered: &Answered, release: bool) -> Result<Kept, Problem> {
        let mut flags = flags(settings, Some(&self.folder));
        flags.extend(["-O2", "-Wno-everything", "-ferror-limit=0", "-fno-caret-diagnostics"].map(str::to_string));
        // For the header, it has to look like the build in which clang gave the answers.
        if !release && (self.has_questions() || self.structs.iter().any(|s| s.layout.is_some())) {
            flags.extend(["-U__OPTIMIZE__", "-D__NO_INLINE__=1"].map(str::to_string));
        }
        let mut guesses = Guesses::default();
        let mut lines = self.lines(&guesses);
        let object = Object::new(&flags, &self.key(&lines.text), None)?;
        if let Some(kept) = object.find() {
            return Ok(kept);
        }
        // The message about the first guess is the one that fits what is written in Kraken.
        let first_messages = RefCell::new(HashMap::new());
        loop {
            let source = Temporary::new(&lines.text)?;
            let output = match object.make(&flags, &source.0)? {
                Ok(kept) => return Ok(kept),
                Err(output) => output,
            };
            let mut errors = read_errors(&output, &source, &lines);
            // If there is no function with the name, clang goes on with one that has a similar name. So all it says about the
            // parameters and the result is about that one.
            let unknown: HashSet<usize> = errors.iter().filter_map(|error| guesses.can_be_macro(error)).collect();
            errors.retain(|error| {
                let i = error.place.and_then(Place::function);
                i.is_none_or(|i| !unknown.contains(&i)) || guesses.can_be_macro(error).is_some()
            });
            if errors.is_empty() {
                return Err(format!("`clang` failed:\n{output}").into());
            }
            let other_answers = errors.iter().filter_map(|error| match error.place {
                Some(Place::Same(i)) => Some(i),
                _ => None,
            });
            let other_answers: HashSet<usize> = other_answers.collect();
            // If C has no such type, or only with a word in front of it, the checks fail because of that.
            let has_types = !errors.iter().any(|error| matches!(error.place, Some(Place::Struct(_))));
            if has_types && !other_answers.is_empty() {
                let with_time = read_messages(&output, &source, &lines, &[": warning: expansion of date or time macro"]);
                let with_time = with_time.iter().filter_map(|warning| match warning.place {
                    Some(Place::Same(i)) if other_answers.contains(&i) => Some(i),
                    _ => None,
                });
                let before = guesses.unchecked.len();
                guesses.unchecked.extend(with_time);
                let is_time = guesses.unchecked.len() > before;
                if is_time || self.has_same_answers(settings, release, &guesses.unchecked)? {
                    if !is_time {
                        guesses.unchecked.extend(other_answers);
                    }
                    lines = self.lines(&guesses);
                    continue;
                }
                answered.forget();
                let changed = Failure::new("c-header", format!("the constants or structs in {} have changed", self.shown_headers()));
                return Err(Problem::Other(changed.with_help("build it again, and Kraken asks clang for the new ones")));
            }
            let is_final =
                |error: &&CError| guesses.can_be_macro(error).is_none() && guesses.can_be_statement(error).is_none();
            for error in errors.iter().filter(is_final) {
                first_messages.borrow_mut().entry(error.place).or_insert_with(|| error.message.clone());
            }
            if !self.improve(&mut guesses, &errors) {
                return Err(self.explain(&errors, &first_messages.into_inner(), &guesses, &flags, settings)?);
            }
            lines = self.lines(&guesses);
        }
    }

    /// Everything in the project that decides what the object is. `text` is the C file with the first guesses. That isn't
    /// enough, because a guess can stand for several types in Kraken. So the whole declarations belong to it, as they are
    /// written, and the types that the names in them mean. And another version of Kraken may check more.
    pub fn key(&self, text: &str) -> String {
        let mut key = format!("{}\n{text}\n{}", env!("CARGO_PKG_VERSION"), self.written.join("\n"));
        self.consts.iter().for_each(|c| write!(key, "\n{:?}", c.ty).unwrap());
        for sig in self.functions.iter().map(|f| f.sig) {
            let params = sig.params.iter().map(|(_, ty, _)| ty);
            params.chain([&sig.return_type]).for_each(|ty| write!(key, "\n{ty:?}").unwrap());
        }
        for (_, ty, _) in self.structs.iter().flat_map(|s| s.fields) {
            write!(key, "\n{ty:?}").unwrap();
        }
        key
    }

    pub fn include(&self, lines: &mut Lines) {
        for header in &self.headers {
            lines.add(Some(Place::Header), &format!("#include \"{}\"", header.name));
        }
    }

    fn lines(&self, guesses: &Guesses) -> Lines {
        let mut lines = Lines::default();
        self.include(&mut lines);
        lines.add(None, "#pragma clang diagnostic warning \"-Wdate-time\"");
        for (i, c) in self.consts.iter().enumerate().filter(|(i, _)| !guesses.unchecked.contains(i)) {
            if let Some(check) = c.is_same() {
                lines.add(Some(Place::Same(i)), &format!("_Static_assert({check}, \"the same\");"));
            }
        }
        for rule in RULES {
            lines.add(None, &format!("#pragma clang diagnostic error \"-W{rule}\""));
        }
        self.add_structs(&mut lines, guesses);
        for (i, s) in self.structs.iter().enumerate() {
            let number = self.consts.len() + i;
            let Some(layout) = s.layout else { continue };
            if s.used_as.is_none() {
                if !guesses.unchecked.contains(&number) {
                    let check = s.is_same(i, layout, guesses, &self.structs);
                    lines.add(Some(Place::Same(number)), &format!("_Static_assert({check}, \"the same\");"));
                }
            } else if !guesses.only_names.contains(&i) {
                // The file that declares it has another header, or the same one with other macros before it.
                let check = s.is_same_elsewhere(i, layout, guesses);
                lines.add(Some(Place::Struct(i)), &format!("_Static_assert({check}, \"{OTHER_STRUCT}\");"));
            }
        }
        for count in 1..=8 {
            if self.structs.iter().any(|s| s.ways.contains(&CWay::Words(count))) {
                lines.add(None, &format!("typedef struct {{ __UINT64_TYPE__ all[{count}]; }} kr_words_{count};"));
            }
        }
        for (i, s) in self.structs.iter().enumerate() {
            // The headers here don't know the struct. The errors about the functions that use it say more then.
            let is_unknown = guesses.only_names.contains(&i);
            let mut add = |line: String, body: &str| {
                let body = if is_unknown { ";".to_string() } else { format!(" {{ {body} }}") };
                lines.add(None, &format!("__attribute__((unused)) static inline {line}{body}"));
            };
            if let CWay::Words(count) = s.ways[0] {
                let body = format!("kr_struct_{i} v; __builtin_memcpy(&v, &words, sizeof(v)); return v;");
                add(format!("kr_struct_{i} kr_of_words_{i}(kr_words_{count} words)"), &body);
            }
            if let CWay::Words(count) = s.ways[1] {
                let body = format!("kr_words_{count} words; __builtin_memcpy(&words, &v, sizeof(v)); return words;");
                add(format!("kr_words_{count} kr_words_of_{i}(kr_struct_{i} v)"), &body);
            }
        }
        for (i, f) in self.functions.iter().enumerate() {
            f.add_to(&mut lines, i, self, guesses);
        }
        lines
    }

    /// The struct of this file that a value of type `ty` is, and its number.
    fn struct_of(&self, ty: &Type) -> Option<(usize, &OneStruct<'_>)> {
        let Type::Struct(name) = ty else { return None };
        self.structs.iter().enumerate().find(|(_, s)| s.full_name == *name)
    }

    /// Gives every struct a name of ours. An error there means that C doesn't know it.
    pub fn add_structs(&self, lines: &mut Lines, guesses: &Guesses) {
        for (i, s) in self.structs.iter().enumerate() {
            let name = guesses.c_struct(&s.decl.name.name);
            lines.add(Some(Place::Struct(i)), &format!("typedef {name} kr_struct_{i};"));
        }
    }

    /// Finds the structs that need a word in front of them. Also says whether there was an error about any of them.
    pub fn improve_words(&self, guesses: &mut Guesses, errors: &[CError]) -> (bool, bool) {
        let (mut found, mut any) = (false, false);
        for error in errors {
            let Some(Place::Struct(i)) = error.place else { continue };
            any = true;
            if self.structs[i].used_as.is_some() {
                let is_unknown = error.message.starts_with("unknown type name");
                if is_unknown {
                    // For C it is a new struct then. A function can still take it as a `void *`.
                    guesses.words.insert(self.structs[i].decl.name.name.clone(), "struct");
                }
                if is_unknown || error.message.contains("incomplete type 'kr_struct_") {
                    found |= guesses.only_names.insert(i);
                    continue;
                }
            }
            let word = ["struct", "union"].into_iter().find(|word| error.message.starts_with(&format!("must use '{word}'")));
            if let Some(word) = word {
                found |= guesses.words.insert(self.structs[i].decl.name.name.clone(), word).is_none();
            }
        }
        (found, any)
    }

    /// Uses the errors to find the C types that the declarations mean. False if there is nothing more to try.
    fn improve(&self, guesses: &mut Guesses, errors: &[CError]) -> bool {
        let (mut found, any) = self.improve_words(guesses, errors);
        if any || errors.iter().any(|error| matches!(error.place, None | Some(Place::Header))) {
            return found;
        }
        let mut done = HashSet::new();
        for error in errors {
            if let Some(i) = guesses.can_be_macro(error) {
                found |= guesses.macros.insert(i);
                continue;
            }
            if let Some(i) = guesses.can_be_statement(error) {
                found |= guesses.statements.insert(i);
                continue;
            }
            if let Some(Place::Param(f, k)) = error.place
                && let Some(callback) = &self.functions[f].callbacks[k]
            {
                if !guesses.called.contains_key(&(f, k))
                    && let Some(c) = callback.find(&error.message)
                {
                    guesses.called.insert((f, k), c);
                    found = true;
                }
                continue;
            }
            let Some((place, ty)) = error.place.and_then(|place| self.with_type(place)) else {
                continue;
            };
            let is_other_pointer = error.message.contains("between pointers") || error.message.starts_with("incompatible pointer types");
            let is_enum = has_enum(&error.message, matches!(place, Place::Param(..) | Place::Gives(..)));
            let choice = guesses.choices.entry(place).or_default();
            if (is_other_pointer || is_enum) && *choice + 1 < choices(ty, is_enum) && done.insert(place) {
                *choice += 1;
                found = true;
            }
        }
        found
    }

    /// The type at a place in a declaration. Errors about a result can be in the line with the name.
    fn with_type(&self, place: Place) -> Option<(Place, &Type)> {
        match place {
            Place::Param(f, i) => Some((place, &self.functions[f].sig.params[i].1)),
            Place::Result(f) | Place::Function(f) => Some((Place::Result(f), &self.functions[f].sig.return_type)),
            Place::Given(f, k, j) => Some((place, &self.functions[f].callbacks[k].as_ref()?.params[j])),
            Place::Gives(f, k) => Some((place, &self.functions[f].callbacks[k].as_ref()?.result)),
            _ => None,
        }
    }

    fn explain(
        &self,
        errors: &[CError],
        first_messages: &HashMap<Option<Place>, String>,
        guesses: &Guesses,
        flags: &[String],
        settings: &Settings,
    ) -> Result<Problem, Problem> {
        if let Some(error) = errors.iter().find(|error| matches!(error.place, None | Some(Place::Header))) {
            return Ok(Problem::InProgram(vec![self.wrong_header(error, settings)]));
        }
        let mut found = Vec::new();
        let mut done = HashSet::new();
        for error in errors {
            // The first error is about the name, and others can come from that.
            if let Some(Place::Struct(i)) = error.place
                && done.insert(i)
            {
                found.push(self.wrong_struct(i, error));
            }
        }
        // The rest is a consequence of those.
        if !found.is_empty() {
            return Ok(Problem::InProgram(found));
        }
        let mut missing = HashSet::new();
        for error in errors {
            // Something else can be missing in a macro. And one with another number of parameters is there.
            if let Some(Place::Function(i) | Place::NoResult(i)) = error.place
                && error.says_undeclared() == Some(&self.functions[i].decl.name.name)
                && !errors
                    .iter()
                    .any(|other| other.place.and_then(Place::function) == Some(i) && other.is_about_macro())
                && missing.insert(i)
            {
                found.push(self.functions[i].missing(error));
            }
        }
        let types = self.ask_for_types(flags, guesses)?;
        for (i, f) in self.functions.iter().enumerate() {
            let here: Vec<&CError> =
                errors.iter().filter(|error| error.place.and_then(Place::function) == Some(i)).collect();
            if here.is_empty() || missing.contains(&i) {
                continue;
            }
            if guesses.macros.contains(&i) {
                found.push(f.wrong_macro(i, &here, guesses));
                continue;
            }
            // The check for no result repeats the call, so it also has its mistakes.
            let is_repeated =
                |error: &&CError| matches!(error.place, Some(Place::NoResult(_))) && !error.message.contains(NO_RESULT);
            let own: Vec<&CError> = here.iter().copied().filter(|error| !is_repeated(error)).collect();
            let here = if own.is_empty() { here } else { own };
            let message = first_messages.get(&here[0].place).unwrap_or(&here[0].message);
            found.push(f.wrong(i, &here, message, types.get(&i), self, guesses));
        }
        found.sort_by_key(|mistake| mistake.span.start);
        Ok(Problem::InProgram(found))
    }

    pub fn wrong_header(&self, error: &CError, settings: &Settings) -> Diagnostic {
        if let Some(missing) = missing_header(&error.message) {
            let here = if self.library.is_some() { "the `kraken.toml` of this program" } else { "`kraken.toml`" };
            let help = match folder_with(missing) {
                _ if settings.is_library && self.folder.join(missing).is_file() => {
                    "move it to a folder such as `c`, and name that in `include` in `[c]`. A library has no headers next to its `.kr` files".to_string()
                }
                _ if settings.how_to_install().is_some() => settings.how_to_install().unwrap_or_default(),
                Some(folder) => format!("add its folder to `kraken.toml`: `include = [\"{}\"]` in `[c]`", folder.display()),
                None => format!("install the library that it belongs to, or add its folder to `include` in `[c]` inside {here}"),
            };
            let header = self.headers.iter().find(|header| header.name == missing);
            let message = format!("the C header \"{missing}\" wasn't found");
            let found = match header {
                Some(header) => Diagnostic::error(message, header.span),
                // One of its own headers includes it, and clang says in which line.
                None => Diagnostic::error(format!("{message}, which {} needs", self.shown_headers()), self.headers[0].span).with_note(error.line.clone()),
            };
            return found.with_code("c-header").with_help(help);
        }
        let shown = self.shown_headers();
        let (message, help) = if error.is_in_objective_c() {
            let help = "move it from the header to the `.m` file that needs it, or put it between `#ifdef __OBJC__` and `#endif`";
            (format!("there is Objective-C in {shown}, and Kraken can only use C"), help)
        } else {
            let help = "if it needs another header before it, add an empty block for that one: `extern \"C\" from \"stdio.h\" {}`";
            (format!("clang found a mistake in {shown}"), help)
        };
        let found = Diagnostic::error(message, self.headers[0].span).with_code("c-header");
        found.with_note(error.line.clone()).with_help(help)
    }

    pub fn wrong_struct(&self, i: usize, error: &CError) -> Diagnostic {
        let OneStruct { decl, header, used_as, .. } = &self.structs[i];
        let name = &decl.name;
        if let Some(used_as) = used_as {
            let here = self.shown_headers();
            let message = format!("`{}` in {here} isn't the same as in \"{}\"", name.name, header.name);
            return Diagnostic::error(message, used_as.span)
                .with_code("c-declaration")
                .with_label(name.span, "declared here")
                .with_help("declare the one of this header in this file");
        }
        if error.message.starts_with("must use 'enum'") {
            return Diagnostic::error(format!("`{name}` is an `enum` in C", name = name.name), name.span)
                .with_code("c-declaration")
                .with_help("write `i32` where C has it");
        }
        let help = error.similar.as_ref().map(|similar| format!("did you mean `{similar}`?"));
        Diagnostic::error(format!("C has no type `{}` in {}", name.name, self.shown_headers()), name.span)
            .with_code("c-declaration")
            .with_some_help(help)
    }

    /// `*mut files.stat` for `*mut stat`, if another file declares that struct.
    pub fn as_written(&self, ty: &str) -> String {
        let is_part = |c: char| c.is_alphanumeric() || c == '_';
        let mut found = String::new();
        let mut rest = ty;
        while let Some(start) = rest.find(is_part) {
            let end = rest[start..].find(|c| !is_part(c)).map_or(rest.len(), |len| start + len);
            let word = &rest[start..end];
            let is_it = |s: &&OneStruct| s.decl.name.name == word;
            let written = self.structs.iter().find(is_it).and_then(|s| s.used_as).map_or(word.to_string(), fmt_type);
            found += &rest[..start];
            found += &written;
            rest = &rest[end..];
        }
        found + rest
    }

    fn shown_headers(&self) -> String {
        let names: Vec<String> = self.headers.iter().map(|header| format!("\"{}\"", header.name)).collect();
        names.join(" or ")
    }

    /// The C type of each function, as clang writes it: once as in the header, and once without other names for types.
    /// Something that isn't a function, such as a macro, isn't in there.
    fn ask_for_types(&self, flags: &[String], guesses: &Guesses) -> Result<HashMap<usize, [String; 2]>, String> {
        let mut lines = Lines::default();
        self.include(&mut lines);
        lines.add(None, "struct kr_type { int kr; };");
        // For a macro, clang would take a function with a similar name.
        for (i, f) in self.functions.iter().enumerate().filter(|(i, _)| !guesses.macros.contains(i)) {
            let line = format!("void kr_type_{i}(struct kr_type v) {{ v = {}; }}", f.decl.name.name);
            lines.add(Some(Place::Function(i)), &line);
        }
        let source = Temporary::new(&lines.text)?;
        let mut clang = Command::new("clang");
        clang.args(flags).args(["-fno-color-diagnostics", "-fsyntax-only"]).arg(&source.0);
        let output = clang.output().map_err(|err| clang_not_run(&err))?;
        if let Some(why) = stopped("clang", &output) {
            return Err(why);
        }
        let errors = read_errors(&String::from_utf8_lossy(&output.stderr), &source, &lines);
        let type_in = |error: &CError| {
            let Some(Place::Function(i)) = error.place else {
                return None;
            };
            let (_, ty) = error.message.split_once("incompatible type '")?;
            let (written, plain) = match ty.split_once("' (aka '") {
                Some((written, plain)) => (written, plain.strip_suffix("')")?),
                None => (ty.strip_suffix('\'')?, ty.strip_suffix('\'')?),
            };
            Some((i, [written.to_string(), plain.to_string()]))
        };
        Ok(errors.iter().filter_map(type_in).collect())
    }
}

impl Function<'_> {
    /// Whether it takes or gives a struct, and could be called by its name. What only clang knows isn't in this.
    fn is_asked(&self) -> bool {
        let mut types = self.sig.params.iter().map(|(_, ty, _)| ty).chain([&self.sig.return_type]);
        let is_own = |name: &str| name.starts_with("kr_") || name.starts_with("_kr_");
        // The small function makes any `bool` of C 0 or 1. The names of Kraken are in the same file as the call.
        self.sig.return_type != Type::Bool
            && !is_own(&self.decl.name.name)
            && types.any(|ty| matches!(ty, Type::Struct(_)))
            && self.callbacks.iter().all(Option::is_none)
            && !self.decl.params.iter().any(|param| param.ty.is_c_part())
    }

    /// Adds the lines with which clang says what the function is. The first one is a mistake if the header gives it another
    /// name for the linker. The second one needs the function, and the warning about it has the type.
    fn add_question(&self, lines: &mut Lines, i: usize) {
        let name = &self.decl.name.name;
        lines.add(None, &format!("#ifndef {name}"));
        lines.add(Some(Place::ByName(i)), &format!("extern __typeof__({name}) {name} __asm__(KR_NAME({name}));"));
        lines.add(Some(Place::ByName(i)), &format!("void (*kr_by_name_{i})(struct kr_type) = {name};"));
        lines.add(None, "#endif");
    }

    /// Whether a call with the types of Kraken does the same as one with those of the header, where the function has the type
    /// `text`. The small function checks which struct it is.
    fn has_type(&self, text: &str) -> bool {
        // Such as another way of passing arguments.
        if text.contains("__attribute__") {
            return false;
        }
        let Some(CSignature { result, params }) = CSignature::read(text) else { return false };
        let ours = self.sig.params.iter().map(|(_, ty, _)| ty);
        params.len() == self.sig.params.len()
            && ours.zip(&params).all(|(ty, c)| goes_like(ty, c))
            && goes_like(&self.sig.return_type, &result)
    }

    /// Adds the small C function that the program calls instead of this one.
    fn add_to(&self, lines: &mut Lines, i: usize, file: &CFile, guesses: &Guesses) {
        // With the parentheses, C takes the function and not a macro with the same name.
        let name = match guesses.macros.contains(&i) {
            true => self.decl.name.name.clone(),
            false => format!("({})", self.decl.name.name),
        };
        let plain = |ty: &Type| match file.struct_of(ty) {
            Some((i, _)) => format!("kr_struct_{i}"),
            _ if ty.is_c_pointer() || ty.in_sum().as_fn().is_some() => "void *".to_string(),
            _ => guesses.c_type(ty, 0),
        };
        // The headers here don't know this struct of another file, so the call is wrong. But clang only looks at the call if
        // the function around it is right.
        let is_unknown = |ty: &Type| file.struct_of(ty).is_some_and(|(s, _)| guesses.only_names.contains(&s));
        let param = |(k, (_, ty, _)): (usize, &(_, Type, _))| match file.struct_of(ty).map(|(_, s)| s.ways[0]) {
            Some(way) if way == CWay::Pointer || is_unknown(ty) => format!("const {} *a{k}", plain(ty)),
            Some(CWay::Words(count)) => format!("kr_words_{count} a{k}"),
            _ => format!("{} a{k}", plain(ty)),
        };
        let each: Vec<String> = self.sig.params.iter().enumerate().map(param).collect();
        let params = if each.is_empty() { "void".to_string() } else { each.join(", ") };
        // One that nobody calls is only compared, so its library isn't needed.
        let linkage = match self.is_used && !self.is_called_itself {
            true => "__attribute__((visibility(\"hidden\")))",
            false => "__attribute__((unused)) static",
        };
        let has_result = self.sig.return_type != Type::Void;
        let result = if has_result { plain(&self.sig.return_type) } else { "void".to_string() };
        let struct_given = file.struct_of(&self.sig.return_type);
        let gives_unknown = is_unknown(&self.sig.return_type);
        let given = match struct_given {
            _ if gives_unknown => "void".to_string(),
            Some((_, OneStruct { ways: [_, CWay::Words(count)], .. })) => format!("kr_words_{count}"),
            _ => result.clone(),
        };
        lines.add(Some(Place::Result(i)), &format!("{linkage} {given} {}(", c_fn_name(&self.sig.name)));
        for (k, param) in each.iter().enumerate() {
            let comma = if k + 1 < each.len() { "," } else { "" };
            lines.add(Some(Place::Param(i, k)), &format!("{param}{comma}"));
        }
        lines.add(None, if each.is_empty() { "void) {" } else { ") {" });
        let is_macro = guesses.macros.contains(&i);
        if is_macro {
            lines.add(None, &format!("#define return {RETURN}"));
        }

        let choice = |place: Place| guesses.choices.get(&place).copied().unwrap_or_default();
        let args: Vec<String> = self
            .sig
            .params
            .iter()
            .enumerate()
            .map(|(k, (_, ty, _))| match &self.callbacks[k] {
                Some(_) => Callback::argument(k, guesses.called.get(&(i, k))),
                None if self.decl.params[k].ty.is_c_part() => format!("({})a{k}", callbacks::UNKNOWN),
                // C has no `(type)value` for a struct.
                None => match file.struct_of(ty) {
                    Some((_, s)) if s.ways[0] == CWay::Pointer || is_unknown(ty) => format!("(*a{k})"),
                    Some((s, OneStruct { ways: [CWay::Words(_), _], .. })) => format!("kr_of_words_{s}(a{k})"),
                    Some(_) => format!("a{k}"),
                    None => format!("({})a{k}", guesses.c_type(ty, choice(Place::Param(i, k)))),
                },
            })
            .collect();
        if has_result {
            let ty = match struct_given {
                Some(_) => result.clone(),
                None => guesses.c_type(&self.sig.return_type, choice(Place::Result(i))),
            };
            lines.add(Some(Place::Result(i)), &format!("{ty} r ="));
        } else if !guesses.statements.contains(&i) {
            let call = format!("{name}({})", args.join(", "));
            // Without the 0, a macro with `{ .. }` would be a value of GNU C.
            let check =
                format!("_Static_assert(__builtin_types_compatible_p(__typeof__(0, {call}), void), \"{NO_RESULT}\");");
            lines.add(Some(Place::NoResult(i)), &check);
        }
        lines.add(Some(Place::Function(i)), &format!("{name}("));
        for (k, arg) in args.iter().enumerate() {
            let comma = if k + 1 < args.len() { "," } else { "" };
            lines.add(Some(Place::Param(i, k)), &format!("{arg}{comma}"));
        }
        lines.add(Some(Place::Function(i)), ");");
        if is_macro {
            lines.add(None, "#undef return");
        }
        let end = match struct_given {
            _ if gives_unknown => "}".to_string(),
            Some((s, OneStruct { ways: [_, CWay::Words(_)], .. })) => format!("return kr_words_of_{s}(r); }}"),
            Some(_) => "return r; }".to_string(),
            None if has_result => format!("return ({result})r; }}"),
            None => "}".to_string(),
        };
        lines.add(None, &end);
        for (k, callback) in self.callbacks.iter().enumerate() {
            match (callback, guesses.called.get(&(i, k))) {
                (Some(callback), Some(c)) => callback.add_checks(lines, i, k, c, guesses),
                (Some(_), None) => {
                    // C can take a pointer as a `void *` or a `bool`, and clang says nothing. But a struct only fits a `...`,
                    // which has no type to compare with. An old `int f();` takes a struct as well, and that is the only
                    // kind of function that has the type of one with this parameter.
                    let of_struct = format!("__typeof__({name}), __typeof__({name}(");
                    let (start, end) = match is_macro {
                        true if guesses.statements.contains(&i) => (format!("{name}("), ");".to_string()),
                        true => (format!("(void){name}("), ");".to_string()),
                        false => (
                            format!("_Static_assert(!__builtin_types_compatible_p({of_struct}"),
                            format!("))(struct kr_unknown)), \"{NO_PARAMETERS}\");"),
                        ),
                    };
                    lines.add(None, &format!("__attribute__((unused)) static void kr_takes_{i}_{k}({params}) {{"));
                    lines.add(None, "struct kr_unknown { int i; } any = {0}; (void)any;");
                    lines.add(Some(Place::Function(i)), &start);
                    for (j, arg) in args.iter().enumerate() {
                        let comma = if j + 1 < args.len() { "," } else { "" };
                        lines.add(Some(Place::Param(i, j)), &format!("{}{comma}", if j == k { "any" } else { arg }));
                    }
                    lines.add(Some(Place::Function(i)), &format!("{end} }}"));
                }
                (None, _) => {}
            }
        }
    }

    fn missing(&self, error: &CError) -> Diagnostic {
        let name = &self.decl.name;
        let help = match &error.similar {
            Some(similar) => format!("did you mean `{similar}`?"),
            None => "check its name, and which header the C documentation names for it".to_string(),
        };
        Diagnostic::error(format!("C has no function `{}` in \"{}\"", name.name, self.header.name), name.span)
            .with_code("c-declaration")
            .with_help(help)
    }

    fn without_parameters(&self) -> Diagnostic {
        let name = &self.decl.name;
        let title = format!("\"{}\" doesn't say which parameters `{}` has", self.header.name, name.name);
        Diagnostic::error(title, name.span)
            .with_code("c-declaration")
            .with_note("one of them is a function that C calls, so its type has to be compared")
            .with_help(OWN_FUNCTION)
    }

    /// What is wrong in the type of the parameter `k`, which is a function that C calls.
    fn wrong_parts(&self, i: usize, k: usize, errors: &[&CError], guesses: &Guesses) -> Vec<(Span, String)> {
        let param = &self.decl.params[k];
        let (Some(c), Some((_, f, _))) = (guesses.called.get(&(i, k)), callbacks::written_parts(&param.ty)) else {
            return Vec::new();
        };
        let is_at = |place| errors.iter().any(|error| error.place == Some(place));
        let given = f.params.iter().enumerate().filter(|(j, _)| is_at(Place::Given(i, k, *j)));
        let mut parts: Vec<(Span, String)> =
            given.map(|(j, param)| (param.ty.span, format!("C gives `{}`", c.params[j]))).collect();
        if is_at(Place::Gives(i, k)) {
            let wanted = match &c.result[..] {
                "void" => "C wants nothing back".to_string(),
                result => format!("C wants `{result}`"),
            };
            parts.push((f.return_type.as_ref().map_or(param.ty.span, |ty| ty.span), wanted));
        }
        parts
    }

    /// A macro has no types, so only its call says what is wrong.
    fn wrong_macro(&self, i: usize, errors: &[&CError], guesses: &Guesses) -> Diagnostic {
        let name = &self.decl.name;
        let macro_ = format!("the macro `{}` in \"{}\"", name.name, self.header.name);
        let start = |text: String, span: Span| Diagnostic::error(text, span).with_code("c-declaration");
        let with = |text: &str| errors.iter().find(|error| error.message.contains(text));
        if errors.iter().any(|error| error.is_about_macro()) {
            return start(format!("{macro_} has another number of parameters"), name.span);
        }
        if with(RETURN).is_some() {
            return start(format!("{macro_} has a `return`"), name.span)
                .with_note("it leaves the C function that uses the macro, so it can't be used in Kraken")
                .with_help(OWN_FUNCTION);
        }
        if let Some(missing) = errors.iter().find_map(|error| error.says_undeclared()) {
            let help = "if another header has it, add an empty block for that one before it: `extern \"C\" from \"stdio.h\" {}`";
            return start(format!("{macro_} uses `{missing}`, which isn't there"), name.span).with_help(help);
        }
        if with("kr_unknown").is_some() {
            return self.without_parameters();
        }
        if let Some(error) = with(NO_RESULT).filter(|error| matches!(error.place, Some(Place::NoResult(_)))) {
            let given = error.message.split_once("compatible_p(").and_then(|(_, ty)| ty.rsplit_once(", void)"));
            let label = given.map_or("C gives something back".to_string(), |(ty, _)| format!("C gives `{ty}`"));
            let ty = given.and_then(|(ty, _)| kraken_type(ty, ty, false, &mut Vec::new()));
            return start(format!("{macro_} has a result"), name.span)
                .with_primary_label(label)
                .with_some_help(ty.map(|ty| format!("write `-> {ty}` behind the parameters")));
        }
        let parts: Vec<(Span, String)> =
            (0..self.decl.params.len()).flat_map(|k| self.wrong_parts(i, k, errors, guesses)).collect();
        if let Some(((span, label), others)) = parts.split_first() {
            let title = format!("`{}` is different in \"{}\"", name.name, self.header.name);
            let found = start(title, *span).with_primary_label(label.clone());
            return others.iter().fold(found, |found, (span, label)| found.with_label(*span, label.clone()));
        }
        let has_nothing = |error: &&CError| {
            let is_call = matches!(error.place, Some(Place::Function(_) | Place::Result(_)));
            is_call
                && (error.message.starts_with("expected expression")
                    || error.message.ends_with("incompatible type 'void'"))
        };
        if let (Some(ty), true) = (&self.decl.return_type, errors.iter().any(has_nothing)) {
            return start(format!("{macro_} has no result"), ty.span)
                .with_help(format!("leave out the `-> {}`", fmt_type(ty)));
        }
        start(format!("{macro_} can't be used like this"), name.span).with_note(format!("clang: {}", errors[0].message))
    }

    /// `c` is the type of the function in C, if it is known, and `message` is what clang said first.
    fn wrong(
        &self,
        i: usize,
        errors: &[&CError],
        message: &str,
        c: Option<&[String; 2]>,
        file: &CFile,
        guesses: &Guesses,
    ) -> Diagnostic {
        let name = &self.decl.name;
        if let Some(error) = errors.iter().find(|error| error.message.contains("' is unavailable")) {
            return Diagnostic::error(format!("the C function `{}` can't be used here", name.name), name.span)
                .with_code("c-declaration")
                .with_note(format!("clang: {}", error.message));
        }
        let title = format!("`{}` is different in \"{}\"", name.name, self.header.name);
        let start = |span: Span| Diagnostic::error(title.clone(), span).with_code("c-declaration");
        // An old `int f();`.
        if errors.iter().any(|error| error.message.contains(NO_PARAMETERS)) {
            return self.without_parameters();
        }
        let c = c.and_then(|[written, plain]| Some((CSignature::read(written)?, CSignature::read(plain)?)));
        let Some((written, plain)) = c else {
            return start(name.span).with_note(format!("clang: {message}"));
        };

        let mut parts: Vec<(Span, String)> = Vec::new();
        let result = match &written.result[..] {
            "void" => "C gives nothing".to_string(),
            result => format!("C gives `{result}`"),
        };
        if errors.iter().any(|error| error.message.starts_with("too ")) {
            let count = match written.params.len() {
                0 => "no parameters".to_string(),
                1 => "1 parameter".to_string(),
                n => format!("{n} parameters"),
            };
            parts.push((name.span, format!("C has {count}")));
        }
        let new = self.in_kraken(i, errors, [&written, &plain], file, guesses);
        for (k, param) in self.decl.params.iter().enumerate() {
            let is_part = param.ty.is_c_part();
            // clang stops at the first argument that can't be right.
            let is_other_struct = new.as_ref().is_ok_and(|new| new.other_structs.contains(&k));
            let is_wrong = is_other_struct || errors.iter().any(|error| match error.place {
                Some(Place::Param(_, at)) => at == k && !error.message.starts_with("too "),
                // Nobody has written what a `clicked.free` gets.
                Some(Place::Given(_, at, _) | Place::Gives(_, at)) => at == k && is_part,
                _ => false,
            });
            // The name of a type says nothing about a function.
            let of_function = plain.params.get(k).and_then(|ty| CSignature::behind_pointer(ty));
            let of_function = of_function.map(|c| format!("{} (*)({})", c.result, c.shown_params()));
            if is_wrong && let Some(ty) = of_function.or(written.params.get(k).cloned()) {
                parts.push((param.ty.span, format!("C has `{ty}`")));
            }
            parts.extend(self.wrong_parts(i, k, errors, guesses));
        }
        let in_name = |error: &&CError| error.place == Some(Place::Function(i)) && !error.message.starts_with("too ");
        if errors.iter().any(|error| matches!(error.place, Some(Place::Result(_) | Place::NoResult(_))) || in_name(error)) {
            parts.push((self.decl.return_type.as_ref().map_or(name.span, |ty| ty.span), result));
        }
        let Some((span, label)) = parts.first().cloned() else {
            return start(name.span).with_note(format!("clang: {message}"));
        };
        let mut found = start(span).with_primary_label(label);
        for (span, label) in &parts[1..] {
            found = found.with_label(*span, label.clone());
        }

        let params = written.params.join(", ");
        let space = if written.result.ends_with('*') { "" } else { " " };
        let line = format!("{}{space}{}({params})", written.result, name.name);
        // Only some systems write these into their headers.
        let line = [" _Nonnull", " _Nullable"].iter().fold(line, |line, word| line.replace(word, ""));
        found = found.with_note(format!("in C: `{line}`"));
        match new {
            Ok(new) => {
                let or_none = self.or_none(&plain, file);
                let or_none = or_none.map_or(String::new(), |own| format!(". If it can be null, write `{own}`"));
                found.with_help(format!("write `{}`{}{or_none}", new.line, new.missing_structs()))
            }
            Err(ty) => {
                found.with_note(format!("Kraken can't use it yet, because of the type `{ty}`")).with_help(OWN_FUNCTION)
            }
        }
    }

    /// The name of a parameter that C keeps with its `data`, if the declaration says nothing about how C frees that.
    fn without_free(&self) -> Option<&str> {
        let params = &self.decl.params;
        let keeps = |param: &&Param| {
            let parts = callbacks::written_parts(&param.ty);
            parts.is_some_and(|(before, f, _)| !before.starts_with('&') && f.params.iter().any(|p| p.ty.is_c_part()))
        };
        let mut all = params.iter().filter(keeps).map(|param| &param.name.name[..]);
        all.find(|name| !params.iter().any(|param| param.name.name == format!("{name}.free")))
    }

    /// The first parameter that is a function in C, but not in the declaration, as one that can be `none`. C headers don't
    /// say whether it can be. With a `clicked.data`, the parameters could be in another order.
    fn or_none(&self, plain: &CSignature, file: &CFile) -> Option<String> {
        let params = &self.decl.params;
        if params.len() != plain.params.len() || params.iter().any(|param| param.ty.is_c_part()) {
            return None;
        }
        let is_other = |param: &Param| callbacks::written_parts(&param.ty).is_none();
        let mut others = params.iter().zip(&plain.params).filter(|(param, _)| is_other(param));
        let (param, c) = others.find_map(|(param, plain)| Some((param, CSignature::behind_pointer(plain)?)))?;
        let ty = callbacks::in_kraken(&c, None, true, |_| true, &mut Vec::new())?;
        Some(format!("{}: ({})?", param.name.name, file.as_written(&ty)))
    }

    /// How this function has to be declared. Or the C type that has no form in Kraken.
    fn in_kraken<'a>(
        &self,
        i: usize,
        errors: &'a [&'a CError],
        [written, plain]: [&CSignature; 2],
        file: &'a CFile<'a>,
        guesses: &Guesses,
    ) -> Result<Rewritten<'a>, String> {
        let mut new = Rewritten {
            i,
            errors,
            has_count: errors.iter().any(|error| error.message.starts_with("too ")),
            last: errors.iter().find_map(|error| match error.place {
                Some(Place::Param(_, k)) if error.message.contains("incompatible type '") => Some(k),
                _ => None,
            }),
            file,
            line: format!("fn {}(", self.decl.name.name),
            structs: Vec::new(),
            values: Vec::new(),
            other_structs: Vec::new(),
        };
        // Where each parameter was written. A `clicked.data` can only stand where C has a `void *`.
        let mut order: Vec<usize> = (0..plain.params.len()).collect();
        let part = |k: usize| self.decl.params.get(k).map(|param| &param.ty).filter(|ty| ty.is_c_part());
        for k in 0..order.len() {
            let Some(own) = part(order[k]).filter(|own| !callbacks::fits_part(own, &plain.params[k])) else { continue };
            let fits = |m: &usize| {
                let is_there = part(order[*m]).is_some_and(|own| callbacks::fits_part(own, &plain.params[*m]));
                callbacks::fits_part(own, &plain.params[*m]) && !is_there
            };
            // Best a place where something else is wrong too. A function with a `void *` can also be `clicked` itself.
            let is_wrong = |m: &usize| errors.iter().any(|error| error.place == Some(Place::Param(i, *m)));
            let place = (0..order.len()).filter(fits).find(is_wrong);
            let other = || (0..order.len()).find(fits).filter(|_| callbacks::is_any_part(own));
            if let Some(m) = place.or_else(other) {
                order.swap(k, m);
            }
        }
        // It needs a `void *` in both places, or it can't be there at all.
        let has_data = |function: usize| {
            let name = self.decl.params.get(function).map(|param| format!("{}.data", param.name.name));
            let is_at = |k: &usize| {
                self.decl.params.get(order[*k]).is_some_and(|param| Some(&param.name.name) == name.as_ref())
            };
            let place = (0..order.len()).find(is_at);
            let c =
                order.iter().position(|k| *k == function).and_then(|k| CSignature::behind_pointer(&plain.params[k]));
            place.is_none_or(|k| callbacks::is_any(&plain.params[k]))
                && c.is_none_or(|c| c.params.iter().any(|c| callbacks::is_any(c)))
        };
        let lost: Vec<String> = (0..self.decl.params.len())
            .filter(|function| !has_data(*function))
            .flat_map(|function| {
                ["data", "free"].map(|part| format!("{}.{part}", self.decl.params[function].name.name))
            })
            .collect();
        for (k, (written, plain)) in written.params.iter().zip(&plain.params).enumerate() {
            let own = self.decl.params.get(order[k]);
            new.line += if k > 0 { ", " } else { "" };
            if let (None, Some(function)) = (own, self.without_free().filter(|_| callbacks::is_free(plain))) {
                write!(new.line, "{function}.free").unwrap();
                continue;
            }
            let own = own.filter(|param| !lost.contains(&param.name.name));
            if let Some(part) = own.filter(|param| param.ty.is_c_part() && callbacks::fits_part(&param.ty, plain)) {
                new.line += &part.name.name;
                continue;
            }
            let ty = if let (Some(c), false) = (guesses.called.get(&(i, k)), new.has_count) {
                let is_at = |place| errors.iter().any(|error| error.place == Some(place));
                let is_wrong = |j: Option<usize>| is_at(j.map_or(Place::Gives(i, k), |j| Place::Given(i, k, j)));
                let has_data = !own.is_some_and(|param| lost.contains(&format!("{}.data", param.name.name)));
                callbacks::in_kraken(c, own.map(|param| &param.ty), has_data, is_wrong, &mut new.structs)
                    .ok_or_else(|| plain.clone())?
            } else {
                new.type_at(Place::Param(i, k), written, plain, own.map(|param| &param.ty))?
            };
            if own.is_some_and(|param| {
                matches!(self.sig.params[order[k]].1, Type::Struct(_)) && fmt_type(&param.ty) != ty
            }) {
                new.other_structs.push(order[k]);
            }
            let name = match own.filter(|param| !param.ty.is_c_part()) {
                Some(param) => param.name.name.clone(),
                None => format!("p{}", k + 1),
            };
            write!(new.line, "{name}: {ty}").unwrap();
        }
        new.line.push(')');
        if plain.result != "void" {
            let ty = new.type_at(Place::Result(i), &written.result, &plain.result, self.decl.return_type.as_ref())?;
            write!(new.line, " -> {ty}").unwrap();
        }
        Ok(new)
    }
}

/// The right declaration for a function that is wrong in the program.
struct Rewritten<'a> {
    /// The number of the function, and everything that clang said about it.
    i: usize,
    errors: &'a [&'a CError],
    /// The program has too few or too many parameters.
    has_count: bool,
    /// The parameter after which clang compared nothing more, because a value can't be turned into its type.
    last: Option<usize>,
    file: &'a CFile<'a>,
    line: String,
    /// The structs in it that are behind a pointer.
    structs: Vec<String>,
    /// Those that aren't, each with `struct` or `union`.
    values: Vec<(String, &'static str)>,
    /// The parameters that are a struct in the program and something else in C.
    other_structs: Vec<usize>,
}

impl Rewritten<'_> {
    /// The type at `place`, which was `was` in the program.
    fn type_at(&mut self, place: Place, written: &str, plain: &str, was: Option<&TypeExpr>) -> Result<String, String> {
        let is_here = |error: &&&CError| match error.place {
            Some(Place::Function(_) | Place::NoResult(_)) => place == Place::Result(self.i),
            at => at == Some(place),
        };
        let error = self.errors.iter().find(is_here);
        let is_compared = match (self.last, place) {
            _ if self.has_count => false,
            (Some(last), Place::Param(_, k)) => k <= last,
            (last, _) => last.is_none(),
        };
        if let (true, None, Some(was)) = (is_compared, error, was) {
            return Ok(fmt_type(was));
        }
        let is_known = self.file.structs.iter().any(|s| s.layout.is_some() && s.decl.name.name == written)
            || self.values.iter().any(|(own, _)| own == written);
        // clang says `incomplete` for a struct of another file that the headers here don't know.
        let has = |text| error.is_some_and(|error| error.message.contains(text));
        let is_struct = is_known || has("incompatible type '") || has("incomplete ");
        if let Some((name, word)) = struct_itself(written, plain, is_struct) {
            if !self.values.iter().any(|(own, _)| *own == name) {
                self.values.push((name.clone(), word));
            }
            return Ok(self.file.as_written(&name));
        }
        let ty = match CSignature::behind_pointer(plain) {
            Some(c) => callbacks::in_kraken(&c, was, true, |_| true, &mut self.structs),
            None => kraken_type(written, plain, is_struct, &mut self.structs),
        };
        let mut ty = self.file.as_written(&ty.ok_or_else(|| written.to_string())?);
        // Whether it can be null is only known to the one who wrote it.
        if ty.starts_with('*') && was.is_some_and(|was| fmt_type(was).ends_with('?')) {
            ty.push('?');
        }
        Ok(ty)
    }

    /// The structs that the `extern` block has to have as well.
    fn missing_structs(&self) -> String {
        let has = |name: &str, with_fields: bool| {
            let mut own = self.file.structs.iter().filter(|s| s.decl.name.name == name);
            own.any(|s| !with_fields || s.layout.is_some())
        };
        let is_value = |name: &str| self.values.iter().any(|(own, _)| own == name);
        let pointers = self.structs.iter().filter(|name| !has(name, false) && !is_value(name));
        let mut new: Vec<String> = pointers.map(|name| format!("`struct {name}`")).collect();
        // One without fields can be there already, for a pointer.
        let values = self.values.iter().filter(|(name, _)| !has(name, true));
        new.extend(values.map(|(name, word)| format!("`{word} {name} {{ .. }}`")));
        if new.is_empty() { String::new() } else { format!(", and add {} to the block", new.join(" and ")) }
    }
}

impl Guesses {
    fn c_struct(&self, name: &str) -> String {
        match self.words.get(name) {
            Some(word) => format!("{word} {name}"),
            None => name.to_string(),
        }
    }

    /// The function that `error` is about, if there was no function with this name and it can still be a macro.
    fn can_be_macro(&self, error: &CError) -> Option<usize> {
        match error.place {
            Some(Place::Function(i) | Place::NoResult(i))
                if error.message.starts_with("use of undeclared") && !self.macros.contains(&i) =>
            {
                Some(i)
            }
            _ => None,
        }
    }

    /// The function that `error` is about, if it is a macro that may be a statement. If something else is wrong with it, the
    /// call says so as well.
    fn can_be_statement(&self, error: &CError) -> Option<usize> {
        let is_known = error.message.contains(NO_RESULT) || error.is_about_macro();
        match error.place {
            Some(Place::NoResult(i)) if !is_known && self.macros.contains(&i) && !self.statements.contains(&i) => {
                Some(i)
            }
            _ => None,
        }
    }

    /// The C type that a Kraken type means at a place in the type of a function that C calls.
    pub fn c_type_at(&self, ty: &Type, place: Place) -> String {
        if *ty == Type::Void {
            "void".to_string()
        } else {
            self.c_type(ty, self.choices.get(&place).copied().unwrap_or_default())
        }
    }

    /// The C type that a Kraken type in a declaration means. `choice` says which one, if there are several.
    fn c_type(&self, ty: &Type, choice: usize) -> String {
        if !ty.is_c_pointer() {
            return match (ty, choice) {
                // An `enum` can be both.
                (Type::Int(IntType::I32), 1) => "unsigned int".to_string(),
                (Type::Int(IntType::U32), 1) => "int".to_string(),
                _ => possible(ty, 0)[0].to_string(),
            };
        }
        self.behind(ty, 0, choice)
    }

    /// The C types that a field with this Kraken type can have: the right ones, and the same ones with the other sign,
    /// which only an `enum` can have. `structs` are those of the file.
    pub fn types_of_field(&self, ty: &Type, structs: &[OneStruct]) -> [Vec<String>; 2] {
        let (mut item, mut sizes) = (ty, String::new());
        while let Type::Array(inner, len) = item {
            write!(sizes, "[{len}]").unwrap();
            item = inner;
        }
        let known = |types: &[&str]| types.iter().map(|ty| ty.to_string()).collect::<Vec<_>>();
        let (mut right, mut other) = match item {
            _ if item.is_c_pointer() => {
                let changes = matches!(item, Type::Optional(inner) if matches!(**inner, Type::CPtr { mutable: true, .. }));
                let any = if changes { "void *" } else { "const void *" };
                let mut types: Vec<String> = (0..choices(item, false)).map(|choice| self.c_type(item, choice)).collect();
                types.push(any.to_string());
                (types, Vec::new())
            }
            Type::Struct(name) => {
                let at = structs.iter().position(|s| s.full_name == *name);
                (at.map(|at| format!("kr_struct_{at}")).into_iter().collect(), Vec::new())
            }
            // The type `char` is a number of its own in C.
            Type::Int(IntType::U8) => (known(&["unsigned char", "char"]), Vec::new()),
            Type::Int(IntType::I32) => (known(&["int"]), known(&["unsigned int"])),
            item => (known(possible(item, 0)), Vec::new()),
        };
        for ty in right.iter_mut().chain(&mut other) {
            write!(ty, " {sizes}").unwrap();
        }
        [right, other]
    }

    fn behind(&self, ty: &Type, depth: usize, choice: usize) -> String {
        let ty = if let Type::Optional(inner) = ty { inner } else { ty };
        match ty {
            Type::CPtr { mutable, inner } => {
                let sign = if *mutable { "*" } else { "const *" };
                format!("{} {sign}", self.behind(inner, depth + 1, choice))
            }
            Type::Struct(name) => self.c_struct(&without_modules(name)),
            ty => possible(ty, depth)[choice].to_string(),
        }
    }
}

/// How many C types a Kraken type in a declaration can mean.
fn choices(ty: &Type, is_enum: bool) -> usize {
    let mut depth = 0;
    let mut inner = ty;
    while let Type::Optional(ty) | Type::CPtr { inner: ty, .. } = inner {
        depth += usize::from(matches!(inner, Type::CPtr { .. }));
        inner = ty;
    }
    match inner {
        Type::Int(IntType::I32 | IntType::U32) if depth == 0 && is_enum => 2,
        Type::Struct(_) => 1,
        _ if depth == 0 => 1,
        ty => possible(ty, depth).len(),
    }
}

/// The C types that a number behind `depth` pointers can be. They have the same size, and only C sees a difference.
fn possible(ty: &Type, depth: usize) -> &'static [&'static str] {
    match ty {
        // C turns every pointer into a `void *` by itself, but not one that is behind another pointer.
        Type::Int(IntType::U8) if depth > 1 => &["char", "unsigned char", "void"],
        Type::Int(IntType::U8) if depth == 1 => &["char", "unsigned char"],
        Type::Int(IntType::U8) => &["unsigned char"],
        Type::Int(IntType::I8) if depth > 0 => &["signed char", "char"],
        Type::Int(IntType::I8) => &["signed char"],
        Type::Int(IntType::I16) => &["short"],
        Type::Int(IntType::U16) => &["unsigned short"],
        Type::Int(IntType::I32) => &["int"],
        Type::Int(IntType::U32) => &["unsigned int"],
        Type::Int(IntType::I64) => &["__INT64_TYPE__", "long", "long long"],
        Type::Int(IntType::U64) => &["__UINT64_TYPE__", "unsigned long", "unsigned long long"],
        Type::Int(IntType::Isize) => &["__PTRDIFF_TYPE__", "long long"],
        Type::Int(IntType::Usize) => &["__SIZE_TYPE__", "unsigned long long"],
        Type::Float(FloatType::F32) => &["float"],
        Type::Float(FloatType::F64) => &["double"],
        Type::Bool => &["_Bool"],
        other => unreachable!("the checker refuses `{other}` in a declaration of C"),
    }
}

/// Whether clang only says that an `enum` and a number have different signs. `is_param` tells which of the two types
/// in the message is the one from C.
fn has_enum(message: &str, is_param: bool) -> bool {
    let Some(types) = message.strip_prefix("implicit conversion changes signedness: ") else {
        return false;
    };
    let Some((from, to)) = types.split_once(" to '") else {
        return false;
    };
    let c = if is_param { to } else { from };
    let c = c.trim_matches('\'');
    // Without a name for the `enum` itself, clang only shows the `typedef`. Numbers have more words after it.
    c.starts_with("enum ") || c.contains("(aka 'enum ") || is_name(c) && !matches!(c, "int" | "short" | "long" | "char")
}

pub fn is_name(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !text.starts_with(|c: char| c.is_ascii_digit())
}

pub fn read_errors(output: &str, source: &Temporary, lines: &Lines) -> Vec<CError> {
    read_messages(output, source, lines, &[": error: ", ": fatal error: "])
}

/// The messages of clang with one of these words in front.
pub fn read_messages(output: &str, source: &Temporary, lines: &Lines, words: &[&str]) -> Vec<CError> {
    let own = format!("{}:", source.0.display());
    let mut errors: Vec<CError> = Vec::new();
    for line in output.lines() {
        if let Some((_, note)) = line.split_once(": note: did you mean '")
            && let Some(error) = errors.last_mut()
        {
            error.similar = note.split('\'').next().map(str::to_string);
        }
        let Some((at, message)) = words.iter().find_map(|word| line.split_once(word)) else {
            continue;
        };
        let number = at.strip_prefix(&own).and_then(|at| at.split(':').next()?.parse::<usize>().ok());
        let similar = message.split_once("did you mean '").and_then(|(_, name)| name.split('\'').next());
        errors.push(CError {
            place: number.and_then(|number| *lines.places.get(number - 1)?),
            message: message.split(" [-W").next().unwrap_or(message).to_string(),
            line: line.replace(&own, ""),
            similar: similar.map(str::to_string),
        });
    }
    errors
}

/// Whether clang passes a value of a C type just like one of `ty`. A smaller number has to be the same type, because the
/// rest of the register depends on that.
fn goes_like(ty: &Type, c: &str) -> bool {
    match ty {
        Type::Struct(_) => !c.contains(['*', '(']),
        Type::Void => c == "void",
        Type::Bool => c == "_Bool" || c == "bool",
        Type::Float(FloatType::F32) => c == "float",
        Type::Float(FloatType::F64) => c == "double",
        Type::Int(int) => match int {
            IntType::I8 => c == "signed char",
            IntType::U8 => c == "unsigned char",
            IntType::I16 => c == "short",
            IntType::U16 => c == "unsigned short",
            IntType::I32 => c == "int",
            IntType::U32 => c == "unsigned int",
            IntType::I64 | IntType::Isize => c == "long" || c == "long long",
            IntType::U64 | IntType::Usize => c == "unsigned long" || c == "unsigned long long",
            IntType::I128 | IntType::U128 => false,
        },
        _ => c.contains('*') && !c.contains(['(', '^']),
    }
}

/// The type of a C function, such as `int (const char *, sqlite3 **)`.
pub struct CSignature {
    pub result: String,
    pub params: Vec<String>,
}

impl CSignature {
    fn read(text: &str) -> Option<CSignature> {
        // On x86-64, clang shows a `va_list` parameter as what it is inside.
        let text = without_attributes(text).replace("struct __va_list_tag *", "va_list");
        let inside = text.trim().strip_suffix(')')?;
        let mut depth = 0;
        let open = inside.rfind(|c| {
            depth += i32::from(c == ')') - i32::from(c == '(');
            depth < 0
        })?;
        let mut params = Vec::new();
        let (mut depth, mut start) = (0, 0);
        let list = &inside[open + 1..];
        for (at, c) in list.char_indices() {
            match c {
                '(' => depth += 1,
                ')' => depth -= 1,
                ',' if depth == 0 => {
                    params.push(list[start..at].trim().to_string());
                    start = at + 1;
                }
                _ => {}
            }
        }
        params.push(list[start..].trim().to_string());
        if matches!(&params[..], [only] if only == "void" || only.is_empty()) {
            params.clear();
        }
        Some(CSignature { result: inside[..open].trim().to_string(), params })
    }

    /// The function in the type of a pointer to one, such as `int (*)(const void *, const void *)`.
    pub fn behind_pointer(text: &str) -> Option<CSignature> {
        let found = CSignature::read(text)?;
        let (result, pointer) = found.result.strip_suffix(')')?.rsplit_once('(')?;
        let is_pointer =
            pointer.strip_prefix('*').is_some_and(|rest| rest.split_whitespace().all(|word| word.starts_with("_N")));
        is_pointer.then(|| CSignature { result: result.trim().to_string(), params: found.params })
    }

    pub fn shown_params(&self) -> String {
        if self.params.is_empty() { "void".to_string() } else { self.params.join(", ") }
    }
}

/// The text of a type without `__attribute__((...))`.
fn without_attributes(text: &str) -> String {
    let mut parts = text.split("__attribute__");
    let mut found = parts.next().unwrap_or_default().trim_end().to_string();
    for part in parts {
        let mut depth = 0;
        let end = part.find(|c| {
            depth += i32::from(c == '(') - i32::from(c == ')');
            c == ')' && depth == 0
        });
        found.push_str(end.map_or("", |end| part[end + 1..].trim_end()));
    }
    found
}

/// `const char *const *`: the name `char`, that it is `const`, and for each `*` whether that is `const`.
struct CType {
    name: String,
    is_const: bool,
    pointers: Vec<bool>,
}

impl CType {
    fn read(text: &str) -> Option<CType> {
        if text.contains(['(', '[', ':']) || text == "..." || text.contains("va_list") {
            return None;
        }
        let mut parts = text.split('*');
        let first = parts.next()?;
        let is_const = |part: &str| part.split_whitespace().any(|word| word == "const");
        let is_extra = |word: &&str| matches!(*word, "const" | "volatile" | "restrict" | "__restrict") || word.starts_with("_N");
        let name: Vec<&str> = first.split_whitespace().filter(|word| !is_extra(word)).collect();
        Some(CType { name: name.join(" "), is_const: is_const(first), pointers: parts.map(is_const).collect() })
    }
}

/// The words that the types of numbers in C are made of.
const NUMBERS: [&str; 13] = [
    "void", "char", "short", "int", "long", "signed", "unsigned", "float", "double", "_Bool", "bool", "__int128",
    "_Float16",
];

/// The name of a struct that isn't behind a pointer, and the word in front of it. `is_struct` is the same as below.
fn struct_itself(written: &str, plain: &str, is_struct: bool) -> Option<(String, &'static str)> {
    let (written, plain) = (CType::read(written)?, CType::read(plain)?);
    let of_word = |word: &'static str| Some((plain.name.strip_prefix(word)?.trim_start(), word));
    let (short, word) = match of_word("struct ").or_else(|| of_word("union ")) {
        Some((short, word)) => (short, word.trim_end()),
        None if is_struct => (&plain.name[..], "struct"),
        None => return None,
    };
    let is_number = short.split(' ').any(|part| NUMBERS.contains(&part));
    let name = if is_name(&written.name) { &written.name[..] } else { short };
    (!is_number && plain.pointers.is_empty() && is_name(name)).then(|| (name.to_string(), word))
}

/// What a C type is in Kraken, if there is something for it. `plain` is the same type without other names, such as
/// `unsigned long` for `size_t`. The structs in it are added to `structs`. `is_struct` says that a name without
/// any other word is a struct, and not an `enum`.
pub fn kraken_type(written: &str, plain: &str, is_struct: bool, structs: &mut Vec<String>) -> Option<String> {
    let (written, plain) = (CType::read(written)?, CType::read(plain)?);
    let is_same = written.pointers.len() == plain.pointers.len();
    let is_value = plain.pointers.is_empty();
    let size = |name: &str| is_same && written.name == name;
    let mut ty = match &plain.name[..] {
        _ if size("size_t") => "usize",
        _ if size("ssize_t") || size("ptrdiff_t") => "isize",
        "void" if is_value => return None,
        "char" if is_value => if std::ffi::c_char::MIN == 0 { "u8" } else { "i8" },
        "char" | "unsigned char" | "void" => "u8",
        "signed char" => "i8",
        "short" => "i16",
        "unsigned short" => "u16",
        "int" => "i32",
        "unsigned int" => "u32",
        "long" | "long long" => "i64",
        "unsigned long" | "unsigned long long" => "u64",
        "float" => "f32",
        "double" => "f64",
        "_Bool" | "bool" => "bool",
        name => {
            let short = name.strip_prefix("struct ").or_else(|| name.strip_prefix("union "));
            let own = if is_same && is_name(&written.name) { &written.name[..] } else { short.unwrap_or(name) };
            if name.contains("double") || name.contains("int128") || !is_name(own) && !name.starts_with("enum ") {
                return None;
            }
            match name.starts_with("enum ") {
                true if is_value => "i32",
                true => "u32",
                false if is_value && (is_struct || short.is_some()) => return None,
                false if is_value => "i32",
                false => {
                    if !structs.iter().any(|known| known == own) {
                        structs.push(own.to_string());
                    }
                    own
                }
            }
        }
    }
    .to_string();
    let mut is_const = plain.is_const;
    for (depth, pointer) in plain.pointers.iter().enumerate() {
        let sign = if is_const { "*" } else { "*mut " };
        ty = if depth == 0 { format!("{sign}{ty}") } else { format!("{sign}({ty}?)") };
        is_const = *pointer;
    }
    Some(ty)
}
