//! The list of functions that led to a crash, with the place of each call.
//!
//! While a program runs, only the addresses are known where each function goes on. So the program has a table from those
//! addresses to names and places. `kr_calls_show` in the runtime reads it, and nothing else does: a program that doesn't
//! crash never touches it. The machine code is the same with and without it.
//!
//! The table comes about in four steps:
//!
//! 1. The code generator writes a [`mark`] in front of each call, with the number of the call in its function.
//! 2. clang describes in the object file which place in the C code each piece of machine code comes from. [`Pieces`]
//!    turns that into functions and numbers. It stays in the cache next to the object file, because it is the same if
//!    a function only moves to another line.
//! 3. [`Table`] puts in the names and lines. That goes into the program as data.
//! 4. Only the linker knows which functions are in the program, and where. [`Table::finish`] writes the table again with
//!    that.
//!
//! If something doesn't work, the program is still right. Then a crash shows no list, or a shorter one, and the build
//! says so with [`say_no_list`].

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;
use std::process::Command;
use std::sync::Once;

use crate::diagnostics::why;
use crate::ir::SHOW;
use crate::names::{with_shown_paths, without_impls};
use crate::objects::{self, Binary};
use crate::sha256::Sha256;
use crate::span::{SourceFile, Span};

/// clang's flags for a release build. They change nothing in the machine code. The order counts: `-gdwarf-4` alone
/// asks for much more.
pub const DESCRIBE: [&str; 2] = ["-gdwarf-4", "-gline-tables-only"];

/// Two reasons for [`say_no_list`].
pub const NOT_READ: &str = "the file that clang made can't be read";
pub const NOT_FINISHED: &str = "the list of its functions can't be written into it";

/// Says once that the program has no list. It works without, but whoever looks for a mistake later should know why.
pub fn say_no_list(why: &str) {
    static SAID: Once = Once::new();
    SAID.call_once(|| eprintln!("note: if this program crashes, it can't show which functions led to that: {why}"));
}

/// A function of the program.
pub struct Caller {
    pub c_name: String,
    /// As a reader knows it.
    pub name: String,
    /// Where its calls are. The first one has the number 1.
    pub calls: Vec<Span>,
    /// The C names of the functions in its code.
    pub uses: HashSet<String>,
}

/// The C names of the Kraken functions in a piece of C code.
pub fn functions_in(c: &str) -> HashSet<String> {
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let starts = c.match_indices("kr_").map(|(at, _)| at).filter(|at| !c[..*at].ends_with(is_word));
    let words = starts.map(|at| c[at..].split(|c| !is_word(c)).next().unwrap_or(""));
    words.filter_map(kraken_function).map(str::to_string).collect()
}

/// Leaves out the functions that the program can't get to from the ones in `used`. The linker leaves them out too.
pub fn only_used(callers: Vec<Caller>, used: HashSet<String>) -> Vec<Caller> {
    let places: HashMap<&str, usize> = callers.iter().enumerate().map(|(i, caller)| (caller.c_name.as_str(), i)).collect();
    let mut is_used = vec![false; callers.len()];
    let mut open: Vec<&String> = used.iter().collect();
    while let Some(name) = open.pop() {
        if let Some(i) = places.get(name.as_str()).copied().filter(|i| !is_used[*i]) {
            is_used[i] = true;
            open.extend(&callers[i].uses);
        }
    }
    callers.into_iter().zip(is_used).filter(|(_, is_used)| *is_used).map(|(caller, _)| caller).collect()
}

/// What the compiler knows about the program.
#[derive(Clone, Copy)]
pub struct Known<'a> {
    /// All functions of the program that are used.
    pub callers: &'a [Caller],
    /// The files, each with the position of its first byte.
    pub sources: &'a [(SourceFile, usize)],
}

/// Goes right before a call in the C code.
pub fn mark(number: usize) -> String {
    format!("/*@{number}*/")
}

/// The bytes that all marks in a piece of C code have together.
pub fn size_of_marks(c: &str) -> usize {
    c.split("/*@").skip(1).filter_map(|rest| rest.find("*/")).map(|number| number + "/*@*/".len()).sum()
}

/// The number in the mark that ends at a place in the C code, or 0.
fn number_before(line: &str, col: u32) -> u32 {
    let before = (col as usize).checked_sub(1).and_then(|end| line.get(..end));
    let mark = before.and_then(|text| text.strip_suffix("*/")).and_then(|text| text.rsplit_once("/*@"));
    mark.and_then(|(_, number)| number.parse().ok()).unwrap_or(0)
}

/// The C name of a Kraken function, if this is one. Loops can have a function of their own, and so can the inner part
/// of a function.
fn kraken_function(name: &str) -> Option<&str> {
    // clang can add something, as in `kr_fn_run.cold.1`.
    let name = name.split('.').next()?;
    let name = match name.strip_prefix("kr_loop_") {
        Some(rest) => rest.rsplit_once('_')?.0,
        None => name.strip_suffix("__noalias").unwrap_or(name),
    };
    let is_method = || name.strip_prefix("kr_m").is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()));
    (["kr_fn_", "kr_g_", "kr_test_"].iter().any(|start| name.starts_with(start)) || is_method()).then_some(name)
}

/// For each function in an object file, which calls a piece of machine code belongs to.
#[derive(Default, Debug, PartialEq)]
pub struct Pieces {
    names: Vec<String>,
    functions: Vec<Function>,
}

#[derive(Debug, PartialEq)]
struct Function {
    name: usize,
    size: u32,
    is_exact: bool,
    /// Where its first call ends, or 0.
    first_call: u32,
    pieces: Vec<Piece>,
}

