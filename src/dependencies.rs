//! `kraken add`, `kraken remove` and `kraken update`: they change the libraries in `kraken.toml`, and `kraken.lock` with it.
//!
//! Both files are only written when everything else worked, so after an error they are as before.

use std::fs;
use std::path::{Component, Path, PathBuf};

use crate::diagnostics::why_unreadable;
use crate::git;
use crate::libraries::{self, problem};
use crate::lock::{self, Locked};
use crate::manifest::{self, Dependency, From, Manifest, Problem, edit};
use crate::releases::{self, Allowed, Changes, Known};
use crate::store::Store;
use crate::versions::{self, Address, Version};

/// What to print, one line for each.
type Said = Vec<String>;

/// Brings `kraken.lock` in line with `kraken.toml`.
pub fn lock(project: &Manifest, allowed: &Allowed) -> Result<Said, Problem> {
    let lock = releases::new_lock(project, &Known::new(), allowed)?;
    lock.write()?;
    Ok(said(lock.changes))
}

/// Adds a library: `example.com/ada/colors`, `example.com/ada/colors@1.4.0` or `../colors`. `word` is what it is called in
/// this project. Without one, that is its own name, or the one that it has already if only the version is another.
pub fn add(project: &Manifest, typed: &str, word: Option<&str>, allowed: &Allowed) -> Result<Said, Problem> {
    let file = project.root.join(manifest::FILE);
    let wrong = |message: String, help: Option<String>| Problem::Other {
        code: "wrong-library",
        file: file.display().to_string(),
        message,
        help,
    };
    if let Some((why, help)) = word.and_then(manifest::wrong_word) {
        return Err(wrong(why, help));
    }
    let by_name = |word: &str| Some(format!("give it another name here: `kraken add {typed} --as {}`", manifest::possible_word(word)));
    let mut known = Known::new();
    let (name, from, value) = if typed.starts_with(['.', '/']) {
        let folder = from_root(project, Path::new(typed)).ok_or_else(|| wrong(format!("`{typed}` can't be reached from this project"), None))?;
        if folder.as_os_str().is_empty() {
            return Err(wrong(format!("`{typed}` is this project itself"), None));
        }
        let written = folder.to_str().filter(|path| !path.contains(['\'', '\n', '\r'])).ok_or_else(|| wrong(format!("`{typed}` can't be written there"), None))?;
        let library = manifest::load_library(manifest::path_of(&project.root, written), word.unwrap_or(typed))?;
        // Another name would not help here.
        if folder.starts_with(manifest::SOURCES) {
            return Err(wrong(format!("the library `{}` can't be inside of `{}`", word.unwrap_or(&library.word()), manifest::SOURCES), None));
        }
        // A `'` starts a text in which nothing else has a meaning.
        let quote = if written.contains(['"', '\\']) { '\'' } else { '"' };
        (library.word(), From::Folder(library.root), format!("{{ path = {quote}{written}{quote} }}"))
    } else {
        let (address, version) = versions::split(typed);
        let address = Address::typed(address).map_err(|why| {
            let is_folder = Path::new(typed).is_dir();
            wrong(why, is_folder.then(|| format!("for the folder, write `kraken add ./{typed}`")))
        })?;
        let version = version.map(|version| {
            let plain = version.strip_prefix('v').unwrap_or(version);
            let help = "a version has three numbers, such as `1.4.0`. Without `@` and a version, you get the newest one";
            Version::parse(plain).ok_or_else(|| wrong(format!("`{version}` is not a version"), Some(help.to_string())))
        });
        let version = version.transpose()?;
        if let Some(same) = same_library(project, &address, version.as_ref(), word) {
            // It can be written in another way there, such as without `ssh://`.
            let From::Git(address, there) = &same.from else { unreachable!("it comes from git") };
            return match version {
                Some(version) if word.is_none() && version != *there => take_version(project, same, address, version, allowed),
                _ => {
                    let help = format!("for the newest version that fits, run `kraken update {}`. For another one, write it behind an `@`, as in `{address}@1.4.0`", same.name);
                    Err(wrong(format!("this library is there already: `{}` is {address} {there}", same.name), Some(help)))
                }
            };
        }
        let store = Store::open().map_err(|why| problem("library-cache", &file, why))?;
        let version = match version {
            Some(version) => version,
            None => newest(&store, &address, None).map_err(|why| wrong(why, None))?,
        };
        let new = releases::download(&store, &address, &version).map_err(|refused| wrong(releases::why(refused, &address, &version), None))?;
        let shown = PathBuf::from(format!("{address} {version}"));
        let name = releases::name_of(shown, &new.1, word.unwrap_or(&address.to_string()))?;
        known.insert((address.key(), version.clone()), new);
        let value = format!("{{ git = \"{address}\", version = \"{version}\" }}");
        (name, From::Git(address, version), value)
    };

    let word = word.unwrap_or(&name);
    let other_word = || by_name(word);
    if let Some((why, _)) = manifest::wrong_word(word) {
        return Err(wrong(why, other_word()));
    }
    if let Some(there) = project.dependencies.iter().find(|one| one.name.eq_ignore_ascii_case(word)) {
        let is_same = there.name == word && there.from == from;
        let message = if is_same { format!("`{word}` is there already") } else { format!("another library is called `{}` there", there.name) };
        return Err(wrong(message, other_word().filter(|_| !is_same)));
    }
    let is_library = project.entry.is_none();
    if is_library && project.word().eq_ignore_ascii_case(word) {
        return Err(wrong(format!("`{}` is the name of this library itself", project.word()), other_word()));
    }
    let is_taken = |name: &str| name.eq_ignore_ascii_case(word) || !is_library && name.strip_suffix(".kr").is_some_and(|name| name.eq_ignore_ascii_case(word));
    let mut own = fs::read_dir(manifest::here(&project.top)).into_iter().flatten().flatten().map(|entry| entry.file_name());
    if let Some(own) = own.find(|own| own.to_str().is_some_and(is_taken)) {
        let own = project.top.join(own);
        return Err(wrong(format!("the name `{word}` is taken by `{}`", own.display()), other_word()));
    }
    let new = Dependency { name: word.to_string(), from, span: Default::default() };
    let mut wanted: Vec<Dependency> = project.dependencies.clone();
    wanted.push(new);
    let by_hand = format!("add this line by hand, and then run `kraken add`: `{word} = {value}`");
    let mut said = change(project, &wanted, |text| edit::add(text, word, &value), &by_hand, &known, allowed)?;
    said.push(format!("`import \"{word}\"` leads to it"));
    Ok(said)
}

