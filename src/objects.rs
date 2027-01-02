//! Reads what clang writes into an object file: the functions, and the place in the C text of each call.
//!
//! clang describes both for debuggers (DWARF, version 4), also for a function that it made a part of another one. That
//! description only stays in the object file. `calls.rs` makes the list from it that a crash shows.
//!
//! It isn't complete, though. A large program is built in several C files, and `placement.rs` copies small functions into
//! the files that call them. If clang doesn't put such a copy into its caller, it drops it with its description, and then
//! also leaves out each call of it. The linker has to know all of them, so they are taken from what is written for it.
//!
//! Object files have two formats: Mach-O on macOS and ELF on Linux. Only 64 bits and little-endian, like all processors
//! that Kraken builds for. Each read checks its limits. Something unexpected gives `None`, and then a crash shows less.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};

/// A function, with what is known about the calls in it.
#[derive(Debug, PartialEq)]
pub struct Function<'a> {
    /// The name for the linker. On macOS without the `_` in front of it.
    pub name: &'a str,
    /// In bytes.
    pub size: u64,
    /// True if each piece is one call and ends right after it. clang lists the calls only in optimized code. In other
    /// code, the pieces are all of the machine code, cut where the place changes.
    pub is_exact: bool,
    pub pieces: Vec<Piece<'a>>,
}

#[derive(Debug, PartialEq)]
pub struct Piece<'a> {
    /// Counted in bytes from the start of the function.
    pub end: u64,
    /// What it calls, if this is a call and clang knows that.
    pub callee: Option<&'a str>,
    /// Where the last instruction before `end` comes from. If clang put that function into another one, the place of
    /// that call is next, and so on.
    pub places: Vec<Place<'a>>,
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub struct Place<'a> {
    pub function: &'a str,
    /// Only the name of the file, or its path.
    pub file: &'a str,
    /// 0 if clang doesn't know it.
    pub line: u32,
    pub col: u32,
}

/// A part of a file. For an object file, `addr` is unique in the file: in ELF each section starts at 0, so there the
/// upper half of an address is the number of the section.
struct Section {
    name: String,
    addr: u64,
    bytes: Range<usize>,
}

struct Symbol {
    name: String,
    addr: u64,
    /// Belongs to a section, so it isn't only a name for something in another file.
    defined: bool,
    /// For a name from another file: the program works without it, and then its address is 0. For one that is in this file:
    /// it is only a default, and the same name in another file replaces it.
    weak: bool,
    /// How long it is, for a function in an ELF file. Everything else has a 0 here.
    len: u64,
    /// Other object files can see it. In C, that is everything without `static`.
    shared: bool,
    /// A variable without a value that the linker makes, if no file has one: `int x;` with `-fcommon`.
    common: bool,
}

/// A call in an object file that the linker has to complete, because the function can be in another file.
struct Linked {
    /// Where the function goes on after it.
    after: u64,
    /// The number of the symbol that it calls.
    symbol: usize,
}

/// An object file, or a finished program.
pub struct Binary {
    data: Vec<u8>,
    sections: Vec<Section>,
    symbols: Vec<Symbol>,
    /// In the order of the addresses.
    calls: Vec<Linked>,
    is_elf: bool,
}

/// How clang starts the names of what it adds for a tool such as the address sanitizer. All files of a program need the same
/// one of them: `___asan_globals_registered` says that the variables of all files are noted already.
const OF_TOOLS: [&str; 2] = ["___asan_", "__llvm_"];

/// The same object file with other names for what it has for others or needs from them. `new_name` gives none for a name that
/// stays. The new names come behind the old ones, and everything else stays where it is.
pub fn renamed(mut data: Vec<u8>, new_name: impl Fn(&str) -> Option<String>) -> Option<Vec<u8>> {
    const SYMBOLS: u64 = 2;
    let number = |data: &[u8], at: usize, len: usize| Reader::new(data, at).number(len);
    let place = |data: &[u8], at: usize, len: usize| usize::try_from(number(data, at, len)?).ok();
    let is_elf = data.starts_with(b"\x7fELF");
    // Where each symbol is that others can see, and where the file says where the names are and how long they are.
    let mut symbols: Vec<usize> = Vec::new();
    let (at_start, at_len, width);
    if is_elf {
        let headers = place(&data, 40, 8)?;
        let (size, count) = (place(&data, 58, 2)?, place(&data, 60, 2)?);
        // With very many sections, their number is in the first header.
        let count = if count == 0 { place(&data, headers.checked_add(32)?, 8)? } else { count };
        let mut all = (0..count).map(|i| headers + i * size);
        let Some(list) = all.find(|at| number(&data, at + 4, 4) == Some(SYMBOLS)) else { return Some(data) };
        let (from, len) = (place(&data, list + 24, 8)?, place(&data, list + 32, 8)?);
        let names = headers + place(&data, list + 40, 4)?.checked_mul(size)?;
        (at_start, at_len, width) = (names + 24, names + 32, 8);
        // The upper half is 0 for what is only for this file.
        symbols.extend((from..from.checked_add(len)?).step_by(24).filter(|at| data.get(at + 4).is_some_and(|kind| kind >> 4 != 0)));
    } else {
        if !data.starts_with(&[0xcf, 0xfa, 0xed, 0xfe]) {
            return None;
        }
        let mut commands = 32;
        let mut left = number(&data, 16, 4)?;
        while left > 0 && number(&data, commands, 4)? != SYMBOLS {
            commands += place(&data, commands + 4, 4)?;
            left -= 1;
        }
        if left == 0 {
            return Some(data);
        }
        let (from, count) = (place(&data, commands + 8, 4)?, place(&data, commands + 12, 4)?);
        (at_start, at_len, width) = (commands + 16, commands + 20, 4);
        // The last bit says that others can see it, and the first three are for debuggers.
        symbols.extend((0..count).map(|i| from + i * 16).filter(|at| data.get(at + 4).is_some_and(|kind| kind & 0xe1 == 1)));
    }
    let (start, len) = (place(&data, at_start, width)?, place(&data, at_len, width)?);
    let mut names = data.get(start..start.checked_add(len)?)?.to_vec();
    for at in symbols {
        let name = text_at(names.get(..len)?, place(&data, at, 4)?)?;
        // On a Mac, every name of C has a `_` in front.
        let mark = if is_elf { "" } else { "_" };
        let own = name.strip_prefix(mark).filter(|name| !OF_TOOLS.iter().any(|start| name.starts_with(start)));
        let Some(new) = own.and_then(&new_name) else { continue };
        let new_place = u32::try_from(names.len()).ok()?;
        names.extend([mark.as_bytes(), new.as_bytes(), b"\0"].concat());
        data.get_mut(at..at + 4)?.copy_from_slice(&new_place.to_le_bytes());
    }
    if names.len() > len {
        // Mostly, the names are the last part of the file.
        if start + len == data.len() {
            data.truncate(start);
        }
        data.resize(data.len().next_multiple_of(8), 0);
        for (at, number) in [(at_start, data.len()), (at_len, names.len())] {
            data.get_mut(at..at + width)?.copy_from_slice(&(number as u64).to_le_bytes()[..width]);
        }
        data.extend(names);
    }
    Some(data)
}

