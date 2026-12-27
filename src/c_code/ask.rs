//! Asks clang for what only a C header knows: the values of its constants, and the places of the fields in its structs.
//!
//! clang compiles a file with one variable for each question. Its value is the answer, and is read from the object
//! file, so nothing has to run. This happens in every build, because the answers aren't in the cache yet. With an old
//! answer, a program would have wrong numbers.

use std::collections::{HashMap, HashSet};
use std::process::Command;

use super::compare::{CConst, CError, CFile, Guesses, Lines, Place, read_errors, read_messages};
use super::layouts::{RULES, SHOWN, Texts};
use super::unions::changes_over_pointers;
use super::{Problem, Settings, Temporary, flags, in_parallel, settings_of};
use crate::checker::duplicate_arm;
use crate::modules::Project;
use crate::names::without_modules;
use crate::parallel_build::{clang_not_run, not_written};
use crate::span::{Diagnostic, Span};
use crate::types::{ArmValue, CLayout, ConstVal, FloatType, IntType, Type, TypeRegistry, literal_value};

/// What each answer starts with in the object file. After it comes the number of the question.
pub const MARK: &str = "KRAKEN-ANSWER-1";

/// What kind of value a constant has, see `KINDS`.
const TEXT: u64 = 1;
const BOOL: u64 = 2;
const SIGNED: u64 = 3;
const UNSIGNED: u64 = 4;
const F32: u64 = 5;
const F64: u64 = 6;
const LONG_DOUBLE: u64 = 7;

/// How C finds out the kind. Without a case for it, a value is something else, such as a pointer.
const KINDS: &str = "char *: 1, const char *: 1, _Bool: 2, char: (char)-1 < 0 ? 3 : 4, signed char: 3, short: 3, int: 3, \
                     long: 3, long long: 3, unsigned char: 4, unsigned short: 4, unsigned int: 4, unsigned long: 4, \
                     unsigned long long: 4, float: 5, double: 6, long double: 7, default: 0";

/// `KR_JUST(SIZE)` is `SIZE` in brackets. For `#define SIZE 800, 600` it is an error, where C would only take the 600.
const JUST: [&str; 2] = ["#define KR_ONE(kr_x) (kr_x)", "#define KR_JUST(kr_x) KR_ONE(kr_x)"];

pub const OWN_FUNCTION: &str =
    "write a small C function that gives it, in a file that `sources` in `[c]` inside `kraken.toml` names";

/// What clang has said about the declarations of one file.
#[derive(Default)]
struct Answers {
    /// Each with its full name.
    consts: Vec<(String, ConstVal)>,
    layouts: Vec<(String, CLayout)>,
}

/// Puts the values of all C constants and the places of all fields in C structs into `registry`. They can depend on
/// whether this is a `release` build.
pub fn ask(project: &Project, registry: &mut TypeRegistry, release: bool) -> Result<(), Problem> {
    if registry.c_layouts.is_empty() && registry.consts.values().all(|c| c.value != ConstVal::InC) {
        return Ok(());
    }
    let settings = settings_of(project)?;
    let found = {
        let files = super::compare::files(project, registry, &Default::default());
        let files: Vec<CFile> = files.into_iter().filter(|file| !file.consts.is_empty() || file.has_fields()).collect();
        in_parallel(&files, |file| file.ask(&settings, release))
    };
    let mut mistakes = Vec::new();
    for found in found {
        match found {
            Ok(answers) => {
                for (name, value) in answers.consts {
                    if let Some(known) = registry.consts.get_mut(&name) {
                        known.value = value;
                    }
                }
                registry.c_layouts.extend(answers.layouts);
            }
            Err(Problem::InProgram(found)) => mistakes.extend(found),
            Err(other) => return Err(other),
        }
    }
    if mistakes.is_empty() {
        mistakes = useless_arms(registry);
        mistakes.extend(changes_over_pointers(registry));
    }
    if mistakes.is_empty() { Ok(()) } else { Err(Problem::InProgram(mistakes)) }
}

