//! Libraries from git: compares them with `kraken.lock`, and downloads what isn't on this computer yet.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use crate::diagnostics::why_unreadable;
use crate::git::{self, Entry, Fetched, Kind, Problem as Refused};
use crate::libraries::{self, Library, MAX_BYTES, SHOWN, Texts, Which, problem};
use crate::lock::{self, Content, Locked};
use crate::manifest::{self, Dependency, From, Manifest, Problem, SOURCES, in_file};
use crate::modules;
use crate::names;
use crate::reach::{self, Part};
use crate::span::Span;
use crate::store::{self, Files, Store};
use crate::versions::{self, Address, Chosen, Release, Version};

/// A library from git that the project or one of its folders asks for.
pub struct Asked {
    /// The word of the project that leads there.
    pub first: String,
    pub address: Address,
    pub version: Version,
}

pub struct Found {
    pub chosen: Chosen,
    pub built: Vec<Built>,
}

/// One that is part of the program.
pub struct Built {
    pub release: Release,
    pub manifest: Manifest,
    pub texts: Texts,
    /// What it can reach, as `kraken.lock` says. None while that is still being found out.
    pub uses: Option<Vec<reach::Kind>>,
}

/// At most this many versions, with the ones that are only read.
const MAX_VERSIONS: usize = 500;
/// Downloads at the same time.
const AT_ONCE: usize = 8;

/// Only commands that build or check may use the network. The editor and `kraken doctor` never do.
static CAN_DOWNLOAD: AtomicBool = AtomicBool::new(false);

pub fn allow_downloads() {
    CAN_DOWNLOAD.store(true, Ordering::Relaxed);
}

/// The libraries from git that belong to a project, exactly as its `kraken.lock` says. This never changes that file.
pub fn locked(project: &Manifest, asked: &[Asked]) -> Result<Found, (String, Problem)> {
    let mut first: HashMap<Release, String> = HashMap::new();
    for one in asked {
        first.entry((one.address.key(), one.version.clone())).or_insert_with(|| one.first.clone());
    }
    let any = asked.first().map(|one| one.first.clone()).unwrap_or_default();
    let path = project.root.join(lock::FILE);
    let shown = path.display().to_string();
    let stop = |message: String| {
        let help = Some("run `kraken add`, which brings it in line with `kraken.toml`".to_string());
        Problem::Other { code: "wrong-lock", file: shown.clone(), message, help }
    };
    let text = fs::read_to_string(&path).map_err(|err| {
        let message = match err.kind() {
            io::ErrorKind::NotFound => format!("there is no `{shown}`, which says what each library has to be"),
            _ => format!("could not read `{shown}`: {}", why_unreadable(&err)),
        };
        (any.clone(), stop(message))
    })?;
    let all = lock::read(&text).map_err(|mistake| (any.clone(), in_file(project.root.clone(), path.clone(), &text, vec![*mistake])))?;
    let by_release: BTreeMap<Release, &Locked> = all.iter().map(|locked| (locked.release(), locked)).collect();
    let store = Store::open().map_err(|why| (any.clone(), problem("library-cache", &path, why)))?;

    let mut addresses = Addresses::new(project, asked);
    let mut files: HashMap<Release, Files> = HashMap::new();
    let start: Vec<Release> = asked.iter().map(|one| (one.address.key(), one.version.clone())).collect();
    let chosen = versions::choose(&start, |new| {
        let mut wanted = Vec::new();
        for release in new {
            let word = first.get(release).unwrap_or(&any).clone();
            let Some(locked) = by_release.get(release) else {
                return Err((word, stop(format!("`{shown}` doesn't have {} {}", release.0, release.1))));
            };
            // Nobody is asked for a library except the places in a `kraken.toml`.
            if !addresses.all.contains(&locked.address) {
                return Err((word, stop(format!("`{shown}` has another address for {}", release.0))));
            }
            wanted.push((word, *locked));
        }
        if files.len() + new.len() > MAX_VERSIONS {
            return Err((any.clone(), stop(format!("this program needs more than {MAX_VERSIONS} versions of libraries"))));
        }
        let got = at_once(&wanted, |(_, locked)| if locked.is_missing { Ok(None) } else { get(&store, locked, locked.is_built()).map(Some) });
        let mut all_needs = Vec::new();
        for ((release, (word, locked)), got) in new.iter().zip(&wanted).zip(got) {
            let got = got.map_err(|refused| (word.clone(), problem("library-download", &path, why(refused, &locked.address, &locked.version))))?;
            let Some(got) = got else {
                all_needs.push(Vec::new());
                continue;
            };
            let folder = locked.content.as_ref().map(|content| store.folder_of(&content.checksum)).unwrap_or_default();
            let (_, needs) = needs_of(folder, &got, word).map_err(|problem| (word.clone(), problem))?;
            files.insert(release.clone(), got);
            all_needs.push(addresses.add(&needs));
            for need in all_needs.iter().flatten() {
                first.entry(need.clone()).or_insert_with(|| word.clone());
            }
        }
        Ok(all_needs)
    })?;

    // A lock that says something else than what follows from the needs was changed by hand, or `kraken.toml` was.
    let wrong = |release: &Release, why: String| Err((first.get(release).unwrap_or(&any).clone(), stop(why)));
    if let Some(why) = addresses.two_spellings() {
        return Err((any.clone(), problem("library-address", &path, why)));
    }
    for (release, locked) in &by_release {
        let (name, version) = release;
        if !chosen.read.contains_key(release) {
            return wrong(release, format!("nothing needs {name} {version}, which is in `{shown}`"));
        }
        if locked.is_built() != chosen.built.contains(release) {
            let what = if locked.is_built() { "is not used" } else { "is used" };
            return wrong(release, format!("{name} {version} {what} in this program, but `{shown}` says something else"));
        }
        if addresses.of(name).is_some_and(|address| *address != locked.address) {
            return wrong(release, format!("`{shown}` has another address for {name}"));
        }
        if locked.is_built() && locked.is_missing {
            return wrong(release, no_tag_for(&locked.address, version, &chosen, asked));
        }
    }
    let mut built = Vec::new();
    for release in &chosen.built {
        let locked = by_release[release];
        let (Some(files), Some(content)) = (files.get(release), &locked.content) else { continue };
        let word = first.get(release).unwrap_or(&any).clone();
        let name = format!("{} {}", release.0, release.1);
        let (manifest, texts) = open(store.folder_of(&content.checksum), files, &word, &name).map_err(|problem| (word, problem))?;
        built.push(Built { release: release.clone(), manifest, texts, uses: locked.uses.clone() });
    }
    Ok(Found { chosen, built })
}

