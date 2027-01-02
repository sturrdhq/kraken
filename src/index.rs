//! `kraken publish` and `kraken search`: the list of libraries on the website.
//!
//! The website only gets the address of a library. It takes everything else out of the repository there, as `kraken add`
//! does, so nobody needs an account. Nothing else in Kraken uses the website: without it, every build works as before.

use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::diagnostics::{self, why_unreadable};
use crate::docs::package;
use crate::git;
use crate::json::Json;
use crate::libraries;
use crate::manifest::{self, From, Manifest, Problem};
use crate::releases;
use crate::store::{Files, Store};
use crate::versions::{Address, Version};

const SITE: &str = "https://kraken.thesunset.live";
/// How long the website can need for a library.
const LONGEST: Duration = Duration::from_secs(120);

/// The libraries that fit these words, one for each line. Without any, the newest ones.
pub fn search(words: &[String]) -> Result<String, String> {
    let words = words.join(" ");
    let found = ask(&format!("/api/packages?q={}", encoded(&words)), None)?;
    let of = |one: &Json, key: &str| shown(one.get(key).as_str().unwrap_or_default());
    let packages: Vec<[String; 2]> =
        found.get("packages").as_arr().iter().map(|one| [format!("{} {}", of(one, "address"), of(one, "version")), of(one, "description")]).collect();
    if packages.is_empty() {
        return Ok(format!("no library fits `{}`\n", shown(&words)));
    }
    let width = packages.iter().map(|[name, _]| name.chars().count()).max().unwrap_or(0);
    let mut out: String = packages.iter().map(|[name, about]| format!("{name:width$}  {about}").trim_end().to_string() + "\n").collect();
    if found.get("more").as_bool() == Some(true) {
        out += &format!("there are more at {SITE}/packages?q={}\n", encoded(&words));
    }
    Ok(out)
}

/// Checks the library in this folder as the website will, and then sends its address there.
pub fn publish(project: &Manifest) -> Result<String, Problem> {
    let file = project.root.join(manifest::FILE);
    let wrong = |message: String, help: Option<String>| Problem::Other { code: "not-published", file: file.display().to_string(), message, help };
    is_ready(project).map_err(|why| wrong(why, None))?;
    // All files are checked, with the tests in them.
    package::in_folder(project)?;
    let kraken = env::current_exe().map_err(|err| wrong(format!("could not start the tests: {err}"), None))?;
    let tests = Command::new(kraken).arg("test").current_dir(manifest::here(&project.root)).stdout(Stdio::null()).status();
    if !tests.is_ok_and(|status| status.success()) {
        return Err(wrong("the tests of this library fail".to_string(), Some("`kraken test` shows more".to_string())));
    }

    let (address, version) = (address_of(project).map_err(|(why, help)| wrong(why, help))?, &project.version);
    let parsed = Version::parse(version).ok_or_else(|| wrong(format!("`{version}` is not a version that `kraken add` can take"), None))?;
    let store = Store::open().map_err(|why| wrong(why, None))?;
    let (commit, files) = match releases::download(&store, &address, &parsed) {
        Ok((content, files)) => (content.commit, files),
        Err(git::Problem::NoTag) => {
            let has_tag = git::own(manifest::here(&project.root), &["rev-parse", "--quiet", "--verify", &format!("refs/tags/v{version}")]).is_some();
            let tag = if has_tag { String::new() } else { format!("git tag v{version} && ") };
            let help = format!("run `{tag}git push origin v{version}`");
            return Err(wrong(format!("there is no tag `v{version}` at {address} yet"), Some(help)));
        }
        Err(git::Problem::Other(why)) => return Err(wrong(why, None)),
    };
    if let Some(path) = other_file(project, &files, &commit)? {
        let help = format!("a version never changes, so raise `version` in `{}`, and push that with a new tag", manifest::FILE);
        return Err(wrong(format!("`{path}` is not the same here as in {version} at {address}"), Some(help)));
    }

    // Nothing else leaves this computer.
    let answer = ask("/api/packages", Some(Json::obj([("address", address.to_string().into())]))).map_err(|why| wrong(why, None))?;
    let page = answer.get("page").as_str().filter(|page| page.starts_with(concat!("https://kraken.thesunset.live", "/"))).map_or(format!("{SITE}/packages/{address}"), shown);
    eprintln!("waiting for {SITE} to read it");
    let started = Instant::now();
    while started.elapsed() < LONGEST {
        thread::sleep(Duration::from_secs(1));
        let now = ask(&format!("/api/packages/state?address={}", encoded(&address.to_string())), None).map_err(|why| wrong(why, None))?;
        let text = |key: &str| now.get(key).as_str().unwrap_or_default();
        match text("state") {
            "failed" => {
                let why = text("error").lines().map(shown).collect::<Vec<_>>().join("\n");
                return Err(wrong(format!("the website can't show {address} {version}: {why}"), None));
            }
            "ready" if !project.about.listed => return Ok(format!("{address} is no longer in the list\n")),
            // It can still be about an older version.
            "ready" if Version::parse(text("version")).is_none_or(|there| there >= parsed) => return Ok(format!("published {address} {version}: {page}\n")),
            _ => {}
        }
    }
    Ok(format!("the website hasn't read {address} {version} yet. In a while, it will be at {page}\n"))
}