/// The calls that led somewhere, the innermost first: the function that has the call, and its number. A function without
/// a name stands for others that nobody knows.
type Calls = Vec<(usize, u32)>;

#[derive(Debug, PartialEq)]
struct Piece {
    end: u32,
    calls: Calls,
}

/// Many calls are of these, and a crash never comes out of them. If the stack ends there, the list has the name of the
/// function without a place.
fn is_harmless(callee: &str) -> bool {
    // clang writes these calls itself.
    const CLANG: [&str; 5] = ["__bzero", "__memcpy_chk", "_Unwind_Resume", "bzero", "memset_pattern16"];
    const MEMORY: [&str; 7] = ["free", "memchr", "memcmp", "memcpy", "memmove", "memset", "kr_rt_free"];
    const OUTPUT: [&str; 7] = ["fputc", "fputs", "fwrite", "printf", "putc", "putchar", "puts"];
    MEMORY.contains(&callee) || OUTPUT.contains(&callee) || CLANG.contains(&callee)
}

/// The first line of the text in the cache. An older Kraken wrote it without some calls, so that one isn't read.
const FORMAT: &str = "calls 2\n";

impl Pieces {
    /// `c` is the text that the object file was made from.
    pub fn read(object: &Path, c: &str) -> Option<Self> {
        let binary = Binary::read(fs::read(object).ok()?)?;
        let lines: Vec<&str> = c.split('\n').collect();
        let mut out = Self::default();
        let mut numbers: HashMap<String, usize> = HashMap::new();
        let mut calls_of = |piece: &objects::Piece, names: &mut Vec<String>| -> Calls {
            let mut calls = Calls::new();
            for (i, place) in piece.places.iter().enumerate() {
                let Some(name) = kraken_function(place.function) else { continue };
                // clang has made one call out of several, and only knows a function that all of them are in. The line
                // can also be that of the function, and then the column is 0. The column can also be one from before.
                if i == 0 && (place.line == 0 || (place.col == 0 && piece.callee.is_some())) {
                    let gap = *numbers.entry(String::new()).or_insert_with(|| {
                        names.push(String::new());
                        names.len() - 1
                    });
                    calls.push((gap, 0));
                }
                let line = lines.get((place.line as usize).wrapping_sub(1)).copied().unwrap_or("");
                let number = number_before(line, place.col);
                let name = match numbers.get(name) {
                    Some(number) => *number,
                    None => {
                        names.push(name.to_string());
                        *numbers.entry(name.to_string()).or_insert(names.len() - 1)
                    }
                };
                // A function that calls the one for its own loop.
                if number > 0 || calls.last().is_none_or(|(last, _)| *last != name) {
                    calls.push((name, number));
                }
            }
            calls
        };
        for function in binary.functions()? {
            let own = kraken_function(function.name);
            let first_call = function.pieces.first().filter(|_| function.is_exact).map_or(0, |piece| piece.end);
            let mut pieces: Vec<Piece> = Vec::new();
            for piece in &function.pieces {
                if function.is_exact && piece.callee.is_some_and(is_harmless) {
                    continue;
                }
                // clang can move code that seldom runs into a function like `kr_fn_run.cold.1`, and call that. Then the
                // places are in that function already.
                let is_moved = piece.callee.is_some_and(|name| name.contains(".cold"));
                let calls = if is_moved { Calls::new() } else { calls_of(piece, &mut out.names) };
                let end = u32::try_from(piece.end).ok()?;
                match pieces.last_mut() {
                    Some(last) if !function.is_exact && last.calls == calls => last.end = end,
                    _ => pieces.push(Piece { end, calls }),
                }
            }
            if own.is_some() || pieces.iter().any(|piece| !piece.calls.is_empty()) {
                out.names.push(function.name.to_string());
                let (size, first_call) = (u32::try_from(function.size).ok()?, u32::try_from(first_call).ok()?);
                let name = out.names.len() - 1;
                out.functions.push(Function { name, size, is_exact: function.is_exact, first_call, pieces });
            }
        }
        Some(out)
    }

    /// Whether two functions with the same name have the same calls at the same places. They can be in two files.
    fn says_the_same(&self, function: usize, other: &Self, other_function: usize) -> bool {
        let (a, b) = (&self.functions[function], &other.functions[other_function]);
        let is_equal = |(a, b): (&Piece, &Piece)| {
            let is_call = |(a, b): (&(usize, u32), &(usize, u32))| a.1 == b.1 && self.names[a.0] == other.names[b.0];
            a.end == b.end && a.calls.len() == b.calls.len() && a.calls.iter().zip(&b.calls).all(is_call)
        };
        (a.size, a.is_exact, a.first_call, a.pieces.len()) == (b.size, b.is_exact, b.first_call, b.pieces.len())
            && a.pieces.iter().zip(&b.pieces).all(is_equal)
    }

    /// For the cache.
    pub fn to_text(&self) -> String {
        let mut out = String::from(FORMAT);
        for name in &self.names {
            out += &format!("n {name}\n");
        }
        for function in &self.functions {
            let is_exact = u8::from(function.is_exact);
            out += &format!("f {} {} {is_exact} {}\n", function.name, function.size, function.first_call);
            for piece in &function.pieces {
                out += &piece.end.to_string();
                for (name, number) in &piece.calls {
                    out += &format!(" {name}:{number}");
                }
                out.push('\n');
            }
        }
        out + "end\n"
    }