/// Gives a library that is there already another version, also one that can break the program.
fn take_version(project: &Manifest, library: &Dependency, address: &Address, version: Version, allowed: &Allowed) -> Result<Said, Problem> {
    let word = &library.name;
    let mut wanted = project.dependencies.clone();
    for one in wanted.iter_mut().filter(|one| one.name == *word) {
        one.from = From::Git(address.clone(), version.clone());
    }
    let edit = |text: &str| edit::set_version(text, word, &version.to_string());
    change(project, &wanted, edit, "change the version by hand, and then run `kraken add`", &Known::new(), allowed)
}

/// Removes libraries by the words for them.
pub fn remove(project: &Manifest, words: &[String], allowed: &Allowed) -> Result<Said, Problem> {
    for word in words {
        find(project, word)?;
    }
    let (gone, wanted): (Vec<_>, Vec<_>) = project.dependencies.iter().cloned().partition(|one| words.contains(&one.name));
    let edit = |text: &str| words.iter().try_fold(text.to_string(), |text, word| edit::remove(&text, word));
    let mut said = change(project, &wanted, edit, "remove the line by hand, and then run `kraken add`", &Known::new(), allowed)?;
    // A folder isn't in the lock, and a library that another one still needs stays there.
    let is_said = |one: &Dependency| match &one.from {
        From::Git(address, _) => said.iter().any(|line| line.starts_with(&format!("removed {} ", address.key()))),
        From::Folder(_) => false,
    };
    let more: Vec<String> = gone.iter().filter(|one| !is_said(one)).map(|one| format!("removed {}", one.name)).collect();
    said.splice(0..0, more);
    Ok(said)
}

/// Raises libraries to the newest version of their line, such as 1.x.
pub fn update(project: &Manifest, words: &[String], allowed: &Allowed) -> Result<Said, Problem> {
    let file = project.root.join(manifest::FILE);
    let store = Store::open().map_err(|why| problem("library-cache", &file, why))?;
    let mut wanted = project.dependencies.clone();
    let mut raised: Vec<(&String, Version)> = Vec::new();
    let mut said = Said::new();
    for word in words {
        let From::Git(address, now) = &find(project, word)?.from else {
            return Err(problem("wrong-library", &file, format!("`{word}` is a folder, so there are no other versions")));
        };
        let newest = newest(&store, address, Some(now)).map_err(|why| problem("library-download", &file, why))?;
        if newest <= *now {
            said.push(format!("{word} {now} is the newest version"));
            continue;
        }
        for one in wanted.iter_mut().filter(|one| one.name == *word) {
            one.from = From::Git(address.clone(), newest.clone());
        }
        raised.push((word, newest));
    }
    let edit = |text: &str| raised.iter().try_fold(text.to_string(), |text, (word, version)| edit::set_version(&text, word, &version.to_string()));
    said.extend(change(project, &wanted, edit, "change the version by hand, and then run `kraken add`", &Known::new(), allowed)?);
    Ok(said)
}

