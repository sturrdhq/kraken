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
use super::{Object, Problem, Settings, Temporary, flags, folder_with};
use crate::ast::{ConstDecl, ExternDecl, FnDecl, Ident, Item, StructDecl, TypeExpr, fmt_type};
use crate::codegen_c::c_fn_name;
use crate::modules::{LoadedFile, Project};
use crate::names::{c_name, without_modules};
use crate::parallel_build::clang_not_run;
use crate::span::{Diagnostic, Span};
use crate::types::{CLayout, CWay, FloatType, FnSig, IntType, Type, TypeRegistry};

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

/// What clang calls the check that a header says which parameters a function has.
const NO_PARAMETERS: &str = "kraken-no-parameters";

/// The C blocks of one Kraken file.
pub struct CFile<'a> {
    /// The folder of the Kraken file.
    pub folder: PathBuf,
    /// The `extern` blocks as they are written.
    written: Vec<&'a str>,
    headers: Vec<&'a Ident>,
    pub consts: Vec<CConst<'a>>,
    pub structs: Vec<OneStruct<'a>>,
    functions: Vec<Function<'a>>,
}

pub struct CConst<'a> {
    pub decl: &'a ConstDecl,
    pub full_name: String,
    pub ty: Type,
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
}

struct Function<'a> {
    decl: &'a FnDecl,
    sig: &'a FnSig,
    header: &'a Ident,
    is_used: bool,
    /// For each parameter, the function that C calls if it is one.
    callbacks: Vec<Option<Callback>>,
}

/// The part of a declaration that a line of the C file is for. The numbers say which function, and which parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Place {
    Header,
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
    /// What the functions look like that C calls: which function gets them, and as which parameter.
    called: HashMap<(usize, usize), CSignature>,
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

