//! Which functions each C file of a large program gets.
//!
//! Clang only knows what is in one file. In a small program that is everything: it puts small functions into the ones
//! that call them, and sees for each function where all of its calls are. A large program is cut into files, so that they
//! can be compiled at the same time. These rules give each file what the same code needs to be as fast there:
//!
//! 1. A function that only one function calls moves into the file of that one, if a call runs often.
//! 2. Small functions that run often are copied into the files that call them.
//! 3. A function that no other file names is `static`, and one that only one function calls is `static` in each file that
//!    has a copy of that function.
//! 4. A function that runs often takes and frees small blocks of memory without a call.
//!
//! A function whose only caller is in a recursion stays as it is: inside its caller, its variables would be on the stack once
//! for each call.
//!
//! "Often" means in a loop, or in a function that is called in one. Unlike `-flto`, this works with every linker, and
//! files that did not change stay in the cache. The result only depends on the program.

use std::collections::{HashMap, HashSet};
use std::iter;

use crate::calls;
use crate::codegen_c::Declared;

/// The largest function that other files get a copy of, with the static functions it calls. See `CFn::size`.
const MAX_SHARED_FN: usize = 800;

/// A function up to this size without a call is hardly longer than a call of it, so there is always a copy.
const ALWAYS_SHARED_FN: usize = 100;

/// The largest function that is copied for a call that is not in a loop itself, but in a function that is called in one.
/// With 800, the first build of a program with 1,000 functions takes 17 % longer.
const MAX_SHARED_BELOW_LOOP: usize = 250;

/// The most calls in one. Clang counts 25 for a call and only puts a function into another one up to 250, so a copy with
/// more calls would nearly always be for nothing.
const MAX_SHARED_CALLS: usize = 8;

/// The same for a function that only calculates, without a jump or a call. Its code is long in C and short for the
/// processor: `fe_sq` and `fe_mul` of `std/crypto` have 4,900 and 6,600 bytes, and `x25519` takes 20 % longer without a
/// copy of them in its loop.
const MAX_SHARED_CALCULATION: usize = 8000;

/// The largest function that moves to its caller, and how much moves into one file. The files are compiled at the same
/// time, so a very large one would hold up the build.
const MAX_MOVED_FN: usize = 8000;
const MAX_MOVED: usize = 16 * 1024;

/// How deep the calls are followed for copies. `random.pick` needs that many.
const DEPTH: usize = 5;

/// The end of the name of an inner function, see `emit_noalias` in `codegen_c.rs`.
const INNER: &str = "__noalias";

const STATIC: &str = "KR_UNUSED static ";
const COPY: &str = "extern inline __attribute__((gnu_inline)) ";

/// The C code of a large program.
pub(crate) struct Program<'a> {
    pub header: &'a str,
    /// What the files declare themselves, if they name it.
    pub declared: &'a [Declared],
    pub files: &'a [&'a str],
    /// The C code that is compiled beside the files. What it names has to be there for every file.
    pub others: &'a [&'a str],
    /// Whether the runtime shows its lists of free blocks, so that `kr_short_xmalloc` works.
    pub has_short_way: bool,
}

/// The words in C code.
fn words(c: &str) -> impl Iterator<Item = &str> {
    let is_word = |b: &u8| b.is_ascii_alphanumeric() || *b == b'_';
    let mut at = 0;
    iter::from_fn(move || {
        let bytes = c.as_bytes();
        at += bytes[at..].iter().position(is_word)?;
        let start = at;
        at += bytes[at..].iter().position(|b| !is_word(b)).unwrap_or(bytes.len() - at);
        Some(&c[start..at])
    })
}

fn is_generated(word: &str) -> bool {
    ["kr_", "Kr", "KR_"].iter().any(|start| word.trim_start_matches('_').starts_with(start))
}

/// The words in C code that can name something Kraken generated.
pub(crate) fn generated_names(c: &str) -> impl Iterator<Item = &str> {
    words(c).filter(|word| is_generated(word))
}

/// The place after the line that includes the shared header.
fn after_header(c: &str) -> Option<usize> {
    const HEADER: &str = "#include \"kr_shared.h\"\n";
    let at = c.find(HEADER)? + HEADER.len();
    Some(at + if c[at..].starts_with("#endif\n") { "#endif\n".len() } else { 0 })
}

/// A file with a declaration of each function it names, right after the shared header. The header has none of them, so
/// that a new function only changes the files that use it.
pub(crate) fn with_declared(declared: &[Declared], c: &str) -> String {
    let Some(at) = after_header(c) else { return c.to_string() };
    [&c[..at], &crate::codegen_c::declared_for(declared, c), &c[at..]].concat()
}

/// A name in the code of a function.
struct Name<'a> {
    text: &'a str,
    in_loop: bool,
    /// It calls `TAKE` or `FREE`.
    is_memory: bool,
}

const TAKE: &str = "kr_xmalloc";
const FREE: &str = "kr_free";

/// Whether a place in a line of C is in a text or a comment. The program can print anything, also `kr_free(`.
fn is_in_text(line: &str, at: usize) -> bool {
    let before = &line.as_bytes()[..at];
    let (mut i, mut in_text) = (0, false);
    while i < before.len() {
        let skipped = match before[i] {
            b'\\' if in_text => 2,
            b'"' => {
                in_text = !in_text;
                1
            }
            // A character, such as '"' or '\''.
            b'\'' if !in_text => match line[i + 1..].strip_prefix('\\') {
                Some(rest) if !rest.is_empty() => 3 + rest.bytes().skip(1).position(|b| b == b'\'').map_or(0, |end| end + 1),
                _ if line.as_bytes().get(i + 2) == Some(&b'\'') => 3,
                _ => 1,
            },
            b'/' if !in_text && line[i..].starts_with("/*") => line[i + 2..].find("*/").map_or(line.len(), |end| end + 4),
            _ => 1,
        };
        i += skipped;
    }
    in_text || i > at
}

/// A function in one of the files, or something else that only a closure in this file needs.
struct CFn<'a> {
    name: &'a str,
    file: usize,
    text: &'a str,
    /// The names in it, from its head to its end.
    names: Vec<Name<'a>>,
    /// How many of them are in the head.
    in_head: usize,
    /// The bytes of C that clang makes code from. What only declares a variable or tells clang what is always true
    /// doesn't count, and neither do the marks in front of calls. A long name counts like a short one: the ones of the
    /// library often have more than 40 bytes.
    size: usize,
    /// How often it calls a generated function.
    calls: usize,
    has_jump: bool,
    /// Only seen in its own file, so a copy of a function that calls it needs a copy of this one too.
    is_static: bool,
    /// A copy of it would be something else, or would never be used.
    stays_alone: bool,
    /// Nothing else names it than the calls in one function. Then it can be static wherever that function is.
    has_one_caller: bool,
    /// That function is in a recursion.
    keeps_frame: bool,
    /// If it is static, clang puts it into its caller however large it is. With several calls, only if it is small.
    has_one_call: bool,
}

/// A name of this length and a shorter one count the same.
const LONG_NAME: usize = 16;

/// The bytes that count in a line that tells clang what is always true.
fn size_with_facts(line: &str) -> usize {
    const ALWAYS: &str = "KR_ALWAYS(";
    let size_of = |c: &str| {
        let names: usize = generated_names(c).map(|name| name.len().saturating_sub(LONG_NAME)).sum();
        c.len().saturating_sub(names + calls::size_of_marks(c))
    };
    let (mut size, mut rest) = (size_of(line), line);
    while let Some(at) = rest.find(ALWAYS) {
        rest = &rest[at..];
        let mut open = 0;
        let end = rest.find(|ch: char| {
            open += i32::from(ch == '(') - i32::from(ch == ')');
            ch == ')' && open == 0
        });
        // With the `)` and the `;`.
        let (condition, after) = rest.split_at(end.map_or(rest.len(), |end| (end + 2).min(rest.len())));
        size = size.saturating_sub(size_of(condition));
        rest = after;
    }
    size
}

