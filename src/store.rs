//! Where the files of libraries from git are on this computer: `libraries` in the cache folder.
//!
//! Each version has a folder that is called like its checksum. Nothing in it changes after that, and every build
//! compares all of it with that checksum. So a file that somebody changed there never becomes part of a program.

use std::collections::BTreeMap;
use std::fs::{self, Permissions};
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use crate::cache;
use crate::diagnostics::why_unreadable;
use crate::lock::{Content, is_checksum};
use crate::sha256::Sha256;
use crate::versions::Release;

/// The files of a library by their path, such as `src/names/list.kr`.
pub type Files = BTreeMap<String, Vec<u8>>;

/// The folder in the cache.
const FOLDER: &str = "libraries";

/// The list of the files, next to them.
const LIST: &str = ".files";

/// How the name of a folder starts while it is being filled.
const NEW: &str = "new-";

/// One line for each file: its own checksum, its length and its path. The checksum of a library is the one of this text.
fn list(files: &Files) -> String {
    let line = |(path, content): (&String, &Vec<u8>)| format!("{} {} {path}\n", sha256(content), content.len());
    "kraken library 1\n".to_string() + &files.iter().map(line).collect::<String>()
}

fn sha256(content: &[u8]) -> String {
    let mut sum = Sha256::new();
    sum.update(content);
    sum.hex_digest()
}

/// The checksum of a library, as in `kraken.lock`.
pub fn checksum(files: &Files) -> String {
    sha256(list(files).as_bytes())
}

/// The folder with all libraries, if this computer has one. This only looks.
pub fn folder_if_there() -> Option<PathBuf> {
    let folder = cache::folder_if_there()?.ok()?.join(FOLDER);
    folder.is_dir().then_some(folder)
}

/// How many libraries are in this folder, and how large they are together.
pub fn size(folder: &Path) -> (usize, u64) {
    let (mut count, mut size) = (0, 0);
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        // Each line of the list has the length of a file. An unfinished download has no list.
        let Ok(list) = fs::read_to_string(entry.path().join(LIST)) else { continue };
        count += 1;
        size += list.lines().filter_map(|line| line.split(' ').nth(1)?.parse::<u64>().ok()).sum::<u64>();
    }
    (count, size)
}

pub struct Store(PathBuf);

impl Store {
    /// Finds the folder in the cache of this user, and makes it if it isn't there.
    pub fn open() -> Result<Store, String> {
        let store = Store(cache::folder()?.join(FOLDER));
        let tags = store.0.join("tags");
        cache::make_folder(&tags).map_err(|err| format!("could not create `{}`: {}", tags.display(), why_unreadable(&err)))?;
        Ok(store)
    }

    /// Where the files of a library are, if they are there.
    pub fn folder_of(&self, checksum: &str) -> PathBuf {
        self.0.join(checksum)
    }

    /// An empty folder for one download, which is deleted with this value.
    pub fn new_folder(&self) -> io::Result<NewFolder> {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        self.delete_old();
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let folder = self.0.join(format!("{NEW}{}-{count}", std::process::id()));
        // Another program can have had the same number before.
        let _ = fs::remove_dir_all(&folder);
        cache::make_folder(&folder)?;
        Ok(NewFolder(folder))
    }