pub fn files<'a>(project: &'a Project, registry: &'a TypeRegistry, used: &HashSet<&str>) -> Vec<CFile<'a>> {
    let blocks_of = |items: &'a [Item]| {
        items.iter().filter_map(|item| match item {
            Item::Extern(block) => Some(block),
            _ => None,
        })
    };
    let file = |(at, file): (usize, &'a LoadedFile)| {
        let blocks: Vec<&ExternDecl> = blocks_of(&file.program.items).collect();
        let mut found = CFile {
            folder: file.path.parent().unwrap_or(&file.path).to_path_buf(),
            written: blocks
                .iter()
                .map(|b| &file.source.src[b.span.start - file.start..b.span.end - file.start])
                .collect(),
            headers: blocks.iter().map(|block| &block.header).collect(),
            consts: Vec::new(),
            structs: Vec::new(),
            functions: Vec::new(),
        };
        for (block, item) in blocks.iter().flat_map(|block| block.items.iter().map(move |item| (block, item))) {
            match item {
                Item::Const(decl) => {
                    let full_name = c_name(at, &decl.name.name);
                    let ty = registry.consts.get(&full_name)?.ty.clone();
                    found.consts.push(CConst { decl, full_name, ty, header: &block.header });
                }
                Item::Struct(decl) => {
                    let full_name = c_name(at, &decl.name.name);
                    let layout = registry.c_layouts.get(&full_name);
                    let fields = layout.and(registry.structs.get(&full_name)).map_or(&[][..], |s| &s.fields);
                    let is_there = layout.is_some_and(|layout| layout.size > 0);
                    let ways = match is_there {
                        true => [registry.way_to_c(&full_name), registry.way_from_c(&full_name)],
                        false => [CWay::Itself; 2],
                    };
                    found.structs.push(OneStruct { decl, full_name, fields, layout, header: &block.header, ways });
                }
                Item::Fn(decl) => {
                    let name = c_name(at, &decl.name.name);
                    let is_used = used.contains(name.as_str());
                    let sig = registry.functions.get(&name)?;
                    let callbacks = sig.params.iter().map(|(_, ty, _)| Callback::new(ty)).collect();
                    found.functions.push(Function { decl, sig, header: &block.header, is_used, callbacks });
                }
                _ => {}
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

    pub fn build(&self, settings: &Settings) -> Result<PathBuf, Problem> {
        let mut flags = flags(settings, Some(&self.folder));
        flags.extend(["-O2", "-Wno-everything", "-ferror-limit=0", "-fno-caret-diagnostics"].map(str::to_string));
        let mut guesses = Guesses::default();
        let mut lines = self.lines(&guesses);
        let object = Object::new(&flags, &self.key(&lines.text), None)?;
        if let Some(path) = object.find() {
            return Ok(path);
        }
        // The message about the first guess is the one that fits what is written in Kraken.
        let first_messages = RefCell::new(HashMap::new());
        loop {
            let source = Temporary::new(&lines.text)?;
            let output = match object.make(&flags, &source.0)? {
                Ok(path) => return Ok(path),
                Err(output) => output,
            };
            let errors = read_errors(&output, &source, &lines);
            for error in errors.iter().filter(|error| guesses.can_be_macro(error).is_none()) {
                first_messages.borrow_mut().entry(error.place).or_insert_with(|| error.message.clone());
            }
            if !self.improve(&mut guesses, &errors) {
                return Err(self.explain(&errors, &first_messages.into_inner(), &guesses, &flags)?);
            }
            lines = self.lines(&guesses);
        }
    }

    /// Everything in the project that decides what the object is. `text` is the C file with the first guesses. That isn't
    /// enough, because a guess can stand for several types in Kraken. So the whole declarations belong to it, as they are
    /// written, and the types that the names in them mean. And another version of Kraken may check more.
    fn key(&self, text: &str) -> String {
        let mut key = format!("{}\n{text}\n{}", env!("CARGO_PKG_VERSION"), self.written.join("\n"));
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
        for rule in RULES {
            lines.add(None, &format!("#pragma clang diagnostic error \"-W{rule}\""));
        }
        self.add_structs(&mut lines, guesses);
        for (i, s) in self.structs.iter().enumerate() {
            if let Some(CLayout { size, align, fields, .. }) = s.layout {
                let places = s.fields.iter().zip(fields);
                let places = places.map(|((name, ..), place)| format!(" && __builtin_offsetof(kr_struct_{i}, {name}) == {}", place.at));
                let places: String = places.collect();
                // `ask` has just asked for these. They are also here because the cache looks for this text.
                let same = format!("sizeof(kr_struct_{i}) == {size} && _Alignof(kr_struct_{i}) == {align}{places}");
                lines.add(None, &format!("_Static_assert({same}, \"the header has changed\");"));
            }
        }
        for count in 1..=4 {
            if self.structs.iter().any(|s| s.ways.contains(&CWay::Words(count))) {
                lines.add(None, &format!("typedef struct {{ __UINT64_TYPE__ all[{count}]; }} kr_words_{count};"));
            }
        }
        for (i, s) in self.structs.iter().enumerate() {
            let start = "__attribute__((unused)) static inline";
            if let CWay::Words(count) = s.ways[0] {
                let line = format!("{start} kr_struct_{i} kr_of_words_{i}(kr_words_{count} words) {{");
                lines.add(None, &format!("{line} kr_struct_{i} v; __builtin_memcpy(&v, &words, sizeof(v)); return v; }}"));
            }
            if let CWay::Words(count) = s.ways[1] {
                let line = format!("{start} kr_words_{count} kr_words_of_{i}(kr_struct_{i} v) {{");
                let line = format!("{line} kr_words_{count} words; __builtin_memcpy(&words, &v, sizeof(v)); return words; }}");
                lines.add(None, &line);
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
    ) -> Result<Problem, Problem> {
        if let Some(error) = errors.iter().find(|error| matches!(error.place, None | Some(Place::Header))) {
            return Ok(Problem::InProgram(vec![self.wrong_header(error)]));
        }
        let mut found = Vec::new();
        for error in errors {
            if let Some(Place::Struct(i)) = error.place {
                found.push(self.wrong_struct(i, error));
            }
        }
        // The rest is a consequence of those.
        if !found.is_empty() {
            return Ok(Problem::InProgram(found));
        }
        let mut missing = HashSet::new();
        for error in errors.iter().filter(|error| error.message.contains("undeclared")) {
            if let Some(Place::Function(i) | Place::NoResult(i)) = error.place
                && missing.insert(i)
            {
                found.push(self.functions[i].missing(error));
            }
        }
        let types = self.ask_for_types(flags)?;
        for (i, f) in self.functions.iter().enumerate() {
            let is_here = |error: &&CError| match error.place {
                Some(Place::NoResult(f)) => f == i && error.message.contains(NO_RESULT),
                Some(Place::Function(f) | Place::Param(f, _) | Place::Result(f)) => f == i,
                Some(Place::Given(f, ..) | Place::Gives(f, _)) => f == i,
                _ => false,
            };
            let here: Vec<&CError> = errors.iter().filter(is_here).collect();
            if here.is_empty() || missing.contains(&i) {
                continue;
            }
            let message = first_messages.get(&here[0].place).unwrap_or(&here[0].message);
            found.push(f.wrong(i, &here, message, types.get(&i), self, guesses));
        }
        found.sort_by_key(|mistake| mistake.span.start);
        Ok(Problem::InProgram(found))
    }

    pub fn wrong_header(&self, error: &CError) -> Diagnostic {
        let named = |header: &&&Ident| error.message.starts_with(&format!("'{}' file not found", header.name));
        if let Some(header) = self.headers.iter().find(named) {
            let help = match folder_with(&header.name) {
                Some(folder) => format!("add its folder to `kraken.toml`: `include = [\"{}\"]` in `[c]`", folder.display()),
                None => "install the library that it belongs to, or add its folder to `include` in `[c]` inside `kraken.toml`".to_string(),
            };
            let found = Diagnostic::error(format!("the C header \"{}\" wasn't found", header.name), header.span);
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
        let name = &self.structs[i].decl.name;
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

    fn shown_headers(&self) -> String {
        let mut names: Vec<String> = self.headers.iter().map(|header| format!("\"{}\"", header.name)).collect();
        names.dedup();
        names.join(" or ")
    }

    /// The C type of each function, as clang writes it: once as in the header, and once without other names for types.
    /// Something that isn't a function, such as a macro, isn't in there.
    fn ask_for_types(&self, flags: &[String]) -> Result<HashMap<usize, [String; 2]>, String> {
        let mut lines = Lines::default();
        self.include(&mut lines);
        lines.add(None, "struct kr_type { int kr; };");
        for (i, f) in self.functions.iter().enumerate() {
            let line = format!("void kr_type_{i}(struct kr_type v) {{ v = {}; }}", f.decl.name.name);
            lines.add(Some(Place::Function(i)), &line);
        }
        let source = Temporary::new(&lines.text)?;
        let mut clang = Command::new("clang");
        clang.args(flags).args(["-fno-color-diagnostics", "-fsyntax-only"]).arg(&source.0);
        let output = clang.output().map_err(|err| clang_not_run(&err))?;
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
    /// Adds the small C function that the program calls instead of this one.
    fn add_to(&self, lines: &mut Lines, i: usize, file: &CFile, guesses: &Guesses) {
        // With the parentheses, C takes the function and not a macro with the same name.
        let name = match guesses.macros.contains(&i) {
            true => self.decl.name.name.clone(),
            false => format!("({})", self.decl.name.name),
        };
        let plain = |ty: &Type| match file.struct_of(ty) {
            Some((i, _)) => format!("kr_struct_{i}"),
            _ if ty.is_c_pointer() || ty.as_fn().is_some() => "void *".to_string(),
            _ => guesses.c_type(ty, 0),
        };
        let param = |(k, (_, ty, _)): (usize, &(_, Type, _))| match file.struct_of(ty).map(|(_, s)| s.ways[0]) {
            Some(CWay::Pointer) => format!("const {} *a{k}", plain(ty)),
            Some(CWay::Words(count)) => format!("kr_words_{count} a{k}"),
            _ => format!("{} a{k}", plain(ty)),
        };
        let params: Vec<String> = self.sig.params.iter().enumerate().map(param).collect();
        let params = if params.is_empty() { "void".to_string() } else { params.join(", ") };
        // One that nothing calls is only compared, so its library isn't needed.
        let linkage = if self.is_used { "__attribute__((visibility(\"hidden\")))" } else { "__attribute__((unused)) static" };
        let has_result = self.sig.return_type != Type::Void;
        let result = if has_result { plain(&self.sig.return_type) } else { "void".to_string() };
        let struct_given = file.struct_of(&self.sig.return_type);
        let given = match struct_given {
            Some((_, OneStruct { ways: [_, CWay::Words(count)], .. })) => format!("kr_words_{count}"),
            _ => result.clone(),
        };
        lines.add(None, &format!("{linkage} {given} {}({params}) {{", c_fn_name(&self.sig.name)));

        let choice = |place: Place| guesses.choices.get(&place).copied().unwrap_or_default();
        let args: Vec<String> = self
            .sig
            .params
            .iter()
            .enumerate()
            .map(|(k, (_, ty, _))| match &self.callbacks[k] {
                Some(_) => Callback::argument(k, guesses.called.get(&(i, k))),
                // C has no `(type)value` for a struct.
                None => match file.struct_of(ty) {
                    Some((_, OneStruct { ways: [CWay::Pointer, _], .. })) => format!("(*a{k})"),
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
        } else {
            let call = format!("{name}({})", args.join(", "));
            let check = format!("_Static_assert(__builtin_types_compatible_p(__typeof__({call}), void), \"{NO_RESULT}\");");
            lines.add(Some(Place::NoResult(i)), &check);
        }
        lines.add(Some(Place::Function(i)), &format!("{name}("));
        for (k, arg) in args.iter().enumerate() {
            let comma = if k + 1 < args.len() { "," } else { "" };
            lines.add(Some(Place::Param(i, k)), &format!("{arg}{comma}"));
        }
        lines.add(Some(Place::Function(i)), ");");
        let end = match struct_given {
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
                    let (start, end) = match guesses.macros.contains(&i) {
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
        // An old `int f();`, or a macro that takes anything.
        let is_macro = guesses.macros.contains(&i);
        let is_unknown =
            |error: &&CError| error.message.contains(NO_PARAMETERS) || is_macro && error.message.contains("kr_unknown");
        if errors.iter().any(is_unknown) {
            let title = format!("\"{}\" doesn't say which parameters `{}` has", self.header.name, name.name);
            return Diagnostic::error(title, name.span)
                .with_code("c-declaration")
                .with_note("one of them is a function that C calls, so its type has to be compared")
                .with_help(OWN_FUNCTION);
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
        for (k, param) in self.decl.params.iter().enumerate() {
            let is_wrong = errors.iter().any(|error| error.place == Some(Place::Param(i, k)) && !error.message.starts_with("too "));
            // The name of a type says nothing about a function.
            let of_function = plain.params.get(k).and_then(|ty| CSignature::behind_pointer(ty));
            let of_function = of_function.map(|c| format!("{} (*)({})", c.result, c.shown_params()));
            if is_wrong && let Some(ty) = of_function.or(written.params.get(k).cloned()) {
                parts.push((param.ty.span, format!("C has `{ty}`")));
            }
            let (Some(c), Some((_, f))) = (guesses.called.get(&(i, k)), callbacks::written_parts(&param.ty)) else {
                continue;
            };
            let is_at = |place| errors.iter().any(|error| error.place == Some(place));
            for (j, param) in f.params.iter().enumerate().filter(|(j, _)| is_at(Place::Given(i, k, *j))) {
                parts.push((param.ty.span, format!("C gives `{}`", c.params[j])));
            }
            if is_at(Place::Gives(i, k)) {
                let wanted = if c.result == "void" {
                    "C wants nothing back".to_string()
                } else {
                    format!("C wants `{}`", c.result)
                };
                parts.push((f.return_type.as_ref().map_or(param.ty.span, |ty| ty.span), wanted));
            }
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
        match self.in_kraken(i, errors, [&written, &plain], file, guesses) {
            Ok(new) => found.with_help(format!("write `{}`{}", new.line, new.missing_structs())),
            Err(ty) => {
                found.with_note(format!("Kraken can't use it yet, because of the type `{ty}`")).with_help(OWN_FUNCTION)
            }
        }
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
        };
        for (k, (written, plain)) in written.params.iter().zip(&plain.params).enumerate() {
            let own = self.decl.params.get(k);
            let was = own.map(|param| &param.ty);
            let ty = if let (Some(c), false) = (guesses.called.get(&(i, k)), new.has_count) {
                let is_at = |place| errors.iter().any(|error| error.place == Some(place));
                let is_wrong = |j: Option<usize>| is_at(j.map_or(Place::Gives(i, k), |j| Place::Given(i, k, j)));
                callbacks::in_kraken(c, was, is_wrong, &mut new.structs).ok_or_else(|| plain.clone())?
            } else {
                new.type_at(Place::Param(i, k), written, plain, was)?
            };
            let name = own.map_or_else(|| format!("p{}", k + 1), |param| param.name.name.clone());
            write!(new.line, "{}{name}: {ty}", if k > 0 { ", " } else { "" }).unwrap();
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
        let is_struct = is_known || error.is_some_and(|error| error.message.contains("incompatible type '"));
        if let Some((name, word)) = struct_itself(written, plain, is_struct) {
            if !self.values.iter().any(|(own, _)| *own == name) {
                self.values.push((name.clone(), word));
            }
            return Ok(name);
        }
        let ty = match CSignature::behind_pointer(plain) {
            Some(c) => callbacks::in_kraken(&c, was, |_| true, &mut self.structs),
            None => kraken_type(written, plain, is_struct, &mut self.structs),
        };
        let mut ty = ty.ok_or_else(|| written.to_string())?;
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
    "void", "char", "short", "int", "long", "signed", "unsigned", "float", "double", "_Bool", "bool", "__int128", "_Float16",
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
