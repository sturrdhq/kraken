//! `kraken.lock`: which commit each version of a library is, and the checksum of its files.
//!
//! Only `kraken add`, `update` and `remove` write it. It always has the same form, so reading it is simple, and
//! everything else in it is a mistake.

use crate::git::is_commit;
use crate::reach::Kind;
use crate::span::{Diagnostic, Span};
use crate::versions::{Address, Release, Version};

pub const FILE: &str = "kraken.lock";

/// The number of the form. An older Kraken stops at a higher one.
const FORMAT: u32 = 1;

const START: &str = "# Written by kraken. Keep it in git, and change kraken.toml instead.\n";

#[derive(Debug, Clone, PartialEq)]
pub struct Locked {
    pub address: Address,
    pub version: Version,
    /// What its tag led to when it was added, with the checksum of the files.
    pub content: Option<Content>,
    /// The tag is gone, or there never was one.
    pub is_missing: bool,
    /// What it can reach outside of a program. None if it isn't part of this one, and only read to find the right
    /// versions.
    pub uses: Option<Vec<Kind>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Content {
    pub commit: String,
    /// 64 digits, without `sha256:`.
    pub checksum: String,
}

impl Locked {
    pub fn release(&self) -> Release {
        (self.address.key(), self.version.clone())
    }

    /// Whether it is part of the program.
    pub fn is_built(&self) -> bool {
        self.uses.is_some()
    }
}

/// The text of the file for these entries, in the order of their names.
pub fn write(all: &[Locked]) -> String {
    let mut all: Vec<&Locked> = all.iter().collect();
    all.sort_by_key(|locked| locked.release());
    let mut text = format!("{START}format = {FORMAT}\n");
    for Locked { address, version, content, is_missing, uses } in all {
        text += &format!("\n[[library]]\ngit = \"{address}\"\nversion = \"{version}\"\n");
        if let Some(Content { commit, checksum }) = content {
            text += &format!("commit = \"{commit}\"\nchecksum = \"sha256:{checksum}\"\n");
        }
        if *is_missing {
            text += "missing = true\n";
        }
        text += &match uses {
            Some(uses) => format!("uses = [{}]\n", uses.iter().map(|kind| format!("\"{}\"", kind.word())).collect::<Vec<_>>().join(", ")),
            None => "built = false\n".to_string(),
        };
    }
    text
}

/// Reads the file. An error is about one line in it.
pub fn read(text: &str) -> Result<Vec<Locked>, Box<Diagnostic>> {
    let wrong = |message: &str, span: Span, help: &str| {
        Box::new(Diagnostic::error(message, span).with_code("wrong-lock").with_help(help))
    };
    let again = "take this file from git again, or delete it and run `kraken add`";
    let mut lines = Vec::new();
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        let content = line.trim_end_matches(['\n', '\r']);
        let span = Span::new(at, at + content.len());
        at += line.len();
        if ["<<<<<<<", "=======", ">>>>>>>", "|||||||"].iter().any(|mark| content.starts_with(mark)) {
            let help = format!("take one side for all of `{FILE}`, and then run `kraken add`");
            return Err(wrong("this is a conflict of git", span, &help));
        }
        if !content.is_empty() && !content.starts_with('#') {
            lines.push((content, span));
        }
    }
    let end = Span::new(text.len(), text.len());
    let first = lines.first().copied().unwrap_or(("", end));
    let format = first.0.strip_prefix("format = ").and_then(|format| format.parse::<u32>().ok());
    match format {
        Some(FORMAT) => {}
        Some(format) if format > FORMAT => {
            return Err(wrong("this file was made by a newer Kraken", first.1, "install a newer Kraken"));
        }
        _ => return Err(wrong(&format!("this has to be `format = {FORMAT}`"), first.1, again)),
    }
    let mut all: Vec<Locked> = Vec::new();
    let mut rest = &lines[1..];
    while let Some((&(header, header_span), after)) = rest.split_first() {
        if header != "[[library]]" {
            return Err(wrong("this line doesn't belong here", header_span, again));
        }
        let length = after.iter().position(|(line, _)| line.starts_with('[')).unwrap_or(after.len());
        let (own, next) = after.split_at(length);
        rest = next;
        let mut own = own.iter().copied().peekable();
        // The keys always have the same order.
        let mut value = |key: &str| {
            let (line, span) = *own.peek()?;
            let value = line.strip_prefix(key)?.strip_prefix(" = ")?;
            own.next();
            Some((value, span))
        };
        let text_of = |found: Option<(&str, Span)>, key: &str| {
            let (value, span) = found.ok_or_else(|| wrong(&format!("this library has no `{key}`"), header_span, again))?;
            let value = value.strip_prefix('"').and_then(|value| value.strip_suffix('"'));
            let value = value.ok_or_else(|| wrong(&format!("`{key}` must be a string"), span, again))?;
            Ok::<_, Box<Diagnostic>>((value.to_string(), span))
        };
        let (address, address_span) = text_of(value("git"), "git")?;
        let address = Address::parse(&address).map_err(|why| wrong(&why, address_span, again))?;
        let (version, version_span) = text_of(value("version"), "version")?;
        let version = Version::parse(&version).ok_or_else(|| wrong("this is not a version", version_span, again))?;
        let commit = value("commit");
        let checksum = value("checksum");
        let is_missing = value("missing").is_some_and(|(value, _)| value == "true");
        let uses = value("uses");
        let is_built = value("built").is_none_or(|(value, _)| value != "false");
        let content = if is_missing && commit.is_none() && checksum.is_none() {
            None
        } else {
            let (commit, commit_span) = text_of(commit, "commit")?;
            let (checksum, checksum_span) = text_of(checksum, "checksum")?;
            if !is_commit(&commit) {
                return Err(wrong("a commit has 40 digits", commit_span, again));
            }
            let digits = checksum.strip_prefix("sha256:").filter(|digits| is_checksum(digits));
            let digits = digits.ok_or_else(|| wrong("a checksum is `sha256:` and 64 digits", checksum_span, again))?;
            Some(Content { commit, checksum: digits.to_string() })
        };
        if let Some((_, span)) = own.next() {
            return Err(wrong("this line doesn't belong here", span, again));
        }
        // Without this line, nobody would be asked about something new.
        let uses = match uses {
            Some((value, span)) if is_built => {
                let words = value.strip_prefix('[').and_then(|value| value.strip_suffix(']'));
                let words = words.map(|words| words.split(", ").filter(|word| !word.is_empty()));
                let kind = |word: &str| Kind::from_word(word.strip_prefix('"')?.strip_suffix('"')?);
                let kinds = words.and_then(|words| words.map(kind).collect::<Option<Vec<Kind>>>());
                Some(kinds.ok_or_else(|| wrong("this isn't what a library can use", span, again))?)
            }
            Some((_, span)) => return Err(wrong("this line doesn't belong here", span, again)),
            None if is_built => return Err(wrong("this library has no `uses`", header_span, again)),
            None => None,
        };
        let locked = Locked { address, version, content, is_missing, uses };
        if all.iter().any(|other| other.release() == locked.release()) {
            return Err(wrong("this version is in the file twice", header_span, again));
        }
        all.push(locked);
    }
    Ok(all)
}