/// How the names in Kraken's own copies of C libraries start. A program can use the same library by itself, for example the
/// OpenSSL of the system, and both would be mixed up with the same names. `src/runtime/*_names.h` has what Kraken calls.
pub const OWN_COPY: &str = "kr_own_";

/// Gives everything in the object files of such a copy its new name.
pub fn make_own_copy(files: &[PathBuf]) -> Result<(), String> {
    let unreadable = |file: &Path| format!("the object file `{}` can't be read", file.display());
    let read = |file: &PathBuf| fs::read(file).map_err(|_| unreadable(file));
    let mut names = HashSet::new();
    for file in files {
        let object = Binary::read(read(file)?).ok_or_else(|| unreadable(file))?;
        names.extend(object.given().into_iter().map(str::to_string));
    }
    for file in files {
        let new = renamed(read(file)?, |name| names.contains(name).then(|| format!("{OWN_COPY}{name}")));
        fs::write(file, new.ok_or_else(|| unreadable(file))?).map_err(|err| format!("could not write `{}`: {err}", file.display()))?;
    }
    Ok(())
}

/// Reads one value after the other.
#[derive(Clone)]
struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8], at: usize) -> Self {
        Self { data, at }
    }

    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let bytes = self.data.get(self.at..self.at.checked_add(len)?)?;
        self.at += len;
        Some(bytes)
    }

    fn number(&mut self, len: usize) -> Option<u64> {
        Some(self.take(len)?.iter().rev().fold(0, |n, byte| n << 8 | u64::from(*byte)))
    }

    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }

    fn u16(&mut self) -> Option<u16> {
        self.number(2).map(|n| n as u16)
    }

    fn u32(&mut self) -> Option<u32> {
        self.number(4).map(|n| n as u32)
    }

    fn u64(&mut self) -> Option<u64> {
        self.number(8)
    }

    /// A number in as many bytes as it needs, seven bits in each.
    fn uleb(&mut self) -> Option<u64> {
        let mut n = 0;
        for shift in (0..64).step_by(7) {
            let byte = self.u8()?;
            n |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Some(n);
            }
        }
        None
    }

    fn sleb(&mut self) -> Option<i64> {
        let mut n = 0;
        for shift in (0..64).step_by(7) {
            let byte = self.u8()?;
            n |= i64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                let is_negative = byte & 0x40 != 0 && shift < 57;
                return Some(if is_negative { n | -1 << (shift + 7) } else { n });
            }
        }
        None
    }

    /// Up to the next 0.
    fn text(&mut self) -> Option<&'a str> {
        let rest = self.data.get(self.at..)?;
        let len = rest.iter().position(|byte| *byte == 0)?;
        self.at += len + 1;
        std::str::from_utf8(&rest[..len]).ok()
    }
}

/// Whether the machine code has a call whose target is written at `at`, and not a jump. A call is 4 bytes long on ARM. On
/// x86-64, the target is its end, with 4 bytes.
fn is_call(data: &[u8], at: usize, is_arm: bool) -> bool {
    if is_arm {
        return Reader::new(data, at).u32().is_some_and(|code| code >> 26 == 0b100101);
    }
    // With the function itself, or with a place in memory that has its address.
    data.get(..at).is_some_and(|code| code.ends_with(&[0xe8]) || code.ends_with(&[0xff, 0x15]))
}

fn text_at(data: &[u8], at: usize) -> Option<&str> {
    Reader::new(data, at).text()
}

/// A name in a field of 16 bytes, with zeros behind it.
fn short_text(bytes: &[u8]) -> String {
    let len = bytes.iter().position(|byte| *byte == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..len]).into_owned()
}

impl Binary {
    pub fn read(data: Vec<u8>) -> Option<Self> {
        match data.get(..4)? {
            [0xcf, 0xfa, 0xed, 0xfe] => Self::read_mach_o(data),
            [0x7f, b'E', b'L', b'F'] => Self::read_elf(data),
            _ => None,
        }
    }

    fn read_mach_o(mut data: Vec<u8>) -> Option<Self> {
        const SEGMENT: u32 = 0x19;
        const SYMBOLS: u32 = 2;
        const ARM: u32 = 0x0100_000c;
        let (mut sections, mut symbols, mut changes) = (Vec::new(), Vec::new(), Vec::new());
        let (mut code, mut calls) = (Vec::new(), Vec::new());
        let is_arm = Reader::new(&data, 4).u32()? == ARM;
        let mut commands = Reader::new(&data, 16);
        let count = commands.u32()?;
        commands.at = 32;
        for _ in 0..count {
            let start = commands.at;
            let (kind, size) = (commands.u32()?, commands.u32()? as usize);
            if kind == SEGMENT {
                commands.at = start + 64;
                let count = commands.u32()?;
                commands.at = start + 72;
                for _ in 0..count {
                    let name = short_text(commands.take(16)?);
                    commands.take(16)?;
                    let (addr, len) = (commands.u64()?, commands.u64()? as usize);
                    let (from, _, relocations, count) = (commands.u32()? as usize, commands.u32()?, commands.u32()?, commands.u32()?);
                    let flags = commands.u32()?;
                    commands.take(12)?;
                    // Sections that are only zeros aren't in the file.
                    let is_empty = matches!(flags & 0xff, 0x1 | 0xc | 0x12);
                    let bytes = if is_empty { 0..0 } else { from..from.checked_add(len)? };
                    data.get(bytes.clone())?;
                    if name.starts_with("__debug_") {
                        changes.push((bytes.start, relocations as usize, count));
                    }
                    // It has machine code.
                    if flags & 0x8000_0400 != 0 {
                        code.push((bytes.start, addr, relocations as usize, count));
                    }
                    sections.push(Section { name, addr, bytes });
                }
            } else if kind == SYMBOLS {
                let (at, count) = (commands.u32()? as usize, commands.u32()?);
                let texts = commands.u32()? as usize;
                let mut entries = Reader::new(&data, at);
                for _ in 0..count {
                    let name = texts.checked_add(entries.u32()? as usize)?;
                    let (kind, _, more, addr) = (entries.u8()?, entries.u8()?, entries.u16()?, entries.u64()?);
                    let name = text_at(&data, name)?;
                    let name = name.strip_prefix('_').unwrap_or(name).to_string();
                    // 0xe0: an entry for debuggers. 0x0e: it is in a section.
                    let defined = kind & 0xe0 == 0 && kind & 0x0e == 0x0e;
                    let shared = kind & 0xe0 == 0 && kind & 1 != 0;
                    // Without a section, only a common one has an address, which is its size.
                    let common = shared && kind & 0x0e == 0 && addr != 0;
                    let weak = more & if defined { 0x80 } else { 0x40 } != 0;
                    symbols.push(Symbol { name, addr, defined, weak, len: 0, shared, common });
                }
            }
            commands.at = start.checked_add(size)?;
        }
        // The addresses are there already, except for those that are given with a name.
        let mut found = Vec::new();
        for (start, at, count) in changes {
            let mut entries = Reader::new(&data, at);
            for _ in 0..count {
                let (place, what) = (start.checked_add(entries.u32()? as usize)?, entries.u32()?);
                let (symbol, len, has_name) = (what & 0xff_ffff, 1 << (what >> 25 & 3), what >> 27 & 1 == 1);
                if has_name {
                    let before = Reader::new(&data, place).number(len)?;
                    found.push((place, len, before.wrapping_add(symbols.get(symbol as usize)?.addr)));
                }
            }
        }
        for (at, len, value) in found {
            data.get_mut(at..at + len)?.copy_from_slice(&value.to_le_bytes()[..len]);
        }
        for (start, addr, at, count) in code {
            let mut entries = Reader::new(&data, at);
            for _ in 0..count {
                let (place, what) = (entries.u32()?, entries.u32()?);
                // The kind for calls and jumps has the same number on ARM and x86-64.
                let (symbol, has_name, kind) = (what & 0xff_ffff, what >> 27 & 1 == 1, what >> 28);
                if has_name && kind == 2 && is_call(&data, start.checked_add(place as usize)?, is_arm) {
                    calls.push(Linked { after: addr.checked_add(u64::from(place) + 4)?, symbol: symbol as usize });
                }
            }
        }
        calls.sort_unstable_by_key(|call| call.after);
        Some(Self { data, sections, symbols, calls, is_elf: false })
    }