/// The arms of a `when` that have the same value as an earlier one, such as `EWOULDBLOCK` after `EAGAIN`, and those
/// that are never equal to anything.
fn useless_arms(registry: &TypeRegistry) -> Vec<Diagnostic> {
    let mut found: Vec<Diagnostic> = Vec::new();
    for arms in &registry.c_arms {
        let mut seen: HashMap<String, Span> = HashMap::new();
        for arm in arms {
            let (value, name) = match &arm.value {
                ArmValue::Known(value) => (value.clone(), None),
                ArmValue::InC(name) => {
                    let Some(constant) = registry.consts.get(name) else { continue };
                    let Some((neg, value)) = constant.value.as_literal() else { continue };
                    let name = without_modules(name);
                    if matches!(constant.value, ConstVal::Float(value, _) if value.is_nan()) {
                        let message =
                            format!("`{name}` is NaN, and no value is equal to that, so this arm never matches");
                        found.push(
                            Diagnostic::error(message, arm.span)
                                .with_code("pattern-type")
                                .with_help("ask with `is_nan()` before the `when`"),
                        );
                    }
                    (literal_value(neg, &value), Some(name))
                }
            };
            if let Some(first) = seen.get(&value) {
                found.push(duplicate_arm(&value, name.as_deref(), arm.span, *first));
            }
            seen.entry(value).or_insert(arm.span);
        }
    }
    found.sort_by_key(|mistake| mistake.span.start);
    // A `when` in a loop or in a generic function is checked more than once.
    found.dedup();
    found
}

