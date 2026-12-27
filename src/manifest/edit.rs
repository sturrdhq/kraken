//! Small changes to the libraries in the text of a `kraken.toml`. Everything else in it stays, with its comments.
//!
//! TOML has many ways to write the same, so whoever calls this reads the new text again and compares.

use super::{Entry, Made, Table, Value, parse};
use crate::span::Span;

/// Adds `word = value` to `[dependencies]`, or to what stands there in place of it. None if there is no place for it.
pub fn add(text: &str, word: &str, value: &str) -> Option<String> {
    let (toml, _) = parse(text);
    let end = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let line = format!("{word} = {value}{end}");
    let (at, line) = match toml[0].get("dependencies").map(|entry| &entry.value) {
        Some(&Value::Table(i)) if toml[i].made == Made::Header => {
            (line_end(text, last_line(text, &toml, i).max(toml[i].key.end)), line)
        }
        // One that is only there because of `[dependencies.colors]` can still get its own header.
        // `dependencies.colors = ..` only works above the first header.
        Some(&Value::Table(i)) if toml[i].made == Made::Dots => (line_end(text, last_line(text, &toml, i)), format!("dependencies.{line}")),
        Some(&Value::Inline(i)) => {
            let new = match last_line(text, &toml, i) {
                0 => (toml[0].get("dependencies")?.span, format!("{{ {word} = {value} }}")),
                last => (Span::new(last, last), format!(", {word} = {value}")),
            };
            return Some(replaced(text, new.0, &new.1));
        }
        None | Some(Value::Table(_)) => {
            let space = if text.trim().is_empty() || text.ends_with(&format!("{end}{end}")) { "" } else { end };
            (text.len(), format!("{space}[dependencies]{end}{line}"))
        }
        Some(_) => return None,
    };
    let (before, after) = text.split_at(at);
    let missing_end = if before.is_empty() || before.ends_with('\n') { "" } else { end };
    Some(format!("{before}{missing_end}{line}{after}"))
}

/// Removes a library, with every line that belongs to it. None if that isn't possible without changing others.
pub fn remove(text: &str, word: &str) -> Option<String> {
    let (toml, _) = parse(text);
    let all = match toml[0].get("dependencies")?.value {
        Value::Table(all) => all,
        Value::Inline(all) => return remove_inside(text, &toml, all, word),
        _ => return None,
    };
    let entry = toml[all].get(word)?;
    let mut lines = Vec::new();
    match entry.value {
        Value::Table(i) if is_header(text, entry.key) => lines.push(Span::new(entry.key.start, last_line(text, &toml, i).max(entry.key.end))),
        // `colors.git = ".."` and `colors.version = ".."` don't have to stand together.
        Value::Table(i) => lines.extend(toml[i].entries.iter().map(|entry| Span::new(entry.key.start, entry.span.end))),
        _ => lines.push(Span::new(entry.key.start, entry.span.end)),
    }
    lines.sort_by_key(|line| line.start);
    let mut new = text.to_string();
    for line in lines.into_iter().rev() {
        let start = text[..line.start].rfind('\n').map_or(0, |at| at + 1);
        new.replace_range(start..line_end(text, line.end), "");
        // Not two empty lines where the library was.
        let is_empty = |line: Option<&str>| line.is_none_or(|line| line.trim().is_empty());
        if start > 0 && is_empty(new[..start].lines().next_back()) && is_empty(new[start..].lines().next()) {
            let before = new[..start - 1].rfind('\n').map_or(0, |at| at + 1);
            new.replace_range(before..start, "");
        }
    }
    Some(new)
}

/// Removes a library from `{ colors = .., names = .. }`.
fn remove_inside(text: &str, toml: &[Table], all: usize, word: &str) -> Option<String> {
    let mut entries: Vec<&Entry> = toml[all].entries.iter().collect();
    entries.sort_by_key(|entry| entry.key.start);
    let at = entries.iter().position(|entry| entry.name == word)?;
    // The parts of `colors.git = ..` and `colors.version = ..` can have others between them.
    if entries.iter().any(|entry| matches!(entry.value, Value::Table(_))) {
        return None;
    }
    let here = entries[at];
    let gone = match (entries.get(at + 1), at.checked_sub(1)) {
        (Some(next), _) => Span::new(here.key.start, next.key.start),
        (None, Some(before)) => Span::new(entries[before].span.end, here.span.end),
        (None, None) => return Some(replaced(text, toml[0].get("dependencies")?.span, "{}")),
    };
    Some(replaced(text, gone, ""))
}

fn replaced(text: &str, span: Span, new: &str) -> String {
    format!("{}{new}{}", &text[..span.start], &text[span.end..])
}

/// Writes another version for a library from git.
pub fn set_version(text: &str, word: &str, version: &str) -> Option<String> {
    let (toml, _) = parse(text);
    let inside = |i: usize, name: &str| match toml[i].get(name)?.value {
        Value::Table(i) | Value::Inline(i) => Some(i),
        _ => None,
    };
    let span = toml[inside(inside(0, "dependencies")?, word)?].get("version")?.span;
    Some(replaced(text, span, &format!("\"{version}\"")))
}

/// Where the last value ends that is written below the header of this table, before the next header.
fn last_line(text: &str, toml: &[Table], table: usize) -> usize {
    let own = toml[table].entries.iter().filter(|entry| !is_header(text, entry.key));
    let ends = own.map(|entry| match entry.value {
        Value::Table(i) => last_line(text, toml, i),
        _ => entry.span.end,
    });
    ends.max().unwrap_or(0)
}

/// Whether it is `[a.b]` and not a key.
fn is_header(text: &str, key: Span) -> bool {
    text[key.start..].starts_with('[')
}