    pub fn from_text(text: &str) -> Option<Self> {
        let mut out = Self::default();
        for line in text.strip_prefix(FORMAT)?.strip_suffix("end\n")?.lines() {
            if let Some(name) = line.strip_prefix("n ") {
                out.names.push(name.to_string());
            } else if let Some(function) = line.strip_prefix("f ") {
                let numbers: Vec<u32> = function.split(' ').map(|word| word.parse().ok()).collect::<Option<_>>()?;
                let [name, size, is_exact, first_call] = numbers[..] else { return None };
                let (name, is_exact) = (name as usize, is_exact == 1);
                out.functions.push(Function { name, size, is_exact, first_call, pieces: Vec::new() });
            } else {
                let (end, rest) = line.split_once(' ').unwrap_or((line, ""));
                let call = |word: &str| {
                    let (name, number) = word.split_once(':')?;
                    Some((name.parse().ok()?, number.parse().ok()?))
                };
                let calls = rest.split_whitespace().map(call).collect::<Option<Calls>>()?;
                let piece = Piece { end: end.parse().ok()?, calls };
                out.functions.last_mut()?.pieces.push(piece);
            }
        }
        let is_right = |piece: &Piece| piece.calls.iter().all(|(name, _)| *name < out.names.len());
        out.functions.iter().all(|f| f.name < out.names.len() && f.pieces.iter().all(is_right)).then_some(out)
    }
}

/// In front of the table. The runtime looks for it.
const START: &[u8; 8] = b"krcalls1";
const HEAD: usize = START.len() + 4;
/// Each instruction starts at a multiple of this, so the table counts in steps of it.
const STEP: usize = if cfg!(target_arch = "aarch64") { 4 } else { 1 };
/// The section of the program with the table.
const SECTION: &str = if cfg!(target_os = "macos") { "__kr_calls" } else { SECTION_ON_LINUX };
const SECTION_ON_LINUX: &str = "kr_calls";

/// What goes into the program:
///
/// - `START`, and the count of functions in 4 bytes.
/// - For each function 8 bytes, in the order of their addresses: where it starts, counted from the start of the table,
///   and where its pieces are in the table.
/// - The names, the calls and the pieces. Everything here is a list of small numbers, each with seven bits in a byte.
///   To keep them small, a place is the distance back to it, or 0 if there is none.
///   - A name: the place of the name of its file, and the text with a 0 at the end.
///   - A call: the place of the name, the line, the column, and the place of the call that is next. Without a name, it
///     says that functions are missing here.
///   - The pieces of a function: its size, the place of its name, and 0 if they are not exact. If they are, 1 more than
///     the end of its first call. Then for each piece, how much further it ends, and what `call_after` says about its
///     innermost call. A 0 is at the end.
pub struct Table<'a> {
    objects: &'a [Pieces],
    known: Known<'a>,
    /// As the linker gets it. It has room for every function that can be in the program.
    bytes: Vec<u8>,
}

fn put(out: &mut Vec<u8>, mut n: usize) {
    while n >= 0x80 {
        out.push(n as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

/// In the pieces, a call is often close to the one before.
fn call_after(last: usize, call: usize) -> usize {
    match (call, call >= last) {
        (0, _) => 0,
        (_, true) => (call - last) * 2 + 1,
        (_, false) => (last - call) * 2,
    }
}

/// Writes the names and the calls, each only once.
struct Writer<'a> {
    out: Vec<u8>,
    sources: &'a [(SourceFile, usize)],
    files: HashMap<usize, usize>,
    names: HashMap<usize, usize>,
    calls: HashMap<(usize, usize, usize, usize), usize>,
}

impl Writer<'_> {
    fn file(&mut self, file: usize) -> usize {
        if let Some(at) = self.files.get(&file) {
            return *at;
        }
        let at = self.out.len();
        let name = self.sources.get(file).map_or("", |(source, _)| source.name.as_str());
        self.out.extend(name.bytes().filter(|byte| *byte != 0));
        self.out.push(0);
        self.files.insert(file, at);
        at
    }

    fn name(&mut self, caller: &Caller, number: usize) -> usize {
        if let Some(at) = self.names.get(&number) {
            return *at;
        }
        // Without a call that has a place, nothing reads the file.
        let file = caller.calls.iter().find_map(|at| self.place(*at)).map_or(0, |(file, ..)| file);
        let file_at = self.file(file);
        let at = self.out.len();
        put(&mut self.out, at - file_at);
        self.out.extend(caller.name.bytes().filter(|byte| *byte != 0));
        self.out.push(0);
        self.names.insert(number, at);
        at
    }

    /// The file, the line and the column.
    fn place(&self, at: Span) -> Option<(usize, usize, usize)> {
        // Code that the compiler makes has places after the end of all files.
        let is_in_a_file = self.sources.last().is_some_and(|(file, start)| at.start <= start + file.src.len());
        if !is_in_a_file || at == Span::default() {
            return None;
        }
        let file = self.sources.partition_point(|(_, start)| *start <= at.start).checked_sub(1)?;
        let (line, col) = self.sources[file].0.line_col(at.start - self.sources[file].1);
        Some((file, line, col))
    }

    /// The place of the last one, which is the innermost.
    fn calls(&mut self, calls: &[(Option<(&Caller, usize)>, u32)]) -> usize {
        let mut next = 0;
        for (function, call) in calls.iter().rev() {
            let Some((caller, number)) = function else {
                next = self.call(0, 0, 0, next);
                continue;
            };
            let place = (*call as usize).checked_sub(1).and_then(|i| self.place(*caller.calls.get(i)?));
            let (_, line, col) = place.unwrap_or((0, 0, 0));
            let name = self.name(caller, *number);
            next = self.call(name, line, col, next);
        }
        next
    }

    fn call(&mut self, name: usize, line: usize, col: usize, next: usize) -> usize {
        if let Some(at) = self.calls.get(&(name, line, col, next)) {
            return *at;
        }
        let at = self.out.len();
        let back = |to: usize| if to > 0 { at - to } else { 0 };
        for n in [back(name), line, col, back(next)] {
            put(&mut self.out, n);
        }
        self.calls.insert((name, line, col, next), at);
        at
    }
}

/// The name of a function as a reader knows it: `json.decode` for `json::decode`, and `task 1 in test "far away"` for
/// `task 1 in test#0`. Both versions of a `string` have the same name. `test_name` gives the name of a test.
pub fn shown_name<'a>(name: &str, test_name: impl Fn(usize) -> Option<&'a str>) -> String {
    let shown = |part: &str| with_shown_paths(without_impls(part).as_deref().unwrap_or(part)).replace("::", ".").replace(SHOW, "");
    let mut parts = name.split("test#");
    let mut out = shown(parts.next().unwrap_or_default());
    for part in parts {
        let (number, rest) = part.split_at(part.find(|c: char| !c.is_ascii_digit()).unwrap_or(part.len()));
        out += &match number.parse().ok().and_then(&test_name) {
            Some(test) => format!("test \"{test}\""),
            None => format!("test#{number}"),
        };
        out += &shown(rest);
    }
    out
}

