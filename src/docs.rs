//! `kraken docs <name>` shows one entry of the docs instead of a whole page, for people and for programs that write
//! Kraken. The pages are in the compiler, so they always fit its version.
//!
//! Everything comes from the headings of the pages: a method such as `### Regex.split` is a part of its type
//! `## Regex`, and that one is a part of `# std/regex`. `scripts/docs-terms.txt` has the words that stand for a place.
//! In a project, the names of its libraries are there too.

use std::collections::HashSet;

use crate::analysis::{METHODS, On};
use crate::diagnostics::{self, Failure, suggest_similar};

mod libraries;
pub mod package;
pub mod pages;

/// `PAGES` has the name of each page, such as `ref-text`, and its text.
mod files {
    include!(concat!(env!("OUT_DIR"), "/docs_files.rs"));
}

const TERMS: &str = include_str!("../scripts/docs-terms.txt");

/// The pages about types that need no import, and what their methods are called here: `list.get`.
const OWN_TYPES: [(&str, &str); 8] = [
    ("ref-lists", "list"),
    ("ref-text", "str"),
    ("ref-bytes", "bytes"),
    ("ref-maps", "map"),
    ("ref-optionals", "optional"),
    ("ref-integers", "int"),
    ("ref-floats", "float"),
    ("ref-bool-and-char", "char"),
];

/// Almost every type has these two, so the docs explain them only once.
const EVERYWHERE: [(&str, &str); 2] = [("copy", "ref-ownership.html#copy"), ("string", "ref-traits.html#debug")];

/// About as many letters as an answer has at most. Only a whole page can have more.
const MOST: usize = 4500;
/// So many entries are shown in full. If there are more, each one gets a line.
const IN_FULL: usize = 3;

/// A heading and everything that belongs to it, also the headings below it.
struct Entry<'t> {
    page: &'t str,
    /// The place in a link: `ref-loops#count-the-items`.
    slug: String,
    title: String,
    /// The name of something in a program, such as `http.Call.get` or `list.get`.
    name: Option<String>,
    /// The other functions that it is about: `int.checked_sub` and `int.checked_mul` at `int.checked_add`.
    also: Vec<String>,
    /// Whether it is about a library of the project.
    is_own: bool,
    level: usize,
    /// Everything after the line with the heading.
    text: &'t str,
    /// The same up to the first heading in it.
    own: &'t str,
}

impl Entry<'_> {
    fn is_page(&self) -> bool {
        self.level == 1
    }

    /// `http` is the page `std-http`.
    fn short_page(&self) -> Option<&str> {
        ["std-", "ref-", "tool-"].iter().find_map(|part| self.page.strip_prefix(part))
    }

    fn names(&self) -> impl Iterator<Item = &String> {
        self.name.iter().chain(&self.also)
    }

    /// What to ask for to get exactly this one.
    fn address(&self) -> String {
        match &self.name {
            Some(name) => name.clone(),
            None if self.is_page() => self.page.to_string(),
            None => format!("{}#{}", self.page, self.slug),
        }
    }

    fn is_called(&self, wanted: &str) -> bool {
        let is_it = |name: &str| name.eq_ignore_ascii_case(wanted);
        let is_end = |name: &String| {
            let start = name.len().checked_sub(wanted.len() + 1);
            start.is_some_and(|at| name.is_char_boundary(at) && name[at..].starts_with(['.', '/']) && is_it(&name[at + 1..]))
        };
        let of_page = self.is_page() && (is_it(self.page) || self.short_page().is_some_and(is_it));
        is_it(&self.title) || of_page || self.names().any(|name| is_it(name) || is_end(name))
    }
}

/// Runs `kraken docs` with these arguments and gives the text to print.
pub fn run(args: &[String]) -> Result<String, Failure> {
    let whole_page = args.iter().any(|arg| arg == "--page");
    // The name comes back in a message, so nothing in it can change the terminal.
    let words: Vec<&String> = args.iter().filter(|arg| *arg != "--page").collect();
    let words: Vec<String> = words.iter().map(|word| word.chars().map(diagnostics::shown).collect()).collect();
    let own = libraries::pages();
    let of_libraries = own.as_deref().unwrap_or_default();
    let entries = entries(of_libraries);
    // Without this, nobody would see that something is left out.
    let left_out = if own.is_err() { "\nThe libraries of this project can't be read, `kraken check` says why.\n" } else { "" };
    let found = match (whole_page, &words[..]) {
        (true, []) => Ok(list_of_pages(&entries, of_libraries) + left_out),
        (true, words) => page(&entries, &words.join(" ")),
        (false, []) => Ok(format!(
            "{}\n\n`kraken docs split` shows one entry, and `kraken docs --page` lists all pages.\n",
            whole(entries.iter().find(|e| e.page == "cheat-sheet" && e.is_page()).expect("there is a cheat sheet"))
        )),
        (false, words) => answer(&entries, &words.join(" ")).map(|text| text + left_out),
    };
    found.map_err(|failure| match own {
        Ok(_) => failure,
        Err(libraries::CannotRead) => {
            let help = failure.help.as_deref().unwrap_or_default();
            let help = format!("{help}. The libraries of this project can't be read, `kraken check` says why");
            failure.with_help(help)
        }
    })
}

/// The help for a name from another language that isn't there in Kraken, if the docs have what to use for it. A variable
/// called `last` was probably only written wrong, but `Vec` or `console` weren't.
pub fn instead_of(name: &str, is_variable: bool) -> Option<String> {
    let is_name = !is_variable || name.starts_with(char::is_uppercase);
    let has_it = |(kind, names, _): &(&str, &str, &str)| {
        (*kind == "values" || *kind == "names" && is_name) && names.split(", ").any(|n| n == name)
    };
    words().any(|line| has_it(&line)).then(|| format!("`kraken docs {name}` shows what to use in Kraken"))
}

fn answer(entries: &[Entry<'_>], asked: &str) -> Result<String, Failure> {
    let (found, note) = match look_up(entries, asked) {
        Ok(found) => found,
        Err(failure) => return in_a_table(entries, asked).ok_or(failure),
    };
    if found.len() > IN_FULL {
        let lines = found.iter().map(|entry| entry.line());
        let example = found[0].address();
        return Ok(format!(
            "{note}{} entries. To see one, write its whole name, such as `kraken docs {example}`.\n\n{}",
            found.len(),
            lines.collect::<String>()
        ));
    }
    // What the short ones don't need is for the long ones.
    let share = MOST / found.len();
    let (short, long): (Vec<usize>, Vec<usize>) =
        found.iter().map(|entry| shown(entries, entry, MOST).len()).partition(|len| *len <= share);
    let most = (MOST - short.iter().sum::<usize>()) / long.len().max(1);
    let mut out = note;
    out.extend(found.iter().map(|entry| format!("{}\n\n", shown(entries, entry, most.max(share)))));
    let mut pages: Vec<&str> = found.iter().map(|entry| entry.page).collect();
    pages.dedup();
    out.push_str(&format!("From {}. A whole page: `kraken docs --page {}`\n", pages.join(", "), pages[0]));
    Ok(out)
}

/// A row of a table that explains one name: a field of a struct, a variant of an enum or an error of the compiler. These
/// have no heading of their own.
struct Row<'e, 't> {
    entry: &'e Entry<'t>,
    name: &'t str,
    /// The cells, such as `` `handle_signals: bool` `` and what it means.
    cells: Vec<&'t str>,
}

impl Row<'_, '_> {
    /// `http.ServerConfig.handle_signals`, or only `invalid-toml`.
    fn whole_name(&self) -> String {
        self.entry.name.as_ref().map_or(self.name.to_string(), |owner| format!("{owner}.{}", self.name))
    }
}

fn rows<'e, 't>(entries: &'e [Entry<'t>]) -> impl Iterator<Item = Row<'e, 't>> {
    let is_type = |name: &String| name.rsplit('.').next().is_some_and(|last| last.starts_with(char::is_uppercase));
    let has_names = move |entry: &&Entry| entry.name.as_ref().map_or(entry.page == "ref-compiler-errors", is_type);
    entries.iter().filter(has_names).flat_map(|entry| {
        // The first part is what the type looks like in a program.
        let lines = entry.own.split("```").step_by(2).flat_map(str::lines);
        lines.filter_map(move |line| {
            let inside = line.strip_prefix("| `")?;
            let len = inside.find(|c: char| !c.is_alphanumeric() && c != '_' && c != '-').filter(|len| *len > 0)?;
            let is_name = inside[len..].starts_with(['`', ':', '(']);
            let cells = line.trim_matches('|').split(" | ").map(str::trim).collect();
            is_name.then_some(Row { entry, name: &inside[..len], cells })
        })
    })
}

