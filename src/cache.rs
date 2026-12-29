//! The folder where builds keep compiled parts for the next build.
//!
//! These parts are linked into programs. So nobody else may be able to write there, or they could put their own
//! code into the programs of this user.
//!
//! The folder stays small by itself: [`tidy`] deletes what no build has used for some days, and then the oldest files.

use std::env;
use std::ffi::{CString, OsString};
use std::fs;
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::diagnostics::why;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

const MB: u64 = 1_000_000;

/// The most that the files take, apart from those that builds have used in the last hour.
const LIMIT: u64 = 1000 * MB;

/// After builds have written this much, the folder is cleaned again.
const STEP: u64 = 200 * MB;

/// What is left after a cleaning.
struct Limits {
    /// For all files together. Until the next cleaning, builds write [`STEP`] more.
    all: u64,
    /// For the compiled headers, which are large and only help until their program changes.
    headers: u64,
    /// A file that no build has used for this long goes in any case.
    unused: Duration,
    /// A file that a build has used in this time stays in any case, because that build may still need it.
    in_use: Duration,
}

const LIMITS: Limits = Limits {
    all: LIMIT - STEP,
    headers: 200 * MB,
    unused: Duration::from_secs(5 * 24 * 60 * 60),
    in_use: Duration::from_secs(60 * 60),
};

/// How often the time of a file that builds use is written again. Much less than `in_use`.
const TOUCHED: Duration = Duration::from_secs(10 * 60);

/// A cleaning deletes files for this long, also if the build is done earlier. So it gets done even if all builds are short.
const AT_LEAST: Duration = Duration::from_millis(50);

/// Whoever cleans has this file locked. So does a build that must not lose a file.
const LOCK: &str = "cleaning.lock";

/// The time of every header and source that stays here. Clang refuses a compiled header if its source has another time
/// than before. With this one, a header that somebody deleted can be written again.
pub const HEADER_TIME: Duration = Duration::from_secs(1_000_000_000);

/// How the name of a file starts while it is being deleted.
const GOING: &str = "tmp_going_";

/// Its time is that of the last cleaning.
const LAST: &str = "last-cleanup";

/// Has one byte for each [`UNIT`] that builds have written since the last cleaning. Several builds can add to its end
/// at once without a lock.
const WRITTEN: &str = "written";

const UNIT: u64 = 64 * 1024;

/// How the names of the files start that builds make in here.
const OWN_FILES: &[&str] = &[
    "c-",
    "calls-",
    "header-",
    "runtime-",
    "shard-",
    "shared-",
    "sqlite3-",
    "sqlite3_src_",
    "sqlite3_tmp_",
    "libawslc-",
    "libdeflate-",
    "tmp_",
];

unsafe extern "C" {
    safe fn geteuid() -> u32;
    fn access(path: *const std::ffi::c_char, mode: std::ffi::c_int) -> std::ffi::c_int;
}

/// What to do about an error from [`folder`].
pub fn help(message: &str) -> Option<&'static str> {
    message
        .contains(" cache folder `")
        .then_some("set `XDG_CACHE_HOME` to a folder that only you can write to")
}

/// The folder for this user, which exists and which only this user can open.
pub fn folder() -> Result<PathBuf, String> {
    static FOLDER: OnceLock<Result<PathBuf, String>> = OnceLock::new();
    FOLDER
        .get_or_init(|| find(|name| env::var_os(name), &env::temp_dir(), geteuid()))
        .clone()
}

/// The same, but None if the next build has to make it first. This only looks.
pub fn folder_if_there() -> Option<Result<PathBuf, String>> {
    next(|name| env::var_os(name), &env::temp_dir(), geteuid()).is_dir().then(folder)
}

/// The folder that [`find`] will take, which may not be there yet.
fn next(var: impl Fn(&str) -> Option<OsString>, shared: &Path, user: u32) -> PathBuf {
    let can_be_made = |path: &PathBuf| path.ancestors().find(|part| part.exists()).is_some_and(can_write);
    own_folders(var).find(can_be_made).unwrap_or_else(|| in_shared(shared, user))
}