/// Where a function is in the program.
#[derive(Clone, Copy, PartialEq, Debug)]
enum At {
    /// The linker left it out.
    Nowhere,
    Address(u64),
    /// Several functions have this name, and it isn't known which of them is here. The space up to the next one is known.
    OneOfThem(u64, u64),
}

/// Where each function of each file is, in the finished program.
///
/// A function can be in several files, under the same name: `placement.rs` makes a `static` one for each of them. The
/// linker puts the files one after the other in the order that it got them. So the first one belongs to the first file.
fn places(objects: &[Pieces], binary: &Binary) -> Vec<Vec<At>> {
    let addresses = binary.addresses();
    let mut same_name: HashMap<&str, Vec<(usize, usize)>> = HashMap::new();
    for (o, object) in objects.iter().enumerate() {
        for (f, function) in object.functions.iter().enumerate() {
            same_name.entry(&object.names[function.name]).or_default().push((o, f));
        }
    }
    let mut out: Vec<Vec<At>> = objects.iter().map(|object| vec![At::Nowhere; object.functions.len()]).collect();
    for (name, functions) in same_name {
        let Some(found) = addresses.get(name) else { continue };
        let size = |&(o, f): &(usize, usize)| u64::from(objects[o].functions[f].size);
        // The linker fills up the space to the next function, but only a little.
        let fits = |of, (_, room): &(u64, u64)| (size(of)..size(of) + 256).contains(room);
        let is_only_one = functions.len() == 1 && found.len() == 1;
        let is_in_order = found.len() == functions.len() && functions.iter().zip(found).all(|(of, at)| fits(of, at));
        let are_equal = || functions[1..].iter().all(|(o, f)| objects[*o].says_the_same(*f, &objects[functions[0].0], functions[0].1));
        let is_sure = is_only_one || is_in_order || (found.len() <= functions.len() && are_equal());
        for ((o, f), (address, room)) in functions.iter().zip(found) {
            out[*o][*f] = if is_sure { At::Address(*address) } else { At::OneOfThem(*address, *room) };
        }
    }
    out
}

impl<'a> Table<'a> {
    pub fn new(objects: &'a [Pieces], known: Known<'a>) -> Self {
        let everywhere: Vec<_> = objects.iter().map(|object| vec![At::Address(0); object.functions.len()]).collect();
        let mut bytes = Self::with(objects, known, &everywhere, 0).expect("no place is too far away");
        // Until `finish`, no function has a place.
        bytes[START.len()..HEAD].fill(0);
        Self { objects, known, bytes }
    }