    fn read_elf(mut data: Vec<u8>) -> Option<Self> {
        const NOT_IN_FILE: u32 = 8;
        const SYMBOLS: u32 = 2;
        const RELOCATIONS: u32 = 4;
        const FUNCTION: u8 = 2;
        const MACHINE_CODE: u64 = 4;
        const ARM: u16 = 183;
        // 64 bits, little-endian.
        if data.get(4..6)? != [2, 1] {
            return None;
        }
        // An object file (1) has no addresses yet. In a finished program, each section has its own.
        let mut first = Reader::new(&data, 16);
        let (is_object, is_arm) = (first.u16()? == 1, first.u16()? == ARM);
        let headers = Reader::new(&data, 40).u64()? as usize;
        let mut counts = Reader::new(&data, 58);
        let (size, mut count, mut names_in) = (counts.u16()? as usize, u64::from(counts.u16()?), u32::from(counts.u16()?));
        // With very many sections, the numbers are in the first header.
        let header = |i: usize| Some(Reader::new(&data, headers.checked_add(i.checked_mul(size)?)?));
        if count == 0 {
            let mut first = header(0)?;
            first.at += 32;
            count = first.u64()?;
            let link = first.u32()?;
            names_in = if names_in == 0xffff { link } else { names_in };
        }
        struct Header {
            name: usize,
            kind: u32,
            link: usize,
            info: usize,
            has_code: bool,
        }
        let (mut sections, mut kinds) = (Vec::new(), Vec::new());
        for i in 0..count as usize {
            let mut h = header(i)?;
            let (name, kind, has_code) = (h.u32()? as usize, h.u32()?, h.u64()? & MACHINE_CODE != 0);
            let (addr, from, len) = (h.u64()?, h.u64()? as usize, h.u64()? as usize);
            let (link, info) = (h.u32()? as usize, h.u32()? as usize);
            let bytes = if matches!(kind, 0 | NOT_IN_FILE) { 0..0 } else { from..from.checked_add(len)? };
            data.get(bytes.clone())?;
            sections.push(Section { name: String::new(), addr: if is_object { (i as u64) << 32 } else { addr }, bytes });
            kinds.push(Header { name, kind, link, info, has_code });
        }
        let texts = sections.get(names_in as usize)?.bytes.start;
        for (section, header) in sections.iter_mut().zip(&kinds) {
            section.name = text_at(&data, texts.checked_add(header.name)?)?.to_string();
        }
        let mut symbols = Vec::new();
        for (i, header) in kinds.iter().enumerate().filter(|(_, header)| header.kind == SYMBOLS) {
            let texts = sections.get(header.link)?.bytes.start;
            let bytes = &sections[i].bytes;
            let mut entries = Reader::new(&data, bytes.start);
            while entries.at < bytes.end {
                let name = texts.checked_add(entries.u32()? as usize)?;
                let (kind, _, section) = (entries.u8()?, entries.u8()?, entries.u16()?);
                let (weak, shared, kind) = (kind >> 4 == 2, kind >> 4 != 0, kind & 15);
                let (value, len) = (entries.u64()?, entries.u64()?);
                // From 0xff00 on, it isn't the number of a section.
                let defined = section != 0 && section < 0xff00;
                let start = if defined && is_object { sections.get(section as usize)?.addr } else { 0 };
                let (name, addr) = (text_at(&data, name)?.to_string(), start.wrapping_add(value));
                let common = section == 0xfff2;
                symbols.push(Symbol { name, addr, defined, weak, len: if kind == FUNCTION { len } else { 0 }, shared, common });
            }
        }
        // The addresses in an object file are only in these lists.
        let (mut found, mut calls) = (Vec::new(), Vec::new());
        for (i, header) in kinds.iter().enumerate().filter(|(_, header)| header.kind == RELOCATIONS && is_object) {
            let (Some(target), Some(kind)) = (sections.get(header.info), kinds.get(header.info)) else { continue };
            let bytes = &sections[i].bytes;
            let mut entries = Reader::new(&data, bytes.start);
            if kind.has_code {
                while entries.at < bytes.end {
                    let (at, what, _) = (entries.u64()?, entries.u64()?, entries.u64()?);
                    // Each kind that can be for a call: 283 on ARM, the others on x86-64.
                    if matches!(what as u32, 2 | 4 | 9 | 41 | 283) && is_call(&data, target.bytes.start.checked_add(at as usize)?, is_arm) {
                        calls.push(Linked { after: target.addr.checked_add(at)?.checked_add(4)?, symbol: (what >> 32) as usize });
                    }
                }
            }
            if !target.name.starts_with(".debug_") {
                continue;
            }
            while entries.at < bytes.end {
                let (at, what, add) = (entries.u64()? as usize, entries.u64()?, entries.u64()?);
                let value = symbols.get((what >> 32) as usize)?.addr.wrapping_add(add);
                // The full address on x86-64 and ARM, or the lower half: the place in another part of the description.
                let len = match what as u32 {
                    1 | 257 => 8,
                    10 | 258 => 4,
                    // Where a variable of a thread is, on x86-64 and ARM. Nothing here needs that.
                    17 | 21 | 1029 => continue,
                    _ => return None,
                };
                found.push((target.bytes.start.checked_add(at)?, len, value));
            }
        }
        for (at, len, value) in found {
            data.get_mut(at..at + len)?.copy_from_slice(&value.to_le_bytes()[..len]);
        }
        calls.sort_unstable_by_key(|call| call.after);
        Some(Self { data, sections, symbols, calls, is_elf: true })
    }