/// The folders to try before the one in a place that others can use too.
fn own_folders(var: impl Fn(&str) -> Option<OsString>) -> impl Iterator<Item = PathBuf> {
    // A path that is not a full one would depend on the current folder.
    let full = |name: &str| {
        var(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    let own = [
        full("XDG_CACHE_HOME"),
        full("HOME").map(|home| home.join(".cache")),
    ];
    own.into_iter().flatten().map(|path| path.join("kraken"))
}

fn in_shared(shared: &Path, user: u32) -> PathBuf {
    shared.join(format!("kraken-cache-{user}"))
}

fn find(
    var: impl Fn(&str) -> Option<OsString>,
    shared: &Path,
    user: u32,
) -> Result<PathBuf, String> {
    for path in own_folders(var) {
        // For example, the home folder of a service may not exist, or a disk may be there only for reading.
        let parts = [path.clone(), path.join("shards"), path.join("pch")];
        if make_private(&path, user, false).is_ok()
            && parts.iter().all(|part| !part.exists() || can_write(part))
        {
            return Ok(path);
        }
    }
    let path = in_shared(shared, user);
    make_private(&path, user, true)?;
    Ok(path)
}

/// Says if this user can make files in this folder.
fn can_write(folder: &Path) -> bool {
    const WRITE_AND_OPEN: std::ffi::c_int = 2 | 1;
    let path = CString::new(folder.as_os_str().as_bytes());
    // SAFETY: the text ends with a zero byte, and `access` only reads it.
    path.is_ok_and(|path| unsafe { access(path.as_ptr(), WRITE_AND_OPEN) } == 0)
}

/// Makes a folder in the cache, also if somebody has just deleted the whole cache. Then only this user can open that one
/// too, or the next build would not use it.
pub fn make_folder(path: &Path) -> io::Result<()> {
    fs::DirBuilder::new().mode(0o700).recursive(true).create(path)
}

/// Makes the folder if it is not there, and checks that it belongs to `user`. If it is in a `shared` place, somebody
/// else can have made something with this name before.
fn make_private(path: &Path, user: u32, shared: bool) -> Result<(), String> {
    let failed = |what: &str, e: io::Error| {
        format!(
            "could not {what} cache folder `{}`: {}",
            path.display(),
            why(&e)
        )
    };
    let refused = |reason: &str| {
        Err(format!(
            "cannot use cache folder `{}`: {reason}",
            path.display()
        ))
    };
    match fs::DirBuilder::new()
        .mode(0o700)
        .recursive(!shared)
        .create(path)
    {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(failed("create", e)),
        _ => {}
    }
    let about = if shared {
        fs::symlink_metadata(path)
    } else {
        fs::metadata(path)
    };
    let about = about.map_err(|e| failed("create", e))?;
    if about.is_symlink() {
        return refused("it is a symbolic link");
    }
    if about.uid() != user {
        return refused("it is owned by another user");
    }
    if !about.is_dir() {
        return refused("it is not a folder");
    }
    if about.mode() & 0o022 != 0 {
        // So the files in it may be from somebody else.
        return refused("other users can write to it");
    }
    if about.mode() & 0o077 != 0 {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
            .map_err(|e| failed("set permissions on", e))?;
    }
    Ok(())
}

/// The library `name` if it came with the compiler. Then it is in `lib/kraken`, next to the `bin` folder that has
/// `kraken` in it. The name has the checksum of what the library is made from, so an old one is not used.
pub fn finished(name: &str) -> Option<PathBuf> {
    let program = env::current_exe().and_then(fs::canonicalize).ok()?;
    finished_with(&program, name, geteuid())
}

fn finished_with(program: &Path, name: &str, user: u32) -> Option<PathBuf> {
    let folder = program.parent()?.parent()?.join("lib/kraken");
    let owner = fs::metadata(program).ok()?.uid();
    // Everybody can guess the name. So if the compiler is in `/tmp/bin`, for example, somebody else could have made
    // this folder.
    let is_safe = |path: &Path| {
        fs::metadata(path).is_ok_and(|about| {
            [0, owner, user].contains(&about.uid()) && about.mode() & 0o022 == 0
        })
    };
    let file = folder.join(name);
    (is_safe(&folder) && file.is_file() && is_safe(&file)).then_some(file)
}

/// Says if the cache has this file, for a build that will use it. After that, no other build deletes it for an hour.
pub fn has(file: &Path) -> bool {
    let Some(about) = fs::metadata(file).ok().filter(fs::Metadata::is_file) else {
        return false;
    };
    let now = SystemTime::now();
    if age(&about, now) <= TOUCHED {
        return true;
    }
    // Not the time of the last reading, because many systems do not write that down.
    let _ = fs::File::open(file).and_then(|f| f.set_modified(now));
    // It can have gone just before that, see `Kept::delete`.
    file.is_file()
}

fn age(about: &fs::Metadata, now: SystemTime) -> Duration {
    let changed = about.modified().unwrap_or(now);
    now.duration_since(changed).unwrap_or_default()
}

/// Notes that a build has put this file into the cache.
pub fn wrote(file: &Path) {
    let is_part = |folder: &Path| folder.ends_with("shards") || folder.ends_with("pch");
    let root = file.parent().and_then(|folder| if is_part(folder) { folder.parent() } else { Some(folder) });
    if let (Some(root), Ok(about)) = (root, fs::metadata(file)) {
        // If this can't be written, the next cleaning is only a bit later.
        let end = fs::OpenOptions::new().append(true).create(true).open(root.join(WRITTEN));
        let _ = end.and_then(|mut end| end.write_all(&vec![b'.'; about.len().div_ceil(UNIT) as usize]));
    }
}

/// A cleaning that runs beside a build. At the end of the build it stops soon, and a later build goes on with it.
pub struct Tidying(Option<(JoinHandle<()>, Arc<AtomicBool>)>);

impl Drop for Tidying {
    fn drop(&mut self) {
        if let Some((cleaning, stop)) = self.0.take() {
            stop.store(true, Ordering::Relaxed);
            let _ = cleaning.join();
        }
    }
}

/// Starts to clean the folder if that is due: once a day, and each time that builds have written [`STEP`].
pub fn tidy(root: &Path) -> Tidying {
    if !is_due(root, SystemTime::now()) {
        return Tidying(None);
    }
    let stop = Arc::new(AtomicBool::new(false));
    let (root, is_stopped) = (root.to_path_buf(), stop.clone());
    let run = move || clean(&root, SystemTime::now(), &LIMITS, &is_stopped);
    Tidying(thread::Builder::new().spawn(run).ok().map(|cleaning| (cleaning, stop)))
}

fn is_due(root: &Path, now: SystemTime) -> bool {
    let is_recent = fs::metadata(root.join(LAST)).is_ok_and(|about| age(&about, now) < DAY);
    let written = fs::metadata(root.join(WRITTEN)).map_or(0, |about| about.len());
    !is_recent || written * UNIT >= STEP
}

fn clean(root: &Path, now: SystemTime, limits: &Limits, stop: &AtomicBool) {
    let Ok(lock) = fs::File::create(root.join(LOCK)) else {
        return;
    };
    // Another build cleans already, or must not lose a file. Some disks have no locks, and then two can clean at once.
    if matches!(lock.try_lock(), Err(fs::TryLockError::WouldBlock)) || !is_due(root, now) {
        return;
    }
    if !make_room(root, now, limits, stop) {
        return;
    }
    // Only now, so that the next build goes on if this one was stopped.
    let _ = fs::File::create(root.join(LAST)).and_then(|file| file.set_modified(now));
    let _ = fs::File::create(root.join(WRITTEN));
}

/// Cleans the folder now, and keeps nothing that other builds could use.
#[cfg(test)]
pub fn empty(root: &Path) {
    let _ = fs::remove_file(root.join(LAST));
    let nothing = Limits { all: 0, headers: 0, unused: Duration::ZERO, in_use: Duration::ZERO };
    clean(root, SystemTime::now(), &nothing, &AtomicBool::new(false));
}

/// Deletes files until `limits` are kept, the oldest first. After `stop`, it only goes on for [`AT_LEAST`]. Says if all is
/// done.
fn make_room(root: &Path, now: SystemTime, limits: &Limits, stop: &AtomicBool) -> bool {
    let mut kept = all_kept(root);
    kept.sort_by_key(|one| one.used);
    let mut all: u64 = kept.iter().map(|one| one.size).sum();
    let mut headers: u64 = kept.iter().filter(|one| one.is_header).map(|one| one.size).sum();
    let start = Instant::now();
    for one in &kept {
        let age = now.duration_since(one.used).unwrap_or_default();
        let is_too_much = all > limits.all || one.is_header && headers > limits.headers;
        let goes = match one.is_left_over {
            true => age > DAY,
            false => age > limits.unused || is_too_much && age > limits.in_use,
        };
        if !goes {
            continue;
        }
        if one.delete() {
            all -= one.size;
            headers -= if one.is_header { one.size } else { 0 };
        }
        if stop.load(Ordering::Relaxed) && start.elapsed() > AT_LEAST {
            return false;
        }
    }
    true
}

/// A file in the cache, or a compiled header together with its source.
struct Kept {
    /// In the order in which they have to go.
    files: Vec<PathBuf>,
    size: u64,
    used: SystemTime,
    /// The time of the first file.
    time: SystemTime,
    is_header: bool,
    /// Only for one build, which may still write it, or was stopped.
    is_left_over: bool,
}

impl Kept {
    /// Deletes it, except if a build has started to use it since it was found. Says if it is gone.
    fn delete(&self) -> bool {
        let file = &self.files[0];
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        let going = file.with_file_name(format!("{GOING}{}", name.trim_start_matches(GOING)));
        let is_unused = |path: &Path| fs::metadata(path).and_then(|about| about.modified()).ok() == Some(self.time);
        // A build that finds the file first writes the time and then looks if it is still there. This does the same two
        // things the other way round, so at least one of them sees the other. The first look is only so that a file in
        // use isn't away for a moment.
        if !is_unused(file) || fs::rename(file, &going).is_err() {
            return !file.exists();
        }
        if !is_unused(&going) {
            let _ = fs::rename(&going, file);
            return false;
        }
        [&going].into_iter().chain(&self.files[1..]).all(|file| fs::remove_file(file).is_ok() || !file.exists())
    }
}

/// All files that builds have made in here.
fn all_kept(root: &Path) -> Vec<Kept> {
    let mut kept = Vec::new();
    for folder in [root.to_path_buf(), root.join("shards"), root.join("pch")] {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let (path, name) = (entry.path(), entry.file_name());
            let name = name.to_string_lossy();
            if !OWN_FILES.iter().any(|start| name.starts_with(start)) {
                continue;
            }
            let end = path.extension().unwrap_or_default();
            let mut files = vec![path.clone()];
            if end == "pch" {
                files.push(path.with_extension("h"));
            } else if end == "h" && path.with_extension("pch").exists() {
                continue;
            }
            let abouts = files.iter().map(|file| fs::symlink_metadata(file).ok().filter(fs::Metadata::is_file));
            let abouts: Vec<_> = abouts.collect();
            let Some((about, time)) = abouts[0].as_ref().and_then(|about| Some((about, about.modified().ok()?))) else {
                continue;
            };
            let is_left_over = ["tmp_", "sqlite3_"].iter().any(|start| name.starts_with(start)) || name.contains("-tmp_c_");
            // Headers and sources that stay all have the same time, so for one that is alone this is about when it was made.
            // A build gives it that time before the file gets its name, so also one with another name can have it.
            let made = UNIX_EPOCH + Duration::from_secs(about.ctime().max(0) as u64);
            let has_no_time = time == UNIX_EPOCH + HEADER_TIME || end == "h" || end == "c" && !is_left_over;
            kept.push(Kept {
                size: abouts.iter().flatten().map(fs::Metadata::len).sum(),
                used: if has_no_time { made } else { time },
                time,
                is_header: end == "pch",
                is_left_over,
                files,
            });
        }
    }
    kept
}

/// The size of everything that builds have made in here.
pub fn size(root: &Path) -> u64 {
    all_kept(root).iter().map(|one| one.size).sum()
}

/// The files and folders in the cache that a build counts on.
#[derive(Default)]
pub struct Needed(Mutex<Vec<(PathBuf, Option<Id>)>>);

/// Says which file this is. If it is deleted and made again, it has the same path but another one of these.
type Id = (u64, i64, i64);

fn id(path: &Path) -> Option<Id> {
    let about = fs::metadata(path).ok()?;
    // The time of a folder changes with each file in it. A number can be given again, so files also have the time.
    let time = if about.is_dir() { (0, 0) } else { (about.ctime(), about.ctime_nsec()) };
    Some((about.ino(), time.0, time.1))
}

impl Needed {
    /// Notes this one as it is now, or that it is missing.
    pub fn add(&self, path: &Path) {
        self.0.lock().unwrap().push((path.to_path_buf(), id(path)));
    }

    /// Notes this file if it is gone already. For one that a build only needs while it compiles, and then deletes.
    pub fn add_if_gone(&self, path: &Path) {
        if !path.exists() {
            self.add(path);
        }
    }

    /// Says if one was deleted. Another build can have made it again since.
    pub fn is_one_gone(&self) -> bool {
        self.0.lock().unwrap().iter().any(|(path, before)| before.is_none() || id(path) != *before)
    }
}

/// Runs `build`. If it fails and a file that it needed is gone, it runs again. Then no other build can clean the folder,
/// but a person can still empty it.
pub fn again_if_gone<T>(root: &Path, build: impl Fn(&Needed) -> Result<T, String>) -> Result<T, String> {
    let mut no_cleaning = Vec::new();
    loop {
        let needed = Needed::default();
        let result = build(&needed);
        if result.is_ok() || no_cleaning.len() == 2 || !needed.is_one_gone() {
            return result;
        }
        // Somebody else can have made one with this name since.
        make_private(root, geteuid(), root == in_shared(&env::temp_dir(), geteuid()))?;
        // A new one each time, because somebody may have deleted the file with the lock too.
        no_cleaning.push(fs::File::create(root.join(LOCK)).and_then(|file| file.lock_shared().map(|()| file)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> TempDir {
            let path = env::temp_dir().join(format!("kraken_cache_{name}_{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            make_folder(&path).unwrap();
            TempDir(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().mode() & 0o777
    }

    #[test]
    fn libraries_that_came_with_the_compiler() {
        let top = TempDir::new("finished");
        let me = geteuid();
        let (bin, lib) = (top.0.join("bin"), top.0.join("lib/kraken"));
        let (program, file) = (bin.join("kraken"), lib.join("a.o"));
        fs::create_dir(&bin).unwrap();
        fs::write(&program, "").unwrap();
        let find = |name: &str| finished_with(&program, name, me);
        assert_eq!(find("a.o"), None);
        fs::create_dir_all(&lib).unwrap();
        fs::write(&file, "").unwrap();
        for path in [&lib, &file] {
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert_eq!(find("a.o"), Some(file.clone()));
        assert_eq!(find("b.o"), None);
        fs::create_dir(lib.join("folder.o")).unwrap();
        assert_eq!(find("folder.o"), None);

        // Others can change the file, or put another one there.
        for path in [&lib, &file] {
            for open in [0o777, 0o775] {
                fs::set_permissions(path, fs::Permissions::from_mode(open)).unwrap();
                assert_eq!(find("a.o"), None, "{} {open:o}", path.display());
            }
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert_eq!(find("a.o"), Some(file));
    }

    #[test]
    fn each_user_has_an_own_folder() {
        let top = TempDir::new("own");
        let (xdg, home, tmp) = (top.0.join("xdg"), top.0.join("home"), top.0.join("tmp"));
        fs::create_dir(&tmp).unwrap();
        let me = geteuid();
        let shared = tmp.join(format!("kraken-cache-{me}"));
        let with = |xdg: Option<&Path>, home: Option<&Path>| {
            let var = |name: &str| if name == "HOME" { home } else { xdg }.map(|path| path.into());
            find(var, &tmp, me).unwrap()
        };

        assert_eq!(with(Some(&xdg), Some(&home)), xdg.join("kraken"));
        assert_eq!(with(None, Some(&home)), home.join(".cache/kraken"));
        assert_eq!(
            with(Some(Path::new("not/full")), Some(&home)),
            home.join(".cache/kraken")
        );
        assert_eq!(with(None, None), shared);
        assert_eq!(with(Some(Path::new("")), Some(Path::new(""))), shared);
        for path in [&xdg.join("kraken"), &home.join(".cache/kraken"), &shared] {
            assert_eq!(mode(path), 0o700);
            // Others could open it, for example because somebody has copied it.
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert_eq!(mode(&with(Some(&xdg), None)), 0o700);
        assert_eq!(mode(&with(None, None)), 0o700);

        // A folder that cannot be made is not used. Nor is a file.
        fs::write(top.0.join("file"), "").unwrap();
        assert_eq!(
            with(Some(&top.0.join("file")), Some(&home)),
            home.join(".cache/kraken")
        );
        fs::create_dir(top.0.join("odd")).unwrap();
        fs::write(top.0.join("odd/kraken"), "").unwrap();
        assert_eq!(with(Some(&top.0.join("odd")), None), shared);
    }

    #[test]
    fn nobody_else_can_prepare_the_folder() {
        let top = TempDir::new("others");
        let me = geteuid();
        let shared = top.0.join(format!("kraken-cache-{me}"));
        let found = || find(|_| None, &top.0, me);
        let refused = |path: &Path, reason: &str| {
            let message = format!("cannot use cache folder `{}`: {reason}", path.display());
            assert!(help(&message).is_some());
            Err(message)
        };

        // Their folder, with a link that has the name of ours.
        fs::create_dir(top.0.join("theirs")).unwrap();
        symlink("theirs", &shared).unwrap();
        assert_eq!(found(), refused(&shared, "it is a symbolic link"));
        fs::remove_file(&shared).unwrap();
        symlink("missing", &shared).unwrap();
        assert_eq!(found(), refused(&shared, "it is a symbolic link"));
        fs::remove_file(&shared).unwrap();

        // For somebody with another number, all of this belongs to another user.
        let path = top.0.join(format!("kraken-cache-{}", me + 1));
        let home = top.0.clone().into_os_string();
        assert_eq!(
            find(|_| Some(home.clone()), &top.0, me + 1),
            refused(&path, "it is owned by another user")
        );

        fs::write(&shared, "").unwrap();
        assert_eq!(found(), refused(&shared, "it is not a folder"));
        fs::remove_file(&shared).unwrap();
        fs::create_dir(&shared).unwrap();
        fs::set_permissions(&shared, fs::Permissions::from_mode(0o777)).unwrap();
        assert_eq!(found(), refused(&shared, "other users can write to it"));

        let missing = top.0.join("missing");
        let message = find(|_| None, &missing, me).unwrap_err();
        let path = missing.join(format!("kraken-cache-{me}"));
        assert_eq!(
            message,
            format!(
                "could not create cache folder `{}`: No such file or directory",
                path.display()
            )
        );
        assert!(help(&message).is_some() && help("`clang` failed").is_none());
    }

    static GO_ON: AtomicBool = AtomicBool::new(false);

    const HOUR: Duration = Duration::from_secs(60 * 60);

    /// A cache in which a test sets the time and the size of each file.
    struct Cache(TempDir, SystemTime);

    impl Cache {
        fn new(name: &str) -> Cache {
            let top = TempDir::new(name);
            fs::create_dir(top.0.join("shards")).unwrap();
            fs::create_dir(top.0.join("pch")).unwrap();
            Cache(top, SystemTime::now())
        }

        fn file(&self, name: &str, size: u64, age: Duration) -> PathBuf {
            let path = self.0.0.join(name);
            let file = fs::File::create(&path).unwrap();
            file.set_len(size).unwrap();
            file.set_modified(self.1 - age).unwrap();
            path
        }

        fn left(&self) -> Vec<String> {
            let folders = ["", "shards", "pch"].map(|folder| fs::read_dir(self.0.0.join(folder)).unwrap());
            let files = folders.into_iter().flatten().flatten().filter(|entry| entry.path().is_file());
            let mut names: Vec<_> = files.map(|entry| entry.file_name().into_string().unwrap()).collect();
            names.sort();
            names
        }
    }

    fn limits(all: u64, headers: u64) -> Limits {
        Limits { all, headers, ..LIMITS }
    }

    #[test]
    fn unused_files_go() {
        let cache = Cache::new("unused");
        for (days, names) in [
            (6, ["runtime-1.o", "sqlite3-1.o", "libawslc-1.a", "c-1.txt", "shards/shard-1.o", "pch/shared-1.pch"]),
            (4, ["runtime-2.o", "sqlite3-2.o", "libawslc-2.a", "c-2.txt", "shards/shard-2.o", "pch/header-2.pch"]),
        ] {
            for name in names {
                cache.file(name, 1, DAY * days);
            }
        }
        // What a stopped build has left goes earlier.
        for name in ["sqlite3_src_9_0.c", "c-1-tmp_c_9_0.o", "shards/tmp_shard_1_9_0.o", "tmp_going_c-5.o"] {
            cache.file(name, 1, DAY * 2);
        }
        cache.file("shards/tmp_shard_1_9_1.o", 1, HOUR * 2);
        // The source of a header is always old, and clang needs it for as long as the compiled one is used. The last two
        // are not from a build.
        for name in ["pch/shared-1.h", "pch/header-2.h", "notes.txt", "libawslc.lock"] {
            cache.file(name, 1, DAY * 40);
        }

        assert!(make_room(&cache.0.0, cache.1, &LIMITS, &GO_ON));
        let left = [
            "c-2.txt",
            "header-2.h",
            "header-2.pch",
            "libawslc-2.a",
            "libawslc.lock",
            "notes.txt",
            "runtime-2.o",
            "shard-2.o",
            "sqlite3-2.o",
            "tmp_shard_1_9_1.o",
        ];
        assert_eq!(cache.left(), left);
    }

    #[test]
    fn above_the_limit_the_oldest_files_go() {
        let cache = Cache::new("limit");
        for hours in 1..=9 {
            cache.file(&format!("shards/shard-{hours}.o"), 10, HOUR * hours + HOUR / 2);
        }
        assert!(make_room(&cache.0.0, cache.1, &limits(90, 90), &GO_ON));
        assert_eq!(cache.left().len(), 9);
        assert!(make_room(&cache.0.0, cache.1, &limits(35, 90), &GO_ON));
        assert_eq!(cache.left(), ["shard-1.o", "shard-2.o", "shard-3.o"]);
        assert_eq!(size(&cache.0.0), 30);

        // Used less than an hour ago, so a build can still need it.
        cache.file("shards/shard-0.o", 1000, HOUR / 2);
        // Only for one build, which may still write it.
        cache.file("shards/tmp_shard_1_9_0.o", 1000, HOUR * 23);
        assert!(make_room(&cache.0.0, cache.1, &limits(0, 0), &GO_ON));
        assert_eq!(cache.left(), ["shard-0.o", "tmp_shard_1_9_0.o"]);
    }

    #[test]
    fn headers_have_a_limit_of_their_own() {
        let cache = Cache::new("headers");
        for hours in 2..=5 {
            cache.file(&format!("pch/header-{hours}.pch"), 8, HOUR * hours);
            cache.file(&format!("pch/header-{hours}.h"), 2, DAY * 40);
        }
        cache.file("shards/shard-9.o", 100, HOUR * 9);
        assert!(make_room(&cache.0.0, cache.1, &limits(1000, 25), &GO_ON));
        assert_eq!(cache.left(), ["header-2.h", "header-2.pch", "header-3.h", "header-3.pch", "shard-9.o"]);

        // One without its compiled header was made just now, although it always has the same old time. So does a source.
        cache.file("pch/header-6.h", 2, DAY * 4000);
        cache.file("calls-6.c", 2, DAY * 4000);
        // A build is about to give these two their names.
        for name in ["tmp_calls_9_0", "pch/tmp_pch_h_9_0"] {
            fs::File::open(cache.file(name, 2, DAY)).unwrap().set_modified(UNIX_EPOCH + HEADER_TIME).unwrap();
        }
        assert!(make_room(&cache.0.0, cache.1, &limits(1000, 25), &GO_ON));
        let new = ["calls-6.c", "header-6.h", "tmp_calls_9_0", "tmp_pch_h_9_0"];
        assert!(new.iter().all(|name| cache.left().contains(&name.to_string())), "{:?}", cache.left());
        assert!(make_room(&cache.0.0, cache.1 + DAY * 6, &LIMITS, &GO_ON));
        assert!(cache.left().is_empty());
    }

    #[test]
    fn a_file_that_a_build_uses_stays() {
        let cache = Cache::new("used");
        let root = &cache.0.0;
        assert!(!has(&root.join("runtime-1.o")));
        assert!(!has(root));
        let file = cache.file("runtime-1.o", 10, DAY * 6);
        let old = cache.file("runtime-2.o", 10, DAY * 6);
        let found = all_kept(root);
        assert!(has(&file));
        // It was found with the old time. To take it away for a moment would change its id.
        let before = id(&file);
        for one in &found {
            assert_eq!(one.delete(), one.files[0] == old);
        }
        assert_eq!(id(&file), before);
        assert_eq!(cache.left(), ["runtime-1.o"]);
        assert!(has(&file) && !has(&old));

        // The time is not written again each time, because a build can use hundreds of files.
        let time = || fs::metadata(&file).unwrap().modified().unwrap();
        cache.file("runtime-1.o", 10, TOUCHED / 2);
        let before = time();
        assert!(has(&file) && time() == before);
        cache.file("runtime-1.o", 10, TOUCHED * 2);
        assert!(has(&file) && time() > before);
    }

    /// `has` in several threads, while another one deletes: whoever was told that the file is there still has it.
    #[test]
    fn no_file_goes_after_a_build_has_found_it() {
        let cache = Cache::new("race");
        let (mut found, mut gone) = (0, 0);
        // Which thread comes first depends on how soon the system wakes it, and on a busy computer that can be the same one
        // each time. So the one that has won starts a microsecond later in the next round, which keeps them close together.
        let mut build_waits = 0_i64;
        let wait = |micros: i64| {
            let start = Instant::now();
            while (start.elapsed().as_micros() as i64) < micros {
                thread::yield_now();
            }
        };
        for round in 0..20_000 {
            if round >= 2000 && found > 0 && gone > 0 {
                break;
            }
            let file = cache.file(&format!("runtime-{round}.o"), 1, DAY * 6);
            let one = all_kept(&cache.0.0).pop().unwrap();
            let start = std::sync::Barrier::new(2);
            let (is_there, is_deleted) = thread::scope(|scope| {
                let build = scope.spawn(|| {
                    start.wait();
                    wait(build_waits);
                    has(&file)
                });
                start.wait();
                wait(-build_waits);
                let is_deleted = one.delete();
                (build.join().unwrap(), is_deleted)
            });
            assert!(!is_there || !is_deleted && file.is_file(), "round {round}");
            found += u32::from(is_there);
            gone += u32::from(is_deleted);
            build_waits += i64::from(is_there) - i64::from(is_deleted);
            for name in cache.left() {
                fs::remove_file(cache.0.0.join(name)).unwrap();
            }
        }
        assert!(found > 0 && gone > 0, "{found} {gone}");
    }

    #[test]
    fn it_is_cleaned_once_a_day_and_after_much_was_written() {
        let cache = Cache::new("due");
        let (root, now) = (cache.0.0.as_path(), cache.1);
        assert!(is_due(root, now));
        clean(root, now, &LIMITS, &GO_ON);
        assert!(!is_due(root, now + DAY - HOUR) && is_due(root, now + DAY));

        let part = cache.file("shards/shard-1.o", STEP / 4, HOUR);
        for times in 1..=4 {
            assert!(!is_due(root, now), "{times}");
            wrote(&part);
        }
        assert!(is_due(root, now));
        cache.file("runtime-1.o", 1, DAY * 6);
        clean(root, now, &LIMITS, &GO_ON);
        assert!(!is_due(root, now) && !root.join("runtime-1.o").exists() && part.exists());

        // A small file counts too.
        wrote(&cache.file("runtime-2.o", 1, HOUR));
        assert_eq!(fs::metadata(root.join(WRITTEN)).unwrap().len(), 1);
    }

    #[test]
    fn a_long_cleaning_goes_on_in_the_next_build() {
        let cache = Cache::new("long");
        let root = &cache.0.0;
        for i in 0..3000 {
            cache.file(&format!("shards/shard-{i}.o"), 1, DAY * 6);
        }
        let mut before = cache.left().len();
        for round in 1.. {
            // The build is done at once.
            clean(root, cache.1, &LIMITS, &AtomicBool::new(true));
            if !is_due(root, cache.1) {
                break;
            }
            let after = cache.left().len();
            assert!(after < before, "round {round}: {after}");
            before = after;
        }
        assert_eq!(cache.left(), [LOCK, LAST, WRITTEN]);
    }

    #[test]
    fn only_one_cleans() {
        let cache = Cache::new("lock");
        let root = &cache.0.0;
        cache.file("runtime-1.o", 1, DAY * 6);
        for shared in [true, false] {
            let lock = fs::File::create(root.join(LOCK)).unwrap();
            if shared { lock.lock_shared() } else { lock.lock() }.unwrap();
            drop(tidy(root));
            assert!(root.join("runtime-1.o").exists() && !root.join(LAST).exists());
        }
        while is_due(root, cache.1) {
            drop(tidy(root));
        }
        assert!(!root.join("runtime-1.o").exists() && root.join(LAST).exists());
    }

    #[test]
    fn a_build_runs_again_if_a_file_is_gone() {
        let cache = Cache::new("again");
        let root = &cache.0.0;
        // Says how often it ran, if the file goes away in the first `gone` runs and each run up to `failed` fails.
        let again = std::cell::Cell::new(false);
        let runs = |gone: u32, failed: u32| {
            let count = std::cell::Cell::new(0);
            let result = again_if_gone(root, |needed| {
                count.set(count.get() + 1);
                let file = cache.file("runtime-1.o", 1, HOUR);
                needed.add(&file);
                if count.get() <= gone {
                    fs::remove_file(&file).unwrap();
                    if again.get() {
                        cache.file("runtime-1.o", 1, HOUR);
                    }
                }
                if count.get() <= failed { Err(format!("run {}", count.get())) } else { Ok(()) }
            });
            (count.get(), result)
        };
        assert_eq!(runs(0, 0), (1, Ok(())));
        assert_eq!(runs(1, 0), (1, Ok(())));
        // A mistake in the program stays one, and is not looked for three times.
        assert_eq!(runs(0, 9), (1, Err("run 1".to_string())));
        assert_eq!(runs(1, 1), (2, Ok(())));
        assert_eq!(runs(2, 2), (3, Ok(())));
        assert_eq!(runs(1, 9), (2, Err("run 2".to_string())));
        assert_eq!(runs(9, 9), (3, Err("run 3".to_string())));
        // Another build has made the same file again before this one looks.
        again.set(true);
        assert_eq!(runs(1, 1), (2, Ok(())));
        // It was gone before the build could note it.
        let count = std::cell::Cell::new(0);
        let result: Result<(), String> = again_if_gone(root, |needed| {
            count.set(count.get() + 1);
            needed.add(&root.join("shards/shard-1.o"));
            Err("missing".to_string())
        });
        assert_eq!((count.get(), result), (3, Err("missing".to_string())));

        // Somebody deletes the whole folder. The next run has one that only this user can open.
        let mode = |path: &Path| fs::metadata(path).unwrap().mode() & 0o777;
        let result = again_if_gone(root, |needed| {
            count.set(count.get() + 1);
            needed.add(root);
            if count.get() == 4 {
                fs::remove_dir_all(root).unwrap();
                return Err("no folder".to_string());
            }
            Ok(mode(root))
        });
        assert_eq!((count.get(), result), (5, Ok(0o700)));
        fs::remove_dir_all(root).unwrap();
        make_folder(&root.join("shards")).unwrap();
        assert_eq!((mode(root), mode(&root.join("shards"))), (0o700, 0o700));

        // Somebody else has made something in its place.
        let result: Result<(), String> = again_if_gone(root, |needed| {
            fs::remove_dir_all(root).unwrap();
            needed.add(root);
            fs::write(root, "").unwrap();
            Err("no folder".to_string())
        });
        assert!(result.unwrap_err().starts_with("cannot use cache folder"));
    }

    #[test]
    fn a_folder_that_cannot_be_written_is_not_used() {
        // Root can write everywhere.
        if geteuid() == 0 {
            return;
        }
        let top = TempDir::new("read_only");
        let shared = top.0.join(format!("kraken-cache-{}", geteuid()));
        let home = top.0.clone().into_os_string();
        let home = |name: &str| (name == "HOME").then(|| home.clone());
        let found = || find(home, &top.0, geteuid()).unwrap();
        // One in the shared place is no reason to make the usual one just by looking.
        make_folder(&shared).unwrap();
        let usual = next(home, &top.0, geteuid());
        assert!(!top.0.join(".cache").exists());
        assert_eq!((&usual, &found()), (&top.0.join(".cache/kraken"), &usual));
        fs::set_permissions(&usual, fs::Permissions::from_mode(0o500)).unwrap();
        assert_eq!((next(home, &top.0, geteuid()), found()), (shared.clone(), shared.clone()));
        fs::set_permissions(&usual, fs::Permissions::from_mode(0o700)).unwrap();
        for part in ["shards", "pch"] {
            fs::create_dir(usual.join(part)).unwrap();
            fs::set_permissions(usual.join(part), fs::Permissions::from_mode(0o500)).unwrap();
            assert_eq!(found(), shared, "{part}");
            fs::set_permissions(usual.join(part), fs::Permissions::from_mode(0o700)).unwrap();
            assert_eq!(found(), usual);
        }
    }
}
