//! `kraken docs <name>` shows one entry of the docs instead of a whole page, for people and for programs that write
//! Kraken. The pages are in the compiler, so they always fit its version.
//!
//! Everything comes from the headings of the pages: a method such as `### Regex.split` is a part of its type
//! `## Regex`, and that one is a part of `# std/regex`. `scripts/docs-terms.txt` has the words that stand for a place.
//! In a project, the names of its libraries are there too.

use std::collections::HashSet;

use crate::diagnostics::{Failure, suggest_similar};

mod libraries;

/// `PAGES` has the name of each page, such as `ref-text`, and its text.
mod files {
    include!(concat!(env!("OUT_DIR"), "/docs_files.rs"));
}

const TERMS: &str = include_str!("../scripts/docs-terms.txt");

/// The pages about types that need no import, and what their methods are called here: `list.get`.
const OWN_TYPES: [(&str, &str); 7] = [
    ("ref-text", "str"),
    ("ref-lists", "list"),
    ("ref-bytes", "bytes"),
    ("ref-maps", "map"),
    ("ref-optionals", "optional"),
    ("ref-integers", "int"),
    ("ref-floats", "float"),
];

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
        // `http` is the page `std-http`.
        let short = ["std-", "ref-", "tool-"].iter().find_map(|part| self.page.strip_prefix(part));
        let of_page = self.is_page() && (is_it(self.page) || short.is_some_and(is_it));
        is_it(&self.title) || of_page || self.name.as_ref().is_some_and(|name| is_it(name) || is_end(name))
    }
}

/// Runs `kraken docs` with these arguments and gives the text to print.
pub fn run(args: &[String]) -> Result<String, Failure> {
    let whole_page = args.iter().any(|arg| arg == "--page");
    let words: Vec<&str> = args.iter().map(String::as_str).filter(|arg| *arg != "--page").collect();
    let own = libraries::pages();
    let of_libraries = own.as_deref().unwrap_or_default();
    let entries = entries(of_libraries);
    let found = match (whole_page, &words[..]) {
        (true, []) => Ok(list_of_pages(&entries, of_libraries)),
        (true, words) => page(&entries, &words.join(" ")),
        (false, []) => Ok(format!(
            "{}\n\n`kraken docs split` shows one entry, and `kraken docs --page` lists all pages.\n",
            whole(entries.iter().find(|e| e.page == "cheat-sheet" && e.is_page()).expect("there is a cheat sheet"))
        )),
        (false, words) => answer(&entries, &words.join(" ")),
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
    let name = asked.trim().trim_matches('`').trim_end_matches("()");
    let name = name.strip_prefix("std/").unwrap_or(name);
    let name = name.strip_prefix('.').filter(|rest| rest.starts_with(char::is_alphabetic)).unwrap_or(name);
    let mut found = find(entries, name);
    // For `String.split` or `text.split`, the method is enough. `fs.read` is the one of `fs.File`.
    if found.is_empty()
        && let Some((owner, method)) = name.rsplit_once('.').filter(|(_, method)| !method.is_empty())
    {
        found = find(entries, method);
        let owner = format!("{}.", owner.to_lowercase());
        let is_inside = |entry: &&Entry| entry.name.as_ref().is_some_and(|name| name.to_lowercase().starts_with(&owner));
        if found.iter().any(is_inside) {
            found.retain(is_inside);
        }
    }
    if found.is_empty() {
        return Err(nothing(entries, asked, name));
    }
    if found.len() > IN_FULL {
        let lines = found.iter().map(|entry| entry.line());
        let example = found[0].address();
        return Ok(format!(
            "{} entries. To see one, write its whole name, such as `kraken docs {example}`.\n\n{}",
            found.len(),
            lines.collect::<String>()
        ));
    }
    // What the short ones don't need is for the long ones.
    let share = MOST / found.len();
    let (short, long): (Vec<usize>, Vec<usize>) =
        found.iter().map(|entry| shown(entries, entry, MOST).len()).partition(|len| *len <= share);
    let most = (MOST - short.iter().sum::<usize>()) / long.len().max(1);
    let mut out: String = found.iter().map(|entry| format!("{}\n\n", shown(entries, entry, most.max(share)))).collect();
    let mut pages: Vec<&str> = found.iter().map(|entry| entry.page).collect();
    pages.dedup();
    out.push_str(&format!("From {}. A whole page: `kraken docs --page {}`\n", pages.join(", "), pages[0]));
    Ok(out)
}

/// The words of `docs-terms.txt` come first, because they were chosen for this. `match` stands for `when`, although
/// `std/regex` has a `match` too.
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
    let is_same = |own: &String| own.strip_suffix(name).is_some_and(|rest| rest.is_empty() || rest.ends_with('.'));
    if called.iter().any(|entry| entry.name.as_ref().is_some_and(is_same)) {
        called.retain(|entry| entry.name.as_ref().is_none_or(is_same));
    }
    called.sort_by_key(|entry| match entry {
        Entry { name: Some(_), .. } => 0,
        _ if entry.is_page() => 1,
        _ => 2,
    });
    let mut seen = HashSet::new();
    of_words.chain(called).filter(|entry| seen.insert((entry.page, &entry.slug))).collect()
}

