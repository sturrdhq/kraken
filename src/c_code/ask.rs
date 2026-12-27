//! Asks clang for what only a C header knows: the values of its constants.
//!
//! clang compiles a file with one variable for each question. Its value is the answer, and is read from the object
//! file, so nothing has to run. The cache keeps the answers until a header changes, see `Object`.
//!
//! The answers in a program and its small C functions must come from the same headers. Otherwise a program could have
//! the old number for something that C already counts in another way. So the small functions check each answer again
//! when clang compiles them, see `Place::Same`, and `build` compares what clang has read for all parts.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::process::Command;

use super::compare::{CConst, CError, CFile, Lines, Place, read_errors};
use super::{Answered, FilesRead, Object, Problem, Settings, Temporary, flags, in_parallel, settings_of};
use crate::checker::duplicate_arm;
use crate::json::Json;
use crate::modules::Project;
use crate::names::without_modules;
use crate::parallel_build::{clang_not_run, not_written};
use crate::span::{Diagnostic, Span};
use crate::types::{ArmValue, ConstVal, FloatType, IntType, Type, TypeRegistry, literal_value};

/// What each answer starts with in the object file. After it comes the number of the question.
const MARK: &str = "KRAKEN-ANSWER-1";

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
const JUST: [&str; 2] = ["#define KR_ONE(x) (x)", "#define KR_JUST(x) KR_ONE(x)"];

const OWN_FUNCTION: &str =
    "write a small C function that gives it, in a file that `sources` in `[c]` inside `kraken.toml` names";

/// What clang has said about the declarations of one file.
struct Answers {
    /// Each with its full name.
    consts: Vec<(String, ConstVal)>,
    read: FilesRead,
    /// Where the cache has the list of these files.
    list: PathBuf,
}