/// What the tables say about a name that has no entry, one line for each. Only for `text.name` may it belong to any type,
/// because `text` is a variable.
fn in_a_table(entries: &[Entry], asked: &str) -> Option<String> {
    let name = asked.trim().trim_matches('`');
    let name = name.strip_prefix("std/").unwrap_or(name).split('(').next().unwrap_or(name);
    let (owner, last) = name.rsplit_once('.').unwrap_or(("", name));
    let mut found: Vec<Row> = rows(entries).filter(|row| row.name.eq_ignore_ascii_case(last)).collect();
    if found.iter().any(|row| row.name == last) {
        found.retain(|row| row.name == last);
    }
    if !owner.is_empty() && (own_type(owner).is_some() || !starts_in(entries, owner).is_empty()) {
        let is_owner = |name: &String| name.strip_suffix(owner).is_some_and(|rest| rest.is_empty() || rest.ends_with(['.', '/']));
        found.retain(|row| row.entry.names().any(is_owner));
    }
    let lines = found.iter().map(|row| {
        // In a table, a `|` inside of a cell has a backslash.
        let plain = |cell: &&str| without_links(cell).trim_end_matches('.').replace("\\|", "|");
        let about: Vec<String> = row.cells.iter().map(plain).collect();
        format!("- In `{}`: {}\n", row.entry.address(), about.join(". "))
    });
    let lines: String = lines.collect();
    let example = found.first()?.entry.address();
    Some(format!("## {last}\n\n{lines}\n`kraken docs {example}` shows everything around it.\n"))
}

/// The entries for a name, and what to say above them if none of them is exactly what was asked for.
fn look_up<'e, 't>(entries: &'e [Entry<'t>], asked: &str) -> Result<(Vec<&'e Entry<'t>>, String), Failure> {
    let name = asked.trim().trim_matches('`').trim_end_matches("()");
    let (name, is_std) = name.strip_prefix("std/").map_or((name, false), |rest| (rest, true));
    let name = name.strip_prefix('.').filter(|rest| rest.starts_with(char::is_alphabetic)).unwrap_or(name);
    // A library of the project can be called `http` too.
    let has = |name: &str| {
        let mut found = find(entries, name);
        found.retain(|entry| !(is_std && entry.is_own));
        found
    };
    let whole = has(name);
    if !whole.is_empty() {
        return Ok((whole, String::new()));
    }
    // `&mut http.Call` is about the type.
    let bare = name.trim_start_matches('&').trim_start();
    let bare = bare.strip_prefix("mut ").unwrap_or(bare).trim_start();
    if bare != name && !bare.is_empty() {
        return look_up(entries, bare);
    }
    // `[u8]` and `int?` are the pages about them.
    if name.starts_with('[') || name.ends_with('?') {
        let page = if item_of_array(name).is_some() { Some("ref-arrays") } else { own_type(name).map(|(page, _)| *page) };
        if let Some(page) = entries.iter().find(|entry| Some(entry.page) == page && entry.is_page()) {
            return Ok((vec![page], String::new()));
        }
    }
    // Of `len(xs)`, only the name counts. In `[fn(int)].push`, the first bracket belongs to the type.
    let after_type = if name.starts_with('[') { name.find("].").unwrap_or(0) } else { 0 };
    let short = name[after_type..].find('(').map_or(name, |at| &name[..after_type + at]).trim();
    if short != name && !short.is_empty() {
        return look_up(entries, if is_std { asked.split('(').next().unwrap_or(asked) } else { short });
    }
    if let Some((owner, member)) = name.rsplit_once('.').filter(|(owner, member)| !owner.is_empty() && !member.is_empty()) {
        let found = member_of(entries, owner, member, &has(member), is_std);
        return found.map_err(|failure| failure.unwrap_or_else(|| nothing(entries, asked, name)));
    }
    if let Some((first, _)) = name.split_once(' ') {
        let found = has(first);
        if !found.is_empty() {
            return Ok((found, format!("The docs have nothing called `{asked}`. This is about `{first}`:\n\n")));
        }
    }
    Err(nothing(entries, asked, name))
}