/// The start of the next line.
fn line_end(text: &str, at: usize) -> usize {
    text[at..].find('\n').map_or(text.len(), |length| at + length + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PACKAGE: &str = "[package]\nname = \"shop\"\n";

    #[test]
    fn adding_a_line() {
        let with = |text: &str| add(&format!("{PACKAGE}{text}"), "c", "1").map(|new| new[PACKAGE.len()..].to_string());
        for (before, after) in [
            ("", "\n[dependencies]\nc = 1\n"),
            ("\n", "\n[dependencies]\nc = 1\n"),
            ("version = \"1.0.0\"", "version = \"1.0.0\"\n\n[dependencies]\nc = 1\n"),
            ("[dependencies]", "[dependencies]\nc = 1\n"),
            ("[dependencies] # mine\n# none yet\n\n[c]\n", "[dependencies] # mine\nc = 1\n# none yet\n\n[c]\n"),
            ("[dependencies]\na = 1 # one\nb = 2 # two\n\n[c]\nlink = []\n", "[dependencies]\na = 1 # one\nb = 2 # two\nc = 1\n\n[c]\nlink = []\n"),
            ("[dependencies]\nb = 2", "[dependencies]\nb = 2\nc = 1\n"),
            ("[dependencies]\nb.git = '[x]'\nb.version = '2'\n[c]\n", "[dependencies]\nb.git = '[x]'\nb.version = '2'\nc = 1\n[c]\n"),
            ("[dependencies]\n[dependencies.b]\npath = 'b'\n", "[dependencies]\nc = 1\n[dependencies.b]\npath = 'b'\n"),
            ("[dependencies.b]\npath = 'b'\n", "[dependencies.b]\npath = 'b'\n\n[dependencies]\nc = 1\n"),
            ("[c]\r\n", "[c]\r\n\r\n[dependencies]\r\nc = 1\r\n"),
        ] {
            assert_eq!(with(before).as_deref(), Some(after), "{before}");
            assert!(parse(&format!("{PACKAGE}{after}")).1.is_none(), "{after}");
        }
        for (before, after) in [
            ("dependencies = {} # x\n[a]\n", "dependencies = { c = 1 } # x\n[a]\n"),
            ("dependencies = { b = { path = '}' } }", "dependencies = { b = { path = '}' }, c = 1 }"),
            ("dependencies = {b.git='x', b.version='1'}", "dependencies = {b.git='x', b.version='1', c = 1}"),
            ("dependencies.b.path = 'b' # x\nx = 1\n[a]\n", "dependencies.b.path = 'b' # x\ndependencies.c = 1\nx = 1\n[a]\n"),
            ("dependencies.b = { path = 'b' }", "dependencies.b = { path = 'b' }\ndependencies.c = 1\n"),
        ] {
            assert_eq!(add(before, "c", "1").as_deref(), Some(after), "{before}");
            assert!(parse(after).1.is_none(), "{after}");
        }
        assert_eq!(add("dependencies = 5\n", "c", "1"), None);
    }

    #[test]
    fn removing_the_lines() {
        for (before, after) in [
            ("[dependencies]\na = 1\n# about b\nb = 2 # two\nc = 3\n", "[dependencies]\na = 1\n# about b\nc = 3\n"),
            ("[dependencies]\nb = { git = 'x', version = '1' }", "[dependencies]\n"),
            ("[dependencies]\nb.list = [\n1, # b\n2\n]\na = 1\n", "[dependencies]\na = 1\n"),
            ("[dependencies]\nb.git = 'x'\na = 1\nb.version = '1'\n[c]\n", "[dependencies]\na = 1\n[c]\n"),
            ("[a]\n\n[dependencies.b]\n# x\ngit = 'x'\nversion = '1' # y\n\n[c]\n", "[a]\n\n[c]\n"),
            ("[a]\r\n\r\n[dependencies.b]\r\ngit = 'x'\r\n\r\n[c]\r\n", "[a]\r\n\r\n[c]\r\n"),
            ("[a]\n\n[dependencies.b]\n", "[a]\n"),
            ("dependencies.b.git = 'x'\ndependencies.b.version = '1'\n[a]\n", "[a]\n"),
        ] {
            assert_eq!(remove(before, "b").as_deref(), Some(after), "{before}");
        }
        for (before, after) in [
            ("dependencies = { b = 1 } # x\n", "dependencies = {} # x\n"),
            ("dependencies = { b = { x = 1 }, c = 2 }", "dependencies = { c = 2 }"),
            ("dependencies = { a = 1 , b = 2 }", "dependencies = { a = 1 }"),
            ("dependencies = { a = 1, b = 2, c = 3 }", "dependencies = { a = 1, c = 3 }"),
        ] {
            assert_eq!(remove(before, "b").as_deref(), Some(after), "{before}");
        }
        assert_eq!(remove("dependencies = { b.git = 1, c = 2, b.version = 3 }", "b"), None);
        assert_eq!(remove("[dependencies]\na = 1\n", "b"), None);
    }

    #[test]
    fn another_version() {
        for (before, after) in [
            ("[dependencies]\nb = { git = 'x', version = '1' } # y\n", "[dependencies]\nb = { git = 'x', version = \"2.0.0\" } # y\n"),
            ("[dependencies.b]\nversion=\"1\"\n", "[dependencies.b]\nversion=\"2.0.0\"\n"),
            ("dependencies = { b.version = '1' }", "dependencies = { b.version = \"2.0.0\" }"),
        ] {
            assert_eq!(set_version(before, "b", "2.0.0").as_deref(), Some(after), "{before}");
        }
        assert_eq!(set_version("[dependencies]\nb = { path = 'x' }\n", "b", "2.0.0"), None);
    }
}
