//! Addresses and versions of libraries from git, and which versions a program gets.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// `1.4.0`, or `1.4.0-beta.1` for one before that.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Version {
    pub numbers: [u32; 3],
    /// `["beta", "1"]`. Empty for most.
    before: Vec<String>,
}

impl Version {
    /// None if it isn't written exactly like a version: no `v`, no zeros in front, and all three numbers.
    pub fn parse(text: &str) -> Option<Version> {
        let (numbers, before) = text.split_once('-').map_or((text, None), |(numbers, before)| (numbers, Some(before)));
        let mut parts = numbers.split('.').map(|part| part.parse().ok().filter(|_| is_number(part) && part.len() <= 9));
        let numbers = [parts.next()??, parts.next()??, parts.next()??];
        let before: Vec<String> = before.map_or(Vec::new(), |before| before.split('.').map(str::to_string).collect());
        let is_part = |part: &String| {
            let is_plain = part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
            !part.is_empty() && is_plain && (is_number(part) || !part.bytes().all(|b| b.is_ascii_digit()))
        };
        let is_right = parts.next().is_none() && text.len() <= 64 && before.iter().all(is_part);
        is_right.then_some(Version { numbers, before })
    }

    /// One that comes before a finished version. It only counts if somebody names it.
    pub fn is_early(&self) -> bool {
        !self.before.is_empty()
    }

    /// Versions of one line replace each other, others are different libraries: 1.x and 2.x, and also 0.3.x and 0.4.x.
    pub fn line(&self) -> [u32; 3] {
        match self.numbers {
            [0, 0, last] => [0, 0, last],
            [0, middle, _] => [0, middle, 0],
            [first, ..] => [first, 0, 0],
        }
    }
}

/// Digits without a zero in front.
fn is_number(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) && (text == "0" || !text.starts_with('0'))
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let [first, middle, last] = self.numbers;
        write!(f, "{first}.{middle}.{last}")?;
        if self.is_early() { write!(f, "-{}", self.before.join(".")) } else { Ok(()) }
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Version) -> Ordering {
        // A number can have more digits than fit into any type.
        let part = |a: &String, b: &String| match (is_number(a), is_number(b)) {
            (true, true) => a.len().cmp(&b.len()).then_with(|| a.cmp(b)),
            (a_number, b_number) => b_number.cmp(&a_number).then_with(|| a.cmp(b)),
        };
        let parts = || {
            let first = self.before.iter().zip(&other.before).map(|(a, b)| part(a, b)).find(|order| order.is_ne());
            first.unwrap_or_else(|| self.before.len().cmp(&other.before.len()))
        };
        let early = || other.is_early().cmp(&self.is_early());
        self.numbers.cmp(&other.numbers).then_with(early).then_with(parts)
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Version) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Where a library comes from: `example.com/ada/colors`.
#[derive(Debug, Clone)]
pub struct Address {
    /// The host in small letters, and then the path.
    name: String,
    /// `ssh://git@example.com/ada/colors`, for one that isn't public. `git` is the user there.
    pub ssh_user: Option<String>,
}

impl PartialEq for Address {
    fn eq(&self, other: &Address) -> bool {
        self.url() == other.url()
    }
}

/// The longest address.
const MAX_ADDRESS: usize = 200;

impl Address {
    /// Reads what `git = ".."` says. Only a few signs are possible, so nothing here can be an option or another way to
    /// get files for git.
    pub fn parse(text: &str) -> Result<Address, String> {
        let wrong = |why: &str| Err(format!("{why}, write it as `example.com/ada/colors`"));
        let (ssh_user, rest) = match text.strip_prefix("ssh://") {
            Some(rest) => match rest.split_once('@') {
                Some((user, rest)) => (Some(user.to_string()), rest),
                None => return Err("an address with `ssh://` needs a user: `ssh://git@example.com/ada/colors`".to_string()),
            },
            None => (None, text),
        };
        if text.contains("://") && ssh_user.is_none() {
            return wrong("an address has nothing in front of the host");
        }
        if rest.contains('@') {
            return wrong("an address can't have a user or a password");
        }
        if text.len() > MAX_ADDRESS {
            return wrong("this address is too long");
        }
        let is_plain = |part: &str| part.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.~".contains(&b));
        let is_part = |part: &str| !part.is_empty() && is_plain(part) && !part.starts_with(['-', '.']);
        if ssh_user.as_ref().is_some_and(|user| !is_part(user)) {
            return wrong("the user in this address can't be right");
        }
        let Some((host, path)) = rest.split_once('/') else {
            return wrong("this address has no path");
        };
        let (host, port) = host.split_once(':').map_or((host, None), |(host, port)| (host, Some(port)));
        if port.is_some_and(|port| !is_number(port) || port.parse::<u16>().is_err()) {
            return wrong("the port in this address can't be right");
        }
        let host = host.to_ascii_lowercase();
        // `127.0.0.1`, `0x7f000001` and `localhost` are the own computer, or one in its network. Other names can lead there
        // too, so this is only against mistakes.
        let is_label = |label: &str| !label.is_empty() && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') && !label.starts_with('-');
        let ends_well = host.rsplit_once('.').is_some_and(|(_, last)| last.starts_with(|c: char| c.is_ascii_lowercase()));
        if !host.split('.').all(is_label) || !ends_well {
            return wrong("the host in this address can't be right");
        }
        if !path.split('/').all(is_part) {
            return wrong("the path in this address can't be right");
        }
        if path.ends_with(".git") {
            return wrong("an address doesn't end with `.git`");
        }
        let port = port.map_or(String::new(), |port| format!(":{port}"));
        Ok(Address { name: format!("{host}{port}/{path}"), ssh_user })
    }