impl CFile<'_> {
    fn has_fields(&self) -> bool {
        self.structs.iter().any(|s| s.layout.is_some())
    }

    /// All questions about this file, without the ones that are in `wrong`. The constants come first, then the structs.
    fn questions(&self, guesses: &Guesses, wrong: &HashMap<usize, Vec<CError>>) -> Lines {
        let mut lines = Lines::default();
        self.include(&mut lines);
        JUST.iter().for_each(|line| lines.add(None, line));
        for (i, c) in self.consts.iter().enumerate().filter(|(i, _)| !wrong.contains_key(i)) {
            lines.add(Some(Place::Const(i)), &c.question(i));
        }
        if self.has_fields() {
            self.add_structs(&mut lines, guesses);
            RULES.iter().flat_map(|rule| rule.lines()).for_each(|rule| lines.add(None, rule));
            for (i, s) in self.structs.iter().enumerate().filter(|(_, s)| s.layout.is_some()) {
                let number = self.consts.len() + i;
                if !wrong.contains_key(&number) {
                    s.add_question(&mut lines, i, number, guesses, &self.structs);
                }
            }
        }
        lines
    }

    fn ask(&self, settings: &Settings, release: bool) -> Result<Answers, Problem> {
        let mut flags = flags(settings, Some(&self.folder));
        // The same level as for the C files of the program, because a header can ask for it.
        let level = if release { "-O2" } else { "-O0" };
        let more = [level, "-Wno-everything", "-ferror-limit=0", "-fno-caret-diagnostics", "-fno-lto"];
        flags.extend(more.map(str::to_string));
        let mut guesses = Guesses::default();
        let mut wrong = HashMap::new();
        let mut mistakes = Vec::new();
        let answer = loop {
            let answer = run(&self.questions(&guesses, &wrong), &flags)?;
            if answer.errors.is_empty() {
                break answer;
            }
            if let Some(error) = answer.errors.iter().find(|error| matches!(error.place, None | Some(Place::Header))) {
                return Err(Problem::InProgram(vec![self.wrong_header(error)]));
            }
            let (found_word, any) = self.improve_words(&mut guesses, &answer.errors);
            if found_word {
                continue;
            }
            if any {
                // The rest is a consequence of those.
                let wrong = answer.errors.iter().filter_map(|error| match error.place {
                    Some(Place::Struct(i)) => Some(self.wrong_struct(i, error)),
                    _ => None,
                });
                return Err(Problem::InProgram(wrong.collect()));
            }
            // The others can have a wrong type, and all mistakes come at once.
            let before = wrong.len();
            for error in answer.errors {
                let number = match error.place {
                    Some(Place::Const(i)) => i,
                    Some(Place::Field(i, _) | Place::Whole(i)) => self.consts.len() + i,
                    _ => continue,
                };
                wrong.entry(number).or_insert_with(Vec::new).push(error);
            }
            if wrong.len() == before {
                return Err(Problem::from("clang didn't answer the questions about C".to_string()));
            }
        };
        if !wrong.is_empty() {
            mistakes = self.wrong_consts(&wrong, &flags)?;
            for (number, errors) in &wrong {
                if let Some(i) = number.checked_sub(self.consts.len()) {
                    mistakes.extend(self.structs[i].not_there(errors));
                }
            }
        }

        let texts = Texts::new(&answer.warnings);
        let mut found = Answers::default();
        let is_text = |number: usize| self.consts.get(number).is_some_and(|c| c.ty == Type::StrView);
        for (number, answer) in answers(&answer.object, is_text) {
            if let Some(c) = self.consts.get(number) {
                match c.read(answer) {
                    Ok(value) => found.consts.push((c.full_name.clone(), value)),
                    Err(mistake) => mistakes.push(*mistake),
                }
                continue;
            }
            let i = number - self.consts.len();
            let Some(s) = self.structs.get(i) else { continue };
            match s.read(i, answer, &texts, &self.structs) {
                Ok(layout) => found.layouts.push((s.full_name.clone(), layout)),
                Err(wrong) => mistakes.extend(wrong),
            }
        }
        if !mistakes.is_empty() {
            mistakes.sort_by_key(|mistake| mistake.span.start);
            return Err(Problem::InProgram(mistakes));
        }
        let structs = self.structs.iter().filter(|s| s.layout.is_some()).count();
        if (found.consts.len(), found.layouts.len()) != (self.consts.len(), structs) {
            return Err(Problem::from("clang didn't answer the questions about C".to_string()));
        }
        Ok(found)
    }

    /// The constants without an answer, each with its first error. Another question to clang finds out what they are.
    fn wrong_consts(&self, wrong: &HashMap<usize, Vec<CError>>, flags: &[String]) -> Result<Vec<Diagnostic>, String> {
        let consts = wrong.iter().filter(|(i, _)| **i < self.consts.len());
        let wrong: Vec<(usize, &CError)> = consts.map(|(i, errors)| (*i, &errors[0])).collect();
        if wrong.is_empty() {
            return Ok(Vec::new());
        }
        let mut lines = Lines::default();
        self.include(&mut lines);
        lines.add(None, "struct kr_type { int kr_n; };");
        for (i, _) in &wrong {
            let line =
                format!("void kr_type_{i}(struct kr_type kr_v) {{ kr_v = ({}); }}", self.consts[*i].decl.name.name);
            lines.add(Some(Place::Const(*i)), &line);
        }
        let types: HashMap<usize, String> = run(&lines, flags)?
            .errors
            .iter()
            .filter_map(|error| {
                let Some(Place::Const(i)) = error.place else { return None };
                let (_, ty) = error.message.split_once("incompatible type '")?;
                Some((i, ty.split('\'').next()?.to_string()))
            })
            .collect();
        Ok(wrong.iter().map(|(i, error)| self.consts[*i].wrong(error, types.get(i))).collect())
    }
}