pub fn is_checksum(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example() -> Vec<Locked> {
        let one = |address: &str, version: &str, is_there: bool, is_missing, uses: Option<&[Kind]>| Locked {
            address: Address::parse(address).expect("an address"),
            version: Version::parse(version).expect("a version"),
            content: is_there.then(|| Content { commit: "0123456789".repeat(4), checksum: "0123456789abcdef".repeat(4) }),
            is_missing,
            uses: uses.map(<[Kind]>::to_vec),
        };
        vec![
            one("github.com/Ada/colors", "1.4.0", true, false, Some(&[Kind::Files, Kind::Network])),
            one("github.com/ada/colors", "1.10.0", true, false, None),
            one("github.com/ada/colors", "2.0.0-beta.1", false, true, None),
            one("ssh://git@github.com/ada/text", "0.1.0", true, true, Some(&[])),
        ]
    }

    #[test]
    fn written_and_read_again() {
        let mut turned = example();
        turned.reverse();
        let text = write(&turned);
        assert_eq!(read(&text).expect("no mistake"), example());
        assert_eq!(read(&text.replace('\n', "\r\n")).expect("no mistake"), example());
        assert_eq!(write(&read(&text).expect("no mistake")), text);
        assert_eq!(read(&write(&[])).expect("no mistake"), []);
        assert!(text.contains("\nuses = [\"files\", \"net\"]\n") && text.ends_with("\nmissing = true\nuses = []\n"), "{text}");
        assert!(text.starts_with("# Written by kraken. Keep it in git, and change kraken.toml instead.\nformat = 1\n\n[[library]]\n"));
    }

    #[test]
    fn mistakes() {
        let text = write(&example()[..2]);
        for (from, to, message) in [
            ("format = 1", "format = 2", "this file was made by a newer Kraken >format = 2<"),
            ("format = 1\n", "", "this has to be `format = 1` >[[library]]<"),
            ("format = 1", "format = 0", "this has to be `format = 1` >format = 0<"),
            ("\nversion = \"1.4.0\"", "\n<<<<<<< HEAD\nversion = \"1.4.0\"", "this is a conflict of git ><<<<<<< HEAD<"),
            ("version = \"1.4.0\"\n", "", "this library has no `version` >[[library]]<"),
            ("\"1.4.0\"", "\"1.4\"", "this is not a version >version = \"1.4\"<"),
            ("\"1.4.0\"", "1.4.0", "`version` must be a string >version = 1.4.0<"),
            ("\"1.4.0\"", "\"1.10.0\"", "this version is in the file twice >[[library]]<"),
            ("git = \"github.com/Ada/colors\"", "git = \"ext::sh\"", "this address has no path"),
            ("commit = \"0", "commit = \"", "a commit has 40 digits"),
            ("sha256:0", "sha256:", "a checksum is `sha256:` and 64 digits"),
            ("sha256:0", "md5:0", "a checksum is `sha256:` and 64 digits"),
            ("\nchecksum = ", "\nsum = ", "this library has no `checksum` >[[library]]<"),
            ("uses = [\"files\", \"net\"]\n", "", "this library has no `uses` >[[library]]<"),
            ("\"net\"]", "\"nets\"]", "this isn't what a library can use >uses = ["),
            ("[\"files\", \"net\"]", "\"files\"", "this isn't what a library can use >uses = \"files\"<"),
            ("built = false", "uses = []\nbuilt = false", "this line doesn't belong here >uses = []<"),
            ("built = false", "built = false\nbuilt = false", "this line doesn't belong here >built = false<"),
            ("built = false", "build = false", "this line doesn't belong here >build = false<"),
            ("format = 1\n", "format = 1\nname = \"x\"\n", "this line doesn't belong here >name = \"x\"<"),
            ("[[library]]", "[library]", "this line doesn't belong here >[library]<"),
        ] {
            assert!(text.contains(from), "{from}");
            let text = text.replacen(from, to, 1);
            let mistake = read(&text).expect_err(message);
            let found = format!("{} >{}<", mistake.message, &text[mistake.span.start..mistake.span.end]);
            assert!(found.starts_with(message), "{found}\n{message}");
        }
        assert!(read("").is_err());
    }
}