    /// Deletes what a download left behind that was stopped, after a day.
    fn delete_old(&self) {
        for entry in fs::read_dir(&self.0).into_iter().flatten().flatten() {
            let changed = entry.metadata().and_then(|about| about.modified()).ok();
            let age = changed.and_then(|changed| changed.elapsed().ok()).unwrap_or_default();
            if entry.file_name().to_string_lossy().starts_with(NEW) && age > Duration::from_secs(24 * 60 * 60) {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }

    /// Writes the files of a library, and returns their checksum. Another build only ever sees all of them, or nothing.
    pub fn save(&self, files: &Files) -> io::Result<String> {
        let list = list(files);
        let checksum = sha256(list.as_bytes());
        let folder = self.folder_of(&checksum);
        if folder.join(LIST).is_file() {
            return Ok(checksum);
        }
        let new = self.new_folder()?;
        let list = (&LIST.to_string(), &list.into_bytes());
        for (path, content) in files.iter().chain([list]) {
            let path = new.0.join(path);
            if let Some(folder) = path.parent() {
                fs::create_dir_all(folder)?;
            }
            fs::write(&path, content)?;
            fs::set_permissions(&path, Permissions::from_mode(0o444))?;
        }
        match fs::rename(&new.0, &folder) {
            // Another build was faster.
            Err(_) if folder.join(LIST).is_file() => Ok(checksum),
            result => result.map(|()| checksum),
        }
    }

    /// The files of a library, after a comparison with the checksum. None if it isn't there. With `only`, nothing is done
    /// with the other files.
    pub fn read(&self, checksum: &str, only: Option<&str>) -> Result<Option<Files>, String> {
        let folder = self.folder_of(checksum);
        let changed = |what: String| {
            let folder = folder.display();
            Err(format!("{what} in `{folder}`, where nothing changes a file. Look at it, and delete this folder to download it again"))
        };
        let Ok(text) = fs::read(folder.join(LIST)) else {
            return if folder.exists() { changed(format!("the list `{LIST}` is missing")) } else { Ok(None) };
        };
        if sha256(&text) != checksum {
            return changed(format!("the list `{LIST}` was changed"));
        }
        let text = String::from_utf8_lossy(&text).into_owned();
        let mut files = Files::new();
        for line in text.lines().skip(1) {
            let mut parts = line.splitn(3, ' ');
            let (Some(sum), Some(_), Some(path)) = (parts.next(), parts.next(), parts.next()) else {
                return changed(format!("the list `{LIST}` was changed"));
            };
            if only.is_some_and(|only| only != path) {
                continue;
            }
            let Ok(content) = fs::read(folder.join(path)) else {
                return changed(format!("`{path}` can't be read"));
            };
            if sha256(&content) != sum {
                return changed(format!("`{path}` was changed"));
            }
            files.insert(path.to_string(), content);
        }
        if only.is_none()
            && let Some(path) = other_file(&folder, &folder, &files)
        {
            return changed(format!("`{path}` was added"));
        }
        Ok(Some(files))
    }

    /// Writes down that the tag of this version led to this commit, and what its files were.
    pub fn remember(&self, release: &Release, content: &Content) -> io::Result<()> {
        let new = self.new_folder()?;
        let file = new.0.join("tag");
        fs::write(&file, &content.checksum)?;
        fs::rename(file, self.tag_file(release, &content.commit))
    }

    /// The checksum for a commit that the tag of this version led to, when this computer looked. A lock can say
    /// anything, but not that.
    pub fn remembered(&self, release: &Release, commit: &str) -> Option<String> {
        fs::read_to_string(self.tag_file(release, commit)).ok().filter(|checksum| is_checksum(checksum))
    }

    fn tag_file(&self, (address, version): &Release, commit: &str) -> PathBuf {
        self.0.join("tags").join(sha256(format!("{address}\n{version}\n{commit}\n").as_bytes()))
    }
}

/// A file or link in the folder of a library that isn't in its list. Hidden ones don't count: the Finder and some
/// editors leave them behind where somebody only looks at a file, and nothing ever reads them.
fn other_file(top: &Path, folder: &Path, files: &Files) -> Option<String> {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let name = path.strip_prefix(top).unwrap_or(&path).to_string_lossy().into_owned();
        let found = match entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            true => other_file(top, &path, files),
            false => Some(name).filter(|name| !files.contains_key(name)),
        };
        if found.is_some() {
            return found;
        }
    }
    None
}

/// Deleted at the end, also after a mistake.
pub struct NewFolder(pub PathBuf);

