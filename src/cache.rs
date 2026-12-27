//! The folder where builds keep compiled parts for the next build.
//!
//! These parts are linked into programs. So nobody else may be able to write there, or they could put their own
//! code into the programs of this user.

use std::env;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

use crate::diagnostics::why;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// A file that no build has used for this long is deleted.
const KEPT: Duration = Duration::from_secs(14 * 24 * 60 * 60);

/// How the names of the files start that builds make in here.
const OWN_FILES: &[&str] = &[
    "c-",
    "calls-",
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
        .get_or_init(|| {
            let found = find(|name| env::var_os(name), &env::temp_dir(), geteuid())?;
            clean_up(&found, SystemTime::now());
            Ok(found)
        })
        .clone()
}

fn find(
    var: impl Fn(&str) -> Option<OsString>,
    shared: &Path,
    user: u32,
) -> Result<PathBuf, String> {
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
    for path in own.into_iter().flatten().map(|path| path.join("kraken")) {
        // For example, the home folder of a service may not exist.
        if make_private(&path, user, false).is_ok() {
            return Ok(path);
        }
    }
    let path = shared.join(format!("kraken-cache-{user}"));
    make_private(&path, user, true)?;
    Ok(path)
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

/// Says if the cache has this file, for a build that will use it. That keeps the file for longer.
pub fn has(file: &Path) -> bool {
    let Ok(about) = fs::metadata(file) else {
        return false;
    };
    let now = SystemTime::now();
    if age(&about, now) > DAY {
        // Not the time of the last reading, because many systems do not write that down.
        let _ = fs::File::open(file).and_then(|f| f.set_modified(now));
    }
    about.is_file()
}

fn age(about: &fs::Metadata, now: SystemTime) -> Duration {
    let changed = about.modified().unwrap_or(now);
    now.duration_since(changed).unwrap_or_default()
}

/// Deletes the files that no build has used for a long time, at most once a day. Another build can do the same at
/// the same moment, so it does not matter if a file is already gone.
fn clean_up(root: &Path, now: SystemTime) {
    let last = root.join("last-cleanup");
    if fs::metadata(&last).is_ok_and(|about| age(&about, now) < DAY) {
        return;
    }
    // Before the work, so that other builds do not start it as well.
    if fs::File::create(&last)
        .and_then(|f| f.set_modified(now))
        .is_err()
    {
        return;
    }
    for folder in [root.to_path_buf(), root.join("shards"), root.join("pch")] {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let name = entry.file_name();
            let own = OWN_FILES
                .iter()
                .any(|start| name.to_string_lossy().starts_with(start));
            let is_old = |path: &Path| {
                fs::symlink_metadata(path).map(|about| about.is_file() && age(&about, now) > KEPT)
            };
            let path = entry.path();
            // clang wants a header with the same time as when it was compiled. So `has` cannot change that, and the
            // header is as old as the compiled one, which has to go first.
            let compiled = path.with_extension("pch");
            let is_header = path.extension().is_some_and(|end| end == "h");
            let old = match is_old(&compiled) {
                Ok(old) if is_header => old,
                _ => is_old(&path).unwrap_or(false),
            };
            if own && old {
                if is_header {
                    let _ = fs::remove_file(&compiled);
                }
                let _ = fs::remove_file(&path);
            }
        }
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
            fs::create_dir_all(&path).unwrap();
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

    #[test]
    fn old_files_are_deleted_once_a_day() {
        let top = TempDir::new("old");
        let now = SystemTime::now();
        let make = |name: &str, days: u32| {
            let path = top.0.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::File::create(&path)
                .unwrap()
                .set_modified(now - DAY * days)
                .unwrap();
            path
        };
        let left = || {
            let mut all = Vec::new();
            for folder in ["", "shards", "pch"] {
                for entry in fs::read_dir(top.0.join(folder)).unwrap() {
                    let entry = entry.unwrap();
                    if entry.file_type().unwrap().is_file() {
                        all.push(entry.file_name().into_string().unwrap());
                    }
                }
            }
            all.sort();
            all
        };
        for name in [
            "runtime-1.o",
            "sqlite3-1.o",
            "sqlite3_src_9_0.c",
            "libawslc-1.a",
            "shards/shard-1.o",
        ] {
            make(name, 15);
        }
        make("shards/tmp_shard_1_9_0.o", 15);
        make("runtime-2.o", 13);
        make("shards/shard-2.o", 13);
        // The header is always old, and clang needs it as long as the compiled one is used.
        make("pch/shared-1.h", 40);
        make("pch/shared-1.pch", 15);
        make("pch/shared-2.h", 40);
        make("pch/shared-2.pch", 2);
        make("pch/shared-3.h", 40);
        // Not from a build.
        make("notes.txt", 40);
        make("libawslc.lock", 40);

        clean_up(&top.0, now);
        let kept = [
            "last-cleanup",
            "libawslc.lock",
            "notes.txt",
            "runtime-2.o",
            "shard-2.o",
            "shared-2.h",
            "shared-2.pch",
        ];
        assert_eq!(left(), kept);

        make("runtime-1.o", 15);
        clean_up(&top.0, now + DAY / 2);
        assert_eq!(left().len(), kept.len() + 1);
        clean_up(&top.0, now + DAY);
        assert!(!top.0.join("runtime-1.o").exists());
    }

    #[test]
    fn a_file_that_is_used_stays() {
        let top = TempDir::new("used");
        let file = top.0.join("runtime-1.o");
        assert!(!has(&file));
        assert!(!has(&top.0));
        let changed = |days: u32| {
            let time = SystemTime::now() - DAY * days;
            fs::File::create(&file).unwrap().set_modified(time).unwrap();
            let before = fs::metadata(&file).unwrap().modified().unwrap();
            assert!(has(&file));
            fs::metadata(&file).unwrap().modified().unwrap() != before
        };
        // Not each time, because a build can use hundreds of files.
        assert!(!changed(0));
        assert!(changed(13));
        clean_up(&top.0, SystemTime::now() + DAY * 13);
        assert!(file.exists());
    }
}