/// Puts the values of all C constants into `registry`. They can depend on whether this is a `release` build.
pub fn ask(project: &Project, registry: &mut TypeRegistry, release: bool) -> Result<(), Problem> {
    if registry.consts.values().all(|c| c.value != ConstVal::InC) {
        return Ok(());
    }
    let settings = settings_of(project)?;
    let found = {
        let files = super::compare::files(project, registry, &Default::default());
        let files: Vec<CFile> = files.into_iter().filter(|file| !file.consts.is_empty()).collect();
        in_parallel(&files, |file| file.ask(&settings, release, true))
    };
    let mut mistakes = Vec::new();
    registry.c_answered = Answered::default();
    for found in found {
        match found {
            Ok(answers) => {
                registry.c_answered.read.extend(answers.read);
                registry.c_answered.lists.push(answers.list);
                for (name, value) in answers.consts {
                    if let Some(known) = registry.consts.get_mut(&name) {
                        known.value = value;
                    }
                }
            }
            Err(Problem::InProgram(found)) => mistakes.extend(found),
            Err(other) => return Err(other),
        }
    }
    if mistakes.is_empty() {
        mistakes = useless_arms(registry);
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
    /// The answers for the cache.
    fn to_json(&self, consts: &[(String, ConstVal)]) -> Json {
        Json::obj([("consts", Json::Arr(consts.iter().map(|(_, value)| to_json(value)).collect()))])
    }

    /// The same answers again. Nothing if this isn't what `to_json` has written.
    fn consts_in(&self, kept: &Json) -> Option<Vec<(String, ConstVal)>> {
        let values = kept.get("consts").as_arr();
        let consts = self.consts.iter().zip(values).map(|(c, value)| Some((c.full_name.clone(), c.value_in(value)?)));
        (values.len() == self.consts.len()).then(|| consts.collect())?
    }

    /// Whether clang, asked now, gives the answers that the program has.
    pub fn has_same_answers(&self, settings: &Settings, release: bool) -> Result<bool, Problem> {
        let known: Vec<_> = self.consts.iter().map(|c| (c.full_name.clone(), c.value.clone())).collect();
        // As text, because NaN isn't equal to itself.
        Ok(self.to_json(&self.ask(settings, release, false)?.consts).to_string() == self.to_json(&known).to_string())
    }

    /// The answers from the cache, if they can be `kept` ones, or from clang.
    fn ask(&self, settings: &Settings, release: bool, kept: bool) -> Result<Answers, Problem> {
        let mut flags = flags(settings, Some(&self.folder));
        // The same level as for the C files of the program, because a header can ask for it.
        let level = if release { "-O2" } else { "-O0" };
        flags.extend(
            [level, "-Wno-everything", "-ferror-limit=0", "-fno-caret-diagnostics", "-fno-lto"].map(str::to_string),
        );
        let questions = |without: &HashMap<usize, CError>| {
            let mut lines = Lines::default();
            self.include(&mut lines);
            JUST.iter().for_each(|line| lines.add(None, line));
            for (i, c) in self.consts.iter().enumerate().filter(|(i, _)| !without.contains_key(i)) {
                lines.add(Some(Place::Const(i)), &c.question(i));
            }
            lines
        };
        let mut wrong = HashMap::new();
        let lines = questions(&wrong);
        let cached = Object { end: "json", ..Object::new(&flags, &self.key(&lines.text), None)? };
        let list = cached.list();
        if kept
            && let Some(kept) = cached.find()
            && let Some(answers) = fs::read_to_string(&kept.path).ok().and_then(|text| Json::parse(&text).ok())
            && let Some(consts) = self.consts_in(&answers)
        {
            return Ok(Answers { consts, read: kept.read, list });
        }

        let source = Temporary::new(&lines.text)?;
        let mut object = Vec::new();
        let mut mistakes = Vec::new();
        let made = cached.compile(&flags, &source.0)?;
        if let Ok(made) = &made {
            object = read_object(&made.object)?;
        } else if let Err(output) = &made {
            let errors = errors_in(output, &source, &lines)?;
            if let Some(error) = errors.iter().find(|error| matches!(error.place, None | Some(Place::Header))) {
                return Err(Problem::InProgram(vec![self.wrong_header(error)]));
            }
            for error in errors {
                if let Some(Place::Const(i)) = error.place {
                    wrong.entry(i).or_insert(error);
                }
            }
            mistakes = self.wrong_consts(&wrong, &flags)?;
            // The others can have a wrong type, and all mistakes come at once.
            object = run(&questions(&wrong), &flags)?.0;
        }

        let mut values = Vec::new();
        for (i, answer) in answers(&object, |i| self.consts.get(i).is_some_and(|c| c.ty == Type::StrView)) {
            let Some(c) = self.consts.get(i) else { continue };
            match c.read(answer) {
                Ok(value) => values.push((c.full_name.clone(), value)),
                Err(mistake) => mistakes.push(*mistake),
            }
        }
        if !mistakes.is_empty() {
            mistakes.sort_by_key(|mistake| mistake.span.start);
            return Err(Problem::InProgram(mistakes));
        }
        if values.len() != self.consts.len() {
            return Err(Problem::from("clang didn't answer what the constants of C are".to_string()));
        }
        let Ok(made) = made else { return Err(Problem::from("clang gave two different answers".to_string())) };
        let read = made.read.clone();
        if made.list.is_some() {
            fs::write(&made.object.0, self.to_json(&values).to_string()).map_err(|err| not_written(&made.object.0, &err))?;
            cached.keep(made)?;
        }
        Ok(Answers { consts: values, read, list })
    }

    /// The constants without an answer, each with its first error. Another question to clang finds out what they are.
    fn wrong_consts(&self, wrong: &HashMap<usize, CError>, flags: &[String]) -> Result<Vec<Diagnostic>, String> {
        let mut lines = Lines::default();
        self.include(&mut lines);
        lines.add(None, "struct kr_type { int kr; };");
        for i in wrong.keys() {
            let line = format!("void kr_type_{i}(struct kr_type v) {{ v = ({}); }}", self.consts[*i].decl.name.name);
            lines.add(Some(Place::Const(*i)), &line);
        }
        let (_, about) = run(&lines, flags)?;
        let types: HashMap<usize, String> = about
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

fn to_json(value: &ConstVal) -> Json {
    match value {
        ConstVal::Bool(value) => Json::Bool(*value),
        ConstVal::StrView(text) => Json::Str(text.clone()),
        // A number in JSON can't be every `u64`, or NaN.
        ConstVal::Int(value, is_negative, _) => Json::Str(format!("{}{value}", if *is_negative { "-" } else { "" })),
        ConstVal::Float(value, _) => Json::Str(value.to_bits().to_string()),
        _ => Json::Null,
    }
}

impl CConst<'_> {
    fn value_in(&self, kept: &Json) -> Option<ConstVal> {
        match (&self.ty, kept) {
            (Type::Bool, Json::Bool(value)) => Some(ConstVal::Bool(*value)),
            (Type::StrView, Json::Str(text)) => Some(ConstVal::StrView(text.clone())),
            (Type::Int(int), Json::Str(text)) => {
                let value: i128 = text.parse().ok()?;
                Some(ConstVal::Int(value.unsigned_abs(), value < 0, *int))
            }
            (Type::Float(float), Json::Str(bits)) => Some(ConstVal::Float(f64::from_bits(bits.parse().ok()?), *float)),
            _ => None,
        }
    }

    /// The condition in C that is true as long as the constant has this value. Nothing if the value isn't known.
    pub fn is_same(&self) -> Option<String> {
        let name = &self.decl.name.name;
        let whole = |bits: u64, is_negative| format!("(({name}) < 0) == {} && (unsigned long long)({name}) == {bits}ull", u8::from(is_negative));
        Some(match self.value {
            ConstVal::Bool(value) => whole(u64::from(*value), false),
            ConstVal::Int(value, is_negative, _) => {
                let bits = *value as u64;
                whole(if *is_negative { bits.wrapping_neg() } else { bits }, *is_negative)
            }
            ConstVal::Float(value, _) if value.is_nan() => format!("({name}) != ({name})"),
            ConstVal::Float(value, _) => {
                let number = if value.is_infinite() { "__builtin_inf()".to_string() } else { format!("{:e}", value.abs()) };
                let (sign, is_negative) = if value.is_sign_negative() { ("-", 1) } else { ("", 0) };
                format!("({name}) == {sign}{number} && (__builtin_copysign(1.0, ({name})) < 0) == {is_negative}")
            }
            ConstVal::StrView(text) => {
                let letters: String = text.bytes().map(|byte| format!("\\{byte:03o}")).collect();
                let size = text.len() + 1;
                format!("sizeof({name}) == {size} && !__builtin_memcmp({name}, \"{letters}\", {size})")
            }
            _ => return None,
        })
    }

    /// The C variable with everything about this constant.
    fn question(&self, i: usize) -> String {
        let name = &self.decl.name.name;
        if self.ty == Type::StrView {
            let ty = format!("struct {{ char mark[16]; unsigned long long at, size; char text[sizeof({name})]; }}");
            // C also takes a number there, as the first letter.
            let check =
                format!("_Static_assert(_Generic(KR_JUST({name}), char *: 1, const char *: 1, default: 0), \"a text\");");
            return format!("{check} const {ty} kr_answer_{i} = {{ \"{MARK}\", {i}, sizeof({name}), {name} }};");
        }
        let ty = "struct { char mark[16]; unsigned long long at, kind, size, less, bits, fits; double decimal; }";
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

/// Lets clang compile this. Gives the object file, or the errors.
fn run(lines: &Lines, flags: &[String]) -> Result<(Vec<u8>, Vec<CError>), String> {
    let source = Temporary::new(&lines.text)?;
    let object = Temporary(source.0.with_extension("o"));
    let mut clang = Command::new("clang");
    clang.args(flags).args(["-fno-color-diagnostics", "-c"]).arg(&source.0).arg("-o").arg(&object.0);
    let output = clang.output().map_err(|err| clang_not_run(&err))?;
    if output.status.success() {
        return Ok((read_object(&object)?, Vec::new()));
    }
    Ok((Vec::new(), errors_in(&String::from_utf8_lossy(&output.stderr), &source, lines)?))
}

fn read_object(object: &Temporary) -> Result<Vec<u8>, String> {
    fs::read(&object.0).map_err(|err| not_written(&object.0, &err))
}

fn errors_in(output: &str, source: &Temporary, lines: &Lines) -> Result<Vec<CError>, String> {
    let errors = read_errors(output, source, lines);
    if errors.is_empty() {
        return Err(format!("clang couldn't read the C headers:\n{}", output.trim_end()));
    }
    Ok(errors)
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
