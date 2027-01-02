//! Asks clang for what only a C header knows: the values of its constants, and the places of the fields in its structs.
//!
//! clang compiles a file with one variable for each question. Its value is the answer, and is read from the object
//! file, so nothing has to run. The cache keeps the answers until a header changes, see `Object`.
//!
//! The answers in a program and its small C functions must come from the same headers. Otherwise a program could read a
//! field where C no longer has it. So the small functions check each answer again when clang compiles them, see
//! `Place::Same`, and `build` compares what clang has read for all parts.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;

use super::compare::{CConst, CError, CFile, Guesses, Lines, OneStruct, Place, read_errors, read_messages};
use super::layouts::{RULES, SHOWN, Texts};
use super::unions::changes_over_pointers;
use super::{Answered, FilesRead, Object, Problem, Settings, Temporary, flags, in_parallel, AllSettings};
use crate::json::Json;
use crate::modules::Project;
use crate::names::without_modules;
use crate::objects::Binary;
use crate::parallel_build::not_written;
use crate::span::Diagnostic;
use crate::arm_numbers::{Seen, order_of};
use crate::types::{ArmValue, CLayout, CPlace, ConstVal, FloatType, IntType, Type, TypeRegistry, literal_value};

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

/// What clang has said about the declarations of one file, in their order. Each has its full name.
#[derive(Default)]
struct Answers {
    consts: Vec<(String, ConstVal)>,
    layouts: Vec<(String, CLayout)>,
    /// Whether a program can call a function by its name.
    by_name: Vec<(String, bool)>,
}

/// Where answers come from.
struct Origin {
    read: FilesRead,
    /// Where the cache has the list of these files.
    list: PathBuf,
}