    /// Reads what somebody gives to `kraken add`: also `https://example.com/ada/colors.git` and
    /// `git@example.com:ada/colors.git`, as servers show it.
    pub fn typed(text: &str) -> Result<Address, String> {
        let text = text.strip_suffix('/').unwrap_or(text);
        let text = text.strip_suffix(".git").unwrap_or(text);
        if let Some(rest) = text.strip_prefix("https://") {
            return Address::parse(rest);
        }
        if let Some((user, rest)) = text.split_once('@').filter(|_| !text.contains("://"))
            && let Some((host, path)) = rest.split_once(':')
        {
            return Address::parse(&format!("ssh://{user}@{host}/{path}"));
        }
        Address::parse(text)
    }

    /// The same for all ways to write it. On github.com, capitals don't count.
    pub fn key(&self) -> String {
        if self.name.starts_with("github.com/") { self.name.to_ascii_lowercase() } else { self.name.clone() }
    }

    /// What git gets.
    pub fn url(&self) -> String {
        match &self.ssh_user {
            Some(user) => format!("ssh://{user}@{}", self.name),
            None => format!("https://{}", self.name),
        }
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match &self.ssh_user {
            Some(_) => f.write_str(&self.url()),
            None => f.write_str(&self.name),
        }
    }
}

/// A library in one version, by `Address::key`.
pub type Release = (String, Version);

/// Everything that a program gets.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Chosen {
    /// The version for each library and line of versions, such as 1.x.
    best: BTreeMap<(String, [u32; 3]), Version>,
    /// Everything that somebody asks for, with what it needs itself. The versions that aren't the best are read too,
    /// because only then the order doesn't matter.
    pub read: BTreeMap<Release, Vec<Release>>,
    /// The ones that become part of the program.
    pub built: BTreeSet<Release>,
}

impl Chosen {
    /// The version that somebody gets who asks for this one.
    pub fn instead_of(&self, (library, version): &Release) -> Option<Release> {
        let best = self.best.get(&(library.clone(), version.line()))?;
        Some((library.clone(), best.clone()))
    }
}

/// Finds the lowest versions that are enough for everybody. `needs` reads what a version needs itself. It gets all that
/// are new at once, so it can fetch several at a time.
pub fn choose<E>(first: &[Release], mut needs: impl FnMut(&[Release]) -> Result<Vec<Vec<Release>>, E>) -> Result<Chosen, E> {
    let mut chosen = Chosen::default();
    let mut new: BTreeSet<Release> = first.iter().cloned().collect();
    while !new.is_empty() {
        let now: Vec<Release> = std::mem::take(&mut new).into_iter().collect();
        for (release, needs) in now.iter().zip(needs(&now)?) {
            chosen.read.insert(release.clone(), needs);
        }
        let asked = now.iter().flat_map(|release| &chosen.read[release]);
        new = asked.filter(|release| !chosen.read.contains_key(release)).cloned().collect();
    }
    for (library, version) in chosen.read.keys() {
        let best = chosen.best.entry((library.clone(), version.line())).or_insert_with(|| version.clone());
        if *best < *version {
            *best = version.clone();
        }
    }
    let mut left: Vec<Release> = first.to_vec();
    while let Some(release) = left.pop().and_then(|asked| chosen.instead_of(&asked)) {
        if chosen.built.insert(release.clone()) {
            left.extend(chosen.read[&release].iter().cloned());
        }
    }
    Ok(chosen)
}

