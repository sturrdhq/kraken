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
use crate::objects::Binary;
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
    /// Where the piece ends, and the calls that led there, the innermost first: the function that has the call, and
    /// its number.
    pieces: Vec<(u32, Vec<(usize, u32)>)>,
}

impl Pieces {
    /// `c` is the text that the object file was made from.
    pub fn read(object: &Path, c: &str) -> Option<Self> {
        let binary = Binary::read(fs::read(object).ok()?)?;
        let lines: Vec<&str> = c.split('\n').collect();
        let mut out = Self::default();
        let mut numbers: HashMap<String, usize> = HashMap::new();
        for function in binary.functions()? {
            let is_kraken = kraken_function(function.name).is_some();
            let mut pieces: Vec<(u32, Vec<(usize, u32)>)> = Vec::new();
            for piece in &function.pieces {
                let mut calls: Vec<(usize, u32)> = Vec::new();
                // clang can move code that seldom runs into a function like `kr_fn_run.cold.1`, and call that. Then the
                // places are in that function already.
                let is_moved = piece.callee.is_some_and(|name| name.contains(".cold"));
                for place in piece.places.iter().filter(|_| !is_moved) {
                    let Some(name) = kraken_function(place.function) else { continue };
                    let line = lines.get((place.line as usize).wrapping_sub(1)).copied().unwrap_or("");
                    let number = number_before(line, place.col);
                    let name = match numbers.get(name) {
                        Some(number) => *number,
                        None => {
                            out.names.push(name.to_string());
                            *numbers.entry(name.to_string()).or_insert(out.names.len() - 1)
                        }
                    };
                    // A function that calls the one for its own loop.
                    if number > 0 || calls.last().is_none_or(|(last, _)| *last != name) {
                        calls.push((name, number));
                    }
                }
                let end = u32::try_from(piece.end).ok()?;
                match pieces.last_mut() {
                    Some((last, same)) if !function.is_exact && *same == calls => *last = end,
                    _ if function.is_exact && calls.is_empty() && !is_kraken => {}
                    _ => pieces.push((end, calls)),
                }
            }
            if is_kraken || pieces.iter().any(|(_, calls)| !calls.is_empty()) {
                out.names.push(function.name.to_string());
                let size = u32::try_from(function.size).ok()?;
                out.functions.push(Function { name: out.names.len() - 1, size, is_exact: function.is_exact, pieces });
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
            out += &format!("f {} {} {}\n", function.name, function.size, u8::from(function.is_exact));
            for (end, calls) in &function.pieces {
                out += &end.to_string();
                for (name, number) in calls {
                    out += &format!(" {name}:{number}");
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
                let mut words = function.split(' ');
                let (name, size) = (words.next()?.parse().ok()?, words.next()?.parse().ok()?);
                out.functions.push(Function { name, size, is_exact: words.next()? == "1", pieces: Vec::new() });
            } else {
                let mut words = line.split(' ');
                let end = words.next()?.parse().ok()?;
                let call = |word: &str| word.split_once(':').and_then(|(name, number)| Some((name.parse().ok()?, number.parse().ok()?)));
                let calls: Option<Vec<(usize, u32)>> = words.map(call).collect();
                out.functions.last_mut()?.pieces.push((end, calls?));
            }
        }
        let names = out.names.len();
        let is_known = |name: usize| name < names;
        let mut all = out.functions.iter();
        all.all(|f| is_known(f.name) && f.pieces.iter().all(|(_, calls)| calls.iter().all(|(name, _)| is_known(*name))))
            .then_some(out)
    }
}

/// In front of the table. The runtime looks for it.
const START: &[u8; 8] = b"krcalls1";
const HEAD: usize = START.len() + 4;
/// The section of the program with the table.
const SECTION: &str = if cfg!(target_os = "macos") { "__kr_calls" } else { "kr_calls" };

/// What goes into the program:
///
/// - `START` and the count of functions, in 4 bytes.
/// - For each function 8 bytes, in the order of their addresses: where it starts, counted from the start of the table,
///   and where its pieces are in the table.
/// - The names, the calls and the pieces. Everything here is a list of small numbers, each with seven bits in a byte.
///   - A name: the place of the name of its file, and the text with a 0 at the end.
///   - A call: the place of the name, the line, the column, and the place of the call that is next, or 0.
///   - The pieces of a function: its size, the place of its name or 0, and 1 if they are exact or 0. Then for each one,
///     how much further it ends, and the place of its innermost call, or 0. A 0 is at the end.
pub struct Table {
    bytes: Vec<u8>,
    /// The names for the linker, each with the place of its pieces.
    functions: Vec<(String, u32)>,
}

fn put(out: &mut Vec<u8>, mut n: usize) {
    while n >= 0x80 {
        out.push(n as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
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
        self.out.extend(self.sources[file].0.name.bytes().filter(|byte| *byte != 0));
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
        put(&mut self.out, file_at);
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
            next = match self.calls.get(&(name, line, col, next)) {
                Some(at) => *at,
                None => {
                    let at = self.out.len();
                    for n in [name, line, col, next] {
                        put(&mut self.out, n);
                    }
                    self.calls.insert((name, line, col, next), at);
                    at
                }
            };
        }
        next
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
        let mut out = START.to_vec();
        out.extend((count as u32).to_le_bytes());
        out.resize(HEAD + count * 8, 0);
        let mut writer = Writer { out, sources, files: HashMap::new(), names: HashMap::new(), calls: HashMap::new() };
        let mut functions = Vec::with_capacity(count);
        for object in objects {
            let known: Vec<Option<usize>> = object.names.iter().map(|name| numbers.get(name.as_str()).copied()).collect();
            for function in &object.functions {
                let own = kraken_function(&object.names[function.name]).and_then(|name| numbers.get(name));
                let own = own.map_or(0, |i| writer.name(&callers[*i], *i));
                let mut pieces = Vec::new();
                for n in [function.size as usize, own, usize::from(function.is_exact)] {
                    put(&mut pieces, n);
                }
                let mut last = 0;
                for (end, calls) in &function.pieces {
                    let calls: Vec<_> =
                        calls.iter().filter_map(|(name, call)| known[*name].map(|i| (&callers[i], i, *call))).collect();
                    let calls = writer.calls(&calls);
                    if calls > 0 || !function.is_exact || own > 0 {
                        put(&mut pieces, (end - last) as usize);
                        put(&mut pieces, calls);
                        last = *end;
                    }
                }
                pieces.push(0);
                functions.push((object.names[function.name].clone(), writer.out.len() as u32));
                writer.out.extend(pieces);
            }
        }
        Self { bytes: writer.out, functions }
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
        let binary = Binary::read(fs::read(program).ok()?)?;
        let (place, table) = binary.section(SECTION)?;
        let addresses = binary.addresses();
        // What isn't used is not in the program.
        let mut found: Vec<(i32, u32)> = Vec::with_capacity(self.functions.len());
        for (name, pieces) in &self.functions {
            if let Some(addr) = addresses.get(name.as_str()) {
                found.push((i32::try_from(addr.wrapping_sub(table) as i64).ok()?, *pieces));
            }
        }
        found.sort_unstable();
        let mut new = (found.len() as u32).to_le_bytes().to_vec();
        for (start, pieces) in found {
            new.extend(start.to_le_bytes());
            new.extend(pieces.to_le_bytes());
        }
        let at = place.start + START.len();
        let mut data = binary.into_data();
        if place.len() < HEAD + self.functions.len() * 8 || data.get(place.start..at)? != START {
            return None;
        }
        data[at..at + new.len()].copy_from_slice(&new);
        let mut changes = vec![(at, new)];
        if cfg!(target_os = "macos") {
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

const SECTION_ON_LINUX: &str = "kr_calls";