impl<'a> CFn<'a> {
    fn read(file: usize, text: &'a str) -> Self {
        let mut f = Self {
            name: "",
            file,
            text,
            names: Vec::new(),
            in_head: 0,
            size: 0,
            calls: 0,
            has_jump: false,
            is_static: false,
            stays_alone: false,
            has_one_caller: false,
            keeps_frame: false,
            has_one_call: false,
        };
        // Where each block starts, and the lines of each loop: between the start of a block and a jump back to it.
        let mut blocks: HashMap<&str, usize> = HashMap::new();
        let mut loops: Vec<(usize, usize)> = Vec::new();
        // The first name of each line.
        let mut first_names = Vec::new();
        for (at, line) in text.lines().enumerate() {
            first_names.push(f.names.len());
            f.read_line(at, line, &mut blocks, &mut loops);
            if at == 0 {
                f.in_head = f.names.len();
            }
        }
        first_names.push(f.names.len());
        for (start, end) in loops {
            f.names[first_names[start]..first_names[end + 1]].iter_mut().for_each(|name| name.in_loop = true);
        }
        f
    }

    fn read_line(&mut self, at: usize, line: &'a str, blocks: &mut HashMap<&'a str, usize>, loops: &mut Vec<(usize, usize)>) {
        let line = line.trim_start();
        if let Some(block) = line.strip_suffix(":;") {
            blocks.insert(block, at);
            return;
        }
        let is_head = at == 0;
        let (mut long, mut has_facts) = (0, false);
        let mut before = "";
        for word in words(line) {
            let end = word.as_ptr() as usize + word.len() - line.as_ptr() as usize;
            let is_called = line[end..].starts_with('(');
            if is_head && is_called && self.name.is_empty() {
                self.name = word;
            }
            if before == "goto" {
                self.has_jump = true;
                loops.extend(blocks.get(word).map(|start| (*start, at)));
            }
            match word {
                "static" if is_head => self.is_static |= self.name.is_empty(),
                // A variable that is `static` in a function must not exist twice.
                "static" | "KR_NOINLINE" => self.stays_alone = true,
                "KR_UNLIKELY" => self.has_jump = true,
                "KR_ALWAYS" => has_facts = true,
                _ => {}
            }
            before = word;
            if is_generated(word) {
                let start = end - word.len();
                let is_field = line[..start].ends_with(['.', '>']);
                let is_memory = is_called && [TAKE, FREE].contains(&word) && !is_field && !is_in_text(line, start);
                self.names.push(Name { text: word, in_loop: false, is_memory });
                long += word.len().saturating_sub(LONG_NAME);
                self.calls += usize::from(!is_head && is_called && word.starts_with("kr_"));
            }
        }
        // The lines with `#` only give a parameter its name.
        if is_head || line.starts_with("KR_UNUSED ") || line.starts_with('#') {
            return;
        }
        self.size += if has_facts { size_with_facts(line) } else { line.len().saturating_sub(long + calls::size_of_marks(line)) };
    }

    fn is_code(&self) -> bool {
        self.size > 0
    }

    /// True if it only calculates, from its start to its end.
    fn is_calculation(&self) -> bool {
        !self.has_jump && self.calls == 0
    }

    fn is_tiny(&self) -> bool {
        self.size <= ALWAYS_SHARED_FN && self.calls == 0
    }

    /// The names after the head.
    fn used(&self) -> &[Name<'a>] {
        &self.names[self.in_head..]
    }
}

/// A part of a file.
#[derive(Clone, Copy)]
enum Piece<'a> {
    Text(&'a str),
    /// The place in the list of all functions.
    Function(usize),
}

struct CFile<'a> {
    pieces: Vec<Piece<'a>>,
    /// The names outside of its functions, and in their heads, without the names of the functions themselves.
    outside: HashSet<&'a str>,
}

impl<'a> CFile<'a> {
    fn len(&self, functions: &[CFn]) -> usize {
        let len = |piece: &Piece| match piece {
            Piece::Text(text) => text.len(),
            Piece::Function(at) => functions[*at].text.len(),
        };
        self.pieces.iter().map(len).sum()
    }
}

/// What a line declares for a closure, if it does: the struct with its variables, or the places of its checks. Only
/// the file with the closure has them, so a copy needs them like a static function.
fn declared_for_closure(line: &str) -> Option<&str> {
    let name = match line.strip_prefix("typedef struct { ") {
        Some(fields) => fields.strip_suffix(';')?.rsplit(' ').next()?,
        None => line.strip_prefix("extern const KrAt ")?.split('[').next()?,
    };
    ["KrOutside_", "kr_at_"].iter().any(|start| name.starts_with(start)).then_some(name)
}

/// Reads a file. Its functions are added to `functions`. One starts with a line that ends in `) {`, and ends with the
/// first `}` that is not indented.
fn read_file<'a>(file: usize, c: &'a str, functions: &mut Vec<CFn<'a>>) -> CFile<'a> {
    let mut found = CFile { pieces: Vec::new(), outside: HashSet::new() };
    let (mut at, mut text) = (0, 0);
    while at < c.len() {
        let line_end = c[at..].find('\n').map_or(c.len(), |len| at + len);
        let line = &c[at..line_end];
        let starts = line.ends_with(") {") && line.starts_with(|ch: char| ch.is_ascii_alphabetic());
        let end = if starts { c[line_end..].find("\n}\n").map(|len| line_end + len + 3) } else { None };
        let Some(end) = end else {
            found.outside.extend(generated_names(line));
            let end = (line_end + 1).min(c.len());
            if let Some(name) = declared_for_closure(line) {
                let mut f = CFn::read(file, &c[at..end]);
                (f.name, f.is_static) = (name, true);
                functions.push(f);
            }
            at = line_end + 1;
            continue;
        };
        found.pieces.push(Piece::Text(&c[text..at]));
        found.pieces.push(Piece::Function(functions.len()));
        let f = CFn::read(file, &c[at..end]);
        found.outside.extend(f.names[..f.in_head].iter().map(|name| name.text).filter(|name| *name != f.name));
        functions.push(f);
        (at, text) = (end, end);
    }
    found.pieces.push(Piece::Text(&c[text..]));
    found
}

/// A copy of a function in a file of another one.
enum Copied<'a> {
    /// As it is, because it is static.
    Static(usize),
    Shared(usize),
    /// Two versions of functions with closures can call each other, so one is called before it is there.
    Head(&'a str),
}

struct Placement<'a> {
    program: &'a Program<'a>,
    files: Vec<CFile<'a>>,
    functions: Vec<CFn<'a>>,
    /// The place of each name in `Program::declared`.
    declared: HashMap<&'a str, usize>,
    /// What every file has from the header.
    in_header: HashSet<&'a str>,
    /// The functions that are called in a loop somewhere.
    often: HashSet<&'a str>,
}

/// The files, with everything each of them needs.
pub(crate) fn placed<'a>(program: &'a Program<'a>) -> Vec<String> {
    let mut functions = Vec::new();
    let files = program.files.iter().enumerate().map(|(file, c)| read_file(file, c, &mut functions)).collect();
    let in_loops = functions.iter().flat_map(|f| f.used()).filter(|name| name.in_loop);
    let often: HashSet<&str> = in_loops.map(|name| name.text).collect();
    let mut placement = Placement {
        program,
        files,
        declared: program.declared.iter().enumerate().map(|(at, one)| (&one.name[..], at)).collect(),
        in_header: generated_names(program.header).collect(),
        often,
        functions,
    };
    placement.move_to_callers();
    let copies = placement.copies();
    placement.write(&copies)
}