/// What is new in a `kraken.lock`.
#[derive(Default)]
pub struct Changes {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    /// `example.com/ada/colors from 1.4.0 to 1.5.0`.
    pub other: Vec<String>,
    /// What to say about versions that are only read, and whose tag is gone.
    pub missing: Vec<String>,
}

/// What somebody accepts for all libraries with `--allow`.
pub struct Allowed {
    pub kinds: Vec<reach::Kind>,
    /// What was typed, such as `kraken update colors`.
    pub command: String,
    /// Asks whoever sits at the terminal. None if nobody does.
    pub ask: Option<fn(&str) -> bool>,
}

/// A library with C code that wasn't in the program yet.
pub struct WithC {
    /// The word for it.
    pub name: String,
    /// The library that needs it, if the project doesn't name it itself.
    pub by: Option<String>,
    /// Its version, if an older one without C code was there before.
    pub update: Option<Version>,
}

impl WithC {
    /// `colors contains C code`.
    fn shown(&self) -> String {
        match self {
            WithC { name, update: Some(version), .. } => format!("{name} {version} now contains C code"),
            WithC { name, by: Some(by), .. } => format!("{by} needs {name}, which contains C code"),
            WithC { name, .. } => format!("{name} contains C code"),
        }
    }
}

impl Allowed {
    /// C code can do everything, and Kraken can't see what. So somebody has to say yes before it gets into a program.
    pub fn accept_c(&self, libraries: &[WithC], file: &Path) -> Result<(), Problem> {
        let (what, it) = match libraries {
            [] => return Ok(()),
            _ if self.kinds.contains(&reach::Kind::C) => return Ok(()),
            [one] => (one.shown(), "it"),
            _ => (libraries.iter().map(WithC::shown).collect::<Vec<_>>().join(".\n"), "them"),
        };
        let verb = if libraries.iter().all(|one| one.update.is_some()) { "Update" } else { "Add" };
        let refused = |message: String, help: String| Problem::Other { code: "library-with-c", file: file.display().to_string(), message, help: Some(help) };
        match self.ask {
            Some(ask) if ask(&format!("{what}. Kraken can't check it. {verb} {it} anyway?")) => Ok(()),
            Some(_) => Err(refused("nothing was changed".to_string(), format!("to do it without the question: `{} --allow c`", self.command))),
            None => Err(refused(format!("{what}, and Kraken can't check it"), format!("nothing was changed. To accept it: `{} --allow c`", self.command))),
        }
    }
}

/// A `kraken.lock` that isn't written yet.
pub struct NewLock {
    pub changes: Changes,
    path: PathBuf,
    /// None if it stays as it is.
    text: Option<String>,
}

impl NewLock {
    pub fn write(&self) -> Result<(), Problem> {
        let Some(text) = &self.text else { return Ok(()) };
        replace(&self.path, text).map_err(|err| {
            let message = format!("could not write `{}`: {}", self.path.display(), why_unreadable(&err));
            problem("library-download", &self.path, message)
        })
    }
}

/// What was just downloaded.
pub type Known = HashMap<Release, (Content, Files)>;