/// Says which libraries have newer versions. This changes nothing.
pub fn news(project: &Manifest) -> Result<Said, Problem> {
    let file = project.root.join(manifest::FILE);
    let store = Store::open().map_err(|why| problem("library-cache", &file, why))?;
    // Without a lock, only the libraries in `kraken.toml` are known.
    let path = project.root.join(lock::FILE);
    let locked = match fs::read_to_string(&path) {
        Ok(text) => lock::read(&text).map_err(|mistake| manifest::in_file(project.root.clone(), path.clone(), &text, vec![*mistake]))?,
        Err(_) => Vec::new(),
    };
    let mut all: Vec<(Option<&str>, Address, Version)> = Vec::new();
    for one in &project.dependencies {
        if let From::Git(address, version) = &one.from {
            all.push((Some(&one.name), address.clone(), version.clone()));
        }
    }
    let is_direct = |locked: &Locked| all.iter().any(|(_, address, version)| address.key() == locked.address.key() && version.line() == locked.version.line());
    let behind: Vec<_> = locked.into_iter().filter(|locked| locked.is_built() && !is_direct(locked)).collect();
    all.extend(behind.into_iter().map(|locked| (None, locked.address, locked.version)));
    let found = releases::at_once(&all, |(_, address, _)| {
        let new = store.new_folder().map_err(|err| git::Problem::Other(why_unreadable(&err)))?;
        git::versions(address, &new.0)
    });
    let mut said = Said::new();
    for ((word, address, now), versions) in all.iter().zip(found) {
        let versions = versions.map_err(|why| problem("library-download", &file, releases::why(why, address, now)))?;
        let newest = |is_line: bool| versions.iter().rfind(|one| *one > now && is_for(one, Some(now)) && (one.line() == now.line()) == is_line);
        let name = word.map_or(address.to_string(), str::to_string);
        if let Some(new) = newest(true) {
            let how = word.map_or(format!("kraken add {address}@{new}"), |word| format!("kraken update {word}"));
            said.push(format!("{name} {now}: {new} is there. `{how}` takes it"));
        }
        // Another line can break the program, so nothing takes it by itself. Behind another library, nobody can take it.
        let is_there = |new: &Version| all.iter().any(|(_, other, version)| other.key() == address.key() && version.line() == new.line());
        if let Some(new) = newest(false).filter(|new| word.is_some() && !is_there(new)) {
            said.push(format!("{name} {now}: {new} is there, with changes that can break this program. `kraken add {address}@{new}` takes it"));
        }
    }
    if said.is_empty() {
        said.push("every library has its newest version".to_string());
    }
    Ok(said)
}

/// Changes both files, or none.
fn change(
    project: &Manifest,
    wanted: &[Dependency],
    edit: impl Fn(&str) -> Option<String>,
    by_hand: &str,
    known: &Known,
    allowed: &Allowed,
) -> Result<Said, Problem> {
    let file = project.root.join(manifest::FILE);
    let failed = |message: String, help: Option<&str>| Problem::Other {
        code: "library-manifest",
        file: file.display().to_string(),
        message,
        help: help.map(str::to_string),
    };
    let read = || fs::read_to_string(&file).map_err(|err| failed(format!("could not read `{}`: {}", file.display(), why_unreadable(&err)), None));
    let is_the_same = |found: &[Dependency], wanted: &[Dependency]| {
        let same = |a: &Dependency, b: &Dependency| a.name == b.name && a.from == b.from;
        found.len() == wanted.len() && wanted.iter().all(|one| found.iter().any(|found| same(one, found)))
    };
    let changed = || failed(format!("`{}` was changed in the meantime", file.display()), Some("run the command again"));
    let before = read()?;
    // The new text is read like every other one, and it has to say exactly what was wanted.
    let text = edit(&before);
    let new = text.as_ref().map(|text| manifest::load_text(project.root.clone(), text));
    let new = match (text, new) {
        (Some(text), Some(Ok(new))) if is_the_same(&new.dependencies, wanted) => Ok((new, text)),
        (_, new) => Err(new.and_then(Result::err)),
    };
    let (new, text) = new.map_err(|why| {
        let is_changed = manifest::load_text(project.root.clone(), &before).is_ok_and(|now| !is_the_same(&now.dependencies, &project.dependencies));
        let by_hand = || failed(format!("`[dependencies]` in `{}` is written in a way that this command can't change", file.display()), Some(by_hand));
        if is_changed { changed() } else { why.and_then(|why| why.without_a_place(&file)).unwrap_or_else(by_hand) }
    })?;
    // A mistake in such a library is said when somebody builds the program.
    if let Ok(mut with_c) = libraries::folders_with_c(&new) {
        let before = libraries::folders_with_c(project).unwrap_or_default();
        with_c.retain(|folder, _| !before.contains_key(folder));
        allowed.accept_c(&with_c.into_values().collect::<Vec<_>>(), &file)?;
    }
    let lock = releases::new_lock(&new, known, allowed)?;
    // A download can take a while.
    if read()? != before {
        return Err(changed());
    }
    let write = |text: &str| {
        let written = releases::replace(&file, text);
        written.map_err(|err| failed(format!("could not write `{}`: {}", file.display(), why_unreadable(&err)), None))
    };
    if text != before {
        write(&text)?;
    }
    if let Err(problem) = lock.write() {
        write(&before)?;
        return Err(problem);
    }
    Ok(said(lock.changes))
}