    /// The addresses of all functions and values that are in the file, by name, each with the space up to what comes next.
    /// Several can have the same name if they are `static` in different C files.
    pub fn addresses(&self) -> HashMap<&str, Vec<(u64, u64)>> {
        let mut all: Vec<u64> = self.symbols.iter().filter(|symbol| symbol.defined).map(|symbol| symbol.addr).collect();
        all.sort_unstable();
        all.dedup();
        let mut found: HashMap<&str, Vec<(u64, u64)>> = HashMap::new();
        for symbol in self.symbols.iter().filter(|symbol| symbol.defined) {
            let next = all.get(all.partition_point(|addr| *addr <= symbol.addr));
            let room = if symbol.len > 0 { symbol.len } else { next.map_or(0, |next| next - symbol.addr) };
            found.entry(&symbol.name).or_default().push((symbol.addr, room));
        }
        for places in found.values_mut() {
            places.sort_unstable();
            places.dedup_by_key(|(addr, _)| *addr);
        }
        found
    }

    /// The names of what an object file needs from others.
    pub fn needed(&self) -> HashSet<&str> {
        self.symbols.iter().filter(|symbol| symbol.shared && !symbol.defined && !symbol.common && !symbol.weak).map(|symbol| &symbol.name[..]).collect()
    }

    /// The names of what an object file only has as a default: `__attribute__((weak)) int level = 1;`.
    pub fn defaults(&self) -> HashSet<&str> {
        self.symbols.iter().filter(|symbol| symbol.shared && symbol.defined && symbol.weak).map(|symbol| &symbol.name[..]).collect()
    }

    /// The names of what an object file has for others.
    pub fn given(&self) -> HashSet<&str> {
        self.symbols.iter().filter(|symbol| symbol.shared && (symbol.defined || symbol.common)).map(|symbol| &symbol.name[..]).collect()
    }

    /// Where something is in the file and in memory.
    pub fn section(&self, name: &str) -> Option<(Range<usize>, u64)> {
        self.sections.iter().find(|section| section.name == name).map(|section| (section.bytes.clone(), section.addr))
    }

    pub fn into_data(self) -> Vec<u8> {
        self.data
    }

    fn debug(&self, name: &str) -> &[u8] {
        let full = if self.is_elf { format!(".debug_{name}") } else { format!("__debug_{name}") };
        self.section(&full).map_or(&[], |(bytes, _)| &self.data[bytes])
    }

    /// All functions with machine code of their own.
    pub fn functions(&self) -> Option<Vec<Function<'_>>> {
        let mut names: HashMap<u64, &str> = HashMap::new();
        for symbol in self.symbols.iter().filter(|symbol| symbol.defined && !symbol.name.is_empty()) {
            // Some addresses have more than one name. clang's own ones start with `l` or `.L`, and ELF has `$x`.
            let is_own = ["ltmp", "l_", ".L", "$"].iter().any(|start| symbol.name.starts_with(start));
            if !is_own {
                names.entry(symbol.addr).or_insert(&symbol.name);
            }
        }
        let mut functions = Vec::new();
        let mut unit = Reader::new(self.debug("info"), 0);
        while unit.at < unit.data.len() {
            Unit::read(self, &mut unit)?.functions(&names, &mut functions)?;
        }
        Some(functions)
    }
}

/// What the entries of a kind look like.
struct Kind {
    tag: u64,
    has_children: bool,
    fields: Vec<(u64, u64)>,
}

/// One entry about a function, a call and so on. Only the fields that this file needs.
#[derive(Default, Clone)]
struct Entry {
    low: Option<u64>,
    high: Option<u64>,
    high_is_len: bool,
    ranges: Option<u64>,
    name: Option<usize>,
    origin: Option<usize>,
    lines: Option<u64>,
    file: u64,
    line: u64,
    col: u64,
    back: Option<u64>,
    is_jump: bool,
    has_all_calls: bool,
}

#[derive(Clone, Copy)]
struct Row {
    addr: u64,
    file: u64,
    line: u32,
    col: u32,
    is_end: bool,
}

/// A function that clang put into another one.
struct Inlined<'a> {
    parent: Option<usize>,
    function: &'a str,
    file: u64,
    line: u32,
    col: u32,
}

/// The function that is being read.
struct Open<'a> {
    start: u64,
    end: u64,
    name: &'a str,
    has_all_calls: bool,
    /// How deep its own entry is.
    depth: usize,
    inlined: Vec<Inlined<'a>>,
    /// The machine code of each of them: from, to and which one.
    ranges: Vec<(u64, u64, usize)>,
    /// The addresses after the calls, each with what it calls.
    calls: Vec<(u64, Option<&'a str>)>,
}

/// All about one C file.
struct Unit<'a> {
    binary: &'a Binary,
    entries: Reader<'a>,
    start: usize,
    kinds: HashMap<u64, Kind>,
}

mod tag {
    pub const UNIT: u64 = 0x11;
    pub const INLINED: u64 = 0x1d;
    pub const FUNCTION: u64 = 0x2e;
    pub const CALL: u64 = 0x48;
    pub const GNU_CALL: u64 = 0x4109;
}

impl<'a> Unit<'a> {
    /// Reads the head, and goes on to the next one.
    fn read(binary: &'a Binary, all: &mut Reader<'a>) -> Option<Self> {
        let start = all.at;
        let len = all.u32()? as usize;
        let end = all.at.checked_add(len)?;
        let data = all.data.get(..end)?;
        let (version, kinds, bytes) = (all.u16()?, all.u32()? as usize, all.u8()?);
        if version != 4 || bytes != 8 {
            return None;
        }
        let entries = Reader::new(data, all.at);
        all.at = end;
        let mut list = Reader::new(binary.debug("abbrev"), kinds);
        let mut kinds = HashMap::new();
        loop {
            let code = list.uleb()?;
            if code == 0 {
                break;
            }
            let (tag, has_children, mut fields) = (list.uleb()?, list.u8()? != 0, Vec::new());
            loop {
                match (list.uleb()?, list.uleb()?) {
                    (0, 0) => break,
                    field => fields.push(field),
                }
            }
            kinds.insert(code, Kind { tag, has_children, fields });
        }
        Some(Self { binary, entries, start, kinds })
    }