/// What to show for `owner.member`, if nothing has this whole name. `all` is what there is for the member alone, and that
/// is only an answer if nobody can take it for a yes. The error is empty if the docs know nothing like it.
fn member_of<'e, 't>(
    entries: &'e [Entry<'t>],
    owner: &str,
    member: &str,
    all: &[&'e Entry<'t>],
    is_std: bool,
) -> Result<(Vec<&'e Entry<'t>>, String), Option<Failure>> {
    // A fixed array has only some of the methods of a list.
    if let Some(item) = item_of_array(owner) {
        let is_number = own_type(item).is_some_and(|(_, own)| matches!(*own, "int" | "float"));
        let is_for_arrays = |on: On| match on {
            On::Array | On::Items | On::Any | On::Value => true,
            On::Bytes => item == "u8",
            On::Numbers => is_number,
            On::Ordered => is_number || item == "char",
            On::Texts => matches!(item, "str" | "&str"),
            _ => false,
        };
        if METHODS.iter().any(|method| method.name == member && is_for_arrays(method.on)) {
            return member_of(entries, if item == "u8" { "bytes" } else { "list" }, member, all, is_std);
        }
        let found = Failure::new("unknown-name", format!("the docs have no `{member}` for `{owner}`"));
        return Err(Some(found.with_help("`kraken docs ref-arrays` shows what a fixed array has")));
    }
    let everywhere = || {
        let place = EVERYWHERE.iter().find(|(name, _)| *name == member).map(|(_, place)| *place);
        place.and_then(|place| entries.iter().find(|entry| entry.is_at(place))).map(|entry| (vec![entry], String::new()))
    };
    if let Some((page, own)) = own_type(owner) {
        // A `[u8]` is a list too, and a `u8` can be a letter.
        let owns: &[&str] = match *own {
            "bytes" => &["bytes", "list"],
            "int" if owner == "u8" => &["int", "char"],
            _ => &[own],
        };
        let of_own = |own: &str, name: &str| entries.iter().find(|e| e.names().any(|n| *n == format!("{own}.{name}")));
        let called = |name: &str| owns.iter().find_map(|own| of_own(own, name));
        if let Some(found) = called(member) {
            return Ok((vec![found], String::new()));
        }
        if let Some(found) = everywhere() {
            return Ok(found);
        }
        // Not without capital letters, because `String` isn't what somebody means who asks for `str.string`.
        let lines = || words().filter(|(kind, names, _)| *kind != "search" && names.split(", ").any(|n| n == member));
        // `length` and `len` are in one line, so `map.length` is `map.len`.
        let mut found: Vec<&Entry> = lines().flat_map(|(_, names, _)| names.split(", ")).filter_map(called).collect();
        if found.is_empty() {
            let is_of_other = |e: &Entry| e.page != *page && OWN_TYPES.iter().any(|(other, _)| e.page == *other);
            found = lines().filter_map(|(_, _, place)| entries.iter().find(|e| e.is_at(place))).filter(|e| !is_of_other(e)).collect();
        }
        found.dedup_by_key(|e| (e.page, e.slug.clone()));
        if !found.is_empty() {
            return Ok((found, format!("The docs have no `{member}` for `{owner}`. What to use in Kraken:\n\n")));
        }
        let starts: Vec<String> = owns.iter().map(|own| format!("{own}.")).collect();
        return Err(Some(no_member(entries, owner, member, &starts, !all.is_empty())));
    }
    let mut starts = starts_in(entries, owner);
    // Next to a library called `http`, the names of the other one start with `std/`.
    let is_taken = is_std && starts.iter().any(|start| start.starts_with("std/"));
    starts.retain(|start| !is_taken || start.starts_with("std/"));
    let owner = if is_taken { format!("std/{owner}") } else { owner.to_string() };
    if starts.is_empty() {
        // For `text.split`, the method is enough, because `text` is a variable.
        return if all.is_empty() { Err(None) } else { Ok((all.to_vec(), String::new())) };
    }
    // `fs.read` is the one of `fs.File`.
    let is_inside = |entry: &&&Entry| entry.names().any(|name| starts.iter().any(|start| name.starts_with(start)));
    let inside: Vec<&Entry> = all.iter().filter(is_inside).copied().collect();
    if !inside.is_empty() {
        return Ok((inside, String::new()));
    }
    // A module such as `http` is no type.
    let is_type = owner.rsplit(['.', '/']).next().is_some_and(|last| last.starts_with(char::is_uppercase));
    let everywhere = if is_type { everywhere() } else { None };
    everywhere.ok_or_else(|| Some(no_member(entries, &owner, member, &starts, !all.is_empty())))
}

/// What is between the brackets of a type such as `[int]`.
fn in_brackets(plain: &str) -> Option<&str> {
    plain.strip_prefix('[')?.strip_suffix(']').map(str::trim)
}

/// The parts before and after a sign that is in no other brackets: not the one in `[[int; 4]]`.
fn parts_at(text: &str, sign: char) -> Option<(&str, &str)> {
    let mut depth = 0;
    let at = text.find(|c| {
        depth += i32::from("[(".contains(c)) - i32::from("])".contains(c));
        c == sign && depth == 0
    })?;
    Some((text[..at].trim(), &text[at + 1..]))
}

/// The type of the items, if this is a fixed array such as `[int; 4]`.
fn item_of_array(plain: &str) -> Option<&str> {
    in_brackets(plain).and_then(|inside| parts_at(inside, ';')).map(|(item, _)| item)
}

/// The page and the name of a built-in type: for `list`, for a type as a program writes it, such as `[str: int]` or `u8?`,
/// and for one from another language, such as `Vec`.
fn own_type(plain: &str) -> Option<&'static (&'static str, &'static str)> {
    let known = |wanted: &str| OWN_TYPES.iter().find(|(_, own)| own.eq_ignore_ascii_case(wanted));
    if plain.len() > 1 && plain.ends_with('?') {
        return known("optional");
    }
    if let Some(inside) = in_brackets(plain) {
        return known(if parts_at(inside, ':').is_some() { "map" } else if inside == "u8" { "bytes" } else { "list" });
    }
    let of_place = |place: &str| OWN_TYPES.iter().find(|(page, _)| place.split('#').next() == Some(&format!("{page}.html")));
    let number = || terms().find(|(name, place)| *name == plain && place.ends_with("#types")).and_then(|(_, place)| of_place(place));
    // Only with a capital letter, because `first` and `size` are in the list too, and there they are variables.
    let is_type = plain.starts_with(char::is_uppercase);
    let mut others = words().filter(|(kind, names, _)| is_type && *kind == "names" && names.split(", ").any(|n| n == plain));
    known(plain).or_else(number).or_else(|| others.find_map(|(_, _, place)| of_place(place)))
}

/// How the names of everything in a type or a module start: `http.Call.` for `Call`. Nothing does for a variable such as
/// `text`.
fn starts_in(entries: &[Entry], owner: &str) -> Vec<String> {
    let mut starts = Vec::new();
    for name in entries.iter().flat_map(|entry| entry.names()) {
        for end in name.match_indices('.').map(|(at, _)| at).chain([name.len()]) {
            let (start, last) = (&name[..end], name[..end].rsplit(['.', '/']).next().unwrap_or_default());
            let is_type = last.starts_with(char::is_uppercase);
            // The whole name of a function, such as `crypto.sha512`, can have nothing in it.
            let can_be = end < name.len() || is_type;
            let is_it = start.strip_prefix("std/").unwrap_or(start).eq_ignore_ascii_case(owner) || is_type && last == owner;
            let start = format!("{start}.");
            if can_be && is_it && !starts.contains(&start) {
                starts.push(start);
            }
        }
    }
    starts
}

/// The error for a name that a type or a module doesn't have, although the docs know the type.
fn no_member(entries: &[Entry], owner: &str, member: &str, starts: &[String], has_others: bool) -> Failure {
    let inside = |name: &&String| starts.iter().any(|start| name.starts_with(start));
    let of_tables: Vec<String> = rows(entries).map(|row| row.whole_name()).collect();
    let known: Vec<&str> = entries.iter().flat_map(|e| e.names()).chain(&of_tables).filter(inside).map(String::as_str).collect();
    let end = |name: &'_ str| name.rsplit('.').next().unwrap_or_default().to_string();
    let ends: Vec<String> = known.iter().map(|name| end(name)).collect();
    let whole = |found: String| known.iter().find(|name| end(name) == found).map_or(found.clone(), |name| name.to_string());
    let similar: Vec<String> = similar(member, &ends.iter().map(String::as_str).collect::<Vec<_>>()).into_iter().map(whole).collect();
    let mut help = Vec::new();
    if !similar.is_empty() {
        help.push(format!("similar names: `{}`", similar.join("`, `")));
    }
    if has_others {
        help.push(format!("`kraken docs {member}` shows what has this name"));
    } else if similar.is_empty() {
        // Without quotes, a shell would read `[u8]` as something else.
        let is_plain = owner.chars().all(|c| c.is_alphanumeric() || "._/".contains(c));
        let quote = if is_plain { "" } else { "'" };
        help.push(format!("`kraken docs {quote}{owner}{quote}` shows what is there"));
    }
    Failure::new("unknown-name", format!("the docs have no `{member}` for `{owner}`")).with_help(help.join(". "))
}