fn said(changes: Changes) -> Said {
    let all = [("added ", changes.added), ("changed ", changes.other), ("removed ", changes.removed), ("", changes.missing)];
    all.into_iter().flat_map(|(what, names)| names.into_iter().map(move |name| format!("{what}{name}"))).collect()
}

fn find<'a>(project: &'a Manifest, word: &str) -> Result<&'a Dependency, Problem> {
    project.dependencies.iter().find(|one| one.name == word).ok_or_else(|| {
        let names: Vec<String> = project.dependencies.iter().map(|one| format!("`{}`", one.name)).collect();
        let help = if names.is_empty() { "this project has no libraries".to_string() } else { format!("there are {}", names.join(", ")) };
        let file = project.root.join(manifest::FILE).display().to_string();
        Problem::Other { code: "wrong-library", message: format!("no library is called `{word}` in `{file}`"), file, help: Some(help) }
    })
}

/// The library that is there already. With another name, one in another line of versions is another library, so a program can
/// have both.
fn same_library<'a>(project: &'a Manifest, address: &Address, version: Option<&Version>, word: Option<&str>) -> Option<&'a Dependency> {
    let all = project.dependencies.iter().filter_map(|one| match &one.from {
        From::Git(there, now) if there.key() == address.key() => Some((one, now)),
        _ => None,
    });
    let all: Vec<_> = all.collect();
    let same_line = all.iter().find(|(_, now)| version.is_none_or(|version| version.line() == now.line()));
    same_line.or(all.first().filter(|_| all.len() == 1 && word.is_none())).map(|(one, _)| *one)
}

/// Early versions such as 1.0.0-beta.2 are only for somebody who already has an early 1.0.0.
fn is_for(version: &Version, now: Option<&Version>) -> bool {
    !version.is_early() || now.is_some_and(|now| now.is_early() && now.numbers == version.numbers)
}

/// The newest finished version, or the newest in the line of the version that is used now.
fn newest(store: &Store, address: &Address, now: Option<&Version>) -> Result<Version, String> {
    let new = store.new_folder().map_err(|err| why_unreadable(&err))?;
    let versions = git::versions(address, &new.0).map_err(|why| match why {
        git::Problem::NoTag => format!("{address} has no versions"),
        git::Problem::Other(why) => why,
    })?;
    let fits = |one: &&Version| is_for(one, now) && now.is_none_or(|now| now.line() == one.line());
    if let Some(newest) = versions.iter().rfind(fits) {
        return Ok(newest.clone());
    }
    match (now, versions.last()) {
        (Some(now), _) => Ok(now.clone()),
        (None, Some(early)) => Err(format!("{address} has no finished version yet. For {early}, write `{address}@{early}`")),
        (None, None) => Err(format!("{address} has no versions. A version is a tag such as `v1.4.0`")),
    }
}

/// The path from the folder of the project to one that was written from the current folder.
fn from_root(project: &Manifest, path: &Path) -> Option<PathBuf> {
    let folder = manifest::here(path).canonicalize().ok()?;
    let root = manifest::here(&project.root).canonicalize().ok()?;
    let same = root.components().zip(folder.components()).take_while(|(a, b)| a == b).count();
    let up = root.components().skip(same).map(|_| Component::ParentDir);
    Some(up.chain(folder.components().skip(same)).collect())
}