impl CConst<'_> {
    /// The C variable with everything about this constant.
    fn question(&self, i: usize) -> String {
        let name = &self.decl.name.name;
        if self.ty == Type::StrView {
            let ty = format!(
                "struct {{ char kr_mark[16]; unsigned long long kr_i, kr_size; char kr_text[sizeof({name})]; }}"
            );
            // C also takes a number there, as the first letter.
            let check = format!(
                "_Static_assert(_Generic(KR_JUST({name}), char *: 1, const char *: 1, default: 0), \"a text\");"
            );
            return format!("{check} const {ty} kr_answer_{i} = {{ \"{MARK}\", {i}, sizeof({name}), {name} }};");
        }
        let ty = "struct { char kr_mark[16]; unsigned long long kr_i, kr_kind, kr_size, kr_less, kr_bits, kr_fits; double kr_decimal; }";
        let decimal =
            format!("_Generic(({name}), float: ({name}), double: ({name}), long double: ({name}), default: 0.0)");
        let fits = format!("_Generic(({name}), long double: (double)({name}) == ({name}), default: 1)");
        format!(
            "const {ty} kr_answer_{i} = {{ \"{MARK}\", {i}, _Generic(KR_JUST({name}), {KINDS}), sizeof({name}), ({name}) < 0, \
             (unsigned long long)({name}), {fits}, {decimal} }};"
        )
    }

    /// The value in the answer, if it is one for the type that is written in Kraken.
    fn read(&self, answer: &[u8]) -> Result<ConstVal, Box<Diagnostic>> {
        let number =
            |at: usize| answer.get(at * 8..at * 8 + 8).map_or(0, |bytes| u64::from_le_bytes(bytes.try_into().unwrap()));
        if self.ty == Type::StrView {
            // The last byte is the 0 at the end of every text in C.
            let end = 8 + (number(0) as usize).saturating_sub(1);
            if let Ok(text) = std::str::from_utf8(answer.get(8..end).unwrap_or_default()) {
                return Ok(ConstVal::StrView(text.to_string()));
            }
            let found = self.mistake(format!("the text of `{}` isn't UTF-8", self.decl.name.name));
            return Err(Box::new(found.with_help(OWN_FUNCTION)));
        }
        let (kind, size, is_negative, bits, fits) = (number(0), number(1), number(2) != 0, number(3), number(4) != 0);
        let decimal = f64::from_bits(number(5));
        let magnitude = if is_negative { u128::from(bits.wrapping_neg()) } else { u128::from(bits) };
        let is_whole = matches!(kind, BOOL | SIGNED | UNSIGNED);
        let is_decimal = matches!(kind, F32 | F64 | LONG_DOUBLE);
        match &self.ty {
            Type::Bool if is_whole && !is_negative && magnitude < 2 => return Ok(ConstVal::Bool(magnitude == 1)),
            Type::Int(int) if is_whole => {
                let most = if is_negative { int.max_neg_magnitude() } else { int.max_unsigned() };
                if magnitude <= most && (!is_negative || int.is_signed()) {
                    return Ok(ConstVal::Int(magnitude, is_negative, *int));
                }
            }
            Type::Float(float) if is_decimal => {
                let is_exact =
                    decimal.is_nan() || fits && (*float == FloatType::F64 || f64::from(decimal as f32) == decimal);
                if is_exact {
                    return Ok(ConstVal::Float(decimal, *float));
                }
            }
            _ => {}
        }

        let name = &self.decl.name.name;
        let shown = match kind {
            _ if is_decimal => format!("{decimal:?}"),
            _ => format!("{}{magnitude}", if is_negative { "-" } else { "" }),
        };
        let better = match (kind, size) {
            (TEXT, _) => Type::StrView,
            (F32, _) => Type::Float(FloatType::F32),
            (F64, _) => Type::Float(FloatType::F64),
            (BOOL, _) => Type::Bool,
            (SIGNED, 8) => Type::Int(IntType::I64),
            (UNSIGNED, 8) => Type::Int(IntType::U64),
            (UNSIGNED, 4) => Type::Int(IntType::U32),
            (SIGNED | UNSIGNED, _) => Type::Int(IntType::I32),
            _ => {
                let found =
                    self.mistake(format!("`{name}` isn't a number or a text in C, so it can't be a constant here"));
                return Err(Box::new(found.with_help(OWN_FUNCTION)));
            }
        };
        let but = match &self.ty {
            Type::Float(_) if is_decimal => format!("and `{}` can't hold that exactly", self.ty),
            Type::Int(_) if is_whole => format!("and that doesn't fit in `{}`", self.ty),
            ty => format!("but its type here is `{ty}`"),
        };
        let found = self.mistake(format!("`{name}` is {shown} in C, {but}"));
        Err(Box::new(found.with_help(format!("write `const {name}: {better}`"))))
    }

    fn mistake(&self, message: String) -> Diagnostic {
        let place = self.decl.ty.as_ref().map_or(self.decl.name.span, |ty| ty.span);
        Diagnostic::error(message, place).with_code("c-declaration")
    }

    /// `ty` is what the constant is in C, if it is a value at all.
    fn wrong(&self, error: &CError, ty: Option<&String>) -> Diagnostic {
        let name = &self.decl.name;
        if error.message.starts_with("use of undeclared") {
            let help = match &error.similar {
                Some(similar) => format!("did you mean `{similar}`?"),
                None => "check its name, and which header the C documentation names for it".to_string(),
            };
            return Diagnostic::error(
                format!("C has no constant `{}` in \"{}\"", name.name, self.header.name),
                name.span,
            )
            .with_code("c-declaration")
            .with_help(help);
        }
        let not_a_value = || {
            let found = Diagnostic::error(format!("`{}` isn't a value in C", name.name), name.span);
            found.with_code("c-declaration").with_note(format!("clang: {}", error.message))
        };
        if error.message.starts_with("too many arguments provided to function-like macro") {
            let found = Diagnostic::error(format!("`{}` is more than one value in C", name.name), name.span);
            return found.with_code("c-declaration").with_help(OWN_FUNCTION.replace("gives it", "gives one of them"));
        }
        let Some(ty) = ty else { return not_a_value() };
        let is_text = ty.starts_with("char[") || ty.starts_with("char [") || ty == "char *" || ty == "const char *";
        let is_number = !ty.contains(['*', '(', '[', '{']) && !ty.starts_with("struct ") && !ty.starts_with("union ");
        if is_text && self.ty != Type::StrView {
            return self
                .mistake(format!("`{}` is a text in C", name.name))
                .with_help(format!("write `const {}: &str`", name.name));
        }
        if self.ty == Type::StrView && is_number {
            let found = self.mistake(format!("`{}` is a number in C, with the type `{ty}`", name.name));
            return found.with_help(format!("write `const {}: i32`, or the type that fits", name.name));
        }
        if is_text || is_number {
            // The second one is about an array of letters that isn't a macro.
            let runs = ["initializer element is not a compile-time", "array initializer must be"];
            if !runs.iter().any(|start| error.message.starts_with(start)) {
                return not_a_value();
            }
            let message = format!("the value of `{}` is only known in C while the program runs", name.name);
            return Diagnostic::error(message, name.span).with_code("c-declaration").with_help(OWN_FUNCTION);
        }
        let message = format!("`{}` has the type `{ty}` in C, so it can't be a constant here", name.name);
        Diagnostic::error(message, name.span).with_code("c-declaration").with_help(OWN_FUNCTION)
    }
}