/// Puts the values of all C constants and the places of all fields in C structs into `registry`. They can depend on
/// whether this is a `release` build.
pub fn ask(project: &Project, registry: &mut TypeRegistry, release: bool) -> Result<(), Problem> {
    if registry.c_layouts.is_empty() && registry.consts.values().all(|c| c.value != ConstVal::InC) {
        return Ok(());
    }
    let all = AllSettings::of(project)?;
    let found = {
        let files = super::compare::files(project, registry, &Default::default());
        let files: Vec<CFile> = files.into_iter().filter(CFile::has_questions).collect();
        in_parallel(&files, |file| file.ask(all.part(file.library), release, true))
    };
    let mut mistakes = Vec::new();
    registry.c_answered = Answered::default();
    for found in found {
        match found {
            Ok((answers, origin)) => {
                registry.c_answered.read.extend(origin.read);
                registry.c_answered.lists.push(origin.list);
                for (name, value) in answers.consts {
                    if let Some(known) = registry.consts.get_mut(&name) {
                        known.value = value;
                    }
                }
                registry.c_layouts.extend(answers.layouts);
                registry.c_by_name.extend(answers.by_name.into_iter().filter(|(_, is)| *is).map(|(name, _)| name));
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
        let mut seen = Seen::default();
        // All arms of a `when` have the same type.
        let constants = || arms.iter().filter_map(|arm| match &arm.value {
            ArmValue::InC(name) => registry.consts.get(name),
            _ => None,
        });
        let Some(ty) = constants().next().map(|constant| &constant.ty) else { continue };
        for arm in arms {
            let ArmValue::InC(name) = &arm.value else {
                found.extend(seen.add(&arm.value, ty, arm.span));
                continue;
            };
            let Some(constant) = registry.consts.get(name) else { continue };
            let Some((neg, value)) = constant.value.as_literal() else { continue };
            let name = without_modules(name);
            if matches!(constant.value, ConstVal::Float(value, _) if value.is_nan()) {
                let message = format!("`{name}` is NaN, and no value is equal to that, so this arm never matches");
                let mistake = Diagnostic::error(message, arm.span).with_code("pattern-type");
                found.push(mistake.with_help("ask with `is_nan()` before the `when`"));
            }
            let value = match order_of(neg, &value, ty) {
                Some(order) => ArmValue::Numbers((order, order), name),
                None => ArmValue::Known(literal_value(neg, &value), Some(name)),
            };
            found.extend(seen.add(&value, ty, arm.span));
        }
    }
    found.sort_by_key(|mistake| mistake.span.start);
    // A `when` in a loop or in a generic function is checked more than once.
    found.dedup();
    found
}

impl Answers {
    /// For the cache.
    fn to_json(&self) -> Json {
        let consts = self.consts.iter().map(|(_, value)| value_to_json(value));
        let layouts = self.layouts.iter().map(|(_, layout)| layout_to_json(layout));
        let by_name = self.by_name.iter().map(|(_, is)| Json::Bool(*is));
        Json::obj([
            ("consts", Json::Arr(consts.collect())),
            ("structs", Json::Arr(layouts.collect())),
            ("functions", Json::Arr(by_name.collect())),
        ])
    }
}

impl CFile<'_> {
    /// Whether clang has to answer something about it.
    pub fn has_questions(&self) -> bool {
        !self.consts.is_empty() || self.has_fields() || self.has_asked_functions()
    }

    /// The answers that `to_json` has written. Nothing if this is something else.
    fn answers_in(&self, kept: &Json) -> Option<Answers> {
        let (values, layouts) = (kept.get("consts").as_arr(), kept.get("structs").as_arr());
        let structs: Vec<_> = self.structs.iter().filter(|s| s.is_asked()).filter_map(|s| Some((s, s.layout?))).collect();
        let mut by_name = self.called_by_name(&HashMap::new(), &HashSet::new());
        let functions = kept.get("functions").as_arr();
        if (values.len(), layouts.len(), functions.len()) != (self.consts.len(), structs.len(), by_name.len()) {
            return None;
        }
        let consts = self.consts.iter().zip(values).map(|(c, value)| Some((c.full_name.clone(), c.value_in(value)?)));
        let layouts = structs.iter().zip(layouts).map(|((s, declared), layout)| {
            let layout = layout_in(layout, declared).filter(|layout| layout.fields.len() == s.fields.len())?;
            Some((s.full_name.clone(), layout))
        });
        by_name.iter_mut().zip(functions).for_each(|((_, is), kept)| *is = *kept == Json::Bool(true));
        Some(Answers { consts: consts.collect::<Option<_>>()?, layouts: layouts.collect::<Option<_>>()?, by_name })
    }

    /// Whether clang, asked now, gives the answers that the program has, apart from the ones in `unchecked`.
    pub fn has_same_answers(
        &self,
        settings: &Settings,
        release: bool,
        unchecked: &HashSet<usize>,
    ) -> Result<bool, Problem> {
        let known = Answers {
            consts: self.consts.iter().map(|c| (String::new(), c.value.clone())).collect(),
            layouts: self
                .structs
                .iter()
                .filter(|s| s.is_asked())
                .filter_map(|s| Some((String::new(), s.layout?.clone())))
                .collect(),
            by_name: Vec::new(),
        };
        let as_text = |mut answers: Answers| {
            let consts = answers.consts.iter_mut().enumerate().filter(|(i, _)| unchecked.contains(i));
            consts.for_each(|(_, (_, value))| *value = ConstVal::InC);
            // This only depends on the headers, and `build` finds out if one has changed.
            answers.by_name.clear();
            // NaN isn't equal to itself, but its text is.
            answers.to_json().to_string()
        };
        Ok(as_text(self.ask(settings, release, false)?.0) == as_text(known))
    }

    fn has_fields(&self) -> bool {
        self.structs.iter().any(OneStruct::is_asked)
    }

    /// All questions about this file, without the ones that are in `wrong`. The constants come first, then the structs.
    fn questions(&self, guesses: &Guesses, wrong: &HashMap<usize, Vec<CError>>) -> Lines {
        let mut lines = Lines::default();
        self.include(&mut lines);
        JUST.iter().for_each(|line| lines.add(None, line));
        for (i, c) in self.consts.iter().enumerate().filter(|(i, _)| !wrong.contains_key(i)) {
            lines.add(Some(Place::Const(i)), &c.question(i));
        }
        if self.has_fields() || self.has_asked_functions() {
            RULES.iter().flat_map(|rule| rule.lines()).for_each(|rule| lines.add(None, rule));
        }
        if self.has_asked_functions() {
            self.ask_for_functions(&mut lines, guesses);
        }
        if self.has_fields() {
            self.add_structs(&mut lines, guesses);
            for (i, s) in self.structs.iter().enumerate().filter(|(_, s)| s.is_asked()) {
                let number = self.consts.len() + i;
                if !wrong.contains_key(&number) {
                    s.add_question(&mut lines, i, number, guesses, &self.structs);
                }
            }
        }
        lines
    }

    /// The answers from the cache, if they can be `kept` ones, or from clang.
    fn ask(&self, settings: &Settings, release: bool, kept: bool) -> Result<(Answers, Origin), Problem> {
        let mut flags = flags(settings, Some(&self.folder));
        // The same level as for the C files of the program, because a header can ask for it.
        let level = if release { "-O2" } else { "-O0" };
        let more = [level, "-Wno-everything", "-ferror-limit=0", "-fno-caret-diagnostics", "-fno-lto"];
        flags.extend(more.map(str::to_string));
        let mut guesses = Guesses::default();
        let mut wrong = HashMap::new();
        let mut mistakes = Vec::new();
        let key = self.key(&self.questions(&guesses, &wrong).text);
        let cached = Object { end: "json", ..Object::new(&flags, &key, None)? };
        let list = cached.list();
        if kept
            && let Some(kept) = cached.find()
            && let Some(answers) = fs::read_to_string(&kept.path).ok().and_then(|text| Json::parse(&text).ok())
            && let Some(answers) = self.answers_in(&answers)
        {
            return Ok((answers, Origin { read: kept.read, list }));
        }

        let (made, warnings) = loop {
            let lines = self.questions(&guesses, &wrong);
            let source = Temporary::new(&lines.text)?;
            let errors = match cached.compile(&flags, &source.0)? {
                Ok(made) => {
                    let warnings = read_messages(&made.said, &source, &lines, &[": warning: ", SHOWN]);
                    break (made, warnings);
                }
                Err(said) => errors_in(&said, &source, &lines)?,
            };
            if let Some(error) = errors.iter().find(|error| matches!(error.place, None | Some(Place::Header))) {
                return Err(Problem::InProgram(vec![self.wrong_header(error, settings)]));
            }
            let (found_word, any) = self.improve_words(&mut guesses, &errors);
            if found_word {
                continue;
            }
            if any {
                // The rest is a consequence of those.
                let wrong = errors.iter().filter_map(|error| match error.place {
                    Some(Place::Struct(i)) => Some(self.wrong_struct(i, error)),
                    _ => None,
                });
                return Err(Problem::InProgram(wrong.collect()));
            }
            // The others can have a wrong type, and all mistakes come at once.
            let before = wrong.len() + guesses.not_by_name.len();
            for error in errors {
                let number = match error.place {
                    Some(Place::Const(i)) => i,
                    Some(Place::Field(i, _) | Place::Whole(i)) => self.consts.len() + i,
                    Some(Place::ByName(i)) => {
                        guesses.not_by_name.insert(i);
                        continue;
                    }
                    _ => continue,
                };
                wrong.entry(number).or_insert_with(Vec::new).push(error);
            }
            if wrong.len() + guesses.not_by_name.len() == before {
                return Err(Problem::from("clang didn't answer the questions about C".to_string()));
            }
        };
        if !wrong.is_empty() {
            mistakes = self.wrong_consts(&wrong, &cached, &flags)?;
            for (number, errors) in &wrong {
                if let Some(i) = number.checked_sub(self.consts.len()) {
                    mistakes.extend(self.structs[i].not_there(errors));
                }
            }
        }

        let object = fs::read(&made.object.0).map_err(|err| not_written(&made.object.0, &err))?;
        let texts = Texts::new(&warnings);
        let mut found = Answers::default();
        if self.has_asked_functions() {
            let read = Binary::read(object.clone());
            let needed = read.as_ref().map(Binary::needed).unwrap_or_default();
            found.by_name = self.called_by_name(&texts.functions, &needed);
        }
        let is_text = |number: usize| self.consts.get(number).is_some_and(|c| c.ty == Type::StrView);
        for (number, answer) in answers(&object, is_text) {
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
        let structs = self.structs.iter().filter(|s| s.is_asked()).count();
        if (found.consts.len(), found.layouts.len()) != (self.consts.len(), structs) {
            return Err(Problem::from("clang didn't answer the questions about C".to_string()));
        }
        let read = made.read.clone();
        if made.list.is_some() {
            fs::write(&made.object.0, found.to_json().to_string()).map_err(|err| not_written(&made.object.0, &err))?;
            cached.keep(made)?;
        }
        Ok((found, Origin { read, list }))
    }

    /// The constants without an answer, each with its first error. Another question to clang finds out what they are.
    fn wrong_consts(
        &self,
        wrong: &HashMap<usize, Vec<CError>>,
        cached: &Object,
        flags: &[String],
    ) -> Result<Vec<Diagnostic>, String> {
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
        let source = Temporary::new(&lines.text)?;
        let errors = match cached.compile(flags, &source.0)? {
            Ok(_) => Vec::new(),
            Err(said) => errors_in(&said, &source, &lines)?,
        };
        let types: HashMap<usize, String> = errors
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

fn value_to_json(value: &ConstVal) -> Json {
    match value {
        ConstVal::Bool(value) => Json::Bool(*value),
        ConstVal::StrView(text) => Json::Str(text.clone()),
        // A number in JSON can't be every `u64`, or NaN.
        ConstVal::Int(value, is_negative, _) => Json::Str(format!("{}{value}", if *is_negative { "-" } else { "" })),
        ConstVal::Float(value, _) => Json::Str(value.to_bits().to_string()),
        _ => Json::Null,
    }
}

/// The numbers one after the other, three for each field. The rest of the layout is in the declaration.
fn layout_to_json(layout: &CLayout) -> Json {
    let fields = layout.fields.iter().flat_map(|place| [place.at, place.size, place.align]);
    Json::Arr([layout.size, layout.align].into_iter().chain(fields).map(|n| Json::Num(n as f64)).collect())
}

/// The layout of a struct that is `declared` like this, with the numbers that `layout_to_json` has written.
fn layout_in(kept: &Json, declared: &CLayout) -> Option<CLayout> {
    let numbers = kept.as_arr().iter().map(Json::as_usize).collect::<Option<Vec<usize>>>()?;
    let (&[size, align], fields) = numbers.split_first_chunk::<2>()?;
    let (fields, rest) = fields.as_chunks::<3>();
    let fields = fields.iter().map(|&[at, size, align]| CPlace { at, size, align }).collect();
    rest.is_empty().then_some(CLayout { size, align, fields, ..*declared })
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

fn errors_in(said: &str, source: &Temporary, lines: &Lines) -> Result<Vec<CError>, String> {
    let errors = read_errors(said, source, lines);
    if errors.is_empty() {
        return Err(format!("clang couldn't read the C headers:\n{}", said.trim_end()));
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
    // clang can put texts in another place than numbers.
    found.sort_by_key(|(number, _)| *number);
    found
}