/// The `kraken.lock` for this `kraken.toml`. A version that is in there already stays the same code.
pub fn new_lock(project: &Manifest, known: &Known, allowed: &Allowed) -> Result<NewLock, Problem> {
    let path = project.root.join(lock::FILE);
    let failed = |why: String| problem("library-download", &path, why);
    let asked = libraries::asked_from_git(project).map_err(|(_, problem)| problem)?;
    let before = match fs::read_to_string(&path) {
        Ok(text) => Some(text),
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(err) => return Err(failed(format!("could not read `{}`: {}", path.display(), why_unreadable(&err)))),
    };
    let old = before.as_ref().map_or(Ok(Vec::new()), |text| {
        lock::read(text).map_err(|mistake| in_file(project.root.clone(), path.clone(), text, vec![*mistake]))
    })?;
    if asked.is_empty() && old.is_empty() {
        return Ok(NewLock { changes: Changes::default(), path, text: None });
    }
    let store = Store::open().map_err(|why| problem("library-cache", &path, why))?;
    let mut addresses = Addresses::new(project, &asked);
    let mut got: BTreeMap<Release, (Option<Content>, Option<Files>)> = BTreeMap::new();
    let start: Vec<Release> = asked.iter().map(|one| (one.address.key(), one.version.clone())).collect();
    let chosen = versions::choose(&start, |new| {
        if got.len() + new.len() > MAX_VERSIONS {
            return Err(failed(format!("this program needs more than {MAX_VERSIONS} versions of libraries")));
        }
        if let Some(why) = addresses.two_spellings() {
            return Err(problem("library-address", &path, why));
        }
        let wanted: Vec<(&Release, Option<&Address>, Option<&Locked>)> = new
            .iter()
            .map(|release| (release, addresses.of(&release.0), old.iter().find(|locked| locked.release() == *release)))
            .collect();
        let found = at_once(&wanted, |(release, address, old)| match (address, known.get(release)) {
            (_, Some((content, files))) if old.is_none() => Ok((Some(content.clone()), Some(files.clone()))),
            (Some(address), _) => get_or_add(&store, address, &release.1, *old),
            (None, _) => Ok((None, None)),
        });
        let mut all_needs = Vec::new();
        for (release, found) in new.iter().zip(found) {
            let (content, files) = found.map_err(failed)?;
            let needs = match &files {
                Some(files) => needs_of(PathBuf::from(format!("{} {}", release.0, release.1)), files, &release.0)?.1,
                None => Vec::new(),
            };
            all_needs.push(addresses.add(&needs));
            got.insert(release.clone(), (content, files));
        }
        Ok(all_needs)
    })?;
    if let Some(why) = addresses.two_spellings() {
        return Err(problem("library-address", &path, why));
    }

    let mut changes = Changes::default();
    // The version that is there in place of this one, if it is another.
    let other = |(library, version): &Release| {
        let mut same = old.iter().filter(|old| old.is_built() && old.address.key() == *library && old.version.line() == version.line());
        same.next().map(|old| old.release()).filter(|old| !chosen.built.contains(old))
    };
    let mut built = Vec::new();
    for (release, (_, files)) in &got {
        let name = format!("{} {}", release.0, release.1);
        let is_built = chosen.built.contains(release);
        match files {
            // Everything that a build would refuse is said now.
            Some(files) if is_built => {
                let (manifest, texts) = open(PathBuf::from(&name), files, &release.0, &name)?;
                built.push(Built { release: release.clone(), manifest, texts, uses: None });
            }
            None if is_built => {
                let Some(address) = addresses.of(&release.0) else { continue };
                return Err(failed(no_tag_for(address, &release.1, &chosen, &asked)));
            }
            None => changes.missing.push(format!("{name} has no tag. What it needs doesn't count, so other libraries can be older than with it")),
            Some(_) => {}
        }
    }
    let found = Found { chosen: chosen.clone(), built };
    let mut uses = if found.built.is_empty() { HashMap::new() } else { uses(project, found, &old, allowed)? };
    let mut all = Vec::new();
    for (release, (content, files)) in &got {
        let Some(address) = addresses.of(&release.0) else { continue };
        let uses = uses.remove(release);
        if let Some(uses) = &uses {
            let was_built = old.iter().any(|old| old.is_built() && old.release() == *release);
            let (library, version) = release;
            match (other(release), &uses.new) {
                (Some((_, before)), None) => changes.other.push(format!("{library} from {before} to {version}")),
                (Some((_, before)), Some(new)) => changes.other.push(format!("{library} from {before} to {version}, which can reach {new}")),
                (None, Some(new)) if was_built => changes.other.push(format!("{library} {version}, which can also reach {new}")),
                (None, Some(new)) => changes.added.push(format!("{library} {version}, which can reach {new}")),
                (None, None) if was_built => {}
                (None, None) => changes.added.push(format!("{library} {version}")),
            }
        }
        let (address, version) = (address.clone(), release.1.clone());
        all.push(Locked { address, version, content: content.clone(), is_missing: files.is_none(), uses: uses.map(|uses| uses.kinds) });
    }
    let is_gone = |locked: &&Locked| {
        let (library, version) = locked.release();
        locked.is_built() && chosen.instead_of(&(library, version)).is_none_or(|now| !chosen.built.contains(&now))
    };
    changes.removed = old.iter().filter(is_gone).map(|locked| format!("{} {}", locked.address.key(), locked.version)).collect();
    let text = Some(lock::write(&all)).filter(|text| before.as_ref() != Some(text));
    Ok(NewLock { changes, path, text })
}