/// What everybody wants to know about a library before they use it.
fn is_ready(project: &Manifest) -> Result<(), String> {
    if project.entry.is_some() {
        return Err(format!("`{}` is a program, and only a library can be in the list", project.name));
    }
    let names = at_the_top(project);
    let mut missing = Vec::new();
    for (key, value, example) in [("description", &project.about.description, "Colors for the terminal"), ("license", &project.about.license, "MIT")] {
        if value.trim().is_empty() {
            missing.push(format!("`{key} = \"{example}\"` in `[package]`, with your own text"));
        }
    }
    if !names.iter().any(|name| name.eq_ignore_ascii_case("README.md")) {
        missing.push("a file `README.md` that says what it is for".to_string());
    }
    if !names.iter().any(|name| name.starts_with("LICENSE") || name.starts_with("COPYING")) {
        missing.push("a file `LICENSE` with the whole text of the license".to_string());
    }
    for folder in project.dependencies.iter().filter(|one| matches!(one.from, From::Folder(_))) {
        missing.push(format!("an address for `{}`, which is only a folder on this computer", folder.name));
    }
    match &missing[..] {
        [] => Ok(()),
        [one] => Err(format!("this library can't be published without {one}")),
        _ => Err(format!("this library can't be published without:\n  {}", missing.join("\n  "))),
    }
}

/// The names of all files next to `kraken.toml`.
fn at_the_top(project: &Manifest) -> Vec<String> {
    let all = fs::read_dir(manifest::here(&project.root)).into_iter().flatten().flatten();
    all.filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file())).map(|entry| entry.file_name().to_string_lossy().into_owned()).collect()
}

/// Where the repository of this library is for everybody.
fn address_of(project: &Manifest) -> Result<Address, (String, Option<String>)> {
    let top = git::own(manifest::here(&project.root), &["rev-parse", "--show-toplevel"]).ok_or_else(|| ("this folder is not in a git repository".to_string(), None))?;
    let canonical = |path: &Path| path.canonicalize().ok();
    if canonical(Path::new(&top)) != canonical(manifest::here(&project.root)) {
        return Err((format!("`{}` has to be in the top folder of its repository, which is `{top}`", manifest::FILE), None));
    }
    let origin = git::own(manifest::here(&project.root), &["remote", "get-url", "origin"]).ok_or_else(|| {
        let help = "make a repository at a place such as GitHub, and then run `git remote add origin <its address>`";
        ("this repository has no `origin`, so nobody else can get it".to_string(), Some(help.to_string()))
    })?;
    let typed = Address::typed(&origin).and_then(|address| match &address.ssh_user {
        // Everybody else uses https.
        Some(user) => Address::parse(&address.url().replacen(&format!("ssh://{user}@"), "", 1)),
        None => Ok(address),
    });
    typed.map_err(|why| (format!("`origin` of this repository is `{}`: {why}", shown(&origin)), None))
}