/// Splits `example.com/ada/colors@1.4.0`. What comes after the `@` is only there if it could be a version.
pub fn split(text: &str) -> (&str, Option<&str>) {
    match text.rsplit_once('@') {
        Some((address, version)) if address.contains('/') && !version.contains(['/', ':']) => (address, Some(version)),
        _ => (text, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_somebody_types() {
        let read = |text: &str| {
            let (address, version) = split(text);
            let address = Address::typed(address).map_or_else(|why| why, |address| address.to_string());
            format!("{address} {}", version.unwrap_or("-"))
        };
        for (text, expected) in [
            ("github.com/ada/colors", "github.com/ada/colors -"),
            ("GitHub.com/ada/colors@1.4.0", "github.com/ada/colors 1.4.0"),
            ("https://github.com/ada/colors.git", "github.com/ada/colors -"),
            ("https://github.com/ada/colors/@1.4.0", "github.com/ada/colors 1.4.0"),
            ("git@github.com:ada/colors.git", "ssh://git@github.com/ada/colors -"),
            ("git@github.com:ada/colors.git@1.4.0", "ssh://git@github.com/ada/colors 1.4.0"),
            ("ssh://git@example.com:22/ada/colors", "ssh://git@example.com:22/ada/colors -"),
            ("github.com/ada/colors@latest", "github.com/ada/colors latest"),
        ] {
            assert_eq!(read(text), expected, "{text}");
        }
        for text in ["http://github.com/a", "https://ada:x@github.com/a", "ext::sh -c x/a", "git@-x:a", "-x@a.com:b", "file:///a", "colors", "https://https://a.com/b"] {
            assert!(Address::typed(split(text).0).is_err(), "{text}");
        }
    }

    fn version(text: &str) -> Version {
        Version::parse(text).expect(text)
    }

    #[test]
    fn versions() {
        // The order of semver.org, from the lowest to the highest.
        let order = "0.0.3 0.0.4 0.3.9 0.4.0 1.0.0-1 1.0.0-9 1.0.0-10 1.0.0-99999999999999999999999 1.0.0-100000000000000000000000 \
            1.0.0--1 1.0.0-alpha 1.0.0-alpha.1 1.0.0-alpha.beta 1.0.0-beta 1.0.0-beta.2 1.0.0-beta.11 1.0.0-rc.1 1.0.0 1.0.1 1.2.0 \
            1.10.0 2.0.0-a 2.0.0 999999999.0.0";
        let order: Vec<Version> = order.split_whitespace().map(version).collect();
        for (i, a) in order.iter().enumerate() {
            for (j, b) in order.iter().enumerate() {
                assert_eq!(a.cmp(b), i.cmp(&j), "{a} {b}");
            }
            assert_eq!(version(&a.to_string()), *a);
        }
        for wrong in [
            "", "1", "1.4", "1.4.0.0", "v1.4.0", "01.4.0", "1.04.0", "1.4.00", "1.4.0+build", "1.4.0-", "1.4.0-01", "1.4.0-a..b",
            "1.4.0-a_b", "1.4.0-é", " 1.4.0", "1.4.0 ", "1.4.0\n", "+1.4.0", "-1.4.0", "1.-4.0", "1.4.x", "1..0", "9999999999.0.0",
            "99999999999999999999.0.0", "１.4.0", "1.4.0-a\u{1b}",
        ] {
            assert_eq!(Version::parse(wrong), None, "{wrong}");
        }
        assert_eq!(Version::parse(&format!("1.0.0-{}", "a".repeat(100))), None);
        for (a, b, same) in [("1.0.0", "1.9.9", true), ("1.0.0", "2.0.0", false), ("0.3.0", "0.3.8", true), ("0.3.0", "0.4.0", false),
            ("0.0.3", "0.0.4", false), ("0.0.3", "0.3.0", false), ("0.1.0", "1.0.0", false), ("1.0.0-a", "1.5.0", true)] {
            assert_eq!(version(a).line() == version(b).line(), same, "{a} {b}");
        }
    }

    #[test]
    fn addresses() {
        for (text, url) in [
            ("github.com/ada/colors", "https://github.com/ada/colors"),
            ("GitHub.com/Ada/Colors", "https://github.com/Ada/Colors"),
            ("git.example.co/~ada/a_b.c-d", "https://git.example.co/~ada/a_b.c-d"),
            ("example.com:8443/one", "https://example.com:8443/one"),
            ("ssh://git@github.com/ada/colors", "ssh://git@github.com/ada/colors"),
            ("ssh://ada@example.com:2222/colors", "ssh://ada@example.com:2222/colors"),
            ("xn--bcher-kva.example/a", "https://xn--bcher-kva.example/a"),
        ] {
            let address = Address::parse(text).expect(text);
            assert_eq!(address.url(), url);
            assert_eq!(Address::parse(&address.to_string()).expect(text).url(), url);
        }
        for wrong in [
            "", "colors", "github.com", "github.com/", "/tmp/colors", "../colors", "./colors", "~/colors", "github.com//colors", "github.com/ada/",
            "https://github.com/ada/colors", "http://github.com/a", "file:///tmp/a", "git://github.com/a", "ext::sh -c touch% x", "ext::a/b.c/d",
            "ssh://github.com/ada/colors", "ssh://-oProxyCommand=x@github.com/a", "ssh://git@-oProxyCommand=x/a", "ssh://a@b@github.com/a",
            "ssh://git:secret@github.com/a", "ada:secret@github.com/a", "git@github.com:ada/colors", "--upload-pack=touch x", "-c.com/a",
            "--upload-pack=touch.com/x", "github.com/--upload-pack=x", "github.com/ada/..", "github.com/ada/.git", "github.com/ada/colors.git",
            "github.com/ada/%2e%2e", "github.com/ada/a b", "github.com/ada/a\"b", "github.com/ada/a'b", "github.com/ada/a\nb", "github.com/ada/a\\b",
            "github.com/ada/a?b", "github.com/ada/a#b", "github.com/ada/a:b", "github.com/ada/é", "gıthub.com/ada/b", "localhost/a", "127.0.0.1/a",
            "127.1/a", "0x7f000001/a", "0x7f.1/a", "[::1]/a", "2130706433/a", "example.com:/a", "example.com:99999/a", "example.com:0x1/a",
            "example.com:-1/a", "example..com/a", ".com/a", "example.com./a", "$HOME.com/a", "github.com/ada/$(x)",
        ] {
            assert!(Address::parse(wrong).is_err(), "{wrong}");
        }
        assert!(Address::parse(&format!("github.com/{}", "a".repeat(300))).is_err());
        let key = |text: &str| Address::parse(text).expect(text).key();
        assert_eq!(key("github.com/Ada/Colors"), key("ssh://git@github.com/ada/colors"));
        assert_ne!(key("gitlab.com/Ada/Colors"), key("gitlab.com/ada/colors"));
    }

    /// `a 1.0.0: b 1.1.0, c 2.0.0` for each version.
    fn chosen(first: &str, all: &str) -> (String, usize) {
        let release = |text: &str| {
            let (name, number) = text.trim().split_once(' ').expect("two words");
            (name.to_string(), version(number))
        };
        let releases = |text: &str| text.split(',').filter(|one| !one.trim().is_empty()).map(release).collect::<Vec<_>>();
        let all: BTreeMap<Release, Vec<Release>> =
            all.lines().filter_map(|line| line.split_once(':')).map(|(one, needs)| (release(one), releases(needs))).collect();
        let needs = |new: &[Release]| Ok::<_, ()>(new.iter().map(|one| all.get(one).cloned().unwrap_or_default()).collect());
        let chosen = choose(&releases(first), needs).expect("no problem");
        let built: Vec<String> = chosen.built.iter().map(|(name, version)| format!("{name} {version}")).collect();
        (built.join(", "), chosen.read.len())
    }

    #[test]
    fn the_lowest_version_that_is_enough() {
        let all = "a 1.0.0: c 1.2.0\nb 1.0.0: c 1.4.0\nc 1.2.0: d 1.0.0\nc 1.4.0:\nd 1.0.0: a 1.0.0\n";
        // `d` is only needed by a version of `c` that nobody gets.
        assert_eq!(chosen("a 1.0.0, b 1.0.0", all), ("a 1.0.0, b 1.0.0, c 1.4.0".to_string(), 5));
        assert_eq!(chosen("a 1.0.0", all), ("a 1.0.0, c 1.2.0, d 1.0.0".to_string(), 3));
        assert_eq!(chosen("a 1.0.0, a 2.0.0, c 0.3.0, c 0.4.1, c 0.4.0", all).0, "a 1.0.0, a 2.0.0, c 0.3.0, c 0.4.1, c 1.2.0, d 1.0.0");
        // They need each other, and one asks for a higher version of the first.
        assert_eq!(chosen("a 1.0.0", "a 1.0.0: b 1.0.0\nb 1.0.0: a 1.1.0\na 1.1.0: b 1.0.0").0, "a 1.1.0, b 1.0.0");
        assert_eq!(chosen("a 1.0.0", "a 1.0.0: b 1.4.0, c 1.0.0\nc 1.0.0: b 1.5.0-beta.1").0, "a 1.0.0, b 1.5.0-beta.1, c 1.0.0");
        assert_eq!(chosen("", ""), (String::new(), 0));
    }
}