fn nothing(entries: &[Entry], asked: &str, name: &str) -> Failure {
    let words = words().flat_map(|(_, names, _)| names.split(", "));
    let mut known: Vec<&str> = words.chain(terms().map(|(term, _)| term)).collect();
    for entry in entries {
        known.push(&entry.title);
        known.extend(entry.name.as_deref().map(|name| name.rsplit('.').next().unwrap_or(name)));
        known.extend(entry.name.as_deref());
    }
    let mut similar: Vec<String> = Vec::new();
    while similar.len() < 3 {
        let left = known.iter().copied().filter(|name| !similar.iter().any(|s| s.eq_ignore_ascii_case(name)));
        let Some(next) = suggest_similar(name, left) else { break };
        similar.push(next);
    }
    let found = Failure::new("unknown-name", format!("the docs have nothing called `{asked}`"));
    found.with_help(match &similar[..] {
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
    let wanted = name.strip_prefix("std/").unwrap_or(name).trim_end_matches(".md");
    let pages = || entries.iter().filter(|entry| entry.is_page());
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
    let of_libraries = of_libraries.iter().flat_map(|(page, text)| headings(page, text, Some(page)));
    let pages = files::PAGES.iter().filter(|(page, _)| *page != "SUMMARY");
    of_libraries.chain(pages.flat_map(|(page, text)| headings(page, text, page.strip_prefix("std-")))).collect()
}

/// The headings of a page. If it is about a `module`, its reference has the names in that one.
fn headings<'t>(page: &'t str, text: &'t str, module: Option<&str>) -> Vec<Entry<'t>> {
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
        let name = match (module, own_type) {
            (Some(module), _) if is_reference && is_code => Some(format!("{module}.{title}")),
            (_, Some(own_type)) if level == 3 && is_code && !title.contains('.') => Some(format!("{own_type}.{title}")),
            _ => None,
        };
        Entry { page, slug, title, name, level, text: text[end..whole_end].trim(), own }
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
        assert_eq!(first_lines("split"), ["## str.split", "## regex.Regex.split"]);
        assert_eq!(first_lines("std/fs.read"), ["## fs.File.read"]);
        assert_eq!(first_lines("sha512"), ["## crypto.sha512"]);
        assert_eq!(first_lines("Sha512"), ["## crypto.Sha512"]);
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
        let expected = "error: the docs have nothing called `splitt`\nhelp: similar names: `split`, `splitn`, `splice`\n";
        assert_eq!(failure("splitt"), expected);
        assert_eq!(
            failure("qqqqqqqq"),
            "error: the docs have nothing called `qqqqqqqq`\nhelp: `kraken docs --page` lists all pages\n"
        );
        for nothing in ["#", "a#", "#b", ".", "..", "()", "`", "std/", "é", "a.é", "ref-text#nope", "[", "]("] {
            let _ = run(&[nothing.to_string()]);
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