/// Writes a file in one step, so it is never there with only a part of the text.
pub fn replace(path: &Path, text: &str) -> io::Result<()> {
    // A link stays one, and leads to the new text.
    let path = fs::canonicalize(path).unwrap_or(path.to_path_buf());
    let new = path.with_extension(format!("new-{}", std::process::id()));
    let written = fs::write(&new, text).and_then(|()| {
        if let Ok(about) = fs::metadata(&path) {
            fs::set_permissions(&new, about.permissions())?;
        }
        fs::rename(&new, &path)
    });
    if written.is_err() {
        let _ = fs::remove_file(&new);
    }
    written
}

/// The files of a version, and what the lock says about it from now on. No files if it has no tag.
fn get_or_add(store: &Store, address: &Address, version: &Version, old: Option<&Locked>) -> Result<(Option<Content>, Option<Files>), String> {
    let known = old.and_then(|old| old.content.clone());
    if let Some(old) = old.filter(|old| old.content.is_some() && !old.is_missing) {
        match get(store, old, true) {
            Ok(files) => return Ok((known, Some(files))),
            Err(Refused::NoTag) => return Ok((known, None)),
            Err(Refused::Other(why)) => return Err(why),
        }
    }
    match download(store, address, version) {
        Ok((new, files)) => match known {
            Some(known) if known.commit != new.commit => Err(moved(address, version, &known.commit, &new.commit)),
            Some(known) if known.checksum != new.checksum => Err(other_content(address, version)),
            _ => Ok((Some(new), Some(files))),
        },
        Err(Refused::NoTag) => Ok((known, None)),
        Err(Refused::Other(why)) => Err(why),
    }
}

/// The addresses that somebody wrote for each library. They can differ in `ssh://`, and in capitals on github.com.
struct Addresses {
    of_project: Vec<Address>,
    all: Vec<Address>,
}

impl Addresses {
    fn new(project: &Manifest, asked: &[Asked]) -> Addresses {
        let from_git = project.dependencies.iter().filter_map(|one| match &one.from {
            From::Git(address, _) => Some(address.clone()),
            From::Folder(_) => None,
        });
        Addresses { of_project: from_git.collect(), all: asked.iter().map(|one| one.address.clone()).collect() }
    }

    /// Adds the ones in the needs of a library, and returns the versions that it asks for.
    fn add(&mut self, needs: &[Dependency]) -> Vec<Release> {
        let from_git = needs.iter().filter_map(|need| match &need.from {
            From::Git(address, version) => Some((address, version)),
            From::Folder(_) => None,
        });
        let releases = from_git.map(|(address, version)| {
            self.all.push(address.clone());
            (address.key(), version.clone())
        });
        releases.collect()
    }

    /// What `kraken.toml` says counts. If that doesn't name the library: https, if anybody asks for that.
    fn of(&self, key: &str) -> Option<&Address> {
        let own = self.of_project.iter().find(|address| address.key() == key);
        let mut same: Vec<&Address> = self.all.iter().filter(|address| address.key() == key).collect();
        same.sort_by_key(|address| (address.ssh_user.is_some(), address.to_string()));
        own.or(same.first().copied())
    }

    /// Except on github.com, nobody knows if `Ada/colors` and `ada/colors` are the same.
    fn two_spellings(&self) -> Option<String> {
        let mut keys: Vec<String> = self.all.iter().map(Address::key).collect();
        keys.sort_by_key(|key| (key.to_ascii_lowercase(), key.clone()));
        keys.dedup();
        let two = keys.windows(2).find(|two| two[0].eq_ignore_ascii_case(&two[1]))?;
        Some(format!("`{}` and `{}` only differ in capitals. Use the same address for both", two[0], two[1]))
    }
}

/// Does something for each of these, a few at a time, and gives the results in their order.
pub fn at_once<T: Sync, R: Send>(all: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let mut found = Vec::new();
    for part in all.chunks(AT_ONCE) {
        if let [one] = part {
            found.push(work(one));
            continue;
        }
        thread::scope(|scope| {
            let threads: Vec<_> = part.iter().map(|one| scope.spawn(|| work(one))).collect();
            found.extend(threads.into_iter().map(|thread| thread.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))));
        });
    }
    found
}

/// The files of a version, from this computer or from its repository. They are always the ones that the lock says. Only
/// its `kraken.toml` counts if it isn't part of the program.
fn get(store: &Store, locked: &Locked, is_built: bool) -> Result<Files, Refused> {
    let Locked { address, version, .. } = locked;
    let Some(content) = &locked.content else {
        return Err(Refused::NoTag);
    };
    // Without a look at the tag, a lock could name any code that is on this computer for another reason.
    if let Some(checksum) = store.remembered(&locked.release(), &content.commit) {
        if checksum != content.checksum {
            return Err(Refused::Other(other_content(address, version)));
        }
        if let Some(files) = store.read(&checksum, Some(manifest::FILE).filter(|_| !is_built)).map_err(Refused::Other)? {
            return Ok(files);
        }
    }
    if !CAN_DOWNLOAD.load(Ordering::Relaxed) {
        return Err(Refused::Other(format!("{address} {version} is not on this computer yet. `kraken build` downloads it")));
    }
    let (found, files) = download(store, address, version)?;
    if found.commit != content.commit {
        return Err(Refused::Other(moved(address, version, &content.commit, &found.commit)));
    }
    if found.checksum != content.checksum {
        return Err(Refused::Other(other_content(address, version)));
    }
    Ok(files)
}