/// A whole name such as `http.save` comes first, and then what explains it. After that come the words of `docs-terms.txt`,
/// because they were chosen for this: `match` stands for `when`, although `std/regex` has a `match` too.
fn find<'e, 't>(entries: &'e [Entry<'t>], name: &str) -> Vec<&'e Entry<'t>> {
    if let Some((page, slug)) = name.split_once('#').filter(|(page, slug)| !page.is_empty() && !slug.is_empty()) {
        return entries.iter().filter(|e| e.page == page && e.slug == slug).collect();
    }
    let lower = name.to_lowercase();
    let is_for = |(_, names, _): &(&str, &str, &str)| names.split(", ").any(|n| n.to_lowercase() == lower);
    let places = words().filter(is_for).map(|(_, _, place)| place);
    let of_words = terms().filter(|(term, _)| term.to_lowercase() == lower).map(|(_, place)| place).chain(places);
    let of_words = of_words.filter_map(|place| entries.iter().find(|entry| entry.is_at(place)));
    let mut called: Vec<&Entry> = entries.iter().filter(|entry| entry.is_called(name)).collect();
    // `sha512` is a function and `Sha512` a type.
    let is_same = |own: &String| own.strip_suffix(name).is_some_and(|rest| rest.is_empty() || rest.ends_with(['.', '/']));
    if called.iter().any(|entry| entry.names().any(is_same)) {
        called.retain(|entry| entry.name.is_none() || entry.names().any(is_same));
    }
    // Most people who look for `split` mean the one of a text and not the one of bytes, so the types come in this order.
    let place_of = |page: &str| OWN_TYPES.iter().position(|(own, _)| *own == page).unwrap_or(OWN_TYPES.len());
    called.sort_by_key(|entry| match entry {
        Entry { name: Some(_), .. } => (0, place_of(entry.page)),
        _ if entry.is_page() => (1, 0),
        _ => (2, 0),
    });
    let is_whole = |entry: &&Entry| name.contains('.') && entry.names().any(|own| own.eq_ignore_ascii_case(name));
    let whole: Vec<&Entry> = called.iter().copied().filter(is_whole).collect();
    let mut seen = HashSet::new();
    whole.into_iter().chain(of_words).chain(called).filter(|entry| seen.insert((entry.page, &entry.slug))).collect()
}

/// At most five of the `known` names that look like this one. First those that begin like it, such as `from_utf8` for
/// `from_utf`, or have a word that does, such as the same one for `utf`. Then those with a few other letters.
fn similar(name: &str, known: &[&str]) -> Vec<String> {
    let is_new = |found: &[String], name: &str| !found.iter().any(|other| other.eq_ignore_ascii_case(name));
    let mut close: Vec<String> = Vec::new();
    while close.len() < 3 {
        let left = known.iter().copied().filter(|name| is_new(&close, name));
        let Some(next) = suggest_similar(name, left) else { break };
        close.push(next);
    }
    let wanted = name.to_lowercase();
    let begins = |known: &&str| {
        // Headings with several words would only be in the way, and with less than three letters, almost everything fits.
        if wanted.chars().count() < 3 || known.contains(' ') || known.contains('.') != wanted.contains('.') {
            return None;
        }
        let known = known.to_lowercase();
        let has_word = || known.match_indices(['_', '-']).any(|(at, _)| known[at + 1..].starts_with(&wanted));
        if known.starts_with(&wanted) { Some(0) } else { has_word().then_some(1) }
    };
    // `floa` means `float` and not `Float`, and only one of the two stays.
    let place = |known: &&str| (!known.starts_with(name), known.len());
    let mut starts: Vec<(i32, (bool, usize), &str)> =
        known.iter().filter_map(|known| Some((begins(known)?, place(known), *known))).collect();
    starts.sort_unstable();
    let mut found: Vec<String> = Vec::new();
    for (_, _, name) in starts {
        if found.len() + close.len().min(1) < 5 && is_new(&found, name) {
            found.push(name.to_string());
        }
    }
    for name in close {
        if found.len() < 5 && is_new(&found, &name) {
            found.push(name);
        }
    }
    found
}