    /// The next entry, or `None` in the first part at the end of a list of children.
    fn entry(&self, at: &mut Reader<'a>) -> Option<Option<(&Kind, Entry)>> {
        let code = at.uleb()?;
        if code == 0 {
            return Some(None);
        }
        let kind = self.kinds.get(&code)?;
        let mut entry = Entry::default();
        for &(field, form) in &kind.fields {
            let mut form = form;
            if form == 0x16 {
                form = at.uleb()?;
            }
            let is_len = !matches!(form, 0x01);
            let value = match form {
                0x01 | 0x07 | 0x20 => at.u64()?,
                0x05 => u64::from(at.u16()?),
                0x06 | 0x0e | 0x17 => u64::from(at.u32()?),
                0x0b | 0x0c => u64::from(at.u8()?),
                0x0d => at.sleb()? as u64,
                0x0f => at.uleb()?,
                0x19 => 1,
                // Entries point to each other by the place in their unit.
                0x11 => self.start as u64 + u64::from(at.u8()?),
                0x12 => self.start as u64 + u64::from(at.u16()?),
                0x13 => self.start as u64 + u64::from(at.u32()?),
                0x14 => self.start as u64 + at.u64()?,
                0x15 => self.start as u64 + at.uleb()?,
                0x10 => u64::from(at.u32()?),
                0x08 => {
                    at.text()?;
                    continue;
                }
                0x03 | 0x04 | 0x09 | 0x0a | 0x18 => {
                    let len = match form {
                        0x03 => u64::from(at.u16()?),
                        0x04 => u64::from(at.u32()?),
                        0x0a => u64::from(at.u8()?),
                        _ => at.uleb()?,
                    };
                    at.take(usize::try_from(len).ok()?)?;
                    continue;
                }
                _ => return None,
            };
            match field {
                0x03 if form == 0x0e => entry.name = Some(value as usize),
                0x10 => entry.lines = Some(value),
                0x11 => entry.low = Some(value),
                0x12 => (entry.high, entry.high_is_len) = (Some(value), is_len),
                0x31 | 0x47 | 0x7f => entry.origin = Some(value as usize),
                0x55 => entry.ranges = Some(value),
                0x57 => entry.col = value,
                0x58 => entry.file = value,
                0x59 => entry.line = value,
                0x7d => entry.back = Some(value),
                0x82 | 0x2115 => entry.is_jump = value != 0,
                0x7a | 0x2117 => entry.has_all_calls = value != 0,
                _ => {}
            }
        }
        Some(Some((kind, entry)))
    }

    /// The name of a function. Its entry can also be a pointer to another one.
    fn name(&self, mut at: usize) -> Option<&'a str> {
        for _ in 0..4 {
            let (_, entry) = self.entry(&mut Reader::new(self.entries.data, at))??;
            if let Some(name) = entry.name {
                return text_at(self.binary.debug("str"), name);
            }
            at = entry.origin?;
        }
        None
    }

    fn known_name(&self, at: usize, known: &mut HashMap<usize, &'a str>) -> Option<&'a str> {
        if let Some(name) = known.get(&at) {
            return Some(name);
        }
        let name = self.name(at)?;
        known.insert(at, name);
        Some(name)
    }

    fn ranges(&self, entry: &Entry, base: u64) -> Option<Vec<(u64, u64)>> {
        if let Some(low) = entry.low {
            let high = entry.high?;
            return Some(vec![(low, if entry.high_is_len { low.checked_add(high)? } else { high })]);
        }
        let Some(at) = entry.ranges else { return Some(Vec::new()) };
        let mut list = Reader::new(self.binary.debug("ranges"), at as usize);
        let (mut base, mut found) = (base, Vec::new());
        loop {
            match (list.u64()?, list.u64()?) {
                (0, 0) => return Some(found),
                (u64::MAX, start) => base = start,
                (low, high) => found.push((base.wrapping_add(low), base.wrapping_add(high))),
            }
        }
    }

    fn functions(&self, names: &HashMap<u64, &'a str>, out: &mut Vec<Function<'a>>) -> Option<()> {
        let mut at = self.entries.clone();
        let (kind, unit) = self.entry(&mut at)??;
        if kind.tag != tag::UNIT {
            return None;
        }
        let base = unit.low.unwrap_or(0);
        let (files, rows) = lines(self.binary.debug("line"), unit.lines? as usize)?;

        // Around the current entry: the function that clang put here, or nothing.
        let mut around: Vec<Option<usize>> = Vec::new();
        let mut open: Option<Open<'a>> = None;
        let mut known: HashMap<usize, &'a str> = HashMap::new();
        let mut starts: HashSet<u64> = HashSet::new();
        let mut depth = 1;
        while depth > 0 && at.at < at.data.len() {
            let Some((kind, entry)) = self.entry(&mut at)? else {
                depth -= 1;
                around.pop();
                if let Some(done) = open.take_if(|open| open.depth == depth) {
                    out.push(done.finish(self.binary, &files, &rows));
                }
                continue;
            };
            let mut inside = around.last().copied().flatten();
            match (kind.tag, &mut open) {
                (tag::FUNCTION, None) => {
                    if let (Some(start), Some(&(_, end))) = (entry.low, self.ranges(&entry, base)?.first())
                        && let Some(name) = names.get(&start)
                    {
                        starts.insert(start);
                        let has_all_calls = entry.has_all_calls;
                        let (inlined, ranges, calls) = (Vec::new(), Vec::new(), Vec::new());
                        let new = Open { start, end, name, has_all_calls, depth, inlined, ranges, calls };
                        if kind.has_children {
                            open = Some(new);
                        } else {
                            out.push(new.finish(self.binary, &files, &rows));
                        }
                    }
                }
                (tag::INLINED, Some(open)) => {
                    let function = self.known_name(entry.origin?, &mut known)?;
                    let number = open.inlined.len();
                    open.ranges.extend(self.ranges(&entry, base)?.into_iter().map(|(low, high)| (low, high, number)));
                    let (file, line, col) = (entry.file, entry.line as u32, entry.col as u32);
                    open.inlined.push(Inlined { parent: inside, function, file, line, col });
                    inside = Some(number);
                }
                // The older kind of entry has the place after the call in another field.
                (tag::CALL | tag::GNU_CALL, Some(open)) if !entry.is_jump => {
                    let after = if kind.tag == tag::CALL { entry.back } else { entry.low };
                    let callee = entry.origin.and_then(|origin| self.known_name(origin, &mut known));
                    open.calls.extend(after.map(|after| (after, callee)));
                }
                _ => {}
            }
            if kind.has_children {
                depth += 1;
                around.push(inside);
            }
        }
        // For Linux, clang leaves out a function if no other one is inside it. Its lines are there, and they say enough.
        for symbol in self.binary.symbols.iter().filter(|symbol| symbol.defined && symbol.len > 0) {
            let (start, end) = (symbol.addr, symbol.addr.checked_add(symbol.len)?);
            if let Some(name) = names.get(&start)
                && rows.binary_search_by_key(&start, |row| row.addr).is_ok()
                && starts.insert(start)
            {
                let (inlined, ranges, calls) = (Vec::new(), Vec::new(), Vec::new());
                let new = Open { start, end, name, has_all_calls: false, depth, inlined, ranges, calls };
                out.push(new.finish(self.binary, &files, &rows));
            }
        }
        Some(())
    }
}

