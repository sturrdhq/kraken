//! The questions to clang about the structs of C that have fields in Kraken, and what its answers mean.
//!
//! An answer has the size of the struct, and for each field its place, its size and whether its type fits. The texts of
//! the types, and the names of all fields in C, are in messages. clang gives them for lines that are written for that.

use std::collections::HashMap;
use std::fmt::Write;

use super::ask::MARK;
use super::compare::{CError, CPart, Guesses, Lines, OneStruct, Place, is_name, kraken_type};
use crate::ast::fmt_type;
use crate::span::Diagnostic;
use crate::types::{CLayout, CPlace, MAX_ARRAY_BYTES, Type};

/// These lines come before the questions, and after the headers. A header can have macros with any name, so each name here
/// starts with `kr_` or `__`.
pub const RULES: &[&str] = &[
    "struct kr_type { int kr_n; };",
    "#pragma clang diagnostic warning \"-Wincompatible-pointer-types\"",
    "#pragma clang diagnostic warning \"-Wincompatible-function-pointer-types\"",
    SHOW,
];

/// clang calls a function like this one for each field that it shows, and says in a note which field that is. It also shows
/// the fields of parts without a name. An older clang can't do that, and then no field is shown.
const SHOW: &str = "#if __clang_major__ >= 16
#pragma clang diagnostic warning \"-Wuser-defined-warnings\"
__attribute__((__overloadable__)) int kr_show(const char *, ...);
__attribute__((__overloadable__)) int kr_show(const char *, const char *kr_in, const char *, const char *, ...)
    __attribute__((__diagnose_if__(__builtin_strcmp(kr_in, \"  \") == 0, \"a field\", \"warning\")));
#else
#define __builtin_dump_struct(kr_p, kr_show) ((void)0)
#endif";

/// What the note about a field starts with. After that comes `(\"%s%s %s = %d\n\", \"  \", \"int\", \"kind\", (p)->kind)`.
pub const SHOWN: &str = ": note: in call to printing function with arguments '";

const BY_HAND: &str = "read it with a small C function, in a file that `sources` in `[c]` inside `kraken.toml` names";

/// The largest alignment that the memory of a Kraken program has everywhere.
const MOST_ALIGN: usize = 16;

/// What `__builtin_classify_type` says about a `struct` and a `union`.
const POINTER: usize = 5;
const STRUCT: usize = 12;
const UNION: usize = 13;

/// What the messages say.
#[derive(Default)]
pub struct Texts {
    /// The type of each field, as it is written in the header, and without other names for types.
    types: HashMap<(usize, usize), [String; 2]>,
    /// The names of all fields that a struct has in C.
    names: HashMap<usize, Vec<String>>,
    /// The types of functions, without other names for types.
    pub functions: HashMap<usize, String>,
}

impl Texts {
    pub fn new(warnings: &[CError]) -> Texts {
        let mut texts = Texts::default();
        for warning in warnings {
            let text = &warning.message;
            let types = text.split_once("with an expression of type '").map(|(_, types)| {
                let types = types.strip_suffix("')").or_else(|| types.strip_suffix('\'')).unwrap_or(types);
                types.split_once("' (aka '").unwrap_or((types, types))
            });
            match warning.place {
                Some(Place::Field(i, k)) => {
                    let Some((written, plain)) = types else { continue };
                    texts.types.entry((i, k)).or_insert_with(|| [written.to_string(), plain.to_string()]);
                }
                Some(Place::ByName(i)) => texts.functions.extend(types.map(|(_, plain)| (i, plain.to_string()))),
                Some(Place::Whole(i)) if text.starts_with("(\"") => {
                    let name = text.split("\", \"").nth(3).and_then(|name| name.split('"').next());
                    texts.names.entry(i).or_default().extend(name.map(str::to_string));
                }
                _ => {}
            }
        }
        texts
    }
}

/// A C type from the text of a pointer to it: `int (*)[4]` is the type `int` four times.
struct Written {
    item: String,
    sizes: Vec<usize>,
}

impl Written {
    fn read(pointer: &str) -> Option<Written> {
        if let Some((item, sizes)) = pointer.split_once("(*)[") {
            let sizes = sizes.strip_suffix(']')?.split("][").map(|size| size.parse().ok()).collect::<Option<_>>()?;
            return Some(Written { item: item.trim_end().to_string(), sizes });
        }
        Some(Written { item: pointer.strip_suffix('*')?.trim_end().to_string(), sizes: Vec::new() })
    }

    fn show(&self) -> String {
        let sizes: String = self.sizes.iter().map(|size| format!("[{size}]")).collect();
        format!("{}{sizes}", self.item)
    }

    /// Whether this is an `enum`. Without a name for the `enum` itself, clang only shows the `typedef`.
    fn is_enum(&self) -> bool {
        self.item.starts_with("enum ")
            || is_name(&self.item) && !matches!(&self.item[..], "int" | "short" | "long" | "char" | "float" | "double")
    }
}

/// The condition in C that a value has this type.
fn is_type(value: &str, ty: &str) -> String {
    format!("__builtin_types_compatible_p(__typeof__({value}), {ty})")
}

impl OneStruct<'_> {
    /// Whether clang has to say where the fields are. The file that declares it asks for that.
    pub fn is_asked(&self) -> bool {
        self.layout.is_some() && self.used_as.is_none()
    }

    /// What the declaration says. Only a struct with fields is asked about.
    fn known(&self) -> &CLayout {
        self.layout.expect("a struct with fields")
    }

    /// Adds a variable with everything about this struct, which has the number `i` in the file.
    pub fn add_question(&self, lines: &mut Lines, i: usize, number: usize, guesses: &Guesses, all: &[OneStruct]) {
        let field = |name: &str| format!("((kr_struct_{i} *)0)->{name}");
        // Without a line of its own, a mistake in one of these would be in the wrong field.
        for (k, (name, ..)) in self.fields.iter().enumerate() {
            let line = format!("struct kr_type *kr_type_{i}_{k} = &{};", field(name));
            lines.add(Some(Place::Field(i, k)), &line);
        }
        let ty = format!(
            "struct {{ char kr_mark[16]; unsigned long long kr_i, kr_size, kr_align, kr_kind; \
             struct {{ unsigned long long kr_at, kr_size, kr_align, kr_fits, kr_kind; }} kr_fields[{}]; }}",
            self.fields.len()
        );
        let start = format!(
            "const {ty} kr_answer_{number} = {{ \"{MARK}\", {number}, sizeof(kr_struct_{i}), _Alignof(kr_struct_{i}), \
             __builtin_classify_type(*(kr_struct_{i} *)0), {{"
        );
        lines.add(Some(Place::Whole(i)), &start);
        for (k, (name, ty, _)) in self.fields.iter().enumerate() {
            let field = field(name);
            let is = |ty: &String| is_type(&field, ty);
            let [right, other] = guesses.types_of_field(ty, all);
            // A `typedef` can have an alignment of its own. The program has the one of the type itself.
            let plain = right.first().map_or("char", |ty| ty);
            let any = |types: &[String]| types.iter().map(is).chain(["0".to_string()]).collect::<Vec<_>>().join(" || ");
            let line = format!(
                "{{ __builtin_offsetof(kr_struct_{i}, {name}), sizeof({field}), _Alignof({plain}), \
                 ({}) ? 1 : ({}) ? 2 : 0, __builtin_classify_type({field}) }},",
                any(&right),
                any(&other)
            );
            lines.add(Some(Place::Field(i, k)), &line);
        }
        lines.add(None, "} };");
        // What C has more is only a question if the program says that this is everything.
        if !self.known().has_more {
            let line = format!("void kr_show_{i}(kr_struct_{i} *kr_p) {{ __builtin_dump_struct(kr_p, kr_show); }}");
            lines.add(Some(Place::Whole(i)), &line);
        }
    }

    /// The condition in C that is true as long as the struct has this layout, and fields of these types.
    pub fn is_same(&self, i: usize, layout: &CLayout, guesses: &Guesses, all: &[OneStruct]) -> String {
        let mut check = format!("sizeof(kr_struct_{i}) == {} && _Alignof(kr_struct_{i}) == {}", layout.size, layout.align);
        for ((name, ty, _), place) in self.fields.iter().zip(&layout.fields) {
            let types = guesses.types_of_field(ty, all).concat();
            let types = types.iter().map(|ty| is_type(&format!("((kr_struct_{i} *)0)->{name}"), ty));
            let types = types.collect::<Vec<_>>().join(" || ");
            write!(check, " && __builtin_offsetof(kr_struct_{i}, {name}) == {} && ({types})", place.at).unwrap();
        }
        check
    }

    /// The same for a struct of another file. The headers here can have other names for the structs in it and behind its
    /// pointers. So this goes through everything that is in it, and a pointer only has to be some pointer.
    pub fn is_same_elsewhere(&self, i: usize, layout: &CLayout, guesses: &Guesses) -> String {
        let mut check = format!("sizeof(kr_struct_{i}) == {} && _Alignof(kr_struct_{i}) == {}", layout.size, layout.align);
        for CPart { path, ty, at, size } in &self.parts {
            let field = format!("((kr_struct_{i} *)0)->{path}");
            write!(check, " && __builtin_offsetof(kr_struct_{i}, {path}) == {at} && sizeof({field}) == {size}").unwrap();
            if ty.is_c_pointer() {
                // For C, a list is also a pointer here, but nothing can be turned into a list.
                write!(check, " && __builtin_classify_type((__typeof__({field}))0) == {POINTER}").unwrap();
            } else if matches!(ty, Type::Int(_) | Type::Float(_) | Type::Bool) {
                let types = guesses.types_of_field(ty, &[]).concat();
                let types = types.iter().map(|ty| is_type(&field, ty)).collect::<Vec<_>>().join(" || ");
                write!(check, " && ({types})").unwrap();
            }
        }
        check
    }

    /// The layout in the answer, or everything that is wrong. `i` is the number of the struct in the file.
    pub fn read(&self, i: usize, answer: &[u8], texts: &Texts, all: &[OneStruct]) -> Result<CLayout, Vec<Diagnostic>> {
        let number = |at: usize| {
            answer.get(at * 8..at * 8 + 8).map_or(0, |bytes| u64::from_le_bytes(bytes.try_into().unwrap()) as usize)
        };
        let (size, align, kind) = (number(0), number(1), number(2));
        let CLayout { is_union, has_more, .. } = *self.known();
        let name = &self.decl.name;
        let wrong = |what: &str| {
            Diagnostic::error(format!("`{}` {what} in C", name.name), name.span).with_code("c-declaration")
        };
        if kind != if is_union { UNION } else { STRUCT } {
            return Err(vec![match kind {
                UNION => wrong("is a `union`").with_help(format!("write `union {} {{ … }}`", name.name)),
                STRUCT => wrong("is a `struct`").with_help(format!("write `struct {} {{ … }}`", name.name)),
                _ => wrong(if is_union { "is no `union`" } else { "is no `struct`" }).with_help(BY_HAND),
            }]);
        }
        if size == 0 {
            return Err(vec![wrong("has nothing in it").with_help("leave it out")]);
        }
        if size > MAX_ARRAY_BYTES {
            let word = if is_union { "union" } else { "struct" };
            let what = format!("is too large for the stack ({size} bytes, limit is {MAX_ARRAY_BYTES})");
            let found = Diagnostic::error(format!("{word} `{}` {what}", name.name), name.span).with_code("type-size");
            return Err(vec![found.with_help(format!("write only `{word} {}`, and use it with a pointer", name.name))]);
        }
        let field = |k: usize| [0, 1, 2, 3, 4].map(|part| number(3 + k * 5 + part));
        let places = (0..self.fields.len()).map(|k| {
            let [at, size, align, ..] = field(k);
            CPlace { at, size, align }
        });
        let layout = CLayout { is_union, has_more, size, align, fields: places.collect() };

        let mut wrong = Vec::new();
        for k in 0..self.fields.len() {
            let [_, _, _, fits, kind] = field(k);
            let text = texts.types.get(&(i, k));
            let is_enum = || text.and_then(|[_, plain]| Written::read(plain)).is_some_and(|ty| ty.is_enum());
            if fits != 1 && !(fits == 2 && is_enum()) {
                wrong.push(self.wrong_type(k, text, kind, all));
            }
        }
        wrong.extend(self.missing(i, texts));
        if wrong.is_empty() {
            wrong.extend(self.odd_place(&layout));
        }
        if wrong.is_empty() { Ok(layout) } else { Err(wrong) }
    }

    /// A field with another type in C.
    fn wrong_type(&self, k: usize, text: Option<&[String; 2]>, kind: usize, all: &[OneStruct]) -> Diagnostic {
        let field = &self.decl.fields[k];
        let name = &field.name.name;
        let message = format!("`{name}` is different in \"{}\"", self.header.name);
        let found = Diagnostic::error(message, field.ty.span).with_code("c-declaration");
        if let Some([written, _]) = text.filter(|[_, plain]| plain.contains("(**)(")) {
            let found = found.with_primary_label(format!("C has `{}`", written.replace("(**)(", "(*)(")));
            return found.with_note("Kraken can't have a pointer to a function in a struct yet").with_help(BY_HAND);
        }
        let types = text.and_then(|[written, plain]| Some((Written::read(written)?, Written::read(plain)?)));
        let Some((written, plain)) = types else {
            return match text {
                Some([written, _]) => {
                    found.with_note(format!("in C, a pointer to it is a `{written}`")).with_help(BY_HAND)
                }
                None => found.with_help(BY_HAND),
            };
        };
        // `union (unnamed union at sound.h:3:5)`
        if let Some((word, _)) = plain.item.split_once(" (") {
            let found = found.with_primary_label(format!("C has a type without a name here: `{word} {{ … }}`"));
            let is_number = word == "enum" && plain.sizes.is_empty() && !plain.item.contains('*');
            return found.with_help(if is_number { format!("write `{name}: i32`") } else { BY_HAND.to_string() });
        }
        let found = found.with_primary_label(format!("C has `{}`", written.show()));

        // A typedef can be an array, too.
        let item = if written.sizes == plain.sizes { &written.item } else { &plain.item };
        let struct_name = ["struct ", "union "].iter().find_map(|word| plain.item.strip_prefix(word));
        let by_itself = [STRUCT, UNION].contains(&kind) && plain.sizes.is_empty();
        let mut ty = if let (Some(name), false) = (struct_name.or(by_itself.then_some(item)), plain.item.contains('*'))
        {
            let name = if is_name(item) { item } else { name };
            let Some(known) = all.iter().find(|s| s.decl.name.name == *name) else {
                let word = if kind == UNION || plain.item.starts_with("union ") { "union" } else { "struct" };
                let own = &field.name.name;
                return found
                    .with_help(format!("add `{word} {name}` with its fields to the block, and write `{own}: {name}`"));
            };
            known.used_as.map_or(name.to_string(), fmt_type)
        } else {
            let Some(mut ty) = kraken_type(item, &plain.item, false, &mut Vec::new()) else {
                return found.with_note("Kraken can't use this type yet").with_help(BY_HAND);
            };
            // `char` has a sign on some computers only. As text it is always `u8`.
            if plain.item == "char" {
                ty = "u8".to_string();
            }
            // Whether it can be null doesn't matter: C can always write that into a field.
            if ty.starts_with('*') {
                ty.push('?');
            }
            ty
        };
        for size in plain.sizes.iter().rev() {
            ty = format!("[{ty}; {size}]");
        }
        // The two are different, but not in a way that this text shows.
        if ty == fmt_type(&field.ty) {
            return found.with_note("Kraken can't use this type yet").with_help(BY_HAND);
        }
        found.with_help(format!("write `{name}: {ty}`"))
    }

    /// Whether C has fields that aren't here.
    fn missing(&self, i: usize, texts: &Texts) -> Option<Diagnostic> {
        if self.known().has_more {
            return None;
        }
        let name = &self.decl.name;
        let start = |message: String| Diagnostic::error(message, name.span).with_code("c-declaration");
        let all = texts.names.get(&i).map_or(&[][..], |names| names);
        if self.fields.iter().any(|(own, ..)| !all.contains(own)) {
            let found = start(format!("this clang can't say which fields `{}` has", name.name));
            return Some(found.with_help("use clang 16 or a newer one, or write `..` after the last field"));
        }
        let is_here = |name: &&String| self.fields.iter().any(|(own, ..)| own == *name);
        let mut more: Vec<String> = all.iter().filter(|name| !is_here(name)).map(|name| format!("`{name}`")).collect();
        if more.len() > 3 {
            more.splice(2.., [format!("{} more", more.len() - 2)]);
        }
        let last = more.pop()?;
        let before = if more.is_empty() { String::new() } else { format!("{} and ", more.join(", ")) };
        let found = start(format!("`{}` has more fields in C: {before}{last}", name.name));
        Some(found.with_help("write `..` after the last field if the program doesn't need them"))
    }

    /// Fields in places where Kraken can't have them.
    fn odd_place(&self, layout: &CLayout) -> Option<Diagnostic> {
        let name = &self.decl.name;
        let start = |message: String, k: usize| {
            Diagnostic::error(message, self.decl.fields[k].name.span).with_code("c-declaration").with_help(BY_HAND)
        };
        if layout.align > MOST_ALIGN {
            let message = format!("`{}` has to start at a multiple of {} in memory", name.name, layout.align);
            let found = Diagnostic::error(message, name.span).with_code("c-declaration");
            return Some(found.with_note(format!("Kraken can do that up to {MOST_ALIGN}")).with_help(BY_HAND));
        }
        let mut order: Vec<(usize, &CPlace)> = layout.fields.iter().enumerate().collect();
        order.sort_by_key(|(_, place)| place.at);
        let pairs = if layout.is_union { &[][..] } else { &order };
        for pair in pairs.windows(2) {
            let ((first, before), (second, place)) = (pair[0], pair[1]);
            if before.at + before.size > place.at {
                let (first, second) = (first.min(second), first.max(second));
                let [one, two] = [first, second].map(|k| &self.decl.fields[k].name);
                let found = start(format!("`{}` is in the same place as `{}` in C", two.name, one.name), second);
                return Some(found.with_label(one.span, "the other field"));
            }
        }
        let (k, _) = order.into_iter().find(|(_, place)| place.at % place.align != 0 || place.align > layout.align)?;
        let field = &self.decl.fields[k].name.name;
        let mut found = start(format!("`{field}` can be in an odd place in memory in C"), k);
        found.notes.push("a number has to start at a multiple of its size".to_string());
        Some(found)
    }

    /// What `errors` say about a struct that clang couldn't answer.
    pub fn not_there(&self, errors: &[CError]) -> Vec<Diagnostic> {
        let name = &self.decl.name;
        if errors.iter().any(|error| error.message.contains("incomplete type 'kr_struct")) {
            let message = format!("the header doesn't say what is in `{}`", name.name);
            let found = Diagnostic::error(message, name.span).with_code("c-declaration");
            return vec![found.with_help(format!("write only `struct {}`, and use it with a pointer", name.name))];
        }
        let mut found = Vec::new();
        for (k, field) in self.decl.fields.iter().enumerate() {
            let is_here = |error: &&CError| matches!(error.place, Some(Place::Field(_, at)) if at == k);
            let Some(error) = errors.iter().find(is_here) else { continue };
            let own = &field.name;
            let start = |message: String| Diagnostic::error(message, own.span).with_code("c-declaration");
            found.push(if error.message.starts_with("no member named") {
                let help = match &error.similar {
                    Some(similar) => format!("did you mean `{similar}`?"),
                    None => format!("check its name, and that it is in `{}` itself", name.name),
                };
                start(format!("`{}` has no field `{}` in C", name.name, own.name)).with_help(help)
            } else if error.message.contains("bit-field") {
                start(format!("`{}` is only some bits of a number in C", own.name)).with_help(BY_HAND)
            } else if error.message.contains("incomplete type") {
                start(format!("`{}` is an array without a length in C", own.name)).with_help(BY_HAND)
            } else {
                start(format!("`{}` can't be a field here", own.name)).with_note(format!("clang: {}", error.message))
            });
        }
        if found.is_empty()
            && let Some(error) = errors.first()
        {
            let message = format!("clang can't say where the fields of `{}` are", name.name);
            let shown = Diagnostic::error(message, name.span).with_code("c-declaration");
            found.push(shown.with_note(format!("clang: {}", error.message)));
        }
        found
    }
}