fn no_tag(address: &Address, version: &Version) -> String {
    format!("{address} has no version {version}: there is no tag `v{version}`")
}

/// The message for a version that didn't come.
pub fn why(refused: Refused, address: &Address, version: &Version) -> String {
    match refused {
        Refused::NoTag => no_tag(address, version),
        Refused::Other(why) => why,
    }
}

/// The same with a library that needs it, if the project doesn't name it itself.
fn no_tag_for(address: &Address, version: &Version, chosen: &Chosen, asked: &[Asked]) -> String {
    let release = (address.key(), version.clone());
    let is_own = asked.iter().any(|one| one.address.key() == release.0 && one.version == release.1);
    let mut needs = chosen.read.iter().filter(|(by, needs)| chosen.built.contains(by) && needs.contains(&release));
    match needs.next().filter(|_| !is_own) {
        Some(((name, by), _)) => {
            format!("{address} has no version {version}, which {name} {by} needs: there is no tag `v{version}`")
        }
        None => no_tag(address, version),
    }
}

fn other_content(address: &Address, version: &Version) -> String {
    format!("the files of {address} {version} are not the ones in `{}`. Somebody changed that file, so take it from git again", lock::FILE)
}

/// This is a warning sign, so nothing here says how to go on quickly. Nobody knows which of the two was changed.
pub fn moved(address: &Address, version: &Version, old: &str, new: &str) -> String {
    let (old, new) = (&old[..12], &new[..12]);
    format!(
        "{address} {version} is not the code in `{0}`: the commit there is {old}, but the tag `v{version}` leads to {new}. Either its \
         author moved the tag, which should never happen, or somebody changed `{0}`. Find out which one it was. Only if you know that \
         the new code is right, delete this version in `{0}`",
        lock::FILE
    )
}

/// Downloads a version, checks its files and keeps them on this computer.
pub fn download(store: &Store, address: &Address, version: &Version) -> Result<(Content, Files), Refused> {
    let name = format!("{address} {version}");
    eprintln!("downloading {name}");
    let unwritable = |err: io::Error| format!("could not write {name} to the cache: {}", why_unreadable(&err));
    let new = store.new_folder().map_err(unwritable)?;
    let fetched = git::fetch(address, version, &new.0)?;
    let files = files_of(&fetched, &name)?;
    let (says, _) = needs_of(PathBuf::from(&name), &files, &name).map_err(|problem| problem.message())?;
    if says.as_ref() != Some(version) {
        let says = says.map_or("no version".to_string(), |says| says.to_string());
        return Err(format!("{name} can't be right: its `{}` says {says}", manifest::FILE).into());
    }
    let checksum = store.save(&files).map_err(unwritable)?;
    let content = Content { commit: fetched.commit.clone(), checksum };
    store.remember(&(address.key(), version.clone()), &content).map_err(unwritable)?;
    Ok((content, files))
}

/// A version of a library that somebody else has downloaded.
pub struct Pack<'a> {
    pub address: Address,
    pub version: Version,
    /// What its tag leads to: the commit, or an object with the tag itself.
    pub tag: &'a str,
    pub pack: &'a [u8],
}

/// A library from packs, with all others that it needs.
pub struct Unpacked {
    pub manifest: Manifest,
    pub commit: String,
    /// None if the content of a file that counts is missing.
    pub checksum: Option<String>,
    pub readme: String,
    pub files: Files,
    /// All files of the repository that have no content in the pack.
    pub left_out: Vec<String>,
    /// Every library, and the package itself as the first one.
    pub libraries: Vec<Library>,
    /// The address of each library from git, as somebody wrote it.
    pub addresses: HashMap<String, Address>,
    /// What is missing for the whole program.
    pub needs: Vec<(Address, Version)>,
}