impl<'a> Open<'a> {
    fn finish(mut self, binary: &'a Binary, files: &[&'a str], rows: &[Row]) -> Function<'a> {
        let Self { start, end, has_all_calls, .. } = self;
        let first = rows.partition_point(|row| row.addr < start);
        let rows = &rows[first..first + rows[first..].partition_point(|row| row.addr < end)];
        let mut ends = std::mem::take(&mut self.calls);
        if has_all_calls {
            // Those that clang left out. The others are there twice then, and the first one counts.
            let first = binary.calls.partition_point(|call| call.after <= start);
            let linked = binary.calls[first..].iter().take_while(|call| call.after <= end);
            let name = |call: &Linked| binary.symbols.get(call.symbol).map(|symbol| &symbol.name[..]).filter(|name| !name.is_empty());
            ends.extend(linked.map(|call| (call.after, name(call))));
        } else {
            ends = rows.iter().skip(1).map(|row| (row.addr, None)).collect();
            ends.extend(self.ranges.iter().flat_map(|(low, high, _)| [(*low, None), (*high, None)]));
            ends.push((end, None));
        }
        ends.retain(|(at, _)| *at > start && *at <= end);
        ends.sort_by_key(|(at, _)| *at);
        ends.dedup_by_key(|(at, _)| *at);

        // One is inside of the other, and the inner one has the higher number. So the last one that is still open is
        // the innermost one.
        self.ranges.sort_unstable_by_key(|(low, _, number)| (*low, *number));
        let mut ranges = self.ranges.iter().peekable();
        let mut inside: Vec<(u64, usize)> = Vec::new();
        let mut row = 0;
        let file = |number: u64| (number as usize).checked_sub(1).and_then(|i| files.get(i)).copied().unwrap_or("");
        let mut pieces: Vec<Piece> = Vec::with_capacity(ends.len());
        for (end, callee) in ends {
            // The call itself is just before the place where the function goes on.
            let at = end - 1;
            while let Some((_, high, number)) = ranges.next_if(|(low, _, _)| *low <= at) {
                while inside.pop_if(|(high, _)| *high <= at).is_some() {}
                if *high > at {
                    inside.push((*high, *number));
                }
            }
            while inside.pop_if(|(high, _)| *high <= at).is_some() {}
            while rows.get(row + 1).is_some_and(|next| next.addr <= at) {
                row += 1;
            }
            let places_from = |mut next: Option<usize>, mut place: (u64, u32, u32)| {
                let mut places = Vec::new();
                loop {
                    let one = next.map(|number| &self.inlined[number]);
                    let function = one.map_or(self.name, |one| one.function);
                    places.push(Place { function, file: file(place.0), line: place.1, col: place.2 });
                    let Some(one) = one else { return places };
                    place = (one.file, one.line, one.col);
                    next = one.parent;
                }
            };
            let row = rows.get(row).filter(|row| row.addr <= at && !row.is_end);
            let place = row.map_or((0, 0, 0), |row| (row.file, row.line, row.col));
            let around = inside.last().map(|(_, number)| *number);
            pieces.push(Piece { end: end - start, callee, places: places_from(around, place) });
        }
        Function { name: self.name, size: end - start, is_exact: has_all_calls, pieces }
    }
}