fn nothing(entries: &[Entry], asked: &str, name: &str) -> Failure {
    let words = words().flat_map(|(_, names, _)| names.split(", "));
    let mut known: Vec<&str> = words.chain(terms().map(|(term, _)| term)).collect();
    let end = |name: &'_ str| name.rsplit(['.', '/']).next().unwrap_or(name).len();
    for entry in entries {
        known.push(&entry.title);
        known.extend(entry.short_page().filter(|_| entry.is_page()));
        known.extend(entry.names().map(|name| &name[name.len() - end(name)..]));
        known.extend(entry.names().map(String::as_str));
    }
    known.extend(rows(entries).map(|row| row.name));
    // If only one entry has the name, its whole name says more: `str.from_utf8`.
    let whole = |found: String| {
        let is_it = |name: &String| name[name.len() - end(name)..] == found;
        let names = entries.iter().flat_map(|entry| entry.names().cloned());
        let mut all = names.chain(rows(entries).map(|row| row.whole_name())).filter(is_it);
        all.next().filter(|_| all.next().is_none()).unwrap_or(found)
    };
    let mut names: Vec<String> = Vec::new();
    for name in similar(name, &known).into_iter().map(whole) {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    let found = Failure::new("unknown-name", format!("the docs have nothing called `{asked}`"));
    found.with_help(match &names[..] {
        [] => "`kraken docs --page` lists all pages".to_string(),
        names => format!("similar names: `{}`", names.join("`, `")),
    })
}

/// One entry with at most about `most` letters. A type gets the first lines of its methods, and a long page the names
/// of its parts.
fn shown(entries: &[Entry], entry: &Entry, most: usize) -> String {
    let head = match &entry.name {
        Some(name) => format!("## {name}"),
        None if entry.is_page() => format!("# {}", entry.title),
        None => format!("## {}", entry.title),
    };
    let inside = || {
        let is_inside = |e: &&Entry| e.page == entry.page && e.level > entry.level && lies_in(e.text, entry.text);
        entries.iter().filter(is_inside)
    };
    if entry.name.is_some() && inside().next().is_some() {
        let methods: Vec<&str> = inside().filter_map(|method| signature(method.text)).collect();
        let methods = format!("The methods of `{}`:\n\n```kraken\n{}\n```", entry.title, methods.join("\n"));
        return format!("{head}\n\n{}\n\n{methods}", start(entry.own, most.saturating_sub(methods.len())));
    }
    if entry.text.len() <= most {
        return format!("{head}\n\n{}", plain(entry.text));
    }
    // Of a module, these are the functions and types. Their methods and the headings above them would be too much.
    let next = inside().map(|e| e.level).min();
    let is_part = |e: &&Entry| match &e.name {
        Some(name) => name.matches('.').count() < 2,
        None => {
            let is_only_a_heading = ["Reference", "Functions", "Constants"].contains(&e.title.as_str());
            Some(e.level) == next && !(is_only_a_heading && e.page.starts_with("std-"))
        }
    };
    let parts: Vec<String> = inside().filter(is_part).map(Entry::address).collect();
    let Some(example) = parts.first() else { return format!("{head}\n\n{}", start(entry.text, most)) };
    let parts = format!("Its parts, such as `kraken docs {example}`: `{}`", parts.join("`, `"));
    format!("{head}\n\n{}\n\n{parts}", start(entry.text, most.saturating_sub(parts.len())))
}

fn page(entries: &[Entry], name: &str) -> Result<String, Failure> {
    let is_std = name.starts_with("std/");
    let wanted = name.strip_prefix("std/").unwrap_or(name).trim_end_matches(".md");
    let pages = || entries.iter().filter(|entry| entry.is_page() && !(is_std && entry.is_own));
    match pages().find(|entry| entry.is_called(wanted)) {
        Some(found) => Ok(whole(found)),
        None => {
            let known = pages().flat_map(|entry| [entry.page, &entry.title]);
            let found = Failure::new("unknown-name", format!("the docs have no page called `{name}`"));
            Err(found.with_help(match suggest_similar(wanted, known) {
                Some(better) => format!("did you mean `{better}`?"),
                None => "`kraken docs --page` lists all pages".to_string(),
            }))
        }
    }
}

fn whole(page: &Entry) -> String {
    format!("# {}\n\n{}\n", page.title, plain(page.text))
}

/// The pages in the order of the website, with what each one is about.
fn list_of_pages(entries: &[Entry], of_libraries: &[(String, String)]) -> String {
    let mut out = String::from("To see a page: `kraken docs --page ref-lists`\n");
    let contents = files::PAGES.iter().find(|(name, _)| *name == "SUMMARY").map_or("", |(_, text)| text);
    for line in contents.lines() {
        if let Some(group) = line.strip_prefix("## ") {
            out.push_str(&format!("\n## {group}\n\n"));
        }
        let Some((title, rest)) = line.strip_prefix("- [").and_then(|line| line.split_once("](")) else { continue };
        let Some((name, about)) = rest.split_once(".md)") else { continue };
        if files::PAGES.iter().any(|(page, _)| *page == name) {
            out.push_str(&format!("- `{name}`: {}{about}\n", title.replace('`', "")));
        }
    }
    let of_libraries = entries.iter().filter(|e| e.is_page() && of_libraries.iter().any(|(name, _)| name == e.page));
    let of_libraries: String = of_libraries.map(Entry::line).collect();
    if !of_libraries.is_empty() {
        out.push_str(&format!("\n## Libraries of this project\n\n{of_libraries}"));
    }
    out
}

// ---- The words in docs-terms.txt ----

/// The names and the place of each line such as `break continue = ref-loops.html#break-and-continue`.
fn terms() -> impl Iterator<Item = (&'static str, &'static str)> {
    let lines = TERMS.lines().filter(|line| !line.starts_with('#') && !line.contains(" -> "));
    let lines = lines.filter_map(|line| line.rsplit_once(" = "));
    lines.flat_map(|(names, place)| names.split_whitespace().map(move |name| (name, place.trim())))
}

/// The kind, the words and the place of each line such as `names chars, runes -> ref-loops.html#collections`.
fn words() -> impl Iterator<Item = (&'static str, &'static str, &'static str)> {
    TERMS.lines().filter_map(|line| {
        let (words, place) = line.rsplit_once(" -> ")?;
        let (kind, words) = words.split_once(' ').filter(|(kind, _)| ["names", "values", "search"].contains(kind))?;
        Some((kind, words, place.trim()))
    })
}

// ---- The pages as Markdown ----

/// Everything in the docs, after what is in these pages of libraries.
fn entries(of_libraries: &[(String, String)]) -> Vec<Entry<'_>> {
    let own = of_libraries.iter().flat_map(|(page, text)| headings(page, text, Some(page.clone()), true));
    let pages = files::PAGES.iter().filter(|(page, _)| *page != "SUMMARY");
    let module = |page: &str| {
        let name = page.strip_prefix("std-")?;
        // Next to a library called `http`, the other one is `std/http`.
        let is_taken = of_libraries.iter().any(|(own, _)| own == name);
        Some(if is_taken { format!("std/{name}") } else { name.to_string() })
    };
    own.chain(pages.flat_map(|(page, text)| headings(page, text, module(page), false))).collect()
}

/// The headings of a page. If it is about a `module`, its reference has the names in that one.
fn headings<'t>(page: &'t str, text: &'t str, module: Option<String>, is_own: bool) -> Vec<Entry<'t>> {
    // The level, the title, and where its line starts and ends.
    let mut found: Vec<(usize, &str, usize, usize)> = Vec::new();
    let (mut at, mut is_code) = (0, false);
    for line in text.split_inclusive('\n') {
        let start = at;
        at += line.len();
        is_code ^= line.starts_with("```");
        let level = line.bytes().take_while(|b| *b == b'#').count();
        if !is_code && (1..=4).contains(&level) && line[level..].starts_with(' ') {
            found.push((level, line[level..].trim(), start, at));
        }
    }
    let mut taken: HashSet<String> = HashSet::new();
    let mut is_reference = false;
    let own_type = OWN_TYPES.iter().find(|(own, _)| *own == page).map(|(_, name)| *name);
    let entry = |(n, &(level, title, _, end)): (usize, &(usize, &str, usize, usize))| {
        let after = &found[n + 1..];
        let own_end = after.first().map_or(text.len(), |next| next.2);
        let whole_end = after.iter().find(|next| next.0 <= level).map_or(text.len(), |next| next.2);
        let own = text[end..own_end].trim();
        let mut slug = slug_of(title);
        if !taken.insert(slug.clone()) {
            slug = (1..).map(|n| format!("{slug}-{n}")).find(|slug| !taken.contains(slug)).expect("one is free");
            taken.insert(slug.clone());
        }
        let title = without_links(title).replace('`', "").replace("**", "");
        is_reference |= level == 2 && title == "Reference";
        let is_code = own.starts_with("```api\n");
        let name = match (&module, own_type) {
            (Some(module), _) if is_reference && is_code => Some(format!("{module}.{title}")),
            // `str.from_utf8` and `char.from` have their type in the heading, because they are called like this.
            (None, _) if is_code && title.contains('.') => Some(title.clone()),
            (_, Some(own_type)) if level == 3 && is_code => Some(format!("{own_type}.{title}")),
            _ => None,
        };
        let owner = name.as_ref().and_then(|name| name.rsplit_once('.')).map_or("", |(owner, _)| owner);
        let functions = signature(own).unwrap_or_default().lines().filter_map(|line| line.strip_prefix("fn ")?.split(['(', '[']).next());
        let whole = |name: &str| if name.contains('.') { name.to_string() } else { format!("{owner}.{name}") };
        let functions = functions.map(whole).filter(|function| name.as_ref() != Some(function));
        let also = if name.is_some() { functions.collect() } else { Vec::new() };
        Entry { page, slug, title, name, also, is_own, level, text: text[end..whole_end].trim(), own }
    };
    found.iter().enumerate().map(entry).collect()
}

/// The name of a heading in a link, made as in `stdlib/markdown/write.kr`.
fn slug_of(title: &str) -> String {
    let letters = without_links(title).replace(['`', '*'], "");
    let letters = letters.trim().chars().filter(|c| c.is_whitespace() || matches!(c, '-' | '_') || c.is_alphanumeric());
    let slug: String = letters.map(|c| if c.is_whitespace() { '-' } else { c }).collect();
    if slug.is_empty() { "section".to_string() } else { slug.to_lowercase() }
}