/// Reads a library and everything that it needs from packs, the first of which is the library itself. `folder` has to be
/// new. Nothing uses the network, and nothing stays on this computer.
pub fn from_packs(packs: &[Pack], folder: &Path) -> Result<Unpacked, Problem> {
    let first = &packs[0];
    let wrong = |why: String| problem("library-files", Path::new(&format!("{} {}", first.address, first.version)), why);
    let release = (first.address.key(), first.version.clone());
    let mut addresses = HashMap::from([(release.0.clone(), first.address.clone())]);
    let mut needs = Vec::new();
    let mut known: HashMap<Release, Files> = HashMap::new();
    let mut about = None;
    let chosen = versions::choose(std::slice::from_ref(&release), |new| {
        let mut all_needs = Vec::new();
        for (library, version) in new {
            let Some(at) = packs.iter().position(|pack| pack.address.key() == *library && pack.version == *version) else {
                needs.push((addresses[library].clone(), version.clone()));
                all_needs.push(Vec::new());
                continue;
            };
            let (Pack { tag, pack, .. }, name) = (&packs[at], format!("{library} {version}"));
            let inside = folder.join(at.to_string());
            let fetched = fs::create_dir(&inside).map_err(|err| err.to_string()).and_then(|()| git::unpack(pack, tag, &inside));
            let fetched = fetched.map_err(|why| wrong(format!("could not read {name}: {why}")))?;
            let files = files_of(&fetched, &name).map_err(wrong)?;
            let left_out = fetched.left_out().map_err(|why| wrong(format!("{name} can't be used: {why}")))?;
            if let Some(path) = left_out.iter().find(|path| files.contains_key(*path) && (path.ends_with(".kr") || *path == manifest::FILE)) {
                return Err(wrong(format!("`{path}` of {name} is larger than 1 MB")));
            }
            let root = if at == 0 { PathBuf::new() } else { PathBuf::from(&name) };
            let (says, needs) = needs_of(root, &files, library)?;
            if says.as_ref() != Some(version) {
                let says = says.map_or("no version".to_string(), |says| says.to_string());
                return Err(wrong(format!("the tag is `v{version}`, but `{}` says {says}", manifest::FILE)));
            }
            let needs = needs.into_iter().filter_map(|need| if let From::Git(address, version) = need.from { Some((address, version)) } else { None });
            all_needs.push(needs.map(|(address, version)| {
                let key = address.key();
                addresses.entry(key.clone()).or_insert(address);
                (key, version)
            }).collect());
            if at == 0 {
                let top = fetched.entries(None).map_err(wrong)?;
                let readme = top.iter().find(|entry| entry.path.eq_ignore_ascii_case("README.md") && matches!(entry.kind, Kind::File(length) if length < MAX_BYTES));
                let readme = fetched.read(&Vec::from_iter(readme)).map_err(wrong)?.pop().unwrap_or_default();
                about = Some((fetched.commit.clone(), String::from_utf8_lossy(&readme).into_owned(), left_out));
            }
            known.insert((library.clone(), version.clone()), files);
        }
        Ok(all_needs)
    })?;
    let mut built = Vec::new();
    for release in chosen.built.iter().filter(|release| known.contains_key(release)) {
        let (files, name) = (&known[release], format!("{} {}", release.0, release.1));
        let root = if release.0 == first.address.key() { PathBuf::new() } else { PathBuf::from(&name) };
        let (manifest, texts) = open(root, files, &release.0, &name)?;
        built.push(Built { release: release.clone(), manifest, texts, uses: None });
    }
    let files = known.remove(&release).unwrap_or_default();
    let text = text_of(&files, manifest::FILE).map_err(wrong)?;
    let manifest = manifest::read_from_git(PathBuf::new(), &files, text, &release.0)?;
    // A program that needs nothing else than this one.
    let need = Dependency { name: manifest.word(), from: From::Git(first.address.clone(), first.version.clone()), span: Span::new(0, 0) };
    let program = Manifest { dependencies: vec![need], entry: Some(PathBuf::new()), ..manifest::read_from_git(PathBuf::new(), &files, text, &release.0)? };
    let (_, libraries) = libraries::with(&program, Found { chosen, built }).map_err(|(_, problem)| problem)?;
    let (commit, readme, left_out) = about.unwrap_or_default();
    let checksum = (!left_out.iter().any(|path| files.contains_key(path))).then(|| store::checksum(&files));
    Ok(Unpacked { manifest, commit, checksum, readme, files, left_out, libraries, addresses, needs })
}

/// Whether a file with this name at the top of a library comes with it.
pub fn is_license(name: &str) -> bool {
    let is_plain = name.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b));
    is_plain && ["LICENSE", "COPYING", "NOTICE"].iter().any(|start| name.starts_with(start))
}