/// The names of the files, and which place in them the machine code at each address comes from, in the order of the
/// addresses.
fn lines(data: &[u8], at: usize) -> Option<(Vec<&str>, Vec<Row>)> {
    let mut r = Reader::new(data, at);
    let len = r.u32()? as usize;
    let end = r.at.checked_add(len)?;
    r.data = data.get(..end)?;
    if r.u16()? != 4 {
        return None;
    }
    let head = r.u32()? as usize;
    let code = r.at.checked_add(head)?;
    let (step, _, _) = (u64::from(r.u8()?), r.u8()?, r.u8()?);
    let (line_base, line_range, first_special) = (r.u8()? as i8, r.u8()?, r.u8()?);
    if line_range == 0 {
        return None;
    }
    let counts: Vec<u8> = r.take(usize::from(first_special).checked_sub(1)?)?.to_vec();
    while !r.text()?.is_empty() {}
    let mut files = Vec::new();
    loop {
        let name = r.text()?;
        if name.is_empty() {
            break;
        }
        files.push(name);
        for _ in 0..3 {
            r.uleb()?;
        }
    }

    r.at = code;
    let mut rows = Vec::new();
    let new = || Row { addr: 0, file: 1, line: 1, col: 0, is_end: false };
    let mut now = new();
    let copy = |now: &Row, is_end| Row { is_end, ..*now };
    let moved = |line: u32, by: i64| (i64::from(line) + by) as u32;
    while r.at < end {
        let op = r.u8()?;
        if op >= first_special {
            let n = op - first_special;
            now.addr = now.addr.wrapping_add(u64::from(n / line_range) * step);
            now.line = moved(now.line, i64::from(line_base) + i64::from(n % line_range));
            rows.push(copy(&now, false));
            continue;
        }
        match op {
            0 => {
                let len = r.uleb()? as usize;
                let next = r.at.checked_add(len)?;
                match r.u8()? {
                    1 => {
                        rows.push(copy(&now, true));
                        now = new();
                    }
                    2 => now.addr = r.u64()?,
                    _ => {}
                }
                r.at = next;
            }
            1 => rows.push(copy(&now, false)),
            2 => now.addr = now.addr.wrapping_add(r.uleb()?.wrapping_mul(step)),
            3 => now.line = moved(now.line, r.sleb()?),
            4 => now.file = r.uleb()?,
            5 => now.col = r.uleb()? as u32,
            8 => now.addr = now.addr.wrapping_add(u64::from((255 - first_special) / line_range) * step),
            9 => now.addr = now.addr.wrapping_add(u64::from(r.u16()?)),
            _ => {
                for _ in 0..counts[usize::from(op) - 1] {
                    r.uleb()?;
                }
            }
        }
    }
    // At the same address, the last one counts. An end is before the start of what comes next.
    rows.sort_by_key(|row| (row.addr, !row.is_end));
    Some((files, rows))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Each of the systems that Kraken builds for. clang can compile for all of them everywhere, as long as the code
    /// needs no header.
    const SYSTEMS: [&str; 4] = ["arm64-apple-macosx11", "x86_64-apple-macosx11", "aarch64-linux-gnu", "x86_64-linux-gnu"];

    const CODE: &str = "extern int kr_ask(int);
_Noreturn extern void kr_panic_it(int);
static inline int third(int x) { int y = /*c*/kr_ask(x); if (y > 7) kr_panic_it(y); return y * 3; }
static inline int second(int x) { return /*b*/third(x + 1) + 1; }
int first(int x) { return /*a*/second(x * 2) + x; }
__attribute__((noinline)) int by_value(int (*f)(int), int x) { return f(x) + 1; }
int alone(int x) { return x + 1; }
";

    fn compile(system: &str, flags: &[&str], code: &str) -> Vec<u8> {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let object = std::env::temp_dir().join(format!("kraken_objects_{}_{count}.o", std::process::id()));
        let source = object.with_extension("c");
        std::fs::write(&source, code).unwrap();
        let mut clang = Command::new("clang");
        clang.arg(format!("--target={system}")).args(flags).arg("-c").arg(&source).arg("-o").arg(&object);
        let out = clang.output().unwrap();
        assert!(out.status.success(), "{system}: {}", String::from_utf8_lossy(&out.stderr));
        let data = std::fs::read(&object).unwrap();
        let _ = std::fs::remove_file(object);
        let _ = std::fs::remove_file(source);
        data
    }

    fn described() -> Vec<&'static str> {
        [&["-O3"][..], &crate::calls::DESCRIBE].concat()
    }

    fn function<'a, 'b>(all: &'b [Function<'a>], name: &str) -> &'b Function<'a> {
        all.iter().find(|f| f.name == name).unwrap_or_else(|| panic!("no {name} in {all:#?}"))
    }

    /// The function, line and column of each place.
    fn short<'a>(piece: &Piece<'a>) -> Vec<(&'a str, u32, u32)> {
        piece.places.iter().map(|place| (place.function, place.line, place.col)).collect()
    }

    #[test]
    fn optimized_code_lists_each_call_with_all_functions() {
        let col = |line: usize, mark: &str| CODE.lines().nth(line - 1).unwrap().find(mark).unwrap() as u32 + 6;
        let (a, b, c) = (col(5, "/*a*/"), col(4, "/*b*/"), col(3, "/*c*/"));
        for system in SYSTEMS {
            let flags = [&described()[..], &["-ffunction-sections"]].concat();
            let binary = Binary::read(compile(system, &flags, CODE)).unwrap();
            let all = binary.functions().unwrap();
            let first = function(&all, "first");
            assert!(first.is_exact, "{system}");
            let of = |callee: &str| first.pieces.iter().find(|piece| piece.callee == Some(callee)).unwrap();
            assert_eq!(short(of("kr_ask")), [("third", 3, c), ("second", 4, b), ("first", 5, a)], "{system}");
            assert_eq!(short(of("kr_panic_it"))[1..], [("second", 4, b), ("first", 5, a)], "{system}");
            assert_eq!(first.pieces.len(), 2, "{system}: {first:#?}");
            assert!(first.pieces.iter().all(|piece| piece.end <= first.size), "{system}");
            // For Linux, clang doesn't list the calls of the others.
            let (by_value, alone) = (function(&all, "by_value"), function(&all, "alone"));
            let call = ("by_value", 6, CODE.lines().nth(5).unwrap().rfind("f(x)").unwrap() as u32 + 1);
            assert!(by_value.pieces.iter().any(|piece| short(piece) == [call]), "{system}: {by_value:#?}");
            if by_value.is_exact {
                assert_eq!((by_value.pieces.len(), by_value.pieces[0].callee), (1, None), "{system}");
                assert_eq!(alone.pieces, [], "{system}");
            } else {
                assert!(system.contains("linux"));
                assert_eq!(alone.pieces.last().unwrap().end, alone.size, "{system}");
            }
        }
    }

    /// clang drops such a copy if it doesn't put it into a function, and then says nothing about the calls of it.
    #[test]
    fn a_call_of_a_copy_that_clang_dropped_is_listed() {
        let asks = vec!["kr_ask(x)"; 14].join(" * x + ");
        let code = format!(
            "extern int kr_ask(int);
extern int large(int x);
extern inline __attribute__((gnu_inline)) int large(int x) {{ return {asks}; }}
static inline int middle(int x) {{ return large(x + 1) * 2; }}
int outer(int x) {{ return middle(x) + kr_ask(large(x)); }}
int jumps(int x) {{ return large(x); }}
"
        );
        let at = |line: usize| (line as u32, code.lines().nth(line - 1).unwrap().rfind("large(x").unwrap() as u32 + 1);
        for system in SYSTEMS {
            let flags = [&described()[..], &["-ffunction-sections"]].concat();
            let binary = Binary::read(compile(system, &flags, &code)).unwrap();
            let all = binary.functions().unwrap();
            let outer = function(&all, "outer");
            assert!(outer.is_exact, "{system}");
            let of = |callee: &str| outer.pieces.iter().filter(|piece| piece.callee == Some(callee)).map(short).collect::<Vec<_>>();
            let ((_, inner), (_, own)) = (at(4), at(5));
            let place = code.lines().nth(4).unwrap().find("middle").unwrap() as u32 + 1;
            let mut found = of("large");
            found.sort();
            assert_eq!(found, [vec![("middle", 4, inner), ("outer", 5, place)], vec![("outer", 5, own)]], "{system}");
            assert_eq!((outer.pieces.len(), of("kr_ask").len()), (3, 1), "{system}: {outer:#?}");
            // A jump comes back to the function before, so it is no call.
            let jumps = function(&all, "jumps").pieces.iter().filter(|piece| piece.callee.is_some());
            assert_eq!(jumps.count(), 0, "{system}");
        }
    }

    #[test]
    fn other_code_is_cut_where_the_place_changes() {
        for system in SYSTEMS {
            let binary = Binary::read(compile(system, &["-O0", "-gdwarf-4"], CODE)).unwrap();
            let all = binary.functions().unwrap();
            let first = function(&all, "first");
            assert!(!first.is_exact, "{system}");
            assert_eq!(first.pieces.last().unwrap().end, first.size, "{system}");
            let col = CODE.lines().nth(4).unwrap().find("second").unwrap() as u32 + 1;
            assert!(first.pieces.iter().any(|piece| short(piece) == [("first", 5, col)]), "{system}: {first:#?}");
        }
    }

    /// On Linux, clang describes where such a variable is in another way than all else. The runtime has some.
    #[test]
    fn code_with_a_variable_of_a_thread_can_be_read() {
        let code = format!("{CODE}static _Thread_local int depth;\nint deeper(int x) {{ depth += x; return first(depth); }}\n");
        for system in SYSTEMS {
            for flags in [&["-O0", "-gdwarf-4"][..], &described()] {
                let binary = Binary::read(compile(system, flags, &code)).unwrap_or_else(|| panic!("{system} {flags:?}"));
                let all = binary.functions().unwrap();
                assert!(!function(&all, "deeper").pieces.is_empty(), "{system} {flags:?}");
            }
        }
    }

    /// clang makes one call out of two that are the same, and then it doesn't say how `check` was called. With `nomerge`,
    /// each one stays and has its place.
    #[test]
    fn a_call_that_was_two_has_no_place() {
        let code = "WHAT _Noreturn extern void kr_panic_it(const int*);
extern int kr_ask(int);
extern const int places[];
static inline int check(int x) { int y = kr_ask(x); if (y > 7) kr_panic_it(&places[3]); return y; }
static inline int left(int x) { return check(x) + 1; }
static inline int right(int x) { return check(x) * 3; }
int both(int x) { return left(x) + right(x + 1); }
";
        for system in SYSTEMS {
            let places = |what: &str| {
                let binary = Binary::read(compile(system, &described(), &code.replace("WHAT", what))).unwrap();
                let all = binary.functions().unwrap();
                let pieces = function(&all, "both").pieces.iter();
                let ends = pieces.filter(|piece| piece.callee == Some("kr_panic_it"));
                // Without a column, the line is only that of the function.
                let place = |place: &Place| (place.function.to_string(), if place.col == 0 { 0 } else { place.line });
                ends.map(|piece| piece.places.iter().map(place).collect::<Vec<_>>()).collect::<Vec<_>>()
            };
            let at = |list: &[(&str, u32)]| list.iter().map(|(name, line)| (name.to_string(), *line)).collect::<Vec<_>>();
            assert_eq!(places(""), [at(&[("both", 0)])], "{system}");
            let mut each = places("__attribute__((nomerge))");
            each.sort();
            assert_eq!(each, [at(&[("check", 4), ("left", 5), ("both", 7)]), at(&[("check", 4), ("right", 6), ("both", 7)])], "{system}");
        }
    }

    #[test]
    fn a_damaged_file_is_no_problem() {
        let mut next = 7u64;
        let mut random = |below: usize| {
            next = next.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (next >> 33) as usize % below
        };
        for system in SYSTEMS {
            let right = compile(system, &described(), CODE);
            for _ in 0..3000 {
                let mut data = right.clone();
                for _ in 0..=random(4) {
                    let at = random(data.len());
                    data[at] = random(256) as u8;
                }
                if random(4) == 0 {
                    data.truncate(random(data.len()));
                }
                if let Some(binary) = Binary::read(data) {
                    let _ = (binary.functions(), binary.addresses());
                }
            }
        }
    }

    #[test]
    fn other_names_for_others_and_the_same_for_itself() {
        let code = "extern int asked(int); extern int other(int); extern __attribute__((weak)) int maybe(int);
int shared = 4; __thread int own_to_each = 5; __attribute__((weak)) int soft(void) { return 9; }
static __attribute__((noinline)) int asked_here(int x) { return x + shared; }
int first(int x) { return asked(x) + other(x) + asked_here(x) + soft() + own_to_each + (maybe ? maybe(x) : 0); }
int second(int x) { return first(x) + 1; }
";
        for system in SYSTEMS {
            for flags in [&["-O0", "-g"][..], &["-O2", "-ffunction-sections", "-fdata-sections"]] {
                let before = compile(system, flags, code);
                let names = |data: &[u8]| {
                    let object = Binary::read(data.to_vec()).expect("is an object file");
                    let sorted = |names: HashSet<&str>| {
                        let mut names: Vec<String> = names.into_iter().filter(|name| !name.starts_with("__tls") && !name.starts_with("_tlv")).map(str::to_string).collect();
                        names.sort();
                        names.join(" ")
                    };
                    (sorted(object.given()), sorted(object.needed()))
                };
                let (given, needed) = names(&before);
                assert_eq!(given, "first own_to_each second shared soft", "{system} {flags:?}");
                assert!(needed.starts_with("asked other"), "{system} {flags:?}: {needed}");
                let object = Binary::read(before.clone()).expect("is an object file");
                assert_eq!(object.defaults(), HashSet::from(["soft"]), "{system} {flags:?}");
                // `asked` is from another file of the same library, and `other` from somewhere else.
                let new = renamed(before.clone(), |name| (name != "other" && name != "maybe" && !name.starts_with("_tlv")).then(|| format!("kr_c.a.{name}"))).expect("is an object file");
                let (given, needed) = names(&new);
                assert_eq!(given, "kr_c.a.first kr_c.a.own_to_each kr_c.a.second kr_c.a.shared kr_c.a.soft", "{system} {flags:?}");
                assert!(needed.contains("kr_c.a.asked") && needed.contains("other"), "{system} {flags:?}: {needed}");
                // Everything else is where it was.
                let same = Binary::read(new).expect("is an object file");
                let old = Binary::read(before.clone()).expect("is an object file");
                let code = |binary: &Binary| binary.sections.iter().map(|section| (section.name.clone(), section.bytes.clone())).collect::<Vec<_>>();
                let mut both = [code(&old), code(&same)];
                both.iter_mut().for_each(|sections| sections.retain(|(name, _)| !name.contains("strtab")));
                assert_eq!(both[0], both[1], "{system} {flags:?}");
                assert!(renamed(before.clone(), |_| None).is_some_and(|same| same == before), "{system} {flags:?}");
            }
        }
        assert!(renamed(b"no object file".to_vec(), |_| None).is_none());
        // A file that ends too early is an error, and no crash.
        let whole = compile(SYSTEMS[3], &[], code);
        for len in (0..whole.len()).step_by(7) {
            let _ = renamed(whole[..len].to_vec(), |name| Some(format!("x{name}")));
        }
    }

    /// Without its new name, a program would take the function from the library of the system, or from nowhere.
    #[test]
    fn every_call_to_an_own_copy_has_its_name() {
        use crate::runtime::{COMPRESS_NAMES_H, KRAKEN_COMPRESS_H, KRAKEN_SQLITE_H, KRAKEN_TLS_H, SQLITE_NAMES_H, TLS_NAMES_H};
        let tls = ["SSL_", "TLS_", "X509_", "BIO_", "ERR_", "EVP_", "PEM_", "OPENSSL_", "CRYPTO_", "GENERAL_", "ASN1_"];
        let all: [(&str, &str, &[&str]); 3] =
            [(KRAKEN_TLS_H, TLS_NAMES_H, &tls), (KRAKEN_SQLITE_H, SQLITE_NAMES_H, &["sqlite3_"]), (KRAKEN_COMPRESS_H, COMPRESS_NAMES_H, &["libdeflate_"])];
        for (header, names, starts) in all {
            let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
            let mut count = 0;
            for (at, _) in header.match_indices('(') {
                let word = &header[header[..at].rfind(|c| !is_word(c)).map_or(0, |before| before + 1)..at];
                if starts.iter().any(|start| word.starts_with(start)) && word.contains(|c: char| c.is_ascii_lowercase()) {
                    assert!(names.contains(&format!("#define {word} {OWN_COPY}{word}\n")), "{word}");
                    count += 1;
                }
            }
            assert!(count > 5, "{count} calls");
        }
    }
}
