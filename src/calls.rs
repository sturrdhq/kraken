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
//! 4. Only the linker knows where each function is. [`Table::finish`] writes that into the finished program.
//!
//! If something doesn't work, the program is still right. Then a crash shows no list, or a shorter one.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;
use std::process::Command;

use crate::names::without_impls;
use crate::objects::{Binary, Place};
use crate::parallel_build::Sha256;
use crate::span::{SourceFile, Span};

/// clang's flags for a release build. They change nothing in the machine code. The order counts: `-gdwarf-4` alone
/// asks for much more.
pub const DESCRIBE: [&str; 2] = ["-gdwarf-4", "-gline-tables-only"];

/// A function of the program.
pub struct Caller {
    pub c_name: String,
    /// As a reader knows it.
    pub name: String,
    /// Where its calls are. The first one has the number 1.
    pub calls: Vec<Span>,
    /// It has a table with the places of its checks, `kr_at_` and the C name.
    pub has_checks: bool,
}

/// What the compiler knows about the program.
#[derive(Clone, Copy)]
pub struct Known<'a> {
    pub callers: &'a [Caller],
    /// The files, each with the position of its first byte.
    pub sources: &'a [(SourceFile, usize)],
}

/// Goes right before a call in the C code.
pub fn mark(number: usize) -> String {
    format!("/*@{number}*/")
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

/// The calls that led somewhere, the innermost first: the function that has the call, and its number.
type Calls = Vec<(usize, u32)>;

#[derive(Debug, PartialEq)]
struct Piece {
    end: u32,
    calls: Calls,
    /// For a call of a function that says why the program crashes: the other functions that the crash can be in. The
    /// check that failed knows which one it is.
    maybe: Vec<Calls>,
}

/// Many calls are of these, and a crash never comes out of them. If the stack ends there, the list has the name of the
/// function without a place.
fn is_harmless(callee: &str) -> bool {
    const MEMORY: [&str; 7] = ["free", "memchr", "memcmp", "memcpy", "memmove", "memset", "kr_rt_free"];
    const OUTPUT: [&str; 7] = ["fputc", "fputs", "fwrite", "printf", "putc", "putchar", "puts"];
    MEMORY.contains(&callee) || OUTPUT.contains(&callee)
}

impl Pieces {
    /// `c` is the text that the object file was made from.
    pub fn read(object: &Path, c: &str) -> Option<Self> {
        let binary = Binary::read(fs::read(object).ok()?)?;
        let lines: Vec<&str> = c.split('\n').collect();
        let mut out = Self::default();
        let mut numbers: HashMap<String, usize> = HashMap::new();
        let mut calls_of = |places: &[Place], names: &mut Vec<String>| {
            let mut calls = Calls::new();
            for place in places {
                let Some(name) = kraken_function(place.function) else { continue };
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
                let calls = calls_of(if is_moved { &[] } else { &piece.places }, &mut out.names);
                let mut maybe: Vec<Calls> = Vec::new();
                if piece.callee.is_some_and(|name| name.starts_with("kr_panic") || name.starts_with("kr_rt_panic")) {
                    let is_kraken = |places: &&Vec<Place>| kraken_function(places[0].function).is_some();
                    maybe.extend(piece.maybe.iter().filter(is_kraken).map(|places| calls_of(places, &mut out.names)));
                    maybe.sort_unstable();
                    maybe.dedup();
                }
                // Without a piece, the list has the name of the function anyway.
                let says_nothing = match calls[..] {
                    [] => own.is_none(),
                    [(name, 0)] => Some(out.names[name].as_str()) == own && maybe.is_empty(),
                    _ => false,
                };
                let end = u32::try_from(piece.end).ok()?;
                match pieces.last_mut() {
                    Some(last) if !function.is_exact && last.calls == calls => last.end = end,
                    _ if function.is_exact && says_nothing => {}
                    _ => pieces.push(Piece { end, calls, maybe }),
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

    /// For the cache.
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        for name in &self.names {
            out += &format!("n {name}\n");
        }
        for function in &self.functions {
            let is_exact = u8::from(function.is_exact);
            out += &format!("f {} {} {is_exact} {}\n", function.name, function.size, function.first_call);
            for piece in &function.pieces {
                out += &piece.end.to_string();
                for (i, calls) in std::iter::once(&piece.calls).chain(&piece.maybe).enumerate() {
                    out += if i > 0 { " |" } else { "" };
                    for (name, number) in calls {
                        out += &format!(" {name}:{number}");
                    }
                }
                out.push('\n');
            }
        }
        out + "end\n"
    }

    pub fn from_text(text: &str) -> Option<Self> {
        let mut out = Self::default();
        for line in text.strip_suffix("end\n")?.lines() {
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
                let calls = |part: &str| part.split_whitespace().map(call).collect::<Option<Calls>>();
                let mut all = rest.split('|').map(calls).collect::<Option<Vec<Calls>>>()?;
                let piece = Piece { end: end.parse().ok()?, calls: all.remove(0), maybe: all };
                out.functions.last_mut()?.pieces.push(piece);
            }
        }
        let is_known = |calls: &Calls| calls.iter().all(|(name, _)| *name < out.names.len());
        let is_right = |piece: &Piece| is_known(&piece.calls) && piece.maybe.iter().all(is_known);
        out.functions.iter().all(|f| f.name < out.names.len() && f.pieces.iter().all(is_right)).then_some(out)
    }
}

/// In front of the table. The runtime looks for it.
const START: &[u8; 8] = b"krcalls1";
const HEAD: usize = START.len() + 8;
/// Each instruction starts at a multiple of this, so the table counts in steps of it.
const STEP: usize = if cfg!(target_arch = "aarch64") { 4 } else { 1 };
/// The section of the program with the table.
const SECTION: &str = if cfg!(target_os = "macos") { "__kr_calls" } else { SECTION_ON_LINUX };
const SECTION_ON_LINUX: &str = "kr_calls";

/// What goes into the program:
///
/// - `START`, the count of functions and the count of functions with checks, in 4 bytes each.
/// - For each function 8 bytes, in the order of their addresses: where it starts, counted from the start of the table,
///   and where its pieces are in the table.
/// - For each function with checks the same: where the places of its checks start, and where its name is. If each crash
///   knows its function without that, there are none.
/// - The names, the calls and the pieces. Everything here is a list of small numbers, each with seven bits in a byte.
///   To keep them small, a place is the distance back to it, or 0 if there is none.
///   - A name: the place of the name of its file, and the text with a 0 at the end.
///   - A call: the place of the name, the line, the column, and the place of the call that is next.
///   - The pieces of a function: its size, the place of its name, and 0 if they are not exact. If they are, 1 more than
///     the end of its first call. Then for each piece, how much further it ends, and twice what `call_after` says about
///     its innermost call, or 0. If the crash can be in several functions, it is 1 more, and after it come their count
///     and the place of the innermost call for each. If one of them is there twice, nobody knows how it was called, so
///     the calls that are the same for all come after a call without a name. A 0 is at the end.
pub struct Table {
    bytes: Vec<u8>,
    /// The names for the linker, each with the place of its pieces.
    functions: Vec<(String, u32)>,
    /// The same for the places of the checks, each with the place of the name.
    checks: Vec<(String, u32)>,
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
    fn calls(&mut self, calls: &[(&Caller, usize, u32)]) -> usize {
        let mut next = 0;
        for (caller, number, call) in calls.iter().rev() {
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

    /// One of several functions that a crash can be in. `after` are the calls that all of them have.
    fn unclear(&mut self, (caller, number): (&Caller, usize), after: usize) -> usize {
        let gap = self.call(0, 0, 0, after);
        let name = self.name(caller, number);
        self.call(name, 0, 0, gap)
    }
}

/// The name of a function as a reader knows it: `json.decode` for `json::decode`.
pub fn shown_name(name: &str) -> String {
    without_impls(name).as_deref().unwrap_or(name).replace("::", ".")
}

impl Table {
    pub fn new(objects: &[Pieces], known: Known) -> Self {
        let Known { callers, sources } = known;
        let numbers: HashMap<&str, usize> = callers.iter().enumerate().map(|(i, caller)| (caller.c_name.as_str(), i)).collect();
        let count: usize = objects.iter().map(|object| object.functions.len()).sum();
        let is_unclear = |function: &Function| function.pieces.iter().any(|piece| !piece.maybe.is_empty());
        let has_unclear = objects.iter().flat_map(|object| &object.functions).any(is_unclear);
        let with_checks: Vec<usize> =
            (0..callers.len()).filter(|i| has_unclear && callers[*i].has_checks).collect();
        let mut out = START.to_vec();
        out.resize(HEAD + (count + with_checks.len()) * 8, 0);
        let mut writer = Writer { out, sources, files: HashMap::new(), names: HashMap::new(), calls: HashMap::new() };
        let name = |i: usize| (format!("kr_at_{}", callers[i].c_name), writer.name(&callers[i], i) as u32);
        let checks = with_checks.into_iter().map(name).collect();
        let mut functions = Vec::with_capacity(count);
        for object in objects {
            let known: Vec<Option<usize>> = object.names.iter().map(|name| numbers.get(name.as_str()).copied()).collect();
            for function in &object.functions {
                let own = kraken_function(&object.names[function.name]).and_then(|name| numbers.get(name));
                let own = own.map_or(0, |i| writer.name(&callers[*i], *i));
                let mut pieces = Vec::new();
                for piece in &function.pieces {
                    let known_ones = |calls: &Calls| -> Vec<(&Caller, usize, u32)> {
                        calls.iter().filter_map(|(name, call)| known[*name].map(|i| (&callers[i], i, *call))).collect()
                    };
                    let calls = writer.calls(&known_ones(&piece.calls));
                    if calls == 0 && function.is_exact && own == 0 {
                        continue;
                    }
                    let mut maybe: Vec<(usize, usize)> = Vec::new();
                    for one in &piece.maybe {
                        let one = known_ones(one);
                        let Some((caller, number, _)) = one.first() else { continue };
                        match maybe.iter_mut().find(|(other, _)| other == number) {
                            Some((_, place)) => *place = writer.unclear((caller, *number), calls),
                            None => maybe.push((*number, writer.calls(&one))),
                        }
                    }
                    pieces.push((piece.end as usize / STEP, calls, maybe));
                }
                let (at, out) = (writer.out.len(), &mut writer.out);
                functions.push((object.names[function.name].clone(), at as u32));
                put(out, (function.size as usize).div_ceil(STEP));
                put(out, if own > 0 { at - own } else { 0 });
                put(out, if function.is_exact { function.first_call as usize / STEP + 1 } else { 0 });
                let (mut last_end, mut last_call) = (0, at);
                for (end, calls, maybe) in pieces {
                    put(out, end - last_end);
                    put(out, call_after(last_call, calls) * 2 + usize::from(!maybe.is_empty()));
                    last_end = end;
                    last_call = if calls > 0 { calls } else { last_call };
                    if !maybe.is_empty() {
                        put(out, maybe.len());
                        for (_, place) in maybe {
                            put(out, at - place);
                        }
                    }
                }
                out.push(0);
            }
        }
        Self { bytes: writer.out, functions, checks }
    }

    /// Gives the table to the linker, which needs a file for that.
    pub fn link(self, file: &Path, command: &mut Command) -> Option<Self> {
        if cfg!(target_os = "macos") {
            fs::write(file, &self.bytes).ok()?;
            let mut arg = std::ffi::OsString::from(format!("-Wl,-sectcreate,__TEXT,{SECTION},"));
            arg.push(file);
            command.arg(arg);
        } else {
            fs::write(file, elf_with(&self.bytes)).ok()?;
            command.arg(file);
        }
        Some(self)
    }

    /// Writes into the finished program where each function starts.
    pub fn finish(&self, program: &Path) -> Option<()> {
        self.write_into(program, SECTION, cfg!(target_os = "macos"))
    }

    fn write_into(&self, program: &Path, section: &str, is_signed: bool) -> Option<()> {
        let binary = Binary::read(fs::read(program).ok()?)?;
        let (place, table) = binary.section(section)?;
        let addresses = binary.addresses();
        // What isn't used is not in the program.
        let sorted = |all: &[(String, u32)]| -> Option<Vec<(i32, u32)>> {
            let found = all.iter().filter_map(|(name, place)| Some((addresses.get(name.as_str())?, *place)));
            let start = |addr: &u64| i32::try_from(addr.wrapping_sub(table) as i64).ok();
            let mut found = found.map(|(addr, place)| Some((start(addr)?, place))).collect::<Option<Vec<_>>>()?;
            found.sort_unstable();
            Some(found)
        };
        let (functions, checks) = (sorted(&self.functions)?, sorted(&self.checks)?);
        let mut new: Vec<u8> = [functions.len(), checks.len()].iter().flat_map(|n| (*n as u32).to_le_bytes()).collect();
        for (start, place) in functions.iter().chain(&checks) {
            new.extend(start.to_le_bytes());
            new.extend(place.to_le_bytes());
        }
        let at = place.start + START.len();
        let mut data = binary.into_data();
        if place.len() < HEAD + (self.functions.len() + self.checks.len()) * 8 || data.get(place.start..at)? != START {
            return None;
        }
        data[at..at + new.len()].copy_from_slice(&new);
        let mut changes = vec![(at, new)];
        if is_signed {
            changes.extend(new_hashes(&data, at, changes[0].1.len())?);
        }
        let mut file = File::options().write(true).open(program).ok()?;
        for (at, bytes) in changes {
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
            let (source, object) = (self.0.join("code.c"), self.0.join("code.o"));
            fs::write(&source, CODE).unwrap();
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
            Caller { c_name: format!("kr_fn_{name}"), name: name.to_string(), calls, has_checks: false }
        };
        vec![caller("ask", "ask"), caller("third", "ask"), caller("second", "third() }"),
            caller("first", "second() }"), caller("by_value", "first")]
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
            pieces.functions[0].pieces.push(Piece { end: 900, calls: vec![], maybe: vec![vec![(0, 1), (1, 0)], vec![]] });
            let text = pieces.to_text();
            assert_eq!(Pieces::from_text(&text).unwrap(), pieces, "{system}");
            for wrong in [&text[..text.len() - 1], &text[..text.len() / 2], "", "4 0:0\nend\n", "f 0 9 1 0\nend\n",
                "n a\nf 0 9 1\nend\n", "n a\nf 0 9 1 0\n4 1:0\nend\n", "n a\nf 0 9 1 0\n4 0:0 | 1:0\nend\n"]
            {
                assert_eq!(Pieces::from_text(wrong), None, "{wrong}");
            }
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
            assert_eq!(what % 2, 0);
            call = if what % 4 > 0 { call + what / 4 } else { call - what / 4 };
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

    /// The object file with the table is written by hand. This links it as on Linux, with the linker that comes with
    /// Rust, and reads the list from the finished program. The program is for the kind of processor of this computer.
    #[test]
    fn a_program_for_linux_has_the_table() {
        let root = Command::new("rustc").args(["--print", "sysroot"]).output().unwrap().stdout;
        let root = PathBuf::from(String::from_utf8(root).unwrap().trim()).join("lib/rustlib");
        let tools = fs::read_dir(&root).unwrap().map(|folder| folder.unwrap().path().join("bin/rust-lld"));
        let Some(linker) = tools.into_iter().find(|file| file.is_file()) else {
            return eprintln!("skipped, because this Rust has no rust-lld");
        };
        let folder = Folder::new("linux");
        let object = folder.compile(if cfg!(target_arch = "aarch64") { "aarch64-linux-gnu" } else { "x86_64-linux-gnu" });
        let (callers, sources) = (callers(), [(SourceFile::new("a.kr", SOURCE), 0)]);
        let known = Known { callers: &callers, sources: &sources };
        let table = Table::new(&[Pieces::read(&object, CODE).unwrap()], known);
        let (file, program) = (folder.0.join("table.o"), folder.0.join("program"));
        fs::write(&file, elf_with(&table.bytes)).unwrap();
        let mut link = Command::new(linker);
        link.args(["-flavor", "gnu", "--gc-sections", "-e", "helper", "--defsym=kr_ask=kr_fn_ask"]);
        // As the runtime does it. Without these, the linker leaves the table out.
        link.args(["-u", "kr_calls_start", "-u", "kr_calls_end", "-u", "kr_fn_by_value"]);
        let out = link.arg(&object).arg(&file).arg("-o").arg(&program).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));

        table.write_into(&program, SECTION_ON_LINUX, false).unwrap();
        let binary = Binary::read(fs::read(&program).unwrap()).unwrap();
        let (place, start) = binary.section(SECTION_ON_LINUX).unwrap();
        let addresses = binary.addresses();
        assert_eq!(addresses["kr_calls_start"], start);
        assert_eq!(addresses["kr_calls_end"], start + place.len() as u64);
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
            addresses[name] + piece.end
        };
        let list = |name: &str| list(&bytes[place.clone()], start, after(name));
        assert_eq!(list("kr_fn_first"), ["third a.kr:1:14", "second a.kr:2:15", "first a.kr:3:14"]);
        assert_eq!(list("kr_fn_by_value"), ["by_value a.kr:3:4"]);
        // A file without the table stays as it is.
        assert_eq!(table.write_into(&folder.0.join("code.o"), SECTION_ON_LINUX, false), None);
    }
}