/// Takes the files that count from a commit. All names and lengths are checked before a file is read.
fn files_of(fetched: &Fetched, library: &str) -> Result<Files, String> {
    let unusable = |why: String| format!("{library} can't be used: {why}");
    let top = fetched.entries(None).map_err(unusable)?;
    let find = |name: &str| top.iter().find(|entry| entry.path == name);
    let is_wrong = |why: String| Err(unusable(why));
    let toml = match find(manifest::FILE) {
        Some(toml) if matches!(toml.kind, Kind::File(_)) => toml,
        Some(_) => return is_wrong(format!("`{}` is a link, and a library can't have links", manifest::FILE)),
        None => return is_wrong(format!("it has no `{}`", manifest::FILE)),
    };
    match find(SOURCES).map(|sources| sources.kind) {
        Some(Kind::Folder) => {}
        Some(Kind::Link) => return is_wrong(format!("`{SOURCES}` is a link, and a library can't have links")),
        _ => return is_wrong(format!("it has no folder `{SOURCES}`")),
    }
    let below = fetched.entries(Some(SOURCES)).map_err(unusable)?;
    let is_name = |part: &str| !matches!(part, "" | "." | "..") && !part.eq_ignore_ascii_case(".git");
    if let Some(wrong) = below.iter().find(|entry| !entry.path.split('/').all(is_name)) {
        return is_wrong(format!("it has a file with the name `{}`", wrong.path.escape_debug()));
    }
    let start = format!("{SOURCES}/");
    let inside: Vec<Entry> = below.iter().map(|entry| Entry::new(entry.path[start.len()..].to_string(), entry.kind)).collect();
    let code = libraries::check_names(library, SOURCES, &inside, Which::Kraken).map_err(|(path, why)| {
        let path = if path.is_empty() { SOURCES.to_string() } else { format!("{start}{path}") };
        unusable(why.replace(SHOWN, &path.escape_debug().to_string()))
    })?;
    // Which folders have C code is in the `kraken.toml` of this version.
    let text = fetched.read(&[toml]).map_err(unusable)?.remove(0);
    let with_c = c_files_of(fetched, &String::from_utf8_lossy(&text), library).map_err(unusable)?;
    // The license has to stay with the code. Everything else is left out.
    let licenses: Vec<&Entry> = top.iter().filter(|entry| is_license(&entry.path) && matches!(entry.kind, Kind::File(_))).collect();
    if let Some(why) = libraries::wrong_names(licenses.iter().map(|entry| entry.path.clone()).collect()) {
        return is_wrong(why);
    }
    let mut wanted: Vec<&Entry> = std::iter::once(toml).chain(licenses).collect();
    wanted.extend(code.iter().filter_map(|path| below.iter().find(|entry| entry.path[start.len()..] == **path)));
    wanted.extend(with_c.iter().filter(|entry| !code.iter().any(|path| entry.path.strip_prefix(&start) == Some(*path))));
    if let Some(why) = libraries::same_on_a_mac(wanted.iter().map(|entry| &entry.path[..])) {
        return is_wrong(why);
    }
    let length = |entry: &&Entry| if let Kind::File(length) = entry.kind { length } else { 0 };
    if wanted.iter().map(length).sum::<u64>() > MAX_BYTES {
        return is_wrong(format!("it is larger than {} MB", MAX_BYTES / 1_000_000));
    }
    let contents = fetched.read(&wanted).map_err(unusable)?;
    let files: Files = wanted.iter().map(|entry| entry.path.clone()).zip(contents).collect();
    if let Some((path, _)) = files.iter().find(|(_, content)| content.starts_with(b"version https://git-lfs.github.com/spec/")) {
        return is_wrong(format!("`{path}` is kept in another place (with git-lfs), so it isn't in the repository"));
    }
    Ok(files)
}

/// All files in the folders with the C code of a library.
fn c_files_of(fetched: &Fetched, toml: &str, library: &str) -> Result<Vec<Entry>, String> {
    let mut found = Vec::new();
    for folder in libraries::outermost(manifest::c_folders(toml)) {
        // Git shows nothing below a link, and then `read_from_git` doesn't find the folder. So this is only for the message.
        let first = folder.split('/').next().unwrap_or(&folder);
        if fetched.entries(None)?.iter().any(|entry| entry.path == first && entry.kind == Kind::Link) {
            return Err(format!("`{first}` is a link, and a library can't have links"));
        }
        let below = fetched.entries(Some(&folder))?;
        let start = format!("{folder}/");
        let inside: Vec<Entry> = below.iter().map(|entry| Entry::new(entry.path[start.len()..].to_string(), entry.kind)).collect();
        let files = libraries::check_names(library, &folder, &inside, Which::All).map_err(|(path, why)| {
            let path = if path.is_empty() { folder.clone() } else { format!("{start}{path}") };
            why.replace(SHOWN, &path.escape_debug().to_string())
        })?;
        let files: HashSet<&str> = files.into_iter().collect();
        found.extend(below.iter().filter(|entry| files.contains(&entry.path[start.len()..])).cloned());
    }
    Ok(found)
}

/// What the `kraken.toml` of a version says about itself: its version, and what it needs.
fn needs_of(folder: PathBuf, files: &Files, word: &str) -> Result<(Option<Version>, Vec<Dependency>), Problem> {
    let text = text_of(files, manifest::FILE).map_err(|why| problem("library-files", &folder, why))?;
    manifest::needs(folder, text, word)
}

/// What a library can reach in this program.
struct Uses {
    kinds: Vec<reach::Kind>,
    /// What it couldn't reach before, with the first place for each.
    new: Option<String>,
}