/// The first file that is another one in the version that everybody gets, which is this commit.
fn other_file(project: &Manifest, there: &Files, commit: &str) -> Result<Option<String>, Problem> {
    let (texts, c_files) = libraries::check(project)?;
    let c_files = c_files.iter().filter_map(|file| Some(file.strip_prefix(&project.root).ok()?.to_path_buf()));
    let here = texts.keys().map(|file| PathBuf::from(manifest::SOURCES).join(file)).chain(c_files);
    let mut here: BTreeSet<String> = here.map(|file| file.display().to_string()).collect();
    let top = at_the_top(project);
    here.extend(top.iter().filter(|name| releases::is_license(name)).cloned());
    let is_other = |path: &&String| fs::read(project.root.join(path)).ok().as_ref() != there.get(*path);
    if let Some(path) = here.iter().chain(there.keys()).find(is_other) {
        return Ok(Some(path.clone()));
    }
    // No program needs the text about it, so it isn't in there. Git says if it is the same, unless it doesn't know the commit,
    // because somebody else has made it.
    let git = |args: &[&str]| git::own(manifest::here(&project.root), args);
    if git(&["rev-parse", "--quiet", "--verify", &format!("{commit}^{{commit}}")]).is_none() {
        return Ok(None);
    }
    let is_other = |name: &&String| git(&["hash-object", "--no-filters", "--", name]) != git(&["rev-parse", "--quiet", "--verify", &format!("{commit}:{name}")]);
    Ok(top.iter().filter(|name| name.eq_ignore_ascii_case("README.md")).find(is_other).cloned())
}

/// Asks the website. An error is a sentence for a person.
fn ask(path: &str, send: Option<Json>) -> Result<Json, String> {
    let mut curl = Command::new("curl");
    // With `--disable` in front, no file with settings of the user counts.
    curl.args(["--disable", "--silent", "--show-error", "--proto", "=https", "--connect-timeout", "10", "--max-time", "30", "--max-filesize", "4000000"]);
    curl.args(["--user-agent", concat!("kraken/", env!("CARGO_PKG_VERSION")), "--write-out", "\\n%{http_code}"]);
    if send.is_some() {
        curl.args(["--header", "Content-Type: application/json", "--data-binary", "@-"]);
    }
    curl.args(["--url", &format!("{SITE}{path}")]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut running = curl.spawn().map_err(|err| match err.kind() {
        std::io::ErrorKind::NotFound => format!("`curl` is not installed, and this command needs it. The list is also at {SITE}/packages"),
        _ => format!("could not start `curl`: {}", why_unreadable(&err)),
    })?;
    if let (Some(mut stdin), Some(send)) = (running.stdin.take(), send) {
        // If it ended already, it says why.
        let _ = stdin.write_all(send.to_string().as_bytes());
    }
    let said = running.wait_with_output().map_err(|err| format!("could not use `curl`: {err}"))?;
    if !said.status.success() {
        let why = String::from_utf8_lossy(&said.stderr);
        return Err(format!("could not reach {SITE}: {}", shown(why.trim().trim_start_matches("curl: "))));
    }
    let text = String::from_utf8_lossy(&said.stdout);
    let (body, code) = text.rsplit_once('\n').unwrap_or(("", &text));
    let json = Json::parse(body).ok();
    match (json, code) {
        (Some(json), "200" | "202") => Ok(json),
        (Some(json), _) if json.get("error").as_str().is_some() => Err(json.get("error").as_str().map(shown).unwrap_or_default()),
        _ => Err(format!("{SITE} gave an answer that this Kraken can't read (code {})", shown(code))),
    }
}

/// A text from the website. Nothing in it can change the colours of the terminal or hide something.
fn shown(text: &str) -> String {
    text.chars().map(diagnostics::shown).collect()
}

/// For a place in an address of a page.
fn encoded(text: &str) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_.~/".contains(&b);
    text.bytes().map(|b| if plain(b) { char::from(b).to_string() } else { format!("%{b:02X}") }).collect()
}