impl Drop for NewFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::versions::Version;

    /// A store in a folder of its own.
    struct Own(Store);

    impl Own {
        fn new(name: &str) -> Own {
            let folder = std::env::temp_dir().join(format!("kraken_store_{name}_{}", std::process::id()));
            fs::create_dir_all(folder.join("tags")).expect("a folder");
            Own(Store(folder))
        }
    }

    impl Drop for Own {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0.0);
        }
    }

    fn files() -> Files {
        let all = [("LICENSE", "MIT\n"), ("kraken.toml", "[package]\n"), ("src/c.kr", "pub fn f() {}\n"), ("src/names/n.kr", "")];
        all.iter().map(|(path, text)| (path.to_string(), text.as_bytes().to_vec())).collect()
    }

    #[test]
    fn a_checksum_that_anybody_can_make() {
        // (echo 'kraken library 1'; for f in LICENSE kraken.toml src/c.kr src/names/n.kr; do
        //     echo "$(shasum -a 256 < $f | cut -c1-64) $(wc -c < $f | tr -d ' ') $f"; done) | shasum -a 256
        let store = Own::new("sum");
        assert_eq!(store.0.save(&files()).expect("is saved"), SUM);
    }
    const SUM: &str = "858864a4f02446030d81a2975a250a75e7e93fc535da2ec586deb480a05d87ee";

    #[test]
    fn a_changed_file_is_found() {
        let store = Own::new("changed");
        let store = &store.0;
        let checksum = store.save(&files()).expect("is saved");
        assert_eq!(store.read(&checksum, None), Ok(Some(files())));
        assert_eq!(store.read(&"0".repeat(64), None), Ok(None));
        // The second time, everything is there.
        assert_eq!(store.save(&files()).expect("is saved"), checksum);
        assert_eq!(fs::read_dir(&store.0).expect("a folder").count(), 2, "nothing is left");

        let folder = store.folder_of(&checksum);
        let path = folder.join("src/c.kr");
        assert!(fs::metadata(&path).expect("is there").permissions().readonly());
        let expect = |what: &str| {
            let problem = store.read(&checksum, None).expect_err(what);
            assert!(problem.starts_with(&format!("{what} in `{}`", folder.display())), "{problem}");
        };
        let write = |path: &Path, text: &str| {
            let _ = fs::remove_file(path);
            fs::write(path, text).expect("is written");
        };
        write(&path, "pub fn g() {}\n");
        expect("`src/c.kr` was changed");
        fs::remove_file(&path).expect("is deleted");
        expect("`src/c.kr` can't be read");
        write(&path, "pub fn f() {}\n");
        assert_eq!(store.read(&checksum, None), Ok(Some(files())));
        let other = folder.join("src/names/other.kr");
        write(&other, "");
        expect("`src/names/other.kr` was added");
        fs::remove_file(&other).expect("is deleted");
        std::os::unix::fs::symlink("/tmp", &other).expect("a link");
        expect("`src/names/other.kr` was added");
        fs::remove_file(&other).expect("is deleted");
        // What the Finder and vim leave behind.
        for name in [".DS_Store", "src/.c.kr.swp", "src/names/._n.kr"] {
            write(&folder.join(name), "x");
        }
        assert_eq!(store.read(&checksum, None), Ok(Some(files())));
        // Only one file is compared.
        write(&path, "pub fn g() {}\n");
        let toml = store.read(&checksum, Some("kraken.toml")).expect("is right").expect("is there");
        assert_eq!(toml.into_iter().collect::<Vec<_>>(), [("kraken.toml".to_string(), b"[package]\n".to_vec())]);
        write(&folder.join("kraken.toml"), "[package] \n");
        assert!(store.read(&checksum, Some("kraken.toml")).is_err_and(|why| why.starts_with("`kraken.toml` was changed")));
        let text = fs::read_to_string(folder.join(LIST)).expect("the list");
        write(&folder.join(LIST), &text.replace("14 src/c.kr", "14 src/d.kr"));
        expect("the list `.files` was changed");
        fs::remove_file(folder.join(LIST)).expect("is deleted");
        expect("the list `.files` is missing");
    }

    #[test]
    fn what_a_tag_led_to() {
        let store = Own::new("tags");
        let release = |name: &str, version: &str| (name.to_string(), Version::parse(version).expect("a version"));
        let content = Content { commit: "1".repeat(40), checksum: "a".repeat(64) };
        let one = release("github.com/ada/colors", "1.4.0");
        store.0.remember(&one, &content).expect("is written");
        assert_eq!(store.0.remembered(&one, &content.commit), Some(content.checksum.clone()));
        for other in [release("github.com/ada/colors", "1.4.1"), release("github.com/ada/names", "1.4.0")] {
            assert_eq!(store.0.remembered(&other, &content.commit), None);
        }
        assert_eq!(store.0.remembered(&one, &"2".repeat(40)), None);
    }

    /// Lengths around the size of a block, against `shasum -a 256`.
    #[test]
    fn lengths_of_a_checksum() {
        for (length, sum) in SUMS {
            assert_eq!(sha256(&vec![b'k'; *length]), *sum, "{length}");
        }
    }
    const SUMS: &[(usize, &str)] = &[
        (0, "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"),
        (1, "8254c329a92850f6d539dd376f4816ee2764517da5e0235514af433164480d7a"),
        (55, "94abcc11f65698688ffc2858efb9b3d55f20c579abaad82735ae6817887595f4"),
        (56, "493a700b8fd71c2a186c018e1d3a9b1bebbcec358a13daa67e76a788fddc2e07"),
        (57, "c69529eb452f6d5503a919cd53f87e9bfc4224943a3f6299687696c1fb86576f"),
        (63, "d4bacb34b88e17aabe42b5e49c36ab951d4fe19a13c11410eebbc73265e4edfe"),
        (64, "2519b49bcf69feac270ac3c8631539e8caed4c7e6a62c6cc5511228a61780745"),
        (65, "f39cdc2584758c99cf81c1f41d2572f54e17066afffc9d187aeafe5f7cbe2122"),
        (119, "4faa65f0aeec8078317ebc05630903148e3a809f66bb1b68ce6f50139f0dc051"),
        (120, "64fa0bb88d882a997cac9b2506f0ed5a5003259d2b316815aaff3f1d026c7390"),
        (128, "69cd344d20fee04179a672ea3b2929da884e03975100369c926dedc642b5a364"),
        (1000000, "7eab2f295cd4dce0cc490ca925b6ea40e4e63a0d1dc9e89ba92c111f8ff3ea0f"),
    ];
}