/// What clang has made of a C file: the object file, or errors.
struct Made {
    object: Vec<u8>,
    errors: Vec<CError>,
    warnings: Vec<CError>,
}

fn run(lines: &Lines, flags: &[String]) -> Result<Made, String> {
    let source = Temporary::new(&lines.text)?;
    let object = Temporary(source.0.with_extension("o"));
    let mut clang = Command::new("clang");
    clang.args(flags).args(["-fno-color-diagnostics", "-c"]).arg(&source.0).arg("-o").arg(&object.0);
    let output = clang.output().map_err(|err| clang_not_run(&err))?;
    let said = String::from_utf8_lossy(&output.stderr);
    let warnings = read_messages(&said, &source, lines, &[": warning: ", SHOWN]);
    if output.status.success() {
        let object = std::fs::read(&object.0).map_err(|err| not_written(&object.0, &err))?;
        return Ok(Made { object, errors: Vec::new(), warnings });
    }
    let errors = read_errors(&said, &source, lines);
    if errors.is_empty() {
        return Err(format!("clang couldn't read the C headers:\n{}", said.trim_end()));
    }
    Ok(Made { object: Vec::new(), errors, warnings })
}

/// The answers in an object file, each with the number of its question. What comes after an answer is still behind it.
/// A text could have the mark in it, so nothing is looked for inside of one.
fn answers(object: &[u8], is_text: impl Fn(usize) -> bool) -> Vec<(usize, &[u8])> {
    let mark = [MARK.as_bytes(), b"\0"].concat();
    let mut found = Vec::new();
    let mut numbers = HashSet::new();
    let mut rest = object;
    while let Some(at) = rest.windows(mark.len()).position(|part| part == mark) {
        rest = &rest[at + mark.len()..];
        let Some((number, answer)) = rest.split_first_chunk::<8>() else { break };
        let number = u64::from_le_bytes(*number) as usize;
        if numbers.insert(number) {
            found.push((number, answer));
        }
        if is_text(number)
            && let Some((size, text)) = answer.split_first_chunk::<8>()
        {
            rest = text.get(u64::from_le_bytes(*size) as usize..).unwrap_or_default();
        }
    }
    found
}