    /// The table with the functions that are in the program. It starts at `table`.
    fn with(objects: &[Pieces], known: Known, places: &[Vec<At>], table: u64) -> Option<Vec<u8>> {
        let Known { callers, sources } = known;
        let numbers: HashMap<&str, usize> = callers.iter().enumerate().map(|(i, caller)| (caller.c_name.as_str(), i)).collect();
        let is_used = |object: &Pieces, function: &Function| {
            kraken_function(&object.names[function.name]).is_none_or(|name| numbers.contains_key(name))
        };
        let in_program = |(object, places): (&'_ Pieces, &'_ Vec<At>)| -> Vec<(usize, At)> {
            let functions = object.functions.iter().zip(places).enumerate();
            let found = functions.filter(|(_, (function, at))| **at != At::Nowhere && is_used(object, function));
            found.map(|(f, (_, at))| (f, *at)).collect()
        };
        let in_program: Vec<Vec<(usize, At)>> = objects.iter().zip(places).map(in_program).collect();
        let count: usize = in_program.iter().map(Vec::len).sum();
        let mut out = START.to_vec();
        out.extend((count as u32).to_le_bytes());
        out.resize(HEAD + count * 8, 0);
        let mut writer = Writer { out, sources, files: HashMap::new(), names: HashMap::new(), calls: HashMap::new() };
        let mut functions = Vec::with_capacity(count);
        for (object, here) in objects.iter().zip(&in_program) {
            let known: Vec<Option<usize>> = object.names.iter().map(|name| numbers.get(name.as_str()).copied()).collect();
            for (f, at) in here {
                let function = &object.functions[*f];
                let (address, size, is_known) = match *at {
                    At::Nowhere => continue,
                    At::Address(address) => (address, u64::from(function.size), true),
                    At::OneOfThem(address, room) => (address, room, false),
                };
                let own = kraken_function(&object.names[function.name]).and_then(|name| numbers.get(name));
                let own = own.map_or(0, |i| writer.name(&callers[*i], *i));
                let mut pieces = Vec::new();
                for piece in function.pieces.iter().filter(|_| is_known) {
                    let calls = piece.calls.iter().filter_map(|(name, call)| match known[*name] {
                        Some(i) => Some((Some((&callers[i], i)), *call)),
                        None => object.names[*name].is_empty().then_some((None, 0)),
                    });
                    pieces.push((piece.end as usize / STEP, writer.calls(&calls.collect::<Vec<_>>())));
                }
                let (at, out) = (writer.out.len(), &mut writer.out);
                functions.push((i32::try_from(address.wrapping_sub(table) as i64).ok()?, at as u32));
                put(out, usize::try_from(size).ok()?.div_ceil(STEP));
                put(out, if own > 0 { at - own } else { 0 });
                // If it isn't known which one it is, it has no calls here, and so each of them counts as unknown.
                let first_call = if is_known { function.first_call as usize / STEP } else { 0 };
                put(out, if function.is_exact || !is_known { first_call + 1 } else { 0 });
                let (mut last_end, mut last_call) = (0, at);
                for (end, calls) in pieces {
                    put(out, end - last_end);
                    put(out, call_after(last_call, calls));
                    last_end = end;
                    last_call = if calls > 0 { calls } else { last_call };
                }
                out.push(0);
            }
        }
        functions.sort_unstable();
        let mut out = writer.out;
        for (entry, (start, pieces)) in out[HEAD..].chunks_exact_mut(8).zip(functions) {
            entry[..4].copy_from_slice(&start.to_le_bytes());
            entry[4..].copy_from_slice(&pieces.to_le_bytes());
        }
        Some(out)
    }

    /// Gives the table to the linker, which needs a file for that. The error says why that file can't be written.
    pub fn link(self, file: &Path, command: &mut Command) -> Result<Self, String> {
        let failed = |err| format!("could not write `{}`: {}", file.display(), why(&err));
        if cfg!(target_os = "macos") {
            fs::write(file, &self.bytes).map_err(failed)?;
            // `-Wl,` would split a path with a comma in it.
            for word in ["-sectcreate", "__TEXT", SECTION] {
                command.args(["-Xlinker", word]);
            }
            command.arg("-Xlinker").arg(file);
        } else {
            fs::write(file, elf_with(&self.bytes)).map_err(failed)?;
            command.arg(file);
        }
        Ok(self)
    }

    /// Writes the table into the finished program again, now with only the functions that are in it, and where they start.
    ///
    /// Linux doesn't start a program that anything has open for writing ("Text file busy"). If another thread starts clang
    /// during this, that process has the program open too, until clang begins. No command of Kraken has such a thread now.
    /// If one ever builds and starts programs in several threads, this has to lock the file while it writes, and then
    /// wait for that lock with a second handle, as `write_script` does in the tests of `lsp_update.rs`.
    pub fn finish(&self, program: &Path) -> Option<()> {
        self.write_into(program, SECTION, cfg!(target_os = "macos"))
    }

    fn write_into(&self, program: &Path, section: &str, is_signed: bool) -> Option<()> {
        let binary = Binary::read(fs::read(program).ok()?)?;
        let (place, table) = binary.section(section)?;
        let mut new = Self::with(self.objects, self.known, &places(self.objects, &binary), table)?;
        let mut data = binary.into_data();
        if new.len() > place.len() || !data.get(place.clone())?.starts_with(START) {
            return None;
        }
        new.resize(place.len(), 0);
        data[place.clone()].copy_from_slice(&new);
        let hashes = if is_signed { new_hashes(&data, place.start, new.len())? } else { Vec::new() };
        let mut file = File::options().write(true).open(program).ok()?;
        for (at, bytes) in [(place.start, new)].into_iter().chain(hashes) {
            file.seek(SeekFrom::Start(at as u64)).ok()?;
            file.write_all(&bytes).ok()?;
        }
        Some(())
    }
}

/// macOS only starts a program if its signature is right. The linker already signed this one, with a hash for each
/// page of the file. These are the new hashes for the pages that changed.
fn new_hashes(data: &[u8], at: usize, len: usize) -> Option<Vec<(usize, Vec<u8>)>> {
    let little = |at: usize| Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?) as usize);
    let big = |at: usize| Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?) as usize);
    let mut command = 32;
    let mut signature = None;
    for _ in 0..little(16)? {
        if little(command)? == 0x1d {
            signature = Some(little(command + 8)?);
        }
        command += little(command + 4)?;
    }
    // On Intel processors it is not signed.
    let Some(start) = signature else { return Some(Vec::new()) };
    let mut out = Vec::new();
    for i in 0..big(start + 8)? {
        let part = start + big(start + 16 + i * 8)?;
        if big(part)? != 0xfade_0c02 {
            continue;
        }
        let (hashes, count, limit) = (big(part + 16)?, big(part + 28)?, big(part + 32)?);
        let [size, kind, _, page] = data.get(part + 36..part + 40)?.try_into().ok()?;
        // SHA-256
        if (size, kind) != (32, 2) || page > 20 {
            return None;
        }
        for number in at >> page..=(at + len - 1) >> page {
            if number >= count {
                return None;
            }
            let mut hash = Sha256::new();
            hash.update(data.get(number << page..((number + 1) << page).min(limit))?);
            out.push((part + hashes + number * 32, hash.finalize().to_vec()));
        }
    }
    Some(out)
}