impl Entry<'_> {
    /// Whether a line in `docs-terms.txt` means this one: `ref-when.html` or `ref-loops.html#for`.
    fn is_at(&self, place: &str) -> bool {
        match place.split_once('#') {
            Some((page, slug)) => page.strip_suffix(".html") == Some(self.page) && self.slug == slug,
            None => place.strip_suffix(".html") == Some(self.page) && self.is_page(),
        }
    }

    /// The entry in a list.
    fn line(&self) -> String {
        let (address, about) = (self.address(), self.about());
        if about.is_empty() { format!("- `{address}`\n") } else { format!("- `{address}`: {about}\n") }
    }

    /// The first sentence.
    fn about(&self) -> String {
        let is_text = |block: &&str| !block.starts_with("```") && !block.starts_with(['|', '>', '-', '#']);
        let Some(first) = blocks(self.own).into_iter().find(is_text) else { return String::new() };
        let text = plain(first).replace('\n', " ");
        let end = text.match_indices(['.', '!', '?', ':']).map(|(at, _)| at + 1);
        let is_end = |at: &usize| {
            let rest = &text[*at..];
            rest.is_empty() || rest.starts_with(' ') && rest[1..].starts_with(|c: char| c.is_uppercase() || "`(".contains(c))
        };
        let end = end.into_iter().find(is_end).unwrap_or(text.len());
        text[..end].trim_end_matches(':').to_string()
    }
}

/// Whether `part` is a piece of `whole` and not only the same letters.
fn lies_in(part: &str, whole: &str) -> bool {
    whole.as_bytes().as_ptr_range().contains(&part.as_ptr())
}

/// The first block of code of a method: `fn get(address: &str) -> Call`.
fn signature(text: &str) -> Option<&str> {
    Some(text.strip_prefix("```api\n")?.split_once("\n```")?.0)
}

/// As many whole paragraphs, tables and programs from the start as have at most about `most` letters.
fn start(text: &str, most: usize) -> String {
    let (mut out, blocks) = (String::new(), blocks(text));
    for (n, block) in blocks.iter().enumerate() {
        let block = plain(block);
        if n > 0 && out.len() + block.len() > most {
            out.push_str("\n\n(There is more on the page.)");
            break;
        }
        out.push_str(if n > 0 { "\n\n" } else { "" });
        out.push_str(&block);
    }
    out
}

/// The parts between empty lines. An empty line in a program is a part of it.
fn blocks(text: &str) -> Vec<&str> {
    let (mut out, mut from, mut at, mut is_code) = (Vec::new(), 0, 0, false);
    for line in text.split_inclusive('\n') {
        is_code ^= line.starts_with("```");
        if !is_code && line.trim().is_empty() {
            out.push(text[from..at].trim_end());
            from = at + line.len();
        }
        at += line.len();
    }
    out.push(text[from..].trim_end());
    out.retain(|block| !block.is_empty());
    out
}

/// Markdown as somebody can read it in a terminal: links without their addresses, and programs without the notes for
/// our tests. Only those that don't compile keep one.
fn plain(text: &str) -> String {
    let mut is_code = false;
    let lines = text.lines().map(|line| {
        let fence = line.strip_prefix("```");
        is_code ^= fence.is_some();
        match fence {
            Some("api") => "```kraken".to_string(),
            Some(kind) if kind.starts_with("kraken ") => {
                let is_wrong = kind.split([' ', '-']).any(|word| word == "error");
                if is_wrong { "```kraken error" } else { "```kraken" }.to_string()
            }
            _ if is_code => line.to_string(),
            _ => without_links(line),
        }
    });
    lines.collect::<Vec<_>>().join("\n").trim_end().to_string()
}

/// ``[`push`](#push)`` becomes `` `push` ``. What stands between backticks stays as it is, such as `[T](x)`.
fn without_links(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(at) = rest.find(['`', '[']) {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let len = match code_len(rest) {
            Some(len) => len,
            None => match link(rest) {
                Some((text, len)) => {
                    out.push_str(&without_links(text));
                    rest = &rest[len..];
                    continue;
                }
                None => 1,
            },
        };
        out.push_str(&rest[..len]);
        rest = &rest[len..];
    }
    out + rest
}

/// How long the code is that `text` starts with, if it does: `` `a` `` or ``` `` a`b `` ```.
fn code_len(text: &str) -> Option<usize> {
    let ticks = text.bytes().take_while(|b| *b == b'`').count();
    let end = text[ticks..].find(&"`".repeat(ticks)).filter(|_| ticks > 0)?;
    Some(ticks + end + ticks)
}