/// Finds out what each library can reach, with all of its files. Stops if one that was there already wants something
/// new, and nobody has allowed that.
fn uses(project: &Manifest, found: Found, old: &[Locked], allowed: &Allowed) -> Result<HashMap<Release, Uses>, Problem> {
    let path = project.root.join(lock::FILE);
    let (_, libraries) = libraries::with(project, found).map_err(|(_, problem)| problem)?;
    let all = modules::load_libraries(libraries);
    let lists = match reach::of(&all, &project.c) {
        Ok(lists) => lists,
        Err(mistakes) => return Err(Problem::InManifest(Box::new(all), mistakes)),
    };
    let mut uses = HashMap::new();
    let mut wants = Vec::new();
    let mut first_time = String::new();
    let mut words = allowed.kinds.clone();
    // What the lock says about the same version, or about another one in its place. Without any, somebody asked for a new
    // library.
    let before_of = |release: &Release| {
        let same = old.iter().filter(|old| old.address.key() == release.0 && old.is_built());
        let is_near = |old: &&Locked| (old.version == release.1, old.version.line() == release.1.line());
        same.max_by_key(is_near).and_then(|old| old.uses.as_ref())
    };
    let new_with_c = all.libraries.iter().filter_map(|library| {
        let release = library.release.as_ref().filter(|_| library.has_c())?;
        let before = before_of(release);
        let update = before.map(|_| release.1.clone());
        let is_known = before.is_some_and(|before| before.contains(&reach::Kind::C));
        (!is_known).then(|| WithC { name: library.name.clone(), by: names::way_to(&library.path).map(str::to_string), update })
    });
    let with_c: Vec<WithC> = new_with_c.collect();
    // Somebody at the terminal is asked about it below.
    let mut accepted = allowed.kinds.clone();
    accepted.extend(allowed.ask.filter(|_| !with_c.is_empty()).map(|_| reach::Kind::C));
    for list in &lists {
        let Part::Library(library) = list.part else { continue };
        let Some(release) = &all.libraries[library].release else { continue };
        let before = before_of(release);
        let new = list.more_than(before.unwrap_or(&Vec::new()), &all).map(|(text, _)| text);
        if let Some(before) = before
            && let Some((text, _)) = list.more_than(&[&before[..], &accepted].concat(), &all)
        {
            wants.push((format!("{} {}", release.0, release.1), text));
            words.extend(list.kinds().into_iter().filter(|kind| !before.contains(kind)));
        }
        if let (None, Some(new)) = (before, &new) {
            first_time += &format!("\n  new in this program: {} {}, which can reach {new}", release.0, release.1);
        }
        uses.insert(release.clone(), Uses { kinds: list.kinds(), new });
    }
    words.extend((!with_c.is_empty()).then_some(reach::Kind::C));
    let message = match &wants[..] {
        [] => return allowed.accept_c(&with_c, &path).map(|()| uses),
        [(library, text)] => format!("{library} wants something new: {text}"),
        _ => {
            let lines = wants.iter().map(|(library, text)| format!("\n  {library}: {text}"));
            format!("{} libraries want something new{}", wants.len(), lines.collect::<String>())
        }
    };
    let words: Vec<&str> = reach::Kind::ALL.into_iter().filter(|kind| words.contains(kind)).map(reach::Kind::word).collect();
    let message = message + &first_time;
    let help = format!("nothing was changed. To accept it: `{} --allow {}`", allowed.command, words.join(","));
    Err(Problem::Other { code: "library-reach", file: path.display().to_string(), message, help: Some(help) })
}

/// What a library is called if nobody gives it another name.
pub fn name_of(folder: PathBuf, files: &Files, word: &str) -> Result<String, Problem> {
    let text = text_of(files, manifest::FILE).map_err(|why| problem("library-files", &folder, why))?;
    manifest::read_from_git(folder, files, text, word).map(|manifest| manifest.word())
}

fn text_of<'a>(files: &'a Files, path: &str) -> Result<&'a str, String> {
    let content = files.get(path).ok_or_else(|| format!("`{path}` is missing"))?;
    std::str::from_utf8(content).map_err(|_| format!("`{path}` has bytes that are no text (it is not UTF-8)"))
}

/// Reads a library that becomes part of the program. Its files are the ones that were compared with the checksum.
fn open(folder: PathBuf, files: &Files, word: &str, name: &str) -> Result<(Manifest, Texts), Problem> {
    let toml = folder.join(manifest::FILE);
    let wrong = |why: String| problem("library-files", &toml, format!("{name} can't be used: {why}"));
    let text = text_of(files, manifest::FILE).map_err(wrong)?;
    let mut manifest = manifest::read_from_git(folder.clone(), files, text, word)?;
    let start = format!("{SOURCES}/");
    let mut texts = Texts::new();
    for path in files.keys().filter(|path| path.starts_with(&start) && path.ends_with(".kr")) {
        let text = text_of(files, path).map_err(wrong)?;
        libraries::check_headers(&folder, folder.join(path), text)?;
        texts.insert(PathBuf::from(&path[start.len()..]), text.to_string());
    }
    // An older Kraken can have checked less when it put them there.
    let entry = |(path, text): (&PathBuf, &String)| Entry::new(path.to_string_lossy().into_owned(), Kind::File(text.len() as u64));
    let entries: Vec<Entry> = texts.iter().map(entry).collect();
    libraries::check_names(name, SOURCES, &entries, Which::Kraken).map_err(|(path, why)| wrong(why.replace(SHOWN, &format!("{start}{path}"))))?;
    let c_folders = manifest::c_folders(text);
    let is_c = |path: &&String| c_folders.iter().any(|c| path.strip_prefix(&c[..]).is_some_and(|rest| rest.starts_with('/')));
    manifest.c.files = Some(files.keys().filter(is_c).map(|path| folder.join(path)).collect());
    Ok((manifest, texts))
}