impl<'a> Placement<'a> {
    /// The functions that every file could name, by name.
    fn shared(&self) -> HashMap<&'a str, usize> {
        let is_known = |name: &str| self.declared.contains_key(name) || self.in_header.contains(name);
        let shared = self.functions.iter().enumerate().filter(|(_, f)| !f.is_static && is_known(f.name));
        shared.map(|(at, f)| (f.name, at)).collect()
    }

    /// For each function, whether it can call itself, maybe through others. Also true for the ones between two such
    /// circles, which only means that they stay as they are.
    fn recursive(&self) -> Vec<bool> {
        let of_all: HashMap<&str, usize> =
            self.functions.iter().enumerate().filter(|(_, f)| !f.is_static).map(|(at, f)| (f.name, at)).collect();
        let of_file: HashMap<(usize, &str), usize> =
            self.functions.iter().enumerate().filter(|(_, f)| f.is_static).map(|(at, f)| ((f.file, f.name), at)).collect();
        let mut calls = vec![Vec::new(); self.functions.len()];
        let mut callers = calls.clone();
        for (by, f) in self.functions.iter().enumerate() {
            for Name { text, .. } in f.used() {
                if let Some(at) = of_file.get(&(f.file, *text)).or_else(|| of_all.get(text)) {
                    calls[by].push(*at);
                    callers[*at].push(by);
                }
            }
        }
        // What is left without the functions that call no other one, again and again, and then without the uncalled ones.
        let mut is_left = vec![true; calls.len()];
        for (from, to) in [(&calls, &callers), (&callers, &calls)] {
            let mut count: Vec<usize> = from.iter().map(|next| next.iter().filter(|at| is_left[**at]).count()).collect();
            let mut done: Vec<usize> = (0..count.len()).filter(|at| is_left[*at] && count[*at] == 0).collect();
            while let Some(at) = done.pop() {
                is_left[at] = false;
                for next in to[at].iter().filter(|next| is_left[**next]) {
                    count[*next] -= 1;
                    if count[*next] == 0 {
                        done.push(*next);
                    }
                }
            }
        }
        is_left
    }

    /// In a small program, clang always puts a function with a single call into its caller. It can't know that there is
    /// only one if the caller is in another file. With several calls in one function, it first puts the values that each
    /// call gives the same into the function, which is then often short enough to go into each call. Only for calls that
    /// run often: everything else that moves would make the largest files larger, and the next build with a change in one
    /// of them slower.
    fn move_to_callers(&mut self) {
        // The only function that calls each one. `None` for the ones that more functions call, and if something else names it.
        let mut callers: HashMap<&str, Option<usize>> = HashMap::new();
        let mut calls: HashMap<&str, usize> = HashMap::new();
        for (at, f) in self.functions.iter().enumerate() {
            for name in f.used().iter().filter(|name| self.declared.contains_key(name.text)) {
                *calls.entry(name.text).or_default() += 1;
                callers.entry(name.text).and_modify(|caller| *caller = caller.filter(|by| *by == at)).or_insert(Some(at));
            }
        }
        let others = self.program.others.iter().flat_map(|c| generated_names(c));
        others.chain(self.in_header.iter().copied()).for_each(|name| {
            callers.remove(name);
        });
        // In a recursion, clang would add the variables of the function to each call, and the stack would be full earlier.
        let is_recursive = self.recursive();
        for f in self.functions.iter_mut().filter(|f| !f.is_static) {
            let caller = callers.get(f.name).copied().flatten();
            f.has_one_caller = caller.is_some();
            f.keeps_frame = caller.is_some_and(|by| is_recursive[by]);
            f.has_one_call = calls.get(f.name) == Some(&1);
        }
        let statics: HashSet<(usize, &str)> = self.functions.iter().filter(|f| f.is_static).map(|f| (f.file, f.name)).collect();
        let of_file = |name: &str, file: usize| {
            let is_known = self.declared.contains_key(name) || self.in_header.contains(name);
            statics.contains(&(file, name)) || (!is_known && self.files[file].outside.contains(name))
        };
        // A function with views has its code in an inner one, which goes where the outer one goes.
        let places: HashMap<&str, usize> =
            self.functions.iter().enumerate().filter(|(_, f)| !f.is_static).map(|(at, f)| (f.name, at)).collect();
        let outer_of = |at: usize| {
            let f = &self.functions[at];
            let outer = *places.get(f.name.strip_suffix(INNER)?)?;
            let is_alone = !self.files[f.file].outside.contains(f.name);
            (f.is_static && is_alone && self.functions[outer].file == f.file).then_some(outer)
        };
        let outer: Vec<Option<usize>> = (0..self.functions.len()).map(outer_of).collect();
        let mut inner = vec![None; outer.len()];
        outer.iter().enumerate().for_each(|(at, outer)| outer.iter().for_each(|outer| inner[*outer] = Some(at)));
        let size_of = |at: usize| self.functions[at].size + inner[at].map_or(0, |at: usize| self.functions[at].size);
        let sizes: Vec<usize> = (0..self.functions.len()).map(size_of).collect();
        let caller_of = |at: usize| {
            if outer[at].is_some() {
                return outer[at];
            }
            let f = &self.functions[at];
            let by = (*callers.get(f.name)?)?;
            let caller = &self.functions[outer[by].unwrap_or(by)];
            let runs_often = self.often.contains(f.name) || self.often.contains(caller.name);
            // What only its own file has can't be somewhere else.
            let inner = inner[at].map(|at| &self.functions[at]);
            let is_inner = |name: &str| inner.is_some_and(|inner| inner.name == name);
            let is_free = |f: &CFn| {
                !f.stays_alone && !f.names.iter().any(|name| of_file(name.text, f.file) && !is_inner(name.text))
            };
            let can_move = f.is_code() && !f.is_static && is_free(f) && inner.is_none_or(is_free);
            (runs_often && can_move && !f.keeps_frame && sizes[at] <= MAX_MOVED_FN).then_some(by)
        };
        let next: Vec<Option<usize>> = (0..self.functions.len()).map(caller_of).collect();
        // Callers first, because a function goes where its caller goes. The ones in a circle have none, see `recursive`.
        let mut called = vec![Vec::new(); next.len()];
        next.iter().enumerate().for_each(|(at, by)| by.iter().for_each(|by| called[*by].push(at)));
        let mut order: Vec<usize> = (0..next.len()).filter(|at| next[*at].is_none()).collect();
        let mut room = vec![MAX_MOVED; self.files.len()];
        let mut moved = HashSet::new();
        while !order.is_empty() {
            order = order.iter().flat_map(|by| std::mem::take(&mut called[*by])).collect();
            order.sort_unstable_by_key(|at| (sizes[*at], self.functions[*at].name));
            for at in &order {
                let Some(to) = next[*at].map(|by| self.functions[by].file) else { continue };
                // An inner function is already where its outer one is.
                if to != self.functions[*at].file && sizes[*at] <= room[to] {
                    room[to] -= sizes[*at];
                    for at in [Some(*at), inner[*at]].into_iter().flatten() {
                        (self.functions[at].file, self.functions[at].is_static) = (to, true);
                        moved.insert(at);
                    }
                }
            }
        }
        for file in &mut self.files {
            file.pieces.retain(|piece| !matches!(piece, Piece::Function(at) if moved.contains(at)));
        }
        // In the order of the program, so that each file is the same every time.
        for at in (0..self.functions.len()).filter(|at| moved.contains(at)) {
            self.files[self.functions[at].file].pieces.push(Piece::Function(at));
        }
    }

    /// For each file, copies of the small functions it calls from other files. The compiler can inline them, and never
    /// makes code for the copies themselves, so each function still has one definition for the linker.
    fn copies(&self) -> Vec<Vec<Copied<'a>>> {
        let shared = self.shared();
        // Two files can have different static functions with the same name.
        let statics: HashMap<(usize, &str), usize> =
            self.functions.iter().enumerate().filter(|(_, f)| f.is_static).map(|(at, f)| ((f.file, f.name), at)).collect();
        let small: HashMap<usize, Vec<usize>> = shared
            .values()
            .filter(|at| self.functions[**at].calls <= MAX_SHARED_CALLS)
            .filter_map(|at| Some((*at, self.statics_of(&self.functions[*at], &statics)?)))
            .collect();
        (0..self.files.len()).map(|file| self.copies_for(file, &shared, &statics, &small)).collect()
    }

    /// The static functions that a function needs, in the order of their file, so nearly each is there before it is
    /// called. Nothing if they are too large together, or need anything else that only their own file has.
    fn statics_of(&self, first: &CFn<'a>, statics: &HashMap<(usize, &str), usize>) -> Option<Vec<usize>> {
        let outside = &self.files[first.file].outside;
        let mut needed: Vec<usize> = Vec::new();
        let mut size = 0;
        let mut next = Some(first);
        let mut done = 0;
        while let Some(f) = next {
            size += f.size;
            let most = if needed.is_empty() && f.is_calculation() { MAX_SHARED_CALCULATION } else { MAX_SHARED_FN };
            if size > most || f.stays_alone {
                return None;
            }
            for Name { text, .. } in &f.names {
                match statics.get(&(first.file, *text)) {
                    Some(at) if needed.contains(at) => {}
                    Some(at) => needed.push(*at),
                    None if self.declared.contains_key(text) || self.in_header.contains(text) => {}
                    None if outside.contains(text) => return None,
                    None => {}
                }
            }
            next = needed.get(done).map(|at| &self.functions[*at]);
            done += 1;
        }
        needed.sort_unstable();
        Some(needed)
    }

    fn copies_for(
        &self,
        file: usize,
        shared: &HashMap<&'a str, usize>,
        statics: &HashMap<(usize, &str), usize>,
        small: &HashMap<usize, Vec<usize>>,
    ) -> Vec<Copied<'a>> {
        let functions = &self.functions;
        // A copy only pays off where a call is most of the work: in a loop, in a function that is small itself or runs in
        // a loop, or if the copy is as short as the call. Anywhere else, it would only make the build longer.
        let calls_of = |f: &CFn<'a>, calls: &mut Vec<usize>| {
            let most = match f.size {
                ..=MAX_SHARED_FN => usize::MAX,
                _ if self.often.contains(f.name) => MAX_SHARED_BELOW_LOOP,
                _ => 0,
            };
            for name in &f.names {
                let Some(at) = shared.get(name.text).filter(|at| small.contains_key(*at)) else { continue };
                if name.in_loop || functions[*at].size <= most || functions[*at].is_tiny() {
                    calls.push(*at);
                }
            }
        };
        let mut copies = Vec::new();
        let mut room = (self.files[file].len(functions) / 4).max(16 * 1024);
        let mut calls = Vec::new();
        functions.iter().filter(|f| f.file == file).for_each(|f| calls_of(f, &mut calls));
        let mut seen: HashSet<usize> = HashSet::new();
        // The static functions of other files that are in this one already, with the file each is from.
        let mut has: HashMap<&str, usize> = HashMap::new();
        let is_here = |name: &str, from: usize, has: &HashMap<&str, usize>| {
            if statics.contains_key(&(file, name)) { Some(file == from) } else { has.get(name).map(|home| *home == from) }
        };
        for _ in 0..DEPTH {
            let mut next = std::mem::take(&mut calls);
            next.retain(|at| functions[*at].file != file && seen.insert(*at));
            // Always in the same order, or the cache would never have the file.
            next.sort_unstable_by_key(|at| (functions[*at].size, functions[*at].name));
            for at in next {
                let (f, needed) = (&functions[at], &small[&at]);
                let size = f.size + needed.iter().map(|at| functions[*at].size).sum::<usize>();
                let is_taken = needed.iter().any(|at| is_here(functions[*at].name, f.file, &has) == Some(false));
                if is_taken || size > room {
                    continue;
                }
                room -= size;
                for (i, at) in needed.iter().enumerate() {
                    let copy = &functions[*at];
                    if has.insert(copy.name, f.file).is_none() {
                        // The ones that are declared have a line at the start of the file.
                        let later = needed[i + 1..].iter().map(|at| &functions[*at]);
                        let is_called = |later: &&CFn| copy.names.iter().any(|name| name.text == later.name);
                        for later in later.filter(|later| !self.declared.contains_key(later.name)).filter(is_called) {
                            copies.push(Copied::Head(later.text.split(" {\n").next().unwrap_or("")));
                        }
                        copies.push(Copied::Static(*at));
                    }
                    calls_of(copy, &mut calls);
                }
                copies.push(Copied::Shared(at));
                calls_of(f, &mut calls);
            }
        }
        copies
    }

    fn write(&self, copies: &[Vec<Copied<'a>>]) -> Vec<String> {
        // What each file declares, as places in `Program::declared`.
        let used: Vec<Vec<usize>> = copies.iter().enumerate().map(|(file, copies)| self.used_in(file, copies)).collect();
        // How many files name each of them, and whether one of those doesn't have it.
        let mut files = vec![0; self.program.declared.len()];
        let mut is_missing = vec![false; files.len()];
        for (file, used) in used.iter().enumerate() {
            let has: HashSet<&str> = self.all_in(file, &copies[file]).map(|f| f.name).collect();
            for at in used {
                files[*at] += 1;
                is_missing[*at] |= !has.contains(&self.program.declared[*at].name[..]);
            }
        }
        let others = self.program.others.iter().flat_map(|c| generated_names(c));
        for at in others.chain(self.in_header.iter().copied()).filter_map(|name| self.declared.get(name)) {
            (files[*at], is_missing[*at]) = (files[*at] + 1, true);
        }
        let is_static = |f: &CFn| {
            let can_be = |at: &usize| files[*at] == 1 || (f.has_one_caller && !is_missing[*at]);
            f.is_static || (!(f.keeps_frame && f.has_one_call) && self.declared.get(f.name).is_some_and(can_be))
        };

        let write = |(at, file): (usize, &CFile)| {
            let (copies, used) = (&copies[at], &used[at]);
            let Some(Piece::Text(first)) = file.pieces.first() else { return String::new() };
            // Nowhere if the file doesn't include the header.
            let (start, rest) = first.split_at(after_header(first).unwrap_or(0));
            let has_header = !start.is_empty();
            let mut out = String::with_capacity(file.len(&self.functions) * 5 / 4);
            out.push_str(start);
            let here: HashSet<&str> = self.all_in(at, copies).filter(|f| is_static(f)).map(|f| f.name).collect();
            for one in used.iter().map(|at| &self.program.declared[*at]).filter(|_| has_header) {
                if here.contains(&one.name[..]) {
                    out.push_str(STATIC);
                    out.push_str(&one.line.replacen("extern ", "", 1));
                } else {
                    out.push_str(&one.line);
                }
            }
            for copy in copies.iter().filter(|_| has_header) {
                match copy {
                    Copied::Head(head) => {
                        out.push_str(head);
                        out.push_str(";\n");
                    }
                    Copied::Static(at) => self.write_function(&self.functions[*at], &mut out),
                    Copied::Shared(at) if is_static(&self.functions[*at]) => self.write_function(&self.functions[*at], &mut out),
                    Copied::Shared(at) => {
                        out.push_str(COPY);
                        self.write_text(&self.functions[*at], &mut out);
                    }
                }
            }
            out.push_str(rest);
            for piece in &file.pieces[1..] {
                match piece {
                    Piece::Text(text) => out.push_str(text),
                    Piece::Function(at) if is_static(&self.functions[*at]) => self.write_function(&self.functions[*at], &mut out),
                    Piece::Function(at) => self.write_text(&self.functions[*at], &mut out),
                }
            }
            out
        };
        self.files.iter().enumerate().map(write).collect()
    }

    /// The functions in a file, with the copies.
    fn all_in(&self, file: usize, copies: &[Copied]) -> impl Iterator<Item = &CFn<'a>> {
        let copied = copies.iter().filter_map(|copy| match copy {
            Copied::Static(at) | Copied::Shared(at) => Some(&self.functions[*at]),
            Copied::Head(_) => None,
        });
        self.functions.iter().filter(move |f| f.file == file).chain(copied)
    }

    /// The places in `Program::declared` of everything that a file names, in order.
    fn used_in(&self, file: usize, copies: &[Copied]) -> Vec<usize> {
        let names = self.all_in(file, copies).flat_map(|f| &f.names).map(|name| name.text);
        let outside = self.files[file].outside.iter().copied();
        let mut used: Vec<usize> = names.chain(outside).filter_map(|name| self.declared.get(name).copied()).collect();
        used.sort_unstable();
        used.dedup();
        used
    }

    /// A static function, with the word in front if it hasn't got it.
    fn write_function(&self, f: &CFn, out: &mut String) {
        let head = f.text.split('(').next().unwrap_or("");
        if f.is_code() && !words(head).any(|word| word == "static") {
            out.push_str(STATIC);
        }
        self.write_text(f, out);
    }

    fn write_text(&self, f: &CFn, out: &mut String) {
        let runs_often = f.is_static || self.often.contains(f.name);
        let calls = || f.used().iter().filter(|name| name.is_memory);
        let mut done = 0;
        if self.program.has_short_way && calls().any(|name| runs_often || name.in_loop) {
            for name in calls() {
                let at = name.text.as_ptr() as usize - f.text.as_ptr() as usize;
                out.push_str(&f.text[done..at]);
                out.push_str(if name.text == TAKE { "kr_short_xmalloc" } else { "kr_short_free" });
                done = at + name.text.len();
            }
        }
        out.push_str(&f.text[done..]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The files with their copies, if the header declares all functions. Then none of them moves or gets static.
    fn with_copies(header: &str, files: &[&str]) -> Vec<String> {
        placed(&Program { header, declared: &[], files, others: &[], has_short_way: false })
    }

    #[test]
    fn only_small_functions_that_can_be_copied_are() {
        let start = "#ifndef KR_SHARED_H\n#include \"kr_shared.h\"\n#endif\n\n";
        let names = ["small", "last", "table", "state", "count", "large", "cold", "odd", "caller"];
        let mut header = "#define KR_UNUSED __attribute__((unused))\n".to_string();
        header.extend(names.iter().map(|name| format!("extern int kr_fn_{name}(int v0);\n")));
        let last = "int kr_fn_last(int v0) {\n    return v0 + 1;\n}\n";
        let step = "KR_UNUSED static inline int kr_loop_step(int v0) {\n    return v0 * 2;\n}\n";
        let twice = "KR_UNUSED static inline int kr_loop_a(int v0) {\n    return kr_loop_step(kr_loop_step(v0));\n}\n";
        let small = "int kr_fn_small(int v0) {\n    return kr_loop_a(v0) + kr_fn_last(v0) + kr_loop_step(v0);\n}\n";
        let first = [
            start,
            last,
            step,
            twice,
            small,
            // A table in a function, a variable of the file, and a variable that has to exist only once.
            "int kr_fn_table(int v0) {\n    static const int _kr_aconst_0[1] = { 1 };\n    return _kr_aconst_0[v0];\n}\n",
            "static int kr_total;\nint kr_fn_state(int v0) {\n    return kr_total += v0;\n}\n",
            "int kr_fn_count(int v0) {\n    static int count = 0;\n    return count += v0;\n}\n",
            &format!("int kr_fn_large(int v0) {{\n    if (v0 < 3) goto bb1;\n{}bb1:;\n    return v0;\n}}\n", "    v0 = v0 * 3 + 1;\n".repeat(60)),
            "KR_NOINLINE int kr_fn_cold(int v0) {\n    return v0;\n}\n",
            // A static function that cannot be read, because of the bracket before its name.
            "__attribute__((unused)) static int kr_odd(int v0) {\n    return v0;\n}\n",
            "int kr_fn_odd(int v0) {\n    return kr_odd(v0);\n}\n",
        ]
        .concat();
        let calls: Vec<String> = names[..8].iter().map(|name| format!("kr_fn_{name}(v0)")).collect();
        let caller = format!("int kr_fn_caller(int v0) {{\n    return {};\n}}\n", calls.join(" + "));

        let files = with_copies(&header, &[&first, &format!("{start}{caller}")]);
        // The caller is small as well, but nothing in the first file calls it.
        assert_eq!(files[0], first);
        let copy = "extern inline __attribute__((gnu_inline)) ";
        let (start, rest) = start.split_at(start.len() - 1);
        assert_eq!(files[1], format!("{start}{copy}{last}{step}{twice}{copy}{small}{rest}{caller}"));
    }

    #[test]
    fn a_function_as_short_as_its_call_is_always_copied() {
        let start = "#ifndef KR_SHARED_H\n#include \"kr_shared.h\"\n#endif\n\n";
        let header = "extern int kr_fn_step(int v0);\nextern int kr_fn_caller(int v0);\n";
        let step = "    v0 = v0 * 3 + 1;\n";
        // The caller is large and has no loop, so other small functions stay calls.
        let long = step.repeat(MAX_SHARED_FN / step.trim().len() + 1);
        let caller = format!("{start}int kr_fn_caller(int v0) {{\n{long}    v0 = kr_fn_step(v0);\n    return v0;\n}}\n");
        let is_copied = |times: usize| {
            let first = format!("{start}int kr_fn_step(int v0) {{\n{}    return v0;\n}}\n", step.repeat(times));
            with_copies(header, &[&first, &caller])[1].contains("gnu_inline)) int kr_fn_step(")
        };
        assert!(is_copied(1));
        assert!(!is_copied(ALWAYS_SHARED_FN / step.trim().len() + 1));
    }

    #[test]
    fn a_long_calculation_is_copied() {
        let start = "#ifndef KR_SHARED_H\n#include \"kr_shared.h\"\n#endif\n\n";
        let step = "    v0 = v0 * 3 + 1;\n";
        let is_copied = |lines: &str| {
            let header = "extern int kr_fn_sum(int v0);\nextern int kr_fn_caller(int v0);\n";
            let first = format!("{start}int kr_fn_sum(int v0) {{\n{lines}    return v0;\n}}\n");
            let files = with_copies(header, &[&first, &format!("{start}int kr_fn_caller(int v0) {{\n    return kr_fn_sum(v0);\n}}\n")]);
            files[1].contains("gnu_inline)) int kr_fn_sum(")
        };
        // It has more than `MAX_SHARED_FN`.
        let long = step.repeat(MAX_SHARED_FN / step.trim().len() + 1);
        assert!(is_copied(&long));
        assert!(!is_copied(&format!("    if (v0 < 3) goto bb1;\n{long}bb1:;\n")));
        assert!(!is_copied(&format!("{long}    v0 = kr_fn_other(v0);\n")));
        assert!(!is_copied(&format!("{long}    if (KR_UNLIKELY(v0 > 9)) v0 = 3;\n")));
        assert!(!is_copied(&step.repeat(MAX_SHARED_CALCULATION / step.trim().len() + 1)));
    }

    #[test]
    fn long_names_and_declarations_do_not_make_a_function_large() {
        let size_of = |c: &str| CFn::read(0, c).size;
        let short = "int kr_fn_f(int v0) {\n    KrP v1;\n    v1 = kr_g(v0);\n    return kr_h(v1);\n}\n";
        let long = "int kr_fn_std_Fcollections_K_KDeque_LP_R_M_look_at(int v0) {\n    KR_UNUSED KrP v2;\n    KrP v1;\n    \
                    KR_ALWAYS(v0 >= 0 && (v0 < 9 || kr_g(v0) > 1));v1 = kr_g(v0);\n    return kr_h(v1);\n}\n";
        assert_eq!(size_of(short), size_of(long));
        let marked = short.replace("kr_g", &format!("{}kr_g", calls::mark(1))).replace("kr_h", &format!("{}kr_h", calls::mark(12)));
        assert_eq!(size_of(short), size_of(&marked));
        // From 16 bytes on, a longer name doesn't count more.
        let size_with = |name: &str| size_of(&short.replace("kr_h", name));
        assert_eq!(size_with("kr_1234567890123"), size_of(short) + 12);
        assert_eq!(size_with(&format!("kr_{}", "1234567890".repeat(9))), size_of(short) + 12);
        // More code does.
        assert!(size_of(&short.replace("kr_g(v0)", "kr_g(v0) * 2")) > size_of(short));
    }

    #[test]
    fn a_function_with_many_calls_is_not_copied() {
        let start = "#ifndef KR_SHARED_H\n#include \"kr_shared.h\"\n#endif\n\n";
        let header = "extern int kr_fn_few(int v0);\nextern int kr_fn_many(int v0);\nextern int kr_fn_caller(int v0);\n";
        let function = |name: &str, calls: usize| {
            let mark = calls::mark(1);
            format!("int kr_fn_{name}(int v0) {{\n    (void)(v0);\n{}    return v0;\n}}\n", format!("    v0 = {mark}kr_g(v0);\n").repeat(calls))
        };
        assert_eq!(CFn::read(0, &function("few", MAX_SHARED_CALLS)).calls, MAX_SHARED_CALLS);
        let first = [start, &function("few", MAX_SHARED_CALLS), &function("many", MAX_SHARED_CALLS + 1)].concat();
        let caller = format!("{start}int kr_fn_caller(int v0) {{\n    return kr_fn_few(v0) + kr_fn_many(v0);\n}}\n");
        let files = with_copies(header, &[&first, &caller]);
        assert_eq!(files[0], first);
        assert!(files[1].contains("extern inline __attribute__((gnu_inline)) int kr_fn_few(int v0) {"), "{}", files[1]);
        assert!(!files[1].contains("int kr_fn_many(int v0) {"), "{}", files[1]);
    }

    #[test]
    fn copies_are_five_calls_deep() {
        let start = "#ifndef KR_SHARED_H\n#include \"kr_shared.h\"\n#endif\n\n";
        let functions = |names: std::ops::RangeInclusive<usize>, make: fn(usize) -> String| names.map(make).collect::<String>();
        let header = functions(0..=7, |n| format!("extern int kr_fn_call{n}(int v0);\n"));
        let chain = functions(1..=7, |n| {
            let body = if n == 7 { "v0".to_string() } else { format!("kr_fn_call{}(v0)", n + 1) };
            format!("int kr_fn_call{n}(int v0) {{\n    return {body};\n}}\n")
        });
        let caller = format!("{start}int kr_fn_call0(int v0) {{\n    return kr_fn_call1(v0);\n}}\n");
        let files = with_copies(&header, &[&format!("{start}{chain}"), &caller]);
        let is_copied = |n: &usize| files[1].contains(&format!("gnu_inline)) int kr_fn_call{n}(int v0) {{"));
        assert_eq!((1..=7).filter(is_copied).collect::<Vec<_>>(), [1, 2, 3, 4, 5]);
    }

    #[test]
    fn copies_that_call_each_other_are_declared_first() {
        let start = "#ifndef KR_SHARED_H\n#include \"kr_shared.h\"\n#endif\n\n";
        let header = "#define KR_UNUSED\n#define KR_HIDDEN\ntypedef struct { int line; } KrAt;\ntypedef int KrClosure_f;\n\
                      extern int kr_fn_owner(int v0);\nextern int kr_fn_caller(int v0);\n";
        let version = |name: &str, other: &str| {
            format!(
                "KR_UNUSED static int kr_fn_{name}(int v0) {{\n    KrOutside_odd k1;\n    kr_check(&kr_at_odd[0]);\n    \
                 return v0 > 0 ? kr_fn_{other}(v0 - 1) : 0;\n}}\n"
            )
        };
        let places = "typedef struct { KrClosure_f head; int* c0; } KrOutside_odd;\nextern const KrAt kr_at_odd[] KR_HIDDEN;\n";
        let declared = [places, "KR_UNUSED static int kr_fn_even(int v0);\nKR_UNUSED static int kr_fn_odd(int v0);\n"].concat();
        let owner = "int kr_fn_owner(int v0) {\n    return kr_fn_even(v0);\n}\n";
        let first = [start, &declared, &version("odd", "even"), &version("even", "odd"), owner].concat();
        let caller = format!("{start}int kr_fn_caller(int v0) {{\n    return kr_fn_owner(v0);\n}}\n");
        let files = with_copies(header, &[&first, &caller]);
        let copy = files[1].strip_prefix(start.trim_end()).unwrap().trim_start();
        let even = "KR_UNUSED static int kr_fn_even(int v0);\n";
        assert!(copy.starts_with(&[places, even, &version("odd", "even"), &version("even", "odd"), "extern inline"].concat()), "{copy}");
    }

    #[test]
    fn a_large_function_gets_copies_for_its_loops_only() {
        let start = "#ifndef KR_SHARED_H\n#include \"kr_shared.h\"\n#endif\n\n";
        let names = ["before", "in_loop", "inner", "between", "second", "after", "deep"];
        let mut header: String = names.iter().map(|name| format!("extern int kr_fn_{name}(int v0);\n")).collect();
        header.push_str("extern int kr_fn_caller(int v0);\n");
        let mut first = start.to_string();
        // More than `ALWAYS_SHARED_FN`, or a copy of it would be everywhere.
        let sum = format!("v0{}", " + 1".repeat(ALWAYS_SHARED_FN / 4));
        for name in &names[..6] {
            // A copy is small, so it gets what it calls, in a loop or not.
            let body = if *name == "inner" { "kr_fn_deep(v0)" } else { &sum };
            first += &format!("int kr_fn_{name}(int v0) {{\n    return {body};\n}}\n");
        }
        let last = format!("{start}int kr_fn_deep(int v0) {{\n    return v0 * 7;\n}}\n");
        let caller = |more: usize| {
            format!(
                "{start}int kr_fn_caller(int v0) {{\nbb0:;\n    v0 = kr_fn_before(v0);\n    goto bb1;\nbb1:;\n    \
                 if (v0 > 9) goto bb4;\n    v0 = kr_fn_in_loop(v0);\nbb2:;\n    v0 = kr_fn_inner(v0);\n    \
                 if (v0 % 3) goto bb2;\n    goto bb1;\nbb4:;\n    v0 = kr_fn_between(v0);\nbb5:;\n    \
                 v0 = kr_fn_second(v0);\n    if (v0 % 5) goto bb5; else goto bb6;\nbb6:;\n{}    \
                 return kr_fn_after(v0);\n}}\n",
                "    v0 = v0 * 3 + 1;\n".repeat(more)
            )
        };
        let copies = |more: usize| -> Vec<&str> {
            let files = with_copies(&header, &[&first, &last, &caller(more)]);
            let is_copied = |name: &&str| files[2].contains(&format!("gnu_inline)) int kr_fn_{name}(int v0) {{"));
            names.into_iter().filter(is_copied).collect()
        };
        assert_eq!(copies(60), ["in_loop", "inner", "second", "deep"]);
        assert_eq!(copies(0), names);
    }

    const START: &str = "#ifndef KR_SHARED_H\n#include \"kr_shared.h\"\n#endif\n\n";

    /// Files of functions that are declared like in a real program: only where they are used.
    struct Files {
        declared: Vec<Declared>,
        files: Vec<String>,
        others: String,
        has_short_way: bool,
    }

    impl Files {
        /// Each file has functions with their name and their body.
        fn new(files: &[&[(&str, String)]]) -> Self {
            let names = files.iter().flat_map(|functions| functions.iter()).map(|(name, _)| *name);
            let declared = names.map(|name| Declared { name: format!("kr_fn_{name}"), line: format!("extern int kr_fn_{name}(int v0);\n") });
            let function = |(name, body): &(&str, String)| format!("int kr_fn_{name}(int v0) {{\n{body}    return v0;\n}}\n");
            Self {
                declared: declared.collect(),
                files: files.iter().map(|functions| START.to_string() + &functions.iter().map(function).collect::<String>()).collect(),
                others: String::new(),
                has_short_way: false,
            }
        }

        fn placed(&self) -> Vec<String> {
            let files: Vec<&str> = self.files.iter().map(|file| &file[..]).collect();
            let header = "#define KR_UNUSED __attribute__((unused))\ntypedef struct { int line; } KrAt;\n";
            let has_short_way = self.has_short_way;
            placed(&Program { header, declared: &self.declared, files: &files, others: &[&self.others], has_short_way })
        }

        /// The files with a function, and whether it is static there.
        fn places_of(&self, name: &str) -> Vec<(usize, bool)> {
            let head = format!("int kr_fn_{name}(int v0) {{");
            let place = |(at, file): (usize, &String)| {
                let line = file.lines().find(|line| line.ends_with(&head) && !line.contains("gnu_inline"))?;
                let is_static = line.starts_with(STATIC);
                assert_eq!(file.contains(&format!("{STATIC}int kr_fn_{name}(int v0);")), is_static, "{file}");
                Some((at, is_static))
            };
            self.placed().iter().enumerate().filter_map(place).collect()
        }
    }

    /// Code of about this size, with a jump, so it isn't a calculation.
    fn code(size: usize) -> String {
        let step = "    v0 = v0 * 3 + 1;\n";
        format!("    if (v0 < 3) goto bb9;\n{}bb9:;\n", step.repeat(size / step.trim().len() + 1))
    }

    fn call(name: &str) -> String {
        format!("    v0 = kr_fn_{name}(v0);\n")
    }

    fn call_in_loop(name: &str) -> String {
        format!("bb1:;\n{}    if (v0 < 9) goto bb1;\n", call(name))
    }

    #[test]
    fn a_function_with_one_call_moves_to_its_caller() {
        let large = || code(MAX_SHARED_FN);
        let caller = || large() + &call_in_loop("one");
        let place = |files: &Files| files.places_of("one");
        let main = || ("main", call("caller") + &call("caller"));
        assert_eq!(place(&Files::new(&[&[("one", large())], &[("caller", caller()), main()]])), [(1, true)]);
        // Its call is not in a loop, but its caller is called in one.
        let cold = || large() + &call("one");
        let in_loop = ("main", call_in_loop("caller"));
        assert_eq!(place(&Files::new(&[&[("one", large())], &[("caller", cold()), in_loop]])), [(1, true)]);
        // Neither, also if the caller is small.
        assert_eq!(place(&Files::new(&[&[("one", large())], &[("caller", cold()), main()]])), [(0, false)]);
        assert_eq!(place(&Files::new(&[&[("one", large())], &[("caller", call("one")), main()]])), [(0, false)]);
        // It has two calls in one function, as `step(&a, w, &mut b)` and `step(&b, w, &mut a)` in a loop.
        assert_eq!(place(&Files::new(&[&[("one", large())], &[("caller", caller() + &call("one")), main()]])), [(1, true)]);
        // Two functions call it, in one file or in two.
        let again = ("main", call("caller") + &call("one"));
        assert_eq!(place(&Files::new(&[&[("one", large())], &[("caller", caller()), again.clone()]])), [(0, false)]);
        assert_eq!(place(&Files::new(&[&[("one", large())], &[("caller", caller())], &[again]])), [(0, false)]);
        // It is too large, or must not be inlined.
        assert_eq!(place(&Files::new(&[&[("one", code(MAX_MOVED_FN))], &[("caller", caller()), main()]])), [(0, false)]);
        let mut files = Files::new(&[&[("one", large())], &[("caller", caller()), main()]]);
        files.files[0] = files.files[0].replace("int kr_fn_one", "KR_NOINLINE int kr_fn_one");
        assert!(files.placed()[0].contains("KR_NOINLINE int kr_fn_one(int v0) {"));
        // The code beside the files names it too, like the table of the functions for crashes or a call from C.
        let mut files = Files::new(&[&[("one", large())], &[("caller", caller()), main()]]);
        files.others = "int main(void) { return kr_fn_one(1); }\n".to_string();
        assert_eq!(place(&files), [(0, false)]);
    }

    #[test]
    fn a_function_does_not_move_away_from_what_it_needs() {
        let needs = |before: &str, body: &str| {
            let caller = code(MAX_SHARED_FN) + &call_in_loop("one");
            let mut files = Files::new(&[&[("one", body.to_string() + &code(MAX_SHARED_FN))], &[("caller", caller), ("main", call("caller"))]]);
            files.files[0].insert_str(START.len(), before);
            files.places_of("one")
        };
        assert_eq!(needs("", "    v0 = kr_g(v0);\n"), [(1, true)]);
        assert_eq!(needs("static int kr_total;\n", "    v0 = kr_total;\n"), [(0, false)]);
        assert_eq!(needs("static int kr_help(int v0) {\n    return v0;\n}\n", "    v0 = kr_help(v0);\n"), [(0, false)]);
        let places = "typedef struct { int kr_x; int* c0; } KrOutside_one;\n";
        assert_eq!(needs(places, "    KrOutside_one k1;\n"), [(0, false)]);
        assert_eq!(needs("", "    static int count = 0;\n"), [(0, false)]);
    }

    #[test]
    fn the_inner_part_of_a_function_moves_with_it() {
        let place = |inner: &str, caller: &str| {
            let one = "    return kr_fn_one__noalias(v0);\n".to_string();
            let mut files = Files::new(&[&[("one", one), ("two", code(MAX_SHARED_FN))], &[("caller", caller.to_string()), ("main", call_in_loop("caller"))]]);
            let head = "KR_UNUSED static inline int kr_fn_one__noalias(int v0) {";
            files.files[0].insert_str(START.len(), &format!("{head}\n{inner}}}\n"));
            let placed = files.placed();
            let with_inner: Vec<usize> = (0..2).filter(|at| placed[*at].contains(head)).collect();
            (files.places_of("one"), with_inner, files.places_of("two"))
        };
        let large = code(MAX_SHARED_FN);
        let caller = large.clone() + &call("one");
        assert_eq!(place(&large, &caller), (vec![(1, true)], vec![1], vec![(0, true)]));
        // What only the inner part calls comes with it.
        assert_eq!(place(&(large.clone() + &call_in_loop("two")), &caller), (vec![(1, true)], vec![1], vec![(1, true)]));
        // Both together are too large, or it must not exist twice.
        assert_eq!(place(&code(MAX_MOVED_FN), &caller), (vec![(0, false)], vec![0], vec![(0, true)]));
        assert_eq!(place(&("    static int count = 0;\n".to_string() + &large), &caller).1, [0]);
    }

    #[test]
    fn a_function_goes_where_its_caller_goes_until_a_file_is_full() {
        let large = code(MAX_SHARED_FN);
        let chain = |next: &str| large.clone() + &call_in_loop(next);
        let files = Files::new(&[
            &[("c", large.clone())],
            &[("b", chain("c"))],
            &[("a", chain("b"))],
            &[("main", chain("a"))],
        ]);
        for name in ["a", "b", "c"] {
            assert_eq!(files.places_of(name), [(3, true)], "{name}");
        }
        // One of them does not fit, so it stays, and the function that it calls comes to it.
        let half = code(MAX_MOVED_FN * 3 / 4);
        let calls: String = ["d", "e", "f"].map(call_in_loop).concat();
        let names = ["d", "e", "f"].map(|name| (name, if name == "f" { half.clone() + &call_in_loop("g") } else { half.clone() }));
        let files = Files::new(&[&names, &[("g", large.clone())], &[("main", calls)]]);
        assert_eq!(files.places_of("d"), [(2, true)]);
        assert_eq!(files.places_of("e"), [(2, true)]);
        assert_eq!(files.places_of("f"), [(0, false)]);
        assert_eq!(files.places_of("g"), [(0, true)]);
    }

    #[test]
    fn a_function_that_no_other_file_names_is_static() {
        let large = || code(MAX_SHARED_FN);
        let twice = |name: &str| large() + &call(name) + &call(name);
        let mut files = Files::new(&[&[("one", large()), ("caller", twice("one"))], &[("main", twice("caller"))]]);
        assert_eq!(files.places_of("one"), [(0, true)]);
        assert_eq!(files.places_of("caller"), [(0, false)]);
        // Nothing here calls it, so something else has to.
        files.others = "int main(void) { return kr_fn_main(1); }\n".to_string();
        assert_eq!(files.places_of("main"), [(1, false)]);
        files.declared[0].line.insert_str(0, "KR_KEEPS_CALLER ");
        let first = &files.placed()[0];
        assert!(first.contains("KR_UNUSED static KR_KEEPS_CALLER int kr_fn_one(int v0);\n"), "{first}");
        // A copy of its caller in another file needs it there.
        let small = Files::new(&[&[("one", large()), ("caller", call("one") + &call("one"))], &[("main", call_in_loop("caller"))], &[("other", call("caller"))]]);
        assert_eq!(small.places_of("one"), [(0, false)]);
        assert!(small.placed()[1].contains("gnu_inline)) int kr_fn_caller("), "{}", small.placed()[1]);
    }

    /// Here the caller is copied into the file of its own caller, and the function with it.
    #[test]
    fn a_function_with_one_call_is_static_next_to_each_copy_of_that_call() {
        let small = || code(MAX_SHARED_FN / 2);
        let caller = ("caller", call_in_loop("one"));
        let main = || call_in_loop("caller") + &call("caller");
        let mut files = Files::new(&[&[("one", small()), caller], &[("main", main())], &[("other", code(MAX_SHARED_FN) + &call("caller"))]]);
        let made = files.placed();
        assert_eq!(files.places_of("one"), [(0, true), (1, true)]);
        assert!(made[1].contains("gnu_inline)) int kr_fn_caller(") && !made[1].contains("gnu_inline)) int kr_fn_one("), "{}", made[1]);
        assert!(!made[2].contains("kr_fn_one"), "{}", made[2]);
        // Something else names it.
        files.others = "kr_fn_one".to_string();
        assert_eq!(files.places_of("one"), [(0, false)]);
        assert!(files.placed()[1].contains("gnu_inline)) int kr_fn_one("));
        // There is no room for the copy, so that file needs the real one.
        let other = ("other", code(MAX_SHARED_FN) + &call("caller"));
        let large = Files::new(&[&[("one", code(MAX_SHARED_FN)), ("caller", call_in_loop("one"))], &[("main", main())], &[other]]);
        assert_eq!(large.places_of("one"), [(0, false)]);
    }

    #[test]
    fn a_function_that_a_recursion_calls_keeps_its_own_frame() {
        let large = || code(MAX_SHARED_FN);
        let down = |next: &str| large() + &call_in_loop(next) + &call("one");
        // In the same file or not, and with another function in the circle.
        let main = || ("main", call_in_loop("down") + &call("down"));
        for files in [
            Files::new(&[&[("one", large())], &[("down", down("down")), main()]]),
            Files::new(&[&[("one", large()), ("down", down("down"))], &[main()]]),
            Files::new(&[&[("one", large())], &[("down", down("other")), main()], &[("other", large() + &call("down"))]]),
        ] {
            assert_eq!(files.places_of("one"), [(0, false)]);
        }
        let files = Files::new(&[&[("one", large())], &[("down", down("other")), main()], &[("other", large())]]);
        assert_eq!(files.places_of("one"), [(1, true)]);
        // With two calls it doesn't move either, but where it is alone in a file with its caller, it's static.
        let twice = || ("down", down("down") + &call("one"));
        assert_eq!(Files::new(&[&[("one", large())], &[twice(), main()]]).places_of("one"), [(0, false)]);
        assert_eq!(Files::new(&[&[("one", large()), twice()], &[main()]]).places_of("one"), [(0, true)]);
    }

    #[test]
    fn a_function_that_is_called_in_a_loop_gets_small_copies() {
        let some = MAX_SHARED_BELOW_LOOP - 100;
        // Each has two callers, so that none moves.
        let is_copied = |size: usize, call_of_shade: String| {
            let shade = code(MAX_SHARED_FN) + &call("dot");
            let files = Files::new(&[
                &[("dot", code(size)), ("near", call("dot"))],
                &[("shade", shade)],
                &[("main", call_of_shade.clone()), ("again", call_of_shade)],
            ]);
            files.placed()[1].contains("gnu_inline)) int kr_fn_dot(")
        };
        assert!(is_copied(some, call_in_loop("shade")));
        assert!(!is_copied(some, call("shade")));
        assert!(!is_copied(MAX_SHARED_BELOW_LOOP, call_in_loop("shade")));
    }

    #[test]
    fn only_functions_that_run_often_take_memory_the_short_way() {
        let body = || format!("    int* p = (int*)kr_xmalloc(sizeof(int));\n    kr_free(p, sizeof(int));\n{}", code(MAX_SHARED_FN));
        let in_loop = || format!("bb1:;\n{}    goto bb1;\n", body());
        let main = call_in_loop("often") + &call("often") + &call("rare") + &call("rare") + &call("itself") + &call("itself");
        let functions = [("often", body()), ("rare", body()), ("itself", in_loop()), ("main", main)];
        let mut files = Files::new(&[&functions]);
        // So that none of them is static.
        files.others = "kr_fn_often kr_fn_rare kr_fn_itself kr_fn_main".to_string();
        let short = |files: &Files| {
            let file = files.placed().concat();
            let parts = file.split("int kr_fn_").filter(|part| part.contains("kr_short_xmalloc(") && part.contains("kr_short_free("));
            assert_eq!(file.matches("kr_short_xmalloc(").count(), file.matches("kr_short_free(").count());
            parts.map(|part| part.split('(').next().unwrap_or("").to_string()).collect::<Vec<_>>()
        };
        assert_eq!(short(&files), Vec::<String>::new());
        files.has_short_way = true;
        assert_eq!(short(&files), ["often", "itself"]);
    }

    #[test]
    fn only_real_calls_take_the_short_way() {
        let body = r#"    kr_free(p, 8);
    kr_fn_kr_free(kr_fn_kr_xmalloc(v0));
    kr_print("kr_free(p, 8)", kr_free(p, 8), "\\", '"', kr_free(p, 8), '\'', "\"kr_free(", kr_xmalloc(8));
    v1.kr_free(v0); v2->kr_free(v0); /*@3*/kr_xmalloc(8); /* it's "kr_free( */ kr_free(p, 8);
"#;
        let mut files = Files::new(&[&[("one", format!("bb1:;\n{body}    goto bb1;\n"))]]);
        files.has_short_way = true;
        let wanted = r#"    kr_short_free(p, 8);
    kr_fn_kr_free(kr_fn_kr_xmalloc(v0));
    kr_print("kr_free(p, 8)", kr_short_free(p, 8), "\\", '"', kr_short_free(p, 8), '\'', "\"kr_free(", kr_short_xmalloc(8));
    v1.kr_free(v0); v2->kr_free(v0); /*@3*/kr_short_xmalloc(8); /* it's "kr_free( */ kr_short_free(p, 8);
"#;
        let placed = &files.placed()[0];
        assert!(placed.contains(wanted), "{placed}");
    }

    /// Each map has another seed, so an order that comes from one is another one each time.
    #[test]
    fn the_files_are_the_same_every_time() {
        let names: Vec<String> = (0..60).map(|i| format!("f{i}")).collect();
        let body = |i: usize| {
            let calls: String = [i * 7 % 60, i * 11 % 60, i + 1].iter().filter(|to| **to > i && **to < 60).map(|to| call_in_loop(&names[*to])).collect();
            code(40 + i * 37 % 1100) + &calls
        };
        let functions: Vec<(&str, String)> = names.iter().enumerate().map(|(i, name)| (&name[..], body(i))).collect();
        let files = Files::new(&functions.chunks(12).collect::<Vec<_>>());
        let first = files.placed();
        assert!(first.concat().contains("gnu_inline") && first.concat().contains(STATIC));
        for _ in 0..20 {
            assert!(files.placed() == first);
        }
    }
}