/// The text of the link that `text` starts with, and how long the whole link is.
fn link(text: &str) -> Option<(&str, usize)> {
    if !text.starts_with('[') {
        return None;
    }
    let mut depth = 0;
    let mut at = 0;
    while at < text.len() {
        if let Some(len) = code_len(&text[at..]) {
            at += len;
            continue;
        }
        match text.as_bytes()[at] {
            b'[' => depth += 1,
            b']' => depth -= 1,
            _ => {}
        }
        at += text[at..].chars().next()?.len_utf8();
        if depth == 0 {
            let end = text[at..].strip_prefix('(')?.find(')')?;
            return Some((&text[1..at - 1], at + end + 2));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::Json;

    fn docs(asked: &str) -> String {
        run(&[asked.to_string()]).unwrap_or_else(|failure| panic!("{asked}: {}", failure.message))
    }

    fn first_lines(asked: &str) -> Vec<String> {
        docs(asked).lines().filter(|line| line.starts_with('#')).map(str::to_string).collect()
    }

    #[test]
    fn a_method_and_not_its_page() {
        let expected = "## str.parse_int

```kraken
fn parse_int(&self) -> int?
```

";
        let found = docs("parse_int");
        assert!(found.starts_with(expected), "{found}");
        assert!(found.ends_with("From ref-text. A whole page: `kraken docs --page ref-text`\n"), "{found}");
        for same in ["str.parse_int", ".parse_int", "parse_int()", "PARSE_INT", "`parse_int`", "String.parse_int"] {
            assert_eq!(docs(same), found, "{same}");
        }
        assert_eq!(first_lines("split"), ["## str.split", "## bytes.split", "## regex.Regex.split"]);
        assert_eq!(first_lines("std/fs.read"), ["## fs.File.read"]);
        assert_eq!(first_lines("sha512"), ["## crypto.sha512"]);
        assert_eq!(first_lines("Sha512"), ["## crypto.Sha512"]);
    }

    /// Not only methods, but also functions that are called with their type in front.
    #[test]
    fn a_function_without_its_type() {
        assert_eq!(first_lines("from_utf8")[0], "## str.from_utf8");
        assert_eq!(docs("from_utf8"), docs("str.from_utf8"));
        assert!(first_lines("from").contains(&"## char.from".to_string()));
    }

    /// A `u8` has the methods of a number and of a letter.
    #[test]
    fn the_methods_of_a_letter() {
        assert_eq!(first_lines("is_digit")[0], "## char.is_digit");
        for asked in ["char.is_digit", "u8.is_digit"] {
            assert_eq!(docs(asked), docs("is_digit"), "{asked}");
        }
        assert!(run(&["u16.is_digit".to_string()]).is_err());
        assert!(docs("isalnum").contains("is_letter() || c.is_digit()"));
        assert_eq!(first_lines("[u8].text")[0], "## bytes.text");
    }

    #[test]
    fn a_name_in_a_table() {
        let one = "## handle_signals\n\n- In `http.ServerConfig`: `handle_signals: bool`. Whether the server stops cleanly after Ctrl+C, and when the system asks the program to end\n\n`kraken docs http.ServerConfig` shows everything around it.\n";
        for asked in ["handle_signals", "ServerConfig.handle_signals", "http.ServerConfig.handle_signals", "config.handle_signals"] {
            assert_eq!(docs(asked), one, "{asked}");
        }
        assert!(run(&["http.Call.handle_signals".to_string()]).is_err());
        // In the table, this is `\|`.
        assert!(docs("Pipe").contains("- In `csv.Delimiter`: `Pipe`. `|`\n"), "{}", docs("Pipe"));
        let error = docs("needs-newer-kraken");
        assert!(error.starts_with("## needs-newer-kraken\n\n- In `ref-compiler-errors#the-project-file`: "), "{error}");
        assert!(error.contains("Install a newer Kraken\n"), "{error}");
    }

    #[test]
    fn a_type_with_the_first_lines_of_its_methods() {
        let found = docs("http.Call");
        assert!(found.starts_with("## http.Call\n\n```kraken\nstruct Call\n```\n"), "{found}");
        assert!(found.contains("\nfn header(self, name: &str, value: &str) -> Call\n"), "{found}");
        assert!(!found.contains("### "), "{found}");
    }

    #[test]
    fn words_from_other_languages_come_first() {
        assert_eq!(first_lines("match")[0], "# When");
        assert!(docs("chars").contains("for c in "));
        // Somebody who writes the whole name wants to see the function first, and what explains it after that.
        assert_eq!(first_lines("http.save")[..2], ["## http.save", "## Load a large file"]);
        assert!(docs("for each").starts_with("# Loops\n"));
        assert!(docs("&mut").starts_with("## &mut T\n"));
    }

    #[test]
    fn many_entries_are_a_list() {
        let found = docs("get");
        assert!(found.contains("\n- `list.get`: A pointer to the item at a position, or `none` if there is no such item.\n"));
        assert!(found.contains("\n- `http.Call.get`: "));
        for line in found.lines().filter_map(|line| line.strip_prefix("- `")) {
            let name = line.split('`').next().expect("has a name");
            assert_eq!(first_lines(name)[0], format!("## {name}"));
        }
    }

    #[test]
    fn nothing_found() {
        let failure = |asked: &str| run(&[asked.to_string()]).expect_err("there is no such name").render();
        for (asked, similar) in [
            ("splitt", "`split`, `splitn`, `splice`"),
            // If only one thing has the name, the whole name is there.
            ("from_utf9", "`str.from_utf8`"),
            // Only the beginning, or one word of it.
            ("from_utf", "`str.from_utf8`"),
            ("utf8", "`str.from_utf8`"),
            ("try_se", "`sync.Sender.try_send`"),
            ("read_u", "`bytes.read_u16_be`, `bytes.read_u16_le`, `bytes.read_u32_be`, `bytes.read_u32_le`, `read`"),
            ("handle_sig", "`http.ServerConfig.handle_signals`"),
            // There is a `Float` and a `Range` too.
            ("floa", "`float`, `floats`, `toml.Toml.as_float`, `sqlite.Stmt.bind_float`"),
            ("rang", "`collections.BTreeMap.range`, `collections.BTreeMap.range_iter`, `range-value`, `Ranges`, `rand`"),
            ("std/htp", "`http`"),
        ] {
            assert_eq!(failure(asked), format!("error: the docs have nothing called `{asked}`\nhelp: similar names: {similar}\n"));
        }
        assert_eq!(
            failure("qqqqqqqq"),
            "error: the docs have nothing called `qqqqqqqq`\nhelp: `kraken docs --page` lists all pages\n"
        );
        assert!(!failure("a\u{1b}[31mb").contains('\u{1b}'));
        for nothing in ["#", "a#", "#b", ".", "..", "()", "`", "std/", "é", "a.é", "ref-text#nope", "[", "]("] {
            let _ = run(&[nothing.to_string()]);
        }
    }

    /// A name that isn't there doesn't lead to another one without a word, because a program that asks would take that for
    /// a yes.
    #[test]
    fn what_a_type_does_not_have() {
        let failure = |asked: &str| run(&[asked.to_string()]).expect_err("there is no such name").render();
        for (asked, expected) in [
            ("http.Call.port", "error: the docs have no `port` for `http.Call`\nhelp: similar names: `http.Call.part`, `http.Call.post`. `kraken docs port` shows what has this name\n"),
            ("http.Request.from", "error: the docs have no `from` for `http.Request`\nhelp: similar names: `http.Request.form`. `kraken docs from` shows what has this name\n"),
            ("str.from_ut", "error: the docs have no `from_ut` for `str`\nhelp: similar names: `str.from_utf8`\n"),
            ("str.port", "error: the docs have no `port` for `str`\nhelp: `kraken docs port` shows what has this name\n"),
            ("Call.zzzzzz", "error: the docs have no `zzzzzz` for `Call`\nhelp: `kraken docs Call` shows what is there\n"),
        ] {
            assert_eq!(failure(asked), expected);
        }
        for asked in ["int.length", "str.first", "http.Call.length", "http.port", "std/http.Call.port", "String.port"] {
            assert!(failure(asked).starts_with("error: the docs have no `"), "{asked}: {}", failure(asked));
        }
        // What another language calls it, and what stands before the point is only the name of a variable.
        for (asked, first) in [("str.chars", "Collections"), ("list.length", "list.len"), ("HashMap.size", "map.len"), ("Option.unwrap", "else")] {
            let (owner, member) = asked.split_once('.').expect("has both");
            let start = format!("The docs have no `{member}` for `{owner}`. What to use in Kraken:\n\n## {first}\n");
            assert!(docs(asked).starts_with(&start), "{asked}: {}", docs(asked));
        }
        assert_eq!(first_lines("Vec.push"), ["## list.push"]);
        assert_eq!(first_lines("xs.push")[0], "## list.push");
        for variable in ["text", "first", "size"] {
            assert_eq!(first_lines(&format!("{variable}.split")), first_lines("split"));
        }
    }

    /// The compiler writes types like this in its messages.
    #[test]
    fn types_as_a_program_writes_them() {
        for (asked, first) in [
            ("[u8].push", "list.push"),
            ("[u8].text_of", ""),
            ("[int].push", "list.push"),
            ("&mut [http.Call].push", "list.push"),
            ("[[str: int]].len", "list.len"),
            ("[str: [int]].get", "map.get"),
            ("[int; 4].len", "list.len"),
            ("[int; 4].push", ""),
            ("[i32; 4].sum", "list.sum"),
            ("[str; 4].max", "list.max"),
            ("[str; 4].sum", ""),
            ("[char; 4].sum", ""),
            ("[User; 4].min", ""),
            ("[u8; 4].push", ""),
            ("[int; 4].read_u16_le", ""),
            ("[[int; 4]].push", "list.push"),
            ("[fn(a: int) -> int].push", "list.push"),
            ("[int].push(f([1].len()))", "list.push"),
            ("&str.split", "str.split"),
            ("i64.abs", "int.abs"),
            ("f64.sqrt", "float.sqrt"),
            ("int?.copy", "optional.copy"),
        ] {
            match first {
                "" => assert!(run(&[asked.to_string()]).is_err(), "{asked}"),
                _ => assert_eq!(first_lines(asked), [format!("## {first}")], "{asked}"),
            }
        }
        for (asked, first) in [("[u8]", "# Bytes"), ("[T]", "# Lists"), ("[K: V]", "# Maps"), ("[u8; 4]", "# Fixed Arrays"), ("[T; N]", "# Fixed Arrays"), ("&[int]", "# Lists"), ("int?", "# Optionals"), ("&str", "## str and &str"), ("&http.Call", "## http.Call")] {
            assert!(docs(asked).starts_with(first), "{asked}: {}", docs(asked));
        }
        for asked in ["[", "]", "?", "&", "[]", "[?", "&?", "[u8", "u8].push", "[].push", "?.x"] {
            let _ = run(&[asked.to_string()]);
        }
    }

    /// Everything that the compiler knows for a built-in type is there. If a method is new, it needs an entry.
    #[test]
    fn every_built_in_method_has_an_answer() {
        let mut count = 0;
        for method in METHODS {
            let owners: &[&str] = match method.on {
                On::Any | On::Value => &["str", "list", "bytes", "map", "int", "float", "[int; 4]", "http.Headers"],
                On::Text | On::StrType => &["str"],
                On::List => &["list", "bytes"],
                On::Array | On::Items => &["list", "bytes", "[int; 4]", "[u8; 4]"],
                On::TextList => &["list"],
                On::Numbers => &["list", "bytes", "[int; 4]", "[u8; 4]", "[f32; 4]"],
                On::Ordered => &["list", "bytes", "[int; 4]", "[u8; 4]", "[f32; 4]", "[char; 4]"],
                On::Texts => &["list", "[str; 4]", "[&str; 4]"],
                On::Bytes => &["bytes", "[u8; 4]"],
                On::Map => &["map"],
                On::Optional => &["optional"],
                On::Float => &["float"],
                On::Int | On::SignedInt | On::UnsignedInt => &["int"],
                On::CharType => &["char"],
                On::Letter => &["char", "u8"],
            };
            for owner in owners {
                let asked = format!("{owner}.{}", method.name);
                assert!(!docs(&asked).starts_with("The docs have no"), "{asked}");
                count += 1;
            }
        }
        assert!(count > 130, "{count}");
        for (asked, first) in [("bytes.push", "list.push"), ("int.copy", ".copy()"), ("http.Headers.copy", ".copy()"), ("str.string", "Debug")] {
            assert_eq!(first_lines(asked)[0], format!("## {first}"));
        }
    }

    #[test]
    fn functions_that_share_an_entry() {
        for name in ["checked_sub", "checked_mul", "saturating_sub", "saturating_mul", "wrapping_sub", "wrapping_mul"] {
            let first = format!("## int.{}_add", name.split('_').next().expect("has a start"));
            assert_eq!([first_lines(name), first_lines(&format!("int.{name}"))], [[first.as_str()], [first.as_str()]]);
        }
        assert_eq!(first_lines("read_u16_be"), ["## bytes.read_u32_le"]);
    }

    #[test]
    fn a_call_and_several_words() {
        assert_eq!(docs("len(xs)"), docs("len"));
        assert_eq!(docs("std/fs.read(3)"), docs("fs.read"));
        assert_eq!(docs("xs.push(f(3).x)"), docs("push"));
        let found = docs("for loop");
        assert!(found.starts_with("The docs have nothing called `for loop`. This is about `for`:\n\n## for\n"), "{found}");
        for word in ["var", "def", "function", "func", "go", "chan", "yield", "extends", "=>", "|x|", "Math", "throw", "True"] {
            assert!(!docs(word).is_empty(), "{word}");
        }
    }

    #[test]
    fn whole_pages() {
        let page = |name: &str| run(&["--page".to_string(), name.to_string()]);
        let lists = page("ref-lists").unwrap_or_else(|_| panic!("is a page"));
        assert!(lists.starts_with("# Lists\n\n") && lists.contains("\n### remove_range\n"));
        for same in ["Lists", "ref-lists.md"] {
            assert_eq!(page(same).unwrap_or_else(|_| panic!("is a page")), lists);
        }
        assert!(page("std/http").is_ok_and(|text| text.starts_with("# std/http\n")));
        let wrong = page("ref-list").expect_err("there is no such page").render();
        assert_eq!(wrong, "error: the docs have no page called `ref-list`\nhelp: did you mean `ref-lists`?\n");
        // Every page is in the list.
        let list = run(&["--page".to_string()]).unwrap_or_else(|_| panic!("is a list"));
        for (name, _) in files::PAGES.iter().filter(|(name, _)| *name != "SUMMARY") {
            assert!(list.contains(&format!("\n- `{name}`: ")), "{name}");
        }
    }

    /// The search of the website finds the same places, and no answer is as long as a page.
    #[test]
    fn the_same_places_as_on_the_website() {
        let index = concat!(env!("CARGO_MANIFEST_DIR"), "/site/js/docs-index.json");
        let index = Json::parse(&std::fs::read_to_string(index).expect("reads the index")).expect("is JSON");
        let entries = entries(&[]);
        let left_out = ["changelog.html", "ref-a-to-z.html", "ref-all-methods.html"];
        let mut asked: Vec<String> = Vec::new();
        for entry in index.get("entries").as_arr() {
            let text = |n: usize| entry.as_arr()[n].as_str().expect("is a text");
            if left_out.iter().any(|page| text(1).starts_with(page)) {
                continue;
            }
            let here = entries.iter().find(|e| e.is_at(text(1))).unwrap_or_else(|| panic!("no entry for {}", text(1)));
            assert!(find(&entries, text(0)).iter().any(|e| e.is_at(text(1))), "`{}` isn't found by its name", text(0));
            assert_eq!(find(&entries, &here.address())[0].address(), here.address());
            asked.extend([text(0).to_string(), here.address()]);
        }
        for (name, place) in terms().chain(words().flat_map(|(_, names, place)| names.split(", ").map(move |n| (n, place)))) {
            assert!(entries.iter().any(|e| e.is_at(place)), "docs-terms.txt: there is no `{place}` for `{name}`");
            asked.push(name.to_string());
        }
        assert!(asked.len() > 2000, "{}", asked.len());
        asked.sort();
        asked.dedup();
        for name in asked {
            let answer = answer(&entries, &name).unwrap_or_else(|_| panic!("nothing for `{name}`"));
            assert!(answer.len() <= 6000, "{} letters for `{name}`", answer.len());
            // An example in the code of `docs.Docs` has a link.
            let has_link = answer.split("```").step_by(2).any(|text| text.contains(".md)"));
            assert!(!has_link && !answer.contains("```api"), "{name}: {answer}");
        }
    }

    #[test]
    fn links_lose_their_address() {
        for (from, to) in [
            ("See [`push`](#push) and [Lists](ref-lists.md#add).", "See `push` and Lists."),
            ("`[T](x)` stays, [`[T]`](ref-lists.md) doesn't", "`[T](x)` stays, `[T]` doesn't"),
            ("[a [b] c](d.md)", "a [b] c"),
            ("``a`b`` [c] (d) `e [f", "``a`b`` [c] (d) `e [f"),
            ("é [é](é) `", "é é `"),
        ] {
            assert_eq!(without_links(from), to);
        }
    }

    #[test]
    fn names_of_other_languages_in_messages() {
        assert_eq!(instead_of("chars", false).as_deref(), Some("`kraken docs chars` shows what to use in Kraken"));
        assert!(instead_of("Vec", true).is_some() && instead_of("console", true).is_some());
        // A word for the search, a variable that is only written wrong, and nothing at all.
        assert_eq!([instead_of("dictionary", false), instead_of("last", true), instead_of("", false)], [None, None, None]);
    }
}