/// An object file for Linux that has nothing but the table. `kr_calls_start` and `kr_calls_end` lead to it.
fn elf_with(table: &[u8]) -> Vec<u8> {
    const NAMES: &str = "\0kr_calls\0.symtab\0.strtab\0.note.GNU-stack\0kr_calls_start\0kr_calls_end\0";
    let name = |text: &str| NAMES.find(&format!("\0{text}\0")).unwrap() as u32 + 1;
    let machine: u16 = if cfg!(target_arch = "aarch64") { 183 } else { 62 };
    let padded = table.len().next_multiple_of(8);
    let symbols = 64 + padded;
    let names = symbols + 3 * 24;
    let headers = (names + NAMES.len()).next_multiple_of(8);

    let mut out = b"\x7fELF\x02\x01\x01".to_vec();
    out.resize(16, 0);
    out.extend([1u16, machine].iter().flat_map(|n| n.to_le_bytes()));
    out.extend(1u32.to_le_bytes());
    out.extend([0, 0, headers as u64].iter().flat_map(|n| n.to_le_bytes()));
    out.extend(0u32.to_le_bytes());
    // The sizes of the headers, and then five sections, with the names in the fourth.
    out.extend([64u16, 0, 0, 64, 5, 3].iter().flat_map(|n| n.to_le_bytes()));
    out.extend(table);
    out.resize(symbols + 24, 0);
    for (symbol, value) in [("kr_calls_start", 0), ("kr_calls_end", table.len() as u64)] {
        out.extend(name(symbol).to_le_bytes());
        // For all files of the program but not for others, and in the first section.
        out.extend([0x10, 2, 1, 0]);
        out.extend([value, 0].iter().flat_map(|n| n.to_le_bytes()));
    }
    out.extend(NAMES.bytes());
    out.resize(headers + 64, 0);
    let mut section = |title: &str, kind: u32, flags: u64, at: usize, len: usize, link: [u32; 2], align: u64, each: u64| {
        out.extend([name(title), kind].iter().flat_map(|n| n.to_le_bytes()));
        out.extend([flags, 0, at as u64, len as u64].iter().flat_map(|n| n.to_le_bytes()));
        out.extend(link.iter().flat_map(|n| n.to_le_bytes()));
        out.extend([align, each].iter().flat_map(|n| n.to_le_bytes()));
    };
    section(SECTION_ON_LINUX, 1, 2, 64, table.len(), [0, 0], 8, 0);
    section(".symtab", 2, 0, symbols, 3 * 24, [3, 1], 8, 24);
    section(".strtab", 3, 0, names, NAMES.len(), [0, 0], 1, 0);
    // Without this one, some linkers let the program run what is on the stack.
    section(".note.GNU-stack", 1, 0, headers, 0, [0, 0], 1, 0);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const SOURCE: &str = "fn third() { ask(7) }\nfn second() { third() }\nfn first() { second() }\n";
    const CODE: &str = "extern int kr_ask(int);
int kr_fn_ask(int x) { __asm__ volatile(\"\"); return x + 2; }
static inline int kr_fn_third(int x) { return /*@1*/kr_ask(x) * 3; }
static inline int kr_fn_second(int x) { return /*@1*/kr_fn_third(x + 1) + 1; }
__attribute__((noinline)) int kr_fn_first(int x) { return /*@1*/kr_fn_second(x * 2) + x; }
int kr_fn_by_value(int (*f)(int), int x) { return /*@1*/f(x) + 1; }
int helper(int x) { return kr_fn_first(x) + 1; }
";

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("kraken_calls_{name}_{}", std::process::id()));
            fs::create_dir_all(&folder).unwrap();
            Self(folder)
        }

        /// Compiles `CODE` for Linux or macOS, as in a release build.
        fn compile(&self, system: &str) -> PathBuf {
            self.compile_text(system, "code", CODE)
        }

        fn compile_text(&self, system: &str, name: &str, code: &str) -> PathBuf {
            let (source, object) = (self.0.join(format!("{name}.c")), self.0.join(format!("{name}.o")));
            fs::write(&source, code).unwrap();
            let mut clang = Command::new("clang");
            clang.arg(format!("--target={system}")).args(["-O3", "-c"]).args(DESCRIBE).arg(&source).arg("-o").arg(&object);
            let out = clang.output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            object
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn callers() -> Vec<Caller> {
        let caller = |name: &str, call: &str| {
            let at = SOURCE.find(call).unwrap();
            let calls = vec![Span::new(at, at + 1)];
            Caller { c_name: format!("kr_fn_{name}"), name: name.to_string(), calls, uses: HashSet::new() }
        };
        vec![caller("ask", "ask"), caller("third", "ask"), caller("second", "third() }"),
            caller("first", "second() }"), caller("by_value", "first")]
    }

    #[test]
    fn the_size_of_marks_is_theirs_alone() {
        let code = format!("x = {}kr_fn_a({}kr_fn_b(y)); /* no mark */", mark(12), mark(3));
        assert_eq!(size_of_marks(&code), mark(12).len() + mark(3).len());
        assert_eq!(size_of_marks("s = \"/*@\";"), 0);
    }

    #[test]
    fn a_mark_belongs_to_the_call_after_it() {
        let line = format!("    x = {}kr_fn_a({}kr_fn_b(y));", mark(12), mark(3));
        let col = |name: &str| line.find(name).unwrap() as u32 + 1;
        assert_eq!((number_before(&line, col("kr_fn_a")), number_before(&line, col("kr_fn_b"))), (12, 3));
        assert_eq!((number_before(&line, 5), number_before(&line, 0), number_before(&line, 500)), (0, 0, 0));
    }

    #[test]
    fn only_kraken_functions_have_a_name() {
        for (name, wanted) in [
            ("kr_fn_run", Some("kr_fn_run")),
            ("kr_fn_run.cold.1", Some("kr_fn_run")),
            ("kr_loop_kr_fn_run_2", Some("kr_fn_run")),
            ("kr_fn_run__noalias", Some("kr_fn_run")),
            ("kr_m3Box_area", Some("kr_m3Box_area")),
            ("kr_test_4", Some("kr_test_4")),
            ("kr_malloc", None),
            ("main", None),
        ] {
            assert_eq!(kraken_function(name), wanted, "{name}");
        }
    }

    #[test]
    fn the_text_in_the_cache_gives_the_same_pieces() {
        let folder = Folder::new("text");
        for system in ["arm64-apple-macosx", "x86_64-linux-gnu"] {
            let mut pieces = Pieces::read(&folder.compile(system), CODE).unwrap();
            pieces.functions[0].pieces.push(Piece { end: 900, calls: vec![(0, 1), (1, 0)] });
            pieces.functions[0].pieces.push(Piece { end: 910, calls: vec![] });
            let text = pieces.to_text();
            assert_eq!(Pieces::from_text(&text).unwrap(), pieces, "{system}");
            for wrong in [&text[..text.len() - 1], &text[..text.len() / 2], "", "4 0:0\nend\n", "f 0 9 1 0\nend\n",
                "n a\nf 0 9 1\nend\n", "n a\nf 0 9 1 0\n4 1:0\nend\n"]
            {
                assert_eq!(Pieces::from_text(wrong), None, "{wrong}");
                assert_eq!(Pieces::from_text(&format!("{FORMAT}{wrong}")), None, "{wrong}");
            }
            // As Kraken 0.5.1 wrote it, where some calls are missing.
            assert_eq!(Pieces::from_text(text.strip_prefix(FORMAT).unwrap()), None);
        }
    }

    /// Reads the table as the runtime does, for the place after a call.
    fn list(table: &[u8], start: u64, after: u64) -> Vec<String> {
        let u32_at = |at: usize| u32::from_le_bytes(table[at..at + 4].try_into().unwrap());
        let next = |at: &mut usize| {
            let (mut n, mut shift) = (0, 0);
            loop {
                let byte = table[*at];
                *at += 1;
                n |= usize::from(byte & 0x7f) << shift;
                shift += 7;
                if byte < 0x80 {
                    return n;
                }
            }
        };
        let text = |at: usize| String::from_utf8(table[at..].iter().copied().take_while(|b| *b != 0).collect()).unwrap();
        assert_eq!(&table[..8], START);
        let from = (after - 1) as i64 - start as i64;
        let places = (0..u32_at(8) as usize).map(|i| (i64::from(u32_at(HEAD + i * 8) as i32), u32_at(HEAD + i * 8 + 4)));
        let Some((function, pieces)) = places.filter(|(function, _)| *function <= from).max() else { return vec![] };
        let mut at = pieces as usize;
        let (size, _, first) = (next(&mut at) * STEP, next(&mut at), next(&mut at));
        assert!(((from - function) as usize) < size);
        let (mut end, mut call) = (0, pieces as usize);
        loop {
            let more = next(&mut at);
            if more == 0 {
                return vec![];
            }
            end += more * STEP;
            let what = next(&mut at);
            call = if what % 2 > 0 { call + what / 2 } else { call - what / 2 };
            let is_here = if first > 0 { end as i64 == from - function + 1 } else { end as i64 > from - function };
            if is_here {
                break;
            }
        }
        let mut out = Vec::new();
        loop {
            let mut at = call;
            let mut name = call - next(&mut at);
            let (line, col, far) = (next(&mut at), next(&mut at), next(&mut at));
            let file = name;
            let file = file - next(&mut name);
            out.push(format!("{} {}:{line}:{col}", text(name), text(file)));
            if far == 0 {
                return out;
            }
            call -= far;
        }
    }

    /// Linux on the kind of processor of this computer.
    const LINUX_HERE: &str = if cfg!(target_arch = "aarch64") { "aarch64-linux-gnu" } else { "x86_64-linux-gnu" };

    /// The linker that comes with Rust, for a program for Linux.
    fn linker() -> Option<Command> {
        let root = Command::new("rustc").args(["--print", "sysroot"]).output().unwrap().stdout;
        let root = PathBuf::from(String::from_utf8(root).unwrap().trim()).join("lib/rustlib");
        let tools = fs::read_dir(&root).unwrap().map(|folder| folder.unwrap().path().join("bin/rust-lld"));
        let Some(linker) = tools.into_iter().find(|file| file.is_file()) else {
            eprintln!("skipped, because this Rust has no rust-lld");
            return None;
        };
        let mut link = Command::new(linker);
        link.args(["-flavor", "gnu", "--gc-sections"]);
        // As the runtime does it. Without these, the linker leaves the table out.
        link.args(["-u", "kr_calls_start", "-u", "kr_calls_end"]);
        Some(link)
    }

    /// A function can be in several files with the same name, and then each of them has its own calls.
    #[test]
    fn functions_with_the_same_name_keep_their_own_calls() {
        let code = |own: &str, more: &str| {
            format!(
                "extern int kr_ask(int);
__attribute__((noinline)) static int kr_fn_second(int x) {{ {more}return /*@1*/kr_ask(x) * 3; }}
int kr_fn_{own}(int x) {{ return kr_fn_second(x + 1) + 1; }}
"
            )
        };
        let Some(mut link) = linker() else { return };
        let folder = Folder::new("same_name");
        let codes = [code("first", ""), code("by_value", &"x = x * 7 + kr_ask(x); ".repeat(90))];
        let objects = [folder.compile_text(LINUX_HERE, "one", &codes[0]), folder.compile_text(LINUX_HERE, "two", &codes[1])];
        let asks = folder.compile_text(LINUX_HERE, "asks", "int kr_ask(int x) { return x; }");
        let (callers, sources) = (callers(), [(SourceFile::new("a.kr", SOURCE), 0)]);
        let known = Known { callers: &callers, sources: &sources };
        let read = |i: usize| Pieces::read(&objects[i], &codes[i]).unwrap();
        let (pieces, wrong) = ([read(0), read(1)], [read(1), read(0)]);
        let (file, program) = (folder.0.join("table.o"), folder.0.join("program"));
        fs::write(&file, elf_with(&Table::new(&pieces, known).bytes)).unwrap();
        link.args(["-e", "kr_fn_first", "-u", "kr_fn_by_value"]).args(&objects).arg(&asks).arg(&file).arg("-o").arg(&program);
        let out = link.output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));

        let binary = Binary::read(fs::read(&program).unwrap()).unwrap();
        let found = binary.addresses()["kr_fn_second"].clone();
        assert_eq!(found.len(), 2, "{found:?}");
        // After the call with the mark, which is 6 bytes long. The others have none.
        let col = |i: usize| codes[i].lines().nth(1).unwrap().find("/*@1*/").unwrap() as u32 + 7;
        let end = |i: usize| {
            let object = Binary::read(fs::read(&objects[i]).unwrap()).unwrap();
            let functions = object.functions().unwrap();
            let second = functions.iter().find(|function| function.name == "kr_fn_second").unwrap();
            second.pieces.iter().find(|piece| piece.places[0].col == col(i)).unwrap().end
        };
        let lists = |pieces: &[Pieces]| {
            Table::new(pieces, known).write_into(&program, SECTION_ON_LINUX, false).unwrap();
            let (place, start) = binary.section(SECTION_ON_LINUX).unwrap();
            let bytes = fs::read(&program).unwrap();
            [0, 1].map(|i| list(&bytes[place.clone()], start, found[i].0 + end(i)))
        };
        assert_eq!(lists(&pieces), [["second a.kr:2:15"], ["second a.kr:2:15"]]);
        // Their sizes don't fit, so it isn't known which one is which.
        assert_eq!(lists(&wrong), [const { Vec::<String>::new() }; 2]);
    }

    /// The object file with the table is written by hand. This links it as on Linux, and reads the list from the finished
    /// program.
    #[test]
    fn a_program_for_linux_has_the_table() {
        let Some(mut link) = linker() else { return };
        let folder = Folder::new("linux");
        let object = folder.compile(LINUX_HERE);
        let (callers, sources) = (callers(), [(SourceFile::new("a.kr", SOURCE), 0)]);
        let known = Known { callers: &callers, sources: &sources };
        let pieces = [Pieces::read(&object, CODE).unwrap()];
        let table = Table::new(&pieces, known);
        let (file, program) = (folder.0.join("table.o"), folder.0.join("program"));
        fs::write(&file, elf_with(&table.bytes)).unwrap();
        link.args(["-e", "helper", "--defsym=kr_ask=kr_fn_ask", "-u", "kr_fn_by_value"]);
        let out = link.arg(&object).arg(&file).arg("-o").arg(&program).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));

        table.write_into(&program, SECTION_ON_LINUX, false).unwrap();
        let binary = Binary::read(fs::read(&program).unwrap()).unwrap();
        let (place, start) = binary.section(SECTION_ON_LINUX).unwrap();
        let addresses = binary.addresses();
        let address = |name: &str| addresses[name][0].0;
        assert_eq!(address("kr_calls_start"), start);
        assert_eq!(address("kr_calls_end"), start + place.len() as u64);
        // Where the calls end in the object file. The linker moves only whole functions.
        let object = Binary::read(fs::read(&object).unwrap()).unwrap();
        let functions = object.functions().unwrap();
        let bytes = fs::read(&program).unwrap();
        let after = |name: &str| {
            let function = functions.iter().find(|function| function.name == name).unwrap();
            let line = CODE.lines().position(|line| line.contains(&format!("{name}("))).unwrap() as u32 + 1;
            // The mark is 6 bytes long.
            let col = CODE.lines().nth(line as usize - 1).unwrap().find("/*@1*/").unwrap() as u32 + 7;
            let is_call = |piece: &&crate::objects::Piece| piece.places.last().is_some_and(|p| (p.line, p.col) == (line, col));
            let piece = function.pieces.iter().find(is_call).unwrap();
            address(name) + piece.end
        };
        let list = |name: &str| list(&bytes[place.clone()], start, after(name));
        assert_eq!(list("kr_fn_first"), ["third a.kr:1:14", "second a.kr:2:15", "first a.kr:3:14"]);
        assert_eq!(list("kr_fn_by_value"), ["by_value a.kr:3:4"]);
        // A file without the table stays as it is.
        assert_eq!(table.write_into(&folder.0.join("code.o"), SECTION_ON_LINUX, false), None);
    }
}
