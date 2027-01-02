//! `kraken lsp`: the language server. Editors start it and talk to it over standard input and
//! output, using the Language Server Protocol.

use std::borrow::Cow;
use std::cell::LazyCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::env;
use std::ffi::OsString;
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, Write};
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process;
use std::sync::mpsc::{self, RecvTimeoutError, TryRecvError};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::thread;

use crate::VERSION;
use crate::analysis::{
    Analysis, BUILTIN_FUNCTIONS, FROM_OWN_BYTES, Kind, METHODS, Method, On, PRIMITIVES, PROBE, Probe,
    Symbol, SymbolId, Ty, Types, in_brackets, list_names, methods_on, params_text, results_text,
};
use crate::ast::{
    ArrayLen, Block, ElseBranch, Expr, ExprKind, FnDecl, FormatPart, FormatSpec, FromPath, Ident,
    Import, ImportKind, Item, Program, SELF, Stmt, StmtKind, TestDecl, TypeExpr, TypeKind,
    TypeLimits, with_c_items,
};
use crate::format::{self, Comment, block_comment_end, format_lines, format_source};
use crate::json::Json;
use crate::lexer;
use crate::lint::{self, Checked, Fix, Lint, Severity};
use crate::lsp_update::{self, News, Updates};
use crate::libraries::{self, Words};
use crate::lock;
use crate::manifest::{self, Problem};
use crate::modules::{self, LoadedFile, Project, Unsaved};
use crate::parser;
use crate::span::{Diagnostic, Label, Span};
use crate::stdlib;
use crate::store;
use crate::token::{Token, TokenKind};

const KEYWORDS: [&str; 23] = [
    "struct", "enum", "fn", "let", "mut", "in", "if", "else", "when", "for", "while", "break",
    "continue", "return", "fails", "fail", "try", "true", "false", "none", "as", "pub", "import",
];

/// Words that start a declaration, but can be names everywhere else.
const DECLARES: [&str; 4] = ["const", "test", "trait", "impl"];

/// Around text over several lines.
const QUOTES: &str = "\"\"\"";

/// What the protocol calls a field in a list of completions.
const FIELD: usize = 5;
/// The same for a variant.
const VARIANT: usize = 20;
/// The same for a trait.
const TRAIT: usize = 8;

/// The largest message we accept, so a broken length can't use up all the memory.
const MAX_MESSAGE: usize = 64 * 1024 * 1024;

/// How many steps a selection can take to the whole file. They are inside each other in the answer, and
/// some editors can't read more than about 128 levels.
const MAX_STEPS: usize = 100;

const TOKEN_TYPES: [&str; 11] = [
    "struct",
    "enum",
    "enumMember",
    "property",
    "function",
    "parameter",
    "variable",
    "method",
    "typeParameter",
    "namespace",
    // Not in the protocol. rust-analyzer uses this name too, so some themes know it.
    "formatSpecifier",
];

/// A sum of thousands of parts is as deep as it is long, and reading it goes that deep. This much is
/// only set aside, and not used until something needs it.
const STACK_SIZE: usize = 256 * 1024 * 1024;

/// Runs until the editor closes the connection. Returns the exit code. `args` are only there if a server starts this
/// program to go on in its place, see `lsp_update`.
pub fn run(args: &[String]) -> i32 {
    let args = args.to_vec();
    // First of all, so that this is really the file that runs here.
    let updates = Updates::new();
    let server = thread::Builder::new().stack_size(STACK_SIZE);
    let server = server.spawn(move || match &args[..] {
        [option, file] if option == lsp_update::TRY => try_to_continue(Path::new(file)),
        [option, file] if option == lsp_update::CONTINUE => match continued(Path::new(file)) {
            Some((server, sent, unread)) => serve(server, updates, sent, unread),
            None => 1,
        },
        _ => serve(Server::new(), updates, Vec::new(), Vec::new()),
    });
    let code = server.map(|server| server.join());
    code.map_or(1, |code| code.unwrap_or(1))
}

/// Answers messages, beginning with the ones in `unread`. `sent` goes to the editor before that.
fn serve(mut server: Server, mut updates: Updates, sent: Vec<Json>, unread: Vec<u8>) -> i32 {
    if send(sent).is_err() {
        return 1;
    }
    // Reading goes on during a check, so that a new message is seen before the next check starts.
    let (sender, messages) = mpsc::channel();
    let pass_on = move |body: String| sender.send(Json::parse(&body)).is_ok();
    let Ok(unread) = lsp_update::read_messages(unread, MAX_MESSAGE, pass_on) else {
        return 1;
    };
    let mut read = VecDeque::new();
    while !server.exit {
        read.extend(messages.try_iter());
        if read.is_empty() && server.unchecked.is_empty() {
            match messages.recv_timeout(updates.wait()) {
                Ok(message) => read.push_back(message),
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {
                    let mut news = updates.look(|| server.state());
                    if news == News::Ready
                        && let Some(state) = server.state()
                    {
                        news = updates.go_on(&state, &unread, || match messages.try_recv() {
                            Ok(message) => {
                                read.push_back(message);
                                false
                            }
                            Err(error) => error == TryRecvError::Empty,
                        });
                    }
                    if let News::Tell(text) = news
                        && send([warning(&text)]).is_err()
                    {
                        return 1;
                    }
                }
            }
            continue;
        }
        let replies = match read.pop_front() {
            Some(Ok(message)) => match read.front() {
                Some(Ok(next)) if is_replaced(&message, next) => continue,
                _ => server.handle(&message),
            },
            Some(Err(err)) => vec![error_reply(&Json::Null, -32700, &err)],
            None => server.check_next().into_iter().collect(),
        };
        if send(replies.into_iter().chain(server.refresh())).is_err() {
            return 1;
        }
    }
    // Leaving without a `shutdown` request first is an error in the protocol.
    i32::from(!server.shutdown)
}

fn send(messages: impl IntoIterator<Item = Json>) -> io::Result<()> {
    let mut out = io::stdout().lock();
    for message in messages {
        let text = message.to_string();
        write!(out, "Content-Length: {}\r\n\r\n{text}", text.len())?;
        out.flush()?;
    }
    Ok(())
}

/// A warning that the editor shows. Not every editor shows a text that is less than that.
fn warning(text: &str) -> Json {
    notification("window/showMessage", Json::obj([("type", 2.into()), ("message", text.into())]))
}

/// A line for the log of the editor.
fn log_line(text: &str) -> Json {
    notification("window/logMessage", Json::obj([("type", 3.into()), ("message", text.into())]))
}

/// The server that another program was before, what the editor should get now, and what isn't read yet.
fn continued(file: &Path) -> Option<(Server, Vec<Json>, Vec<u8>)> {
    let (state, unread) = lsp_update::read_handover(file).ok()?;
    let (server, mut sent) = Server::from_state(&Json::parse(&state).ok()?);
    sent.push(log_line(&format!("Kraken was installed again. The language server goes on as kraken {VERSION}.")));
    Some((server, sent, unread))
}

/// Finds out if this program could go on with such a state, and prints the answer.
fn try_to_continue(file: &Path) -> i32 {
    let state = lsp_update::read_handover(file).ok().and_then(|(state, _)| Json::parse(&state).ok());
    let Some(state) = state else {
        return 1;
    };
    // An editor asks only once what the server can do, so what it was told has to stay true.
    let (server, _) = Server::from_state(&state);
    let is_true = includes(&server.introduction(), state.get("introduced"));
    println!("{}", if is_true { lsp_update::CAN_CONTINUE } else { lsp_update::NEEDS_RESTART });
    0
}

/// True if everything in `old` is still in `new`. Only objects can have more than before: in a list, such as the kinds of
/// colours, each place has a meaning.
fn includes(new: &Json, old: &Json) -> bool {
    match (new, old) {
        (Json::Obj(_), Json::Obj(old)) => old.iter().all(|(key, old)| includes(new.get(key), old)),
        _ => new == old,
    }
}

/// True if the next message has a newer text for the same file, so that nobody needs this one.
fn is_replaced(message: &Json, next: &Json) -> bool {
    let changed = |message: &Json| {
        let is_change = message.get("method").as_str() == Some("textDocument/didChange");
        let document = message.get("params").get("textDocument");
        let uri = document.get("uri").as_str().map(String::from);
        uri.filter(|_| is_change)
    };
    changed(message).is_some_and(|uri| changed(next) == Some(uri))
}

fn error_reply(id: &Json, code: i32, message: &str) -> Json {
    let error = Json::obj([
        ("code", Json::Num(f64::from(code))),
        ("message", message.into()),
    ]);
    Json::obj([
        ("jsonrpc", "2.0".into()),
        ("id", id.clone()),
        ("error", error),
    ])
}

fn notification(method: &str, params: Json) -> Json {
    Json::obj([
        ("jsonrpc", "2.0".into()),
        ("method", method.into()),
        ("params", params),
    ])
}

#[derive(Default)]
struct Server {
    docs: HashMap<String, Doc>,
    open: OpenFiles,
    /// The open files that use a file with a new text, and haven't been checked again yet.
    unchecked: BTreeSet<String>,
    /// The mistakes that the editor shows in the `kraken.toml` of each folder.
    manifests: BTreeMap<PathBuf, Vec<Json>>,
    compared: Compared,
    /// True when the editor can tell which files changed on the disk.
    watches: bool,
    /// True when the editor understands `$1` placeholders in completions.
    snippets: bool,
    /// True when it shows the text next to a completion as markdown.
    markdown: bool,
    /// True when it can be told to ask for the types of variables again.
    refreshes: bool,
    /// The same for the buttons above `main` and the tests.
    refreshes_buttons: bool,
    /// True if a file was checked again, and the editor may still show the types from before that.
    has_new_types: bool,
    /// How many times the editor was told to ask again.
    refreshed: usize,
    /// What the editor said about itself in `initialize`.
    editor: Option<Json>,
    /// What the editor was told about this server then, maybe by an earlier program.
    introduced: Option<Json>,
    /// True once the editor also sent `initialized`.
    is_ready: bool,
    shutdown: bool,
    exit: bool,
}

/// The files that are open in the editor. Their text can be newer than what is on the disk.
#[derive(Default)]
struct OpenFiles {
    texts: Unsaved,
    /// How the editor writes the address of each file.
    uris: HashMap<PathBuf, String>,
    library: Library,
}

impl OpenFiles {
    /// The address of a file, the way the editor writes it.
    fn address(&self, path: &Path) -> String {
        let path = &self.place_of(path);
        self.uris.get(path).cloned().unwrap_or_else(|| uri_of(path))
    }

    /// Where a file is on the disk, with only one answer for each file of the standard library.
    fn place_of(&self, path: &Path) -> PathBuf {
        let copy = self.library.copy_of(path);
        copy.unwrap_or_else(|| path.to_path_buf())
    }

    /// True for a file of the standard library, or of a library from git. What it does is worth reading, but nobody can
    /// change it.
    fn is_library(&self, uri: &str) -> bool {
        path_of(uri).is_some_and(|path| self.library.has(&path))
    }
}

/// Where the files of the standard library are for the loader. They are part of this program, so there
/// is no such folder.
const IN_PROGRAM: &str = "<std>";

/// The top folder of a program is the one with a `main.kr`, so the copies need one too.
const LIBRARY_MAIN: &str = "\
// This folder has copies of Kraken's standard library, so an editor can show them.
// Changing them does nothing: the library itself is part of the `kraken` program.
fn main() {}
";

/// Copies of the standard library on the disk, because an editor can't open a file that is only part
/// of this program.
#[derive(Default)]
struct Library {
    /// None if there is nowhere to put them.
    folder: Option<PathBuf>,
    /// True once every copy was compared with the library, or false if they can't be written.
    is_written: OnceLock<bool>,
}

impl Library {
    fn inside(cache: Option<PathBuf>) -> Library {
        let name = folder_name(library_files());
        Library {
            folder: cache.map(|cache| real_path(&cache.join("kraken").join(name))),
            is_written: OnceLock::new(),
        }
    }

    /// The copy of a file of the standard library. The file can also be a copy itself, but written in
    /// another way. None for every other file.
    fn copy_of(&self, path: &Path) -> Option<PathBuf> {
        let folder = self.folder.as_ref()?;
        let Ok(file) = path.strip_prefix(IN_PROGRAM) else {
            return self.as_copy(path);
        };
        let copy = folder.join(file);
        let write = || write_library(folder).is_ok();
        // Someone can empty the cache while the editor is open.
        let is_there = *self.is_written.get_or_init(write) && (copy.is_file() || write());
        is_there.then_some(copy)
    }

    /// True for a file of the standard library, for the copy of one, and for a file that was downloaded.
    fn has(&self, path: &Path) -> bool {
        path.starts_with(IN_PROGRAM) || self.as_copy(path).is_some() || self.is_older(path) || is_download(path)
    }

    /// True for a copy that another version of `kraken` made. It can still be open after an installation.
    fn is_older(&self, path: &Path) -> bool {
        let copies = self.folder.as_ref().and_then(|folder| folder.parent());
        let inside = copies.and_then(|copies| path.strip_prefix(copies).ok()?.iter().next()?.to_str());
        inside.is_some_and(|folder| folder.starts_with("std-"))
    }

    /// The real path of a copy. An editor can also come to it through a link, such as `/tmp` on a Mac.
    fn as_copy(&self, path: &Path) -> Option<PathBuf> {
        let folder = self.folder.as_ref()?;
        if path.starts_with(folder) {
            return Some(path.to_path_buf());
        }
        // Looking for links takes time, and this is asked about every file.
        if !path.iter().any(|part| Some(part) == folder.file_name()) {
            return None;
        }
        Some(real_path(path)).filter(|path| path.starts_with(folder))
    }
}

/// True for a file of a library from git, in the folder with all downloads.
fn is_download(path: &Path) -> bool {
    let folder = store::folder_if_there();
    folder.is_some_and(|folder| path.starts_with(&folder) || real_path(path).starts_with(real_path(&folder)))
}

/// The path without any links. The last parts of it don't have to be there yet.
fn real_path(path: &Path) -> PathBuf {
    let real = path.ancestors().find_map(|folder| {
        let rest = path.strip_prefix(folder).ok()?;
        Some(fs::canonicalize(folder).ok()?.join(rest))
    });
    // Without this, a path that is there would end with a `/`.
    real.map_or_else(|| path.to_path_buf(), |path| path.components().collect())
}

/// The name of the folder says what is in it, so another version of the library gets its own.
fn folder_name(files: impl Iterator<Item = [&'static str; 3]>) -> String {
    let mut hasher = DefaultHasher::new();
    LIBRARY_MAIN.hash(&mut hasher);
    files.for_each(|file| file.hash(&mut hasher));
    format!("std-{:016x}", hasher.finish())
}

/// A module of the standard library, for a program that doesn't import it yet.
struct LibraryModule {
    /// `std/http`
    path: String,
    programs: Vec<Program>,
    doc: String,
}

fn library_modules() -> &'static [LibraryModule] {
    static MODULES: OnceLock<Vec<LibraryModule>> = OnceLock::new();
    MODULES.get_or_init(|| {
        let read = |module: &str| {
            let path = format!("std/{module}");
            let programs = stdlib::files(module).map(|(_, text)| {
                let (tokens, _) = lexer::lex_with_recovery(text);
                parser::parse_with_recovery(&tokens).0
            });
            let programs: Vec<Program> = programs.collect();
            let files = stdlib::files(module).zip(&programs);
            let files = files.map(|((name, text), program)| {
                (name.trim_end_matches(".kr").into(), text, program)
            });
            let doc = about_module(&path, files);
            LibraryModule {
                path,
                programs,
                doc,
            }
        };
        stdlib::module_names().into_iter().map(read).collect()
    })
}

/// What the editor says about a module: the comment at the start of its main file, if it isn't about
/// the first item there, and the names that other modules can use. The files come with their names.
fn about_module<'a>(
    path: &str,
    files: impl Iterator<Item = (Cow<'a, str>, &'a str, &'a Program)>,
) -> String {
    let own_name = path.rsplit('/').next();
    let mut names: Vec<&str> = Vec::new();
    let mut doc = String::new();
    for (name, text, program) in files {
        names.extend(with_c_items(&program.items).filter_map(public_name));
        if Some(&name[..]) == own_name {
            doc = comment_at_the_start(text);
        }
    }
    names.sort_unstable();
    if names.is_empty() {
        return doc;
    }
    let names: Vec<String> = names.iter().map(|name| format!("`{name}`")).collect();
    let gap = if doc.is_empty() { "" } else { "\n\n" };
    format!("{doc}{gap}Has {}.", names.join(", "))
}

/// The comment at the start of a file, if there is an empty line after it. If its first lines start
/// with `///`, the rest isn't for the users of the module.
pub fn comment_at_the_start(text: &str) -> String {
    let text = text.trim_start_matches('\u{FEFF}');
    let is_comment = |line: &&str| line.starts_with("//");
    let lines: Vec<&str> = text.lines().take_while(is_comment).collect();
    let after = text.lines().nth(lines.len());
    if after.is_some_and(|line| !line.trim().is_empty()) {
        return String::new();
    }
    let is_doc = lines.first().is_some_and(|line| line.starts_with("///"));
    let lines = lines.into_iter();
    let lines = lines.take_while(|line| !is_doc || line.starts_with("///"));
    lines.map(comment_text).collect::<Vec<_>>().join("\n")
}

/// A line of a comment without its `//`. The space at the start of every line says nothing, but more
/// of them do in a list.
fn comment_text(line: &str) -> &str {
    let text = line.trim_start_matches('/');
    text.strip_prefix(' ').unwrap_or(text)
}

/// The name of an item that other modules can use.
fn public_name(item: &Item) -> Option<&str> {
    let (name, is_pub) = match item {
        Item::Struct(s) => (&s.name, s.is_pub),
        Item::Enum(e) => (&e.name, e.is_pub),
        Item::Fn(f) => (&f.name, f.is_pub),
        Item::Const(c) => (&c.name, c.is_pub),
        Item::Trait(t) => (&t.name, t.is_pub),
        Item::Test(_) | Item::Extern(_) | Item::Impl(_) => return None,
    };
    is_pub.then_some(&name.name[..])
}

/// The module, the name and the text of every file.
fn library_files() -> impl Iterator<Item = [&'static str; 3]> {
    let modules = stdlib::module_names().into_iter();
    modules.flat_map(|module| stdlib::files(module).map(move |(name, text)| [module, name, text]))
}

/// Writes every file of the standard library that isn't there yet, or that someone changed.
fn write_library(folder: &Path) -> io::Result<()> {
    write_copy(&folder.join("main.kr"), LIBRARY_MAIN)?;
    library_files()
        .try_for_each(|[module, name, text]| write_copy(&folder.join(module).join(name), text))
}

fn write_copy(path: &Path, text: &str) -> io::Result<()> {
    if fs::read(path).is_ok_and(|old| old == text.as_bytes()) {
        return Ok(());
    }
    fs::create_dir_all(path.parent().unwrap_or(path))?;
    // Another editor can read the file at this moment, so it gets its name when it is complete.
    let unfinished = path.with_extension(format!("{}.new", process::id()));
    let write = || {
        fs::write(&unfinished, text)?;
        let mut permissions = fs::metadata(&unfinished)?.permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&unfinished, permissions)?;
        fs::rename(&unfinished, path)
    };
    write().inspect_err(|_| _ = fs::remove_file(&unfinished))
}

/// The folder for files that a program can make again.
fn cache_folder(system: &str, variable: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let folder = |name: &str| {
        let path = variable(name).map(PathBuf::from);
        path.filter(|path| path.is_absolute())
    };
    let usual = || match system {
        "macos" => Some(folder("HOME")?.join("Library/Caches")),
        "windows" => folder("LOCALAPPDATA"),
        _ => Some(folder("HOME")?.join(".cache")),
    };
    folder("XDG_CACHE_HOME").or_else(usual)
}

const MANIFEST: &str = "kraken.toml";

/// The closest folder around a file with a `kraken.toml`.
fn project_folder(file: &Path) -> Option<PathBuf> {
    let mut folders = file.ancestors().skip(1);
    let found = folders.find(|folder| folder.join(MANIFEST).is_file());
    found.map(Path::to_path_buf)
}

/// What is wrong with the `kraken.toml` in this folder. Every command of `kraken` that works on the
/// whole project stops at these mistakes.
fn manifest_problems(folder: &Path) -> Vec<Json> {
    let problem = |text: &Text, mistake: Diagnostic| {
        // Everything that is wrong here is in this folder, so its name says nothing.
        let own = |text: &str| text.replace(&format!("{}/", folder.display()), "");
        let labels = mistake.labels.iter();
        let (here, others): (Vec<_>, Vec<_>) = labels.partition(|l| l.span == mistake.span);
        let mut lines = vec![own(&mistake.message)];
        lines.extend(here.into_iter().map(|label| label.message.clone()));
        let help = mistake.help.iter();
        lines.extend(help.map(|help| format!("help: {}", own(help))));
        let related = others.into_iter().map(|label| {
            Json::obj([
                ("location", text.location(label.span)),
                ("message", label.message.as_str().into()),
            ])
        });
        let related: Vec<Json> = related.collect();
        let place = text.location(mistake.span);
        Json::obj([
            ("range", place.get("range").clone()),
            ("severity", 1.into()),
            ("source", "kraken".into()),
            ("message", lines.join("\n").into()),
            ("relatedInformation", related.into()),
        ])
    };
    let uri = uri_of(&folder.join(MANIFEST));
    match manifest::load(folder.to_path_buf()) {
        Ok(project) => {
            let own = if project.entry.is_none() { libraries::check(&project).err() } else { None };
            let in_library = || libraries::of(&project).err();
            let Some((word, problem_there)) = own.map(|problem| (String::new(), problem)).or_else(in_library) else {
                return Vec::new();
            };
            // The mistake is in another file, so this only says where.
            let src = fs::read_to_string(folder.join(MANIFEST)).unwrap_or_default();
            let line = project.dependencies.iter().find(|one| one.name == word).map(|one| one.span);
            let mistake = Diagnostic::error(problem_there.message(), line.unwrap_or(Span::new(0, 0)));
            vec![problem(&Text::new(uri, src, 0), mistake)]
        }
        Err(Problem::InManifest(project, mistakes)) => {
            let text = Text::new(uri, project.files[0].source.src.clone(), 0);
            mistakes.into_iter().map(|m| problem(&text, m)).collect()
        }
        Err(Problem::Other { message, help, .. }) => {
            let mut mistake = Diagnostic::error(message, Span::new(0, 0));
            mistake.help = help;
            vec![problem(&Text::new(uri, String::new(), 0), mistake)]
        }
    }
}

/// What `Project::more_than_in_lock` found, by the files of the libraries from git and what the lock says about them. The
/// folder of each has its checksum in the name, so the same path always has the same text.
type Compared = HashMap<String, Vec<(usize, Diagnostic)>>;

const MAX_COMPARED: usize = 50;

/// Asks the editor to tell when a `kraken.toml` or a `kraken.lock` changes, because they are not open as Kraken code.
fn watch_manifests() -> Json {
    let watcher = |name: &str| Json::obj([("globPattern", format!("**/{name}").as_str().into())]);
    let watchers = vec![watcher(MANIFEST), watcher(lock::FILE)];
    let registration = Json::obj([
        ("id", "manifests".into()),
        ("method", "workspace/didChangeWatchedFiles".into()),
        (
            "registerOptions",
            Json::obj([("watchers", watchers.into())]),
        ),
    ]);
    let params = Json::obj([("registrations", vec![registration].into())]);
    Json::obj([
        ("jsonrpc", "2.0".into()),
        ("id", "watch manifests".into()),
        ("method", "client/registerCapability".into()),
        ("params", params),
    ])
}

type Reply = Result<Json, (i32, String)>;

/// One way to repair a mistake: its title, and each place that changes with its new text.
type Way = (String, Vec<(Span, String)>);

impl Server {
    fn new() -> Server {
        let mut server = Server::default();
        server.open.library = Library::inside(cache_folder(env::consts::OS, |name| env::var_os(name)));
        server
    }

    /// What this program tells the editor about itself. The version isn't in it, because it is only for people.
    fn introduction(&self) -> Json {
        let watches = if self.watches { watch_manifests() } else { Json::Null };
        Json::obj([("can", capabilities().get("capabilities").clone()), ("watches", watches)])
    }

    /// Everything that a new program needs to go on with this connection. None if that isn't possible at the moment.
    fn state(&self) -> Option<String> {
        let editor = self.editor.as_ref().filter(|_| self.is_ready && !self.shutdown)?;
        let file = |uri: &str, text: &str| Json::obj([("uri", uri.into()), ("text", text.into())]);
        let mut open: Vec<(&str, &str)> = self.docs.iter().map(|(uri, doc)| (&uri[..], &doc.text.src[..])).collect();
        // The ones that can't be read by this program, because of a bug, are only here.
        for (path, text) in &self.open.texts {
            let uri = self.open.uris.get(&self.open.place_of(path));
            open.extend(uri.filter(|uri| !self.docs.contains_key(*uri)).map(|uri| (&uri[..], &text[..])));
        }
        open.sort_unstable();
        let open: Vec<Json> = open.into_iter().map(|(uri, text)| file(uri, text)).collect();
        let manifests = self.manifests.iter().filter(|(_, problems)| !problems.is_empty());
        let manifests: Vec<Json> = manifests.map(|(folder, _)| uri_of(folder).into()).collect();
        let state = Json::obj([
            ("editor", editor.clone()),
            ("introduced", self.introduced.clone()?),
            ("open", open.into()),
            ("manifests", manifests.into()),
            ("refreshed", self.refreshed.into()),
        ]);
        Some(state.to_string())
    }

    /// The server with such a state, and what the editor should show now.
    fn from_state(state: &Json) -> (Server, Vec<Json>) {
        let mut server = Server::new();
        let editor = state.get("editor");
        _ = server.request("initialize", editor);
        server.introduced = Some(state.get("introduced").clone());
        server.is_ready = true;
        server.refreshed = state.get("refreshed").as_usize().unwrap_or(0);
        // The program before could have found other mistakes in there, so all of them are sent again.
        let mut sent = Vec::new();
        for folder in state.get("manifests").as_arr().iter().filter_map(|uri| path_of(uri.as_str()?)) {
            sent.push(publish(&uri_of(&folder.join(MANIFEST)), Vec::new()));
        }
        let open = state.get("open").as_arr().iter();
        let open: Vec<(&str, &str)> = open.filter_map(|file| Some((file.get("uri").as_str()?, file.get("text").as_str()?))).collect();
        // Each file is checked with the newest text of every other one.
        for (uri, text) in &open {
            server.remember(uri, text);
        }
        for (uri, text) in &open {
            sent.push(server.check(uri, text.to_string()));
        }
        sent.extend(server.check_manifests());
        sent.extend(server.ask_for_buttons());
        server.has_new_types = true;
        sent.extend(server.refresh());
        (server, sent)
    }

    /// Notes the newest text of a file for every other one that uses it.
    fn remember(&mut self, uri: &str, text: &str) {
        if let Some(path) = path_of(uri) {
            let place = self.open.place_of(&path);
            self.open.texts.insert(path, text.to_string());
            self.open.uris.insert(place, uri.to_string());
        }
    }

    /// Handles one message and returns everything to send back.
    fn handle(&mut self, message: &Json) -> Vec<Json> {
        let method = message.get("method").as_str().unwrap_or_default();
        let id = message.get("id");
        let params = message.get("params");
        // After `shutdown`, the editor only waits for the answer and then sends `exit`.
        if id.is_null() {
            return match self.shutdown && method != "exit" {
                true => Vec::new(),
                false => self.notified(method, params),
            };
        }
        if method.is_empty() {
            // The answer to `refresh` or `watch_manifests`, which says nothing new.
            return Vec::new();
        }
        if self.shutdown {
            return vec![error_reply(id, -32600, "the server is shutting down")];
        }
        // What is known about a file has to fit the newest text of every other file.
        let uri = params.get("textDocument").get("uri").as_str();
        let checked = uri.and_then(|uri| self.unchecked.take(uri));
        let checked = checked.and_then(|uri| self.check_again(&uri));
        // A bug in one request shouldn't take the whole server down.
        let reply = panic::catch_unwind(AssertUnwindSafe(|| self.request(method, params)))
            .unwrap_or_else(|_| Err((-32603, format!("`{method}` crashed"))));
        let reply = match reply {
            Ok(result) => Json::obj([
                ("jsonrpc", "2.0".into()),
                ("id", id.clone()),
                ("result", result),
            ]),
            Err((code, text)) => error_reply(id, code, &text),
        };
        std::iter::once(reply).chain(checked).collect()
    }

    fn notified(&mut self, method: &str, params: &Json) -> Vec<Json> {
        match method {
            "exit" => self.exit = true,
            "initialized" => {
                self.is_ready = true;
                return if self.watches { vec![watch_manifests()] } else { Vec::new() };
            }
            "workspace/didChangeWatchedFiles" => return self.manifests_changed(params),
            // The file can be the `entry` that a project was missing.
            "textDocument/didSave" => {
                let mut sent = self.check_manifests();
                if !sent.is_empty() {
                    sent.extend(self.ask_for_buttons());
                }
                return sent;
            }
            _ => {}
        }
        let document = params.get("textDocument");
        let Some(uri) = document.get("uri").as_str() else {
            return Vec::new();
        };
        let path = path_of(uri);
        let text = match method {
            "textDocument/didOpen" => document.get("text").as_str(),
            // We ask for the whole text on every change, so the last change is the full file.
            "textDocument/didChange" => params
                .get("contentChanges")
                .as_arr()
                .last()
                .and_then(|c| c.get("text").as_str()),
            "textDocument/didClose" => {
                self.docs.remove(uri);
                self.unchecked.remove(uri);
                if let Some(path) = path {
                    self.open.texts.remove(&path);
                    self.open.uris.remove(&self.open.place_of(&path));
                    self.check_others_later(uri, &path, true);
                }
                let mut sent = vec![publish(uri, Vec::new())];
                sent.extend(self.check_manifests());
                return sent;
            }
            _ => None,
        };
        let Some(text) = text else {
            return Vec::new();
        };
        self.remember(uri, text);
        self.unchecked.remove(uri);
        let mut sent = vec![self.check(uri, text.to_string())];
        if let Some(path) = path {
            self.check_others_later(uri, &path, method == "textDocument/didOpen");
        }
        sent.extend(self.check_manifests());
        sent
    }

    /// The `entry` of a project decides where its imports start and what its "Run" button does.
    fn manifests_changed(&mut self, params: &Json) -> Vec<Json> {
        let changes = params.get("changes").as_arr().iter();
        let changed = changes.filter_map(|change| path_of(change.get("uri").as_str()?));
        // Both can be written in another way, such as `/tmp` and `/private/tmp`.
        let folders: Vec<PathBuf> = changed
            .filter(|path| path.ends_with(MANIFEST) || path.ends_with(lock::FILE))
            .filter_map(|path| Some(real_path(path.parent()?)))
            .collect();
        let is_inside = |uri: &&String| {
            let path = path_of(uri).map(|path| real_path(&path));
            path.is_some_and(|path| folders.iter().any(|folder| path.starts_with(folder)))
        };
        let has_changed = |library: &libraries::Library| folders.contains(&real_path(&library.folder));
        let uses_library = |doc: &Doc| {
            let mut projects = doc.project.iter();
            projects.any(|project| project.library_problem.is_some() || project.libraries.iter().any(has_changed))
        };
        let changed = self.docs.iter().filter(|(uri, doc)| is_inside(uri) || uses_library(doc));
        let inside: Vec<String> = changed.map(|(uri, _)| uri.clone()).collect();
        let mut sent = self.check_manifests();
        if !inside.is_empty() || !sent.is_empty() {
            sent.extend(self.ask_for_buttons());
        }
        self.unchecked.extend(inside);
        sent
    }

    /// Lets the editor ask for the buttons again, if it knows how.
    fn ask_for_buttons(&mut self) -> Option<Json> {
        self.refreshes_buttons.then(|| self.ask_again("codeLens"))
    }

    /// Reads the `kraken.toml` of every project with an open file. Returns the messages for the ones
    /// with other mistakes than before.
    fn check_manifests(&mut self) -> Vec<Json> {
        let paths = self.open.texts.keys();
        let own = paths.filter(|path| !self.open.library.has(path));
        let folders: BTreeSet<PathBuf> = own.filter_map(|path| project_folder(path)).collect();
        let now = folders.into_iter().map(|folder| {
            let problems = manifest_problems(&folder);
            (folder, problems)
        });
        let before = std::mem::replace(&mut self.manifests, now.collect());
        let gone = before.keys().filter(|f| !self.manifests.contains_key(*f));
        let gone = gone.map(|folder| (folder, Vec::new()));
        let now = self.manifests.iter().map(|(f, found)| (f, found.clone()));
        now.chain(gone)
            .filter(|(folder, found)| before.get(*folder).map_or(&[][..], |old| old) != &found[..])
            .map(|(folder, found)| publish(&uri_of(&folder.join(MANIFEST)), found))
            .collect()
    }

    /// Reads a file again and returns the message with its problems.
    fn check(&mut self, uri: &str, text: String) -> Json {
        let open = &self.open;
        let checked = panic::catch_unwind(AssertUnwindSafe(|| {
            let mut doc = Doc::open(uri, text, open, Reach::Module);
            doc.earlier = self.docs.get(uri).and_then(Doc::last_check);
            let problems = match open.is_library(uri) {
                true => Vec::new(),
                false => [doc.problems(), doc.hidden_by_lock(&mut self.compared)].concat(),
            };
            (doc, problems)
        }));
        match checked {
            Ok((doc, problems)) => {
                self.docs.insert(uri.to_string(), doc);
                publish(uri, problems)
            }
            Err(_) => {
                self.docs.remove(uri);
                publish(uri, Vec::new())
            }
        }
    }

    /// Remembers which other open files use this one. A file that was opened or closed could be new,
    /// or gone, so then this means every file of the same program.
    fn check_others_later(&mut self, uri: &str, path: &Path, any: bool) {
        let uses = |doc: &Doc| {
            doc.project.as_ref().is_some_and(|project| {
                let mut folders = project.libraries.iter().map(|library| &library.folder).chain([&project.top]);
                (any && folders.any(|folder| path.starts_with(folder)))
                    || project.files.iter().any(|file| file.path == path)
            })
        };
        let docs = self.docs.iter();
        let others = docs.filter(|(other, doc)| *other != uri && uses(doc));
        self.unchecked.extend(others.map(|(uri, _)| uri.clone()));
    }

    /// Checks one of the files that still have to be checked again.
    fn check_next(&mut self) -> Option<Json> {
        let uri = self.unchecked.pop_first()?;
        self.check_again(&uri)
    }

    fn check_again(&mut self, uri: &str) -> Option<Json> {
        let text = self.docs.get(uri)?.text.src.clone();
        self.has_new_types = true;
        Some(self.check(uri, text))
    }

    /// Tells the editor to ask for the types of variables again, once every file is checked. By itself
    /// it only does that for the file that changes.
    fn refresh(&mut self) -> Option<Json> {
        if !self.refreshes || !self.unchecked.is_empty() || !self.has_new_types {
            return None;
        }
        self.has_new_types = false;
        Some(self.ask_again("inlayHint"))
    }

    /// Tells the editor that what it knows is old.
    fn ask_again(&mut self, what: &str) -> Json {
        self.refreshed += 1;
        Json::obj([
            ("jsonrpc", "2.0".into()),
            ("id", format!("refresh {}", self.refreshed).into()),
            ("method", format!("workspace/{what}/refresh").into()),
        ])
    }

    /// The structs, enums, functions, fields and variants with a name like this one, in every file of
    /// the programs that have an open file.
    fn symbols(&self, query: &str) -> Json {
        let mut uris: Vec<&String> = self.docs.keys().collect();
        uris.sort_by_key(|uri| (uri.matches('/').count(), *uri));
        let mut found = Vec::new();
        let mut read: HashSet<PathBuf> = HashSet::new();
        for uri in uris {
            let path = path_of(uri);
            let place = path.as_ref().map(|path| self.open.place_of(path));
            if place.is_some_and(|path| read.contains(&path)) {
                continue;
            }
            let project = path.and_then(|path| modules::load_all(&path, &self.open.texts).ok());
            let Some(project) = project else {
                let doc = &self.docs[uri];
                let names = declared(&doc.program, query);
                found.extend(names.map(|d| d.entry(&doc.text, "")));
                continue;
            };
            for file in project.files {
                let path = self.open.place_of(&file.path);
                if !read.insert(path.clone()) {
                    continue;
                }
                let mut names = declared(&file.program, query).peekable();
                if names.peek().is_none() {
                    continue;
                }
                let text = Text::new(self.open.address(&path), file.source.src, file.start);
                let module = project.modules[file.module].shown();
                found.extend(names.map(|d| d.entry(&text, module)));
            }
        }
        found.sort_by(|(a, _), (b, _)| a.cmp(b));
        found.truncate(MAX_SYMBOLS);
        let entries = found.into_iter().map(|(_, entry)| entry);
        entries.collect::<Vec<_>>().into()
    }

    /// The calls of a function, or the ones inside it. `item` is what an earlier reply said about it.
    fn calls(&self, item: &Json, incoming: bool) -> Json {
        let own = item.get("uri").as_str();
        // The program of the file where someone asked first. Opened by itself, a file could belong to
        // a smaller program, which can't tell who else calls it.
        let first = item.get("data").as_str().filter(|_| own.is_some());
        let mut places = first.into_iter().chain(own);
        let calls = places.find_map(|uri| {
            let doc = self.read(uri, Reach::Module)?;
            let id = doc.function_in(item)?;
            let reach = doc.reach_of_calls(id, incoming);
            let (doc, id) = match reach > Reach::Module && doc.project.is_some() {
                true => {
                    let doc = self.read(uri, reach)?;
                    let id = doc.function_in(item)?;
                    (doc, id)
                }
                false => (doc, id),
            };
            Some(doc.calls(id, incoming))
        });
        calls.map_or(Json::Null, |calls| calls.into())
    }

    /// Reads a file with the newest text of every open file. It doesn't have to be open itself.
    fn read(&self, uri: &str, reach: Reach) -> Option<Doc> {
        let text = match self.docs.get(uri) {
            Some(doc) => doc.text.src.clone(),
            None => {
                let path = path_of(uri)?;
                let open = self.open.texts.get(&path).cloned();
                open.or_else(|| fs::read_to_string(&path).ok())?
            }
        };
        Some(Doc::open(uri, text, &self.open, reach))
    }

    fn request(&mut self, method: &str, params: &Json) -> Reply {
        match method {
            "initialize" => {
                let item = params
                    .get("capabilities")
                    .get("textDocument")
                    .get("completion")
                    .get("completionItem");
                self.snippets = item.get("snippetSupport").as_bool().unwrap_or(false);
                let formats = item.get("documentationFormat").as_arr();
                self.markdown = formats.iter().any(|f| f.as_str() == Some("markdown"));
                let workspace = params.get("capabilities").get("workspace");
                let refreshes = |what| workspace.get(what).get("refreshSupport").as_bool();
                self.refreshes = refreshes("inlayHint") == Some(true);
                self.refreshes_buttons = refreshes("codeLens") == Some(true);
                let files = workspace.get("didChangeWatchedFiles");
                self.watches = files.get("dynamicRegistration").as_bool() == Some(true);
                self.editor = Some(params.clone());
                self.introduced = Some(self.introduction());
                return Ok(capabilities());
            }
            "shutdown" => {
                self.shutdown = true;
                self.unchecked.clear();
                self.has_new_types = false;
                return Ok(Json::Null);
            }
            "workspace/symbol" => {
                let query = params.get("query").as_str().unwrap_or_default();
                return Ok(self.symbols(query));
            }
            "callHierarchy/incomingCalls" => return Ok(self.calls(params.get("item"), true)),
            "callHierarchy/outgoingCalls" => return Ok(self.calls(params.get("item"), false)),
            _ => {}
        }
        let uri = params
            .get("textDocument")
            .get("uri")
            .as_str()
            .unwrap_or_default();
        let Some(doc) = self.docs.get(uri) else {
            let known = capability_methods().contains(&method);
            return if known {
                Ok(Json::Null)
            } else {
                Err((-32601, format!("`{method}` isn't supported")))
            };
        };
        let mut pos = doc.byte(params.get("position"));
        // Only these look for every use, so only these can need more files.
        let more = match method {
            "textDocument/references" | "textDocument/rename" => match doc.in_its_library(pos, &self.open) {
                Some((library, at)) => {
                    pos = at;
                    Some(library)
                }
                None => doc.with_every_use(pos, &self.open),
            },
            // The loop that calls a `next` can be in any file.
            "textDocument/prepareRename" if doc.is_next_at(pos) => {
                doc.with_every_use(pos, &self.open)
            }
            _ => None,
        };
        let doc = more.as_ref().unwrap_or(doc);
        let is_library = self.open.is_library(&doc.text.uri);
        match method {
            "textDocument/hover" => Ok(doc.hover(pos)),
            "textDocument/definition" => Ok(doc.definition(pos)),
            "textDocument/typeDefinition" => Ok(doc.type_definition(pos)),
            "textDocument/prepareCallHierarchy" => Ok(doc
                .function_at(pos)
                .map_or(Json::Null, |id| vec![doc.hierarchy_item(id)].into())),
            "textDocument/selectionRange" => {
                let places = params.get("positions").as_arr().iter();
                let ranges = places.map(|place| doc.selection(doc.byte(place)));
                Ok(ranges.collect::<Vec<_>>().into())
            }
            "textDocument/references" => {
                let with_declaration = params.get("context").get("includeDeclaration");
                let skip = usize::from(with_declaration.as_bool() == Some(false));
                let places_in = |doc: &Doc, pos: usize| doc.places(pos, true).into_iter().map(|s| doc.location(s)).collect::<Vec<_>>();
                let mut places = places_in(doc, pos);
                for (user, at) in doc.files_next_to_library(pos, &self.open) {
                    places.extend(at.map(|at| places_in(&user, at)).unwrap_or_default());
                }
                let mut seen = HashSet::new();
                places.retain(|place| seen.insert(place.to_string()));
                Ok(places.into_iter().skip(skip).collect::<Vec<_>>().into())
            }
            "textDocument/documentHighlight" => Ok(doc
                .places(pos, true)
                .into_iter()
                .filter(|&s| doc.is_here(s))
                .map(|s| Json::obj([("range", doc.range(s))]))
                .collect::<Vec<_>>()
                .into()),
            "textDocument/prepareRename" => match doc.fixed_name(pos, &self.open) {
                Some(reason) => Err((-32803, reason)),
                None => Ok(doc
                    .places(pos, false)
                    .into_iter()
                    .filter(|_| !doc.is_self(pos))
                    .find(|s| s.start <= pos && pos <= s.end)
                    .map_or(Json::Null, |s| doc.range(s))),
            },
            "textDocument/rename" => {
                let name = params.get("newName").as_str().unwrap_or_default();
                doc.rename_everywhere(pos, name, &self.open)
            }
            "textDocument/documentSymbol" => Ok(doc.outline()),
            "textDocument/completion" => Ok(match doc.modules_at(pos, &self.open.texts) {
                Some(modules) => modules.into(),
                None if self.markdown => in_markdown(doc.completion(pos, self.snippets)),
                None => doc.completion(pos, self.snippets),
            }),
            "textDocument/foldingRange" => Ok(doc.folds()),
            "textDocument/documentLink" => Ok(doc.links()),
            "textDocument/codeLens" if is_library => Ok(Json::Null),
            "textDocument/codeLens" => Ok(doc.run_buttons()),
            "textDocument/inlayHint" => Ok(doc.type_hints(params.get("range"), !is_library)),
            "textDocument/signatureHelp" => Ok(doc.signature_help(pos)),
            "textDocument/formatting" if !is_library => Ok(match format_source(&doc.text.src) {
                Ok(new) => doc
                    .replace_with(&new)
                    .into_iter()
                    .collect::<Vec<_>>()
                    .into(),
                Err(_) => Json::Null,
            }),
            "textDocument/rangeFormatting" if !is_library => {
                Ok(doc.format_range(params.get("range")))
            }
            "textDocument/codeAction" if !is_library => {
                let only = params.get("context").get("only");
                Ok(doc.code_actions(params.get("range"), only, &self.open))
            }
            "textDocument/formatting"
            | "textDocument/rangeFormatting"
            | "textDocument/codeAction" => Ok(Json::Null),
            "textDocument/semanticTokens/full" => Ok(doc.semantic_tokens()),
            _ => Err((-32601, format!("`{method}` isn't supported"))),
        }
    }
}

fn capability_methods() -> [&'static str; 20] {
    [
        "textDocument/hover",
        "textDocument/definition",
        "textDocument/typeDefinition",
        "textDocument/prepareCallHierarchy",
        "textDocument/selectionRange",
        "textDocument/references",
        "textDocument/documentHighlight",
        "textDocument/prepareRename",
        "textDocument/rename",
        "textDocument/documentSymbol",
        "textDocument/foldingRange",
        "textDocument/documentLink",
        "textDocument/codeLens",
        "textDocument/inlayHint",
        "textDocument/completion",
        "textDocument/signatureHelp",
        "textDocument/formatting",
        "textDocument/rangeFormatting",
        "textDocument/codeAction",
        "textDocument/semanticTokens/full",
    ]
}

/// The commands of the buttons above `main` and above a test. The server only names them: the editor
/// extensions in `editors/` start `kraken` in a terminal.
const RUN: &str = "kraken.run";
const RUN_TEST: &str = "kraken.runTest";

const QUICK_FIX: &str = "quickfix";
const ORGANIZE_IMPORTS: &str = "source.organizeImports";

fn capabilities() -> Json {
    let types: Vec<Json> = TOKEN_TYPES.iter().map(|&t| t.into()).collect();
    let can = Json::obj([
        // 1 means the editor sends the whole text on every change.
        (
            "textDocumentSync",
            Json::obj([
                ("openClose", true.into()),
                // The whole text on every change.
                ("change", 1.into()),
                ("save", true.into()),
            ]),
        ),
        ("hoverProvider", true.into()),
        ("definitionProvider", true.into()),
        ("typeDefinitionProvider", true.into()),
        ("callHierarchyProvider", true.into()),
        ("selectionRangeProvider", true.into()),
        ("referencesProvider", true.into()),
        ("documentHighlightProvider", true.into()),
        ("documentSymbolProvider", true.into()),
        ("foldingRangeProvider", true.into()),
        // Both are complete from the start, so there is nothing to ask for later.
        (
            "documentLinkProvider",
            Json::obj([("resolveProvider", false.into())]),
        ),
        (
            "codeLensProvider",
            Json::obj([("resolveProvider", false.into())]),
        ),
        ("inlayHintProvider", true.into()),
        ("workspaceSymbolProvider", true.into()),
        ("documentFormattingProvider", true.into()),
        ("documentRangeFormattingProvider", true.into()),
        (
            "codeActionProvider",
            Json::obj([(
                "codeActionKinds",
                vec![QUICK_FIX.into(), ORGANIZE_IMPORTS.into()].into(),
            )]),
        ),
        (
            "renameProvider",
            Json::obj([("prepareProvider", true.into())]),
        ),
        (
            "completionProvider",
            Json::obj([(
                "triggerCharacters",
                // The last two are for the path in an import.
                vec![".".into(), "\"".into(), "/".into()].into(),
            )]),
        ),
        (
            "signatureHelpProvider",
            Json::obj([("triggerCharacters", vec!["(".into(), ",".into()].into())]),
        ),
        (
            "semanticTokensProvider",
            Json::obj([
                (
                    "legend",
                    Json::obj([
                        ("tokenTypes", types.into()),
                        ("tokenModifiers", vec!["readonly".into()].into()),
                    ]),
                ),
                ("full", true.into()),
            ]),
        ),
    ]);
    let info = Json::obj([
        ("name", "kraken".into()),
        ("version", VERSION.into()),
    ]);
    Json::obj([("capabilities", can), ("serverInfo", info)])
}

fn publish(uri: &str, diagnostics: Vec<Json>) -> Json {
    notification(
        "textDocument/publishDiagnostics",
        Json::obj([("uri", uri.into()), ("diagnostics", diagnostics.into())]),
    )
}

/// How many results a search for a name gives.
const MAX_SYMBOLS: usize = 200;

/// Something that a file declares, for a search.
struct Declared<'a> {
    name: &'a Ident,
    /// The number that the protocol has for this kind of thing.
    kind: usize,
    /// The type that it belongs to.
    parent: Option<&'a str>,
    /// How different the name is from what was searched for.
    distance: usize,
}

/// What a result is sorted by: how well it fits, if it belongs to a type, its length, and its name.
type Rank = (usize, bool, usize, String, String);

impl Declared<'_> {
    fn entry(&self, text: &Text, module: &str) -> (Rank, Json) {
        let container = match (module, self.parent) {
            (module, None) => module.to_string(),
            ("", Some(parent)) => parent.to_string(),
            (module, Some(parent)) => format!("{module}.{parent}"),
        };
        let name = &self.name.name;
        let entry = Json::obj([
            ("name", name.as_str().into()),
            ("kind", self.kind.into()),
            ("location", text.location(self.name.span)),
            ("containerName", container.as_str().into()),
        ]);
        let is_member = self.parent.is_some();
        (
            (
                self.distance,
                is_member,
                name.len(),
                name.clone(),
                container,
            ),
            entry,
        )
    }
}

/// Everything in a file with a name like this one.
fn declared<'a>(program: &'a Program, query: &str) -> impl Iterator<Item = Declared<'a>> {
    let query = query.trim().to_string();
    let everything = with_c_items(&program.items).flat_map(|item| {
        let (name, kind) = match item {
            Item::Struct(s) => (&s.name, 23),
            Item::Enum(e) => (&e.name, 10),
            Item::Fn(f) => (&f.name, 12),
            Item::Const(c) => (&c.name, 14),
            Item::Trait(t) => (&t.name, 11),
            Item::Impl(i) => {
                let parent = i.type_name();
                return i.functions.iter().map(|f| (&f.name, 6, parent)).collect();
            }
            Item::Test(_) | Item::Extern(_) => return Vec::new(),
        };
        let mut all = vec![(name, kind, None)];
        let parent = Some(name.name.as_str());
        match item {
            Item::Struct(s) => all.extend(s.fields.iter().map(|f| (&f.name, 8, parent))),
            Item::Enum(e) => all.extend(e.variants.iter().map(|v| (&v.name, 22, parent))),
            Item::Trait(t) => all.extend(t.functions.iter().map(|f| (&f.name, 6, parent))),
            Item::Fn(_) | Item::Const(_) | Item::Test(_) | Item::Extern(_) | Item::Impl(_) => {
                return all;
            }
        }
        all.extend(item.functions().iter().map(|f| (&f.name, 6, parent)));
        all
    });
    everything.filter_map(move |(name, kind, parent)| {
        let distance = distance(&name.name, &query)?;
        Some(Declared {
            name,
            kind,
            parent,
            distance,
        })
    })
}

/// How different a name is from what was searched for. `None` if its letters aren't all in the name,
/// in the same order.
fn distance(name: &str, query: &str) -> Option<usize> {
    if name == query {
        return Some(0);
    }
    let (name, query) = (name.to_lowercase(), query.to_lowercase());
    if name.starts_with(&query) {
        return Some(if name == query { 1 } else { 2 });
    }
    if name.contains(&query) {
        return Some(3);
    }
    let mut letters = name.chars();
    let is_like = query.chars().all(|letter| letters.any(|l| l == letter));
    is_like.then_some(4)
}

/// The text of a file, and where it is.
struct Text {
    uri: String,
    src: String,
    line_starts: Vec<usize>,
    /// The position of its first byte. All files of a program share one range of positions.
    start: usize,
}

impl Text {
    fn new(uri: String, src: String, start: usize) -> Text {
        let lines = src.match_indices('\n').map(|(i, _)| i + 1);
        let line_starts = std::iter::once(0).chain(lines).collect();
        Text {
            uri,
            src,
            line_starts,
            start,
        }
    }

    // The protocol counts lines from 0 and columns in UTF-16 units.

    fn line_column(&self, position: usize) -> (usize, usize) {
        let byte = position.saturating_sub(self.start).min(self.src.len());
        let line = self.line_starts.partition_point(|&s| s <= byte) - 1;
        let text = &self.src[self.line_starts[line]..byte];
        (line, text.encode_utf16().count())
    }

    /// The number of the line that this position is in, from 0.
    fn line(&self, position: usize) -> usize {
        let byte = position.saturating_sub(self.start);
        self.line_starts.partition_point(|&s| s <= byte) - 1
    }

    /// The lines with `//` right above what starts at this position, from the bottom up.
    fn comment_above(&self, position: usize) -> Vec<&str> {
        let byte = position.saturating_sub(self.start);
        let line = self.line(position);
        // For `enum Shape { Dot }`, a comment above the line is about `Shape`.
        if !self.src[self.line_starts[line]..byte].trim().is_empty() {
            return Vec::new();
        }
        let line_at = |i: usize| {
            let text = &self.src[self.line_starts[i]..self.line_starts[i + 1]];
            text.trim_start_matches('\u{FEFF}').trim()
        };
        let above = (0..line).rev().map(line_at);
        above.take_while(|text| text.starts_with("//")).collect()
    }

    fn at(&self, span: Span) -> &str {
        &self.src[span.start - self.start..span.end - self.start]
    }

    fn position(&self, byte: usize) -> Json {
        let (line, column) = self.line_column(byte);
        Json::obj([("line", line.into()), ("character", column.into())])
    }

    /// The opposite of `position`. After the end of a line, it gives the end.
    fn byte(&self, position: &Json) -> usize {
        let end = self.start + self.src.len();
        let line = position.get("line").as_usize().unwrap_or(0);
        let Some(&start) = self.line_starts.get(line) else {
            return end;
        };
        let mut left = position.get("character").as_usize().unwrap_or(0);
        for (i, c) in self.src[start..].char_indices() {
            let rest = &self.src[start + i..];
            if left == 0 || rest.starts_with('\n') || rest.starts_with("\r\n") {
                return self.start + start + i;
            }
            left = left.saturating_sub(c.len_utf16());
        }
        end
    }

    fn range(&self, span: Span) -> Json {
        Json::obj([
            ("start", self.position(span.start)),
            ("end", self.position(span.end)),
        ])
    }

    fn location(&self, span: Span) -> Json {
        Json::obj([
            ("uri", self.uri.as_str().into()),
            ("range", self.range(span)),
        ])
    }
}

/// Which files are read completely, and not only for what they declare.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Reach {
    /// The files of the same module.
    Module,
    /// Every file that this module needs.
    Imports,
    /// Every file of the program, with the ones that import this module.
    Program,
}

/// One open file, with everything we know about it and the other files of its program.
struct Doc {
    text: Text,
    tokens: Vec<Token>,
    program: Program,
    syntax_errors: Vec<Diagnostic>,
    /// What is wrong with the imports.
    import_errors: Vec<Diagnostic>,
    analysis: Analysis,
    lints: OnceLock<Vec<Lint>>,
    /// What the compiler found for this text, and for the last one before it that could be read.
    checked: OnceLock<Arc<Checked>>,
    earlier: Option<Arc<Checked>>,
    /// The fixes that were tried, by the place of the mistake and the title: true if they help.
    tried: Mutex<HashMap<(usize, String), bool>>,
    /// `None` if the file isn't on the disk, or can't be.
    project: Option<Project>,
    /// The files of the project after the first one, which is this one.
    others: Vec<Text>,
    reach: Reach,
}

/// Reads a file with syntax errors again, without the lines that are in the way. The parser can skip a
/// whole type for one unfinished line in it, but the outline, the colours and the types have to stay
/// while someone is typing.
///
/// What is left out becomes spaces, so everything else keeps its place. The text has to start at 0.
fn without_mistakes(text: &Text, tokens: &[Token]) -> (Program, Vec<Token>) {
    struct Try {
        src: String,
        tokens: Vec<Token>,
        program: Program,
        mistakes: Vec<usize>,
        /// How much of the program was read.
        size: usize,
    }
    let read = |src: String, tokens: Vec<Token>| {
        let (program, errors) = parser::parse_with_recovery(&tokens);
        Try {
            mistakes: errors.iter().map(|e| e.span.start).collect(),
            size: program.format_tree().lines().count(),
            src,
            tokens,
            program,
        }
    };
    let mut best = read(text.src.clone(), tokens.to_vec());
    let closed = read(text.src.clone(), balanced(text, &text.src));
    if closed.size >= best.size {
        best = closed;
    }
    // In a very large file, this shouldn't make anyone wait.
    let most_tries = (400_000 / tokens.len().max(1)).clamp(2, 16);
    let (mut tries, mut skipped) = (0, 0);
    while let Some(&mistake) = best.mistakes.get(skipped)
        && tries < most_tries
    {
        // The parser often finds a mistake at the start of the next line.
        let next = best.tokens.partition_point(|t| t.span.start < mistake);
        let is_word = |t: &&Token| t.kind != TokenKind::Newline;
        let last = best.tokens[..next].iter().rfind(is_word);
        let mut lines = vec![text.line(mistake)];
        lines.extend(last.map(|t| text.line(t.span.start)));
        lines.dedup();
        tries += lines.len();
        let without = |line| {
            let src = without_line(text, &best.src, &best.tokens, line);
            let tokens = balanced(text, &src);
            read(src, tokens)
        };
        let better = lines.into_iter().map(without).max_by_key(|t| t.size);
        match better.filter(|better| better.size > best.size) {
            Some(better) => best = better,
            // The parser found its way after this one.
            None => skipped += 1,
        }
    }
    (best.program, best.tokens)
}

/// Puts spaces in the place of some parts of a text.
fn with_spaces(src: &str, parts: impl Iterator<Item = Span>) -> String {
    let mut out = src.to_string();
    for part in parts {
        out.replace_range(part.start..part.end, &" ".repeat(part.end - part.start));
    }
    out
}

/// Leaves out one line, except for the brackets that belong to one on another line.
fn without_line(text: &Text, src: &str, tokens: &[Token], line: usize) -> String {
    let is_here = |t: &Token| text.line(t.span.start) == line;
    let mut open = Vec::new();
    let mut kept = HashSet::new();
    for (i, token) in tokens.iter().enumerate() {
        match token.kind {
            TokenKind::LBrace => open.push(i),
            TokenKind::RBrace => {
                let partner = open.pop();
                if partner.is_none_or(|p| is_here(&tokens[p]) != is_here(token)) {
                    kept.extend(partner.into_iter().chain([i]));
                }
            }
            TokenKind::Newline => _ = kept.insert(i),
            _ => {}
        }
    }
    let all = tokens.iter().enumerate();
    let gone = all.filter(|(i, t)| is_here(t) && !kept.contains(i));
    with_spaces(src, gone.map(|(_, t)| t.span))
}

/// The words of a changed text, where every bracket that is still open is closed at the end of its
/// line. The ones that close nothing are left out.
fn balanced(text: &Text, src: &str) -> Vec<Token> {
    let tokens = lexer::lex_with_recovery(src).0;
    let (unclosed, extra) = unmatched(text, &tokens);
    if unclosed.is_empty() && extra.is_empty() {
        return tokens;
    }
    // Inside a `(` or `[`, the lexer leaves out the ends of the lines, so it has to start again.
    let wrong = unclosed.iter().chain(&extra);
    let src = with_spaces(src, wrong.map(|&i| tokens[i].span));
    let mut unclosed = unclosed.into_iter().map(|i| &tokens[i]).peekable();
    let mut waiting: Vec<TokenKind> = Vec::new();
    let mut out: Vec<Token> = Vec::with_capacity(tokens.len() + 8);
    for token in lexer::lex_with_recovery(&src).0 {
        let is_end = matches!(token.kind, TokenKind::Newline | TokenKind::Eof);
        loop {
            let last = out.last().map_or(0, |t| t.span.start);
            let opener = unclosed.next_if(|t| t.span.start < token.span.start);
            let at = opener.map_or(token.span.start, |t| t.span.start);
            let is_later = (is_end && opener.is_none()) || text.line(at) > text.line(last);
            if is_later && !waiting.is_empty() {
                let end = out.last().map_or(0, |t| t.span.end);
                // A new line starts here, also if the lexer doesn't say so.
                let line = Some(TokenKind::Newline).filter(|_| !is_end || opener.is_some());
                let closing = waiting.drain(..).rev().chain(line);
                let span = Span::new(end, end);
                out.extend(closing.map(|kind| Token { kind, span }));
            }
            let Some(opener) = opener else { break };
            waiting.push(match opener.kind {
                TokenKind::LParen => TokenKind::RParen,
                TokenKind::LBracket => TokenKind::RBracket,
                _ => TokenKind::RBrace,
            });
            out.push(opener.clone());
        }
        out.push(token);
    }
    out
}

/// The brackets that are never closed, and the ones that close nothing.
fn unmatched(text: &Text, tokens: &[Token]) -> (Vec<usize>, Vec<usize>) {
    // How far a line is indented tells which `{` a `}` belongs to.
    let indent = |t: &Token| {
        let line = &text.src[text.line_starts[text.line(t.span.start)]..];
        line.len() - line.trim_start_matches([' ', '\t']).len()
    };
    let is_first = |i: usize| i == 0 || tokens[i - 1].kind == TokenKind::Newline;
    let mut depth = Some(0usize);
    for token in tokens {
        depth = match token.kind {
            TokenKind::LBrace => depth.map(|n| n + 1),
            TokenKind::RBrace => depth.and_then(|n| n.checked_sub(1)),
            _ => depth,
        };
    }
    let has_all_braces = depth == Some(0);
    let mut open: Vec<usize> = Vec::new();
    let (mut unclosed, mut extra) = (Vec::new(), Vec::new());
    for (i, token) in tokens.iter().enumerate() {
        let opener = match token.kind {
            TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => {
                open.push(i);
                continue;
            }
            TokenKind::RParen => TokenKind::LParen,
            TokenKind::RBracket => TokenKind::LBracket,
            TokenKind::RBrace => TokenKind::LBrace,
            _ => continue,
        };
        // A `)` or `]` can't close anything outside of the nearest `{`.
        let is_match = |&i: &usize| tokens[i].kind == opener || tokens[i].kind == TokenKind::LBrace;
        let nearest = open.iter().rposition(is_match);
        let mut partner = nearest.filter(|&at| tokens[open[at]].kind == opener);
        if opener == TokenKind::LBrace && is_first(i) && !has_all_braces {
            let fits = |&i: &usize| tokens[i].kind == opener && indent(&tokens[i]) == indent(token);
            // A `{` on a line of its own is rarely the start of anything.
            let same = open.iter().rposition(|i| fits(i) && !is_first(*i));
            let same = same.or_else(|| open.iter().rposition(fits));
            // Further to the right than the `{`, it was meant for something else.
            let is_left = |&at: &usize| indent(token) <= indent(&tokens[open[at]]);
            partner = same.or(partner.filter(is_left));
        }
        match partner {
            Some(at) => {
                unclosed.extend(open.drain(at + 1..));
                open.pop();
            }
            None => extra.push(i),
        }
    }
    unclosed.extend(open);
    unclosed.sort_unstable();
    (unclosed, extra)
}

impl Doc {
    /// Reads one file by itself.
    fn new(uri: &str, src: String) -> Doc {
        let mut doc = Doc::parsed(uri, src).0;
        doc.analysis = Analysis::new(&doc.program);
        doc
    }

    /// A file where nothing says yet what the names in it mean. Returns the number of syntax errors that
    /// the loader has for it. It says less about invisible characters.
    fn parsed(uri: &str, src: String) -> (Doc, usize) {
        let (tokens, errors) = lexer::lex_with_recovery(&src);
        let (mut program, wrong) = parser::parse_with_recovery(&tokens);
        let repair = lexer::repair(&src, &errors);
        let syntax_errors = lexer::all_mistakes(&errors, &wrong, &repair);
        let of_loader = lexer::to_show(errors, &wrong, &repair).len();
        let text = Text::new(uri.to_string(), src, 0);
        if !wrong.is_empty() {
            // The imports have to be the ones that the loader found.
            program.items = without_mistakes(&text, &tokens).0.items;
        }
        let doc = Doc {
            text,
            tokens,
            program,
            syntax_errors,
            import_errors: Vec::new(),
            analysis: Analysis::default(),
            lints: OnceLock::new(),
            checked: OnceLock::new(),
            earlier: None,
            tried: Mutex::default(),
            project: None,
            others: Vec::new(),
            reach: Reach::Module,
        };
        (doc, of_loader)
    }

    /// Reads a file with the other files of its program.
    fn open(uri: &str, src: String, open: &OpenFiles, reach: Reach) -> Doc {
        let load = match reach {
            Reach::Module | Reach::Imports => modules::load,
            Reach::Program => modules::load_all,
        };
        let project = path_of(uri).and_then(|path| load(&path, &open.texts).ok());
        let Some(mut project) = project else {
            return Doc::new(uri, src);
        };
        let (mut doc, syntax) = Doc::parsed(uri, src);
        // Someone can leave a file unfinished, and go on in one that uses it.
        for file in project.files[1..].iter_mut().filter(|f| lint::is_broken(f)) {
            let text = Text::new(String::new(), file.source.src.clone(), 0);
            let tokens = lexer::lex_with_recovery(&text.src).0;
            let mut tokens = without_mistakes(&text, &tokens).1;
            for token in &mut tokens {
                token.span = token.span.moved(file.start);
            }
            file.program.items = parser::parse_with_recovery(&tokens).0.items;
        }
        // The loader starts with the syntax errors, and then adds its own.
        doc.import_errors = project.files[0]
            .errors
            .iter()
            .skip(syntax)
            .cloned()
            .collect();
        doc.others = project.files[1..]
            .iter()
            .map(|file| {
                let uri = open.address(&file.path);
                Text::new(uri, file.source.src.clone(), file.start)
            })
            .collect();
        doc.analysis = Analysis::of_project(&project, &doc.program, |file| {
            reach > Reach::Module || file.module == 0
        });
        doc.project = Some(project);
        doc.reach = reach;
        doc
    }

    /// The same program with other texts, one for each file.
    fn with_texts(&self, mut texts: Vec<String>, open: &OpenFiles) -> Doc {
        let Some(project) = &self.project else {
            return Doc::new(&self.text.uri, texts.swap_remove(0));
        };
        let src = texts[0].clone();
        let paths = project.files.iter().map(|file| file.path.clone());
        let mut open = OpenFiles {
            texts: open.texts.clone(),
            ..OpenFiles::default()
        };
        open.texts.extend(paths.zip(texts));
        Doc::open(&self.text.uri, src, &open, self.reach)
    }

    // --- positions ---

    fn texts(&self) -> impl Iterator<Item = &Text> {
        std::iter::once(&self.text).chain(&self.others)
    }

    /// The file that this position is in.
    fn text_at(&self, position: usize) -> &Text {
        let after = self.others.partition_point(|t| t.start <= position);
        after.checked_sub(1).map_or(&self.text, |i| &self.others[i])
    }

    /// True if this is in the open file.
    fn is_here(&self, span: Span) -> bool {
        std::ptr::eq(self.text_at(span.start), &self.text)
    }

    fn line_column(&self, byte: usize) -> (usize, usize) {
        self.text_at(byte).line_column(byte)
    }

    fn byte(&self, position: &Json) -> usize {
        self.text.byte(position)
    }

    fn range(&self, span: Span) -> Json {
        self.text_at(span.start).range(span)
    }

    fn location(&self, span: Span) -> Json {
        self.text_at(span.start).location(span)
    }

    fn edit(&self, span: Span, text: &str) -> Json {
        Json::obj([("range", self.range(span)), ("newText", text.into())])
    }

    /// The smallest single edit that turns this file into `new`, so the cursor stays in place.
    fn replace_with(&self, new: &str) -> Option<Json> {
        if new == self.text.src {
            return None;
        }
        let (old, new_bytes) = (self.text.src.as_bytes(), new.as_bytes());
        let mut start = old
            .iter()
            .zip(new_bytes)
            .take_while(|(a, b)| a == b)
            .count();
        while !self.text.src.is_char_boundary(start) || !new.is_char_boundary(start) {
            start -= 1;
        }
        let mut tail = old[start..]
            .iter()
            .rev()
            .zip(new_bytes[start..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        while !self.text.src.is_char_boundary(old.len() - tail)
            || !new.is_char_boundary(new.len() - tail)
        {
            tail -= 1;
        }
        let span = Span::new(start, old.len() - tail);
        Some(self.edit(span, &new[start..new.len() - tail]))
    }

    /// Formats the lines that are selected. A selection that ends at the start of a line leaves that
    /// line out.
    fn format_range(&self, range: &Json) -> Json {
        let (src, starts) = (&self.text.src, &self.text.line_starts);
        let (start, end) = (self.byte(range.get("start")), self.byte(range.get("end")));
        let first = self.text.line(start);
        let mut last = self.text.line(end);
        if last > first && starts[last] == end {
            last -= 1;
        }
        let line = src[starts[last]..].split('\n').next().unwrap_or_default();
        let end = starts[last] + line.trim_end_matches('\r').len();
        match format_lines(src, Span::new(starts[first], end)) {
            Ok(edits) => {
                let edits = edits.iter().map(|(span, text)| self.edit(*span, text));
                edits.collect::<Vec<_>>().into()
            }
            Err(_) => Json::Null,
        }
    }

    // --- problems and fixes ---

    /// What the compiler found, for the next version of this file. While the file can't be read, that is
    /// what it found before.
    fn last_check(&self) -> Option<Arc<Checked>> {
        self.checked.get().or(self.earlier.as_ref()).cloned()
    }

    fn lints(&self) -> &[Lint] {
        // An editor asks for the fixes each time the cursor moves, so this is only done once.
        self.lints.get_or_init(|| match &self.project {
            _ if !self.syntax_errors.is_empty() => Vec::new(),
            Some(project) => {
                let earlier = self.earlier.as_deref();
                let (lints, checked) = lint::check_again(project, &self.analysis, earlier, true);
                if let Some(checked) = checked {
                    _ = self.checked.set(Arc::new(checked));
                }
                lints
            }
            None => match self.program.imports.first() {
                Some(import) => vec![lint::not_saved(import)],
                None => lint::check(&self.text.src, &self.program, &self.analysis),
            },
        })
    }

    fn problems(&self) -> Vec<Json> {
        let errors = |rule, errors: &[Diagnostic]| {
            let lints = errors.iter().map(|e| Lint::error(rule, e.clone()));
            lints.map(|l| self.problem(&l)).collect::<Vec<_>>()
        };
        let mut problems = errors("syntax", &self.syntax_errors);
        problems.extend(errors("import", &self.import_errors));
        problems.extend(self.lints().iter().map(|l| self.problem(l)));
        problems
    }

    /// What the libraries of this program can reach without a word about it in `kraken.lock`, at the first import that
    /// leads there. Every build stops at this too.
    fn hidden_by_lock(&self, compared: &mut Compared) -> Vec<Json> {
        let Some(project) = &self.project else { return Vec::new() };
        let is_from_git = |module: usize| project.modules[module].library.is_some_and(|library| project.libraries[library].uses.is_some());
        let files = project.files.iter().filter(|file| is_from_git(file.module)).map(|file| &file.path);
        let files: Vec<&PathBuf> = files.collect();
        if files.is_empty() {
            return Vec::new();
        }
        let libraries = project.libraries.iter().map(|library| (&library.name, &library.version, &library.uses));
        let key = format!("{files:?} {:?}", libraries.collect::<Vec<_>>());
        if !compared.contains_key(&key) {
            // While somebody types, there is often a mistake. The next check without one finds out.
            let Some(found) = project.more_than_in_lock() else { return Vec::new() };
            // Every new import makes another key.
            if compared.len() >= MAX_COMPARED {
                compared.clear();
            }
            compared.insert(key.clone(), found);
        }
        let file = &project.files[0];
        let shown = compared[&key].iter().filter_map(|(library, mistake)| {
            let is_there = |module: usize| project.modules[module].library == Some(*library);
            let mut imports = file.program.imports.iter().zip(&file.imports);
            let (import, _) = imports.find(|(_, module)| module.is_some_and(|module| lint::leads_to(project, module, is_there)))?;
            let mistake = Diagnostic { span: import.path.span, ..mistake.clone() };
            Some(self.problem(&Lint::error("import", mistake)))
        });
        shown.collect()
    }

    fn problem(&self, lint: &Lint) -> Json {
        // Most editors only show other places in a list below the message, so what is written about
        // the place itself goes into the message.
        let (own, others): (Vec<&Label>, Vec<&Label>) =
            lint.labels.iter().partition(|l| l.span == lint.span);
        let mut lines = vec![lint.message.clone()];
        let own = own.into_iter().filter(|l| !l.message.is_empty());
        lines.extend(own.map(|l| l.message.clone()));
        lines.extend(lint.notes.iter().map(|note| format!("note: {note}")));
        lines.extend(lint.help.iter().map(|help| format!("help: {help}")));

        let place = |span: Span, message: &str| {
            Json::obj([
                ("location", self.location(span)),
                ("message", message.into()),
            ])
        };
        let is_in_a_file = |l: &&&Label| {
            let text = self.text_at(l.span.start);
            l.span.start <= text.start + text.src.len()
        };
        let others = others.iter().filter(is_in_a_file).map(|l| {
            // An editor can leave out a place without a text.
            let is_empty = l.message.is_empty();
            place(l.span, if is_empty { "also here" } else { &l.message })
        });

        // Tag 1 tells the editor to fade the code.
        let tags = if lint.unused {
            vec![1.into()]
        } else {
            Vec::new()
        };
        // An error about a whole block is underlined on its first line only. Faded code keeps its
        // full range.
        let start = lint.span.start;
        let first_line = self.text.src[start..lint.span.end].lines().next();
        let span = match first_line {
            Some(line) if !lint.unused => Span::new(start, start + line.trim_end().len()),
            _ => lint.span,
        };
        let level = match lint.severity {
            Severity::Error => 1,
            Severity::Warning => 2,
        };
        Json::obj([
            ("range", self.range(span)),
            ("severity", level.into()),
            ("code", lint.rule.into()),
            ("source", "kraken".into()),
            ("message", lines.join("\n").into()),
            ("tags", tags.into()),
            ("relatedInformation", others.collect::<Vec<_>>().into()),
        ])
    }

    /// `only` is a list of the kinds that the editor asks for, such as `source`. Without one, it asks for
    /// everything that is useful at this place.
    fn code_actions(&self, range: &Json, only: &Json, open: &OpenFiles) -> Json {
        let (start, end) = (self.byte(range.get("start")), self.byte(range.get("end")));
        // Mostly there is nothing to fix, so then nobody needs to know this.
        let is_formatted =
            LazyCell::new(|| format_source(&self.text.src).is_ok_and(|new| new == self.text.src));
        // The whole change to this file, formatted if the file was.
        let here = |edits: Vec<(Span, String)>| {
            let new = if *is_formatted {
                let new = lint::apply(&self.text.src, edits);
                format_source(&new).unwrap_or(new)
            } else {
                let edits = edits.into_iter().map(|edit| self.lined_up(edit));
                lint::apply(&self.text.src, edits.collect())
            };
            self.whole_edit(&new)
        };
        let asks_for = |kind: &str| {
            let mut kinds = only.as_arr().iter().filter_map(Json::as_str);
            kinds.any(|asked| {
                kind.strip_prefix(asked)
                    .is_some_and(|rest| matches!(rest.chars().next(), None | Some('.')))
            })
        };
        let is_open = only.as_arr().is_empty();
        let mut actions: Vec<Json> = Vec::new();
        let lints = match is_open || asks_for(QUICK_FIX) {
            true => self.lints(),
            false => &[],
        };
        for lint in lints {
            if lint.span.start > end || start > lint.span.end {
                continue;
            }
            let fixes = lint.fix.iter().chain(&lint.more).enumerate();
            for (i, fix) in fixes.filter(|(_, fix)| self.helps(lint, fix, open)) {
                let is_best = i == 0 && (fix.safe || !lint.more.is_empty());
                actions.push(action(&fix.title, here(fix.edits.clone()), is_best));
            }
            let imports = self.ways_to_import(lint, open);
            let is_only = imports.len() == 1;
            for (title, edits) in imports {
                actions.push(action(&title, here(edits), is_only));
            }
            if let Some((title, edits)) = self.make_public(lint, open) {
                actions.push(action(&title, self.edits(edits), false));
            }
            if lint.severity == Severity::Warning {
                let (line, _) = self.line_column(lint.span.start);
                let at = self.text.line_starts[line];
                let indent: String = self.text.src[at..]
                    .chars()
                    .take_while(|c| matches!(c, ' ' | '\t'))
                    .collect();
                let comment = format!("{indent}// lint: allow({})\n", lint.rule);
                let title = format!("Allow `{}` here", lint.rule);
                let edits = vec![self.edit(Span::new(at, at), &comment)];
                actions.push(action(&title, workspace_edit(&self.text.uri, edits), false));
            }
        }
        if is_open || asks_for(QUICK_FIX) {
            let mut all = Vec::new();
            let mut titles = HashSet::new();
            let src = &self.text.src;
            // An editor asks for each move of the cursor, and most files have no such character.
            let errors = match self.syntax_errors.iter().any(lexer::is_invisible) {
                true => lexer::lex_with_recovery(src).1,
                false => Vec::new(),
            };
            for (span, fix) in lint::invisible(src, &errors) {
                all.extend(fix.edits.iter().cloned());
                if span.start <= end && start <= span.end && titles.insert(fix.title.clone()) {
                    actions.push(action(&fix.title, here(fix.edits), true));
                }
            }
            // In a file with other mistakes, everybody has to look at each place. With a quote missing, a text
            // looks like code.
            if !titles.is_empty() && all.len() > 1 && matches!(lexer::repair(src, &errors), lexer::Repair::Works(..)) {
                let title = format!("Put all {} invisible characters in this file right", all.len());
                actions.push(action(&title, here(all), false));
            }
        }
        // Two problems can have the same answer.
        let mut titles = HashSet::new();
        actions.retain(|action| titles.insert(action.get("title").to_string()));
        let imports = self
            .program
            .imports
            .first()
            .zip(self.program.imports.last());
        let on_imports =
            imports.is_some_and(|(first, last)| first.span.start <= end && start <= last.span.end);
        if (asks_for(ORGANIZE_IMPORTS) || is_open && on_imports)
            && let Some(new) = self.organized_imports()
        {
            actions.push(Json::obj([
                ("title", "Organize imports".into()),
                ("kind", ORGANIZE_IMPORTS.into()),
                ("edit", self.whole_edit(&new)),
            ]));
        }
        actions.into()
    }

    /// False for a `mut` that only turns this error into another one. After `return &xs` became
    /// `return &mut xs`, the pointer can still be there for longer than `xs`. So this tries it.
    fn helps(&self, lint: &Lint, fix: &Fix, open: &OpenFiles) -> bool {
        let mut edits: Vec<&(Span, String)> = fix.edits.iter().collect();
        if lint.severity != Severity::Error || !edits.iter().any(|(_, new)| new.contains("mut ")) {
            return true;
        }
        let key = (lint.span.start, fix.title.clone());
        let tried = || self.tried.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(&known) = tried().get(&key) {
            return known;
        }
        edits.sort_by_key(|(span, _)| span.start);
        let mut after = self.with_edits(&fix.edits, open);
        after.earlier = self.last_check();
        // Where a place is afterwards, with what was written next to it.
        let moved = |span: Span| {
            let by = |pos: usize, is_before: &dyn Fn(&Span) -> bool| {
                let before = edits.iter().filter(|(at, _)| is_before(at));
                before.fold(pos, |pos, (at, new)| pos + new.len() + at.start - at.end)
            };
            Span::new(
                by(span.start, &|at| at.end < span.start),
                by(span.end, &|at| at.end <= span.end),
            )
        };
        let here = moved(lint.span);
        let (Some((old, _)), Some((new, body))) = (
            function_around(&self.program, lint.span),
            function_around(&after.program, here),
        ) else {
            return true;
        };
        // The first line can change what other functions have to do. Only the places in the body count.
        let mut places = vec![here];
        let in_body = edits.iter().map(|(at, _)| moved(*at));
        places.extend(in_body.filter(|place| place.start > body.start));
        let touches = |span: Span| {
            let mut places = places.iter();
            places.any(|place| span.start <= place.end && place.start <= span.end)
        };
        fn errors_in(doc: &Doc, function: Span) -> Vec<&Lint> {
            let errors = doc.lints().iter();
            let errors = errors.filter(|l| l.severity == Severity::Error);
            errors
                .filter(|l| function.start <= l.span.start && l.span.end <= function.end)
                .collect()
        }
        let before = errors_in(self, old);
        let mut left = errors_in(&after, new);
        let same = |all: &[&Lint]| all.iter().filter(|l| l.message == lint.message).count();
        let is_gone = after.syntax_errors.is_empty() && same(&left) < same(&before);
        // The same text can also be about another place. Then it's a new error.
        for error in before {
            let place = moved(error.span);
            let is_same = |l: &&Lint| {
                l.message == error.message && place.start <= l.span.start && l.span.end <= place.end
            };
            if let Some(i) = left.iter().position(is_same) {
                left.remove(i);
            }
        }
        // A missing `from` is the next step, and it has a fix of its own.
        left.retain(|l| !matches!(l.code, Some("missing-param-from" | "missing-result-from")));
        let is_new =
            |l: &&Lint| touches(l.span) || l.labels.iter().any(|label| touches(label.span));
        let helps = is_gone && !left.iter().any(is_new);
        tried().insert(key, helps);
        helps
    }

    /// The change that turns this file into `new`.
    fn whole_edit(&self, new: &str) -> Json {
        let edits = self.replace_with(new).into_iter().collect();
        workspace_edit(&self.text.uri, edits)
    }

    /// Indents new lines like the lines around them, for a file that `kraken fmt` would change in other
    /// places too.
    fn lined_up(&self, (span, text): (Span, String)) -> (Span, String) {
        let src = &self.text.src;
        let Some(lines) = text.strip_prefix('\n').filter(|_| span.start == span.end) else {
            return (span, text);
        };
        let before = src[..span.start].trim_end();
        let rest = &src[span.end..];
        let blank = rest.len() - rest.trim_start_matches([' ', '\t']).len();
        let line_of = |at: usize| self.text.line_starts[self.text.line(at)];
        let indent_of = |at: usize| {
            let line = &src[line_of(at)..];
            line[..line.len() - line.trim_start_matches([' ', '\t']).len()].to_string()
        };
        // The block that the new lines are in.
        let around =
            |(open, close): &(Span, Span)| open.start < span.start && span.end <= close.start;
        let block = self.brackets().into_iter().find(around);
        let outside = block.map_or(String::new(), |(open, _)| indent_of(open.start));
        let indent = match block {
            Some((open, _)) if line_of(open.start) == line_of(before.len()) => {
                let step = if outside.contains('\t') { "\t" } else { "    " };
                format!("{outside}{step}")
            }
            _ => indent_of(before.len()),
        };
        let mut new: String = (lines.lines().map(|line| format!("\n{indent}{line}"))).collect();
        let mut end = span.end;
        match rest[blank..].chars().next() {
            Some('}') => {
                new.push_str(&format!("\n{outside}"));
                end += blank;
            }
            Some('\r' | '\n') | None => {}
            Some(_) if lines.ends_with('\n') => {
                new.push_str(&format!("\n{indent}"));
                end += blank;
            }
            Some(_) => {}
        }
        if src.contains("\r\n") {
            new = new.replace('\n', "\r\n");
        }
        (Span::new(before.len(), end), new)
    }

    /// This file with its imports in order, or `None` if they already are, or if it has a syntax error.
    ///
    /// Imports without an empty line between them are one group, and each group is sorted by itself.
    /// Imports of the same module become one, and names that are never used go away. An import with a
    /// comment only moves, so the comment stays true. A comment above a group stays above it.
    fn organized_imports(&self) -> Option<String> {
        let src = &self.text.src;
        let (first, last) = self
            .program
            .imports
            .first()
            .zip(self.program.imports.last())?;
        if !self.syntax_errors.is_empty() {
            return None;
        }
        let comments = format::comments(src, &self.tokens);
        let comment_span = |c: &Comment| Span::new(c.start, c.start + c.text.len());
        // A comment at the end of the line belongs to the import.
        let end_of = |import: &Import| {
            let mut end = import.span.end;
            for comment in comments.iter().filter(|c| c.start >= import.span.end) {
                let gap = &src[end..comment.start];
                if !gap.trim_matches([' ', '\t', ';']).is_empty() {
                    break;
                }
                end = comment_span(comment).end;
            }
            end
        };
        // Where the comments start that are only about this import, and not about its whole group: one
        // on the same line, or one that switches a warning off.
        let start_of = |from: usize, import: &Import| {
            let at = import.span.start;
            let is_own = |c: &&Comment| {
                let gap = &src[comment_span(c).end..at];
                !gap.contains('\n') || c.text.contains("lint: allow(") && !has_empty_line(gap)
            };
            let above = comments.iter().filter(|c| from <= c.start && c.start < at);
            above.into_iter().find(is_own).map_or(at, |c| c.start)
        };
        let unused: Vec<Span> = (self.lints().iter())
            .filter(|lint| lint.rule == "unused-import")
            .map(|lint| lint.span)
            .collect();
        let is_space = |c: char| c.is_whitespace() || c == ';';
        let mut out = String::new();
        let mut group: Vec<Listed> = Vec::new();
        let mut from = start_of(0, first);
        let start = from;
        for (i, import) in self.program.imports.iter().enumerate() {
            let end = end_of(import);
            let above = &src[from..import.span.start];
            let mut own = from;
            if i > 0 {
                if has_empty_line(above) {
                    own = start_of(from, import);
                    out.push_str(&organized(std::mem::take(&mut group)));
                    let between = src[from..own].trim_start_matches(is_space);
                    out.push_str(&format!("\n\n{between}"));
                } else {
                    let first = comments.iter().find(|c| c.start >= from);
                    own = first.map_or(import.span.start, |c| c.start.min(import.span.start));
                }
            }
            let has_comment = (comments.iter()).any(|c| own <= c.start && c.start < end);
            group.push(Listed {
                has_comment_above: own < import.span.start,
                ..Listed::new(import, has_comment.then(|| &src[own..end]), &unused)
            });
            from = end;
        }
        out.push_str(&organized(group));
        out.push('\n');
        let is_gone = out.starts_with('\n');
        let out = format_source(&out).unwrap_or(out);
        let mut out = out.trim().to_string();
        // The comment above doesn't become a part of what comes next.
        let above = src[..start].trim_start_matches('\u{FEFF}');
        let gap = &above[above.trim_end().len()..];
        if is_gone && !above.trim().is_empty() && gap.matches('\n').count() < 2 {
            out.insert(0, '\n');
        }
        let end = end_of(last);
        let mut after = src[end..].trim_start_matches([' ', '\t', ';']);
        if out.trim().is_empty() {
            after = after.trim_start_matches(is_space);
        } else if !after.starts_with(['\n', '\r']) {
            // There is more on this line.
            after = &src[end..];
        }
        if src.contains("\r\n") {
            out = out.replace('\n', "\r\n");
        }
        let new = format!("{}{out}{after}", &src[..start]);
        (new != *src).then_some(new)
    }

    /// For a name that this file doesn't know: every way to import it from another module of the
    /// program, or to write it the way that it is already imported.
    fn ways_to_import(&self, lint: &Lint, open: &OpenFiles) -> Vec<Way> {
        if lint.code == Some("trait-not-imported") {
            return self.ways_to_import_trait(lint).unwrap_or_default();
        }
        let mut ways = Vec::new();
        // In a type such as `http.Client`, the first name can only be a module. In a pattern such as
        // `Status.Ok`, it can only be an enum.
        let (is_module, is_enum) = match lint.rule {
            "unknown-name" | "unknown-type" | "unknown-trait" | "unknown-constant" => (false, false),
            "unknown-module" => (true, false),
            "unknown-enum" => (false, true),
            _ => return ways,
        };
        // A `.` can be on the next line. The span of `(Client)` has the parentheses in it.
        let mut on_lines = self.tokens.iter().filter(|t| t.kind != TokenKind::Newline);
        let mut tokens = (on_lines.clone()).skip_while(|t| t.span.start < lint.span.start);
        let Some((name, span)) = tokens.find_map(|t| Some((name_of(t)?, t.span))) else {
            return ways;
        };
        let next = tokens.next();
        let is_dotted =
            lint.rule != "unknown-type" && next.is_some_and(|t| t.kind == TokenKind::Dot);
        let member = tokens.next().filter(|_| is_dotted).and_then(name_of);
        let is_type_member = is_module
            || member.is_some() && tokens.next().is_some_and(|t| t.kind == TokenKind::Dot);
        let before = on_lines.rfind(|t| t.span.end <= span.start);
        let is_member = before.is_some_and(|t| t.kind == TokenKind::Dot);
        if span.end > lint.span.end || is_member || self.symbol_at(span.start).is_some() {
            return ways;
        }
        let project = path_of(&self.text.uri)
            .filter(|_| self.project.is_some())
            .and_then(|path| modules::load_all(&path, &open.texts).ok());
        let Some(project) = project else {
            return ways;
        };
        let is_type = is_dotted || lint.rule == "unknown-type";
        // `impl Shape for`, or `Shape.area(&circle)`
        let is_trait = lint.rule == "unknown-trait";
        // The arm of a `when` over a number
        let is_constant = lint.rule == "unknown-constant";
        let has = |programs: &[&Program], name: &str, is_type: bool| {
            let mut items = programs.iter().flat_map(|program| with_c_items(&program.items));
            items.any(|item| {
                if is_constant {
                    return matches!(item, Item::Const(c) if c.is_pub && c.name.name == name);
                }
                if let Item::Trait(t) = item {
                    let can_be_it = is_trait || is_dotted && !is_enum;
                    return can_be_it && t.is_pub && t.name.name == name;
                }
                let (item, is_pub) = match item {
                    Item::Struct(s) => (&s.name, s.is_pub && !is_enum),
                    Item::Enum(e) => (&e.name, e.is_pub),
                    Item::Fn(f) => (&f.name, f.is_pub && !is_type),
                    Item::Const(c) => (&c.name, c.is_pub && !is_type),
                    Item::Test(_) | Item::Extern(_) | Item::Trait(_) | Item::Impl(_) => {
                        return false;
                    }
                };
                is_pub && item.name == name && !is_trait
            })
        };
        // Each module with its place in the project and its files. A module of the standard library that
        // the project doesn't use yet has no place.
        let modules = project.modules.iter().enumerate().skip(1);
        let modules = modules.filter_map(|(i, module)| {
            let files = module
                .files
                .iter()
                .map(|&file| &project.files[file].program);
            // A library behind another one has no path here.
            Some((project.import_path(0, i)?, Some(i), files.collect::<Vec<_>>()))
        });
        let mut found: Vec<_> = modules
            .filter(|(path, ..)| path != "main" && path.split('/').all(is_module_name))
            .collect();
        for module in library_modules() {
            if !found.iter().any(|(path, ..)| *path == module.path) {
                found.push((module.path.clone(), None, module.programs.iter().collect()));
            }
        }
        // The modules of the program come first.
        found.sort_unstable_by(|(a, ..), (b, ..)| (a.starts_with("std/"), a).cmp(&(b.starts_with("std/"), b)));
        let is_free =
            |module: Option<usize>| !module.is_some_and(|i| lint::leads_back(&project, i));
        // Something with this name is already there, such as a function where a type is needed.
        let is_taken = self.analysis.global(name).is_some();
        let is_item = |files: &[&Program]| !is_module && has(files, name, is_type);
        for (path, ..) in (found.iter()).filter(|(_, i, files)| is_item(files) && is_free(*i)) {
            self.import_item(path, name, span, &mut ways);
        }
        if is_dotted && !is_enum {
            // With `http.Client`, a module without a `Client` can't be the one.
            let is_it =
                |files: &[&Program]| member.is_none_or(|item| has(files, item, is_type_member));
            let is_called = |path: &str| path.rsplit('/').next() == Some(name);
            let found = found.iter().filter(|(path, ..)| is_called(path));
            for (path, ..) in found.filter(|(_, i, files)| is_it(files) && is_free(*i)) {
                let mut imports = self.program.imports.iter();
                let alias = imports.find_map(|import| match &import.kind {
                    ImportKind::Module { alias } if import.path.name == *path => alias.as_ref(),
                    _ => None,
                });
                if let Some(alias) = alias {
                    ways.push(change_to(&alias.name, span));
                } else if !is_taken {
                    let edit = self.new_import(&format!("import \"{path}\""));
                    ways.push((format!("Import \"{path}\""), vec![edit]));
                }
            }
        }
        ways
    }

    /// For `circle.area()`, where `area` is from a trait that this file doesn't import.
    fn ways_to_import_trait(&self, lint: &Lint) -> Option<Vec<Way>> {
        // `area` is a function of the trait `Shape`
        let name = lint.message.split('`').nth(3)?;
        let project = self.project.as_ref()?;
        let declared = lint.labels.iter().find(|l| l.span != lint.span)?;
        let module = project.file_at(declared.span.start).module;
        let mut ways = Vec::new();
        self.import_item(&project.import_path(0, module)?, name, lint.span, &mut ways);
        Some(ways)
    }

    /// The ways to use this item of a module where `span` is.
    fn import_item(&self, path: &str, name: &str, span: Span, ways: &mut Vec<Way>) {
        let own_name = path.rsplit('/').next().unwrap_or_default();
        let mut list = None;
        for import in self.program.imports.iter().filter(|i| i.path.name == path) {
            match &import.kind {
                ImportKind::Module { alias } => {
                    let module = alias.as_ref().map_or(own_name, |alias| &alias.name);
                    ways.push(change_to(&format!("{module}.{name}"), span));
                }
                ImportKind::Names { names, braces } => {
                    if let Some(import) = names.iter().find(|import| import.name.name == name) {
                        ways.push(change_to(&import.local().name, span));
                        return;
                    }
                    list = names.first().zip(names.last()).map(|ends| (ends, *braces));
                }
            }
        }
        if self.analysis.global(name).is_some() {
            return;
        }
        let edits = match list {
            Some(((first, last), braces)) => {
                let (start, end) = (first.name.span.start, last.local().span.end);
                let (open, close) = if braces { ("", "") } else { ("{ ", " }") };
                vec![
                    (Span::new(start, start), open.to_string()),
                    (Span::new(end, end), format!(", {name}{close}")),
                ]
            }
            None => vec![self.new_import(&format!("import {name} from \"{path}\""))],
        };
        ways.push((format!("Import `{name}` from \"{path}\""), edits));
    }

    /// Where a new import goes: after the last one, or before the first item and its comment.
    fn new_import(&self, import: &str) -> (Span, String) {
        let src = &self.text.src;
        let insert = |at: usize, text: String| (Span::new(at, at), text);
        if let Some(last) = self.program.imports.last() {
            let end = last.span.end;
            let line = src[end..].lines().next().unwrap_or_default().trim_end();
            let is_last = line.is_empty() || line.trim_start().starts_with("//");
            return match is_last {
                true => insert(end + line.len(), format!("\n{import}")),
                false => insert(end, format!("; {import}")),
            };
        }
        let is_code = |t: &&Token| !matches!(t.kind, TokenKind::Newline | TokenKind::Eof);
        let first = self.tokens.iter().find(is_code);
        let before = &src[..first.map_or(0, |t| t.span.start)];
        // A comment with an empty line after it is about the whole file.
        let mut at = src.len() - src.trim_start_matches('\u{FEFF}').len();
        let mut pos = at;
        let mut is_empty_line = true;
        while let Some(next) = before[pos..].chars().next() {
            if next == '/' {
                pos = match before[pos..].starts_with("/*") {
                    true => block_comment_end(before.as_bytes(), pos, before.len()),
                    false => before[pos..].find('\n').map_or(before.len(), |n| pos + n),
                };
                is_empty_line = false;
                continue;
            }
            pos += next.len_utf8();
            if next == '\n' {
                at = if is_empty_line { pos } else { at };
                is_empty_line = true;
            }
        }
        insert(at, format!("{import}\n\n"))
    }

    /// The place of a module in the lists of the program, by how an import writes it.
    fn module_called(&self, path: &str) -> Option<usize> {
        let project = self.project.as_ref()?;
        // The open file can have the name of a library, such as `tests/colors.kr`.
        let written = (1..project.modules.len()).find(|&i| project.import_path(0, i).as_deref() == Some(path));
        written.or_else(|| project.modules.iter().position(|module| module.path == path))
    }

    /// The struct or enum with this name in a message of the compiler: `net/http.Box[i64]`, or `Box`
    /// for one in the module of the open file.
    fn item_called(&self, name: &str) -> Option<SymbolId> {
        let name = name.split('[').next()?;
        match name.split_once('.') {
            Some((path, name)) => self.analysis.item_in(self.module_called(path)?, name),
            None => self.analysis.item_in(0, name),
        }
    }

    /// For a problem with something private: the change that adds `pub` where it is declared.
    fn make_public(&self, lint: &Lint, open: &OpenFiles) -> Option<(String, Vec<(Span, String)>)> {
        let code = lint.code?;
        let message = lint.message.as_str();
        let symbols = &self.analysis.symbols;
        // The code can use another name, or can be generic code somewhere else. The message always has
        // the item's own name.
        let words: Vec<&str> = message.split('`').skip(1).step_by(2).collect();
        let member = |owner: SymbolId, name: &str, kind: Kind| {
            let is_it = |s: &Symbol| s.parent == Some(owner) && s.kind == kind && s.name == name;
            symbols.iter().position(is_it)
        };
        let private: Vec<SymbolId> = match code {
            "private-field-in-constructor" => {
                let made = self.item_called(words.first()?)?;
                let is_field = |s: &Symbol| s.kind == Kind::Field && s.parent == Some(made);
                let fields = symbols.iter().enumerate();
                fields
                    .filter(|(_, s)| is_field(s) && !s.is_pub)
                    .map(|(id, _)| id)
                    .collect()
            }
            "private-field" | "private-method" => {
                let kind = if code == "private-field" {
                    Kind::Field
                } else {
                    Kind::Method
                };
                let owner = self.item_called(words.get(1)?)?;
                member(owner, words.first()?, kind).into_iter().collect()
            }
            // `f` is `pub`, but the struct `Own` in it is private
            "private-type-in-public" => self.item_called(words.last()?).into_iter().collect(),
            // function `get` is private to "net/http"
            "private-item" => {
                let path = message.split('"').nth(1)?;
                let item = self
                    .analysis
                    .item_in(self.module_called(path)?, words.first()?);
                item.into_iter().collect()
            }
            _ => return None,
        };
        let private: Vec<&Symbol> = (private.iter().filter(|&&id| self.library_of(id).is_none()))
            .map(|&id| &symbols[id])
            .filter(|s| !s.is_pub && !self.is_in_library(s, open))
            .collect();
        let file = self.file_name(self.text_at(private.first()?.full.start));
        let names: Vec<String> = private.iter().map(|s| s.name.clone()).collect();
        let title = format!(
            "Add `pub` to {}{}",
            list_names(&names, "and"),
            file.replacen(" of ", " in ", 1)
        );
        let edit = |s: &&Symbol| (Span::new(s.full.start, s.full.start), "pub ".to_string());
        Some((title, private.iter().map(edit).collect()))
    }

    // --- names ---

    fn symbol_at(&self, pos: usize) -> Option<SymbolId> {
        self.analysis.symbol_at(pos)
    }

    /// What the name at this position means. An imported name means the item itself, unless it got
    /// another name with `as`.
    fn meaning_at(&self, pos: usize) -> Option<SymbolId> {
        let symbols = &self.analysis.symbols;
        let id = self.symbol_at(pos).or_else(|| {
            // `Cookie` in `import Cookie as Jar`
            let is_name = |s: &Symbol| {
                let name = s.origin.as_ref().and_then(|origin| origin.item_span());
                name.is_some_and(|name| name.start <= pos && pos <= name.end)
            };
            let import = symbols.iter().position(is_name)?;
            Some(self.analysis.target(import)).filter(|&id| id != import)
        })?;
        Some(match symbols[id].has_alias() {
            true => id,
            false => self.analysis.target(id),
        })
    }

    /// Everywhere the name at this position is written, with its declaration first. `with_alias` also
    /// finds the uses of an item that got another name with `as`.
    fn places(&self, pos: usize, with_alias: bool) -> Vec<Span> {
        let Some(id) = self.meaning_at(pos) else {
            return Vec::new();
        };
        let symbols = &self.analysis.symbols;
        let written = |s: &Symbol, spans: &[Span]| -> Vec<Span> {
            let spans = spans.iter();
            spans.map(|&span| self.name_inside(span, &s.name)).collect()
        };
        let mut places = Vec::new();
        for id in self.analysis.same_function(id) {
            let symbol = &symbols[id];
            places.extend(written(symbol, &[symbol.span]));
            places.extend(written(symbol, &symbol.uses));
        }
        for (import, s) in symbols.iter().enumerate() {
            let Some(origin) = s.origin.as_ref().filter(|_| import != id) else {
                continue;
            };
            if origin.target != Some(id) {
                continue;
            }
            places.extend(origin.item_span());
            if with_alias && s.has_alias() {
                places.push(s.span);
            }
            if with_alias || !s.has_alias() {
                places.extend(written(s, &s.uses));
            }
        }
        places
    }

    /// A type written as `(User)` includes its parentheses, so find the name itself.
    fn name_inside(&self, span: Span, name: &str) -> Span {
        let text = self.text_at(span.start).at(span);
        if text == name {
            return span;
        }
        let tokens = lexer::lex_with_recovery(text).0;
        let is_name = |t: &&Token| matches!(&t.kind, TokenKind::Ident(n) if n == name);
        let found = tokens.iter().find(is_name);
        found.map_or(span, |t| t.span.moved(span.start))
    }

    /// The files that could use the name at this position.
    fn reach_of(&self, pos: usize) -> Reach {
        let Some(id) = self.meaning_at(pos) else {
            return Reach::Module;
        };
        let symbols = &self.analysis.symbols;
        let s = &symbols[id];
        let is_pub = |s: &Symbol| match s.is_pub {
            true => Reach::Program,
            false => Reach::Module,
        };
        let parent = s.parent.map(|p| &symbols[p]);
        // A private enum can be given to generic code of another module, which can use its variants.
        let of_enum = |e: &Symbol| is_pub(e).max(Reach::Imports);
        match (s.kind, parent) {
            // An imported name only counts for its file, and `self` for its function.
            _ if s.origin.is_some() || s.name == "self" => Reach::Module,
            (Kind::Let { .. } | Kind::Binding | Kind::TypeParam, _) => Reach::Module,
            // The parameters of a trait's functions have the same names in every `impl`.
            (Kind::Param, _) if !s.stands_for.is_empty() => Reach::Program,
            // A call can name it, as in `connect(port: 80)`.
            (Kind::Param, Some(function)) => is_pub(function),
            (Kind::Variant, Some(parent)) => of_enum(parent),
            (Kind::Field, Some(variant)) if variant.kind == Kind::Variant => variant
                .parent
                .map_or(Reach::Imports, |e| of_enum(&symbols[e])),
            // The function of a trait can be used in every file.
            _ if !s.stands_for.is_empty() => Reach::Program,
            _ => is_pub(s),
        }
    }

    /// Reads more files, if they could use the name at this position.
    fn with_every_use(&self, pos: usize, open: &OpenFiles) -> Option<Doc> {
        let reach = self.reach_of(pos);
        let needs_more = self.project.is_some() && reach > self.reach;
        needs_more.then(|| Doc::open(&self.text.uri, self.text.src.clone(), open, reach))
    }

    /// Where a name is declared. For the path in an import, these are the files of the module.
    fn definition(&self, pos: usize) -> Json {
        if let Some(project) = &self.project {
            let hit = |span: Span| span.start <= pos && pos <= span.end;
            let imports = self.program.imports.iter().zip(&project.files[0].imports);
            for (import, module) in imports {
                if let Some(module) = module.filter(|_| hit(import.path.span)) {
                    let files = project.modules[module].files.iter();
                    let start = |&file: &usize| project.files[file].start;
                    let places = files.map(start).map(|at| self.location(Span::new(at, at)));
                    return places.collect::<Vec<_>>().into();
                }
            }
        }
        let id = self.symbol_at(pos).or_else(|| self.meaning_at(pos));
        id.map_or(Json::Null, |id| {
            let id = self.analysis.target(id);
            self.location(self.analysis.symbols[id].span)
        })
    }

    /// The path in every import, with the file that it leads to. That is the file that declares the
    /// first name in the import, or else the one that is called like the module.
    fn links(&self) -> Json {
        let Some(project) = &self.project else {
            return Vec::new().into();
        };
        let imports = self.program.imports.iter().zip(&project.files[0].imports);
        let link = |(import, module): (&Import, &Option<usize>)| {
            let files = &project.modules[(*module)?].files;
            let is_main = |&&file: &&usize| {
                let name = project.files[file].path.file_stem();
                name.and_then(|name| name.to_str()) == import.path.name.rsplit('/').next()
            };
            let file = files.iter().find(is_main).or(files.first())?;
            let text = match &import.kind {
                ImportKind::Names { names, .. } => names.iter().find_map(|name| {
                    let id = self.symbol_at(name.local().span.start)?;
                    let declared = self.analysis.symbols[self.analysis.target(id)].span;
                    Some(self.text_at(declared.start)).filter(|_| !self.is_here(declared))
                }),
                ImportKind::Module { .. } => None,
            };
            let text = text.unwrap_or_else(|| self.text_at(project.files[*file].start));
            let name = text.uri.rsplit('/').next().unwrap_or_default();
            let path = between_quotes(&self.text.src, import.path.span);
            Some(Json::obj([
                ("range", self.range(path)),
                ("target", text.uri.as_str().into()),
                ("tooltip", format!("Open {name}").into()),
            ]))
        };
        imports.filter_map(link).collect::<Vec<_>>().into()
    }

    /// The buttons that run the program and each of its tests. `kraken` reads the file from the disk,
    /// so there are none for a file that isn't there. For the program of a `kraken.toml`, the button also
    /// gets the folder of the project, because `kraken run` only uses its settings without a file.
    fn run_buttons(&self) -> Json {
        let Some(path) = path_of(&self.text.uri) else {
            return Vec::new().into();
        };
        let project = project_folder(&path).and_then(|folder| manifest::load(folder).ok());
        let project = project.filter(|project| project.entry.as_ref() == Some(&path));
        let project = project.map(|project| uri_of(&project.root));
        let button = |span: Span, title: &str, command: &str, name: Option<&str>| {
            let uri = self.text.uri.as_str();
            let arguments = std::iter::once(uri).chain(name).map(Json::from);
            let command = Json::obj([
                ("title", title.into()),
                ("command", command.into()),
                ("arguments", arguments.collect::<Vec<_>>().into()),
            ]);
            Json::obj([("range", self.range(span)), ("command", command)])
        };
        let items = self.program.items.iter().filter_map(|item| match item {
            Item::Fn(f) if f.name.name == "main" => {
                Some(button(f.name.span, "Run", RUN, project.as_deref()))
            }
            Item::Test(t) => Some(button(
                t.name.span,
                "Run test",
                RUN_TEST,
                Some(&t.name.name),
            )),
            _ => None,
        });
        items.collect::<Vec<_>>().into()
    }

    // --- who calls what ---

    /// The function whose name is at this position. A variable that always stands for a function counts
    /// as that function.
    fn function_at(&self, pos: usize) -> Option<SymbolId> {
        let id = self.analysis.target(self.meaning_at(pos)?);
        let id = self.analysis.held.get(&id).copied().unwrap_or(id);
        self.analysis.symbols[id].is_function().then_some(id)
    }

    /// The function in an item of the call hierarchy. The file can have a new text since the item was
    /// made, so the name says more than the place.
    fn function_in(&self, item: &Json) -> Option<SymbolId> {
        let uri = item.get("uri").as_str()?;
        let path = path_of(uri);
        // An editor can write the same address in another way.
        let is_here = |t: &Text| t.uri == uri || (path.is_some() && path_of(&t.uri) == path);
        let (file, text) = self.texts().enumerate().find(|(_, text)| is_here(text))?;
        let place = text.byte(item.get("selectionRange").get("start"));
        let symbols = self.analysis.symbols.iter().enumerate();
        let known = symbols.filter(|(_, s)| s.file == file && s.is_function());
        let known = known.map(|(id, s)| {
            let is_other = item.get("name").as_str() != Some(&self.full_name(id));
            (is_other, s.span.start.abs_diff(place), id)
        });
        let best = known
            .min()
            .filter(|(is_other, away, _)| !is_other || *away == 0);
        best.map(|(.., id)| id)
    }

    /// `User.greet` for a function that is written in a type.
    fn full_name(&self, id: SymbolId) -> String {
        let symbols = &self.analysis.symbols;
        let symbol = &symbols[id];
        match symbol.parent {
            Some(parent) => format!("{}.{}", symbols[parent].name, symbol.name),
            None => symbol.name.clone(),
        }
    }

    /// A function in the call hierarchy.
    fn hierarchy_item(&self, id: SymbolId) -> Json {
        let symbol = &self.analysis.symbols[id];
        let kind = if symbol.kind == Kind::Method { 6 } else { 12 };
        let module = |project: &Project| project.modules[symbol.module].shown().to_string();
        let module = self.project.as_ref().map(module).unwrap_or_default();
        Json::obj([
            ("name", self.full_name(id).into()),
            ("detail", module.into()),
            ("kind", kind.into()),
            ("uri", self.text_at(symbol.span.start).uri.as_str().into()),
            ("range", self.range(symbol.full.merge(symbol.span))),
            ("selectionRange", self.range(symbol.span)),
            ("data", self.text.uri.as_str().into()),
        ])
    }

    /// The files to read for the calls of a function, or for the ones inside it.
    fn reach_of_calls(&self, id: SymbolId, incoming: bool) -> Reach {
        let symbol = &self.analysis.symbols[id];
        // Loops, maps and `==` can call a private function of another module.
        let is_open = symbol.is_pub
            || symbol.is_next()
            || symbol.is_equals()
            || symbol.is_for_maps
            || !symbol.stands_for.is_empty();
        if incoming && is_open {
            Reach::Program
        } else if symbol.module != 0 {
            Reach::Imports
        } else {
            Reach::Module
        }
    }

    /// A test in the call hierarchy. It can call functions, but nothing can call it.
    fn hierarchy_test(&self, test: &TestDecl) -> Json {
        Json::obj([
            ("name", test_name(test).into()),
            ("detail", "".into()),
            ("kind", 12.into()),
            ("uri", self.text_at(test.span.start).uri.as_str().into()),
            ("range", self.range(test.span)),
            (
                "selectionRange",
                self.range(Span::new(test.span.start, test.name.span.end)),
            ),
            ("data", self.text.uri.as_str().into()),
        ])
    }

    /// Every function and test that calls this one, or every function that this one calls, with the
    /// places of those calls.
    fn calls(&self, id: SymbolId, incoming: bool) -> Vec<Json> {
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
        enum Caller {
            Function(SymbolId),
            Test(usize),
        }
        let symbols = &self.analysis.symbols;
        let files = self.project.iter().flat_map(|project| &project.files[1..]);
        let programs = std::iter::once(&self.program).chain(files.map(|file| &file.program));
        let items = programs.flat_map(|program| &program.items);
        let tests: Vec<&TestDecl> = items
            .filter_map(|item| match item {
                Item::Test(test) => Some(test),
                _ => None,
            })
            .collect();
        // None of these are inside another one. A call in a constant has no caller.
        let functions = (0..symbols.len()).filter(|&id| symbols[id].is_function());
        let functions = functions.map(|id| (symbols[id].full, Caller::Function(id)));
        let in_tests = tests.iter().enumerate();
        let in_tests = in_tests.map(|(i, test)| (test.span, Caller::Test(i)));
        let mut callers: Vec<(Span, Caller)> = functions.chain(in_tests).collect();
        callers.sort_by_key(|(span, _)| span.start);
        let around = |place: usize| {
            let after = callers.partition_point(|(span, _)| span.start <= place);
            let (span, caller) = callers[after.checked_sub(1)?];
            (place < span.end).then_some(caller)
        };
        let mut found: BTreeMap<Caller, BTreeSet<(usize, usize)>> = BTreeMap::new();
        for &(callee, span) in &self.analysis.called {
            let caller = around(span.start);
            let (this, other) = match incoming {
                true => (Some(Caller::Function(callee)), caller),
                false => (caller, Some(Caller::Function(callee))),
            };
            if let Some(other) = other.filter(|_| this == Some(Caller::Function(id))) {
                let span = self.without_parentheses(span);
                let places = found.entry(other).or_default();
                places.insert((span.start, span.end));
            }
        }
        let mut found: Vec<_> = found.into_iter().collect();
        found.sort_by_key(|(_, places)| places.first().copied());
        let entry = |(other, places): (Caller, BTreeSet<(usize, usize)>)| {
            let ranges = places
                .iter()
                .map(|&(start, end)| self.range(Span::new(start, end)));
            let item = match other {
                Caller::Function(id) => self.hierarchy_item(id),
                Caller::Test(i) => self.hierarchy_test(tests[i]),
            };
            Json::obj([
                (if incoming { "from" } else { "to" }, item),
                ("fromRanges", ranges.collect::<Vec<_>>().into()),
            ])
        };
        found.into_iter().map(entry).collect()
    }

    /// The `double` in `(double)(2)`.
    fn without_parentheses(&self, span: Span) -> Span {
        let text = self.text_at(span.start).at(span);
        if !text.starts_with('(') {
            return span;
        }
        let tokens = lexer::lex_with_recovery(text).0;
        let mut tokens = tokens.iter().skip_while(|t| t.kind == TokenKind::LParen);
        let name = tokens
            .next()
            .filter(|t| matches!(t.kind, TokenKind::Ident(_)));
        let is_end = |t: &Token| matches!(t.kind, TokenKind::RParen | TokenKind::Eof);
        let name = name.filter(|_| tokens.all(is_end));
        name.map_or(span, |name| name.span.moved(span.start))
    }

    /// Where the type of what is at this position is declared.
    fn type_definition(&self, pos: usize) -> Json {
        let types = self.types_at(pos).into_iter();
        let mut places: Vec<Json> = types
            .map(|id| self.location(self.analysis.symbols[id].span))
            .collect();
        match places.len() {
            0 => Json::Null,
            1 => places.remove(0),
            _ => places.into(),
        }
    }

    /// The structs and enums in the type of a variable, a field, a call or any other value. A type
    /// leads to itself, a variant to its enum, and a function to what it returns.
    fn types_at(&self, pos: usize) -> Vec<SymbolId> {
        let analysis = &self.analysis;
        let word = self.token_at(pos).map(|i| self.tokens[i].span);
        let word = word.unwrap_or(Span::new(pos, pos));
        let value = analysis.value_around(word);
        let Some(id) = self.meaning_at(pos).map(|id| analysis.target(id)) else {
            return value.map_or(Vec::new(), |(_, ty)| analysis.declared_in(ty));
        };
        let symbol = &analysis.symbols[id];
        match symbol.kind {
            Kind::Struct | Kind::Enum | Kind::Trait => vec![id],
            Kind::Variant => symbol.parent.into_iter().collect(),
            Kind::Fn | Kind::Method => {
                // A call knows more, such as what the `T` in a result is.
                let call = value.filter(|_| symbol.span != word);
                let call = call.map(|(_, ty)| ty).into_iter();
                let results = symbol.results.iter().map(|(_, ty, _)| ty);
                analysis.first_declared_in(call.chain(results))
            }
            Kind::Const | Kind::Field | Kind::Param | Kind::Let { .. } | Kind::Binding => {
                let value = value.filter(|(span, _)| span.end == word.end);
                analysis.declared_in(value.map_or(&symbol.ty, |(_, ty)| ty))
            }
            Kind::TypeParam | Kind::Module | Kind::Import => Vec::new(),
        }
    }

    /// What an editor selects around a position, step by step: a word, then the value it is in, then
    /// the line, the block, the function and the file. The smallest one has the next one as its parent.
    fn selection(&self, pos: usize) -> Json {
        let src = &self.text.src;
        let mut around = Around {
            pos,
            text: &self.text,
            found: Vec::new(),
        };
        around.program(&self.program);
        for (open, close) in self.brackets() {
            around.add(Span::new(open.start, close.end));
            around.add(trimmed(src, Span::new(open.end, close.start)));
        }
        let touches = |span: Span| span.start <= pos && pos <= span.end;
        let near = self.tokens.iter().filter(|t| touches(t.span));
        let near = near.filter(|t| !matches!(t.kind, TokenKind::Newline | TokenKind::Eof));
        // A name counts more than a bracket or a comma next to it.
        let is_word =
            |t: &&Token| src[t.span.start..].starts_with(|c| is_word(c) || c == '"' || c == '\'');
        let token = near.max_by_key(|t| (is_word(t), t.span.start == pos));
        let mut text = None;
        if let Some(token) = token {
            around.add(token.span);
            text = match token.kind {
                TokenKind::Str(_) | TokenKind::Char(_) => {
                    Some(between_quotes(src, token.span)).filter(|s| touches(*s))
                }
                TokenKind::FText(_) => Some(token.span),
                _ => None,
            };
        } else {
            let comments = format::comments(src, &self.tokens);
            let spans = comments
                .iter()
                .map(|c| Span::new(c.start, c.start + c.text.len()));
            let spans: Vec<Span> = spans.collect();
            if let Some(i) = spans.iter().position(|&span| touches(span)) {
                text = Some(spans[i]);
                // Lines with `//` under each other are one comment.
                let is_next = |a: usize, b: usize| {
                    let gap = &src[spans[a].end..spans[b].start];
                    comments[a].is_line
                        && comments[b].is_line
                        && gap.trim().is_empty()
                        && !has_empty_line(gap)
                };
                let first = (1..=i).rev().find(|&k| !is_next(k - 1, k)).unwrap_or(0);
                let last = (i + 1..spans.len())
                    .find(|&k| !is_next(k - 1, k))
                    .unwrap_or(spans.len())
                    - 1;
                around.add(spans[first].merge(spans[last]));
            }
        }
        let mut seed = token.map(|t| t.span);
        if let Some(text) = text {
            around.add(text);
            let before = src[text.start..pos].trim_end_matches(is_word_part);
            let after = src[pos..text.end].trim_start_matches(is_word_part);
            let word = Span::new(text.start + before.len(), text.end - after.len());
            seed = Some(word).filter(|w| w.start < w.end).or(seed);
        }
        around.add(Span::new(0, src.len()));
        let mut found = around.found;
        found.sort_by_key(|span| span.end - span.start);
        let mut steps: Vec<Span> = Vec::new();
        for span in seed.into_iter().chain(found) {
            let is_larger = steps.last().is_none_or(|last| {
                span.start <= last.start && last.end <= span.end && span != *last
            });
            if is_larger && span.start < span.end {
                steps.push(span);
            }
        }
        if steps.is_empty() {
            steps.push(Span::new(pos, pos));
        }
        if steps.len() > MAX_STEPS {
            steps.drain(MAX_STEPS / 2..steps.len() - MAX_STEPS / 2);
        }
        let wrap = |parent: Option<Json>, span: &Span| {
            let range = ("range", self.range(*span));
            Some(match parent {
                Some(parent) => Json::obj([range, ("parent", parent)]),
                None => Json::obj([range]),
            })
        };
        steps.iter().rev().fold(None, wrap).unwrap_or(Json::Null)
    }

    /// True on a method's `self`, which always has this name.
    fn is_self(&self, pos: usize) -> bool {
        self.symbol_at(pos).is_some_and(|id| {
            let symbol = &self.analysis.symbols[id];
            symbol.name == "self" && symbol.kind == Kind::Param
        })
    }

    fn is_next_at(&self, pos: usize) -> bool {
        let id = self.meaning_at(pos);
        id.is_some_and(|id| self.analysis.symbols[id].is_next())
    }

    /// True for something from the standard library. Nobody can change its files.
    fn is_in_library(&self, symbol: &Symbol, open: &OpenFiles) -> bool {
        let project = self.project.as_ref();
        project.is_some_and(|project| open.library.has(&project.files[symbol.file].path))
    }

    /// The library that this is a part of, if the open file only uses it.
    fn library_of(&self, id: SymbolId) -> Option<&str> {
        let project = self.project.as_ref()?;
        let library = project.modules.get(self.analysis.symbols[id].module)?.library?;
        Some(&project.libraries[library].name)
    }

    /// Whether this file belongs to the same library, but stands next to its `src`, such as in `examples/`.
    fn is_next_to(&self, id: SymbolId) -> bool {
        let folder = || {
            let project = self.project.as_ref()?;
            Some(&project.libraries[project.modules.get(self.analysis.symbols[id].module)?.library?].folder)
        };
        let own = || project_folder(&path_of(&self.text.uri)?)?.canonicalize().ok();
        folder().is_some_and(|folder| folder.canonicalize().ok().is_some_and(|folder| own() == Some(folder)))
    }

    /// The library itself, and the place of the declaration in it, if this file only stands next to it.
    fn in_its_library(&self, pos: usize, open: &OpenFiles) -> Option<(Doc, usize)> {
        let id = self.meaning_at(pos).filter(|&id| self.is_next_to(id))?;
        let at = self.analysis.symbols[id].span.start;
        let text = self.text_at(at);
        Some((Doc::open(&text.uri, text.src.clone(), open, Reach::Program), at - text.start))
    }

    /// The files next to `src` of this library that could use the name at this position, such as its examples. Each is a
    /// program of its own, so it comes with the place of the declaration in there. None if nobody can tell, because the
    /// libraries of the project can't be used, and so not this one either.
    fn files_next_to_library(&self, pos: usize, open: &OpenFiles) -> Vec<(Doc, Option<usize>)> {
        let is_library = self.project.as_ref().is_some_and(|project| project.own_name.is_some());
        let id = self.meaning_at(pos).filter(|_| is_library && self.reach_of(pos) == Reach::Program);
        let root = path_of(&self.text.uri).and_then(|path| project_folder(&path));
        let (Some(id), Some(root)) = (id, root) else {
            return Vec::new();
        };
        let symbol = &self.analysis.symbols[id];
        let declared = self.text_at(symbol.span.start);
        let mut found = Vec::new();
        let mut folders = vec![root.clone()];
        while let Some(folder) = folders.pop() {
            for (name, is_folder) in names_in(&folder, &open.texts) {
                let path = folder.join(&name);
                if path.is_symlink() || folder == root && name == manifest::SOURCES {
                    continue;
                }
                if is_folder {
                    // A folder with its own `kraken.toml` is another project.
                    folders.extend(Some(path).filter(|path| name != "target" && !path.join(MANIFEST).is_file()));
                    continue;
                }
                let text = Some(&path).filter(|_| name.ends_with(".kr"));
                let text = text.and_then(|path| open.texts.get(path).cloned().or_else(|| fs::read_to_string(path).ok()));
                let Some(text) = text.filter(|text| text.contains(&symbol.name)) else {
                    continue;
                };
                let doc = Doc::open(&open.address(&path), text, open, Reach::Imports);
                let there = doc.texts().find(|text| text.uri == declared.uri).map(|text| text.start);
                let place = there.map(|start| start + symbol.span.start - declared.start);
                if place.is_some() || doc.project.as_ref().is_some_and(|project| project.library_problem.is_some()) {
                    found.push((doc, place));
                }
            }
        }
        // A file that another one imports comes first. So when something is in the way, the message names the right one.
        found.sort_by_key(|(doc, _)| doc.others.len());
        found
    }

    /// Why the name at this place can't be changed to anything else, if that is so.
    fn fixed_name(&self, pos: usize, open: &OpenFiles) -> Option<String> {
        let id = self.meaning_at(pos)?;
        let symbol = &self.analysis.symbols[id];
        let mut all = self.analysis.same_function(id).into_iter();
        if all.any(|id| self.is_in_library(&self.analysis.symbols[id], open)) {
            let written = self.token_at(pos).map(|i| self.tokens[i].span).and_then(|at| self.text.src.get(at.start..at.end));
            let old = symbol.old_name.filter(|old| written == Some(old));
            let (name, now) = (old.unwrap_or(&symbol.name), &symbol.name);
            let more = if old.is_some() { format!(". It is called `{now}` now, and a quick fix changes that") } else { String::new() };
            return Some(format!("`{name}` is part of the standard library, so it can't be renamed{more}"));
        }
        let mut others = self.analysis.same_function(id).into_iter().filter(|&id| !self.is_next_to(id));
        if let Some(library) = others.find_map(|id| self.library_of(id)) {
            let name = &symbol.name;
            return Some(format!("`{name}` is part of the library `{library}`, and other programs can use it too"));
        }
        let mut loops = self.analysis.loops.iter();
        let reason = if symbol.is_auto {
            format!("`auto fn {}` runs by itself", symbol.name)
        } else if symbol.is_equals() {
            "`==` uses it".to_string()
        } else if symbol.is_for_maps {
            "maps use it to find a key".to_string()
        } else if symbol.is_for_json {
            "JSON calls it".to_string()
        } else if symbol.is_c {
            "C has it with this name".to_string()
        } else {
            let calls_it =
                |next: Option<SymbolId>| next == Some(id) || (next.is_none() && symbol.is_next());
            let (_, at) = loops.find(|(next, _)| calls_it(*next))?;
            let line = self.line_column(at.start).0 + 1;
            let file = self.file_name(self.text_at(at.start));
            format!("the loop on line {line}{file} calls it")
        };
        Some(format!(
            "`{}` has to keep this name, because {reason}",
            symbol.name
        ))
    }

    /// What is wrong with the `kraken.toml` of the library that this file is in. Without it, the file stands alone, and
    /// nobody knows which others belong to it.
    fn broken_library(&self) -> Option<String> {
        let project = self.project.as_ref().filter(|project| project.own_name.is_none())?;
        let path = path_of(&self.text.uri)?;
        let root = project_folder(&path).filter(|root| path.starts_with(root.join(manifest::SOURCES)))?;
        // The files of a program are found from its `main.kr`.
        let is_alone = !project.top.join("main.kr").is_file();
        let problem = manifest::load(root.clone()).err().filter(|_| is_alone)?;
        Some(problem.message().replace(&format!("{}/", root.display()), ""))
    }

    /// Renames it in this program, and in the files next to a library. If one of them is in the way, nothing changes.
    fn rename_everywhere(&self, pos: usize, name: &str, open: &OpenFiles) -> Reply {
        if let Some(why) = self.broken_library() {
            return Err((-32803, format!("repair `{MANIFEST}` first, so every use can be found: {why}")));
        }
        let mut files: Vec<(String, Vec<Json>)> = Vec::new();
        // Each reply has the files of the library in it, with the same changes.
        let mut add = |reply: &Json| {
            let Json::Obj(changes) = reply.get("changes") else { return };
            for (uri, edits) in changes {
                let i = files.iter().position(|(there, _)| there == uri).unwrap_or_else(|| {
                    files.push((uri.clone(), Vec::new()));
                    files.len() - 1
                });
                let known = &mut files[i].1;
                for edit in edits.as_arr() {
                    if !known.contains(edit) {
                        known.push(edit.clone());
                    }
                }
            }
        };
        add(&self.rename(pos, name, open)?);
        for (user, at) in self.files_next_to_library(pos, open) {
            let path = path_of(&user.text.uri).unwrap_or_default();
            let root = project_folder(&path).unwrap_or_default();
            let Some(at) = at else {
                let problem = user.project.as_ref().and_then(|project| project.library_problem.as_ref());
                let why = problem.map(|problem| problem.message().replace(&format!("{}/", root.display()), "")).unwrap_or_default();
                return Err((-32803, format!("repair the libraries of this project first, so every use can be found: {why}")));
            };
            let shown = path.strip_prefix(root).unwrap_or(&path).display();
            add(&user.rename(at, name, open).map_err(|(code, why)| (code, format!("{why} (in `{shown}`)")))?);
        }
        let files = files.into_iter().map(|(uri, edits)| (uri, edits.into())).collect();
        Ok(Json::obj([("changes", Json::Obj(files))]))
    }

    fn rename(&self, pos: usize, name: &str, open: &OpenFiles) -> Reply {
        let is_name = lexer::lex(name).is_ok_and(|tokens| {
            matches!(&tokens[..], [t, ..] if matches!(&t.kind, TokenKind::Ident(n) if n == name))
        });
        if !is_name {
            return Err((-32602, format!("`{name}` can't be used as a name")));
        }
        let refuse = |text: String| Err((-32803, text));
        if self.is_self(pos) {
            return refuse("`self` always has this name".to_string());
        }
        let is_self_type = |t: &Token| matches!(&t.kind, TokenKind::Ident(name) if name == SELF);
        let mut here = self
            .tokens
            .iter()
            .filter(|t| t.span.start <= pos && pos <= t.span.end);
        if here.any(is_self_type) {
            return refuse("`Self` always has this name".to_string());
        }
        if let Some(broken) = self.broken_file() {
            return refuse(format!(
                "fix the syntax errors{broken} first, so every use can be found"
            ));
        }
        let Some(id) = self.meaning_at(pos) else {
            return refuse("there is no name here to change".to_string());
        };
        let old = &self.analysis.symbols[id];
        if name == old.name {
            return Ok(self.edits(Vec::new()));
        }
        if let Some(reason) = self.fixed_name(pos, open) {
            return refuse(reason);
        }
        let is_type = matches!(
            old.kind,
            Kind::Struct | Kind::Enum | Kind::Trait | Kind::TypeParam
        );
        let built_in = PRIMITIVES.contains(&name)
            || name == "void"
            || BUILTIN_FUNCTIONS.iter().any(|b| b.0 == name);
        let is_import = old.origin.is_some();
        if matches!(name, "self" | "_" | SELF)
            || (built_in && (is_type || is_import || matches!(old.kind, Kind::Fn | Kind::Const)))
            || (matches!(old.kind, Kind::Method | Kind::Field) && name == "copy")
            || (old.kind == Kind::Method && name == "equals")
        {
            return refuse(format!("`{name}` already means something in Kraken"));
        }
        let is_plain = old.params.is_empty() && old.type_params.is_empty() && old.ty == Ty::Void;
        if name == "main" && old.kind == Kind::Fn && !is_plain {
            let text = "`main` can't take parameters, return a value or fail";
            return refuse(text.to_string());
        }
        let mut args = self.analysis.unresolved_args.iter();
        let in_variant = old
            .parent
            .is_some_and(|p| self.analysis.symbols[p].kind == Kind::Variant);
        let unclear = match old.kind {
            Kind::Field | Kind::Method | Kind::Variant if !in_variant => {
                let mut members = self.analysis.unresolved.iter();
                members.find(|u| u.name == old.name)
            }
            _ => args.find(|(param, _)| *param == id).map(|(_, name)| name),
        };
        if let Some(unclear) = unclear {
            let line = self.line_column(unclear.span.start).0 + 1;
            let file = self.file_name(self.text_at(unclear.span.start));
            return refuse(format!(
                "can't tell which `{}` line {line}{file} means, so this could break it",
                old.name
            ));
        }
        // A `Self` stays, whatever the type is called.
        let is_self = |at: &Span| self.text_at(at.start).at(*at) == SELF;
        let mut places = self.places(pos, false);
        places.retain(|at| !is_self(at));
        let mut edits: Vec<(Span, String)> =
            places.iter().map(|&at| (at, name.to_string())).collect();
        if old.kind == Kind::Param {
            self.keep_underscores(id, pos, name, &mut edits);
        }
        if let Some(origin) = &old.origin {
            // The other module keeps its name, so this file gives it another one with `as`.
            let is_own = name == origin.own_name();
            if !old.has_alias() {
                let end = Span::new(origin.end, origin.end);
                edits[0] = (end, format!(" as {name}"));
            } else if is_own {
                // Only the `as` and the name go. There can be comments around the `as`.
                edits[0] = (self.with_space_before(old.span), String::new());
                let first = self.tokens.partition_point(|t| t.span.start < origin.end);
                if let Some(word) = self.tokens[first..]
                    .iter()
                    .find(|t| t.kind == TokenKind::As)
                {
                    edits.push((self.with_space_before(word.span), String::new()));
                }
            }
        }
        if !self.same_names(&self.with_edits(&edits, open), name) {
            return refuse(format!(
                "`{name}` is already the name of something else here"
            ));
        }
        Ok(self.edits(edits))
    }

    /// A parameter that nothing uses can be called `_by`, where the trait and the calls have `by`. When one of them
    /// gets a new name, the others keep what they have in front.
    fn keep_underscores(
        &self,
        param: SymbolId,
        pos: usize,
        new: &str,
        edits: &mut Vec<(Span, String)>,
    ) {
        let old = &self.analysis.symbols[param];
        let written = |at: Span| self.text_at(at.start).at(at);
        let here = edits
            .iter()
            .find(|(at, _)| at.start <= pos && pos <= at.end);
        let here = here.map_or("", |(at, _)| written(*at));
        let plain = match here.starts_with('_') {
            true => new.strip_prefix('_').unwrap_or(new),
            false => new,
        };
        for (at, text) in edits.iter_mut() {
            let written = written(*at);
            let is_own = written == here && (*at == old.span || old.uses.contains(at));
            if !is_own {
                *text = match written.starts_with('_') {
                    true => format!("_{plain}"),
                    false => plain.to_string(),
                };
            }
        }
        edits.retain(|(at, text)| written(*at) != text);
    }

    /// Changes to one or more files.
    fn edits(&self, edits: Vec<(Span, String)>) -> Json {
        let mut files: Vec<(String, Json)> = Vec::new();
        for text in self.texts() {
            let is_in = |span: Span| std::ptr::eq(self.text_at(span.start), text);
            let here = edits.iter().filter(|(span, _)| is_in(*span));
            let here: Vec<Json> = here.map(|(span, new)| self.edit(*span, new)).collect();
            if !here.is_empty() {
                files.push((text.uri.clone(), here.into()));
            }
        }
        Json::obj([("changes", Json::Obj(files))])
    }

    /// The program after these changes.
    fn with_edits(&self, edits: &[(Span, String)], open: &OpenFiles) -> Doc {
        let texts = self.texts().map(|text| {
            let is_in = |span: Span| std::ptr::eq(self.text_at(span.start), text);
            let here = edits.iter().filter(|(span, _)| is_in(*span));
            let moved = |span: Span| Span::new(span.start - text.start, span.end - text.start);
            let here = here
                .map(|(span, new)| (moved(*span), new.clone()))
                .collect();
            lint::apply(&text.src, here)
        });
        self.with_texts(texts.collect(), open)
    }

    /// Says which file this is, unless it is the open one: ` of net/http.kr`.
    fn file_name(&self, text: &Text) -> String {
        let project = self.project.as_ref();
        let i = self.others.iter().position(|t| std::ptr::eq(t, text));
        let (Some(project), Some(i)) = (project, i) else {
            return String::new();
        };
        let file = &project.files[i + 1].path;
        let path = project.in_library(&project.files[i + 1]);
        let path = path.unwrap_or_else(|| file.strip_prefix(&project.top).unwrap_or(file).to_path_buf());
        format!(" of {}", path.display())
    }

    /// The first file that can't be read completely: nothing for the open one, or ` of net/http.kr`.
    fn broken_file(&self) -> Option<String> {
        if !self.syntax_errors.is_empty() {
            return Some(String::new());
        }
        let files = self.project.iter().flat_map(|project| &project.files);
        let is_read = |file: &LoadedFile| self.reach > Reach::Module || file.module == 0;
        let is_broken = |file: &LoadedFile| is_read(file) && lint::is_broken(file);
        let i = files.skip(1).position(is_broken)?;
        Some(self.file_name(&self.others[i]))
    }

    fn with_space_before(&self, span: Span) -> Span {
        let before = self.text.src[..span.start].trim_end_matches([' ', '\t']);
        Span::new(before.len(), span.end)
    }

    /// True when every name in `new` still means the same thing as in this program. If `name` is
    /// already taken, it would join two things together, or hide one of them.
    fn same_names(&self, new: &Doc, name: &str) -> bool {
        let shape = |doc: &Doc| {
            let words = |text: &Text| {
                let tokens = lexer::lex_with_recovery(&text.src).0;
                let starts = tokens.iter().map(|t| t.span.start + text.start);
                starts.collect::<Vec<usize>>()
            };
            let files: Vec<Vec<usize>> = doc.texts().map(words).collect();
            // Counted from the end, because an `as` changes how many words there are in the imports.
            let token = |at: usize| {
                let file = doc.others.partition_point(|t| t.start <= at);
                let after = files[file].partition_point(|&start| start < at);
                (file, files[file].len() - after)
            };
            let symbols = doc.analysis.symbols.iter();
            symbols
                .map(|s| {
                    let mut uses: Vec<_> = s.uses.iter().map(|u| token(u.start)).collect();
                    uses.sort_unstable();
                    let declared = s.origin.is_none().then(|| token(s.span.start));
                    (declared, uses)
                })
                .collect::<Vec<_>>()
        };
        shape(self) == shape(new) && self.clashes(name) == new.clashes(name)
    }

    /// How many pairs of things can't both have this name. Two fields with the same name, or two
    /// functions, are a mistake even if nothing uses them.
    fn clashes(&self, name: &str) -> usize {
        let symbols = &self.analysis.symbols;
        let in_struct = |s: &Symbol| s.parent.is_some_and(|p| symbols[p].kind == Kind::Struct);
        let is_item = |s: &Symbol| s.kind.is_item();
        let is_import = |s: &Symbol| s.origin.is_some();
        let clash = |a: &Symbol, b: &Symbol| match (a.kind, b.kind) {
            _ if a.module != b.module => false,
            // An import is only for its own file, but the items of a module are for all its files.
            _ if is_import(a) && is_import(b) => a.file == b.file,
            _ if is_import(a) || is_import(b) => is_item(a) || is_item(b),
            _ if is_item(a) && is_item(b) => true,
            (Kind::Param, Kind::Param) => a.visible.end == b.visible.end,
            // A method can have the same name as a field, but not as a variant.
            (Kind::Method, Kind::Field) | (Kind::Field, Kind::Method) if in_struct(a) => false,
            (Kind::Field | Kind::Method | Kind::Variant, _) => {
                !b.kind.is_local() && a.parent.is_some() && a.parent == b.parent
            }
            _ => false,
        };
        // A type parameter can't have the name of a type, or of one from the type around it.
        let hides = |param: &Symbol, s: &Symbol| match s.kind {
            _ if param.kind != Kind::TypeParam || param.module != s.module => false,
            Kind::Struct | Kind::Enum | Kind::Trait => true,
            Kind::Import | Kind::Module => param.file == s.file,
            Kind::TypeParam => {
                s.visible.start < param.visible.start && param.visible.end <= s.visible.end
            }
            _ => false,
        };
        let named: Vec<&Symbol> = symbols.iter().filter(|s| s.name == name).collect();
        let mut count = 0;
        for (i, a) in named.iter().enumerate() {
            for b in &named[i + 1..] {
                count += usize::from(clash(a, b) || hides(a, b) || hides(b, a));
            }
        }
        count
    }

    /// The `//` comment lines directly above a declaration.
    fn doc_comment(&self, symbol: &Symbol) -> String {
        let text = self.text_at(symbol.full.start);
        let lines = text.comment_above(symbol.full.start).into_iter().rev();
        lines.map(comment_text).collect::<Vec<_>>().join("\n")
    }

    /// What the editor says about a module of the program.
    fn module_doc(&self, module: usize) -> String {
        let Some(module) = self.project.as_ref().map(|p| (p, &p.modules[module])) else {
            return String::new();
        };
        let (project, module) = module;
        let files = module.files.iter().map(|&file| &project.files[file]);
        let files = files.map(|file| {
            let name = file.path.file_stem().unwrap_or_default();
            (
                name.to_string_lossy(),
                &self.text_at(file.start).src[..],
                &file.program,
            )
        });
        about_module(module.shown(), files)
    }

    fn token_at(&self, pos: usize) -> Option<usize> {
        self.tokens.iter().position(|t| {
            matches!(t.kind, TokenKind::Ident(_)) && t.span.start <= pos && pos <= t.span.end
        })
    }

    /// True for a name that is being declared: after `fn`, or directly inside an `enum`. While that
    /// line isn't finished, the name could be mistaken for a call to something else.
    fn is_declared_at(&self, name: usize) -> bool {
        let kind = |i: Option<usize>| i.map(|i| &self.tokens[i].kind);
        if kind(name.checked_sub(1)) == Some(&TokenKind::Fn) {
            return true;
        }
        // Goes back from `end` to the bracket that is still open there.
        let open_before = |end: usize| {
            let mut depth = 0usize;
            self.tokens[..end].iter().rposition(|t| match t.kind {
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                    depth += 1;
                    false
                }
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => {
                    let found = depth == 0;
                    depth = depth.saturating_sub(1);
                    found
                }
                _ => false,
            })
        };
        let Some(brace) = open_before(name).filter(|&i| self.tokens[i].kind == TokenKind::LBrace)
        else {
            return false;
        };
        // `enum Tree {` or `enum Tree[K, V] {`
        let mut end = brace;
        if kind(end.checked_sub(1)) == Some(&TokenKind::RBracket) {
            end = open_before(end - 1).unwrap_or(0);
        }
        kind(end.checked_sub(2)) == Some(&TokenKind::Enum)
    }

    /// What the type parameters are in the call at this position: "`T` is `int`."
    fn types_of_call(&self, pos: usize) -> Option<String> {
        let start = self.tokens[self.token_at(pos)?].span.start;
        let types = self.analysis.filled.get(&start)?;
        let mut known: Vec<_> = types.iter().filter(|(_, ty)| **ty != Ty::Unknown).collect();
        // Code inside a generic type often passes its own `T` along, which says nothing new.
        let is_itself = |(name, ty): &(&String, &Ty)| matches!(ty, Ty::Named(n) if n == *name);
        if known.iter().all(is_itself) {
            return None;
        }
        known.sort_by_key(|(name, _)| *name);
        let known: Vec<String> = known
            .iter()
            .map(|(t, ty)| format!("`{t}` is `{ty}`"))
            .collect();
        Some(format!("{}.", known.join(", ")))
    }

    /// The import whose path or name is written at this position.
    fn import_at(&self, pos: usize) -> Option<SymbolId> {
        let hit = |span: Span| span.start <= pos && pos <= span.end;
        let is_name = |t: &Token| matches!(t.kind, TokenKind::Ident(_) | TokenKind::Str(_));
        self.tokens.iter().find(|t| is_name(t) && hit(t.span))?;
        self.analysis
            .symbols
            .iter()
            .position(|s| s.origin.is_some() && hit(s.full))
    }

    fn hover(&self, pos: usize) -> Json {
        if let Some(id) = self.symbol_at(pos).or_else(|| self.import_at(pos)) {
            return self.hover_on(id, pos);
        }
        let Some(i) = self.token_at(pos) else {
            return self.hover_on_option(pos);
        };
        let name = &self.text.src[self.tokens[i].span.start..self.tokens[i].span.end];
        // The analysis doesn't see a call that isn't finished, so look for the name here.
        let (found, before) = self.called_at(i);
        if let Some(ty) = before {
            if let Some(id) = found {
                return self.hover_on(id, pos);
            }
            if let Ty::TypeName(number, _) = &ty
                && let Some((_, doc)) = constants(number).into_iter().find(|c| c.0 == name)
            {
                return hover_text(&format!("{number}.{name}: {number}"), &doc);
            }
            if self.analysis.taken_over.contains(&self.tokens[i].span.start) {
                return hover_text(FROM_OWN_BYTES.signature, FROM_OWN_BYTES.doc);
            }
            return methods_on(&ty)
                .find(|m| m.name == name)
                .map_or(Json::Null, |m| hover_text(m.signature, m.doc));
        }
        if self.is_declared_at(i) {
            return Json::Null;
        }
        // `str` is a function in `str("a")`, and a type everywhere else.
        if !self.is_called(i) {
            return match PRIMITIVES.contains(&name) {
                true => hover_text(name, &type_doc(name)),
                false => Json::Null,
            };
        }
        if self.is_hidden(name, self.tokens[i].span.start) {
            return Json::Null;
        }
        if let Some(id) = found {
            return self.hover_on(id, pos);
        }
        BUILTIN_FUNCTIONS
            .iter()
            .find(|b| b.0 == name)
            .map_or(Json::Null, |b| hover_text(b.1, b.2))
    }

    /// What the option in `f"{price:.2}"` does.
    fn hover_on_option(&self, pos: usize) -> Json {
        let options = self.options().into_iter();
        let mut here = options.filter(|(span, _)| span.start <= pos && pos <= span.end);
        let Some((_, option)) = here.next() else {
            return Json::Null;
        };
        let doc = match option {
            FormatSpec::FloatPrecision(0) => "Rounds to a whole number.".to_string(),
            FormatSpec::FloatPrecision(1) => "Writes 1 digit after the `.`.".to_string(),
            FormatSpec::FloatPrecision(n) => format!("Writes {n} digits after the `.`."),
            FormatSpec::ZeroPadDec(width) => zeros_in_front("Writes", width),
            FormatSpec::Hex { upper, zero_width } => {
                let letters = if upper { "`A` to `F`" } else { "`a` to `f`" };
                let doc = format!("Writes a hexadecimal number, with {letters}.");
                match zero_width {
                    0 => doc,
                    width => format!("{doc} {}", zeros_in_front("It has", width)),
                }
            }
        };
        hover_text(&option.to_string(), &doc)
    }

    /// Every option in formatted text that the compiler knows.
    fn options(&self) -> Vec<(Span, FormatSpec)> {
        let option = |t: &Token| match &t.kind {
            TokenKind::FSpec(text) => Some((t.span, FormatSpec::parse(text).ok()?)),
            _ => None,
        };
        self.tokens.iter().filter_map(option).collect()
    }

    /// What the editor says about something in the program, where it is used at this position.
    fn hover_on(&self, id: SymbolId, pos: usize) -> Json {
        let mut shown = self.analysis.describe(id);
        let target = self.analysis.target(id);
        let symbol = &self.analysis.symbols[target];
        if let Some(origin) = &symbol.origin {
            let module = origin.module.filter(|_| symbol.kind == Kind::Module);
            let doc = module.map_or(String::new(), |module| self.module_doc(module));
            return hover_text(&shown, &doc);
        }
        if target != id {
            shown = format!("{shown}\n{}", self.analysis.describe(target));
        }
        let mut docs = vec![self.doc_comment(symbol)];
        if symbol.kind == Kind::TypeParam {
            let owner = symbol.parent.map_or("", |p| &self.analysis.symbols[p].name);
            docs = vec![match symbol.name.as_str() {
                SELF => "The type that an `impl` is for.".to_string(),
                _ => format!("A type parameter of `{owner}`."),
            }];
        }
        docs.extend(self.types_of_call(pos));
        docs.retain(|d| !d.is_empty());
        hover_text(&shown, &docs.join("\n\n"))
    }

    /// Every pair of brackets, the inner ones first. The quotes of formatted text are here too.
    fn brackets(&self) -> Vec<(Span, Span)> {
        let mut pairs = Vec::new();
        let mut open: Vec<&Token> = Vec::new();
        for token in &self.tokens {
            let opener = match token.kind {
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace | TokenKind::FStart => {
                    open.push(token);
                    continue;
                }
                TokenKind::RParen => TokenKind::LParen,
                TokenKind::RBracket => TokenKind::LBracket,
                TokenKind::RBrace => TokenKind::LBrace,
                TokenKind::FEnd => TokenKind::FStart,
                _ => continue,
            };
            // A `}` also ends everything in there that was never closed, but a `)` doesn't.
            let is_match = |t: &&Token| t.kind == opener || t.kind == TokenKind::LBrace;
            if let Some(i) = open.iter().rposition(is_match)
                && open[i].kind == opener
            {
                pairs.push((open[i].span, token.span));
                open.truncate(i);
            }
        }
        pairs
    }

    /// The lines that can be folded: brackets, texts and comments of more than one line, and the
    /// imports.
    fn folds(&self) -> Json {
        // Where each one ends, by the line it starts in. A line can only have one, so that's the
        // largest.
        let mut found: BTreeMap<usize, (usize, &str)> = BTreeMap::new();
        let mut add = |start: usize, end: usize, kind| {
            let fold = found.entry(start).or_insert((start, kind));
            if end > fold.0 {
                *fold = (end, kind);
            }
        };
        let line = |pos: usize| self.text.line(pos);
        for (open, close) in self.brackets() {
            // The line with the closing bracket stays.
            add(line(open.start), line(close.start).saturating_sub(1), "");
        }
        for token in &self.tokens {
            if matches!(token.kind, TokenKind::Str(_)) {
                add(
                    line(token.span.start),
                    line(token.span.end).saturating_sub(1),
                    "",
                );
            }
        }
        let is_first = |pos: usize| {
            let start = self.text.line_starts[line(pos)];
            let before = self.text.src[start..pos].trim_start_matches('\u{FEFF}');
            before.trim().is_empty()
        };
        let mut last: Option<(usize, usize)> = None;
        for comment in format::comments(&self.text.src, &self.tokens) {
            let (start, end) = (
                line(comment.start),
                line(comment.start + comment.text.len()),
            );
            // Lines with `//` under each other are one comment.
            let is_line = comment.is_line && is_first(comment.start);
            let first = match last {
                Some((first, before)) if is_line && before + 1 == start => first,
                _ => start,
            };
            add(first, end, "comment");
            last = is_line.then_some((first, end));
        }
        let is_empty = |from: usize, to: usize| {
            let i = self.tokens.partition_point(|t| t.span.start < from);
            let mut between = self.tokens[i..].iter().take_while(|t| t.span.end <= to);
            between.all(|t| matches!(t.kind, TokenKind::Newline | TokenKind::Semicolon))
        };
        let mut imports: Option<Span> = None;
        for import in &self.program.imports {
            let all = match imports {
                Some(before) if is_empty(before.end, import.span.start) => {
                    before.merge(import.span)
                }
                _ => import.span,
            };
            add(line(all.start), line(all.end), "imports");
            imports = Some(all);
        }
        let folds = found.into_iter().filter(|(start, (end, _))| end > start);
        let entry = |(start, (end, kind)): (usize, (usize, &str))| {
            let mut entry = vec![
                ("startLine".to_string(), start.into()),
                ("endLine".to_string(), end.into()),
            ];
            if !kind.is_empty() {
                entry.push(("kind".to_string(), kind.into()));
            }
            Json::Obj(entry)
        };
        folds.map(entry).collect::<Vec<_>>().into()
    }

    /// The types of variables that don't say what type they have, for a part of the file.
    /// `with_edits` is for writing a type into the file by clicking on it.
    fn type_hints(&self, range: &Json, with_edits: bool) -> Json {
        let (start, end) = match range.is_null() {
            true => (0, self.text.src.len()),
            false => (self.byte(range.get("start")), self.byte(range.get("end"))),
        };
        let is_here = |(id, s): &(usize, &Symbol)| {
            // The number of an item is one, as anyone can see.
            let is_variable = matches!(s.kind, Kind::Let { .. } | Kind::Binding) && !self.analysis.numbers.contains_key(id);
            let is_shown = is_variable && s.file == 0 && s.name != "_";
            is_shown && start <= s.span.end && s.span.end <= end && s.ty.is_known()
        };
        let mut hints = Vec::new();
        for (_, symbol) in self.analysis.symbols.iter().enumerate().filter(is_here) {
            let after = self
                .tokens
                .partition_point(|t| t.span.start < symbol.span.end);
            let is_value = |t: &&Token| t.span.end <= symbol.full.end;
            let rest = self.tokens[after..].iter().take_while(is_value);
            let rest = &self.tokens[after..after + rest.count()];
            let ty = symbol.ty.to_string();
            let is_let = symbol.kind != Kind::Binding;
            let is_clear = match rest.split_first() {
                _ if !is_let => !self.is_in_loop(after) || self.counts(after),
                Some((t, value)) if t.kind == TokenKind::Eq => self.shows_type(value, &ty),
                // It has a type already, or it isn't finished.
                _ => true,
            };
            if is_clear {
                continue;
            }
            let mut hint = vec![
                ("position".to_string(), self.text.position(symbol.span.end)),
                ("label".to_string(), format!(": {}", shortened(&ty)).into()),
                // 1 is a type, and 2 is the name of a parameter.
                ("kind".to_string(), 1.into()),
            ];
            if shortened(&ty) != ty {
                hint.push(("tooltip".to_string(), ty.as_str().into()));
            }
            // There is no way to write a type in a loop.
            if with_edits && is_let && self.analysis.can_write(&symbol.ty) {
                let at = Span::new(symbol.span.end, symbol.span.end);
                let edits = vec![self.edit(at, &format!(": {ty}"))];
                hint.push(("textEdits".to_string(), edits.into()));
            }
            hints.push(Json::Obj(hint));
        }
        hints.into()
    }

    /// True if the name before this token belongs to a `for`: `x` in `for x in` or `for k, x in`.
    fn is_in_loop(&self, after: usize) -> bool {
        let before: Vec<&TokenKind> = self.tokens[..after]
            .iter()
            .rev()
            .map(|t| &t.kind)
            .take(4)
            .collect();
        use TokenKind::{Comma, For, Ident};
        matches!(
            before[..],
            [Ident(_), For, ..] | [Ident(_), Comma, Ident(_), For]
        )
    }

    /// True if the loop with the name before this token is written with a range, as in `for i in 0..3`.
    fn counts(&self, after: usize) -> bool {
        // The brackets around it all don't matter, as in `for i in (0..3)`.
        let value = self.tokens[after..].iter();
        let value = value.skip_while(|t| t.kind != TokenKind::In).skip(1);
        let mut depth: usize = 0;
        for token in value.skip_while(|t| t.kind == TokenKind::LParen) {
            match token.kind {
                TokenKind::LParen | TokenKind::LBracket => depth += 1,
                TokenKind::RParen | TokenKind::RBracket => {
                    depth = depth.saturating_sub(1);
                }
                TokenKind::LBrace if depth == 0 => return false,
                TokenKind::DotDot | TokenKind::DotDotEq if depth == 0 => return true,
                _ => {}
            }
        }
        false
    }

    /// True if a value makes its type clear by itself: `1`, `"a"`, `User(...)`, `Stack[int].new()` or
    /// `x as u8`.
    fn shows_type(&self, value: &[Token], ty: &str) -> bool {
        let is_simple = |t: &Token| {
            use TokenKind::{Char, False, Float, Int, Str, True};
            matches!(
                t.kind,
                Int { .. } | Float { .. } | Char(_) | Str(_) | True | False
            )
        };
        // The value can start on the next line.
        let is_text = |t: &Token| t.kind != TokenKind::Newline;
        let value = match (
            value.iter().position(is_text),
            value.iter().rposition(is_text),
        ) {
            (Some(first), Some(last)) => &value[first..=last],
            _ => return true,
        };
        let (first, last) = (&value[0], &value[value.len() - 1]);
        // `f"a" == f"b"` starts and ends like one too, but the first one ends before that.
        let is_one_text = || {
            let mut open = 0;
            let ends = value.iter().position(|t| {
                open += usize::from(t.kind == TokenKind::FStart);
                open -= usize::from(t.kind == TokenKind::FEnd);
                open == 0
            });
            ends == Some(value.len() - 1)
        };
        match value {
            [one] if is_simple(one) => return true,
            [sign, one] if sign.kind == TokenKind::Minus && is_simple(one) => return true,
            _ if first.kind == TokenKind::FStart && is_one_text() => return true,
            _ => {}
        }
        let text = self.text.at(first.span.merge(last.span));
        let is_named = |rest: &str| rest.starts_with(['(', '.']);
        text.strip_prefix(ty).is_some_and(is_named)
            || text
                .strip_suffix(ty)
                .is_some_and(|rest| rest.ends_with(" as "))
    }

    fn outline(&self) -> Json {
        let symbols = &self.analysis.symbols;
        let entry = |s: &Symbol, kind: usize, detail: String, children: Vec<Json>| {
            Json::obj([
                ("name", s.name.as_str().into()),
                ("detail", detail.into()),
                ("kind", kind.into()),
                ("range", self.range(s.full.merge(s.span))),
                ("selectionRange", self.range(s.span)),
                ("children", children.into()),
            ])
        };
        let mut items = Vec::new();
        for (id, s) in symbols.iter().enumerate().filter(|(_, s)| s.file == 0) {
            let members = || self.analysis.members(id);
            let function = |s: &Symbol, kind: usize| {
                let types = in_brackets(&s.type_params);
                let detail = format!("{types}({})", params_text(&s.params));
                entry(s, kind, detail, Vec::new())
            };
            // What an `impl` adds is shown there.
            let is_inside = |m: &&Symbol| m.of_trait.is_none() || s.kind == Kind::Trait;
            let methods = self.analysis.methods(id).filter(is_inside);
            let methods = methods.map(|m| function(m, 6));
            items.push(match s.kind {
                Kind::Struct => {
                    let fields = members().map(|m| entry(m, 8, m.ty.to_string(), Vec::new()));
                    entry(
                        s,
                        23,
                        in_brackets(&s.type_params),
                        fields.chain(methods).collect(),
                    )
                }
                Kind::Enum => {
                    let variants =
                        members().map(|m| entry(m, 22, params_text(&m.params), Vec::new()));
                    entry(
                        s,
                        10,
                        in_brackets(&s.type_params),
                        variants.chain(methods).collect(),
                    )
                }
                Kind::Trait => entry(s, 11, String::new(), methods.collect()),
                Kind::Fn => function(s, 12),
                Kind::Const => entry(s, 14, s.ty.to_string(), Vec::new()),
                _ => continue,
            });
        }
        for item in &self.program.items {
            if let Item::Impl(i) = item {
                let functions = symbols.iter().filter(|s| {
                    let is_here = i.span.start <= s.full.start && s.full.end <= i.span.end;
                    s.file == 0 && s.kind == Kind::Method && is_here
                });
                let functions = functions
                    .map(|s| entry(s, 6, format!("({})", params_text(&s.params)), Vec::new()));
                items.push(Json::obj([
                    ("name", self.text.at(i.head()).into()),
                    ("detail", "".into()),
                    ("kind", 5usize.into()),
                    ("range", self.range(i.span)),
                    ("selectionRange", self.range(i.head())),
                    ("children", functions.collect::<Vec<Json>>().into()),
                ]));
            }
            if let Item::Test(t) = item {
                items.push(Json::obj([
                    ("name", test_name(t).into()),
                    ("detail", "".into()),
                    ("kind", 12usize.into()),
                    ("range", self.range(t.span)),
                    ("selectionRange", self.range(t.name.span)),
                    ("children", Vec::<Json>::new().into()),
                ]));
            }
        }
        // Not every editor sorts them.
        let start = |item: &Json| {
            let start = item.get("range").get("start");
            let number = |name: &str| start.get(name).as_usize();
            (number("line"), number("character"))
        };
        items.sort_by_key(start);
        items.into()
    }

    // --- completion ---

    /// The type of the value before the dot that comes just before `start`.
    fn type_before(&self, start: usize) -> Ty {
        self.value_type_before(start).ty
    }

    /// The same, with what can be done with that value.
    fn value_type_before(&self, start: usize) -> Probe {
        let word_end = self.text.src[start..]
            .find(|c: char| !is_word(c))
            .map_or(self.text.src.len(), |n| start + n);
        if let Some(value) = self.probe(start, "", word_end) {
            return value;
        }
        // A function without a body yet: close its brackets and give it an empty one.
        let mut header = self.header_before(start);
        while let Some(ty) = header.filter(|&header| self.is_function_type(header)) {
            header = self.header_before(self.tokens[ty].span.start);
        }
        if let Some(header) = header {
            let (end, close) = self.header_end(header);
            let end = end.max(word_end);
            let rest = format!("{PROBE}{}{close} {{}}\n", &self.text.src[word_end..end]);
            let probed = format!("{}{rest}{}", &self.text.src[..start], &self.text.src[end..]);
            return self.type_at_probe(&probed).unwrap_or_default();
        }
        // The last word before `start` is the dot itself, except in front of a range.
        let dot = if self.is_before_range(start) { "." } else { "" };
        let value = self.value_before(start);
        let found = value.and_then(|value| self.probe_alone(value, start, dot));
        found.unwrap_or_default()
    }

    /// The type of the value that ends with this token, like the `handlers[0]` in `handlers[0](`.
    fn type_ending_at(&self, last: usize) -> Ty {
        let end = self.tokens[last].span.end;
        let found = self.probe(end, ".", end).or_else(|| {
            let value = self.value_start(last)?;
            self.probe_alone(value, end, ".")
        });
        found.unwrap_or_default().ty
    }

    /// The type before the `PROBE` name, if the text from `from` to `to` were `middle` and that name.
    fn probe(&self, from: usize, middle: &str, to: usize) -> Option<Probe> {
        let (before, after) = (&self.text.src[..from], &self.text.src[to..]);
        self.type_at_probe(&format!("{before}{middle}{PROBE}{after}"))
    }

    /// The same with only the value from `value` to `end` on its line, because the line isn't
    /// finished yet, as in `if user.`. `dot` is what is missing between the value and the name.
    fn probe_alone(&self, value: usize, end: usize, dot: &str) -> Option<Probe> {
        let line_end = self.text.src[end..]
            .find('\n')
            .map_or(self.text.src.len(), |n| end + n);
        // Leaves out a comment behind the dot, which would hide the name.
        let mut words = self.tokens.iter().filter(|t| is_before(t, end));
        let last = words.rfind(|t| t.kind != TokenKind::Newline)?;
        let value_text = &self.text.src[value..last.span.end];
        let (start, open, close) = self.place_for(value);
        let (before, after) = (&self.text.src[..start], &self.text.src[line_end..]);
        let probed = format!("{before}{open}{value_text}{dot}{PROBE}{close}{after}");
        self.type_at_probe(&probed)
    }

    /// Where this value can stand without the rest of its line, and what has to be around it there. That
    /// is where its line starts, unless text over several lines goes on there.
    fn place_for(&self, value: usize) -> (usize, &'static str, &'static str) {
        if let Some(start) = self.condition_after_let(value) {
            return (start, " ", " {}");
        }
        let (line, _) = self.line_column(value);
        let is_above = |t: &Token| self.text.line(t.span.start) < line;
        let mut place = (self.text.line_starts[line], "", "");
        let mut open: Vec<&Token> = Vec::new();
        for t in self.tokens.iter().take_while(|t| is_before(t, value)) {
            let first = match t.kind {
                TokenKind::FStart | TokenKind::LBrace => {
                    open.push(t);
                    None
                }
                TokenKind::FEnd | TokenKind::RBrace => open.pop(),
                TokenKind::Str(_) => Some(t),
                _ => None,
            };
            // `""" + if user.`, where the text needs its end.
            let is_text = t.kind != TokenKind::RBrace;
            if is_text && first.is_some_and(is_above) && self.text.line(t.span.end) == line {
                place = (t.span.end, "\n", "");
            }
        }
        let is_long = |t: &&Token| t.kind == TokenKind::FStart && is_above(t);
        let text = open.iter().position(is_long);
        match text.and_then(|text| open.get(text + 1)) {
            Some(brace) => (brace.span.end, "", "}"),
            _ => place,
        }
    }

    /// Where the condition with this value starts, if it can use the `x` of an `if let x = f();`. In an
    /// `else if` after it, that is the condition there.
    fn condition_after_let(&self, value: usize) -> Option<usize> {
        let end = self.tokens.partition_point(|t| is_before(t, value));
        let mut start = None;
        let mut depth = 0;
        for i in (0..end).rev() {
            let next = self.tokens.get(i + 1).map(|t| &t.kind);
            match self.tokens[i].kind {
                TokenKind::RBrace if depth == 0 && next != Some(&TokenKind::Else) => return None,
                TokenKind::RBrace | TokenKind::RParen | TokenKind::RBracket => depth += 1,
                TokenKind::LBrace if depth == 0 => return None,
                TokenKind::LBrace | TokenKind::LParen | TokenKind::LBracket if depth > 0 => {
                    depth -= 1;
                }
                _ if depth > 0 => {}
                TokenKind::Let if i == 0 || self.tokens[i - 1].kind != TokenKind::If => {
                    return None;
                }
                TokenKind::Let if start.is_some() => return start,
                TokenKind::Semicolon | TokenKind::If => {
                    start = start.or(Some(self.tokens[i].span.end));
                }
                _ => {}
            }
        }
        None
    }

    /// The enum before the dot in a pattern, such as `http.Status.Ok`, or the module before it. A
    /// pattern isn't a value, so it has no type of its own.
    fn enum_before(&self, start: usize) -> Option<Ty> {
        let value = &self.text.src[self.value_before(start)?..start];
        let mut parts = value
            .trim_end()
            .trim_end_matches('.')
            .split('.')
            .map(str::trim);
        let first = parts.next()?;
        let symbols = &self.analysis.symbols;
        let id = match parts.next() {
            Some(name) => {
                let mut items = self.analysis.items_of(first).into_iter();
                items.find(|&id| symbols[id].name == name)?
            }
            None => self.analysis.global(first)?,
        };
        let is_enum = parts.next().is_none() && symbols[id].kind == Kind::Enum;
        (is_enum || symbols[id].kind == Kind::Module).then(|| symbols[id].ty.clone())
    }

    /// The type of the value before the `PROBE` name in this text of the open file.
    fn type_at_probe(&self, src: &str) -> Option<Probe> {
        self.analysis_of(src).probe
    }

    /// Reads another version of this file, and closes every `{` that is still open at the end.
    fn analysis_of(&self, src: &str) -> Analysis {
        let (mut tokens, _) = lexer::lex_with_recovery(src);
        // The parser leaves out a function that isn't closed at the end of the file.
        let count = |kind: TokenKind| tokens.iter().filter(|t| t.kind == kind).count();
        let unclosed = count(TokenKind::LBrace).saturating_sub(count(TokenKind::RBrace));
        if let Some(end) = tokens.pop() {
            let close = |kind| Token {
                kind,
                ..end.clone()
            };
            tokens.extend(
                (0..unclosed).flat_map(|_| [TokenKind::Newline, TokenKind::RBrace].map(close)),
            );
            tokens.push(end);
        }
        let (program, _) = parser::parse_with_recovery(&tokens);
        match &self.project {
            Some(project) => Analysis::of_project(project, &program, |file| file.start == 0),
            None => Analysis::new(&program),
        }
    }

    /// True between the first dot and the others in `xs[user...]`, where the name of a field is still
    /// missing. The lexer reads the first two dots as one word.
    fn is_before_range(&self, start: usize) -> bool {
        let (before, after) = self.text.src.split_at(start);
        before.ends_with('.') && !before.ends_with("..") && after.starts_with("..")
    }

    /// Where the value before a dot begins: `users[0].name` in `print(users[0].name.`.
    fn value_before(&self, after_dot: usize) -> Option<usize> {
        let is_range = self.is_before_range(after_dot);
        let is_dot = |t: &Token| match is_range {
            true => t.kind == TokenKind::DotDot && t.span.start + 1 == after_dot,
            false => t.kind == TokenKind::Dot && t.span.end <= after_dot,
        };
        let dot = self.tokens.iter().rposition(is_dot)?;
        self.value_start(self.word_before(dot)?)
    }

    /// The last token before this one that isn't the end of a line. A dot can be on the line below
    /// the value it belongs to.
    fn word_before(&self, i: usize) -> Option<usize> {
        let mut found = self.tokens[..i].iter();
        found.rposition(|t| t.kind != TokenKind::Newline)
    }

    /// Where the value that ends with this token begins.
    fn value_start(&self, last: usize) -> Option<usize> {
        let mut i = last;
        loop {
            // Step over `(...)` and `[...]` to what they belong to.
            while matches!(
                self.tokens[i].kind,
                TokenKind::RParen | TokenKind::RBracket | TokenKind::FEnd
            ) {
                let mut depth = 0usize;
                loop {
                    match self.tokens[i].kind {
                        TokenKind::RParen | TokenKind::RBracket | TokenKind::FEnd => depth += 1,
                        TokenKind::LParen | TokenKind::LBracket | TokenKind::FStart => depth -= 1,
                        _ => {}
                    }
                    if depth == 0 {
                        break;
                    }
                    i = i.checked_sub(1)?;
                }
                if self.tokens[i].kind == TokenKind::FStart {
                    break;
                }
                // `(a + b).` and `[1, 2].` are values by themselves.
                match i.checked_sub(1).map(|i| &self.tokens[i].kind) {
                    Some(TokenKind::Ident(_) | TokenKind::RParen | TokenKind::RBracket) => i -= 1,
                    _ => break,
                }
            }
            match self.word_before(i) {
                Some(dot) if self.tokens[dot].kind == TokenKind::Dot => {
                    i = self.word_before(dot)?
                }
                _ => return Some(self.tokens[i].span.start),
            }
        }
    }

    /// True in the text of `f"{name} is {age}"`, and false in its values.
    fn in_formatted_text(&self, pos: usize) -> bool {
        // What is open: true for a text, false for a `{`.
        let mut open = Vec::new();
        for t in self.tokens.iter().take_while(|t| is_before(t, pos)) {
            match t.kind {
                TokenKind::FStart => open.push(true),
                TokenKind::LBrace => open.push(false),
                TokenKind::FEnd | TokenKind::RBrace => _ = open.pop(),
                _ => {}
            }
        }
        open.last() == Some(&true)
    }

    /// True inside a comment, a string or a character, even if it isn't finished yet.
    fn in_comment_or_text(&self, pos: usize) -> bool {
        if self.in_formatted_text(pos) {
            return true;
        }
        let words = self.tokens.iter().filter(|t| t.kind != TokenKind::Newline);
        let mut at = 0;
        for t in words.take_while(|t| t.span.start < pos) {
            // `:.2` in `f"{price:.2}"`, where nothing can be completed.
            if matches!(t.kind, TokenKind::FSpec(_)) && pos <= t.span.end {
                return true;
            }
            if pos < t.span.end {
                return matches!(t.kind, TokenKind::Str(_) | TokenKind::Char(_));
            }
            // A `"""` without its end takes the rest of the file. The one that ends `f"""` is a word of
            // its own.
            let word = &self.text.src[t.span.start..t.span.end];
            let is_text = matches!(t.kind, TokenKind::Str(_));
            if is_text && word.starts_with(QUOTES) && !has_end(word) {
                return true;
            }
            at = t.span.end;
        }
        // Between two words there are only comments, and text that has no end. A `:` is only there if
        // it starts such a `:.2` without its `}`.
        while at < pos {
            let rest = &self.text.src[at..];
            let line = rest.find(['\n', '\r']).unwrap_or(rest.len());
            if rest.starts_with("/*") {
                // With one more character, a comment that is never closed ends after the file does.
                let text = format!("{rest} ");
                at += block_comment_end(text.as_bytes(), 0, text.len());
                if pos < at {
                    return true;
                }
            } else if rest.starts_with("//") || rest.starts_with(['"', '\'']) {
                at += line;
                if pos <= at {
                    return true;
                }
            } else if rest.starts_with(':') {
                return true;
            } else {
                at += rest.chars().next().map_or(1, char::len_utf8);
            }
        }
        false
    }

    fn completion(&self, pos: usize, snippets: bool) -> Json {
        if let Some(items) = self.fields_for_json(pos) {
            return items.into();
        }
        if self.in_comment_or_text(pos) {
            return Vec::new().into();
        }
        let start = self.text.src[..pos]
            .rfind(|c: char| !is_word(c))
            .map_or(0, |at| {
                at + self.text.src[at..].chars().next().map_or(1, char::len_utf8)
            });
        if let Some(words) = self.words_after(start) {
            if let Some(items) = self.items_to_import(start) {
                return items.into();
            }
            let words = words.iter().map(|word| item(word, 14, "keyword", ""));
            let close = self.close_function(start, snippets);
            return words.chain(close).collect::<Vec<_>>().into();
        }
        // The dot can be on an earlier line, but not in a comment.
        let mut before = self.tokens.iter().rev().filter(|t| is_before(t, start));
        let last = before.find(|t| t.kind != TokenKind::Newline);
        let is_dot = last.is_some_and(|t| t.kind == TokenKind::Dot) || self.is_before_range(start);
        let items = if is_dot {
            let value = self.value_type_before(start);
            let mut items = self.members_of(&value, snippets);
            if value.ty == Ty::Unknown
                && let Some(ty) = self.enum_before(start)
            {
                // Only a constant, an enum or one of its variants can be part of a pattern.
                let name = Probe {
                    ty,
                    ..Probe::default()
                };
                items = self.members_of(&name, snippets);
                items.retain(|i| matches!(i.get("kind").as_usize(), Some(13 | 21 | VARIANT)));
            }
            if self.header_before(start).is_some() {
                // `from p.` can only be followed by a field.
                items.retain(|i| i.get("kind").as_usize() == Some(FIELD));
            }
            items
        } else if self.is_in_limit(start) {
            // Only a trait can stand here, or the module it is in.
            let mut items = self.names_at(start, snippets);
            items.retain(|i| matches!(i.get("kind").as_usize(), Some(TRAIT | 9)));
            items
        } else if let Some(header) = self.header_before(start) {
            self.names_in_header(header, start, snippets)
        } else {
            let mut items = self.names_at(start, snippets);
            items.extend(self.close_function(start, snippets));
            items
        };
        items.into()
    }

    /// True after the `:` or a `+` in the type parameters of a declaration, as in `fn total[T: Shape + |`.
    fn is_in_limit(&self, pos: usize) -> bool {
        let before = &self.tokens[..self.tokens.partition_point(|t| is_before(t, pos))];
        let Some(open) = before.iter().rposition(|t| t.kind == TokenKind::LBracket) else {
            return false;
        };
        let (mut in_limit, mut names) = (false, true);
        for token in &before[open + 1..] {
            match &token.kind {
                TokenKind::Colon => in_limit = true,
                TokenKind::Comma => in_limit = false,
                TokenKind::Ident(_) | TokenKind::Dot | TokenKind::Plus | TokenKind::Newline => {}
                _ => names = false,
            }
        }
        // `struct Pair[`, or `for geo.Pair[` in an `impl`
        let mut words = before[..open].iter().rev().map(|t| &t.kind);
        let last = [words.next(), words.next(), words.next(), words.next()];
        let starts = {
            use TokenKind::{Dot, Enum, Fn, For, Ident, Struct};
            matches!(
                last,
                [Some(Ident(_)), Some(Fn | Struct | Enum | For), ..]
                    | [Some(Ident(_)), Some(Dot), Some(Ident(_)), Some(For)]
            )
        };
        in_limit && names && starts
    }

    /// The fields or variants that can be written here, if this is inside the quotes of a name in the list that
    /// `fields()` of an `impl Codable` returns.
    fn fields_for_json(&self, pos: usize) -> Option<Vec<Json>> {
        let is_inside = |span: Span| span.start < pos && pos < span.end;
        let mut all = self.analysis.json_fields.iter();
        let &(owner, body) = all.find(|(_, body)| is_inside(*body))?;
        let mut last = None;
        let mut depth = 0;
        let tokens = self.tokens.iter().filter(|t| t.kind != TokenKind::Newline);
        for t in tokens.skip_while(|t| t.span.start < body.start).take_while(|t| t.span.end < pos) {
            depth += match t.kind {
                TokenKind::LBracket | TokenKind::LParen => 1,
                TokenKind::RBracket | TokenKind::RParen => -1,
                _ => 0,
            };
            last = Some(t);
        }
        // A text without its last quote is not a token.
        let is_text = |t: &Token| matches!(t.kind, TokenKind::Str(_)) && is_inside(t.span);
        let written = self.text.src[last?.span.end..pos].trim_start();
        let is_open = written.strip_prefix('"').is_some_and(|name| name.chars().all(is_word));
        if !is_open && !self.tokens.iter().any(is_text) {
            return None;
        }
        if depth != 1 || !matches!(last?.kind, TokenKind::LBracket | TokenKind::Comma) {
            return None;
        }
        // The one that is written here can stay.
        let is_other = |span: &Span| {
            let is_here = span.start <= pos && pos <= span.end;
            body.start < span.start && span.end < body.end && !is_here
        };
        let is_there = |s: &Symbol| s.uses.iter().any(is_other);
        let fields = self.analysis.members(owner).filter(|s| !is_there(s));
        let shown = |s: &Symbol| match s.kind {
            Kind::Variant => item(&s.name, VARIANT, "", &self.doc_comment(s)),
            _ => item(&s.name, FIELD, &s.ty.to_string(), &self.doc_comment(s)),
        };
        Some(fields.map(shown).collect())
    }

    /// The modules that can be written here, if this is inside the quotes of an import: one folder at
    /// a time, or a file in the top folder.
    fn modules_at(&self, pos: usize, unsaved: &Unsaved) -> Option<Vec<Json>> {
        let is_inside = |span: Span| span.start < pos && pos < span.end;
        let mut imports = self.program.imports.iter();
        let path = imports
            .find(|import| is_inside(import.path.span))?
            .path
            .span;
        let written = &self.text.src[path.start + 1..pos];
        if written.starts_with('/') {
            return Some(Vec::new());
        }
        let before = written.rsplit_once('/').map_or("", |(before, _)| before);
        if !before.is_empty() && !before.split('/').all(is_module_name) {
            return Some(Vec::new());
        }
        // These are never read from the disk.
        if before == "std" {
            let library = library_modules().iter();
            let library = library.map(|m| item(&m.path["std/".len()..], 9, &m.path, &m.doc));
            return Some(library.collect());
        }
        if before.starts_with("std/") {
            return Some(Vec::new());
        }
        // The files of a library start from its own `src`. The ones directly in there are no modules by themselves.
        let folder = path_of(&self.text.uri).and_then(|path| project_folder(&path));
        let is_in_library = self.project.as_ref().is_some_and(|project| project.own_name.is_some());
        let own = folder.and_then(|folder| Some(manifest::load(folder).ok()?.for_file(is_in_library)));
        let own_is_library = own.as_ref().is_some_and(|own| own.entry.is_none());
        let (words, libraries): (Words, Vec<libraries::Library>) = own.and_then(|own| libraries::of(&own).ok()).unwrap_or_default();
        let (word, rest) = before.split_once('/').unwrap_or((before, ""));
        let library = words.get(word).copied().flatten().map(|library| &libraries[library]);
        let has_code = |folder: &Path| {
            let names = names_in(folder, unsaved);
            names
                .iter()
                .any(|(name, is_folder)| !is_folder && name.ends_with(".kr"))
        };
        let mut items = Vec::new();
        let folder_in = |project: &Project| match library {
            Some(library) => library.folder.join(manifest::SOURCES).join(rest),
            None => project.top.join(before),
        };
        let is_library = library.is_some() || own_is_library;
        let names = |project: &Project| names_in(&folder_in(project), unsaved);
        let names = self
            .project
            .iter()
            .flat_map(|p| names(p).into_iter().map(move |n| (p, n)));
        for (project, (name, is_folder)) in names {
            let module = if is_folder {
                let folder = folder_in(project).join(&name);
                let mut inside = names_in(&folder, unsaved).into_iter();
                let has_module = has_code(&folder)
                    || inside.any(|(name, is_folder)| is_folder && has_code(&folder.join(name)));
                Some(name.as_str()).filter(|_| has_module && (name != "target" || is_library))
            } else {
                name.strip_suffix(".kr")
                    .filter(|name| before.is_empty() && *name != "main" && !is_library)
            };
            let Some(module) = module.filter(|name| is_module_name(name)) else {
                continue;
            };
            let path = [before, module].join("/");
            let path = path.trim_start_matches('/');
            // This file is part of the first module, so it can't import that.
            if path != project.modules[0].path && path != "std" {
                items.push(item(module, 9, path, ""));
            }
        }
        if before.is_empty() {
            let doc = "The modules of the standard library.";
            items.push(item("std", 9, "std", doc));
            items.extend(words.keys().map(|word| item(word, 9, word, "A library in `kraken.toml`.")));
        }
        let mut seen = HashSet::new();
        items.retain(|item| seen.insert(item.get("label").to_string()));
        Some(items)
    }

    /// What can be imported here, if this is where the name of an item goes: in `import { A, | }`.
    fn items_to_import(&self, start: usize) -> Option<Vec<Json>> {
        let project = self.project.as_ref()?;
        let before = self.tokens.iter().rfind(|t| {
            t.span.end <= start && !matches!(t.kind, TokenKind::Newline | TokenKind::Eof)
        })?;
        let starts_name = [TokenKind::Import, TokenKind::LBrace, TokenKind::Comma];
        if !starts_name.contains(&before.kind) {
            return None;
        }
        let is_here = |span: Span| span.start < start && start < span.end;
        let i = (self.program.imports.iter()).position(|import| is_here(import.span))?;
        let ImportKind::Names { names, .. } = &self.program.imports[i].kind else {
            return None;
        };
        let module = project.files[0].imports[i]?;
        let taken = |name: &str| {
            let mut others = names.iter().filter(|n| n.name.span.start != start);
            others.any(|n| n.name.name == name)
        };
        let items = self.analysis.items_in(module).into_iter();
        let items = items.map(|id| (id, &self.analysis.symbols[id]));
        let items = items.filter(|(_, s)| !taken(&s.name));
        let shown = items.map(|(id, s)| {
            let kind = match s.kind {
                Kind::Struct => 22,
                Kind::Enum => 13,
                Kind::Const => 21,
                _ => 3,
            };
            item(
                &s.name,
                kind,
                &self.analysis.describe(id),
                &self.doc_comment(s),
            )
        });
        Some(shown.collect())
    }

    /// `auto fn close(self)`, if a field or function of a struct can start here, and the struct doesn't
    /// have it yet.
    fn close_function(&self, start: usize, snippets: bool) -> Option<Json> {
        let before = self.tokens.partition_point(|t| is_before(t, start));
        // Every bracket that is open, and for a `{` whether it belongs to a struct.
        let (mut open, mut is_struct) = (Vec::new(), false);
        for (i, token) in self.tokens[..before].iter().enumerate() {
            match token.kind {
                TokenKind::Struct => is_struct = true,
                TokenKind::LBrace => open.push((i, std::mem::take(&mut is_struct))),
                TokenKind::LParen => {
                    is_struct = false;
                    open.push((i, false));
                }
                TokenKind::LBracket if !is_struct => open.push((i, false)),
                TokenKind::RParen | TokenKind::RBracket if !is_struct => {
                    // Without one that is open, it is a mistake.
                    let is_brace =
                        |&(i, _): &(usize, bool)| self.tokens[i].kind == TokenKind::LBrace;
                    open.pop_if(|last| !is_brace(last));
                }
                TokenKind::RBrace => {
                    // This also ends every `(` and `[` in there that was never closed.
                    let brace = open
                        .iter()
                        .rposition(|&(i, _)| self.tokens[i].kind == TokenKind::LBrace);
                    open.truncate(brace.unwrap_or(0));
                }
                // The name of the struct, and the names in its brackets.
                TokenKind::Ident(_)
                | TokenKind::LBracket
                | TokenKind::RBracket
                | TokenKind::Comma
                | TokenKind::Newline => {}
                _ => is_struct = false,
            }
        }
        let &(brace, true) = open.last()? else {
            return None;
        };
        let is_word = |t: &&Token| t.kind != TokenKind::Newline;
        let last = self.tokens[..before].iter().rfind(is_word)?;
        let starts_line = self.tokens[before - 1].kind == TokenKind::Newline;
        let can_start = match last.kind {
            TokenKind::LBrace
            | TokenKind::RBrace
            | TokenKind::Comma
            | TokenKind::Semicolon
            | TokenKind::Pub => true,
            // The end of a field.
            TokenKind::Ident(_) | TokenKind::RParen | TokenKind::RBracket | TokenKind::Question => {
                starts_line
            }
            _ => false,
        };
        // The struct can have mistakes in it now, so this goes by its words.
        let mut depth = 0;
        let mut has_close = false;
        for pair in self.tokens[brace..].windows(2) {
            match pair[0].kind {
                TokenKind::LBrace => depth += 1,
                TokenKind::RBrace => depth -= 1,
                // This struct isn't closed, and the next one starts here.
                TokenKind::Struct | TokenKind::Enum if depth == 1 => break,
                TokenKind::Fn if depth == 1 => {
                    has_close |= matches!(&pair[1].kind, TokenKind::Ident(name) if name == "close");
                }
                _ => {}
            }
            if depth == 0 {
                break;
            }
        }
        if !can_start || has_close {
            return None;
        }
        let text = match snippets {
            true => "auto fn close(self) { $0 }",
            false => "auto fn close(self) {}",
        };
        let doc = "Runs by itself when the owner of the value goes away.";
        let item = item("auto fn close(self)", 2, "", doc);
        Some(with_text(item, text, snippets))
    }

    /// In an import, after `pub` and around a new name, only a few words can come next. There are none
    /// where the new name itself or a module goes.
    fn words_after(&self, pos: usize) -> Option<&'static [&'static str]> {
        let before = &self.tokens[..self.tokens.partition_point(|t| is_before(t, pos))];
        let last: Vec<&TokenKind> = before.iter().rev().take(4).map(|t| &t.kind).collect();
        {
            use TokenKind::{Comma, Enum, Fn, For, Ident, Let, Mut, Struct};
            match last[..] {
                [Let, ..] => return Some(&["mut"]),
                [Mut, Let, ..] | [Fn | Struct | Enum | For, ..] | [Comma, Ident(_), For, ..] => {
                    return Some(&[]);
                }
                [Ident(_), For, ..] | [Ident(_), Comma, Ident(_), For] => return Some(&["in"]),
                _ => {}
            }
        }
        if before.last()?.kind == TokenKind::Pub {
            if is_in_c(before) {
                return Some(&["fn", "struct", "union", "const"]);
            }
            let words: &[&str] = &["fn", "struct", "enum", "const"];
            return Some(&words[..if depth(before) > 0 { 1 } else { 4 }]);
        }
        let (word, earlier) = before.split_last()?;
        let declares = |word: &str| DECLARES.contains(&word);
        if matches!(&word.kind, TokenKind::Ident(name) if declares(name))
            && (starts_item(earlier) || earlier.last().is_some_and(|t| t.kind == TokenKind::Pub))
        {
            return Some(&[]);
        }
        let start = before.iter().rposition(|t| t.kind == TokenKind::Import)?;
        let line = &before[start + 1..];
        let ends = |t: &Token| matches!(t.kind, TokenKind::Newline | TokenKind::Semicolon);
        // The import is over at the end of its line, unless that is inside its `{ }`.
        if (0..line.len()).any(|i| ends(&line[i]) && depth(&line[..i]) == 0) {
            return None;
        }
        let in_braces = depth(line) > 0;
        let mut words = line.iter().filter(|t| !ends(t)).rev().map(|t| &t.kind);
        let is_from = |t: &TokenKind| matches!(t, TokenKind::Ident(name) if name == "from");
        let last = words.next();
        let earlier: Vec<&TokenKind> = words.collect();
        let is_alias = earlier.first() == Some(&&TokenKind::As);
        let has_path = earlier.iter().any(|t| matches!(t, TokenKind::Str(_)));
        let has_from = earlier.iter().any(|t| is_from(t));
        Some(match last {
            Some(TokenKind::Str(_)) if !has_from => &["as"],
            Some(TokenKind::RBrace) => &["from"],
            Some(from) if is_from(from) && !earlier.is_empty() => &[],
            Some(TokenKind::Ident(_)) if has_path || (in_braces && is_alias) => &[],
            Some(TokenKind::Ident(_)) if in_braces => &["as"],
            Some(TokenKind::Ident(_)) if is_alias => &["from"],
            Some(TokenKind::Ident(_)) => &["from", "as"],
            _ => &[],
        })
    }

    /// The `fn` whose first line the cursor is on, if there is one. In a function type, it is the `fn`
    /// of that type.
    fn header_before(&self, pos: usize) -> Option<usize> {
        let mut end = self.tokens.partition_point(|t| is_before(t, pos));
        loop {
            let stop = self.tokens[..end]
                .iter()
                .rposition(|t| matches!(t.kind, TokenKind::Fn | TokenKind::LBrace))?;
            if self.tokens[stop].kind == TokenKind::LBrace {
                return None;
            }
            if !self.is_function_type(stop) || self.is_in_type(stop, pos) {
                return Some(stop);
            }
            end = stop;
        }
    }

    /// True if this `fn` starts a type, as in `fn(int) -> int`. A function has a name.
    fn is_function_type(&self, start: usize) -> bool {
        let next = self.tokens.get(start + 1);
        next.is_some_and(|t| t.kind == TokenKind::LParen)
    }

    /// True if the function type that starts here goes on until the cursor.
    fn is_in_type(&self, start: usize, pos: usize) -> bool {
        let (mut depth, mut is_from) = (0, false);
        let rest = self.tokens[start + 1..].iter();
        for token in rest.take_while(|t| is_before(t, pos)) {
            match &token.kind {
                TokenKind::LParen | TokenKind::LBracket => depth += 1,
                TokenKind::RParen | TokenKind::RBracket if depth == 0 => return false,
                TokenKind::RParen | TokenKind::RBracket => depth -= 1,
                _ if depth > 0 => {}
                TokenKind::Ident(name) if name == "from" => is_from = true,
                TokenKind::Arrow | TokenKind::Fails => is_from = false,
                TokenKind::Comma if is_from => {}
                TokenKind::Ident(_)
                | TokenKind::Dot
                | TokenKind::Amp
                | TokenKind::AmpAmp
                | TokenKind::Mut
                | TokenKind::Fn
                | TokenKind::Question => {}
                // Also the `:` of the next parameter, in `g: fn(a: &str) -> &str from a, b: int`.
                _ => return false,
            }
        }
        true
    }

    /// Where a function's first line ends, and the brackets that are still open there.
    fn header_end(&self, header: usize) -> (usize, String) {
        let mut open = Vec::new();
        for (i, token) in self.tokens.iter().enumerate().skip(header + 1) {
            match token.kind {
                TokenKind::Fn if self.is_function_type(i) => {}
                TokenKind::LParen => open.push(')'),
                TokenKind::LBracket => open.push(']'),
                TokenKind::RParen | TokenKind::RBracket => _ = open.pop(),
                TokenKind::Newline if open.is_empty() => {
                    return (token.span.start, String::new());
                }
                TokenKind::LBrace
                | TokenKind::RBrace
                | TokenKind::Fn
                | TokenKind::Struct
                | TokenKind::Enum
                | TokenKind::Eof => {
                    let end = self.tokens[i - 1].span.end;
                    return (end, open.iter().rev().collect());
                }
                _ => {}
            }
        }
        (self.text.src.len(), open.iter().rev().collect())
    }

    /// True where the name of a parameter goes: after `from`, or after a comma in `from a, b`.
    fn after_from(&self, header: usize, pos: usize) -> bool {
        let end = self.tokens.partition_point(|t| is_before(t, pos));
        let is_word = |t: &&Token| !matches!(t.kind, TokenKind::Newline | TokenKind::Eof);
        let before = self.tokens[header..end.max(header)].iter();
        let mut before = before.filter(is_word).rev();
        let is_from = |t: &Token| matches!(&t.kind, TokenKind::Ident(name) if name == "from");
        match before.next() {
            Some(t) if is_from(t) => return true,
            Some(t) if t.kind == TokenKind::Comma => {}
            _ => return false,
        }
        let in_list = |t: &&Token| {
            matches!(
                t.kind,
                TokenKind::Ident(_) | TokenKind::Dot | TokenKind::Comma
            )
        };
        before.take_while(in_list).any(is_from)
    }

    /// What can be written on the first line of a function: types, `from` and `self`. After `from`
    /// come only the parameters, wherever they are in the list.
    fn names_in_header(&self, header: usize, pos: usize, snippets: bool) -> Vec<Json> {
        let word = |t: &Token| match &t.kind {
            TokenKind::Ident(name) => name.clone(),
            _ => String::new(),
        };
        if self.after_from(header, pos) {
            // Inside a parameter, a function type has names of its own.
            let (mut depth, mut params) = (0, Vec::new());
            for pair in self.tokens[header + 1..].windows(2) {
                match pair[0].kind {
                    TokenKind::LParen | TokenKind::LBracket => depth += 1,
                    TokenKind::RParen if depth == 1 => break,
                    TokenKind::RParen | TokenKind::RBracket => depth -= 1,
                    TokenKind::LBrace | TokenKind::Eof => break,
                    TokenKind::Ident(_) if depth == 1 => {
                        let name = word(&pair[0]);
                        if pair[1].kind == TokenKind::Colon || name == "self" {
                            params.push(item(&name, 6, "parameter", ""));
                        }
                    }
                    _ => {}
                }
            }
            return params;
        }
        let mut items = self.names_at(pos, snippets);
        items.push(item(
            "from",
            14,
            "keyword",
            "Says which parameters a borrow comes from: `-> &str from text`.",
        ));
        if depth(&self.tokens[..header]) > 0 && !self.is_function_type(header) {
            items.push(item(
                "self",
                14,
                "keyword",
                "The value a method is called on: `self`, `&self` or `&mut self`.",
            ));
        }
        items
    }

    /// The functions of a type: the ones called on a value, or the ones called on its name.
    fn methods_of<'a>(
        &self,
        all: impl Iterator<Item = &'a Symbol>,
        on: Option<&Probe>,
        snippets: bool,
    ) -> Vec<Json> {
        let on_value = on.is_some();
        let fits = |m: &Symbol| match (on, m.receiver) {
            (Some(value), Some("&mut self")) => !value.is_shared,
            (Some(value), Some("self")) => !value.has_to_stay,
            (on, taken) => on.is_some() == taken.is_some(),
        };
        all.filter(|m| fits(m) && self.analysis.is_visible(m))
            .map(|m| {
                let (header, doc) = (&m.header, self.doc_comment(m));
                call_item(
                    &m.name,
                    if on_value { 2 } else { 3 },
                    header,
                    &doc,
                    &m.params,
                    snippets,
                )
            })
            .collect()
    }

    fn members_of(&self, value: &Probe, snippets: bool) -> Vec<Json> {
        let ty = &value.ty;
        if let Ty::Module(name) = ty {
            let items = self.analysis.items_of(name).into_iter();
            return items
                .map(|id| self.item_named(id, None, snippets))
                .collect();
        }
        if self.analysis.is_unread(ty.target()) {
            // The module isn't there, so nothing is known about it.
            return Vec::new();
        }
        if let Ty::TypeName(name, _) = ty {
            if let Some(id) = self.analysis.type_called(name) {
                let mut items = self.methods_of(self.analysis.methods(id), None, snippets);
                if self.analysis.symbols[id].kind == Kind::Enum {
                    let variants = self.analysis.members(id).map(|v| {
                        let (fields, doc) = (params_text(&v.params), self.doc_comment(v));
                        call_item(&v.name, VARIANT, &fields, &doc, &v.params, snippets)
                    });
                    let variants: Vec<Json> = variants.collect();
                    leave_out_known(&mut items, &variants);
                    items.extend(variants);
                }
                return items;
            }
            if !value.limits.is_empty() {
                // `T.make()`, which every type with the trait has.
                let functions = value
                    .limits
                    .iter()
                    .flat_map(|&id| self.analysis.methods(id));
                return self.methods_of(functions, None, snippets);
            }
            let constants = constants(name).into_iter();
            let constants = constants.map(|(constant, doc)| item(constant, 21, name, &doc));
            let functions = methods_on(ty).map(|m| built_in_item(m, 3, snippets));
            let mut items: Vec<Json> = constants.chain(functions).collect();
            let added = self.analysis.methods_of_built_in(ty);
            let mut added = self.methods_of(added, None, snippets);
            leave_out_known(&mut added, &items);
            items.extend(added);
            return items;
        }
        let mut items = Vec::new();
        if let Ty::Named(name) | Ty::Generic(name, _) = ty.target()
            && let Some(id) = self.analysis.type_called(name)
        {
            if self.analysis.symbols[id].kind == Kind::Struct {
                let fields = self.analysis.members(id);
                let fields = fields.filter(|f| self.analysis.is_visible(f));
                let types = self.analysis.types_in(ty);
                let detail = |f: &Symbol| f.ty.fill(&types).to_string();
                let doc = |f: &Symbol| self.doc_comment(f);
                items.extend(fields.map(|f| item(&f.name, FIELD, &detail(f), &doc(f))));
            }
            items.extend(self.methods_of(self.analysis.methods(id), Some(value), snippets));
        } else {
            let added = self.analysis.methods_of_built_in(ty.target());
            // One of the program is used instead of a built-in one for letters.
            let is_new = |m: &&Symbol| !methods_on(ty).any(|known| known.name == m.name && known.on != On::Letter);
            items.extend(self.methods_of(added.filter(is_new), Some(value), snippets));
            for of_trait in &value.limits {
                let functions = self.analysis.methods(*of_trait);
                items.extend(self.methods_of(functions, Some(value), snippets));
            }
        }
        if *ty != Ty::Unknown {
            // A `&mut` pointer can't be copied, because there can only be one. Neither can a value that
            // closes itself. `extend` copies the items, and it can change a list through a `&mut`.
            let is_mut = matches!(ty, Ty::Ref { mutable: true, .. });
            let can_copy = |ty: &Ty| self.analysis.can_copy(ty);
            let can_run = |m: &&Method| match m.name {
                _ if value.is_shared && m.changes => false,
                _ if value.is_new && m.changes && !m.signature.contains("->") => false,
                "copy" => !is_mut && can_copy(&ty.copied()),
                "extend" => can_copy(ty.target()),
                _ if m.on == On::Letter => self.analysis.method_of(ty, m.name).is_none(),
                _ => true,
            };
            let methods = methods_on(ty).filter(can_run);
            items.extend(methods.map(|m| built_in_item(m, 2, snippets)));
        }
        items
    }

    /// The type parameters that can be used here. This reads the words themselves, so it also works
    /// in a declaration that isn't finished.
    fn type_params_at(&self, pos: usize) -> impl Iterator<Item = &str> {
        let mut found: Vec<(usize, &str)> = Vec::new();
        let mut depth = 0usize;
        let before = self.tokens.iter().take_while(|t| is_before(t, pos));
        for (i, token) in before.enumerate() {
            match token.kind {
                TokenKind::LBrace => depth += 1,
                TokenKind::RBrace => {
                    depth = depth.saturating_sub(1);
                    found.retain(|&(at, _)| at < depth);
                }
                TokenKind::Struct | TokenKind::Enum | TokenKind::Fn => {
                    found.retain(|&(at, _)| at < depth);
                    if self.tokens.get(i + 2).map(|t| &t.kind) != Some(&TokenKind::LBracket) {
                        continue;
                    }
                    let list = &self.tokens[i + 3..];
                    let is_name =
                        |t: &Token| matches!(t.kind, TokenKind::Ident(_) | TokenKind::Comma);
                    let end = list.iter().position(|t| !is_name(t)).unwrap_or(list.len());
                    // Inside its own brackets, a name is still being given, not used.
                    let is_closed = list
                        .get(end)
                        .is_some_and(|t| t.kind == TokenKind::RBracket && t.span.end <= pos);
                    if !is_closed {
                        continue;
                    }
                    found.extend(list[..end].iter().filter_map(|t| match &t.kind {
                        TokenKind::Ident(name) => Some((depth, name.as_str())),
                        _ => None,
                    }));
                }
                _ => {}
            }
        }
        found.into_iter().map(|(_, name)| name)
    }

    /// A completion for a struct, an enum or a function. `name` is what it is called here, if that is
    /// something else.
    fn item_named(&self, id: SymbolId, name: Option<&str>, snippets: bool) -> Json {
        let s = &self.analysis.symbols[id];
        let name = name.unwrap_or(&s.name);
        let (detail, doc) = (self.analysis.describe(id), self.doc_comment(s));
        match s.kind {
            Kind::Struct => item(name, 22, &detail, &doc),
            Kind::Enum => item(name, 13, &detail, &doc),
            Kind::Trait => item(name, TRAIT, &detail, &doc),
            Kind::Const => item(name, 21, &detail, &doc),
            _ => call_item(name, 3, &detail, &doc, &s.params, snippets),
        }
    }

    fn names_at(&self, pos: usize, snippets: bool) -> Vec<Json> {
        let mut items = Vec::new();
        let mut seen: Vec<&str> = Vec::new();
        // Later declarations hide earlier ones with the same name.
        for (id, s) in self.analysis.symbols.iter().enumerate().rev() {
            let shown = match s.kind {
                kind if kind.is_item() => s.module == 0,
                Kind::Module | Kind::Import => s.file == 0,
                Kind::Field | Kind::Variant | Kind::Method | Kind::TypeParam => false,
                _ => s.visible.start <= pos && pos <= s.visible.end && s.name != "_",
            };
            if !shown || seen.contains(&s.name.as_str()) {
                continue;
            }
            seen.push(&s.name);
            let target = self.analysis.target(id);
            let detail = self.analysis.describe(id);
            items.push(match s.kind {
                kind if kind.is_item() => self.item_named(id, None, snippets),
                Kind::Import if target != id => self.item_named(target, Some(&s.name), snippets),
                Kind::Module => item(&s.name, 9, &detail, ""),
                // This can be a type or a function.
                Kind::Import => item(&s.name, 18, &detail, ""),
                Kind::Param => item(&s.name, 6, &detail, &self.doc_comment(s)),
                _ => item(&s.name, 6, &detail, ""),
            });
        }
        for name in self.type_params_at(pos) {
            if !seen.contains(&name) {
                seen.push(name);
                items.push(item(name, 25, "type parameter", ""));
            }
        }
        // A program can have its own `replace` or `assert`.
        let built_in = BUILTIN_FUNCTIONS.iter();
        for &(name, signature, doc) in built_in.filter(|b| !seen.contains(&b.0)) {
            let text = if snippets {
                format!("{name}($0)")
            } else {
                name.to_string()
            };
            items.push(with_text(item(name, 3, signature, doc), &text, snippets));
        }
        let types = PRIMITIVES.iter().filter(|&&t| t != "str");
        items.extend(types.map(|t| item(t, 25, "type", &type_doc(t))));
        let before = &self.tokens[..self.tokens.partition_point(|t| is_before(t, pos))];
        let more = DECLARES.iter().filter(|_| starts_item(before));
        let keywords = KEYWORDS.iter().chain(more);
        items.extend(keywords.map(|k| item(k, 14, "keyword", "")));
        items
    }

    fn signature_help(&self, pos: usize) -> Json {
        // Walk back to the `(` that is still open, counting the commas on the way.
        let mut depth = 0usize;
        let mut commas = 0usize;
        let mut open = None;
        let before = self.tokens.iter().take_while(|t| is_before(t, pos)).count();
        for (i, token) in self.tokens[..before].iter().enumerate().rev() {
            match token.kind {
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => depth += 1,
                TokenKind::LParen if depth == 0 => {
                    open = Some(i);
                    break;
                }
                TokenKind::LBracket | TokenKind::LBrace if depth == 0 => return Json::Null,
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth -= 1,
                TokenKind::Comma if depth == 0 => commas += 1,
                _ => {}
            }
        }
        let Some(open) = open.filter(|&i| i > 0) else {
            return Json::Null;
        };
        let signature = self.signature_before(open);
        let signature = signature.or_else(|| self.value_signature(open));
        let Some(signature) = signature else {
            return Json::Null;
        };
        // An argument with a name belongs to the parameter with that name, wherever it is.
        let mut active = commas;
        if let Some(name) = self.argument_name(open, commas) {
            let named = |label: &String| label.split_once(':').is_some_and(|(n, _)| n == name);
            active = signature.params.iter().position(named).unwrap_or(commas);
        }
        // `str.from_utf8` has two forms, and the argument decides.
        let two_forms = METHODS.iter().any(|m| m.on == On::StrType && signature.head == m.name && signature.doc == m.doc);
        let other = two_forms.then(|| built_in_signature(FROM_OWN_BYTES.signature, FROM_OWN_BYTES.doc)).flatten();
        let chosen = usize::from(self.analysis.taken_over.contains(&self.tokens[open - 1].span.start));
        let signatures: Vec<Json> = [Some(signature), other].into_iter().flatten().map(signature_json).collect();
        Json::obj([
            ("signatures", signatures.into()),
            ("activeSignature", chosen.into()),
            ("activeParameter", active.into()),
        ])
    }

    /// The name in `age: 1`, for the argument after this many commas.
    fn argument_name(&self, open: usize, commas: usize) -> Option<&str> {
        let mut depth = 0usize;
        let mut seen = 0;
        let mut start = open + 1;
        for (i, token) in self.tokens.iter().enumerate().skip(open + 1) {
            if seen == commas {
                break;
            }
            match token.kind {
                TokenKind::LParen | TokenKind::LBracket | TokenKind::LBrace => depth += 1,
                TokenKind::RParen | TokenKind::RBracket | TokenKind::RBrace => {
                    depth = depth.checked_sub(1)?;
                }
                TokenKind::Comma if depth == 0 => {
                    seen += 1;
                    start = i + 1;
                }
                _ => {}
            }
        }
        let mut rest = self.tokens.get(start..)?.iter();
        let name = rest.find(|t| t.kind != TokenKind::Newline)?;
        let colon = rest.next()?;
        match (&name.kind, &colon.kind) {
            (TokenKind::Ident(name), TokenKind::Colon) => Some(name),
            _ => None,
        }
    }

    /// What `signature_before` gives, for a function value: `f(`, `route.handler(` or `handlers[0](`.
    fn value_signature(&self, open: usize) -> Option<Signature> {
        let last = open - 1;
        let name = match &self.tokens[last].kind {
            TokenKind::Ident(name) => name,
            TokenKind::RParen | TokenKind::RBracket => "fn",
            _ => return None,
        };
        if self.is_declared_at(last) {
            return None;
        }
        let ty = self.type_ending_at(last);
        let Ty::Fn(function) = ty.target() else {
            return None;
        };
        Some(Signature {
            head: name.to_string(),
            params: function.param_texts(),
            end: results_text(&function.results, &Types::new()),
            doc: String::new(),
        })
    }

    /// True if a variable hides the function with this name here.
    fn is_hidden(&self, name: &str, pos: usize) -> bool {
        // A function that isn't closed at the end of the file is missing in the analysis.
        let closed = (depth(&self.tokens) > 0).then(|| self.analysis_of(&self.text.src));
        let analysis = closed.as_ref().unwrap_or(&self.analysis);
        analysis.symbols.iter().any(|s| {
            let is_here = s.visible.start <= pos && pos <= s.visible.end;
            s.kind.is_local() && s.name == name && is_here && s.file == 0
        })
    }

    /// True for the `first` in `first(` and in `first[int](`.
    fn is_called(&self, name: usize) -> bool {
        let mut depth = 0usize;
        let mut rest = self.tokens[name + 1..].iter();
        let after = rest.find(|t| {
            match t.kind {
                TokenKind::LBracket => depth += 1,
                TokenKind::RBracket => {
                    depth = depth.saturating_sub(1);
                    return false;
                }
                _ => {}
            }
            depth == 0
        });
        after.is_some_and(|t| t.kind == TokenKind::LParen)
    }

    /// What the name at this token stands for, and the type of the value before its dot. This also
    /// works in a line that isn't finished, which the analysis doesn't see.
    fn called_at(&self, name: usize) -> (Option<SymbolId>, Option<Ty>) {
        let start = self.tokens[name].span.start;
        let after_dot = name > 0 && self.tokens[name - 1].kind == TokenKind::Dot;
        if let Some(id) = self.symbol_at(start) {
            return (Some(id), None);
        }
        let is_called = (self.tokens.get(name + 1)).is_some_and(|t| t.kind == TokenKind::LParen);
        let TokenKind::Ident(name) = &self.tokens[name].kind else {
            return (None, None);
        };
        if !after_dot {
            return (self.analysis.named(name), None);
        }
        let ty = self.type_before(start);
        let id = self.analysis.method_of(&ty, name).or_else(|| match &ty {
            Ty::Module(module) => {
                let mut items = self.analysis.items_of(module).into_iter();
                items.find(|&id| self.analysis.symbols[id].name == *name)
            }
            // Every value has a `copy()`, also one with a field of this name.
            _ if is_called && name == "copy" => None,
            // A variant of an enum, or a field of a value.
            _ => {
                let kind = match ty {
                    Ty::TypeName(..) => Kind::Variant,
                    _ => Kind::Field,
                };
                let owner = self.analysis.type_called(ty.target().parts()?.0)?;
                let mut members = self.analysis.members(owner);
                let member = members.find(|m| m.kind == kind && m.name == *name)?;
                let member = member.span.start;
                self.symbol_at(member)
            }
        });
        (id, Some(ty))
    }

    /// What is being called before this `(`: its name, its parameters, and what follows them.
    fn signature_before(&self, open: usize) -> Option<Signature> {
        // Step over the types in `first[int](`.
        let mut callee = open - 1;
        let mut depth = 0usize;
        while self.tokens[callee].kind == TokenKind::RBracket || depth > 0 {
            match self.tokens[callee].kind {
                TokenKind::RBracket => depth += 1,
                TokenKind::LBracket => depth -= 1,
                _ => {}
            }
            callee = callee.checked_sub(1)?;
        }
        let span = self.tokens[callee].span;
        let TokenKind::Ident(name) = &self.tokens[callee].kind else {
            return None;
        };
        if self.is_declared_at(callee) {
            return None;
        }
        let after_dot = callee > 0 && self.tokens[callee - 1].kind == TokenKind::Dot;
        let (symbol, mut receiver) = self.called_at(callee);
        if !after_dot && self.is_hidden(name, span.start) {
            return None;
        }
        let Some(id) = symbol.map(|id| self.analysis.target(id)) else {
            // Something built in, like `xs.push(` or `read_file(`.
            let (signature, doc) = if after_dot {
                let ty = receiver.unwrap_or_else(|| self.type_before(span.start));
                let method = methods_on(&ty).find(|m| m.name == name)?;
                (method.signature, method.doc)
            } else {
                let function = BUILTIN_FUNCTIONS.iter().find(|b| b.0 == name)?;
                (function.1, function.2)
            };
            return built_in_signature(signature, doc);
        };
        let filled = self.analysis.filled.get(&span.start);
        if after_dot && receiver.is_none() && filled.is_none() {
            receiver = Some(self.type_before(span.start));
        }
        let s = &self.analysis.symbols[id];
        let params = match s.kind {
            // Don't show help while the function itself is being written.
            _ if s.span == span => return None,
            Kind::Struct => {
                let fields = self.analysis.members(id);
                let fields = fields.map(|f| (Some(f.name.clone()), f.ty.clone()));
                fields.collect()
            }
            Kind::Fn | Kind::Method | Kind::Variant => s.params.clone(),
            _ => return None,
        };
        // Show `push(item: int)` for a `Stack[int]`, as far as the types are known.
        let mut types = match receiver {
            Some(ty) => self.analysis.types_in(&ty),
            None => Types::new(),
        };
        let filled = filled.into_iter().flatten();
        types.extend(filled.map(|(name, ty)| (name.clone(), ty.clone())));
        // The analysis doesn't see a call that isn't finished, so read the brackets here.
        if callee + 1 < open {
            let brackets = self.tokens[callee + 1]
                .span
                .merge(self.tokens[open - 1].span);
            let given = types_in_brackets(&self.text.src[brackets.start..brackets.end]);
            types.extend(s.type_params.iter().cloned().zip(given));
        }
        types.retain(|_, ty| *ty != Ty::Unknown);
        let default = |name: &str| {
            let is_it = |p: &&Symbol| p.parent == Some(id) && matches!(p.kind, Kind::Field | Kind::Param) && p.name == name;
            self.analysis.symbols.iter().find(is_it).map(Symbol::with_default).unwrap_or_default()
        };
        let label = |(name, ty): (Option<String>, Ty)| {
            let default = name.as_deref().map(default).unwrap_or_default();
            params_text(&[(name, ty.fill(&types))]) + &default
        };
        let labels = params.into_iter().map(label);
        let open: Vec<String> = s
            .type_params
            .iter()
            .filter(|p| !types.contains_key(*p))
            .cloned()
            .collect();
        Some(Signature {
            head: format!("{}{}", s.name, in_brackets(&open)),
            params: labels.collect(),
            end: results_text(&s.results, &types),
            doc: self.doc_comment(s),
        })
    }

    // --- colours ---

    /// Every name with its kind, so editors can colour a parameter differently from a function.
    fn semantic_tokens(&self) -> Json {
        let mut marks: Vec<(Span, usize, usize)> = Vec::new();
        for (id, s) in self.analysis.symbols.iter().enumerate() {
            // Editors colour `self` like a keyword.
            if s.name == "self" {
                continue;
            }
            let target = self.analysis.target(id);
            let kind = self.analysis.symbols[target].kind;
            // Without `readonly`, editors colour a constant like any other variable.
            let modifiers = usize::from(kind == Kind::Const);
            let kind = match kind {
                // An editor colours a trait like any other type.
                Kind::Struct | Kind::Trait => 0,
                Kind::Enum => 1,
                Kind::Variant => 2,
                Kind::Field => 3,
                Kind::Fn => 4,
                Kind::Param => 5,
                Kind::Const | Kind::Let { .. } | Kind::Binding => 6,
                Kind::Method => 7,
                Kind::TypeParam => 8,
                Kind::Module => 9,
                // This can be a type or a function, so the editor goes by how it is written.
                Kind::Import => continue,
            };
            // The `http` in `"net/http"` is part of a text. And `Self` is written nowhere before its uses.
            let is_text = s.kind == Kind::Module && !s.has_alias();
            let declared = Some(&s.span).filter(|_| !is_text && s.name != SELF);
            let spans = declared.into_iter().chain(&s.uses);
            let spans = spans.filter(|&&span| self.is_here(span));
            marks.extend(spans.map(|&span| (self.name_inside(span, &s.name), kind, modifiers)));
        }
        marks.extend(self.options().iter().map(|(span, _)| (*span, 10, 0)));
        marks.sort_by_key(|(span, ..)| span.start);
        marks.dedup_by_key(|(span, ..)| span.start);
        // Each position is written relative to the one before it.
        let mut data: Vec<Json> = Vec::new();
        let (mut last_line, mut last_column) = (0, 0);
        for (span, kind, modifiers) in marks {
            let (line, column) = self.line_column(span.start);
            let length = self.text.src[span.start..span.end].encode_utf16().count();
            let from = if line == last_line { last_column } else { 0 };
            for n in [line - last_line, column - from, length, kind, modifiers] {
                data.push(n.into());
            }
            (last_line, last_column) = (line, column);
        }
        Json::obj([("data", data.into())])
    }
}

/// The path in an address such as `file:///home/me/my%20app/main.kr`.
fn path_of(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    // A host can come before the path, but only this computer makes sense.
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    if !rest.starts_with('/') {
        return None;
    }
    let mut bytes = Vec::new();
    let mut left = rest.bytes();
    while let Some(byte) = left.next() {
        if byte != b'%' {
            bytes.push(byte);
            continue;
        }
        let digit = |b: Option<u8>| char::from(b?).to_digit(16);
        let value = digit(left.next())? * 16 + digit(left.next())?;
        bytes.push(u8::try_from(value).ok()?);
    }
    String::from_utf8(bytes).ok().map(PathBuf::from)
}

fn uri_of(path: &Path) -> String {
    let mut uri = "file://".to_string();
    for byte in path.to_string_lossy().bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            uri.push(char::from(byte));
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}

/// What lists show for a test: `test "adds up"`.
fn test_name(test: &TestDecl) -> String {
    format!("test \"{}\"", test.name.name)
}

/// True if a new declaration can start after these words, at the top of a file.
fn starts_item(before: &[Token]) -> bool {
    use TokenKind::{Newline, RBrace, Semicolon};
    if depth(before) != 0 {
        return false;
    }
    let Some(last) = before.iter().rposition(|t| t.kind != Newline) else {
        return true;
    };
    let is_on_line = last + 1 == before.len();
    matches!(before[last].kind, RBrace | Semicolon) || !is_on_line && ends_item(&before[..=last])
}

/// True if a constant or an import can end with these words. `const A =` goes on with the next line.
fn ends_item(words: &[Token]) -> bool {
    use TokenKind::{
        Char, False, Float, Ident, Int, Newline, Pub, Question, RBrace, RBracket, RParen,
        Semicolon, Str, True,
    };
    let Some((last, earlier)) = words.split_last() else {
        return false;
    };
    let before = earlier.last().map(|t| &t.kind);
    match &last.kind {
        RParen | RBracket | Str(_) | Char(_) | Int { .. } | Float { .. } => true,
        True | False | TokenKind::None => true,
        // In `-> &str from` this is a keyword, and in `const A = from` it is a name.
        Ident(name) if name == "from" => !matches!(
            before,
            Some(Ident(_) | RParen | RBracket | RBrace | Question)
        ),
        // The same for `const` at the start of a line, and in `const A = const`.
        Ident(name) if name == "auto" || DECLARES.contains(&&name[..]) => {
            !matches!(before, None | Some(Newline | Semicolon | RBrace | Pub))
        }
        Ident(_) => true,
        _ => false,
    }
}

/// How many `{` are still open after these words.
fn depth(tokens: &[Token]) -> i32 {
    tokens.iter().fold(0, |depth, t| match t.kind {
        TokenKind::LBrace => depth + 1,
        TokenKind::RBrace => depth - 1,
        _ => depth,
    })
}

/// Whether these words end right inside of `extern "C" from "a.h" {`.
fn is_in_c(tokens: &[Token]) -> bool {
    let mut closed = 0;
    let open = tokens.iter().rposition(|t| {
        match t.kind {
            TokenKind::RBrace => closed += 1,
            TokenKind::LBrace => closed -= 1,
            _ => {}
        }
        closed < 0
    });
    let is_extern = |t: &Token| matches!(&t.kind, TokenKind::Ident(name) if name == "extern");
    open.is_some_and(|open| open >= 4 && is_extern(&tokens[open - 4]))
}

/// The types in `[int, &str]`. There are none if it can't be read.
fn types_in_brackets(text: &str) -> Vec<Ty> {
    let src = format!("fn f(x: X{text}) {{}}");
    let program = lexer::lex(&src).and_then(|tokens| parser::parse(&tokens));
    let ty = match program.as_ref().map(|p| &p.items[..]) {
        Ok([Item::Fn(f)]) => f.params.first().map(|p| Ty::from_expr(&p.ty)),
        _ => None,
    };
    match ty {
        Some(Ty::Generic(_, args)) => args,
        _ => Vec::new(),
    }
}

/// A character that can be part of a module's name.
fn is_word_part(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// What is in a folder, on the disk or only in the editor, with true for the folders in it. Hidden
/// ones are left out.
fn names_in(folder: &Path, unsaved: &Unsaved) -> BTreeMap<String, bool> {
    let mut names = BTreeMap::new();
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        if let Ok(name) = entry.file_name().into_string() {
            names.insert(name, entry.path().is_dir());
        }
    }
    for path in unsaved.keys() {
        let mut parts = path.strip_prefix(folder).into_iter().flat_map(Path::iter);
        if let Some(name) = parts.next() {
            let name = name.to_string_lossy().into_owned();
            names.entry(name).or_insert(parts.next().is_some());
        }
    }
    names.retain(|name, _| !name.starts_with('.'));
    names
}

fn name_of(token: &Token) -> Option<&str> {
    match &token.kind {
        TokenKind::Ident(name) => Some(name),
        _ => None,
    }
}

/// True if a file or folder with this name can be part of a module's path.
fn is_module_name(name: &str) -> bool {
    let is_name = lexer::lex(name).is_ok_and(|t| t.first().is_some_and(|t| name_of(t).is_some()));
    is_name && name.chars().all(is_word_part)
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// A type that is short enough to stand in the middle of a line.
fn shortened(ty: &str) -> String {
    const MOST: usize = 40;
    match ty.char_indices().nth(MOST) {
        Some((end, _)) => format!("{}…", &ty[..end]),
        None => ty.to_string(),
    }
}

/// `f(a: int) -> str` in three parts, and the comment above it.
struct Signature {
    head: String,
    params: Vec<String>,
    end: String,
    doc: String,
}

/// The parts of `push(item: T)`, as a built-in function is written in `METHODS`.
fn built_in_signature(signature: &str, doc: &str) -> Option<Signature> {
    let (head, rest) = signature.split_once('(')?;
    let (params, end) = rest.split_once(')')?;
    let params = params.split(", ").filter(|p| !p.is_empty());
    Some(Signature { head: head.into(), params: params.map(String::from).collect(), end: end.into(), doc: doc.into() })
}

fn signature_json(signature: Signature) -> Json {
    let Signature { head, params, end, doc } = signature;
    let label = format!("{head}({}){end}", params.join(", "));
    let params = params.into_iter().map(|param| Json::obj([("label", param.into())]));
    let mut all = vec![
        ("label".to_string(), label.into()),
        ("parameters".to_string(), params.collect::<Vec<_>>().into()),
    ];
    if !doc.is_empty() {
        all.push(("documentation".to_string(), markdown(&doc)));
    }
    Json::Obj(all)
}

fn markdown(text: &str) -> Json {
    Json::obj([("kind", "markdown".into()), ("value", text.into())])
}

/// "Writes at least 4 characters, with zeros in front."
fn zeros_in_front(verb: &str, width: u8) -> String {
    let characters = if width == 1 {
        "character"
    } else {
        "characters"
    };
    format!("{verb} at least {width} {characters}, with zeros in front.")
}

fn hover_text(code: &str, doc: &str) -> Json {
    let text = if doc.is_empty() {
        format!("```kraken\n{code}\n```")
    } else {
        format!("```kraken\n{code}\n```\n\n{doc}")
    };
    Json::obj([("contents", markdown(&text))])
}

fn workspace_edit(uri: &str, edits: Vec<Json>) -> Json {
    Json::obj([("changes", Json::obj([(uri, edits.into())]))])
}

/// A change of the name at this place.
fn change_to(name: &str, span: Span) -> (String, Vec<(Span, String)>) {
    (
        format!("Change to `{name}`"),
        vec![(span, name.to_string())],
    )
}

/// True for a word in front of the cursor. The lexer closes unfinished formatted text with empty
/// tokens where the line ends, and a cursor there is still in front of those.
fn is_before(token: &Token, pos: usize) -> bool {
    token.span.end <= pos && token.span.start < pos
}

/// True if there is an empty line in this text between two parts of a program.
fn has_empty_line(gap: &str) -> bool {
    let lines: Vec<&str> = gap.split('\n').collect();
    let inside = lines.get(1..lines.len() - 1).unwrap_or_default();
    inside.iter().any(|line| line.trim().is_empty())
}

/// This part of a text without the space around it.
fn trimmed(src: &str, span: Span) -> Span {
    let text = &src[span.start..span.end];
    let start = span.start + text.len() - text.trim_start().len();
    Span::new(start, start + text.trim().len())
}

/// True for text over several lines with quotes at its end. The ones in `\"""` are a part of it.
fn has_end(word: &str) -> bool {
    let inside = word.strip_prefix(QUOTES);
    let inside = inside.and_then(|word| word.strip_suffix(QUOTES));
    inside.is_some_and(|text| {
        let slashes = text.len() - text.trim_end_matches('\\').len();
        slashes % 2 == 0
    })
}

/// The text of a string or a character without its quotes, also if the last one is missing. For text
/// over several lines, this starts and ends with something that isn't a space.
fn between_quotes(src: &str, span: Span) -> Span {
    let text = &src[span.start..span.end];
    let quote = &text[..if text.starts_with(QUOTES) { 3 } else { 1 }];
    let inside = &text[quote.len()..];
    let inside = inside.strip_suffix(quote).unwrap_or(inside);
    let start = span.start + quote.len();
    let inside = Span::new(start, start + inside.len());
    match quote {
        QUOTES => trimmed(src, inside),
        _ => inside,
    }
}

/// An import, for sorting.
struct Listed<'a> {
    path: &'a str,
    /// The names it brings in, as they are written. `None` is for the whole module.
    names: Option<Vec<String>>,
    /// What comes after `as` for a whole module.
    alias: String,
    braces: bool,
    /// The text of an import with a comment, which has to stay as it is.
    fixed: Option<&'a str>,
    /// Such an import goes after the others, because a comment above the first one is about all of them.
    has_comment_above: bool,
}

impl<'a> Listed<'a> {
    fn new(import: &'a Import, fixed: Option<&'a str>, unused: &[Span]) -> Listed<'a> {
        let is_unused = |span: Span| {
            fixed.is_none() && (unused.iter()).any(|u| u.start <= span.start && span.end <= u.end)
        };
        let renamed = |alias: &Option<Ident>| {
            alias
                .as_ref()
                .map_or(String::new(), |a| format!(" as {}", a.name))
        };
        let (names, alias, braces) = match &import.kind {
            // One that goes away has no names left.
            ImportKind::Module { .. } if is_unused(import.span) => {
                (Some(Vec::new()), String::new(), false)
            }
            ImportKind::Module { alias } => (None, renamed(alias), false),
            ImportKind::Names { names, braces } => {
                let used = names.iter().filter(|n| !is_unused(n.name.span));
                let used: Vec<String> = used
                    .map(|n| format!("{}{}", n.name.name, renamed(&n.alias)))
                    .collect();
                (Some(used), String::new(), *braces && names.len() == 1)
            }
        };
        Listed {
            path: &import.path.name,
            names,
            alias,
            braces,
            fixed,
            has_comment_above: false,
        }
    }
}

/// A group of imports in order, with one line for each.
fn organized(group: Vec<Listed>) -> String {
    let mut all: Vec<Listed> = Vec::new();
    for import in group {
        let same = all.iter_mut().find(|other| {
            other.path == import.path
                && other.fixed.is_none()
                && import.fixed.is_none()
                && other.names.is_some() == import.names.is_some()
                && other.alias == import.alias
        });
        match same {
            Some(other) => {
                if let (Some(names), Some(more)) = (&mut other.names, import.names) {
                    names.extend(more);
                }
            }
            None => all.push(import),
        }
    }
    for names in all.iter_mut().filter_map(|import| import.names.as_mut()) {
        names.sort();
        names.dedup();
    }
    all.retain(|import| {
        import.fixed.is_some() || import.names.as_ref().is_none_or(|n| !n.is_empty())
    });
    let order = |import: &Listed| {
        let Listed {
            path, names, alias, ..
        } = import;
        (
            import.has_comment_above,
            path.to_string(),
            names.clone(),
            alias.clone(),
        )
    };
    all.sort_by_cached_key(order);
    let line = |import: &Listed| {
        let Listed { path, alias, .. } = import;
        match (import.fixed, &import.names) {
            (Some(text), _) => text.to_string(),
            (None, None) => format!("import \"{path}\"{alias}"),
            (None, Some(names)) if names.len() == 1 && !import.braces => {
                format!("import {} from \"{path}\"", names[0])
            }
            (None, Some(names)) => format!("import {{ {} }} from \"{path}\"", names.join(", ")),
        }
    };
    all.iter().map(line).collect::<Vec<_>>().join("\n")
}

/// Every part of a program around one position, from names up to whole functions and types.
struct Around<'a> {
    pos: usize,
    text: &'a Text,
    found: Vec<Span>,
}

impl Around<'_> {
    /// Returns true if this part is around the position, because smaller parts of it can be too.
    fn add(&mut self, span: Span) -> bool {
        let is_around = span.start <= self.pos && self.pos <= span.end;
        if is_around {
            self.found.push(span);
        }
        is_around
    }

    /// The same for something that can have a comment above it.
    fn declared(&mut self, span: Span) -> bool {
        let lines = self.text.comment_above(span.start).len();
        if lines > 0 {
            let first = self.text.line_starts[self.text.line(span.start) - lines];
            self.add(trimmed(&self.text.src, Span::new(first, span.end)));
        }
        self.add(span)
    }

    fn program(&mut self, program: &Program) {
        if let (Some(first), Some(last)) = (program.imports.first(), program.imports.last()) {
            self.add(first.span.merge(last.span));
        }
        for import in program.imports.iter() {
            self.add(import.span);
            if let ImportKind::Names { names, .. } = &import.kind {
                for name in names {
                    self.add(name.name.span.merge(name.local().span));
                }
            }
        }
        for item in &program.items {
            let (span, methods) = match item {
                Item::Struct(s) => (s.span, &s.methods[..]),
                Item::Enum(e) => (e.span, &e.methods[..]),
                Item::Fn(f) => {
                    self.function(f);
                    continue;
                }
                Item::Const(c) => {
                    if self.declared(c.span) {
                        if let Some(ty) = &c.ty {
                            self.ty(ty);
                        }
                        c.value.iter().for_each(|value| self.expr(value));
                    }
                    continue;
                }
                Item::Test(t) => {
                    if self.declared(t.span) {
                        self.add(t.name.span);
                        self.block(&t.body);
                    }
                    continue;
                }
                Item::Extern(block) => {
                    self.declared(block.span);
                    continue;
                }
                Item::Trait(t) => (t.span, &t.functions[..]),
                Item::Impl(i) => (i.span, &i.functions[..]),
            };
            if !self.declared(span) {
                continue;
            }
            match item {
                Item::Struct(s) => {
                    self.limits(&s.type_limits);
                    for field in &s.fields {
                        self.declared(field.span);
                        self.ty(&field.ty);
                    }
                }
                Item::Enum(e) => {
                    self.limits(&e.type_limits);
                    for variant in &e.variants {
                        self.declared(variant.span);
                        for field in &variant.fields {
                            self.add(field.span);
                            self.ty(&field.ty);
                        }
                    }
                }
                Item::Impl(i) => {
                    self.ty(&i.of_trait);
                    self.ty(&i.ty);
                    self.limits(&i.type_limits);
                }
                Item::Fn(_) | Item::Const(_) | Item::Test(_) | Item::Extern(_) | Item::Trait(_) => {
                }
            }
            methods.iter().for_each(|f| self.function(f));
        }
    }

    fn function(&mut self, f: &FnDecl) {
        if !self.declared(f.span) {
            return;
        }
        self.limits(&f.type_limits);
        for param in &f.params {
            self.add(param.span);
            self.ty(&param.ty);
            self.sources(&param.from);
        }
        for ty in [&f.return_type, &f.error_type].into_iter().flatten() {
            self.ty(ty);
        }
        self.sources(&f.return_from);
        self.sources(&f.error_from);
        self.block(&f.body);
    }

    fn limits(&mut self, limits: &TypeLimits) {
        limits.iter().for_each(|(_, limit)| self.ty(limit));
    }

    fn sources(&mut self, from: &[FromPath]) {
        for path in from {
            self.add(path.span);
        }
    }

    fn ty(&mut self, ty: &TypeExpr) {
        if !self.add(ty.span) {
            return;
        }
        if let TypeKind::Fn(f) = &ty.kind {
            f.params.iter().for_each(|p| _ = self.add(p.span));
        }
        if let TypeKind::Array { len, .. } = &ty.kind {
            self.length(len);
        }
        ty.parts().into_iter().for_each(|part| self.ty(part));
    }

    fn length(&mut self, len: &ArrayLen) {
        if let ArrayLen::Constant(len) = len {
            self.expr(&len.expr);
        }
    }

    fn block(&mut self, block: &Block) {
        if self.add(block.span) {
            block.stmts.iter().for_each(|stmt| self.stmt(stmt));
        }
    }

    fn stmt(&mut self, stmt: &Stmt) {
        if !self.add(stmt.span) {
            return;
        }
        match &stmt.kind {
            StmtKind::Let { ty, value, .. } => {
                ty.iter().for_each(|ty| self.ty(ty));
                self.expr(value);
            }
            StmtKind::Assign { target, value, .. } => {
                self.expr(target);
                self.expr(value);
            }
            StmtKind::Return(value) => value.iter().for_each(|value| self.expr(value)),
            StmtKind::Fail(value) => self.expr(value),
            StmtKind::Break | StmtKind::Continue => {}
            StmtKind::While { cond, body } => {
                self.expr(cond);
                self.block(body);
            }
            StmtKind::For { iter, body, .. } => {
                self.expr(iter);
                self.block(body);
            }
            StmtKind::Expr { expr, .. } => self.expr(expr),
        }
    }

    fn expr(&mut self, expr: &Expr) {
        if !self.add(expr.span) {
            return;
        }
        match &expr.kind {
            ExprKind::Literal(_) | ExprKind::Ident(_) => {}
            ExprKind::Format(parts) => {
                for part in parts {
                    if let FormatPart::Value { expr: value, .. } = part {
                        self.expr(value);
                    }
                }
            }
            ExprKind::List(items) => items.iter().for_each(|item| self.expr(item)),
            ExprKind::Map(entries) => {
                for (key, value) in entries {
                    self.add(key.span.merge(value.span));
                    self.expr(key);
                    self.expr(value);
                }
            }
            ExprKind::ArrayRepeat { value, len } => {
                self.expr(value);
                self.length(len);
            }
            ExprKind::Unary { expr: inner, .. }
            | ExprKind::Try(inner)
            | ExprKind::Field { object: inner, .. } => self.expr(inner),
            ExprKind::Binary { left, right, .. } => {
                self.expr(left);
                self.expr(right);
            }
            ExprKind::Range { start, end, .. } => start.iter().chain(end).for_each(|e| self.expr(e)),
            ExprKind::Index { object, index } => {
                self.expr(object);
                self.expr(index);
            }
            ExprKind::ElseValue { expr, fallback } => {
                self.expr(expr);
                self.expr(fallback);
            }
            ExprKind::ElseBlock { expr, block, .. } => {
                self.expr(expr);
                self.block(block);
            }
            ExprKind::Cast { expr, ty } => {
                self.expr(expr);
                self.ty(ty);
            }
            ExprKind::TypeArgs { object, args } => {
                self.expr(object);
                args.iter().for_each(|ty| self.ty(ty));
            }
            ExprKind::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                self.expr(cond);
                self.expr(then_expr);
                self.expr(else_expr);
            }
            ExprKind::Let { ty, value, .. } => {
                ty.iter().for_each(|ty| self.ty(ty));
                self.expr(value);
            }
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => {
                self.expr(cond);
                self.block(then_branch);
                match else_branch.as_deref() {
                    Some(ElseBranch::If(nested)) => self.expr(nested),
                    Some(ElseBranch::Block(block) | ElseBranch::Named(_, block)) => self.block(block),
                    None => {}
                }
            }
            ExprKind::When { scrutinee, arms } => {
                self.expr(scrutinee);
                for arm in arms {
                    self.add(arm.span);
                    let last = arm.others.last().unwrap_or(&arm.pattern);
                    self.add(arm.pattern.span().merge(last.span()));
                    for pattern in arm.patterns() {
                        self.add(pattern.span());
                    }
                    self.block(&arm.body);
                }
            }
            ExprKind::Call { callee, args } => {
                self.expr(callee);
                for arg in args {
                    self.add(arg.span);
                    self.expr(&arg.value);
                }
            }
            ExprKind::Block(block) => self.block(block),
            ExprKind::Closure(closure) => self.block(&closure.body),
        }
    }
}

/// The function, method or test that this is in, and its body.
fn function_around(program: &Program, at: Span) -> Option<(Span, Span)> {
    let functions = |item: &Item| match item {
        Item::Test(test) => vec![(test.span, test.body.span)],
        _ => {
            let functions = item.written_functions().iter();
            let with_body = functions.filter(|f| f.has_body() || !matches!(item, Item::Trait(_)));
            with_body.map(|f| (f.span, f.body.span)).collect()
        }
    };
    let mut all = program.items.iter().flat_map(functions);
    all.find(|(whole, _)| whole.start <= at.start && at.end <= whole.end)
}

fn action(title: &str, edit: Json, preferred: bool) -> Json {
    Json::obj([
        ("title", title.into()),
        ("kind", QUICK_FIX.into()),
        ("isPreferred", preferred.into()),
        ("edit", edit),
    ])
}

/// What the editor says about a built-in type.
fn type_doc(name: &str) -> String {
    let same = |other: &str| format!("The same type as `{other}`. {}", type_doc(other));
    match name {
        "int" => same("i64"),
        "float" => same("f64"),
        "f32" => "A number with a fraction, in 32 bits. It keeps about 7 digits.".into(),
        "f64" => "A number with a fraction, in 64 bits. It keeps about 15 digits.".into(),
        "isize" => "A whole number with as many bits as a pointer.".into(),
        "usize" => {
            "A whole number from 0, with as many bits as a pointer. Lengths and positions in a list have this type.".into()
        }
        "bool" => "`true` or `false`.".into(),
        "char" => "One Unicode character.".into(),
        "str" => "Text that owns its bytes. A `&str` points to text that something else owns.".into(),
        _ => match limits(name) {
            Some((min, max)) => format!("A whole number from {min} to {max}."),
            None => String::new(),
        },
    }
}

/// The smallest and the largest value of a type like `u8`.
fn limits(name: &str) -> Option<(i128, u128)> {
    let bits = |sign: char| name.strip_prefix(sign)?.parse::<u32>().ok();
    match (bits('i'), bits('u')) {
        (Some(n @ 1..=128), _) => Some((i128::MIN >> (128 - n), u128::MAX >> (129 - n))),
        (_, Some(n @ 1..=128)) => Some((0, u128::MAX >> (128 - n))),
        _ => None,
    }
}

/// The values that belong to a type of numbers, as in `u8.max`, and what they are.
fn constants(name: &str) -> Vec<(&'static str, String)> {
    match name {
        "float" | "f32" | "f64" => vec![
            ("min", "The lowest number that isn't infinite.".into()),
            ("max", "The highest number that isn't infinite.".into()),
            ("inf", "Infinity, which is above every number.".into()),
            (
                "nan",
                "What a calculation without an answer gives, such as `0.0 / 0.0`. It isn't equal to anything, not even to itself.".into(),
            ),
        ],
        "str" | "bool" | "char" => Vec::new(),
        _ if !PRIMITIVES.contains(&name) => Vec::new(),
        _ => {
            let limits = limits(if name == "int" { "i64" } else { name });
            let number = |n: Option<String>| n.map_or(".".to_string(), |n| format!(": {n}."));
            let (min, max) = (limits.map(|l| l.0.to_string()), limits.map(|l| l.1.to_string()));
            vec![
                ("min", format!("The lowest value{}", number(min))),
                ("max", format!("The highest value{}", number(max))),
            ]
        }
    }
}

/// A built-in method in the completion list, with the brackets of the call.
fn built_in_item(m: &Method, kind: usize, snippets: bool) -> Json {
    let takes_values = !m.signature.contains("()");
    let text = match (takes_values, snippets) {
        (true, true) => format!("{}($0)", m.name),
        (true, false) => m.name.to_string(),
        (false, _) => format!("{}()", m.name),
    };
    with_text(item(m.name, kind, m.signature, m.doc), &text, snippets)
}

/// Leaves out the functions of traits that can't be meant, because the type has something else with that name.
fn leave_out_known(items: &mut Vec<Json>, known: &[Json]) {
    let label = |item: &Json| item.get("label").as_str().map(str::to_string);
    let known: Vec<Option<String>> = known.iter().map(label).collect();
    items.retain(|item| !known.contains(&label(item)));
}

/// Says that the text next to each completion is markdown.
fn in_markdown(items: Json) -> Json {
    let Json::Arr(mut items) = items else {
        return items;
    };
    for item in &mut items {
        let Json::Obj(entries) = item else { continue };
        for (name, value) in entries {
            if name == "documentation" {
                *value = markdown(value.as_str().unwrap_or_default());
            }
        }
    }
    Json::Arr(items)
}

fn item(label: &str, kind: usize, detail: &str, doc: &str) -> Json {
    let mut entries = vec![
        ("label".to_string(), label.into()),
        ("kind".to_string(), kind.into()),
        ("detail".to_string(), detail.into()),
    ];
    if !doc.is_empty() {
        entries.push(("documentation".to_string(), doc.into()));
    }
    Json::Obj(entries)
}

/// Sets the text that a completion inserts, when it isn't just the name.
fn with_text(item: Json, text: &str, snippets: bool) -> Json {
    let Json::Obj(mut entries) = item else {
        return item;
    };
    entries.push(("insertText".to_string(), text.into()));
    // 2 means the text is a snippet, 1 means plain text.
    let format = if snippets { 2 } else { 1 };
    entries.push(("insertTextFormat".to_string(), format.into()));
    Json::Obj(entries)
}

/// A completion for something that is called, with the cursor placed between the parentheses.
fn call_item(
    name: &str,
    kind: usize,
    detail: &str,
    doc: &str,
    params: &[(Option<String>, Ty)],
    snippets: bool,
) -> Json {
    let text = match (params.is_empty(), snippets) {
        // An empty variant is written without parentheses.
        (true, _) if kind == VARIANT => name.to_string(),
        (true, _) => format!("{name}()"),
        (false, true) => format!("{name}($0)"),
        (false, false) => name.to_string(),
    };
    with_text(item(name, kind, detail, doc), &text, snippets)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::ast::Import;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    use std::thread;

    const URI: &str = "file:///no-such-folder/main.kr";

    /// Reads one file by itself.
    fn read(src: String) -> Doc {
        Doc::new(URI, src)
    }

    /// Opens a file. `|` marks the cursor and is taken out, or `‸` in a text with closures.
    fn open(marked: &str) -> (Server, Json, Vec<Json>) {
        let mark = if marked.contains('‸') { '‸' } else { '|' };
        let at = marked.find(mark).expect("a cursor");
        let src = marked.replacen(mark, "", 1);
        let mut server = Server {
            snippets: true,
            ..Server::default()
        };
        let document = Json::obj([("uri", URI.into()), ("text", src.as_str().into())]);
        let sent = server.handle(&notification(
            "textDocument/didOpen",
            Json::obj([("textDocument", document)]),
        ));
        let position = read(src).text.position(at);
        (server, position, sent)
    }

    fn ask(marked: &str, method: &str, extra: Vec<(&str, Json)>) -> Json {
        let (mut server, position, _) = open(marked);
        let mut params = vec![
            ("textDocument".to_string(), Json::obj([("uri", URI.into())])),
            ("position".to_string(), position),
        ];
        params.extend(extra.into_iter().map(|(k, v)| (k.to_string(), v)));
        let request = Json::obj([
            ("id", 1.into()),
            ("method", format!("textDocument/{method}").into()),
            ("params", Json::Obj(params)),
        ]);
        server.handle(&request)[0].clone()
    }

    /// Applies the edits in a reply to the file.
    fn edited(marked: &str, edits: &Json) -> String {
        changed(&marked.replacen('|', "", 1), edits)
    }

    fn changed(src: &str, edits: &Json) -> String {
        let doc = read(src.to_string());
        let edits = edits
            .as_arr()
            .iter()
            .map(|e| {
                let range = e.get("range");
                let span = Span::new(doc.byte(range.get("start")), doc.byte(range.get("end")));
                (
                    span,
                    e.get("newText").as_str().unwrap_or_default().to_string(),
                )
            })
            .collect();
        lint::apply(&doc.text.src, edits)
    }

    fn labels(marked: &str) -> Vec<String> {
        ask(marked, "completion", Vec::new())
            .get("result")
            .as_arr()
            .iter()
            .filter_map(|i| i.get("label").as_str().map(String::from))
            .collect()
    }

    fn hover(marked: &str) -> String {
        ask(marked, "hover", Vec::new())
            .get("result")
            .get("contents")
            .get("value")
            .as_str()
            .unwrap_or_default()
            .to_string()
    }

    const TYPES: &str = "struct User { name: str, age: int }\nenum Shape { Circle(r: f64), Dot }\n";

    /// `int.max` belongs to the type, and `int(1)` calls the function.
    #[test]
    fn a_function_called_like_a_built_in_type_is_not_the_type() {
        let own = "/// Doubles a number.\nfn int(n: int) -> int { return n * 2 }\n";
        let on_type = "fn main() { print(in|t.max, u8.max) }";
        assert_eq!(hover(&format!("{own}{on_type}")), hover(on_type));
        assert!(!hover(on_type).contains("Doubles"));
        assert!(hover(&format!("{own}fn main() {{ print(int.max, in|t(1)) }}")).contains("Doubles a number."));
        assert!(!hover(&own.replace("n: int", "n: i|nt")).contains("Doubles a number."));
    }

    #[test]
    fn positions_count_utf16_units() {
        let doc = read("a\nlet é = \"😀\" x".to_string());
        let x = doc.text.src.find('x').expect("x");
        assert_eq!(doc.line_column(x), (1, 13));
        let position = doc.text.position(x);
        assert_eq!(doc.byte(&position), x);
        let far = Json::obj([("line", 99.into()), ("character", 0.into())]);
        assert_eq!(doc.byte(&far), doc.text.src.len());
        let past_end = Json::obj([("line", 0.into()), ("character", 50.into())]);
        assert_eq!(doc.byte(&past_end), 1);
    }

    #[test]
    fn problems_are_published() {
        let (_, _, sent) = open("fn main() { let a = 1 }|");
        let problems = sent[0].get("params").get("diagnostics").as_arr();
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].get("code").as_str(), Some("unused-variable"));
        assert_eq!(problems[0].get("tags").as_arr().len(), 1);
        let (_, _, sent) = open("fn main() {\n    when 1 {\n        2 {}\n    }\n}|");
        let problems = sent[0].get("params").get("diagnostics").as_arr();
        let end = problems[0].get("range").get("end");
        assert_eq!(end.get("line").as_usize(), Some(1));
        assert_eq!(end.get("character").as_usize(), Some(12));
        let (_, _, sent) = open("fn main( {|");
        let problems = sent[0].get("params").get("diagnostics").as_arr();
        assert_eq!(problems[0].get("code").as_str(), Some("syntax"));
    }

    #[test]
    fn hover_shows_the_declaration_and_its_comment() {
        let src =
            "// Adds one.\nfn inc(n: int) -> int { return n + 1 }\nfn main() { print(in|c(1)) }";
        assert_eq!(
            hover(src),
            "```kraken\nfn inc(n: int) -> int\n```\n\nAdds one."
        );
        let main = format!("{TYPES}fn main() {{ let mut l = [1]; l.pu|sh(2); print(l.len()) }}");
        assert!(hover(&main).contains("push(item: T)"), "{}", hover(&main));
        assert!(hover("fn main() { pri|nt(1) }").contains("print(...)"));
        let map = hover("fn main() { let m = [str(\"a\"): 1]; print(m.con|tains(\"a\")) }");
        assert!(map.contains("a `&str` works too"), "{map}");
        assert_eq!(hover("fn main() { | }"), "");
    }

    #[test]
    fn completion_after_a_dot() {
        let main = |body: &str| format!("{TYPES}fn main(u: &User, us: [User]) {{\n{body}\n}}\n");
        assert_eq!(labels(&main("u.|")), ["name", "age", "copy", "string"]);
        assert_eq!(
            labels(&main("u.na|\nprint(1)")),
            ["name", "age", "copy", "string"]
        );
        assert_eq!(labels(&main("let s = Shape.|")), ["Circle", "Dot"]);
        assert!(labels(&main("for x in &us { print(x.|) }")).contains(&"age".to_string()));
        assert!(labels(&main("us.|")).contains(&"push".to_string()));
        assert!(labels(&main("us[0].name.|")).contains(&"slice".to_string()));
        assert_eq!(labels(&main("let m = u8.|")), ["min", "max"]);
        assert_eq!(labels(&main("let m = \"u.|\"")), [""; 0]);
        assert_eq!(labels(&main("// u.|")), [""; 0]);
    }

    #[test]
    fn arrays() {
        let main = |body: &str| format!("{TYPES}fn main(us: &[User; 3]) {{\n{body}\n}}\n");
        assert!(
            hover(&main("let gr|id = [[0; 4]; 2]\nprint(grid[0][0])")).contains("[[int; 4]; 2]")
        );
        assert!(hover(&main("let x|s: [int; 3] = [1, 2, 3]\nprint(xs[0])")).contains("[int; 3]"));
        assert!(hover(&main("let ro|w = [[0; 4]; 2][0]\nprint(row[0])")).contains("[int; 4]"));
        assert!(hover(&main("print(us.le|n())")).contains("fixed by its type"));
        let on_array = labels(&main("us.|"));
        assert!(on_array.contains(&"len".to_string()) && on_array.contains(&"get".to_string()));
        assert!(!on_array.contains(&"push".to_string()) && !on_array.contains(&"pop".to_string()));
        assert!(labels(&main("us[0].|")).contains(&"age".to_string()));
        assert!(labels(&main("for u in us { print(u.|) }")).contains(&"age".to_string()));
        assert!(labels(&main("let a = [0; 4]\na.|")).contains(&"len".to_string()));
    }

    /// A struct and an enum with functions inside them.
    const METHODS_SRC: &str = "\
struct Parser {
    text: &str
    pos: int
    // Starts at the beginning.
    fn new(text: &str) -> Parser { return Parser(text: text, pos: 0) }
    // Reads one letter.
    fn next(&mut self, by: int) -> &str from self.text { self.pos += by return_it() return self.text }
}
enum Light {
    On, Off
    fn first() -> Light { return Light.On }
    fn is_on(&self) -> bool { return true }
}
fn return_it() {}
";

    #[test]
    fn methods() {
        let types = METHODS_SRC.replace(" return_it() return", "\n return_it()\n return");
        let main = |body: &str| format!("{types}fn main(l: &Light) {{\n{body}\n}}\n");
        assert_eq!(labels(&main("let p = Parser.|")), ["new"]);
        assert_eq!(labels(&main("let p = Light.|")), ["first", "On", "Off"]);
        assert_eq!(labels(&main("l.|")), ["is_on", "copy", "string"]);
        let p = "let mut p = Parser.new(\"abc\")\n";
        let members = ["text", "pos", "next", "copy", "string"];
        assert_eq!(labels(&main(&format!("{p}p.|"))), members);
        assert_eq!(labels(&main(&format!("{p}if p.|"))), members);
        assert_eq!(
            labels(&main(&format!("{p}p.next(1).|")))[..2],
            ["len", "is_empty"]
        );

        let shown = hover(&main(&format!("{p}print(p.ne|xt(1))")));
        assert!(shown.contains("fn Parser.next(&mut self, by: int) -> &str from self.text"));
        assert!(shown.contains("Reads one letter."));
        assert!(hover(&main("let p = Parser.n|ew(\"a\")")).contains("Starts at the beginning."));
        assert!(hover(&main("let mut xs = [1, 2]\nxs.sw|ap(0, 1)")).contains("Swaps two items"));

        let help = |body: &str| {
            let reply = ask(&main(body), "signatureHelp", Vec::new());
            let all = reply.get("result").get("signatures");
            let first = all.as_arr().first().cloned();
            first.and_then(|s| s.get("label").as_str().map(String::from))
        };
        assert_eq!(
            help(&format!("{p}print(p.next(|1))")).as_deref(),
            Some("next(by: int) -> &str from self.text")
        );
        assert_eq!(
            help(&format!("{p}p.next(|")).as_deref(),
            Some("next(by: int) -> &str from self.text")
        );
        assert_eq!(
            help("let p = Parser.new(|").as_deref(),
            Some("new(text: &str) -> Parser")
        );

        let file = main(&format!("{p}print(p.ne|xt(1))"));
        let reply = ask(&file, "rename", vec![("newName", "advance".into())]);
        let edits = reply.get("result").get("changes").get(URI).clone();
        let plain = file.replacen('|', "", 1);
        assert_eq!(edited(&file, &edits), plain.replace("next(", "advance("));
        // `from self.text` changes with the field.
        let file = types.replacen("text: &str\n", "te|xt: &str\n", 1);
        let reply = ask(&file, "rename", vec![("newName", "src".into())]);
        let edits = reply.get("result").get("changes").get(URI).clone();
        let after = edited(&file, &edits);
        assert!(after.contains("-> &str from self.src {") && after.contains("Parser(src: text"));
        let file = types.replacen("self.pos", "se|lf.pos", 1);
        let reply = ask(&file, "rename", vec![("newName", "me".into())]);
        assert_eq!(
            reply.get("error").get("message").as_str(),
            Some("`self` always has this name")
        );

        let reply = ask(&format!("|{types}"), "documentSymbol", Vec::new());
        let children = |i: usize| {
            reply.get("result").as_arr()[i]
                .get("children")
                .as_arr()
                .len()
        };
        assert_eq!((children(0), children(1)), (4, 4));
    }

    #[test]
    fn completion_in_a_function_header() {
        let found = labels("fn pick(a: &str, b: &str) -> &str |");
        assert!(found.contains(&"from".to_string()) && !found.contains(&"self".to_string()));
        assert_eq!(
            labels("fn pick(a: &str, b: &str) -> &str from |"),
            ["a", "b"]
        );
        assert_eq!(
            labels("struct S {\n    fn f(&self, out: &mut [&str] from |, a: &str) {}\n}"),
            ["self", "out", "a"]
        );
        assert!(labels("struct S {\n    fn f(&|\n}").contains(&"self".to_string()));
        assert!(!labels("fn main() {\n    |\n}").contains(&"from".to_string()));
    }

    #[test]
    fn completion_on_unfinished_lines() {
        for line in [
            "if u.|",
            "when u.|",
            "while u.|",
            "for x in u.|",
            "let a = u.|",
            "return u.|",
            "print(1, u.|",
            "print(u.name u.|)",
            "if us[0].|",
            "print(1 us[f(0, 1)].|",
            "u.name = = u.|",
            "let s = f\"{u.|}\"",
            "let s = f\"{u.|\"",
            "let s = f\"{u.|",
            "print(f\"{u.name} {us[0].|\"",
            "print(f\"{f\"{u.|",
            "print(f\"{(u.| a {us}\")",
        ] {
            let src = format!("{TYPES}fn main(u: &User, us: [User]) {{\n    {line}\n}}\n");
            assert_eq!(labels(&src), ["name", "age", "copy", "string"], "{line}");
            // The end of the file can be missing too.
            let end = src.find(line).expect("the line") + line.len();
            assert_eq!(
                labels(&src[..end]),
                ["name", "age", "copy", "string"],
                "{line}"
            );
        }
    }

    /// `if let x = f(); x < 50 { .. }` is `{ let x = f(); if x < 50 { .. } }`.
    #[test]
    fn if_with_a_variable() {
        let program = |body: &str| format!("{TYPES}fn main(us: [User]) {{\n    {body}\n}}\n");
        // In its condition and in every `else if`, also before the block is there.
        for line in [
            "if let u = &us[0]; u.|",
            "if let u = &us[0]; u.| { print(1) }",
            "if let u = &us[0]; 3 == f(1, u.|",
            "if let u = &us[0]; true { print(1) } else if u.|",
            "if let u = &us[0]; true { print({1}) } else if (us[0].age == 3) || u.|",
            "if let u = &us[0]; true { print(1) } else if let a = u.|",
            "if let u = &us[0]; true { print(1) } else if let a = 1; u.|",
            "let a = if let u = &us[0]; true { u.| } else { 1 }",
        ] {
            let src = program(&line.replacen("||", "&&", 1));
            assert_eq!(labels(&src), ["name", "age", "copy", "string"], "{line}");
        }
        for (line, is_there) in [
            ("if let user = &us[0]; |", true),
            ("if let user = &us[0]; u|", true),
            ("if let user = &us[0]; user.age > 1 { u| }", true),
            ("if let user = &us[0]; true { print(1) } else if u|", true),
            ("if let user = u|", false),
            ("if let user = &us[0]; true { print(1) }\n    u|", false),
            (
                "if let user = &us[0]; true { print(1) } else if let other = 1; other > 1 { print(1) }; |",
                false,
            ),
        ] {
            let found = labels(&program(line));
            assert_eq!(found.iter().any(|name| name == "user"), is_there, "{line}");
        }
        let used = "if let user = &us[0]; us|er.age > 1 { print(user.age) } else if user.age > 0 { print(user.name) }";
        assert_eq!(hover(&program(used)), "```kraken\nlet user: &User\n```");
        let renamed = used.replace("us|er", "user").replace("user", "first");
        let reply = ask(&program(used), "rename", vec![("newName", "first".into())]);
        let edits = reply.get("result").get("changes").get(URI);
        assert_eq!(edited(&program(used), edits), program(&renamed));
    }

    /// `if let x = f() { .. }`, where `x` is only there in the first block.
    #[test]
    fn if_there_is_a_value() {
        let program = |body: &str| format!("{TYPES}fn main(us: [User]) {{\n    {body}\n}}\n");
        for line in [
            "if let u = us.get(0) { u.| }",
            "if let u = us.get(0) { u.",
            "if let u = us.get(0) { print(u.|) }",
            "if let a = us.get(1) { print(1) } else if let u = us.get(0) { u.| }",
            "let a = if let u = us.get(0) { u.| } else { 1 }",
        ] {
            let line = if line.contains('|') {
                line.to_string()
            } else {
                format!("{line}|")
            };
            assert_eq!(
                labels(&program(&line)),
                ["name", "age", "copy", "string"],
                "{line}"
            );
        }
        for (line, is_there) in [
            ("if let user = us.get(0) { u| }", true),
            ("if let user = u|", false),
            ("if let user = us.get(0) { print(1) } else if u|", false),
            ("if let user = us.get(0) { print(1) } else { u| }", false),
            ("if let user = us.get(0) { print(1) }\n    u|", false),
        ] {
            let found = labels(&program(line));
            assert_eq!(found.iter().any(|name| name == "user"), is_there, "{line}");
        }
        let used = "if let user = us.get(0) { print(us|er.age, user.name) } else { print(us.len()) }";
        assert_eq!(hover(&program(used)), "```kraken\nlet user: &User\n```");
        let renamed = used.replace("us|er", "user").replace("user", "first");
        let reply = ask(&program(used), "rename", vec![("newName", "first".into())]);
        let edits = reply.get("result").get("changes").get(URI);
        assert_eq!(edited(&program(used), edits), program(&renamed));
    }

    /// A comment can end with a dot, and it can come after one.
    #[test]
    fn completion_after_a_comment() {
        for body in [
            "u.\n    |",
            "u. // Which one.\n    |",
            "u\n    // It's this.\n    .|",
            "u. /* a */ na|",
        ] {
            let src = format!("{TYPES}fn main(u: &User) {{\n    {body}\n}}\n");
            assert_eq!(labels(&src), ["name", "age", "copy", "string"], "{body}");
        }
        for src in [
            "// The file.\n|",
            "/* The file. */\n\n|",
            "// The file.\nim|",
        ] {
            assert!(labels(src).contains(&"import".to_string()), "{src}");
        }
        let src = "// The file.\nstruct User { name: str }\n\n// Shows one.\nfn show(u: &U|) {}\n";
        assert!(labels(src).contains(&"User".to_string()));
    }

    #[test]
    fn completion_in_patterns() {
        for (arm, want) in [
            ("Light.| { }", &["On", "Off"][..]),
            ("Light.|", &["On", "Off"]),
            ("Light.O|n { }", &["On", "Off"]),
            ("Light.On { } Light . | { }", &["On", "Off"]),
            ("a.| { }", &[]),
            ("User.| { }", &[]),
            ("Nope.| { }", &[]),
        ] {
            let src = format!(
                "import \"a\"\nstruct User {{ x: int }}\n\
                 enum Light {{\n    On, Off\n\n    fn new() -> Light {{ return Light.On }}\n}}\n\
                 fn f(l: Light) {{\n    when l {{\n        {arm}\n    }}\n}}"
            );
            assert_eq!(labels(&src), want, "{arm}");
        }
    }

    #[test]
    fn completion_of_constants_in_patterns() {
        let main = "import \"limits\"\nfn f(n: int) -> int {\n    return when n {\n        limits. { 1 }\n        _ { 2 }\n    }\n}\nfn main() {}\n";
        let limits = "pub const TOP: int = 5\nconst HIDDEN: int = 6\npub fn top() -> int { return TOP + HIDDEN }\n";
        let mut server = opened(&[("main.kr", main), ("limits.kr", limits)]);
        assert_eq!(labels_in(&mut server, "main.kr", ("limits.", "")), ["TOP"]);
    }

    #[test]
    fn completion_of_names() {
        let src =
            "fn main() {\n    let first = 1\n    { let hidden = 2 }\n    fi|\n    let later = 3\n}";
        let found = labels(src);
        for name in ["first", "main", "print", "while", "f64"] {
            assert!(found.contains(&name.to_string()), "{name}");
        }
        for name in ["hidden", "later"] {
            assert!(!found.contains(&name.to_string()), "{name}");
        }
    }

    #[test]
    fn the_data_of_a_function_that_c_calls() {
        let src = |line: &str| {
            format!(
                "extern \"C\" from \"a.h\" {{\n    {line}\n}}\n\nfn main() {{ run(|id| print(id), 2) }}\n"
            )
        };
        for line in [
            "fn run(cli|cked: &mut fn(clicked.data, i32), n: i32, clicked.data)",
            "fn run(clicked: &mut fn(cli|cked.data, i32), n: i32, clicked.data)",
            "fn run(clicked: &mut fn(clicked.data, i32), n: i32, cli|cked.data)",
        ] {
            let reply = ask(&src(line), "rename", vec![("newName", "pressed".into())]);
            let changes = reply.get("result").get("changes").get(URI).clone();
            let want = src("fn run(pressed: &mut fn(pressed.data, i32), n: i32, pressed.data)");
            assert_eq!(edited(&src(line), &changes), want, "{line}");
        }
        // One that C keeps, frees, and can also be missing.
        let kept = "fn run(clicked: (fn(clicked.data, i32))?, n: i32, clicked.data, cli|cked.free)";
        let reply = ask(&src(kept), "rename", vec![("newName", "pressed".into())]);
        let changes = reply.get("result").get("changes").get(URI).clone();
        let want = src(&kept.replace('|', "").replace("clicked", "pressed"));
        assert_eq!(edited(&src(kept), &changes), want);
        let kept = src(&kept.replace('|', ""));
        let call = kept.replace("run(|id| print(id), 2)", "run(a, |)");
        let help = ask(&call, "signatureHelp", Vec::new());
        let label = help.get("result").get("signatures").as_arr()[0]
            .get("label")
            .as_str()
            .map(String::from);
        assert_eq!(label.as_deref(), Some("run(clicked: (fn(i32))?, n: i32)"));
        let server = opened(&[("main.kr", &kept)]);
        assert_eq!(server.docs[&uri("main.kr")].problems(), []);

        let line = "fn run(clicked: &mut fn(clicked.data, i32), n: i32, clicked.data)";
        assert!(hover(&src(&line.replacen("run", "r|un", 1))).contains(line));
        // The call doesn't write the `data`.
        let call = src(line).replace("run(|id| print(id), 2)", "run(a, |)");
        let help = ask(&call, "signatureHelp", Vec::new());
        assert_eq!(
            help.get("result").get("activeParameter").as_usize(),
            Some(1)
        );
        let label = help.get("result").get("signatures").as_arr()[0]
            .get("label")
            .as_str()
            .map(String::from);
        assert_eq!(label.as_deref(), Some("run(clicked: &mut fn(i32), n: i32)"));
        let server = opened(&[("main.kr", &src(line))]);
        assert_eq!(server.docs[&uri("main.kr")].problems(), []);
    }

    #[test]
    fn rename_changes_every_use() {
        let src = "struct Us|er { a: int }\nfn f(u: &(User), l: [User]) -> User? { return User(a: u.a + l[0].a) }";
        let reply = ask(src, "rename", vec![("newName", "Person".into())]);
        let changes = reply.get("result").get("changes").get(URI).clone();
        assert_eq!(
            edited(src, &changes),
            "struct Person { a: int }\nfn f(u: &(Person), l: [Person]) -> Person? { return Person(a: u.a + l[0].a) }"
        );
        for bad in ["while", "a b", "", "1x"] {
            let reply = ask(src, "rename", vec![("newName", bad.into())]);
            assert!(!reply.get("error").is_null(), "{bad}");
        }
    }

    #[test]
    fn rename_changes_default_values() {
        let src = "const SI|ZE: int = 1\nstruct Page { size: int = SIZE }\nfn show(size: int = SIZE * 2) { print(size) }\nfn main() { show(size: SIZE) }";
        let reply = ask(src, "rename", vec![("newName", "WIDE".into())]);
        let changes = reply.get("result").get("changes").get(URI).clone();
        assert_eq!(edited(src, &changes), src.replace("SI|ZE", "WIDE").replace("SIZE", "WIDE"));
        // The names in a call that leaves out what comes before.
        let src = "fn go(a: int = 1, wi|de: bool = false) { print(a, wide) }\nstruct S {\n    fn go(&self, a: int = 1, wide: bool = false) { print(a, wide) }\n}\nfn main() { go(wide: true); S().go(wide: true) }";
        let reply = ask(src, "rename", vec![("newName", "far".into())]);
        let changes = reply.get("result").get("changes").get(URI).clone();
        let want = src.replacen("wi|de", "far", 1).replacen("print(a, wide)", "print(a, far)", 1).replacen("main() { go(wide", "main() { go(far", 1);
        assert_eq!(edited(src, &changes), want);
    }

    /// A trait with an `impl` for a struct, for a type that has the function itself, and for `int`.
    const SHAPES: &str = "\
trait Shape {
    /// How large it is.
    fn area(&self, by: int) -> int
    fn grow(&mut self)
}
struct Circle { r: int }
impl Shape for Circle {
    fn area(&self, by: int) -> int { return self.r * by }
    fn grow(&mut self) { self.r += 1 }
}
struct Pair[T] {
    a: T
    fn area(&self, by: int) -> int { return by }
}
impl Shape for Pair[X] {
    fn grow(&mut self) {}
}
impl Shape for int {
    fn area(&self, by: int) -> int { return *self * by }
    fn grow(&mut self) { *self += 1 }
}
struct Other { fn area(&self) -> int { return 1 } }
fn main() {
    let mut c = Circle(r: 1)
    c.grow()
    let p = Pair(a: 1)
    let n = 5
    print(c.area(2), Shape.area(&c, 3), p.area(4), n.area(by: 5), Other().area(), 5.area(1))
}
";

    /// A `char` and a `u8` have `is_letter`, unless the program has one of its own for them.
    #[test]
    fn the_kind_of_a_letter() {
        let kinds = |before: &str, ty: &str| -> Vec<String> {
            let all = labels(&format!("{before}fn f(x: {ty}) {{\n    x.|\n}}\n"));
            all.into_iter().filter(|name| name.starts_with("is_")).collect()
        };
        for ty in ["char", "u8", "&char", "&mut u8"] {
            assert_eq!(kinds("", ty), ["is_digit", "is_letter", "is_space"], "{ty}");
        }
        for ty in ["int", "u16", "bool"] {
            assert_eq!(kinds("", ty), [""; 0], "{ty}");
        }
        let own = "trait Kind {\n    /// Mine.\n    fn is_letter(self) -> str\n}\nimpl Kind for char {\n    fn is_letter(self) -> str { return \"\" }\n}\n";
        let mut names = kinds(own, "char");
        names.sort();
        assert_eq!(names, ["is_digit", "is_letter", "is_space"]);
        assert_eq!(kinds(own, "u8"), ["is_digit", "is_letter", "is_space"]);
        let call = "fn f(c: char, b: u8) { print(c.is_letter(), b.is_letter()) }\n";
        let on = |before: &str, at: &str| hover(&format!("{before}{}", call.replace(at, &format!("{}|{}", &at[..4], &at[4..]))));
        assert!(on("", "c.is_letter").contains("True for a letter of any language"));
        assert!(on(own, "c.is_letter").contains("-> str"));
        assert!(on(own, "b.is_letter").contains("True for a letter of any language"));
    }

    #[test]
    fn bytes_have_methods_of_text() {
        let of_text = ["starts_with", "ends_with", "split", "trim", "lines"];
        for ty in ["&[u8]", "[u8; 4]", "&mut [u8]"] {
            let all = labels(&format!("fn f(x: {ty}) {{\n    x.|\n}}\n"));
            assert!(of_text.iter().all(|name| all.contains(&name.to_string())), "{ty}: {all:?}");
            assert_eq!(all.iter().filter(|name| *name == "contains" || *name == "index_of").count(), 2, "{ty}: {all:?}");
        }
        let all = labels("fn f(x: &[int]) {\n    x.|\n}\n");
        assert!(!of_text.iter().any(|name| all.contains(&name.to_string())), "{all:?}");
        let types = "fn f(x: &[u8]) {\n    let parts = x.split(\",\")\n    let trimmed = x.trim()\n    let at = x.index_of(\"ab\")\n    print(parts, trimmed, at)\n}\n";
        for (name, ty) in [("parts", "[&[u8]]"), ("trimmed", "&[u8]"), ("at", "usize?")] {
            let shown = hover(&types.replacen(&format!("let {name}"), &format!("let |{name}"), 1));
            assert!(shown.contains(&format!("{name}: {ty}")), "{shown}");
        }
    }

    #[test]
    fn a_function_of_a_trait_has_one_name() {
        let places = SHAPES.match_indices("area(").map(|(at, _)| at);
        let of_other =
            |at: usize| SHAPES[..at].ends_with("Other { fn ") || SHAPES[..at].ends_with("Other().");
        let (others, all): (Vec<usize>, Vec<usize>) = places.partition(|&at| of_other(at));
        let renamed = |chosen: &[usize]| {
            let mut new = SHAPES.to_string();
            chosen
                .iter()
                .rev()
                .for_each(|&at| new.replace_range(at..at + 4, "size"));
            new
        };
        for (places, chosen) in [(&all, &all), (&others, &others)] {
            for &at in places {
                let marked = format!("{}|{}", &SHAPES[..at], &SHAPES[at..]);
                let reply = ask(&marked, "rename", vec![("newName", "size".into())]);
                let changes = reply.get("result").get("changes").get(URI).clone();
                assert_eq!(edited(&marked, &changes), renamed(chosen), "{marked}");
            }
        }
        // `Circle` has a `grow` already, so its two functions would get the same name.
        let marked = SHAPES.replacen("area", "|area", 1);
        let reply = ask(&marked, "rename", vec![("newName", "grow".into())]);
        assert!(!reply.get("error").is_null());
    }

    #[test]
    fn functions_of_traits_never_hide_something_else() {
        const START: &str = "enum Way {\n    Near(int)\n    Here\n}\n\ntrait Has {\n    fn max(&self) -> int\n\n    fn from(n: int) -> int\n\n    fn Near() -> int\n}\n";
        const OWN: &str = "    fn max(&self) -> int { return 7 }\n\n    fn from(n: int) -> int { return 7 }\n\n    fn Near() -> int { return 7 }\n";
        // What is shown for `name`, with an `impl` for these types.
        let shown = |line: &str, name: &str, types: &[&str]| -> Vec<Option<String>> {
            let one = |ty: &&str| format!("\nimpl Has for {ty} {{\n{OWN}}}\n");
            let impls: String = types.iter().map(one).collect();
            let src = format!("{START}{impls}\nfn main() {{\n    let n = 3\n    {line}\n}}\n");
            let reply = ask(&src, "completion", Vec::new());
            let found = reply.get("result").as_arr().iter();
            let found = found.filter(|item| item.get("label").as_str() == Some(name));
            found
                .map(|item| item.get("detail").as_str().map(String::from))
                .collect()
        };
        for (line, name) in [
            ("int.|", "max"),
            ("char.|", "from"),
            ("Way.|", "Near"),
            ("n.|", "max"),
        ] {
            let alone = shown(line, name, &[]);
            assert_eq!(alone.len(), 1, "{line}");
            let found = shown(line, name, &["int", "char", "Way"]);
            assert_eq!(found, alone, "{line}");
        }
        for (line, name) in [("int.|", "from"), ("Way.|", "from"), ("char.|", "Near")] {
            let found = shown(line, name, &["int", "char", "Way"]);
            assert_eq!(found.len(), 1, "{line}");
        }
    }

    #[test]
    fn a_type_has_the_functions_of_its_traits() {
        let shown = |line: &str| {
            labels(&SHAPES.replace("    print(c", &format!("    {line}\n    print(c")))
        };
        for line in ["c.|", "p.|", "n.|", "5.|"] {
            let found = shown(line);
            let count = |name: &str| found.iter().filter(|label| *label == name).count();
            assert_eq!((count("area"), count("copy")), (1, 1), "{line}: {found:?}");
        }
        assert!(shown("c.|").contains(&"grow".to_string()));
        // `n` can't change through a `&`.
        assert!(!shown("(&n).|").contains(&"grow".to_string()));
        assert!(!shown("\"a\".|").contains(&"area".to_string()));

        let text = hover(&SHAPES.replace("c.area(2)", "c.ar|ea(2)"));
        assert!(
            text.contains("fn Circle.area(&self, by: int) -> int"),
            "{text}"
        );
        let text = hover(&SHAPES.replace("n.area(", "n.ar|ea("));
        assert!(
            text.contains("fn int.area(&self, by: int) -> int"),
            "{text}"
        );
        let text = hover(&SHAPES.replace("Shape.area", "Sh|ape.area"));
        assert!(text.contains("trait Shape"), "{text}");

        let defined = |marked: &str| {
            let reply = ask(marked, "definition", Vec::new());
            let line = reply
                .get("result")
                .get("range")
                .get("start")
                .get("line")
                .as_usize();
            SHAPES
                .lines()
                .nth(line.expect("a place"))
                .expect("a line")
                .trim()
                .to_string()
        };
        assert_eq!(
            defined(&SHAPES.replace("c.area(2)", "c.ar|ea(2)")),
            "fn area(&self, by: int) -> int { return self.r * by }"
        );
        assert_eq!(
            defined(&SHAPES.replace("impl Shape for int", "impl Sha|pe for int")),
            "trait Shape {"
        );
        assert_eq!(
            defined(&SHAPES.replace("impl Shape for Circle", "impl Shape for Cir|cle")),
            "struct Circle { r: int }"
        );
    }

    /// A generic function, a type and an `impl` with limits. `LIMITED` has no mistake in it.
    const LIMITED: &str = "\
trait Shape {
    fn area(&self) -> int
    fn grow(&mut self)
}
trait Named { fn name(&self) -> str }
trait Other { fn other(&self) -> int }
struct Circle {
    r: int
    fn round(&self) -> int { return self.r }
}
impl Shape for Circle {
    fn area(&self) -> int { return self.r }
    fn grow(&mut self) { self.r += 1 }
}
struct Box1[T: Shape] {
    v: T
    fn inner(&self) -> int { return self.v.area() }
}
impl Shape for Box1[X: Shape] {
    fn area(&self) -> int { return self.v.area() }
    fn grow(&mut self) { self.v.grow() }
}
fn total[T: Shape + Named, U](x: &T, y: &U, all: &mut [T]) -> int {
    let n = x.area()
    for one in &mut *all { one.grow() }
    let f: fn(&T) -> int = Shape.area
    return n + Shape.area(x) + f(x)
}
";

    #[test]
    fn the_editor_knows_what_a_limited_type_can_do() {
        let shown = |line: &str| {
            labels(&LIMITED.replace("    let n = x", &format!("    {line}\n    let n = x")))
        };
        let found = shown("x.|");
        for name in ["area", "name"] {
            let count = found.iter().filter(|label| *label == name).count();
            assert_eq!(count, 1, "{name}: {found:?}");
        }
        for name in ["round", "r", "other", "grow"] {
            assert!(!found.contains(&name.to_string()), "{name}: {found:?}");
        }
        assert!(shown("all[0].|").contains(&"grow".to_string()));
        assert!(!shown("y.|").contains(&"area".to_string()));
        let found = labels(&LIMITED.replace("self.v.area()", "self.v.|"));
        assert!(found.contains(&"area".to_string()), "{found:?}");
        assert!(!found.contains(&"name".to_string()), "{found:?}");

        for line in ["[T: |Shape + Named, U]", "[T: Shape + |Named, U]"] {
            let found = labels(&LIMITED.replace("[T: Shape + Named, U]", line));
            for name in ["Shape", "Named", "Other"] {
                assert!(found.contains(&name.to_string()), "{line}: {found:?}");
            }
            for name in ["Circle", "int", "total"] {
                assert!(!found.contains(&name.to_string()), "{line}: {found:?}");
            }
        }

        let text = hover(&LIMITED.replace("fn total", "fn to|tal"));
        assert!(text.contains("fn total[T: Shape + Named, U]("), "{text}");
        let text = hover(&LIMITED.replace("[T: Shape + Named", "[T: Sh|ape + Named"));
        assert!(text.contains("trait Shape"), "{text}");
        let text = hover(&LIMITED.replace("n = x.area", "n = x.ar|ea"));
        assert!(text.contains("area(&self) -> int"), "{text}");
    }

    /// A trait with `Self`, a function without `self` and one with a body. There is no mistake in it.
    const RECORDS: &str = "\
trait Record {
    fn parse(line: &str) -> Self
    fn day(&self) -> int
    fn is_before(&self, other: &Self) -> bool { return self.day() < other.day() }
    fn copies(line: &str) -> [Self] { return [Self.parse(line), Self.parse(line)] }
}
struct Entry {
    at: int
    fn round(&self) -> int { return self.at }
}
impl Record for Entry {
    fn parse(line: &str) -> Self { return Self(at: line.len() as int) }
    fn day(&self) -> int { return self.at }
}
fn main() {
    let a = Entry.parse(\"ab\")
    print(a.is_before(&a), Entry.copies(\"x\").len(), a.round())
}
";

    #[test]
    fn the_editor_knows_what_self_is() {
        let found = labels(&RECORDS.replace("self.day() <", "self.| <"));
        for (name, wanted) in [
            ("day", true),
            ("is_before", true),
            ("at", false),
            ("round", false),
        ] {
            assert_eq!(
                found.contains(&name.to_string()),
                wanted,
                "{name}: {found:?}"
            );
        }
        let found = labels(&RECORDS.replace("[Self.parse(line),", "[Self.|,"));
        assert!(found.contains(&"parse".to_string()), "{found:?}");
        assert!(!found.contains(&"day".to_string()), "{found:?}");
        let found = labels(&RECORDS.replace("return Self(at: line.len() as int)", "return Self.|"));
        assert!(found.contains(&"parse".to_string()), "{found:?}");
        let found = labels(&RECORDS.replace("a.round()", "a.|"));
        for name in ["day", "is_before", "round", "at"] {
            assert!(found.contains(&name.to_string()), "{name}: {found:?}");
        }
        assert!(!found.contains(&"copies".to_string()), "{found:?}");

        let defined = |marked: &str| {
            let reply = ask(marked, "definition", Vec::new());
            let start = reply.get("result").get("range").get("start").clone();
            start.get("line").as_usize()
        };
        // In an `impl` it leads to the type, and in a trait to the trait.
        assert_eq!(
            defined(&RECORDS.replace("return Self(at", "return Se|lf(at")),
            Some(6)
        );
        assert_eq!(
            defined(&RECORDS.replace("&Self) -> bool", "&Se|lf) -> bool")),
            Some(0)
        );
        let is_before = RECORDS.replace("a.is_before", "a.is_be|fore");
        assert_eq!(defined(&is_before), Some(3));
        let text = hover(&is_before);
        assert!(
            text.contains("is_before(&self, other: &Self) -> bool"),
            "{text}"
        );
        let text = hover(&RECORDS.replacen("&Self) -> bool", "&Se|lf) -> bool", 1));
        assert!(text.contains("The type that an `impl` is for."), "{text}");
    }

    #[test]
    fn self_stays_when_a_type_gets_another_name() {
        for (name, new) in [
            ("Entry", "Item"),
            ("Record", "Line"),
            ("day", "date"),
            ("is_before", "comes_first"),
            ("parse", "read"),
            ("copies", "twins"),
        ] {
            let want = RECORDS.replace(name, new);
            for (at, _) in RECORDS.match_indices(name) {
                let marked = format!("{}|{}", &RECORDS[..at], &RECORDS[at..]);
                let reply = ask(&marked, "rename", vec![("newName", new.into())]);
                let changes = reply.get("result").get("changes").get(URI).clone();
                assert_eq!(edited(&marked, &changes), want, "{marked}");
            }
        }
        for marked in [
            RECORDS.replace("return Self(", "return Se|lf("),
            RECORDS.replace("&Self)", "&Se|lf)"),
        ] {
            let reply = ask(&marked, "rename", vec![("newName", "Other".into())]);
            let text = reply
                .get("error")
                .get("message")
                .as_str()
                .unwrap_or_default()
                .to_string();
            assert_eq!(text, "`Self` always has this name");
        }
    }

    #[test]
    fn a_trait_and_its_limits_have_one_name() {
        for (name, new) in [("Shape", "Figure"), ("area", "size"), ("Named", "Titled")] {
            let want = LIMITED.replace(name, new);
            for (at, _) in LIMITED.match_indices(name) {
                let marked = format!("{}|{}", &LIMITED[..at], &LIMITED[at..]);
                let reply = ask(&marked, "rename", vec![("newName", new.into())]);
                let changes = reply.get("result").get("changes").get(URI).clone();
                assert_eq!(edited(&marked, &changes), want, "{marked}");
            }
        }
    }

    #[test]
    fn traits_in_the_outline() {
        let doc = read(SHAPES.to_string());
        let found = outlined(&doc);
        for name in [
            "Shape",
            "Shape.area",
            "impl Shape for int",
            "impl Shape for int.grow",
            "Pair.area",
        ] {
            assert!(found.contains(&name.to_string()), "{name}: {found:?}");
        }
        assert!(!found.contains(&"Circle.area".to_string()), "{found:?}");
    }

    /// A type can have a function `area` of its own and another one for the trait.
    #[test]
    fn a_function_of_a_trait_and_an_own_one_with_its_name() {
        let src = "\
trait Shape { fn <area>(&self) -> int }
struct Sq {
    n: int
    fn (area)(&self) -> float { return 0.5 }
}
impl Shape for Sq { fn <area>(&self) -> int { return self.n } }
impl Shape for int { fn <area>(&self) -> int { return 1 } }
fn main() {
    let p = Sq(n: 3)
    print(p.(area)(), Shape.<area>(&p), 5.<area>())
}
";
        let plain = |text: &str| {
            let text = text.replace("<area>", "area").replace("(area)", "area");
            text.replace("<size>", "size").replace("(size)", "size")
        };
        for (marked, new) in [("<area>", "<size>"), ("(area)", "(size)")] {
            let want = plain(&src.replace(marked, new));
            for (at, _) in src.match_indices(marked) {
                let asked = format!("{}|{}", plain(&src[..at]), plain(&src[at..]));
                let reply = ask(&asked, "rename", vec![("newName", "size".into())]);
                let changes = reply.get("result").get("changes").get(URI).clone();
                assert_eq!(edited(&asked, &changes), want, "{asked}");
            }
        }
    }

    /// An `impl` has the parameter names of its trait, or the same with `_` in front.
    #[test]
    fn a_parameter_of_a_trait_has_one_name() {
        let src = "\
trait Shape { fn grow(&mut self, <by>: int, times: int) }
struct Sq { n: int }
impl Shape for Sq { fn grow(&mut self, <by>: int, _times: int) { self.n += <by> } }
struct Lazy { n: int }
impl Shape for Lazy { fn grow(&mut self, _<by>: int, times: int) { self.n += times } }
struct Own {
    n: int
    fn grow(&mut self, <by>: int, times: int) { self.n += <by> * times }
}
impl Shape for Own {}
struct Other { fn grow(&self, by: int) -> int { return by } }
fn f[T: Shape](x: &mut T) {
    x.grow(<by>: 3, times: 1)
    Shape.grow(x, <by>: 1, times: 1)
}
fn main() {
    let mut s = Sq(n: 1)
    s.grow(<by>: 3, times: 1)
    let mut l = Lazy(n: 1)
    l.grow(<by>: 3, times: 1)
    print(Other().grow(by: 1))
}
";
        let plain = |text: &str| text.replace("<by>", "by");
        let check = |at: usize, new: &str, want: &str| {
            let asked = format!("{}|{}", plain(&src[..at]), plain(&src[at..]));
            let reply = ask(&asked, "rename", vec![("newName", new.into())]);
            let changes = reply.get("result").get("changes").get(URI).clone();
            assert_eq!(edited(&asked, &changes), want, "{asked}");
        };
        let all = plain(&src.replace("<by>", "step"));
        let lazy = src.find("_<by>").expect("it is there");
        for (at, _) in src.match_indices("<by>") {
            check(at, if at == lazy + 1 { "_step" } else { "step" }, &all);
        }
        // Without the `_`, only this one changes.
        check(lazy, "by", &plain(&src.replace("_<by>", "by")));
        check(lazy, "step", &all.replace("_step", "step"));
    }

    /// The length of an array can be made of constants.
    #[test]
    fn constants_in_lengths() {
        let src = "const SI|ZE: int = 2\nstruct Grid { cells: [int; SIZE * 2] }\nfn f(g: &Grid) -> [int; SIZE] { return [g.cells[0]; SIZE] }";
        let reply = ask(src, "rename", vec![("newName", "WIDTH".into())]);
        let changes = reply.get("result").get("changes").get(URI).clone();
        assert_eq!(edited(src, &changes), src.replace('|', "").replace("SIZE", "WIDTH"));

        // The editor doesn't work a length out, so it shows what is written.
        let used = "const SIZE: int = 2\nconst BITS: [int; 2] = [3, 4]\nfn main() { let a = [0; (SIZE + 1) * BITS[0] - 4 / 2]; print(a|) }";
        let shown = hover(used);
        assert!(shown.contains("[int; (SIZE + 1) * BITS[0] - 4 / 2]"), "{shown}");
        let defined = ask(&used.replace("a|)", "a)").replace("(SIZE", "(SI|ZE"), "definition", Vec::new());
        assert_eq!(defined.get("result").get("range").get("start").get("line").as_usize(), Some(0));

        // Also in a file that isn't saved yet, where nothing joins it with others.
        let (_, _, sent) = open("const N: int = 1 + 1\nfn main() { let a: [int; N] = [0; 3]; print(a) }|");
        let problems = sent[0].get("params").get("diagnostics").as_arr();
        assert_eq!(problems.len(), 1);
        let message = problems[0].get("message").as_str().unwrap_or_default();
        assert!(message.contains("[int; 2]") && message.contains("[int; 3]"), "{message}");

        // A click on the hint must not write a constant that this file may not have.
        let hint = |src: &str| {
            let hints = read(src.to_string()).type_hints(&Json::Null, true);
            let hint = hints.as_arr()[0].clone();
            (hint.get("label").as_str().map(String::from), hint.get("textEdits").is_null())
        };
        assert_eq!(hint("const N: int = 2\nfn main() { let a = [0; N]; print(a) }"), (Some(": [int; N]".into()), true));
        assert_eq!(hint("fn main() { let a = [0; 2]; print(a) }"), (Some(": [int; 2]".into()), false));
    }

    #[test]
    fn references_and_definition() {
        let src = "fn main() { let a = 1; print(a|, a) }";
        let reply = ask(src, "references", Vec::new());
        assert_eq!(reply.get("result").as_arr().len(), 3);
        let start = |j: &Json| j.get("range").get("start").get("character").as_usize();
        let reply = ask(src, "definition", Vec::new());
        assert_eq!(start(reply.get("result")), Some(16));
    }

    #[test]
    fn signature_help_follows_the_commas() {
        let active = |src: &str| {
            let reply = ask(src, "signatureHelp", Vec::new());
            let result = reply.get("result");
            let label = result.get("signatures").as_arr().first().cloned();
            (
                label.and_then(|l| l.get("label").as_str().map(String::from)),
                result.get("activeParameter").as_usize(),
            )
        };
        let f = "fn add(a: int, b: int) -> int { return a + b }\n";
        let label = Some("add(a: int, b: int) -> int".to_string());
        assert_eq!(
            active(&format!("{f}fn main() {{ print(add([1, 2], |)) }}")),
            (label.clone(), Some(1))
        );
        // The call isn't finished yet, which is when this is needed most.
        assert_eq!(
            active(&format!("{f}fn main() {{\n    add(|\n}}")),
            (label, Some(0))
        );
        assert_eq!(active("fn main(|) {}"), (None, None));
    }

    #[test]
    fn default_values_are_shown() {
        let src = |body: &str| {
            let types = "struct Options { port: int = 8080, host: str, tags: [str] = [\"new\"] }\n";
            let connect = "fn connect(host: &str, port: int = 8080) -> int { return port }\n";
            format!("{types}{connect}fn main() {{\n    {body}\n}}\n")
        };
        let label = |body: &str| {
            let reply = ask(&src(body), "signatureHelp", Vec::new());
            let signature = reply.get("result").get("signatures").as_arr().first().cloned();
            signature.and_then(|s| s.get("label").as_str().map(String::from)).unwrap_or_default()
        };
        assert_eq!(label("let o = Options(|"), "Options(port: int = 8080, host: str, tags: [str] = [\"new\"])");
        assert_eq!(label("connect(\"a\", |)"), "connect(host: &str, port: int = 8080) -> int");
        assert_eq!(hover(&src("let o = Options(host: \"a\")\n    print(o.po|rt)")), "```kraken\nport: int = 8080\n```");
        assert_eq!(hover(&src("print(conn|ect(\"a\"))")), "```kraken\nfn connect(host: &str, port: int = 8080) -> int\n```");
        assert_eq!(hover(&src("print(1)").replace("return port", "return po|rt")), "```kraken\nport: int = 8080\n```");
    }

    #[test]
    fn quick_fixes() {
        let src = "enum Shape {\n    Circle(r: f64)\n    Rect(w: f64, h: f64)\n}\n\nfn area(s: &Shape) {\n    wh|en s {\n        Circle(r) { print(r) }\n    }\n}\n";
        let (_, position, _) = open(src);
        let range = Json::obj([("start", position.clone()), ("end", position)]);
        let reply = ask(src, "codeAction", vec![("range", range)]);
        let actions = reply.get("result").as_arr();
        assert_eq!(
            actions[0].get("title").as_str(),
            Some("Add a `Rect(w, h)` arm")
        );
        let edits = actions[0].get("edit").get("changes").get(URI);
        let fixed = edited(src, edits);
        assert!(
            fixed.contains("        Circle(r) { print(r) }\n        Rect(w, h) {}\n    }"),
            "{fixed}"
        );
    }

    #[test]
    fn every_way_to_handle_an_error_is_offered() {
        let src = "fn get() -> int fails str { fail str(\"no\") }\n\nfn twice() -> int fails str { return get() }\n";
        let offers = offered(src, &["quickfix"]);
        let titles: Vec<&str> = offers.iter().map(|(title, ..)| &title[..]).collect();
        let (pass_on, handle) = (
            "Pass the error on with `try`",
            "Handle the error with `else err { ... }`",
        );
        assert_eq!(titles, [pass_on, handle]);
        assert!(
            offers[0].2.ends_with("{ return try get() }\n"),
            "{}",
            offers[0].2
        );
        assert!(
            offers[1]
                .2
                .ends_with("return get() else err {\n        fail err\n    }\n}\n"),
            "{}",
            offers[1].2
        );
        let doc = read(src.to_string());
        let actions = doc.code_actions(
            &doc.range(Span::new(0, src.len())),
            &Json::Null,
            &OpenFiles::default(),
        );
        let preferred = actions
            .as_arr()
            .iter()
            .map(|a| a.get("isPreferred") == &Json::from(true));
        assert_eq!(preferred.collect::<Vec<bool>>(), [true, false]);
    }

    /// A `mut` isn't offered if it only leads to another error.
    #[test]
    fn a_mut_is_tried_first() {
        const START: &str = "struct R { a: &mut [int] }\nfn grow(xs: &mut [int]) { xs.push(1) }\nfn keep(xs: &mut [int]) -> &mut [int] { return xs }\nfn store(out: &mut [&mut [int]] from x, x: &mut [int]) { out.push(x) }\n";
        let titles = |code: &str| -> Vec<String> {
            let offers = offered(&format!("{START}{code}\nfn main() {{}}\n"), &["quickfix"]);
            let titles = offers.into_iter().map(|(title, ..)| title);
            titles.filter(|title| title.contains("mut")).collect()
        };
        for code in [
            // Nothing can point at an owned variable after its block.
            "fn f(xs: [int]) -> &mut [int] { return &xs }",
            "fn f() -> &mut [int] { let xs = [1]; return &xs }",
            "fn f(o: &mut [int]?, xs: [int]) -> &mut [int] { return o else &xs }",
            "fn f(xs: [int], all: &mut [&mut [int]]) { all.push(&xs) }",
            "fn f(xs: [int], out: &mut &mut [int]) { *out = &xs }",
            "fn f(o: &mut [int], xs: [int]) -> &mut [int] from o { return keep(&xs) }",
            "fn f(a: [int]) -> R { return R(a: &a) }",
            "fn f(xs: [int]) -> &mut [int] { let p = &xs; return p }",
            "fn f(xs: [int]) -> &mut [int] { let p: &[int] = &xs; return p }",
            "fn f() -> &mut [int] { let xs = [1]; let p = &xs; return p }",
            "fn f(xs: [int], out: &mut [&mut [int]]) { let p = &xs; out.push(p) }",
            "fn f(xs: [int], out: &mut [&mut [int]]) { store(out, &xs) }",
            "fn f(out: &mut [&mut [int]]) { for i in 0..3 { let xs = [i]; store(out, &xs) } }",
            // The function already has the error that would come up, but at another place.
            "fn f(a: bool) -> &mut [int] { let mut xs = [1]; if a { return &xs } return &mut xs }",
            "fn f(a: bool) -> &mut [int] { let mut xs = [1]; if a { return &mut xs } return &xs }",
            // The error comes up at another place than the first one.
            "fn f(xs: [int]) -> &mut [int] { let p: &mut [int] = &xs; return p }",
            // `p` can't change what `q` points at.
            "fn f(q: &[int]) { let p = &q; p.push(1) }",
        ] {
            assert_eq!(titles(code), [""; 0], "{code}");
        }
        // The error goes away. Another one that has nothing to do with it can stay, or come up.
        for (code, title) in [
            (
                "fn f(xs: [int]) { grow(&xs) }",
                "Write `&mut xs`, and add `let mut xs = xs` at the start of the function",
            ),
            (
                "fn f(xs: [int], ys: [int]) -> &[int] { grow(&xs); return &ys }",
                "Write `&mut xs`, and add `let mut xs = xs` at the start of the function",
            ),
            (
                "fn f(xs: &[int]) { grow(xs) }\nfn g(ys: &[int]) { f(ys) }",
                "Take `xs` as `&mut [int]`",
            ),
            // Next, each of these needs a `from`. Two of those errors are at the same place.
            (
                "struct C { p: &int }\nfn f(c: &C, a: &int) { c.p = a }",
                "Take `c` as `&mut C`",
            ),
            (
                "fn point(o: &mut &mut [int], xs: &[int]) { *o = xs }",
                "Take `xs` as `&mut [int]`",
            ),
            (
                "fn one(a: &[int], b: &mut [int]) -> &mut [int] from b { return a }",
                "Take `a` as `&mut [int]`",
            ),
            // The new parameter also matters for the call.
            (
                "fn f(xs: &[int]) { xs.push(1); let ys = [1]; f(&ys) }",
                "Take `xs` as `&mut [int]`",
            ),
            // The other error is about the same place, but it was there before.
            (
                "fn size(xs: &mut [int]) -> int { return 1 }\nfn f() { let xs = [1]; let n: str = size(&xs); print(n) }",
                "Write `&mut xs`, and declare `xs` with `let mut`",
            ),
            (
                "test \"a\" { let xs = [1]; grow(&xs) }",
                "Write `&mut xs`, and declare `xs` with `let mut`",
            ),
        ] {
            assert!(
                titles(code).contains(&title.to_string()),
                "{code}: {:?}",
                titles(code)
            );
        }
    }

    /// The second import is the one that goes away, from there as well as from the list of problems.
    #[test]
    fn a_repeated_import_can_go_away() {
        let src = "import \"std/math\"\nimport { E, PI, E } from \"std/math\"\n\nfn main() { print(PI, E) }\n";
        let server = opened(&[("main.kr", src)]);
        let doc = &server.docs[&uri("main.kr")];
        let at = src.find(", E }").expect("the second `E`") + 2;
        let actions = |at: usize| {
            doc.code_actions(
                &doc.range(Span::new(at, at)),
                &vec!["quickfix".into()].into(),
                &OpenFiles::default(),
            )
        };
        let offers = actions(at);
        let action = offers
            .as_arr()
            .iter()
            .find(|a| a.get("title").as_str() == Some("Remove `E` from this import"))
            .expect("a fix");
        let after = changed(src, action.get("edit").get("changes").get(&uri("main.kr")));
        assert_eq!(after, src.replace(", E }", " }"));
        assert_eq!(actions(src.len() - 2).as_arr().len(), 0);
    }

    #[test]
    fn a_change_starts_from_the_last_check() {
        let src =
            |n: &str| format!("fn one() -> int {{ return {n} }}\n\nfn main() {{ print(one()) }}\n");
        let mut server = opened(&[("main.kr", &src("1"))]);
        let last = |server: &Server| {
            let doc = &server.docs[&uri("main.kr")];
            (doc.earlier.is_some(), doc.checked.get().is_some())
        };
        assert_eq!(last(&server), (false, true));
        tell(&mut server, "didChange", "main.kr", &src("2"));
        assert_eq!(last(&server), (true, true));
        // A file that can't be read isn't checked, but the check before it still counts.
        tell(&mut server, "didChange", "main.kr", &src("("));
        assert_eq!(last(&server), (true, false));
        tell(&mut server, "didChange", "main.kr", &src("\"a\""));
        assert_eq!(last(&server), (true, true));
        assert_eq!(server.docs[&uri("main.kr")].lints().len(), 1);
    }

    /// What the editor offers for the whole file: the title, the kind, and the file afterwards. `only`
    /// has the kinds that it asks for.
    fn offered(src: &str, only: &[&str]) -> Vec<(String, String, String)> {
        let doc = read(src.to_string());
        let only: Vec<Json> = only.iter().map(|&kind| kind.into()).collect();
        let all = doc.range(Span::new(0, src.len()));
        let actions = doc.code_actions(&all, &only.into(), &OpenFiles::default());
        let text = |action: &Json, key: &str| action.get(key).as_str().unwrap_or("").to_string();
        let after = |a: &Json| changed(src, a.get("edit").get("changes").get(URI));
        let actions = actions.as_arr().iter();
        actions
            .map(|a| (text(a, "title"), text(a, "kind"), after(a)))
            .collect()
    }

    /// Code from a web page has spaces that look normal. One answer repairs one place, another the whole file.
    #[test]
    fn invisible_characters() {
        let src = "fn main() {\n\u{A0} \u{A0} let user\u{200B}_name\u{A0}= \"a\u{A0}b\"\n    print(user_name)\u{2028}}\n";
        let messages = |src: &str| {
            let problems = read(src.to_string()).problems().into_iter();
            let message = |p: Json| p.get("message").as_str().unwrap_or_default().to_string();
            problems.map(message).collect::<Vec<_>>()
        };
        assert_eq!(
            messages(src),
            [
                "these are no-break spaces (U+00A0), not normal spaces\nhelp: replace them with normal spaces",
                "this is a zero-width space (U+200B), which is invisible\nhelp: delete it",
                "this is a no-break space (U+00A0), not a normal space\nhelp: replace it with a normal space",
                "this is a line separator (U+2028), not a normal line break\nhelp: start a new line instead",
            ]
        );
        let offers = offered(src, &[]);
        let titles: Vec<&str> = offers.iter().map(|o| &o.0[..]).collect();
        assert_eq!(
            titles,
            [
                "Replace the no-break spaces",
                "Delete the zero-width space",
                "Replace the no-break space",
                "Replace the line separator",
                "Put all 5 invisible characters in this file right",
            ]
        );
        let first = src.replacen("\u{A0} \u{A0} ", "    ", 1);
        assert_eq!(offers[0].2, first);
        // The one inside the text stays.
        let all = "fn main() {\n    let user_name = \"a\u{A0}b\"\n    print(user_name)\n}\n";
        assert_eq!(offers[4].2, all);
        assert_eq!(messages(all), [""; 0]);
        // A missing quote makes code of a text, so there is no answer for the whole file.
        let open = "fn main() {\n    print(\"it is \"10\u{A0}km\u{200B}far\" away\")\n}\n";
        let offers = offered(open, &["quickfix"]);
        let titles: Vec<&str> = offers.iter().map(|o| &o.0[..]).collect();
        assert_eq!(titles, ["Replace the no-break space", "Delete the zero-width space"]);
        // With only one, there is only one answer. Other mistakes are still shown.
        let one = "fn main() {\n    let\u{A0}x = \n}\n";
        assert_eq!(offered(one, &["quickfix"]).len(), 1);
        assert_eq!(messages(one).len(), 2);
        assert_eq!(offered(one, &["source"]), []);
        // A mistake right behind such a character is shown as well.
        let web = "fn\u{A0}main()\u{A0}{\n    print(3\u{A0}4)\n}\n";
        assert_eq!(messages(web)[3..], ["expected `,` or `)`, found integer literal"]);
    }

    #[test]
    fn new_lines_fit_in_a_file_that_is_not_formatted() {
        let shape = "enum  Shape { Dot, Box(w: int, h: int) }\n";
        for (code, want) in [
            // The arms go below each other, also if there was only one line.
            (
                "fn f(s: Shape) {\n  when s {\n  }\n}\n",
                "fn f(s: Shape) {\n  when s {\n      Dot {}\n      Box(w, h) {}\n  }\n}\n",
            ),
            (
                "fn f(s: Shape) {\n  when s { Dot {} }\n}\n",
                "fn f(s: Shape) {\n  when s { Dot {}\n      Box(w, h) {}\n  }\n}\n",
            ),
            (
                "fn f(s: Shape) {\n  when s { // Why.\n  }\n}\n",
                "fn f(s: Shape) {\n  when s { // Why.\n      Dot {}\n      Box(w, h) {}\n  }\n}\n",
            ),
            (
                "fn f(s: Shape) {\n\twhen s {\n\t\tDot {\n\t\t}\n\t}\n}\n",
                "fn f(s: Shape) {\n\twhen s {\n\t\tDot {\n\t\t}\n\t\tBox(w, h) {}\n\t}\n}\n",
            ),
            (
                "fn f(s: Shape) {\r\n  when s {\r\n    Dot {}\r\n  }\r\n}\r\n",
                "fn f(s: Shape) {\r\n  when s {\r\n    Dot {}\r\n    Box(w, h) {}\r\n  }\r\n}\r\n",
            ),
            (
                "fn f(n: int) {\n  n += 1\n}\n",
                "fn f(n: int) {\n    let mut n = n\n  n += 1\n}\n",
            ),
            (
                "fn f(n: int) { n += 1; print(n) }\n",
                "fn f(n: int) {\n    let mut n = n\n    n += 1; print(n) }\n",
            ),
        ] {
            let src = format!("{shape}{code}");
            let is_added = |a: &(String, String, String)| a.0.starts_with("Add ");
            let added = offered(&src, &[]).into_iter().find(is_added);
            let (_, kind, after) = added.expect("an action");
            assert_eq!(kind, "quickfix");
            assert_eq!(after, format!("{shape}{want}"));
        }
        // A formatted file stays formatted.
        let src = "fn f(n: [int]) { n.push(1) }\n";
        assert_eq!(
            offered(src, &[])[0].2,
            "fn f(n: [int]) {\n    let mut n = n\n    n.push(1)\n}\n"
        );
    }

    #[test]
    fn only_the_kinds_of_fixes_that_are_asked_for() {
        let src = "import \"b\"\nimport \"a\"\n\nfn main() {\n    let x = 1\n    x = 2\n}\n";
        let kinds = |only: &[&str]| -> Vec<String> {
            offered(src, only).into_iter().map(|a| a.1).collect()
        };
        let both = ["quickfix", "source.organizeImports"];
        assert_eq!(kinds(&["source"]), ["source.organizeImports"]);
        assert_eq!(
            kinds(&["source.organizeImports"]),
            ["source.organizeImports"]
        );
        assert_eq!(kinds(&["refactor", "source.fixAll", "sour"]), [""; 0]);
        assert_eq!(kinds(&[]).last(), kinds(&both).last());
        assert_eq!(
            kinds(&[]).last().map(String::as_str),
            Some("source.organizeImports")
        );
        // Without being asked, that is only for a place at the imports.
        let doc = read(src.to_string());
        let after = doc.range(Span::new(30, 30));
        let actions = doc.code_actions(&after, &Json::Null, &OpenFiles::default());
        assert!(actions.as_arr().is_empty(), "{actions}");
    }

    /// The file after its imports are organized, with `lib` as the module `lib` and also as `net/dns`.
    fn organized_with(lib: &str, src: &str) -> String {
        let files = [("main.kr", src), ("lib.kr", lib), ("net/dns/dns.kr", lib)];
        let server = opened(&files);
        let doc = &server.docs[&uri("main.kr")];
        let new = doc.organized_imports();
        assert_ne!(new.as_deref(), Some(src), "nothing to do");
        new.unwrap_or(src.to_string())
    }

    #[test]
    fn organizing_imports() {
        let lib = "pub fn a() {}\npub fn b() {}\npub struct C { pub n: int }\n";
        for (before, after, body) in [
            // One import for each module, with the names in order.
            (
                "import a from \"net/dns\"\nimport { b, C } from \"lib\"\nimport b as d from \"net/dns\"\nimport \"lib\"\n",
                "import \"lib\"\nimport { C, b } from \"lib\"\nimport { a, b as d } from \"net/dns\"\n",
                "a(); b(); d(); lib.a(); print(C(n: 1).n)",
            ),
            // Names that nothing uses, and imports without any left.
            (
                "import { b, C, a } from \"lib\"\nimport \"net/dns\"\nimport { a as d } from \"net/dns\"\n",
                "import { a, b } from \"lib\"\n",
                "a(); b()",
            ),
            (
                "import { b, a } from \"lib\"\n",
                "import b from \"lib\"\n",
                "b()",
            ),
            (
                "import { b } from \"lib\"\n",
                "import { b } from \"lib\"\n",
                "b()",
            ),
            // Two names for the same module are two imports.
            (
                "import \"lib\" as y\nimport \"lib\" as x\nimport \"lib\"\n",
                "import \"lib\"\nimport \"lib\" as x\nimport \"lib\" as y\n",
                "x.a(); y.a(); lib.a()",
            ),
            // Each group is sorted by itself, and the comment above it stays there.
            (
                "// About the file.\nimport \"net/dns\"\nimport \"lib\"\n\n\n// More.\nimport b from \"net/dns\"\nimport a from \"lib\"\n",
                "// About the file.\nimport \"lib\"\nimport \"net/dns\"\n\n// More.\nimport a from \"lib\"\nimport b from \"net/dns\"\n",
                "a(); b(); lib.a(); dns.a()",
            ),
            // An import with a comment keeps it, and stays as it is.
            (
                "import a from \"net/dns\"\n// Not used yet.\nimport { b, C } from \"lib\"\nimport a as d from \"lib\" // D\n",
                "import a as d from \"lib\" // D\nimport a from \"net/dns\"\n// Not used yet.\nimport { b, C } from \"lib\"\n",
                "a(); d()",
            ),
            (
                "import { b, /* it */ a } from \"net/dns\"\nimport \"lib\"\n",
                "import \"lib\"\nimport { b, /* it */ a } from \"net/dns\"\n",
                "a(); lib.a()",
            ),
            // So does one that has to stay.
            (
                "// lint: allow(unused-import)\nimport b from \"net/dns\"\nimport a from \"lib\"\n",
                "import a from \"lib\"\n// lint: allow(unused-import)\nimport b from \"net/dns\"\n",
                "a()",
            ),
            // An import that leads nowhere is a mistake of its own.
            (
                "import a from \"lib\"\nimport x from \"gone\"\nimport \"lost\"\n",
                "import x from \"gone\"\nimport \"lost\"\n",
                "",
            ),
            (
                "import a from \"net/dns\"; import b from \"lib\";\n",
                "import b from \"lib\"\nimport a from \"net/dns\"\n",
                "a(); b()",
            ),
            // A comment by itself stays by itself.
            (
                "import a from \"net/dns\"\n\n// Alone.\n\nimport b from \"net/dns\"\nimport \"lib\"\n",
                "import a from \"net/dns\"\n\n// Alone.\n\nimport \"lib\"\nimport b from \"net/dns\"\n",
                "a(); b(); lib.a()",
            ),
            (
                "// About.\nimport \"lib\"\n\n// More.\nimport b from \"net/dns\"\n",
                "// About.\n\n// More.\nimport b from \"net/dns\"\n",
                "b()",
            ),
            // Nothing is left, so the comment above doesn't move to what comes next.
            ("// About.\nimport \"lib\"\n", "// About.\n", ""),
            (
                "\u{FEFF}import \"lib\"\nimport \"net/dns\"\n",
                "\u{FEFF}",
                "",
            ),
        ] {
            let code = format!("// Starts.\nfn main() {{ {body} }}\n");
            let gap = if after == "\u{FEFF}" { "" } else { "\n" };
            let src = format!("{before}\n{code}");
            let want = format!("{after}{gap}{code}");
            assert_eq!(organized_with(lib, &src), want);
            let windows = |text: &str| text.replace('\n', "\r\n");
            assert_eq!(organized_with(lib, &windows(&src)), windows(&want));
            // There is nothing left to do.
            assert_eq!(organized_with(lib, &want), want);
        }
        // A long import gets a line for each name.
        let names = (0..12).map(|i| format!("a as number_{i:02}"));
        let names: Vec<String> = names.collect();
        let uses: String = (0..12).map(|i| format!("    number_{i:02}()\n")).collect();
        let src = format!(
            "import {{ {} }} from \"lib\"\n\nfn main() {{\n{uses}}}\n",
            names.join(", ")
        );
        let lines: String = names.iter().map(|name| format!("    {name},\n")).collect();
        let want = format!("import {{\n{lines}}} from \"lib\"\n\nfn main() {{\n{uses}}}\n");
        assert_eq!(organized_with(lib, &src), want);
        // Not while something can't be read, because a name could be used there.
        let src = "import \"net/dns\"\nimport \"lib\"\nfn main() { lib. }\n";
        assert_eq!(organized_with(lib, src), src);
    }

    /// The smallest selection is first.
    fn steps(marked: &str) -> Vec<String> {
        let (_, position, _) = open(marked);
        let reply = ask(
            marked,
            "selectionRange",
            vec![("positions", vec![position].into())],
        );
        let doc = read(marked.replacen('|', "", 1));
        let mut found = Vec::new();
        let mut step = &reply.get("result").as_arr()[0];
        while !step.is_null() {
            let range = step.get("range");
            let span = Span::new(doc.byte(range.get("start")), doc.byte(range.get("end")));
            found.push(doc.text.src[span.start..span.end].to_string());
            step = step.get("parent");
        }
        found
    }

    #[test]
    fn selecting_step_by_step() {
        for (src, want) in [
            (
                "fn f(a: int) {\n    print(a, x.b|c(1)[2] + 3)\n    print(a)\n}\n",
                &[
                    "bc",
                    "x.bc",
                    "x.bc(1)",
                    "x.bc(1)[2]",
                    "x.bc(1)[2] + 3",
                    "a, x.bc(1)[2] + 3",
                    "(a, x.bc(1)[2] + 3)",
                    "print(a, x.bc(1)[2] + 3)",
                    "print(a, x.bc(1)[2] + 3)\n    print(a)",
                    "{\n    print(a, x.bc(1)[2] + 3)\n    print(a)\n}",
                    "fn f(a: int) {\n    print(a, x.bc(1)[2] + 3)\n    print(a)\n}",
                    "fn f(a: int) {\n    print(a, x.bc(1)[2] + 3)\n    print(a)\n}\n",
                ][..],
            ),
            // A comment above belongs to what is below it.
            (
                "// One.\n\n// Two.\nstruct S {\n    // Its |size.\n    // In bytes.\n    a: [int: P?]\n}",
                &[
                    "size",
                    "// Its size.",
                    "// Its size.\n    // In bytes.",
                    "// Its size.\n    // In bytes.\n    a: [int: P?]",
                    "{\n    // Its size.\n    // In bytes.\n    a: [int: P?]\n}",
                    "struct S {\n    // Its size.\n    // In bytes.\n    a: [int: P?]\n}",
                    "// Two.\nstruct S {\n    // Its size.\n    // In bytes.\n    a: [int: P?]\n}",
                    "// One.\n\n// Two.\nstruct S {\n    // Its size.\n    // In bytes.\n    a: [int: P?]\n}",
                ],
            ),
            (
                "struct S { a: [int: |P?] }",
                &[
                    "P",
                    "P?",
                    "int: P?",
                    "[int: P?]",
                    "a: [int: P?]",
                    "{ a: [int: P?] }",
                    "struct S { a: [int: P?] }",
                ],
            ),
            // Text: a word, all of it, and then with its quotes.
            (
                "import { a, b as c } from \"net/ht|tp\"\nimport \"é😀\"",
                &[
                    "http",
                    "net/http",
                    "\"net/http\"",
                    "import { a, b as c } from \"net/http\"",
                    "import { a, b as c } from \"net/http\"\nimport \"é😀\"",
                ],
            ),
            (
                "import { a, b as |c } from \"é😀\"",
                &[
                    "c",
                    "b as c",
                    "a, b as c",
                    "{ a, b as c }",
                    "import { a, b as c } from \"é😀\"",
                ],
            ),
            (
                "fn f() { print(f\"😀 of {a} it|s\") }",
                &[
                    "its",
                    " its",
                    "😀 of {a} its",
                    "f\"😀 of {a} its\"",
                    "(f\"😀 of {a} its\")",
                    "print(f\"😀 of {a} its\")",
                    "{ print(f\"😀 of {a} its\") }",
                    "fn f() { print(f\"😀 of {a} its\") }",
                ],
            ),
            (
                "fn f() { when a { B(c, |d) { 1 } _ { 2 } } }",
                &[
                    "d",
                    "c, d",
                    "(c, d)",
                    "B(c, d)",
                    "B(c, d) { 1 }",
                    "B(c, d) { 1 } _ { 2 }",
                    "{ B(c, d) { 1 } _ { 2 } }",
                    "when a { B(c, d) { 1 } _ { 2 } }",
                    "{ when a { B(c, d) { 1 } _ { 2 } } }",
                    "fn f() { when a { B(c, d) { 1 } _ { 2 } } }",
                ],
            ),
            // Code with a mistake still has its brackets.
            (
                "fn f() { g(a, |b }",
                &["b", "g(a, b", "{ g(a, b }", "fn f() { g(a, b }"],
            ),
            // Text over several lines has three quotes on each side.
            (
                "let a = \"\"\"\n    one t|wo\n    three\n    \"\"\"",
                &[
                    "two",
                    "one two\n    three",
                    "\"\"\"\n    one two\n    three\n    \"\"\"",
                    "let a = \"\"\"\n    one two\n    three\n    \"\"\"",
                ],
            ),
            ("let a = |\"\"", &["\"\"", "let a = \"\""]),
            (
                "fn f( { (a |b) }",
                &["b", "a b", "(a b)", "{ (a b) }", "fn f( { (a b) }"],
            ),
            ("|", &[""]),
            ("a  |  b", &["a    b"]),
        ] {
            assert_eq!(steps(src), want, "{src}");
        }
    }

    /// There is one answer for each place, and it isn't too deep for an editor.
    #[test]
    fn selecting_in_a_long_sum() {
        // Without optimization, the stack of a test is too small for this. The server has a larger one.
        let test = thread::Builder::new().stack_size(STACK_SIZE);
        let test = test.spawn(select_in_a_long_sum).expect("a thread");
        test.join().expect("the right steps");
    }

    fn select_in_a_long_sum() {
        let doc = read(format!("fn f() {{ print({}1) }}", "1 + ".repeat(300)));
        let places = [10, 16, 600].map(|at| doc.text.position(at));
        for place in places {
            let mut step = &doc.selection(doc.byte(&place));
            let mut count = 0;
            while !step.is_null() {
                (step, count) = (step.get("parent"), count + 1);
            }
            assert!(count <= MAX_STEPS, "{count}");
        }
        let count = steps(&format!("fn f() {{ print(|{}1) }}", "1 + ".repeat(300))).len();
        assert_eq!(count, MAX_STEPS);
    }

    /// The names of the types that a place leads to.
    fn types_of(marked: &str) -> Vec<String> {
        let reply = ask(marked, "typeDefinition", Vec::new());
        let doc = read(marked.replacen('|', "", 1));
        let found = match reply.get("result") {
            Json::Arr(all) => all.clone(),
            Json::Null => Vec::new(),
            one => vec![one.clone()],
        };
        let name = |place: &Json| {
            let range = place.get("range");
            let span = Span::new(doc.byte(range.get("start")), doc.byte(range.get("end")));
            doc.text.at(span).to_string()
        };
        found.iter().map(name).collect()
    }

    #[test]
    fn going_to_the_type() {
        let start = "struct A { b: B, bs: [B]?, n: int, f: fn(&B) -> C, g: fn(A) }\nstruct B { n: int }\n\
            enum C {\n    X(B)\n    Y\n\n    fn next(&self) -> C { return C.Y }\n}\n\
            struct Box[T] {\n    item: T\n\n    fn get(self) -> T { return self.item }\n}\n\
            struct Bad { n: int }\n\
            fn load(a: &A) -> B? fails Bad { fail Bad(n: a.n) }\n\
            fn save() -> int fails Bad { return 1 }\n\
            fn same[T](x: T) -> T fails Bad { return x }\n\
            fn any[T]() -> T { while true {} }\n\
            fn id[T](x: T) -> T { return x }\n";
        for (line, want) in [
            // A variable, and everything on the way to a field.
            ("print(|a.b.n)", &["A"][..]),
            ("print(a.|b.n)", &["B"]),
            ("print(a.b.|n)", &[]),
            ("print(a.|bs else [])", &["B"]),
            ("let |v = [a.b.n: &a]", &["A"]),
            ("let |v = [\"a\": Box(item: 1)]", &["Box"]),
            ("for |x in &a.bs else [] { print(x.n) }", &["B"]),
            ("let |v = 1..2", &[]),
            // A call leads to what it returns, and to its error if that says more.
            ("let v = |load(&a) else { return }", &["B"]),
            ("let v = load|(&a) else { return }", &["B"]),
            ("let v = |save() else 1", &["Bad"]),
            ("let v = |same(a.b) else { return }", &["B"]),
            ("let v = save() else |e { print(e.n); return }", &["Bad"]),
            ("print(|a.f)", &["A"]),
            ("print(a.|f)", &["C"]),
            ("print(a.|g)", &["A"]),
            // What is in place of a `T` is known in a call.
            ("print(Box(item: a.b).|get().n)", &["B"]),
            ("print(Box(item: a.b).get|().n)", &["B"]),
            ("print(Box(item: a.b).|item.n)", &["B"]),
            ("print(|id(a.b).n)", &["B"]),
            ("let v: C = |any()", &["C"]),
            ("let v: C = any(|)", &["C"]),
            ("let v = |id", &[]),
            // Types and variants.
            ("let v: [|B] = []", &["B"]),
            ("let v = |C.Y", &["C"]),
            ("let v = C.|Y", &["C"]),
            ("let v = C.Y.|next().next()", &["C"]),
            ("when C.Y { |X(b) { print(b.n) } _ {} }", &["C"]),
            ("when C.Y { X(|b) { print(b.n) } _ {} }", &["B"]),
            // Any other value: the brackets of a list, or the word between two values.
            ("let v = |[a.b]", &["B"]),
            ("let v = a.n > 1 |? C.Y : C.Y", &["C"]),
            ("let v = |when a.n { _ { C.Y } }", &["C"]),
            // Between two lines, or in front of one, there is no value.
            ("let v = when a.n { _ { let w = 1;| C.Y } }", &[]),
            ("let v = when a.n { _ { |let w = 1; C.Y } }", &[]),
            ("print(|\"a\", 1)", &[]),
            ("a.bs.|len()", &[]),
            ("|print(a)", &[]),
        ] {
            let src = format!("{start}fn main(a: A) {{\n    {line}\n}}\n");
            assert_eq!(types_of(&src), want, "{line}");
        }
        assert_eq!(types_of("struct A { n: int, |b: [int: A] }"), ["A"]);
        assert_eq!(
            types_of("struct A {\n    n: int\n\n    fn f(&|self) {}\n}"),
            ["A"]
        );
        assert_eq!(
            types_of("struct A {}\nstruct B {}\nfn f(|m: [A: B]) {}"),
            ["A", "B"]
        );
        assert_eq!(types_of("struct A {}\nfn f(|m: [A: [A]]) {}"), ["A"]);
        assert_eq!(types_of("fn f[T](x: |T) {}"), [""; 0]);
        assert_eq!(types_of("import A from \"a\"\nfn f(|x: A) {}"), [""; 0]);
    }

    #[test]
    fn going_to_a_type_in_another_file() {
        let server = &mut opened(&PROGRAM);
        for (path, at, want) in [
            ("main.kr", ("let ", "client"), &["web.kr:2"][..]),
            ("main.kr", ("get(&", "client"), &["web.kr:2"]),
            ("main.kr", ("import ", "Client"), &["web.kr:2"]),
            ("main.kr", ("Headers, ", "Cookie"), &["web.kr:20"]),
            ("main.kr", ("let ", "jar"), &["web.kr:20"]),
            (
                "main.kr",
                ("when page.", "status"),
                &["net/http/status.kr:1"],
            ),
            ("main.kr", ("http.Status.", "Ok"), &["net/http/status.kr:1"]),
            ("main.kr", ("let page = ", "http"), &[]),
            ("main.kr", ("from \"", "web"), &[]),
        ] {
            let reply = ask_in(server, path, at, "typeDefinition", &[]);
            assert_eq!(places_in(&reply), want, "{path}: {at:?}");
        }
    }

    #[test]
    fn formatting_is_one_small_edit() {
        let src = "fn main() {\n    print(\"é\" ,1)\n}\n|";
        let reply = ask(src, "formatting", Vec::new());
        let edits = reply.get("result");
        assert_eq!(edits.as_arr().len(), 1);
        assert_eq!(edited(src, edits), "fn main() {\n    print(\"é\", 1)\n}\n");
        assert!(
            ask("fn main( {|", "formatting", Vec::new())
                .get("result")
                .is_null()
        );
    }

    #[test]
    fn formatting_a_selection() {
        let src = "fn  f() {\n  print( \"é\" ,1);print(2)\n\n\n  g( )  \n}\n\nfn  g() {}\n";
        let position = |line: usize, character: usize| {
            Json::obj([("line", line.into()), ("character", character.into())])
        };
        let format = |src: &str, start: Json, end: Json| {
            let range = Json::obj([("start", start), ("end", end)]);
            let reply = ask(
                &format!("{src}|"),
                "rangeFormatting",
                vec![("range", range)],
            );
            let edits = reply.get("result").clone();
            (!edits.is_null()).then(|| edited(src, &edits))
        };
        let line = src.replace(
            "  print( \"é\" ,1);print(2)",
            "    print(\"é\", 1)\n    print(2)",
        );
        // A part of a line stands for all of it. Whole lines end at the start of the next one.
        assert_eq!(
            format(src, position(1, 5), position(1, 9)),
            Some(line.clone())
        );
        assert_eq!(format(src, position(1, 0), position(2, 0)), Some(line));
        let all = "fn f() {\n    print(\"é\", 1)\n    print(2)\n\n    g()\n}\n\nfn g() {}\n";
        assert_eq!(
            format(src, position(0, 0), position(9, 0)),
            Some(all.to_string())
        );
        assert_eq!(
            format(all, position(0, 0), position(9, 0)),
            Some(all.to_string())
        );
        assert_eq!(format("fn f( {\n", position(0, 0), position(0, 1)), None);
    }

    #[test]
    fn semantic_tokens_are_relative() {
        let reply = ask(
            "|fn f(a: int) {\n    print(a)\n}",
            "semanticTokens/full",
            Vec::new(),
        );
        let data: Vec<_> = reply
            .get("result")
            .get("data")
            .as_arr()
            .iter()
            .map(Json::as_usize)
            .collect();
        let want = [0, 3, 1, 4, 0, 0, 2, 1, 5, 0, 1, 10, 1, 5, 0];
        assert_eq!(data, want.map(Some));
    }

    /// Editors have a colour of their own for constants, which are variables that are `readonly`.
    #[test]
    fn semantic_tokens_of_constants() {
        let src = "|const A: int = 1\nfn main() {\n    let b = A\n    print(b)\n}";
        let reply = ask(src, "semanticTokens/full", Vec::new());
        let data = reply.get("result").get("data");
        let data: Vec<_> = data.as_arr().iter().filter_map(Json::as_usize).collect();
        let marks: Vec<_> = data.chunks(5).map(|m| (m[3], m[4])).collect();
        assert_eq!(marks, [(6, 1), (4, 0), (6, 0), (6, 1), (6, 0)]);
        assert_eq!(
            capabilities()
                .get("capabilities")
                .get("semanticTokensProvider")
                .get("legend")
                .get("tokenModifiers"),
            &vec!["readonly".into()].into()
        );
    }

    #[test]
    fn the_outline_nests_fields() {
        let reply = ask(
            &format!("|{TYPES}fn main() {{}}"),
            "documentSymbol",
            Vec::new(),
        );
        let items = reply.get("result").as_arr();
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].get("children").as_arr().len(), 2);
    }

    /// The names in the outline, as `User` and `User.name`.
    fn outlined(doc: &Doc) -> Vec<String> {
        fn add(items: &Json, before: &str, all: &mut Vec<String>) {
            for item in items.as_arr() {
                let name = format!("{before}{}", item.get("name").as_str().expect("a name"));
                add(item.get("children"), &format!("{name}."), all);
                all.push(name);
            }
        }
        let mut all = Vec::new();
        add(&doc.outline(), "", &mut all);
        all.sort();
        all
    }

    /// One unfinished line can't hide the rest of the file.
    #[test]
    fn the_outline_stays_while_typing() {
        const LINES: [&str; 24] = [
            "for k, ",
            "for k, v in ",
            "foo.",
            "foo(",
            "foo(a, ",
            "foo)",
            "[",
            "]",
            "(",
            "{",
            "}",
            "let x = ",
            "let ",
            "if ",
            "if a {",
            "} else {",
            "fn ",
            "struct ",
            "enum ",
            "x: ",
            "\"",
            "when a {",
            "pub ",
            "= ",
        ];
        let files = [METHODS_SRC, include_str!("../examples/showcase.kr")];
        let mut changed = 0;
        for src in files {
            let all = outlined(&read(src.to_string()));
            let lines: Vec<&str> = src.lines().collect();
            for (at, line) in lines.iter().enumerate() {
                let indent = &line[..line.len() - line.trim_start().len()];
                for typed in LINES {
                    // Only a function can have these.
                    if ["} else {", "if a {", "when a {"].contains(&typed) && indent.len() < 8 {
                        continue;
                    }
                    let new = format!("{indent}{typed}");
                    let after = [&lines[..at], &[&new], &lines[at..]].concat().join("\n");
                    let left = outlined(&read(after.clone()));
                    let lost = all.iter().filter(|name| !left.contains(name)).count();
                    // The line can become a part of the one after it, as in `fn` before `x: int`.
                    assert!(lost <= 1, "{lost} lost:\n{after}");
                    changed += 1;
                }
            }
        }
        assert!(changed > 1500, "{changed}");
    }

    /// The same for the types of a file that was left unfinished.
    #[test]
    fn other_files_can_be_unfinished() {
        let lib = "pub struct Lib {\n    pub n: int\n\n    // Makes one.\n    pub fn new() -> Lib { return Lib(n: 1) }\n\n    x:\n\n    // Says more.\n    pub fn more(&self) -> [int] { return [] }\n}\n";
        let main = "import Lib from \"lib\"\n\nfn main() {\n    let a = Lib.new()\n    let b = a.more()\n    print(b)\n}\n";
        for (lib, is_whole) in [
            (lib.to_string(), false),
            (lib.replace("    x:\n", ""), true),
        ] {
            let mut server = opened(&[("lib.kr", &lib), ("main.kr", main)]);
            let doc = &server.docs[&uri("main.kr")];
            assert!(with_types(doc).contains("let b: [int] = a.more()"), "{lib}");
            assert_eq!(errors_in(&server, "main.kr").len(), usize::from(!is_whole));
            // Every place in that file is still right.
            let reply = ask_in(&mut server, "main.kr", ("a.", "more"), "definition", &[]);
            let line = lib
                .lines()
                .position(|l| l.contains("fn more"))
                .expect("a line");
            assert_eq!(places_in(&reply), [format!("lib.kr:{}", line + 1)]);
            let reply = ask_in(&mut server, "main.kr", ("a.", "more"), "hover", &[]);
            let shown = reply.get("result").get("contents").get("value").clone();
            assert!(
                shown.as_str().expect("a text").ends_with("Says more."),
                "{shown}"
            );
            let extra = [("newName", "less")];
            let reply = ask_in(&mut server, "main.kr", ("a.", "more"), "rename", &extra);
            assert_eq!(reply.get("error").is_null(), is_whole, "{reply}");
        }
    }

    /// Everything else keeps its place when a file with mistakes is read again.
    #[test]
    fn brackets_that_are_missing() {
        for (src, want) in [
            ("fn a() { f(1 }", "fn a() { f(1 }"),
            (
                "fn a() {\n    f(1\n    g[\n}",
                "fn a() {\n    f(1)\n    g[]\n}",
            ),
            ("fn a() {\n    f(g[1, \n}", "fn a() {\n    f(g[1,])\n}"),
            ("fn a() {\n    f)\n    g]\n}", "fn a() {\n    f\n    g\n}"),
            (
                "fn a() {\n    if b {\n    c\n}\nfn d() {}",
                "fn a() {\n    if b {}\n    c\n}\nfn d() {}",
            ),
            (
                "struct S {\n    fn a() {\n\n    fn b() {\n    }\n}",
                "struct S {\n    fn a() {}\n\n    fn b() {\n    }\n}",
            ),
            (
                "fn a() {\n    b\n    }\n}\nfn d() {}",
                "fn a() {\n    b\n    }\n\nfn d() {}",
            ),
            // These are all there, so it doesn't matter how the lines start.
            (
                "fn a() {\nif b {\nc\n    }\n  }",
                "fn a() {\nif b {\nc\n    }\n  }",
            ),
        ] {
            let text = Text::new(String::new(), src.to_string(), 0);
            let found = balanced(&text, src);
            let words = |tokens: &[Token]| -> Vec<TokenKind> {
                tokens.iter().map(|t| t.kind.clone()).collect()
            };
            let is_word = |t: &&Token| t.span.start < t.span.end && t.kind != TokenKind::Newline;
            if src.starts_with("fn a() { f(1 }") {
                // The end of the line is after the `}` here.
                assert_eq!(
                    found.iter().filter(|t| t.kind == TokenKind::RParen).count(),
                    2
                );
                continue;
            }
            assert_eq!(
                words(&found),
                words(&lexer::lex(want).expect("lexes")),
                "{src}"
            );
            for token in found.iter().filter(is_word) {
                let real = lexer::lex_with_recovery(src).0;
                assert!(real.contains(token), "{token:?} in {src}");
            }
        }
    }

    /// The lines where something can be folded, with what is left of them.
    fn folded(src: &str) -> Vec<(usize, usize, String)> {
        let folds = read(src.to_string()).folds();
        let number = |fold: &Json, name: &str| fold.get(name).as_usize().expect("a line") + 1;
        let kind = |fold: &Json| fold.get("kind").as_str().unwrap_or_default().to_string();
        let folds = folds.as_arr().iter();
        folds
            .map(|f| (number(f, "startLine"), number(f, "endLine"), kind(f)))
            .collect()
    }

    #[test]
    fn lines_that_can_be_folded() {
        let own = |all: &[(usize, usize, &str)]| -> Vec<(usize, usize, String)> {
            all.iter()
                .map(|&(a, b, kind)| (a, b, kind.to_string()))
                .collect()
        };
        for (src, want) in [
            ("fn main() {\n    print(1)\n}", &[(1, 2, "")][..]),
            // Nothing is left between the brackets, or on a line of its own.
            ("fn main() {\n}", &[]),
            ("fn main() { print(1) }", &[]),
            (
                "fn f(\n    a: int,\n    b: int,\n) {\n    print(a)\n}",
                &[(1, 3, ""), (4, 5, "")],
            ),
            (
                "fn main() {\n    if a {\n        b()\n    } else {\n        c()\n    }\n}",
                &[(1, 6, ""), (2, 3, ""), (4, 5, "")],
            ),
            // One line can only have one, so that's the largest.
            (
                "let a = f([\n    1,\n    2,\n], 3,\n    4,\n)",
                &[(1, 5, "")],
            ),
            ("// a\n// b\n\n// c\nfn f() {}", &[(1, 2, "comment")]),
            ("\u{FEFF}// a\n// b\nfn f() {}", &[(1, 2, "comment")]),
            ("/* a\n\nb */\nfn f() {}", &[(1, 3, "comment")]),
            (
                "struct S {\n    a: int // one\n    // two\n    b: int\n}",
                &[(1, 4, "")],
            ),
            (
                "struct S {\n    // one\n    // two\n    b: int\n}",
                &[(1, 4, ""), (2, 3, "comment")],
            ),
            (
                "import \"a\"\nimport \"b\"\n\nimport \"c\"\n\nfn f() {}",
                &[(1, 4, "imports")],
            ),
            ("import \"a\"\nfn f() {}", &[]),
            (
                "import {\n    a,\n    b,\n} from \"c\"\nfn f() {}",
                &[(1, 4, "imports")],
            ),
            // While something is typed, the rest can still be folded.
            (
                "fn a() {\n    f(\n    g()\n}\nfn b() {\n    c)\n}",
                &[(1, 3, ""), (5, 6, "")],
            ),
            // A `)` can't close something outside of its `{`.
            (
                "fn a() {\n    f(\n    if b {\n        c)\n        d\n    }\n}",
                &[(1, 6, ""), (3, 5, "")],
            ),
            // The line with the last quotes stays, like one with a bracket.
            (
                "let a = \"\"\"\n    b\n    c\n    \"\"\"\nlet d = f\"\"\"\n    b\n    \"\"\"",
                &[(1, 3, ""), (5, 6, "")],
            ),
            ("", &[]),
        ] {
            assert_eq!(folded(src), own(want), "{src}");
        }
    }

    /// The program the way an editor shows it, with the types in it.
    fn with_types(doc: &Doc) -> String {
        let hints = doc.type_hints(&Json::Null, true);
        let edit = |hint: &Json| {
            let at = hint.get("position");
            Json::obj([
                (
                    "range",
                    Json::obj([("start", at.clone()), ("end", at.clone())]),
                ),
                ("newText", hint.get("label").clone()),
            ])
        };
        let edits: Vec<Json> = hints.as_arr().iter().map(edit).collect();
        changed(&doc.text.src, &edits.into())
    }

    #[test]
    fn types_of_variables_are_shown() {
        const START: &str = "struct User { name: str, age: int }\nstruct Box[T] {\n    val: T\n\n    fn new(val: T) -> Box[T] { return Box(val: val) }\n}\nenum Shape { Dot, Line(n: int) }\nfn all(n: int) -> [User] { return [] }\nfn maybe(n: int) -> User? { return none }\n";
        for (line, want) in [
            ("let a = all(1)", "let a: [User] = all(1)"),
            ("let mut a = all(1)", "let mut a: [User] = all(1)"),
            (
                "let a = maybe(1) else { return }",
                "let a: User = maybe(1) else { return }",
            ),
            ("let a = maybe(1)", "let a: User? = maybe(1)"),
            ("let a = all(1).len()", "let a: usize = all(1).len()"),
            ("let a = 1 + 2", "let a: int = 1 + 2"),
            ("let a = [1, 2]", "let a: [int] = [1, 2]"),
            ("let a = \"b\".copy()", "let a: str = \"b\".copy()"),
            ("let a = maybe", "let a: fn(int) -> User? = maybe"),
            ("let a = Box(val: 1)", "let a: Box[int] = Box(val: 1)"),
            ("let a = Box.new(1)", "let a: Box[int] = Box.new(1)"),
            ("let _a = all(1)", "let _a: [User] = all(1)"),
            ("let a = 1 > 2 ? 1 : 2", "let a: int = 1 > 2 ? 1 : 2"),
            ("let a = \"b\" == \"c\"", "let a: bool = \"b\" == \"c\""),
            (
                "let a = f\"b\" == f\"{1}\"",
                "let a: bool = f\"b\" == f\"{1}\"",
            ),
            ("let a = f\"b\".len()", "let a: usize = f\"b\".len()"),
            ("let a =\n        all(1)", "let a: [User] ="),
            // These show what they are.
            ("let a = 1", ""),
            ("let a = -1.5", ""),
            ("let a = \"b\"", ""),
            ("let a = f\"b{1}\"", ""),
            ("let a = f\"b{f\"{1}\"}{2}\"", ""),
            ("let a =\n        1", ""),
            ("let a =\n\n        \"b\"", ""),
            ("let a =\n        f\"b\"", ""),
            ("let a =\n        User(name: str(\"b\"), age: 1)", ""),
            ("let a = 'b'", ""),
            ("let a = true", ""),
            ("let a: [int] = []", ""),
            ("let a = User(name: str(\"b\"), age: 1)", ""),
            ("let a = Shape.Dot", ""),
            ("let a = Shape.Line(n: 1)", ""),
            ("let a = Box[int](val: 1)", ""),
            ("let a = Box[int].new(1)", ""),
            ("let a = 1 as u8", ""),
            // Nobody can use this one, and these have no type that can be written.
            ("let _ = all(1)", ""),
            ("let a = 0..3", ""),
            ("let a = none", ""),
            ("let a = nope()", ""),
            // Someone still has to write the rest.
            ("let a = User", ""),
            ("let a = Box[int]", ""),
            ("let a = lib", ""),
            ("let a = ", ""),
            ("let a", ""),
            ("let ", ""),
        ] {
            let src = format!("import \"lib\"\n{START}fn main() {{\n    {line}\n}}\n");
            let line = line.lines().next().unwrap_or_default();
            let want = if want.is_empty() { line } else { want };
            let after = with_types(&read(src));
            assert_eq!(
                after.lines().nth(11),
                Some(&format!("    {want}")[..]),
                "{line}"
            );
        }
        // Only the part that is shown.
        let doc = read(
            "fn main() {\n    let a = 1 + 1\n    let b = 1 + 1\n    let c = 1 + 1\n}\n".to_string(),
        );
        let position = |line: usize, column: usize| {
            Json::obj([("line", line.into()), ("character", column.into())])
        };
        let range = Json::obj([("start", position(2, 0)), ("end", position(3, 0))]);
        let hints = doc.type_hints(&range, true);
        assert_eq!(hints.as_arr().len(), 1);
        assert_eq!(
            hints.as_arr()[0].get("position").get("line").as_usize(),
            Some(2)
        );
    }

    #[test]
    fn long_types_are_shortened() {
        let long = "fn(first: [str: [int]], second: [str: [int]]) -> [str: [int]]";
        let src = format!("fn f(a: {long}) {{\n    let b = a\n}}\n");
        let hints = read(src).type_hints(&Json::Null, true);
        let hint = &hints.as_arr()[0];
        assert_eq!(
            hint.get("label").as_str(),
            Some(": fn(first: [str: [int]], second: [str: [i…")
        );
        assert_eq!(hint.get("tooltip").as_str(), Some(long));
        let edit = &hint.get("textEdits").as_arr()[0];
        assert_eq!(edit.get("newText").as_str(), Some(&format!(": {long}")[..]));
    }

    /// The hints on `let`. In a loop, there is no way to write a type.
    fn hints_with_edits(doc: &Doc) -> Vec<Json> {
        let hints = doc.type_hints(&Json::Null, true);
        let is_let = |hint: &&Json| {
            let at = doc.byte(hint.get("position"));
            let in_loop = doc.is_in_loop(doc.tokens.partition_point(|t| t.span.start < at));
            assert!(!in_loop || hint.get("textEdits").is_null());
            !in_loop
        };
        hints.as_arr().iter().filter(is_let).cloned().collect()
    }

    /// Writing the types in the program changes nothing, so they are the ones the compiler finds.
    #[test]
    fn types_that_are_shown_can_be_written() {
        let files = [
            include_str!("../tests/programs/methods_run.txt"),
            include_str!("../tests/programs/values_run.txt"),
            include_str!("../tests/programs/generics_run.txt"),
            include_str!("../tests/programs/functions_run.txt"),
            include_str!("../tests/programs/closing_run.txt"),
            include_str!("../tests/programs/loops_run.txt"),
            include_str!("../tests/programs/struct_keys_run.txt"),
            include_str!("../tests/programs/pointer_equality_run.txt"),
            include_str!("../tests/programs/numbers_read_run.txt"),
            include_str!("../tests/programs/defaults_run.txt"),
            include_str!("../tests/programs/equality_run.txt"),
            include_str!("../tests/programs/taken_run.txt"),
            include_str!("../tests/programs/moved_run.txt"),
            include_str!("../tests/programs/lists_run.txt"),
            include_str!("../tests/programs/bytes_run.txt"),
            include_str!("../tests/programs/slices_run.txt"),
            include_str!("../tests/programs/text_run.txt"),
            include_str!("../tests/programs/quoted_run.txt"),
            include_str!("../tests/programs/patterns_run.txt"),
            include_str!("../tests/programs/optional_run.txt"),
            include_str!("../tests/programs/else_run.txt"),
            include_str!("../tests/programs/letters_run.txt"),
            include_str!("../tests/programs/ranges_run.txt"),
            include_str!("../tests/programs/bytes_text_run.txt"),
            include_str!("../tests/programs/fields_run.txt"),
        ];
        let mut all = crate::analysis::tests::library();
        let programs = files.into_iter().flat_map(crate::checker::tests::programs);
        all.extend(programs.map(|(name, src, _)| (name.to_string(), src)));
        let mut written = 0;
        for (name, src) in all {
            let doc = read(src);
            // Long ones are cut off, so the edits are what counts.
            let hints = hints_with_edits(&doc);
            let edits = hints.iter().flat_map(|h| h.get("textEdits").as_arr());
            let edits: Vec<Json> = edits.cloned().collect();
            // What `label[int]` returns is `from` an `int`, and nobody can write that.
            let unwritten = usize::from(name == "function_types_in_generic_code");
            assert_eq!(edits.len() + unwritten, hints.len(), "{name}");
            written += edits.len();
            let edits = Json::from(edits);
            let real = changed(&doc.text.src, &edits);
            for (hint, edit) in hints.iter().zip(edits.as_arr()).filter(|_| unwritten == 0) {
                let (label, text) = (hint.get("label").as_str(), edit.get("newText").as_str());
                assert!(
                    label == text || !hint.get("tooltip").is_null(),
                    "{name}: {text:?}"
                );
            }
            let tokens = lexer::lex(&real).expect("lexes");
            let program =
                parser::parse(&tokens).unwrap_or_else(|e| panic!("{name}: {e:?}\n{real}"));
            if let Err(e) = crate::checker::check(&program) {
                let line = |span: Span| real[..span.start].matches('\n').count();
                let shown = |span: Span| real.lines().nth(line(span)).unwrap_or_default().trim();
                let e: Vec<_> = e.iter().map(|e| (&e.message, shown(e.span))).collect();
                panic!("{name}: {e:#?}");
            }
        }
        assert!(written > 500, "{written}");
    }

    /// A `T` can become a type that has nothing to lend, and then no `from` can name it. So for many
    /// function types, a type can be written here exactly when the compiler takes it.
    #[test]
    fn borrows_of_function_types_can_be_written() {
        const START: &str = "struct View { text: &str }\nstruct Name { text: str }\nstruct Pair[T] { first: T, second: &str }\nstruct Out { to: &mut [&str] }\nstruct Chain { next: [Chain], n: &int }\nenum Ref { Text(t: &str), Num(n: int) }\n";
        const ARGS: [&str; 18] = [
            "int",
            "i64",
            "bool",
            "str",
            "&str",
            "&int",
            "&i64",
            "&mut int",
            "View",
            "Name",
            "&Name",
            "Ref",
            "Out",
            "&Out",
            "[&str]",
            "Pair[int]",
            "fn(&str) -> int",
            "Chain",
        ];
        let sources = [
            ("a: T, b: &str", "a, b", "b"),
            ("a: &T, b: &str", "a, b", "b"),
            ("a: Pair[T], b: &str", "a.first, b", "b"),
            ("a: &Pair[T], b: &str", "a.first, a.second", "a.second"),
            ("a: [str: T], b: &str", "a, b", "b"),
            ("a: T, b: View", "a, b.text", "b.text"),
            ("a: T, b: Ref", "a, b", "\"\""),
            ("a: T, b: &int", "a, b", "b"),
            ("a: &[T], b: &int", "a, b", "b"),
        ];
        let compiles = |src: &str| {
            let tokens = lexer::lex(src).expect("lexes");
            let program = parser::parse(&tokens).unwrap_or_else(|e| panic!("{e:?}\n{src}"));
            crate::checker::check(&program).is_ok()
        };
        let (mut can, mut not, mut wrong) = (0, 0, Vec::new());
        let mut compare = |src: String| {
            // Some of these make no sense for any type.
            if !compiles(&src) {
                return;
            }
            let doc = read(src);
            let hints = doc.type_hints(&Json::Null, true);
            let [hint] = hints.as_arr() else {
                panic!("one hint for {}", doc.text.src);
            };
            let ty = hint.get("tooltip").as_str().map(|ty| format!(": {ty}"));
            let ty = ty.unwrap_or_else(|| hint.get("label").as_str().expect("a type").to_string());
            let real = doc.text.src.replacen("let g", &format!("let g{ty}"), 1);
            let (ours, real) = (!hint.get("textEdits").is_null(), compiles(&real));
            *(if real { &mut can } else { &mut not }) += 1;
            if ours != real {
                wrong.push(format!("{ty} is {real}, and not {ours}"));
            }
        };
        for arg in ARGS {
            for (params, from, value) in sources {
                let ty = if from.ends_with('b') && params.ends_with("&int") {
                    "&int"
                } else {
                    "&str"
                };
                let main = format!("fn main() {{\n    let g = f[{arg}]\n}}\n");
                compare(format!(
                    "{START}fn f[T]({params}) -> {ty} from {from} {{ return {value} }}\n{main}"
                ));
                // The same inside a function that has a type parameter of its own.
                let own = arg.replace("int", "U");
                let main =
                    format!("fn h[U]() {{\n    let g = f[{own}]\n}}\nfn main() {{ h[int]() }}\n");
                compare(format!(
                    "{START}fn f[T]({params}) -> {ty} from {from} {{ return {value} }}\n{main}"
                ));
            }
            for (params, body) in [
                ("a: &mut [&str] from b, c, b: &str, c: T", "a.push(b)"),
                ("a: Out from b, c, b: &str, c: T", "a.to.push(b)"),
                ("a: &mut [T] from b, b: T", "a.push(b)"),
                ("a: &mut Pair[T] from b, b: &str", "a.second = b"),
                ("a: T from b, b: &str", ""),
            ] {
                let main = format!("fn main() {{\n    let g = f[{arg}]\n}}\n");
                compare(format!("{START}fn f[T]({params}) {{ {body} }}\n{main}"));
            }
        }
        let mut each = |start: &str, line: &str| {
            compare(format!(
                "{START}{start}\nfn main() {{\n    let g = {line}\n}}\n"
            ));
        };
        each("fn f(v: View) -> &str from v { return v.text }", "f");
        each("fn f(v: View) -> &str from v.text { return v.text }", "f");
        each("fn f(r: Ref) -> &str from r { return \"\" }", "f");
        each("fn f(c: Chain) -> &int from c { return c.n }", "f");
        each(
            "fn f(a: &str, b: &str) -> int fails &str from b { fail b }",
            "f",
        );
        assert!(wrong.is_empty(), "{}\n{}", wrong.len(), wrong.join("\n"));
        assert!(can > 100 && not > 50, "{can} and {not}");
    }

    /// The same with types of other modules. The ones that have no name here can't be written.
    #[test]
    fn types_of_other_modules_can_be_written() {
        const FAR: &str = "=== far\n--- main.kr\nimport \"web\"\nimport Side as Edge from \"web\"\n\nfn main() {\n    let a = web.open(1)\n    let b = a.next()\n    let c = [Edge.Left]\n    print(b.port, c.len())\n}\n--- web.kr\nimport \"far\"\n\npub struct Client {\n    pub port: int\n\n    pub fn next(&self) -> far.Port { return far.Port(port: 1) }\n}\npub enum Side { Left, Right }\npub fn open(port: int) -> Client { return Client(port: port) }\n--- far.kr\npub struct Port { pub port: int }\n";
        let (mut written, mut unnamed) = (0, 0);
        let mut all = programs_in(include_str!("../tests/programs/modules_run.txt"));
        all.extend(programs_in(include_str!(
            "../tests/programs/loops_modules_run.txt"
        )));
        all.extend(programs_in(include_str!(
            "../tests/programs/traits_modules_run.txt"
        )));
        all.extend(programs_in(FAR));
        for (name, files, _) in all {
            let server = open_all(&files);
            for (i, (path, src)) in files.iter().enumerate() {
                let hints = hints_with_edits(&server.docs[&uri(path)]);
                let hints = hints.iter();
                let (can, not): (Vec<&Json>, Vec<&Json>) =
                    hints.partition(|h| !h.get("textEdits").is_null());
                unnamed += not.len();
                written += can.len();
                let edits = can.iter().flat_map(|h| h.get("textEdits").as_arr());
                let edits: Vec<Json> = edits.cloned().collect();
                let mut after = files.clone();
                after[i].1 = changed(src, &edits.into());
                let server = open_all(&after);
                for (path, _) in &after {
                    assert_eq!(errors_in(&server, path), [""; 0], "{name}: {}", after[i].1);
                }
            }
        }
        // `far` isn't imported in the first file, so `b` has a type without a name there.
        assert!(written > 20 && unnamed == 1, "{written} and {unnamed}");
    }

    /// A loop calls `next` by itself, and `==` calls `equals`. They only do that with these names.
    #[test]
    fn names_that_have_a_meaning() {
        const LIB: &str = "pub struct Down {\n    pub n: int\n    pub fn next(&mut self) -> int? { return none }\n    pub fn more(&self) -> int { return 1 }\n    fn equals(&self, other: &Down) -> bool { return self.n == other.n }\n}\npub fn down() -> Down { return Down(n: 1) }\n";
        const MAIN: &str = "import \"lib\"\n\nstruct Node { next: int, equals: int }\n\nfn main() {\n    let node = Node(next: 1, equals: 2)\n    print(node.next, node.equals, lib.down() == lib.down())\n    for x in lib.down() { print(x) }\n}\n";
        let rename =
            |main: &str, file: &str, at: (&str, &str), new: &str| -> Result<usize, String> {
                let mut server = opened(&[("lib.kr", LIB), ("main.kr", main)]);
                let reply = ask_in(&mut server, file, at, "rename", &[("newName", new)]);
                match reply.get("error").get("message").as_str() {
                    Some(error) => Err(error.to_string()),
                    None => {
                        let Json::Obj(files) = reply.get("result").get("changes") else {
                            panic!("{reply}");
                        };
                        Ok(files.iter().map(|(_, edits)| edits.as_arr().len()).sum())
                    }
                }
            };
        let kept = |name: &str, why: &str| -> Result<usize, String> {
            Err(format!("`{name}` has to keep this name, because {why}"))
        };
        let looped_in = |line: usize| {
            let why = format!("the loop on line {line} of main.kr calls it");
            Json::from(kept("next", &why).unwrap_err())
        };
        let looped = kept("next", "the loop on line 8 of main.kr calls it");
        assert_eq!(rename(MAIN, "lib.kr", ("fn ", "next"), "step"), looped);
        let equals = kept("equals", "`==` uses it");
        assert_eq!(rename(MAIN, "lib.kr", ("fn ", "equals"), "same"), equals);
        // A field can have any name.
        assert_eq!(rename(MAIN, "main.kr", ("{ ", "next"), "after"), Ok(3));
        assert_eq!(rename(MAIN, "main.kr", (", ", "equals"), "same"), Ok(3));
        assert_eq!(rename(MAIN, "main.kr", ("{ ", "next"), "after"), Ok(3));
        let taken = Err("`equals` already means something in Kraken".to_string());
        assert_eq!(rename(MAIN, "lib.kr", ("fn ", "more"), "equals"), taken);
        // A map calls the `key` of an `impl Hashable`. Any other `key` is a name like others.
        let keys = "struct User { id: int }\n\nimpl Hashable for User {\n    fn key(&self) -> int { return self.id }\n}\n\nstruct Door { n: int\n    fn key(&self) -> int { return self.n }\n}\n\nfn main() {\n    print([User(id: 1): 2].len(), User(id: 1).key(), Door(n: 1).key())\n}\n";
        assert_eq!(rename(keys, "main.kr", ("Hashable for User {\n    fn ", "key"), "id_of"), kept("key", "maps use it to find a key"));
        assert_eq!(rename(keys, "main.kr", ("n: int\n    fn ", "key"), "number"), Ok(2));
        // Without the loop, `next` is like any other function.
        let calls = MAIN.replace(
            "    for x in lib.down() { print(x) }\n",
            "    let mut d = lib.down()\n    print(d.next())\n",
        );
        assert_eq!(rename(&calls, "lib.kr", ("fn ", "next"), "step"), Ok(2));
        assert_eq!(rename(&calls, "main.kr", ("d.", "next"), "step"), Ok(2));
        // This loop could go over anything.
        let open = format!("{calls}\nfn all[T](x: T) {{\n    for a in x {{ print(a) }}\n}}\n");
        let looped = kept("next", "the loop on line 13 of main.kr calls it");
        assert_eq!(rename(&open, "lib.kr", ("fn ", "next"), "step"), looped);
        assert_eq!(rename(&open, "main.kr", ("{ ", "next"), "after"), Ok(3));
        assert_eq!(rename(&open, "lib.kr", ("fn ", "more"), "extra"), Ok(1));
        // The editor says so before anyone types a name, also in a file without the loop.
        for (main, name, error) in [
            (MAIN, "next", looped_in(8)),
            (&open, "next", looped_in(13)),
            (&calls, "next", Json::Null),
            (MAIN, "more", Json::Null),
        ] {
            let mut server = opened(&[("lib.kr", LIB), ("main.kr", main)]);
            let reply = ask_in(&mut server, "lib.kr", ("fn ", name), "prepareRename", &[]);
            assert_eq!(*reply.get("error").get("message"), error, "{name}: {reply}");
        }
    }

    /// A loop only calls `fn next(&mut self) -> T?`. The compiler skips every other `next`.
    #[test]
    fn only_one_kind_of_next_is_for_loops() {
        const LOOP: &str = "fn all[T](x: T) {\n    for a in x { print(a) }\n}\n\nfn main() {}\n";
        for (header, is_for_loops) in [
            ("next(&mut self) -> int?", true),
            ("next(&mut self, step: int) -> int?", false),
            ("next(&self) -> int?", false),
            ("next(self) -> int?", false),
            ("next(&mut self) -> int? fails str", false),
            ("next(&mut self) -> int", false),
            ("next(&mut self)", false),
            ("next[U](&mut self) -> int?", false),
            ("next() -> int?", false),
        ] {
            let src = format!(
                "struct Walk {{\n    n: int\n\n    fn {header} {{ return none }}\n}}\n\n{LOOP}"
            );
            let mut server = opened(&[("a.kr", &src)]);
            let at = ("    fn ", "next");
            let reply = ask_in(&mut server, "a.kr", at, "rename", &[("newName", "step")]);
            let error = reply.get("error").get("message").as_str();
            assert_eq!(error.is_some(), is_for_loops, "{header}: {reply}");
            let doc = Doc::new("file:///a.kr", src);
            let mut lints = doc.analysis.lints.iter();
            let is_unused = lints.any(|l| l.message == "`next` is never called");
            assert_eq!(is_unused, !is_for_loops, "{header}");
        }
    }

    #[test]
    fn completion_around_new_names() {
        let at = |line: &str| {
            labels(&format!(
                "{TYPES}fn main(us: &[User], m: &[str: int]) {{\n    {line}\n}}\n"
            ))
        };
        for line in [
            "for |",
            "for k|",
            "for k, |",
            "for k, v|",
            "for _, |",
            "let mut |",
            "let mut a|",
            "fn |",
            "struct |",
            "enum E|",
        ] {
            assert_eq!(at(line), [""; 0], "{line}");
        }
        for line in ["for k |", "for k, v |", "for k, v i|", "for _ i|"] {
            assert_eq!(at(line), ["in"], "{line}");
        }
        assert_eq!(at("let |"), ["mut"]);
        assert_eq!(at("let a|"), ["mut"]);
        for line in [
            "for k in |",
            "for k, v in &|",
            "let a = |",
            "let a: |",
            "|",
            "f(a, b |",
            "[a, b |",
        ] {
            assert!(at(line).len() > 5, "{line}");
        }
        assert!(at("for k, v in &|").contains(&"m".to_string()));
        assert!(at("for k, v in m { k.| }").contains(&"trim".to_string()));
        assert!(at("for u in us { u.| }").contains(&"age".to_string()));
    }

    /// What `|` shows about the call it is in: `insert(index: usize, item: T)`.
    fn call_help(marked: &str) -> Option<String> {
        let reply = ask(marked, "signatureHelp", Vec::new());
        let first = reply.get("result").get("signatures").as_arr().first();
        first?.get("label").as_str().map(String::from)
    }

    /// `names().push("b")` would add to a list that is gone after the statement. The compiler refuses it, but
    /// `names().pop()` gives something back.
    #[test]
    fn methods_that_change_a_new_value() {
        const START: &str = "struct Keep {\n    names: [str]\n    fn grow(&mut self) -> int { return 1 }\n}\nfn keep() -> Keep { return Keep(names: []) }\nfn names() -> [str] { return [] }\nfn same(xs: &mut [str]) -> &mut [str] { return xs }\n";
        for (value, takes, is_new) in [
            ("names()", true, true),
            ("keep().names", true, true),
            ("[str(\"a\")]", true, true),
            ("(try load())", true, true),
            ("names().get(0)", false, true),
            ("xs", true, false),
            ("same(&mut xs)", true, false),
            ("ks[0].names", true, false),
        ] {
            let src = format!(
                "{START}fn load() -> [str] fails str {{ return [] }}\nfn main() fails str {{\n    let mut xs = names()\n    let mut ks = [keep()]\n    {value}.|\n}}\n"
            );
            let found = labels(&src);
            let has = |name: &str| found.iter().any(|l| l == name);
            assert_eq!((has("pop"), has("remove")), (takes, takes), "{value}");
            for name in [
                "push", "insert", "append", "extend", "clear", "reverse", "truncate", "remove_range",
            ] {
                assert_eq!(has(name), !is_new, "{value}.{name}");
            }
        }
        let own = labels(&format!("{START}fn main() {{\n    print(keep().|)\n}}\n"));
        assert!(own.contains(&"grow".to_string()), "{own:?}");
    }

    /// The methods that change a list, and the one that goes through the keys of a map.
    #[test]
    fn methods_that_change_a_list() {
        let body = |line: &str| {
            format!(
                "fn main() {{\n    let mut xs = [\"a\"]\n    let mut m = [\"a\": 1]\n    let mut at: usize = 0\n    {line}\n}}\n"
            )
        };
        for (call, signature, about) in [
            (
                "xs.insert(0, \"b\")",
                "insert(index: usize, item: T)",
                "Puts an item",
            ),
            (
                "xs.remove(0)",
                "remove(index: usize) -> T?",
                "Takes out the item",
            ),
            ("xs.append([\"b\"])", "append(list: [T])", "Moves all items"),
            (
                "xs.truncate(1)",
                "truncate(len: usize)",
                "Keeps the first `len` items",
            ),
            ("xs.clear()", "clear()", "Removes all items."),
            ("xs.reverse()", "reverse()", "Turns the order"),
            (
                "m.next_key(&mut at)",
                "next_key(at: &mut usize) -> &K?",
                "Borrows the next key",
            ),
            (
                "m.get_or_insert(\"b\", 0)",
                "get_or_insert(key: K, value: V) -> &mut V",
                "Borrows the value for a key.",
            ),
        ] {
            let shown = hover(&body(&call.replacen('.', ".|", 1)));
            assert!(
                shown.contains(&format!("\n{signature}\n")),
                "{call}: {shown}"
            );
            assert!(shown.contains(about), "{call}: {shown}");
            let help = call_help(&body(&call.replacen('(', "(|", 1)));
            assert_eq!(help.as_deref(), Some(signature), "{call}");
        }
        for (line, want) in [
            ("let old| = xs.remove(0)", "let old: &str?"),
            ("let old| = xs.remove(0) else \"\"", "let old: &str"),
            ("let key| = m.next_key(&mut at)", "let key: &&str?"),
            (
                "let value| = m.get_or_insert(\"b\", 0)",
                "let value: &mut int",
            ),
        ] {
            let shown = hover(&body(line));
            assert!(shown.contains(&format!("\n{want}\n")), "{line}: {shown}");
        }
        // The length of an array is part of its type, so it has none of these.
        let array = labels("fn f(xs: &mut [int; 2]) {\n    xs.|\n}\n");
        assert!(array.contains(&"swap".to_string()), "{array:?}");
        for name in [
            "insert", "remove", "append", "extend", "truncate", "remove_range", "reserve", "clear", "reverse",
        ] {
            assert!(!array.contains(&name.to_string()), "{name}");
        }
    }

    /// `copy` and `extend` make copies, and there can only be one of some values.
    #[test]
    fn lists_that_cannot_be_copied() {
        const TYPES: &str = "struct Door {\n    id: int\n\n    auto fn close(self) {}\n}\n\nstruct Wrap { p: &mut int }\n\nenum Way {\n    Shut\n    Open(d: Door)\n}\n\nstruct Sees { d: &Door }\n";
        for (ty, copy, extend) in [
            ("[int]", true, true),
            ("&mut [int]", false, true),
            ("[&Door]", true, true),
            ("[Sees]", true, true),
            ("[Door]", false, false),
            ("&mut [Door]", false, false),
            ("[&mut int]", false, false),
            ("[Wrap]", false, false),
            ("[[Way?]]", false, false),
        ] {
            let found = labels(&format!(
                "{TYPES}\nfn f(mut_xs: {ty}) {{\n    let mut xs = mut_xs\n    xs.|\n}}\n"
            ));
            let has = |name: &str| found.contains(&name.to_string());
            assert_eq!(
                (has("copy"), has("extend")),
                (copy, extend),
                "{ty}: {found:?}"
            );
            assert!(has("append"), "{ty}: {found:?}");
        }
        let door = |line: &str| {
            labels(&format!(
                "{TYPES}\nfn f(m: [int: &mut int], d: &Door, o: Wrap?) {{\n    {line}\n}}\n"
            ))
        };
        for line in ["m.|", "d.|", "o.|"] {
            assert!(!door(line).contains(&"copy".to_string()), "{line}");
        }
    }

    /// `xs[1..]` points at a part of a list or of a fixed array, so it can only be read.
    #[test]
    fn parts_of_lists() {
        const START: &str = "struct User {\n    name: str\n    tags: [str]\n}\n\nfn f(xs: &mut [int], fixed: [int; 3], us: &[User], s: &str, n: usize) {\n    let mut own = [1]\n    ";
        let main = |line: &str| format!("{START}{line}\n}}\n");
        let read = [
            "len", "is_empty", "filter", "map", "find", "any", "all", "count", "sum", "min", "max", "contains", "index_of", "get", "first",
            "last", "slice", "copy", "string",
        ];
        for value in [
            "xs[1..]",
            "xs[..n]",
            "xs[..]",
            "xs[1..n]",
            "xs[1..][..n]",
            "fixed[1..]",
            "own[..n + 1]",
            "(xs[1..])",
            "xs[xs[0]..]",
        ] {
            assert_eq!(labels(&main(&format!("{value}.|"))), read, "{value}");
            assert_eq!(labels(&main(&format!("if {value}.|"))), read, "{value}");
        }
        let text = labels(&main("us[0].tags[1..].|"));
        assert!(text.contains(&"join".to_string()), "{text:?}");
        assert!(!text.contains(&"push".to_string()), "{text:?}");
        let text = labels(&main("s[1..].|"));
        assert!(text.contains(&"trim".to_string()), "{text:?}");
        // The ends are values of their own.
        for line in [
            "xs[us[0].|..]",
            "print(us[0].tags, xs[us[0].|..n])",
            "for i in us[0].|..n {}",
            "xs[..us[0].|]",
            "xs[1..us[0].|",
            "xs[..us[0].|",
            // The line isn't finished yet.
            "xs[us[0].|..",
            "let p = xs[us[0].|..",
            "if xs[us[0].|..n",
            "for i in us[0].|..",
            "print(f\"{xs[us[0].|..",
            "print(us[0].tags, xs[us[n].|..",
            "let p = xs[us[0].|.. + n * (xs[n..2].len()",
            "f(xs[n..2], xs[us[0].|.., xs[n..], fixed",
            "xs[(us[0]).|.. // the start",
        ] {
            assert_eq!(
                labels(&main(line)),
                ["name", "tags", "copy", "string"],
                "{line}"
            );
        }
        for line in ["xs[..|]", "xs[1..|]", "xs[|..]", "xs[n..|"] {
            assert!(labels(&main(line)).contains(&"n".to_string()), "{line}");
        }

        for (line, want) in [
            ("let p| = xs[1..]", "let p: &[int]"),
            ("let p| = fixed[..]", "let p: &[int]"),
            ("let p| = us[..n]", "let p: &[User]"),
            ("let p| = us[0].tags[1..n]", "let p: &[str]"),
            ("let p| = s[1..]", "let p: &str"),
            ("let p| = own.slice(0, 1)", "let p: &[int]?"),
            (
                "let p| = fixed.slice(0, 1) else { return }",
                "let p: &[int]",
            ),
            ("let p| = s.slice(0, 1)", "let p: &str?"),
            ("let p| = us[1..][0].name", "let p: str"),
            ("for p| in us[1..] {}", "p: &User"),
        ] {
            let shown = hover(&main(line));
            assert!(shown.contains(&format!("\n{want}\n")), "{line}: {shown}");
        }
        const SLICE: &str = "slice(start: usize, end: usize) -> &[T]?";
        for list in ["xs", "fixed", "own", "xs[1..]"] {
            let shown = hover(&main(&format!("print({list}.sl|ice(0, 1))")));
            assert!(shown.contains(&format!("\n{SLICE}\n")), "{list}: {shown}");
            let help = call_help(&main(&format!("print({list}.slice(|")));
            assert_eq!(help.as_deref(), Some(SLICE), "{list}");
        }
    }

    /// `replace` and `assert` are part of the language, unless the program has its own.
    #[test]
    fn built_in_functions_and_own_ones() {
        const BUILT_IN: &str = "replace(place: &mut T, value: T) -> T";
        let main = |line: &str| format!("fn main() {{\n    let mut a = 1\n    {line}\n}}\n");
        let shown = hover(&main("print(repl|ace(&mut a, 2))"));
        assert!(shown.contains(BUILT_IN) && shown.contains("returns the old one"));
        assert!(hover(&main("let old| = replace(&mut a, 2)")).contains("\nlet old: int\n"));
        let help = call_help(&main("replace(&mut a, |2)"));
        assert_eq!(help.as_deref(), Some(BUILT_IN));

        let own = "/// Mine.\nfn replace(text: &str) -> bool { return text == \"\" }\nfn assert(n: int) {}\n";
        let import = "import { replace, assert } from \"a\"\n";
        let count = |src: &str, name: &str| labels(src).iter().filter(|l| *l == name).count();
        for name in ["replace", "assert"] {
            for before in ["", own, import] {
                let src = format!("{before}{}", main("|"));
                assert_eq!(count(&src, name), 1, "{name}: {src}");
            }
        }
        let own = |line: &str| format!("{own}{}", main(line));
        let shown = hover(&own("repl|ace(\"a\")"));
        assert!(shown.contains("fn replace(text: &str) -> bool") && shown.contains("Mine."));
        assert!(hover(&own("let b| = replace(\"a\")")).contains("\nlet b: bool\n"));
        let help = call_help(&own("replace(|\"a\")"));
        assert_eq!(help.as_deref(), Some("replace(text: &str) -> bool"));
        let help = call_help(&own("assert(|1)"));
        assert_eq!(help.as_deref(), Some("assert(n: int)"));
        let src = own("print(repl|ace(\"a\"))");
        let plain = src.replace('|', "");
        let new = plain
            .replace("fn replace", "fn is_none")
            .replace("(replace(", "(is_none(");
        let reply = ask(&src, "rename", vec![("newName", "is_none".into())]);
        let after = edited(&src, reply.get("result").get("changes").get(URI));
        assert_eq!(after, new);
        // Its new name can't be one that means something in every file.
        let refused = ask(
            &own("print(repl|ace(\"a\"))"),
            "rename",
            vec![("newName", "print".into())],
        );
        assert!(!refused.get("error").is_null());
    }

    /// What is behind a `&` can't change, so nothing that would change it is offered.
    #[test]
    fn functions_that_change_something() {
        const DOWN: &str = "struct Down {\n    n: int\n    fn next(&mut self) -> int? { return none }\n    fn left(&self) -> int { return 1 }\n}\n";
        for (ty, shared, all) in [
            (
                "(str?)",
                &["is_some", "is_none"][..],
                &["take", "is_some", "is_none"][..],
            ),
            (
                "[int]",
                &[
                    "len", "is_empty", "filter", "map", "find", "any", "all", "count", "sum", "min", "max", "contains", "index_of", "get", "first", "last",
                    "slice",
                ],
                &[
                    "len", "is_empty", "filter", "map", "find", "any", "all", "count", "sum", "min", "max", "retain", "sort_by",
                    "contains", "index_of", "push", "pop", "get", "first", "last", "slice", "swap", "insert", "remove", "append",
                    "extend", "truncate", "remove_range", "reserve", "clear", "reverse",
                ],
            ),
            (
                "[int; 2]",
                &[
                    "filter", "map", "find", "any", "all", "count", "sum", "min", "max", "len", "is_empty", "contains", "index_of", "get", "first", "last",
                    "slice",
                ],
                &[
                    "filter", "map", "find", "any", "all", "count", "sum", "min", "max", "sort_by", "len", "is_empty", "contains", "index_of",
                    "get", "first", "last", "slice", "swap",
                ],
            ),
            (
                "[u8; 4]",
                &[
                    "filter", "map", "find", "any", "all", "count", "sum", "min", "max", "len", "is_empty", "contains", "index_of", "get", "first", "last",
                    "slice", "text", "starts_with", "ends_with", "split", "trim", "lines", "read_u16_le", "read_u16_be", "read_u32_le", "read_u32_be", "read_u64_le",
                    "read_u64_be",
                ],
                &[
                    "filter", "map", "find", "any", "all", "count", "sum", "min", "max", "sort_by", "len", "is_empty", "contains", "index_of",
                    "get", "first", "last", "slice", "swap", "text", "starts_with", "ends_with", "split", "trim", "lines", "read_u16_le", "read_u16_be", "read_u32_le", "read_u32_be",
                    "read_u64_le", "read_u64_be", "write_u16_le", "write_u16_be", "write_u32_le", "write_u32_be", "write_u64_le",
                    "write_u64_be",
                ],
            ),
            (
                "[int: int]",
                &["len", "is_empty", "contains", "get", "next_key"],
                &[
                    "len",
                    "is_empty",
                    "contains",
                    "get",
                    "get_or_insert",
                    "remove",
                    "reserve",
                    "next_key",
                ],
            ),
            ("Down", &["n", "left"], &["n", "next", "left"]),
        ] {
            let on = |ty: &str| labels(&format!("{DOWN}fn f(x: {ty}) {{\n    x.|\n}}\n"));
            // An optional has no text of its own.
            let string: &[&str] = if ty.contains('?') { &[] } else { &["string"] };
            assert_eq!(
                on(&format!("&{ty}")),
                [shared, &["copy"], string].concat(),
                "{ty}"
            );
            assert_eq!(on(&format!("&mut {ty}")), [all, string].concat(), "{ty}");
            assert_eq!(on(ty), [all, &["copy"], string].concat(), "{ty}");
        }
        // Everything on the way to the value counts, and what is part of something can't be moved.
        const BAG: &str = "enum Side {\n    Left\n\n    fn turn(self) -> int { return 1 }\n    fn look(&self) -> int { return 1 }\n}\n\nstruct Lock {\n    fn close(self) {}\n    fn bump(&mut self) {}\n    fn look(&self) {}\n}\n\nstruct Bag {\n    lock: Lock\n    locks: [Lock]\n    own: [int: Lock]\n    side: Side\n}\n\nfn lock() -> Lock { return Lock() }\n";
        const ALL: &[&str] = &["close", "bump", "look"];
        for (ty, value, want) in [
            ("Lock", "x", ALL),
            ("&Lock", "x", &["look"]),
            ("&mut Lock", "x", &["bump", "look"]),
            ("&mut &Lock", "x", &["look"]),
            ("&&mut Lock", "x", &["look"]),
            ("&mut &mut Lock", "x", &["bump", "look"]),
            ("&Lock", "(*x)", &["look"]),
            ("&mut Lock", "(*x)", &["bump", "look"]),
            ("Bag", "x.lock", ALL),
            ("&Bag", "x.lock", &["look"]),
            ("&mut Bag", "x.lock", &["bump", "look"]),
            ("&Bag", "x.locks[0]", &["look"]),
            ("&mut Bag", "x.locks[0]", &["bump", "look"]),
            ("&mut Bag", "x.own[1]", &["bump", "look"]),
            ("&[&mut Lock]", "x[0]", &["look"]),
            ("&Bag", "lock()", ALL),
            ("&Bag", "Side.Left", &["turn", "look"]),
            ("Bag", "x.side", &["turn", "look"]),
        ] {
            let found = labels(&format!("{BAG}\nfn f(x: {ty}) {{\n    {value}.|\n}}\n"));
            let found: Vec<String> = found
                .into_iter()
                .filter(|l| l != "copy" && l != "string")
                .collect();
            assert_eq!(found, want, "{value} with x: {ty}");
        }
        // The compiler says what can be moved out of what.
        const PARTS: &str = "struct Owned {\n    s: str\n    fn eat(self) {}\n}\n\nstruct Closer {\n    s: str\n    inner: Owned\n    fn eat(self) {}\n    auto fn close(self) {}\n}\n\nstruct Outer {\n    c: Closer\n    own: Owned\n    list: [Owned]\n    named: [str: Owned]\n    fixed: [Owned; 1]\n}\n\nstruct Box[T] { v: T }\n\nstruct Guard[T] {\n    v: T\n    auto fn close(self) {}\n}\n\nfn outer() -> Outer { return Outer(c: closer(), own: owned(), list: [], named: [:], fixed: [owned()]) }\nfn closer() -> Closer { return Closer(s: str(\"\"), inner: owned()) }\nfn owned() -> Owned { return Owned(s: str(\"\")) }\n";
        let mut offered = 0;
        for (ty, value) in [
            ("Owned", "x"),
            ("Outer", "x.own"),
            ("Outer", "x.c"),
            ("Outer", "x.c.inner"),
            ("Outer", "x.list[0]"),
            ("Outer", "x.named[\"a\"]"),
            ("Outer", "x.fixed[0]"),
            ("Outer", "(x.own)"),
            ("Outer", "outer().own"),
            ("Outer", "outer().c"),
            ("Outer", "outer().c.inner"),
            ("Closer", "x"),
            ("Closer", "x.inner"),
            ("&Outer", "x.own"),
            ("&mut Outer", "x.own"),
            ("&mut Outer", "x.c"),
            ("&mut Outer", "(*x).own"),
            ("[Outer]", "x[0].own"),
            ("Box[Owned]", "x.v"),
            ("Box[Outer]", "x.v.own"),
            ("Box[&Outer]", "x.v.own"),
            ("Box[Closer]", "x.v"),
            ("Box[Closer]", "x.v.inner"),
            ("Guard[Owned]", "x.v"),
            ("Box[Guard[Owned]]", "x.v.v"),
        ] {
            let with = |line: &str| format!("{PARTS}\nfn f(x: {ty}) {{\n    {line}\n}}\n");
            let is_offered = labels(&with(&format!("{value}.|"))).contains(&"eat".to_string());
            let src = with(&format!("{value}.eat()")) + "\nfn main() {}\n";
            let tokens = lexer::lex(&src).expect("lexes");
            let program = parser::parse(&tokens).expect("parses");
            let checked = crate::checker::check(&program);
            assert_eq!(
                is_offered,
                checked.is_ok(),
                "{value} with x: {ty}: {:?}",
                checked.err()
            );
            offered += usize::from(is_offered);
        }
        assert_eq!(offered, 10);
        // Something that is closing can't go anywhere else.
        for (function, want) in [("auto fn close(self)", false), ("fn finish(self)", true)] {
            let src =
                format!("struct S {{\n    fn eat(self) {{}}\n    {function} {{ self.| }}\n}}\n");
            assert_eq!(
                labels(&src).contains(&"eat".to_string()),
                want,
                "{function}"
            );
        }
        let shared = [
            "len", "is_empty", "filter", "map", "find", "any", "all", "count", "sum", "min", "max", "contains", "index_of", "get", "first",
            "last", "slice",
        ];
        for (ty, value) in [
            ("&mut &[int]", "x"),
            ("&&mut [int]", "x"),
            ("&[[int]]", "x[0]"),
        ] {
            let found = labels(&format!("fn f(x: {ty}) {{\n    {value}.|\n}}\n"));
            let found: Vec<String> = found
                .into_iter()
                .filter(|l| l != "copy" && l != "string")
                .collect();
            assert_eq!(found, shared, "{value} with x: {ty}");
        }
        // They work through a pointer too.
        let shown = |value: &str| {
            hover(&format!(
                "fn f(x: &mut (str?)) {{\n    let a| = {value}\n}}\n"
            ))
        };
        assert!(shown("x.take()").contains("a: str?"));
        assert!(shown("x.is_none()").contains("a: bool"));
        assert!(shown("x.take() else { return }").contains("a: str\n"));
    }

    #[test]
    fn types_in_loops_are_shown() {
        const START: &str =
            "struct Down {\n    n: int\n\n    fn next(&mut self) -> int? { return none }\n}\n";
        for (line, want) in [
            ("for k, v in m {}", "for k: &str, v: int in m {}"),
            ("for k in m {}", "for k: &str in m {}"),
            (
                "for _, v in &mut own {}",
                "for _, v: &mut [int] in &mut own {}",
            ),
            ("for c in \"abc\" {}", "for c: char in \"abc\" {}"),
            ("for x in Down(n: 1) {}", "for x: int in Down(n: 1) {}"),
            ("for x in xs {}", "for x: &str in xs {}"),
            ("for i, x in xs {}", "for i, x: &str in xs {}"),
            ("for i, x in Down(n: 1) {}", "for i, x: int in Down(n: 1) {}"),
            ("for c in xs[0][0..1] {}", "for c: char in xs[0][0..1] {}"),
            // These are numbers, as anyone can see.
            ("for i in 0..3 {}", ""),
            ("for i in 0..xs.len() {}", ""),
            ("for i in ((0..3)) {}", ""),
            (
                "for c in (xs[0][0..1]) {}",
                "for c: char in (xs[0][0..1]) {}",
            ),
            ("for _ in xs {}", ""),
            ("for _, _ in m {}", ""),
            ("for x in nope {}", ""),
            ("for k, v in", ""),
            ("for k, ", ""),
            // Only loops, and not every name after a comma.
            ("when E.Two(1, 2) { Two(a, b) {} }", ""),
        ] {
            let src = format!(
                "{START}enum E {{ Two(a: int, b: int) }}\nfn main(m: &[str: int], xs: &[str]) {{\n    let mut own: [str: [int]] = [:]\n    {line}\n}}\n"
            );
            let doc = read(src);
            let want = if want.is_empty() { line } else { want };
            assert_eq!(
                with_types(&doc).lines().nth(8),
                Some(&format!("    {want}")[..])
            );
            assert_eq!(hints_with_edits(&doc).len(), 0, "{line}");
        }
        // A bracket too many doesn't make the next loop part of this one.
        let doc = Doc::new(
            "file:///a.kr",
            "fn main(xs: &[str]) {\n    for x in xs) {\n        for i in (0..3) { print(x, i) }\n    }\n}\n".to_string(),
        );
        let hints = doc.type_hints(&Json::Null, true);
        let shown: Vec<&str> = hints
            .as_arr()
            .iter()
            .filter_map(|h| h.get("label").as_str())
            .collect();
        assert_eq!(shown, [": &str"]);
        let src = "struct Down {\n    // Counts down.\n    fn next(&mut self) -> int? { return none }\n}\nfn main(d: &mut Down, m: &[str: [int]]) {\n    LOOP\n}\n";
        for (line, want) in [
            ("for a| in d {}", "a: int"),
            ("for k|, v in m {}", "k: &str"),
            ("for k, v| in m {}", "v: &[int]"),
            ("for k, v in m { print(v|) }", "v: &[int]"),
            ("for i, x in m[\"a\"] { print(i|, x) }", "i: usize"),
            ("for c| in \"a\" {}", "c: char"),
        ] {
            let shown = hover(&src.replace("LOOP", line));
            assert!(shown.contains(&format!("\n{want}\n")), "{line}: {shown}");
        }
    }

    /// Comments above fields, variants and parameters are shown too, and they keep their shape.
    #[test]
    fn comments_in_completion() {
        const SRC: &str = "// The shapes.\n//\n// - `Dot`\n//   - no size\nenum Shape {\n    /// A round one.\n    Circle(r: int)\n\n    // No size.\n    Dot\n}\n/// A person.\nstruct User {\n    // Their name.\n    name: str\n    age: int // in years\n\n    // Says hello.\n    fn greet(&self) {}\n\n    // Says goodbye.\n    pub auto fn close(self) {}\n}\n// Doubles it.\nfn twice(\n    // Any number.\n    n: int,\n    m: int,\n) {\n    let u = User(name: str(\"a\"), age: n)\n";
        let doc_of = |line: &str, label: &str, markdown: bool| -> Option<String> {
            let mut server = Server {
                markdown,
                ..opened(&[])
            };
            let src = format!("{SRC}    {line}\n}}\n");
            tell(&mut server, "didOpen", "main.kr", &src);
            let reply = ask_in(&mut server, "main.kr", (line, ""), "completion", &[]);
            let items = reply.get("result").as_arr();
            let found = items
                .iter()
                .find(|i| i.get("label").as_str() == Some(label));
            let doc = found.expect(label).get("documentation");
            let text = if markdown {
                assert!(doc.is_null() || doc.get("kind").as_str() == Some("markdown"));
                doc.get("value")
            } else {
                doc
            };
            text.as_str().map(String::from)
        };
        for (line, label, want) in [
            ("Shape.", "Circle", "A round one."),
            ("Shape.", "Dot", "No size."),
            ("u.", "name", "Their name."),
            ("u.", "age", ""),
            ("u.", "greet", "Says hello."),
            ("u.", "close", "Says goodbye."),
            ("x = tw", "twice", "Doubles it."),
            ("x = Us", "User", "A person."),
            ("x = Sh", "Shape", "The shapes.\n\n- `Dot`\n  - no size"),
            ("x = ", "n", "Any number."),
            ("x = ", "m", ""),
            ("x = ", "u", ""),
            ("u8.", "max", "The highest value: 255."),
            (
                "char.",
                "from",
                "The character with this number, or `none` if there isn't one.",
            ),
            ("x = ", "u8", "A whole number from 0 to 255."),
        ] {
            let want = Some(want.to_string()).filter(|w| !w.is_empty());
            assert_eq!(doc_of(line, label, true), want, "{line} {label}");
            assert_eq!(doc_of(line, label, false), want, "{line} {label}");
        }
        let hovered = hover(&SRC.replace("enum Shape", "enum Sha|pe"));
        assert!(
            hovered.ends_with("The shapes.\n\n- `Dot`\n  - no size"),
            "{hovered}"
        );
    }

    #[test]
    fn hover_on_built_in_types() {
        for (src, code, doc) in [
            ("let a: us|ize = 1", "usize", "A whole number from 0, "),
            (
                "let a: i|nt = 1",
                "int",
                "The same type as `i64`. A whole number from -92",
            ),
            ("let a = u8.m|ax", "u8.max: u8", "The highest value: 255."),
            ("let a = i8.mi|n", "i8.min: i8", "The lowest value: -128."),
            (
                "let a = usize.max|",
                "usize.max: usize",
                "The highest value.",
            ),
            (
                "let a = float.na|n",
                "float.nan: float",
                "What a calculation without",
            ),
            ("let a = str.ma|x", "", ""),
            ("let a = u8.na|n", "", ""),
        ] {
            let text = hover(&format!("fn main() {{\n    {src}\n}}\n"));
            match code {
                "" => assert_eq!(text, "", "{src}"),
                _ => assert!(
                    text.starts_with(&format!("```kraken\n{code}\n```\n\n{doc}")),
                    "{text}"
                ),
            }
        }
        assert_eq!(limits("i8"), Some((-128, 127)));
        assert_eq!(limits("i64"), Some((i64::MIN.into(), i64::MAX as u128)));
        assert_eq!(limits("i128"), Some((i128::MIN, i128::MAX as u128)));
        assert_eq!(limits("u16"), Some((0, 65535)));
        assert_eq!(limits("u128"), Some((0, u128::MAX)));
        assert_eq!(
            (limits("usize"), limits("int"), limits("u0")),
            (None, None, None)
        );
        assert!(PRIMITIVES.iter().all(|t| !type_doc(t).is_empty()));
    }

    /// Asks about every function in a file. Each call has to be in both directions.
    fn every_call(doc: &Doc) {
        let symbols = &doc.analysis.symbols;
        let functions = symbols.iter().enumerate().filter(|(_, s)| s.is_function());
        let functions: Vec<SymbolId> = functions.map(|(id, _)| id).collect();
        let calls = |incoming: bool| -> Vec<String> {
            let calls = functions.iter().flat_map(|&id| {
                let this = doc.hierarchy_item(id);
                let calls = doc.calls(id, incoming).into_iter();
                calls.map(move |call| {
                    let other = call.get(if incoming { "from" } else { "to" });
                    let (from, to) = match incoming {
                        true => (other, &this),
                        false => (&this, other),
                    };
                    format!("{from} {to} {}", call.get("fromRanges"))
                })
            });
            let mut calls: Vec<String> = calls.collect();
            calls.sort();
            calls
        };
        assert_eq!(calls(true), calls(false));
    }

    /// Asks for everything that an editor asks for while someone types here.
    fn ask_everything(doc: &Doc, at: usize) {
        doc.problems();
        doc.completion(at, true);
        doc.signature_help(at);
        doc.hover(at);
        doc.selection(at);
        doc.outline();
        doc.folds();
        doc.type_hints(&Json::Null, true);
        doc.semantic_tokens();
        every_call(doc);
    }

    #[test]
    fn unfinished_files_never_crash() {
        let ask_up_to = |src: &str, step: usize| {
            let ends = (0..=src.len()).step_by(step);
            for end in ends.filter(|&i| src.is_char_boundary(i)) {
                ask_everything(&read(src[..end].to_string()), end);
            }
        };
        let long = "enum E { A(int), B(int), C }\n\nfn f(e: E, s: &str) {\n    let a = \"\"\"\n        é \"b\" \\n\n        \"\"\"\n    print(a, f\"\"\"\n        {a.len():x}: {s else \"\"}\n        \"\"\")\n    when e { A(n) | B(n) { print(n) } C {} }\n    when s { \"\"\"\n        a\n        \"\"\" | \"b\" {} _ {} }\n}\n";
        std::thread::scope(|scope| {
            scope.spawn(|| ask_up_to(long, 1));
            ask_up_to(include_str!("../examples/showcase.kr"), 7);
        });
        // The same with one word missing, which is what a file looks like while it's being changed.
        for src in [METHODS_SRC, long] {
            for token in lexer::lex(src).expect("lexes") {
                let (start, end) = (token.span.start, token.span.end);
                let doc = read(format!("{}{}", &src[..start], &src[end..]));
                ask_everything(&doc, start);
                _ = doc.rename(start, "zzz", &OpenFiles::default());
                doc.code_actions(
                    &doc.range(Span::new(0, doc.text.src.len())),
                    &Json::Null,
                    &OpenFiles::default(),
                );
            }
        }
    }

    /// The same with one wrong word, such as `Stack[0]` for `Stack[int]`.
    #[test]
    fn wrong_words_never_crash() {
        use crate::analysis::tests::{GENERICS, OPEN};
        let replace_every_word = |src: &str, word: &str| {
            for token in lexer::lex(src).expect("lexes") {
                let (start, end) = (token.span.start, token.span.end);
                let doc = read(format!("{}{word}{}", &src[..start], &src[end..]));
                doc.hover(start);
                // This also runs the checker, which takes most of the time.
                if word == "0" {
                    doc.problems();
                }
            }
        };
        std::thread::scope(|scope| {
            for src in [METHODS_SRC, GENERICS, OPEN] {
                for word in ["0", "x", "[0]"] {
                    scope.spawn(move || replace_every_word(src, word));
                }
            }
        });
    }

    #[test]
    fn the_text_of_a_type() {
        let src = "struct P {\n    x: int\n}\n\nimpl Debug for P {\n    fn string(&self) -> str { return f\"<{self.x}>\" }\n}\n";
        let main =
            |body: &str| format!("{src}\nfn main() {{\n    let p = P(x: 1)\n    {body}\n}}\n");
        assert_eq!(labels(&main("p.|")), ["x", "copy", "string"]);
        assert!(hover(&main("print(p.str|ing())")).contains("fn P.string(&self) -> str"));
        assert!(hover(&main("print(5.str|ing())")).contains("string"));
        assert!(hover(&main("print([1].str|ing())")).contains("string"));
        let on_trait = src.replace("impl Debug", "impl De|bug");
        assert!(
            hover(&on_trait).contains("trait Debug"),
            "{}",
            hover(&on_trait)
        );
        assert!(labels(&main("print(5.|)")).contains(&"string".to_string()));
    }

    #[test]
    fn only_shared_pointers_offer_a_copy() {
        let on = |ty: &str| labels(&format!("{TYPES}fn main(u: {ty}) {{\n    u.|\n}}"));
        assert_eq!(on("&User"), ["name", "age", "copy", "string"]);
        assert_eq!(on("&mut User"), ["name", "age", "string"]);
    }

    #[test]
    fn unknown_requests_get_an_error() {
        let mut server = Server::default();
        let request = Json::obj([("id", 7.into()), ("method", "nope".into())]);
        let reply = &server.handle(&request)[0];
        assert_eq!(reply.get("id").as_usize(), Some(7));
        assert!(!reply.get("error").is_null());
        let note = Json::obj([("method", "$/setTrace".into())]);
        assert!(server.handle(&note).is_empty());
    }

    /// Every program under `tests/programs`, and the examples.
    fn all_programs() -> Vec<(String, String)> {
        let files = [
            include_str!("../tests/programs/methods_run.txt"),
            include_str!("../tests/programs/values_run.txt"),
            include_str!("../tests/programs/methods_refused.txt"),
            include_str!("../tests/programs/generics_run.txt"),
            include_str!("../tests/programs/functions_run.txt"),
            include_str!("../tests/programs/closing_run.txt"),
            include_str!("../tests/programs/loops_run.txt"),
            include_str!("../tests/programs/struct_keys_run.txt"),
            include_str!("../tests/programs/pointer_equality_run.txt"),
            include_str!("../tests/programs/numbers_read_run.txt"),
            include_str!("../tests/programs/defaults_run.txt"),
            include_str!("../tests/programs/equality_run.txt"),
            include_str!("../tests/programs/taken_run.txt"),
            include_str!("../tests/programs/moved_run.txt"),
            include_str!("../tests/programs/lists_run.txt"),
            include_str!("../tests/programs/bytes_run.txt"),
            include_str!("../tests/programs/slices_run.txt"),
            include_str!("../tests/programs/text_run.txt"),
            include_str!("../tests/programs/quoted_run.txt"),
            include_str!("../tests/programs/patterns_run.txt"),
            include_str!("../tests/programs/optional_run.txt"),
            include_str!("../tests/programs/else_run.txt"),
            include_str!("../tests/programs/letters_run.txt"),
            include_str!("../tests/programs/ranges_run.txt"),
            include_str!("../tests/programs/bytes_text_run.txt"),
            include_str!("../tests/programs/if_let_run.txt"),
            include_str!("../tests/programs/lengths_run.txt"),
            include_str!("../tests/programs/fields_run.txt"),
            include_str!("../tests/programs/if_let_refused.txt"),
            include_str!("../tests/programs/generics_refused.txt"),
            include_str!("../tests/programs/functions_refused.txt"),
            include_str!("../tests/programs/closing_refused.txt"),
            include_str!("../tests/programs/loops_refused.txt"),
            include_str!("../tests/programs/struct_keys_refused.txt"),
            include_str!("../tests/programs/pointer_equality_refused.txt"),
            include_str!("../tests/programs/equality_refused.txt"),
            include_str!("../tests/programs/taken_refused.txt"),
            include_str!("../tests/programs/moved_refused.txt"),
            include_str!("../tests/programs/lists_refused.txt"),
            include_str!("../tests/programs/bytes_refused.txt"),
            include_str!("../tests/programs/text_refused.txt"),
            include_str!("../tests/programs/quoted_refused.txt"),
            include_str!("../tests/programs/fields_refused.txt"),
            include_str!("../tests/programs/borrows_refused.txt"),
        ];
        let programs = files.into_iter().flat_map(crate::checker::tests::programs);
        let mut all: Vec<(String, String)> = programs
            .map(|(name, src, _)| (name.to_string(), src))
            .collect();
        for src in [
            include_str!("../examples/showcase.kr"),
            include_str!("../hello.kr"),
        ] {
            all.push(("example".to_string(), src.to_string()));
        }
        use crate::analysis::tests::{EXPECTED, GENERICS, OPEN};
        all.push(("generics".to_string(), GENERICS.to_string()));
        all.push(("expected types".to_string(), EXPECTED.to_string()));
        all.push(("open".to_string(), OPEN.to_string()));
        all
    }

    /// The checker's messages for a program, or nothing if it doesn't parse.
    fn messages(src: &str) -> Option<Vec<String>> {
        let program = parser::parse(&lexer::lex(src).ok()?).ok()?;
        let found = crate::checker::check_with_recovery(&program).1;
        Some(found.into_iter().map(|d| d.message).collect())
    }

    #[test]
    fn renaming_anything_keeps_the_program_the_same() {
        let all = all_programs();
        let next = AtomicUsize::new(0);
        let renamed = AtomicUsize::new(0);
        let refused = AtomicUsize::new(0);
        let work = || {
            while let Some((name, src)) = all.get(next.fetch_add(1, Relaxed)) {
                let doc = read(src.clone());
                let before = messages(src).expect("parses");
                for s in &doc.analysis.symbols {
                    if ["self", "main", "_"].contains(&s.name.as_str()) {
                        continue;
                    }
                    let is_type = matches!(
                        s.kind,
                        Kind::Struct | Kind::Enum | Kind::Variant | Kind::TypeParam
                    );
                    let new = if is_type { "Zzz" } else { "zzz" };
                    let reply = match doc.rename(s.span.start, new, &OpenFiles::default()) {
                        Ok(reply) => reply,
                        Err((_, e)) => {
                            // It can only refuse if a use on a `T` would keep the old name, or if
                            // nothing else can have this name.
                            let is_fixed = s.is_auto || ["next", "equals"].contains(&&s.name[..]);
                            let is_right = if is_fixed {
                                "has to keep"
                            } else {
                                "can't tell"
                            };
                            assert!(e.contains(is_right), "{name}: {}: {e}", s.name);
                            let places = [s.span].into_iter().chain(s.uses.iter().copied());
                            let edits = places.map(|at| (at, new.to_string())).collect();
                            let after = lint::apply(src, edits);
                            // Without its `equals`, a type still has an `==`, but another one.
                            let is_broken = match messages(&after) {
                                Some(_) if s.is_equals() => true,
                                // Some of these have another mistake in the same loop.
                                Some(found) if is_fixed => found != before,
                                Some(found) => found.len() > before.len(),
                                None => s.is_auto,
                            };
                            assert!(is_broken, "{name}: {} in\n{after}", s.name);
                            refused.fetch_add(usize::from(!is_fixed), Relaxed);
                            continue;
                        }
                    };
                    let after = changed(src, reply.get("changes").get(URI));
                    let found = messages(&after).unwrap_or_else(|| panic!("{name}: {after}"));
                    // Renaming one of two things with the same name is how that mistake is fixed.
                    let same = |m: &String| {
                        [
                            "same name",
                            "already declared",
                            "already has",
                            "duplicate",
                            "both variables",
                            "there are two",
                            "redefine built-in",
                        ]
                        .iter()
                        .any(|part| m.contains(part))
                    };
                    let fixes = before.iter().any(same) && found.len() < before.len();
                    let count = (found.len(), if fixes { found.len() } else { before.len() });
                    assert_eq!(
                        count.0, count.1,
                        "{name}: {} in\n{after}\n{found:?}",
                        s.name
                    );
                    renamed.fetch_add(1, Relaxed);
                }
            }
        };
        thread::scope(|scope| (0..4).for_each(|_| drop(scope.spawn(work))));
        assert!(renamed.into_inner() > 2000);
        let refused = refused.into_inner();
        assert!((1..100).contains(&refused), "{refused}");
    }

    #[test]
    fn renaming_refuses_names_that_are_taken() {
        let rename = |src: &str, new: &str| {
            let reply = ask(src, "rename", vec![("newName", new.into())]);
            match reply.get("error").get("message").as_str() {
                Some(error) => error.to_string(),
                None => edited(src, reply.get("result").get("changes").get(URI)),
            }
        };
        let taken = |name: &str| format!("`{name}` is already the name of something else here");
        for (src, new) in [
            (
                "fn main() {\n    let a = 1\n    let b = 2\n    print(|a, b)\n}",
                "b",
            ),
            ("fn f(|a: int, b: int) {}", "b"),
            ("struct S { |a: int, b: int }", "b"),
            ("enum E { |A, B }", "B"),
            ("enum E {\n    A\n\n    fn |b() {}\n}", "A"),
            ("struct S {\n    fn |a() {}\n\n    fn b() {}\n}", "b"),
            ("fn |f() {}\nfn g() {}", "g"),
            ("struct |A {}\nstruct B {}", "B"),
        ] {
            assert_eq!(rename(src, new), taken(new), "{src}");
        }
        // A method and a field may share a name, and so may things in different functions.
        assert_eq!(
            rename(
                "struct S {\n    n: int\n\n    fn |get(&self) -> int { return self.n }\n}",
                "n"
            ),
            "struct S {\n    n: int\n\n    fn n(&self) -> int { return self.n }\n}"
        );
        // A variable hides a function with the same name, also in a call.
        assert_eq!(rename("fn |f() {}\nfn g(h: int) { f() }", "h"), taken("h"));
        assert_eq!(
            rename("fn |f() {}\nfn g(h: int) { print(h) }", "h"),
            "fn h() {}\nfn g(h: int) { print(h) }"
        );
        assert_eq!(
            rename("fn f() {}\nfn g(|h: fn()) { h() }", "f"),
            "fn f() {}\nfn g(f: fn()) { f() }"
        );
        assert_eq!(
            rename("fn f(|a: int) {}\nfn g(b: int) {}", "b"),
            "fn f(b: int) {}\nfn g(b: int) {}"
        );
        for (src, new) in [
            ("struct |S {}", "int"),
            ("fn |f() {}", "print"),
            ("struct S {\n    fn |f(&self) {}\n}", "copy"),
            ("fn f(|a: int) {}", "self"),
        ] {
            assert_eq!(
                rename(src, new),
                format!("`{new}` already means something in Kraken")
            );
        }
        let unclear = "struct S {\n    fn |go(&self) {}\n}\nfn main() { nothing.go() }";
        assert!(
            rename(unclear, "run").contains("line 4"),
            "{}",
            rename(unclear, "run")
        );
    }

    #[test]
    fn renaming_finds_every_place() {
        let rename = |src: &str, new: &str| {
            let reply = ask(src, "rename", vec![("newName", new.into())]);
            edited(src, reply.get("result").get("changes").get(URI))
        };
        // `&self` has the type `Parser`, but the word `self` isn't its name.
        assert_eq!(
            rename(
                "struct |P {\n    fn f(&self) {}\n\n    fn g(self, p: P) {}\n}",
                "Parser"
            ),
            "struct Parser {\n    fn f(&self) {}\n\n    fn g(self, p: Parser) {}\n}"
        );
        // Arguments can be written with their names.
        assert_eq!(
            rename(
                "fn f(a: int, |b: int) -> int { return b }\nfn main() { print(f(a: 1, b: 2)) }",
                "c"
            ),
            "fn f(a: int, c: int) -> int { return c }\nfn main() { print(f(a: 1, c: 2)) }"
        );
        assert_eq!(
            rename(
                "enum E { A(|n: int) }\nfn main() { let _e = E.A(n: 1) }",
                "x"
            ),
            "enum E { A(x: int) }\nfn main() { let _e = E.A(x: 1) }"
        );
        assert_eq!(
            rename(
                "fn main() {\n    let |a = 1\n    print((a /* a */))\n}",
                "b"
            ),
            "fn main() {\n    let b = 1\n    print((b /* a */))\n}"
        );
    }

    /// Below text over several lines, everything is offered as usual.
    #[test]
    fn completion_below_text_over_several_lines() {
        for text in [
            "\"\"\"\n    a\n    \"\"\"",
            "f\"\"\"\n    a\n    \"\"\"",
            "f\"\"\"\n    {n}\n    \"\"\"",
        ] {
            let src = format!("fn f(n: int) {{\n    let s = {text}\n    |\n}}\n");
            let found = labels(&src);
            assert!(found.contains(&"s".to_string()), "{text}: {found:?}");
        }
    }

    /// The members of a value in text over several lines, while the rest of its line isn't there yet.
    #[test]
    fn members_in_text_over_several_lines() {
        let user = "struct User {\n    name: str\n    age: int\n}\n";
        let function = "fn f(user: &User, users: &[User]) {\n    let s = ";
        for (text, after) in [
            ("f\"hi {user.|}\"", "\n}\n"),
            ("f\"hi {if user.|\"", "\n}\n"),
            ("f\"\"\"\n    hi {user.|}\n    \"\"\"", "\n}\n"),
            ("f\"\"\"\n    hi {user.|\n    \"\"\"", "\n}\n"),
            ("f\"\"\"\n    hi {if user.|\n    \"\"\"", "\n}\n"),
            ("f\"\"\"\n    hi {if user.|}\n    \"\"\"", "\n}\n"),
            (
                "f\"\"\"\n    a {user.age} hi {if user.| and more\n    {user.age}\n    \"\"\"",
                "\n}\n",
            ),
            (
                "f\"\"\"\n    hi {print(1, if users[0].|\n    \"\"\"",
                "\n}\n",
            ),
            ("f\"\"\"\n    hi {f\"a {if user.|\n    \"\"\"", "\n}\n"),
            ("f\"\"\"\n    hi {if user.|", ""),
            ("f\"\"\"\n    a\n    \"\"\" + if user.|", "\n}\n"),
            ("\"\"\"\n    a\n    \"\"\" + if user.|", "\n}\n"),
            (
                "f\"\"\"\n    {user.age}\n    \"\"\" + f\"{if user.|",
                "\n}\n",
            ),
        ] {
            let want = ["name", "age", "copy", "string"];
            let src = format!("{user}\n{function}{text}{after}");
            assert_eq!(labels(&src), want, "{text}");
            // What is below still counts.
            if !after.is_empty() {
                let src = format!("{function}{text}{after}\n{user}");
                assert_eq!(labels(&src), want, "{text}, with the struct below");
            }
        }
    }

    /// In `A(n) | B(n)`, both are the same variable.
    #[test]
    fn one_variable_in_several_patterns() {
        let main =
            "enum E { A(int), B(int) }\nfn f(e: E) {\n    when e { A(n) | B(n) { print(n) } }\n}\n";
        let files = [("main.kr", main)];
        let want = main.replace("(n)", "(count)");
        for after in ["e { A(", "| B(", "print("] {
            let new = renamed(&files, "main.kr", (after, "n"), "count").expect("a new name");
            assert_eq!(new[0].1, want, "{after}");
            let at = (after, "n)");
            let reply = ask_in(&mut opened(&files), "main.kr", at, "definition", &[]);
            let start = reply.get("result").get("range").get("start").clone();
            let doc = read(main.to_string());
            assert_eq!(doc.byte(&start), main.find("A(n)").expect("there") + 2);
        }
        // A step for each pattern, and one for all of them.
        let doc = read(main.to_string());
        let at = main.find("| B(").expect("there") + 4;
        let mut step = &doc.selection(at);
        let mut steps = Vec::new();
        while !step.is_null() {
            let range = step.get("range");
            steps.push(&main[doc.byte(range.get("start"))..doc.byte(range.get("end"))]);
            step = step.get("parent");
        }
        let want = [
            "n",
            "(n)",
            "B(n)",
            "A(n) | B(n)",
            "A(n) | B(n) { print(n) }",
        ];
        assert_eq!(steps[..5], want);
    }

    /// The methods of text, and the only functions of built-in types: `char.from` and `str.from_utf8`.
    #[test]
    fn methods_of_text_and_functions_of_types() {
        let at = |ty: &str, line: &str| labels(&format!("fn main(s: {ty}) {{\n    {line}\n}}\n"));
        let reads = [
            "len",
            "is_empty",
            "trim",
            "lines",
            "slice",
            "byte",
            "contains",
            "starts_with",
            "ends_with",
            "strip_prefix",
            "strip_suffix",
            "find",
            "split",
            "replace",
            "to_lower",
            "to_upper",
            "parse_int",
            "parse_float",
            "bytes",
        ];
        // Only text that can change has the two that add to it, and `reserve`. A new value is gone after the
        // statement, so adding to it does nothing.
        for (ty, line, adds, copies) in [
            ("str", "s.|", true, true),
            ("&mut str", "s.|", true, false),
            ("&str", "s.|", false, true),
            ("&mut &str", "s.|", false, false),
            ("&[str]", "s[0].|", false, true),
            ("&str", "\"a,b\".|", false, true),
            ("&str", "s.replace(from: \"a\", to: \"b\").|", false, true),
        ] {
            let mut found = at(ty, line);
            assert_eq!(found.pop().as_deref(), Some("string"), "{line}");
            assert_eq!(found.last().is_some_and(|l| l == "copy"), copies, "{line}");
            found.retain(|l| l != "copy");
            let added = found.iter().filter(|l| l.starts_with("push") || *l == "reserve").count();
            assert_eq!(added, if adds { 3 } else { 0 }, "{line} with {ty}");
            found.retain(|l| !l.starts_with("push") && l != "reserve");
            assert_eq!(found, reads, "{line} with {ty}");
        }
        assert_eq!(at("&str", "let c = char.|"), ["from"]);
        assert_eq!(at("&str", "let c = char.fr|"), ["from"]);
        assert_eq!(at("&str", "let t = str.|"), ["from_utf8"]);
        assert_eq!(at("&str", "let t = str.from|"), ["from_utf8"]);
        assert_eq!(at("&str", "let c = bool.|"), [""; 0]);
        // A variable can be called `char`.
        assert_eq!(at("&str", "let char = 'a'\n    char.|"), ["is_digit", "is_letter", "is_space", "copy", "string"]);

        let hovered = |line: &str| hover(&format!("fn main(s: &str) {{\n    {line}\n}}\n"));
        for (line, want) in [
            ("let c = char.fr|om(65)", "\nfrom(n: u32) -> char?\n"),
            ("s.par|se_int()", "\nparse_int() -> int?\n"),
            ("let a| = s.split(\",\")", "\nlet a: [&str]\n"),
            ("let a| = s.to_upper()", "\nlet a: str\n"),
            ("let a| = s.byte(0)", "\nlet a: u8?\n"),
            ("let a| = s.find(\"b\") else 0", "\nlet a: usize\n"),
            ("let a| = char.from(65) else 'b'", "\nlet a: char\n"),
            ("let a| = s.bytes()", "\nlet a: &[u8]\n"),
            ("let a| = s.bytes()[1..]", "\nlet a: &[u8]\n"),
            ("let a| = s.bytes().index_of(47)", "\nlet a: usize?\n"),
            ("let a| = str.from_utf8(s.bytes())", "\nlet a: str?\n"),
            (
                "let t = str.from_u|tf8(&[97])",
                "\nfrom_utf8(bytes: &[u8]) -> str?\n",
            ),
            (
                "let b = [97u8]\n    let t = str.from_u|tf8(b) else \"\"",
                "\nfrom_utf8(bytes: [u8]) -> str fails [u8]\n",
            ),
            ("let b = [97u8]\n    let a| = str.from_utf8(b) else \"\"", "\nlet a: str\n"),
            (
                "let xs| = [97]\n    let t = str.from_utf8(&xs)",
                "\nlet xs: [int]\n",
            ),
            (
                "let mut xs = [1]\n    let i| = xs.index_of(1) else 0",
                "\nlet i: usize\n",
            ),
            (
                "let mut xs = [1]\n    xs.ext|end(&xs.copy())",
                "\nextend(items: &[T])\n",
            ),
        ] {
            assert!(hovered(line).contains(want), "{line}: {}", hovered(line));
        }
        assert_eq!(hovered("let char = 'a'\n    char.fr|om(65)"), "");
        assert_eq!(hovered("let c = u8.fr|om(65)"), "");

        // A struct can have a `from` of its own.
        let own = "struct Code {\n    n: int\n\n    fn from(&self, n: int) -> int { return n }\n}\n\nfn main(char: Code) {\n    let a| = char.from(65)\n}\n";
        assert!(hover(own).contains("\nlet a: int\n"));
        let own = own
            .replace("a| =", "a =")
            .replace("char.from", "char.fr|om");
        assert!(hover(&own).contains("fn Code.from(&self, n: int) -> int"));
    }

    #[test]
    fn signature_help_for_built_ins_and_names() {
        let help = |body: &str| {
            let src =
                format!("{TYPES}fn main(m: [str: int]) {{\n    let mut xs = [1]\n    {body}\n}}");
            let result = ask(&src, "signatureHelp", Vec::new()).get("result").clone();
            let first = result.get("signatures").as_arr().first().cloned();
            let label = first.and_then(|s| s.get("label").as_str().map(String::from));
            (
                label.unwrap_or_default(),
                result.get("activeParameter").as_usize(),
            )
        };
        assert_eq!(help("xs.push(|"), ("push(item: T)".into(), Some(0)));
        let replace = "replace(from: &str, to: &str) -> str";
        assert_eq!(help("\"a\".replace(|"), (replace.into(), Some(0)));
        assert_eq!(help("\"a\".replace(\"b\", |)"), (replace.into(), Some(1)));
        assert_eq!(help("\"a\".replace(to: |)"), (replace.into(), Some(1)));
        let from = "from(n: u32) -> char?";
        assert_eq!(help("char.from(|"), (from.into(), Some(0)));
        assert_eq!(help("str.from(|"), (String::new(), None));
        let from_utf8 = "from_utf8(bytes: &[u8]) -> str?";
        assert_eq!(help("str.from_utf8(|"), (from_utf8.into(), Some(0)));
        // Both forms are there, and the one that fits the argument is chosen.
        let chosen = |body: &str| {
            let src = format!("fn main() {{\n    let b = [97u8]\n    {body}\n}}");
            let result = ask(&src, "signatureHelp", Vec::new()).get("result").clone();
            let forms = result.get("signatures").as_arr().iter();
            let labels: Vec<String> = forms.map(|s| s.get("label").as_str().unwrap().to_string()).collect();
            assert_eq!(labels, ["from_utf8(bytes: &[u8]) -> str?", "from_utf8(bytes: [u8]) -> str fails [u8]"], "{body}");
            result.get("activeSignature").as_usize().unwrap()
        };
        assert_eq!(chosen("let t = str.from_utf8(|"), 0);
        assert_eq!(chosen("let t = str.from_utf8(&b|)"), 0);
        assert_eq!(chosen("let t = str.from_utf8(b|) else \"\""), 1);
        assert_eq!(chosen("let t = str.from_utf8(b[..1]|) else \"\""), 0);
        assert_eq!(help("xs.extend(|"), ("extend(items: &[T])".into(), Some(0)));
        let index_of = "index_of(value: T) -> usize?";
        assert_eq!(help("print(xs.index_of(|))"), (index_of.into(), Some(0)));
        assert_eq!(
            help("xs.swap(0, |)"),
            ("swap(i: usize, j: usize)".into(), Some(1))
        );
        assert_eq!(
            help("print(m.get(|))"),
            ("get(key: K) -> &V?".into(), Some(0))
        );
        assert_eq!(
            help("let t = read_file(|)").0,
            "read_file(path: &str) -> str fails &str"
        );
        assert_eq!(
            help("let u = User(age: |)"),
            ("User(name: str, age: int)".into(), Some(1))
        );
        assert_eq!(help("let u = User(age: f(1, 2), name: |)").1, Some(0));
        assert_eq!(help("let s = Shape.Circle(|").0, "Circle(r: f64)");
        assert_eq!(help("xs.nothing(|)"), (String::new(), None));
    }

    #[test]
    fn completion_of_fields_after_from() {
        let src = "struct P {\n    text: &str\n    n: int\n\n    fn f(&self) -> &str from self.| { return self.text }\n}";
        assert_eq!(labels(src), ["text", "n"]);
        assert_eq!(
            labels(&src.replace("from self.|", "from self.te|")),
            ["text", "n"]
        );
        let free = "struct Q { text: &str }\nstruct P { q: Q }\nfn f(p: &P) -> &str from p.q.| { return p.q.text }";
        assert_eq!(labels(free), ["text"]);
    }

    #[test]
    fn a_comment_belongs_to_what_starts_the_line() {
        assert!(hover("// About E.\nenum |E { A(n: int) }").contains("About E."));
        assert!(!hover("// About E.\nenum E { |A(n: int) }").contains("About E."));
        assert!(!hover("// Adds.\nfn add(|n: int) -> int { return n }").contains("Adds."));
        assert!(hover("enum E {\n    // About A.\n    |A\n}").contains("About A."));
    }

    #[test]
    fn self_is_not_the_name_of_its_type() {
        let src = "struct P {\n    fn f(&se|lf) {}\n}";
        assert_eq!(hover(src), "```kraken\nself: &P\n```");
        assert!(
            ask(src, "prepareRename", Vec::new())
                .get("result")
                .is_null()
        );
        let reply = ask(src, "semanticTokens/full", Vec::new());
        // Only `P` and `f`.
        assert_eq!(reply.get("result").get("data").as_arr().len(), 10);
    }

    /// Every form of `import`, and uses of each name.
    const IMPORTS: &str = "\
// Shows pages.
import \"net/http\"
import \"json\" as j
import Client from \"web\"
import { Headers, Cookie as Jar } from \"web\"

pub struct Page {
    pub url: str
    headers: Headers
    jar: Jar?

    pub fn new(url: str) -> Page { return Page(url: url, headers: Headers.new(), jar: none) }
}

enum Light { Ok, Off }

pub fn load(client: &mut Client, at: &str) -> http.Page fails http.Error {
    let mut page = try http.get(at)
    page.get(1)
    let v = j.parse[Page](page.body)
    when page.status {
        http.Status.Ok { print(v) }
        Off { print(client) }
        _ {}
    }
    return page
}
";

    /// Puts the cursor before the first `before` that comes after `after`.
    fn in_imports(after: &str, before: &str) -> String {
        let from = IMPORTS.find(after).expect(after) + after.len();
        let at = from + IMPORTS[from..].find(before).expect(before);
        format!("{}|{}", &IMPORTS[..at], &IMPORTS[at..])
    }

    #[test]
    fn hover_on_imported_names() {
        for (after, before, want) in [
            ("import \"", "net", "import \"net/http\""),
            ("import \"net/", "http", "import \"net/http\""),
            ("-> ", "http", "import \"net/http\""),
            ("let v = ", "j.", "import \"json\" as j"),
            ("import \"json\" as ", "j", "import \"json\" as j"),
            ("import \"", "json", "import \"json\" as j"),
            ("&mut ", "Client", "import Client from \"web\""),
            ("headers: ", "Headers", "import Headers from \"web\""),
            ("jar: ", "Jar", "import Cookie as Jar from \"web\""),
            ("Headers, ", "Cookie", "import Cookie as Jar from \"web\""),
            ("pub struct ", "Page", "pub struct Page"),
            ("pub ", "url", "pub url: str"),
            ("pub fn ", "new", "pub fn Page.new(url: str) -> Page"),
            (
                "pub fn ",
                "load",
                "pub fn load(client: &mut Client, at: &str) -> http.Page fails http.Error",
            ),
            ("load(", "client", "client: &mut Client"),
        ] {
            let shown = hover(&in_imports(after, before));
            assert_eq!(shown, format!("```kraken\n{want}\n```"), "{after}{before}");
        }
        // Nothing is known about what is in another module, so nothing is claimed.
        assert_eq!(hover("import \"a\"\nfn main() { a.co|py() }"), "");
        assert_eq!(
            hover("import \"a\"\nfn id[T](x: T) -> T { return x }\nfn main() { a.f(i|d(2)) }"),
            "```kraken\nfn id[T](x: T) -> T\n```"
        );
        // A module or a type isn't a value, so this `copy` is a function in the other module.
        for on in ["a", "C", "a.C"] {
            let head = "import \"a\"\nimport C from \"c\"\nfn id[T](x: T) -> T { return x }\n";
            assert_eq!(
                hover(&format!("{head}fn main() {{ {on}.copy(i|d(2)) }}")),
                "```kraken\nfn id[T](x: T) -> T\n```"
            );
            assert_eq!(
                hover(&format!("{head}fn main() {{ let |x = {on}.copy() }}")),
                "```kraken\nlet x\n```"
            );
        }
        assert_eq!(
            hover("import C from \"c\"\nfn f(c: &C) { let |x = c.copy() }"),
            "```kraken\nlet x: C\n```"
        );
        assert_eq!(
            hover("import \"net/a\" as |a"),
            "```kraken\nimport \"net/a\" as a\n```"
        );
    }

    #[test]
    fn renaming_imported_names() {
        let rename = |src: &str, name: &str| {
            let reply = ask(src, "rename", vec![("newName", name.into())]);
            let refused = reply.get("error").get("message").as_str().map(String::from);
            let changes = reply.get("result").get("changes").get(URI).clone();
            refused.map_or_else(|| Ok(edited(src, &changes)), Err)
        };
        let rest = "\nfn f(c: a.C) { print(a.b(c)) }\n";
        let new = "\nfn f(c: web.C) { print(web.b(c)) }\n";
        for (import, renamed) in [
            ("import \"a|\"", "import \"a\" as web"),
            ("import \"net/|a\"", "import \"net/a\" as web"),
            ("import \"b\" as |a", "import \"b\" as web"),
            ("import \"net/web\" as |a", "import \"net/web\""),
            ("import \"net/a\" as |a", "import \"net/a\" as web"),
            // The comments stay.
            (
                "import \"b\" /* B. */ as |a",
                "import \"b\" /* B. */ as web",
            ),
            ("import \"web\" /* B. */ as |a", "import \"web\" /* B. */"),
            (
                "import \"web\" as /* B. */ |a // C.",
                "import \"web\" /* B. */ // C.",
            ),
        ] {
            let found = rename(&format!("{import}{rest}"), "web");
            assert_eq!(found, Ok(format!("{renamed}{new}")), "{import}");
        }
        let rest = "\nfn f(c: &C) -> [C] { return [C.new(), C(x: 1)] }\n";
        let new = rest.replace('C', "Web");
        for (import, renamed) in [
            ("import |C from \"a\"", "import C as Web from \"a\""),
            ("import B as |C from \"a\"", "import B as Web from \"a\""),
            ("import Web as C| from \"a\"", "import Web from \"a\""),
            (
                "import { A, C| } from \"a\"",
                "import { A, C as Web } from \"a\"",
            ),
            (
                "import { Web as |C, A } from \"a\"",
                "import { Web, A } from \"a\"",
            ),
            ("import C as |C from \"a\"", "import C as Web from \"a\""),
            (
                "import { C as |C, A } from \"a\"",
                "import { C as Web, A } from \"a\"",
            ),
            (
                "import B /* B. */ as |C from \"a\"",
                "import B /* B. */ as Web from \"a\"",
            ),
            (
                "import Web /* A. */ as /* B. */ |C from \"a\"",
                "import Web /* A. */ /* B. */ from \"a\"",
            ),
        ] {
            let found = rename(&format!("{import}{rest}"), "Web");
            assert_eq!(found, Ok(format!("{renamed}{new}")), "{import}");
        }
        // From a use, too.
        let found = rename("import C from \"a\"\nfn f(c: &|C) {}", "D").expect("renames");
        assert_eq!(found, "import C as D from \"a\"\nfn f(c: &D) {}");

        let src = "import \"a\"\nimport |C from \"b\"\nstruct S { c: C }\nfn f[T](x: T) { print(a.g(x)) }";
        for taken in ["a", "S", "f", "str", "int", "self", "print", "T", "_"] {
            assert!(rename(src, taken).is_err(), "{taken}");
        }
        // A new name can't be taken by an import either.
        for src in [
            "import A from \"a\"\nstruct |S { a: A }",
            "import \"A\"\nstruct |S { a: A.B }",
            "import A from \"a\"\nfn f[|T](x: T, a: A) {}",
        ] {
            assert!(rename(src, "A").is_err(), "{src}");
        }
        // This `Off` could be a variant of an enum in another module.
        assert!(rename(&in_imports("Light { ", "Off"), "On").is_err());
        assert!(rename(&in_imports("Light { ", "Ok"), "On").is_ok());
        // `http.Status.Ok` can't be the one in this file.
        let src = "import \"a\"\nenum E { |Ok }\nfn f(s: a.S) { when s { a.S.Ok {} Ok {} _ {} } }";
        let found = rename(src, "On").expect("renames");
        assert_eq!(found, src.replacen("|Ok", "On", 1));
    }

    #[test]
    fn completion_of_the_function_that_closes() {
        const CLOSE: &str = "auto fn close(self)";
        const PAIR: &str = "struct Pair[A, B] { a: A, b: B }\n";
        let has = |src: &str| {
            let found = labels(&format!("{PAIR}{src}"));
            found.iter().any(|label| label == CLOSE)
        };
        for src in [
            "struct S {\n    |\n}",
            "struct S {\n    au|\n}",
            "struct S {\n    pub |\n}",
            "struct S {|}",
            "struct S { a: int, |}",
            "struct S[T] {\n    a: T\n    |\n}",
            "struct S[A, B] {\n    a: Pair[A, B]\n    |\n}",
            "struct S\n{\n    |\n}",
            "struct S {\n    a: [int; 3]\n    |\n}",
            "struct S {\n    a: int?\n    |\n}",
            "struct S {\n    a: fn(int) -> (int)\n    |\n}",
            "struct S {\n    a: int\n\n    fn b(&self) {}\n\n    |\n\n    fn c(&self) {}\n}",
            "struct S {\n    fn b(&self) {}|\n}",
            "struct S {\n    |",
            "struct A { a: int }\nstruct S {\n    |\n}\nstruct B { auto fn close(self) {} }",
            // The struct isn't closed, and the next one has a `close`.
            "struct S {\n    x: int\n    |\n\nstruct T {\n    auto fn close(self) {}\n}",
            "struct S {\n    x: int\n    |\n\npub enum T {\n    A\n\n    fn close(self) {}\n}",
            "struct S {\n    x: int\n    |\n\nstruct T { a: int }\n\nfn close() {}",
            "struct S {\n    |\n\n    fn a(self) {\n\nstruct T {\n    fn close(self) {}\n}",
            // Something before it isn't closed.
            "struct A {\n    a: [int\n}\nstruct S {\n    |\n}",
            "fn f(a: int\nstruct S {\n    |\n}",
            // `close` is only called or named here.
            "struct S {\n    close: fn(int)\n\n    fn a(&self) { self.close(1) }\n\n    |\n}",
        ] {
            assert!(has(src), "{src}");
        }
        for src in [
            "|",
            "enum E {\n    |\n}",
            "struct S { a: |}",
            "struct S {\n    a:\n    |\n}",
            "struct S { a |}",
            "struct S { a: int }\nfn close() { | }",
            "struct S {\n    fn a(self) {\n        |\n    }\n}",
            "struct S {\n    fn |\n}",
            "struct S {\n    auto fn close(self) {}\n\n    |\n}",
            "struct S {\n    |\n\n    fn close(self) {}\n}",
            "struct S {\n    |\n\n    fn a(self) { if true { } }\n\n    fn close(self) {}\n}",
            "struct S { a: int }\n|",
            "fn main() {\n    |\n}",
            // A struct without its `{` has nothing to do with what comes next.
            "struct Draft\n\nfn main() {\n    |\n}",
            "struct Draft[T]\n\nfn main() {\n    |\n}",
            "struct Draft[T\n\nfn main() {\n    |\n}",
            "struct Draft\n\nenum E {\n    |\n}",
            "struct Draft\n\npub fn main() {\n    |\n}",
            "struct\n\nfn main() {\n    |\n}",
            "struct A {\n    a: [int\n}\n|",
            "struct A {\n    a: fn(int\n}\n|",
            // Inside the brackets of a type.
            "struct S {\n    a: (fn(int) -> int, |)\n}",
            "struct S {\n    p: Pair[int, |]\n}",
            "struct S {\n    p: Pair[\n        int,\n        |\n    ]\n}",
            "struct S {\n    a: [int; |]\n}",
            "struct S {\n    a: fn(int, |)\n}",
            "struct S {\n    fn a(\n        &self,\n        |\n    ) {}\n}",
        ] {
            assert!(!has(src), "{src}");
        }
    }

    #[test]
    fn structs_and_constants_of_c() {
        let block = "extern \"C\" from \"a.h\" {\n    const MOST: i32\n    /// Where it is.\n    struct Rect { dstW: f32, type: i32 }\n    fn area(r: *Rect) -> f64\n}\n";
        let program = |rest: &str| format!("{block}fn f(r: &Rect) -> f32 {{\n    {rest}\n}}\nfn main() {{ print(MOST) }}\n");
        let members = labels(&program("return r.|"));
        assert!(["dstW", "type"].iter().all(|name| members.contains(&name.to_string())), "{members:?}");
        assert!(labels(&program("return Re|")).contains(&"Rect".to_string()));
        assert!(hover(&program("return r.dst|W")).contains("dstW: f32"));
        assert!(hover(&program("return r.ty|pe as f32")).contains("type: i32"));
        assert!(hover(&program("return R|ect(dstW: 1.0, type: 2).dstW")).contains("Where it is."));
        for (old, marked) in [
            ("dstW", program("return r.ds|tW")),
            ("type", program("return r.t|ype as f32")),
            ("Rect", program("return Re|ct(dstW: 1.0, type: 2).dstW")),
            ("MOST", program("return M|OST as f32")),
            ("area", program("return a|rea(r) as f32")),
        ] {
            let reply = ask(&marked, "rename", vec![("newName", "other".into())]);
            let why = format!("`{old}` has to keep this name, because C has it with this name");
            assert_eq!(reply.get("error").get("message").as_str(), Some(&why[..]), "{marked}");
        }
        // A union, and structs with more fields in C.
        let block_with_more = "extern \"C\" from \"a.h\" {\n    struct Key { key: i32, down: bool, .. }\n    union Event { kind: u32, key: Key, .. }\n}\n";
        let program = |rest: &str| format!("{block_with_more}fn f(e: &Event) -> i32 {{\n    print(e.kind)\n    {rest}\n}}\nfn main() {{ print(f(&Event(..))) }}\n");
        let members = labels(&program("return e.|"));
        assert!(["kind", "key"].iter().all(|name| members.contains(&name.to_string())), "{members:?}");
        assert!(hover(&program("return e.key.ke|y")).contains("key: i32"));
        assert!(hover(&program("return Eve|nt(kind: 1).key.key")).contains("union Event"));
        for right in ["return Event(kind: 1).key.key|", "return Key(key: 1, ..).key|", "return Event(key: Key(..)).key.key|"] {
            let sent = open(&program(right)).2;
            assert_eq!(sent[0].get("params").get("diagnostics").to_string(), "[]", "{right}");
        }
        // What a pointer of C points to.
        let block_with_pointers =
            block_with_more.replace("}\n}", "}\n    fn next() -> *mut Event\n    fn last() -> *Key?\n}");
        let program = |rest: &str| {
            format!(
                "import \"std/c\"\n{block_with_pointers}fn main() {{\n    let key = last() else {{ return }}\n    {rest}\n}}\n"
            )
        };
        let members = labels(&program("print(c.read(next()).|)"));
        assert!(["kind", "key"].iter().all(|name| members.contains(&name.to_string())), "{members:?}");
        assert!(hover(&program("print(c.read(key).do|wn)")).contains("down: bool"));
        // The names of parameters are only for Kraken.
        let marked = block.replace("(r:", "(|r:") + "fn main() {}\n";
        assert!(ask(&marked, "rename", vec![("newName", "rect".into())]).get("error").is_null());
    }

    /// What is `pub` in a block of C is known in the other files too, and the rest isn't.
    #[test]
    fn names_of_c_in_other_files() {
        const C: &str = "extern \"C\" from \"a.h\" {\n    pub const MOST: i32\n    /// Where it is.\n    pub struct Rect { dstW: f32, type: i32 }\n    pub fn area(r: *Rect) -> f64\n    fn hidden()\n    fn used()\n}\npub fn go() { used() }\n";
        let main = "import \"c\"\n\nfn main() {\n    let r = c.Rect(dstW: 1.0, type: 2)\n    print(c.area(&r), c.MOST, r.type)\n}\n";
        let mut server = opened(&[("c.kr", C), ("main.kr", main)]);
        assert_eq!(errors_in(&server, "main.kr"), [""; 0]);
        let mut found = labels_in(&mut server, "main.kr", ("c.", "area"));
        found.sort();
        assert_eq!(found, ["MOST", "Rect", "area", "go"]);
        let found = labels_in(&mut server, "main.kr", ("r.", "type"));
        assert!(["dstW", "type"].iter().all(|name| found.contains(&name.to_string())), "{found:?}");
        let mut shown = |at: (&str, &str)| ask_in(&mut server, "main.kr", at, "hover", &[]).get("result").to_string();
        assert!(shown(("= c.", "Rect")).contains("Where it is."));
        assert!(shown(("print(c.", "area")).contains("pub fn c.area(r: *Rect) -> f64"));
        for (at, name) in [(("= c.", "Rect"), "Rect"), (("print(c.", "area"), "area"), (("), c.", "MOST"), "MOST"), (("r.", "type"), "type")] {
            assert_eq!(places_in(&ask_in(&mut server, "main.kr", at, "definition", &[])).len(), 1, "{name}");
            let reply = ask_in(&mut server, "main.kr", at, "rename", &[("newName", "other")]);
            let why = format!("`{name}` has to keep this name, because C has it with this name");
            assert_eq!(reply.get("error").get("message").as_str(), Some(&why[..]));
        }
        let unused = server.docs[&uri("c.kr")].analysis.lints.iter().map(|lint| lint.message.clone());
        assert_eq!(unused.collect::<Vec<_>>(), ["`hidden` is never called"]);
        let without = main.replace("import \"c\"\n\n", "").replace("c.", "");
        let titles: Vec<String> = fixes(&[("main.kr", &without), ("c.kr", C)], "main.kr").into_iter().map(|(title, _)| title).collect();
        for name in ["Rect", "area"] {
            assert!(titles.contains(&format!("Import `{name}` from \"c\"")), "{titles:?}");
        }
    }

    /// `encode` and `decode` aren't in the trait, because each type has other ones. JSON still calls them.
    #[test]
    fn the_functions_for_json_keep_their_names() {
        let program = |own: &str, in_impl: &str| {
            format!(
                "import {{ Encodable }} from \"std/json\"\nstruct S {{\n    n: int\n{own}}}\nimpl Encodable for S {{\n{in_impl}}}\nfn main() {{ print(S(n: 1).n) }}\n"
            )
        };
        let encode = "    fn |encode(&self) -> int { return self.n }\n";
        for src in [program("", encode), program(encode, "")] {
            let reply = ask(&src, "rename", vec![("newName", "stop".into())]);
            let reason = "`encode` has to keep this name, because JSON calls it";
            assert_eq!(reply.get("error").get("message").as_str(), Some(reason), "{src}");
            let (server, ..) = open(&src);
            let lints: Vec<&str> = server.docs[URI].analysis.lints.iter().map(|l| l.message.as_str()).collect();
            assert_eq!(lints, [""; 0], "{src}");
        }
        // JSON calls these three without their names in the program.
        let src = "import { Codable, Field, ListOf } from \"std/json\"\nstruct Each {\n    n: int\n    fn next(&mut self) -> int? { return self.n }\n}\nstruct S {\n    n: int\n    fn new() -> S { return S(n: 0) }\n    fn is_empty(&self) -> bool { return self.n == 0 }\n}\nimpl Codable for S {\n    fn encode(&self) -> ListOf[Each] { return ListOf(Each(n: self.n)) }\n    fn decode(all: [int]) -> S { return S(n: all.len() as int) }\n}\nstruct T { s: S }\nimpl Codable for T {\n    fn fields() -> [&str: [Field]] { return [\"s\": [Field.OmitEmpty]] }\n}\nfn main() { print(T(s: S(n: 1)).s.n) }\n";
        let never = |src: &str| {
            let (server, ..) = open(&format!("{src}|"));
            let lints = server.docs[URI].analysis.lints.iter().map(|l| l.message.clone());
            lints.filter(|text| text.ends_with("is never called")).collect::<Vec<_>>()
        };
        assert_eq!(never(src), [""; 0]);
        assert_eq!(never(&src.replace("[Field.OmitEmpty]", "[]")), ["`new` is never called", "`is_empty` is never called"]);
        let list = src.replace("ListOf[Each]", "[int]").replace("ListOf(Each(n: self.n))", "[Each(n: 1).n]");
        assert_eq!(never(&list), ["`next` is never called"]);
        // Without the `impl`, it's a function as every other.
        let src = program(encode, "").replace("impl Encodable for S {\n}\n", "");
        assert!(ask(&src, "rename", vec![("newName", "stop".into())]).get("error").is_null());
    }

    /// Only `close` can run by itself. A normal function called `close` can get any name.
    #[test]
    fn renaming_the_function_that_closes() {
        let asked = |src: &str, method: &str| {
            let reply = ask(src, method, vec![("newName", "stop".into())]);
            let refused = reply.get("error").get("message").as_str().map(String::from);
            refused.map_or_else(|| Ok(reply.get("result").clone()), Err)
        };
        let program = |start: &str, name: &str, call: &str| {
            format!(
                "struct S {{\n    n: int\n\n    {start} {name}(self) {{ print(self.n) }}\n}}\nfn main() {{\n    let s = S(n: 1)\n    s.{call}()\n}}\n"
            )
        };
        let reason = "`close` has to keep this name, because `auto fn close` runs by itself";
        for (name, call) in [("|close", "close"), ("close", "clo|se")] {
            for start in ["auto fn", "pub auto fn"] {
                let src = program(start, name, call);
                for method in ["rename", "prepareRename"] {
                    assert_eq!(asked(&src, method), Err(reason.to_string()), "{src}");
                }
            }
            let src = program("fn", name, call);
            assert!(!asked(&src, "prepareRename").expect("a range").is_null());
            let after = edited(
                &src,
                asked(&src, "rename")
                    .expect("edits")
                    .get("changes")
                    .get(URI),
            );
            assert_eq!(after, program("fn", "stop", "stop"));
        }
        // The other names around it can still change.
        let src = program("auto fn", "close", "close").replace("s.close", "|s.close");
        assert!(asked(&src, "rename").is_ok());
    }

    #[test]
    fn values_that_close_themselves() {
        let src = "struct Lock {\n    id: int\n\n    // Lets others in.\n    auto fn close(self) {}\n}\n\nstruct Holder { lock: Lock }\n\nfn f(lock: Lock, held: Holder, id: int, seen: &Lock, far: &&Lock, only: &&mut int, all: &[Lock], sees: &[&Lock], own: &mut Lock) {\n    BODY\n}\n";
        let shown = hover(&src.replace("BODY", "lock.cl|ose()"));
        assert!(
            shown.contains("auto fn Lock.close(self)") && shown.contains("Lets others in."),
            "{shown}"
        );
        for (value, copies) in [
            ("lock", false),
            ("held", false),
            ("seen", false),
            ("all", false),
            ("own", false),
            // This only copies a pointer.
            ("far", true),
            ("only", false),
            ("sees", true),
            ("id", true),
        ] {
            let labels = labels(&src.replace("BODY", &format!("{value}.|")));
            assert_eq!(
                labels.contains(&"copy".to_string()),
                copies,
                "{value}: {labels:?}"
            );
        }
    }

    #[test]
    fn completion_in_imports() {
        for (src, want) in [
            ("import |", &[][..]),
            ("import \"|\"", &["std"]),
            ("import \"a\" |", &["as"]),
            ("import \"a\" a|", &["as"]),
            ("import \"a\" as |", &[]),
            ("import \"a\" as b |", &[]),
            ("import A |", &["from", "as"]),
            ("import A f|", &["from", "as"]),
            ("import A as |", &[]),
            ("import A as B |", &["from"]),
            ("import A from |", &[]),
            ("import A from \"a\" |", &[]),
            ("import { |", &[]),
            ("import { A |", &["as"]),
            ("import { A, |", &[]),
            ("import {\n    A,\n    |\n}", &[]),
            ("import { A as B |", &[]),
            ("import { A as B, C |", &["as"]),
            ("import { A } |", &["from"]),
            ("import {\n    A\n} |", &["from"]),
            ("import \"a\"\nimport B |\n\nfn main() {}", &["from", "as"]),
            ("pub |", &["fn", "struct", "enum", "const"]),
            ("pub |\nfn main() {}", &["fn", "struct", "enum", "const"]),
            ("struct S {\n    pub |\n}", &["fn", "auto fn close(self)"]),
            ("struct S {\n    pub |\n\n    fn close(self) {}\n}", &["fn"]),
            ("enum S {\n    A\n    pub |\n}", &["fn"]),
            ("extern \"C\" from \"a.h\" {\n    struct A { a: i32 }\n    pub |\n}", &["fn", "struct", "union", "const"]),
            ("extern \"C\" from \"a.h\" {}\nstruct S {\n    pub |\n}", &["fn", "auto fn close(self)"]),
            (
                "struct S { a: int }\npub s|",
                &["fn", "struct", "enum", "const"],
            ),
            // A new name comes next.
            ("const |", &[]),
            ("pub const A|", &[]),
            ("fn main() {}\ntest |", &[]),
            // Another file declares these.
            ("import \"a\"\nfn main() { a.| }", &[]),
            ("import \"a\"\nfn main() { let b = a.B.| }", &[]),
            ("import \"a\"\nfn f(b: &a.B) { b.| }", &[]),
            ("import B from \"a\"\nfn f(b: &B) { b.| }", &[]),
            ("import B from \"a\"\nfn main() { B.| }", &[]),
        ] {
            assert_eq!(labels(src), want, "{src}");
        }
        let after = labels("import \"net/http\"\nimport A as B from \"a\"\nfn main() {\n    |\n}");
        for name in ["http", "B", "pub", "import", "let"] {
            assert!(after.contains(&name.to_string()), "{name}");
        }
        assert!(!after.contains(&"A".to_string()));
        assert!(labels("import \"a\"\n|").contains(&"struct".to_string()));
        assert!(labels("import { A } from \"a\"\n|").contains(&"struct".to_string()));
        assert!(labels("import \"a\"\nfn f(x: |").contains(&"a".to_string()));
        // Here `const` is a name, so no new name comes after it.
        assert_eq!(labels("const A = 1\nconst |"), [""; 0]);
        assert!(labels("const A = 1 +\n    const |").contains(&"A".to_string()));
        // `const` and `test` only start something at the top of a file.
        for (src, declares) in [
            ("|", true),
            ("import \"a\"\nc|", true),
            ("fn main() {}\n|", true),
            ("const A = 1; |", true),
            ("const A = |", false),
            ("fn main() {\n    |\n}", false),
            ("fn main() {\n    const |\n}", false),
            ("fn main() {\n    let a = 1\n    |\n}", false),
            ("fn main() {\n    if true { f() }\n    |", false),
            // The next line starts something new, unless this one can't be the end.
            ("const A = 1\n|", true),
            ("const A = -1.5\n\n// B.\n|", true),
            ("// B.\n|", true),
            ("// B.\n\n|", true),
            ("const A = 1.5\n\n// B.\n\n|", true),
            ("const A = 'a'\n|", true),
            ("const A = \"a\"\n|", true),
            ("const A = true\n|", true),
            ("const A: int? = none\n|", true),
            ("const A = B\n|", true),
            ("const A = (1 + 2)\n|", true),
            ("const A = [\n    1,\n    2\n]\n|", true),
            ("const from = 1\nconst A = from\n|", true),
            ("const test = 1\nconst A = test\n|", true),
            ("import a from \"a\"\n|", true),
            ("import \"a\" as b\n|", true),
            ("const A =\n    |", false),
            ("const A =\n\n    // One.\n    |", false),
            ("const A = 1 +\n    |", false),
            ("const A = 1 <<\n    |", false),
            ("const A = !\n    |", false),
            ("const A = B ?\n    |", false),
            ("const A = B ? 1 :\n    |", false),
            ("const A = int.\n    |", false),
            ("const A = (\n    |", false),
            ("const A = (1\n    |", false),
            ("const A = [\n    1,\n    |", false),
            ("const A = [\n    [1],\n    [2]\n    |", false),
            ("const A:\n    |", false),
            ("fn f() ->\n    |", false),
            ("fn f() -> int fails\n    |", false),
            ("fn f(a: &str) -> &str from\n    |", false),
            ("fn f(a: &str) -> &str? from\n    |", false),
            ("fn f(a: &str, b: &str) -> &str from a,\n    |", false),
            ("fn f(\n    a: int\n    |", false),
            ("fn f[\n    T\n    |", false),
            ("import a from\n|", false),
            ("import { a } from\n|", false),
            ("import \"a\" as\n|", false),
            ("pub\n|", false),
            ("fn f() {}\npub\n|", false),
            ("auto\n|", false),
            ("pub auto\n|", false),
            ("const\n|", false),
            ("fn f() {}\ntest\n|", false),
            ("struct\n|", false),
        ] {
            let found = labels(src);
            for word in DECLARES {
                assert_eq!(found.iter().any(|l| l == word), declares, "{src}: {word}");
            }
        }
    }

    #[test]
    fn imported_names_everywhere_else() {
        // The warnings are only about names that really aren't used, and `mut` stays.
        let analysis = &read(IMPORTS.to_string()).analysis;
        assert_eq!(analysis.lints, []);
        // This `push` could be a function that doesn't change `x`.
        for src in [
            "import \"a\"\nfn main() { let x = a.get(); x.push(1) }",
            "import \"a\"\nfn main() { let x = a.B.new(); x.push(1) }",
            "fn f[T](s: T) { let x = s; x.push(1) }",
        ] {
            assert_eq!(read(src.to_string()).analysis.lints, [], "{src}");
        }
        let count = |after: &str, before: &str| {
            let reply = ask(&in_imports(after, before), "references", Vec::new());
            reply.get("result").as_arr().len()
        };
        // `Light.Off` isn't the `Off` of a type that isn't known.
        assert_eq!(count("Light { ", "Off"), 1);
        assert_eq!(count("net/", "http"), 5);
        assert_eq!(count("as ", "j"), 2);
        assert_eq!(count("import ", "Client"), 2);
        assert_eq!(count("import { ", "Headers"), 3);

        // `http` is a namespace, and the text in the import keeps its own colour.
        let reply = ask(
            "import \"a/b\"\nimport \"c\" as d\nfn f() { b.g(d.h()) }|",
            "semanticTokens/full",
            Vec::new(),
        );
        let data = reply.get("result").get("data").as_arr().to_vec();
        let kinds: Vec<_> = data.chunks(5).map(|t| t[3].as_usize()).collect();
        assert_eq!(kinds, [9, 4, 9, 9].map(Some));
        let reply = ask("import \"a\" as a|", "semanticTokens/full", Vec::new());
        assert_eq!(reply.get("result").get("data").as_arr().len(), 5);

        // No help is better than help for something else with the same name.
        let help = |src: &str| {
            ask(src, "signatureHelp", Vec::new())
                .get("result")
                .is_null()
        };
        assert!(help("import \"a\"\nfn g(x: int) {}\nfn main() { a.g(|) }"));
        assert!(help("import \"a\"\nfn main() { a.copy(|) }"));
        assert!(!help("import \"a\"\nfn g(x: a.B) {}\nfn main() { g(|) }"));

        // The quick fix takes the whole line away.
        let src = "|import \"a\"\nimport \"b\"\n\nfn main() { b.run() }\n";
        let text = src.replacen('|', "", 1);
        let files = [
            ("main.kr", text.as_str()),
            ("a.kr", ""),
            ("b.kr", "pub fn run() {}"),
        ];
        let server = opened(&files);
        let doc = &server.docs[URI];
        let actions = doc.code_actions(&doc.range(Span::new(0, 1)), &Json::Null, &server.open);
        let action = &actions.as_arr()[0];
        assert_eq!(action.get("title").as_str(), Some("Remove this import"));
        let edits = action.get("edit").get("changes").get(URI).clone();
        assert_eq!(
            edited(src, &edits),
            "import \"b\"\n\nfn main() { b.run() }\n"
        );
    }

    const TOP: &str = "/no-such-folder";

    /// The path and the text of each file.
    pub(crate) type Files = Vec<(String, String)>;

    /// A program with a module in a file and one in a folder.
    const PROGRAM: [(&str, &str); 4] = [
        (
            "main.kr",
            "\
import \"net/http\"
import Client from \"web\"
import { Headers, Cookie as Jar, limit } from \"web\"

fn main() {
    let client = Client.new(\"x\")
    let page = http.get(&client, \"/\")
    let jar = Jar(name: str(\"a\"))
    let box = http.Box.of(page.size())
    when page.status {
        http.Status.Ok { print(page.body) }
        Bad(code) { print(code) }
    }
    let inner = box.item
    print(Headers.new().count, jar.name, limit(), inner)
}
",
        ),
        (
            "web.kr",
            "\
// Talks to a server.
pub struct Client {
    pub url: str
    tries: int

    // Makes one.
    pub fn new(url: &str) -> Client { return Client(url: str(url), tries: limit()) }

    pub fn left(&self) -> int { return self.secret() }

    fn secret(&self) -> int { return self.tries }
}

pub struct Headers {
    pub count: int

    pub fn new() -> Headers { return Headers(count: 0) }
}

pub struct Cookie { pub name: str }

pub fn limit() -> int { return 3 }

fn hidden() -> int { return limit() }
",
        ),
        (
            "net/http/get.kr",
            "\
import Client from \"web\"

pub struct Page {
    pub body: str
    pub status: Status
    length: int

    pub fn size(&self) -> int { return self.length }
}

// Reads a page.
pub fn get(client: &Client, at: &str) -> Page { return made(client.url.copy(), at) }
",
        ),
        (
            "net/http/status.kr",
            "\
pub enum Status { Ok, Bad(code: int) }

pub struct Box[T] {
    pub item: T

    pub fn of(item: T) -> Box[T] { return Box[T](item: item) }
}

fn made(body: str, at: &str) -> Page { return Page(body: body, status: Status.Ok, length: at.len() as int) }

fn forgotten() {}
",
        ),
    ];

    fn uri(path: &str) -> String {
        format!("file://{TOP}/{path}")
    }

    fn tell(server: &mut Server, method: &str, path: &str, text: &str) -> Vec<Json> {
        tell_of(server, method, &uri(path), text)
    }

    /// The same for any file, also one on the disk.
    fn tell_of(server: &mut Server, method: &str, uri: &str, text: &str) -> Vec<Json> {
        let document = Json::obj([("uri", uri.into()), ("text", text.into())]);
        let change = Json::obj([("text", text.into())]);
        let params = Json::obj([
            ("textDocument", document),
            ("contentChanges", vec![change].into()),
        ]);
        let mut sent = server.handle(&notification(&format!("textDocument/{method}"), params));
        sent.extend(std::iter::from_fn(|| server.check_next()));
        sent
    }

    /// Opens every file of a program.
    fn opened(files: &[(&str, &str)]) -> Server {
        let mut server = Server {
            snippets: true,
            ..Server::default()
        };
        for (path, text) in files {
            tell(&mut server, "didOpen", path, text);
        }
        server
    }

    /// Asks about the place before the first `before` that comes after `after` in this file.
    fn ask_in(
        server: &mut Server,
        path: &str,
        at: (&str, &str),
        method: &str,
        extra: &[(&str, &str)],
    ) -> Json {
        ask_of(server, &uri(path), at, method, extra)
    }

    fn ask_of(
        server: &mut Server,
        uri: &str,
        (after, before): (&str, &str),
        method: &str,
        extra: &[(&str, &str)],
    ) -> Json {
        let doc = &server.docs[uri];
        let src = &doc.text.src;
        let from = src.find(after).expect(after) + after.len();
        let at = from + src[from..].find(before).expect(before);
        let mut params = vec![
            (
                "textDocument".to_string(),
                Json::obj([("uri", uri.into())]),
            ),
            ("position".to_string(), doc.text.position(at)),
        ];
        params.extend(extra.iter().map(|(k, v)| (k.to_string(), (*v).into())));
        let request = Json::obj([
            ("id", 1.into()),
            ("method", format!("textDocument/{method}").into()),
            ("params", Json::Obj(params)),
        ]);
        server.handle(&request)[0].clone()
    }

    fn labels_in(server: &mut Server, path: &str, at: (&str, &str)) -> Vec<String> {
        let reply = ask_in(server, path, at, "completion", &[]);
        let items = reply.get("result").as_arr().iter();
        items
            .filter_map(|i| i.get("label").as_str().map(String::from))
            .collect()
    }

    /// `web.kr:2` for each place in a reply, in the order of the files.
    fn places_in(reply: &Json) -> Vec<String> {
        let result = reply.get("result");
        let one = std::slice::from_ref(result);
        let places = if result.as_arr().is_empty() {
            one
        } else {
            result.as_arr()
        };
        let mut found: Vec<(String, usize)> = places
            .iter()
            .filter_map(|place| {
                let path = place
                    .get("uri")
                    .as_str()?
                    .strip_prefix(&uri(""))?
                    .to_string();
                let line = place.get("range").get("start").get("line").as_usize()?;
                Some((path, line + 1))
            })
            .collect();
        found.sort();
        found
            .iter()
            .map(|(path, line)| format!("{path}:{line}"))
            .collect()
    }

    /// Asks who calls a function, or what it calls. `item` is what an earlier reply said about it.
    fn ask_calls(server: &mut Server, item: &Json, incoming: bool) -> Json {
        let what = if incoming { "incoming" } else { "outgoing" };
        let request = Json::obj([
            ("id", 1.into()),
            ("method", format!("callHierarchy/{what}Calls").into()),
            ("params", Json::obj([("item", item.clone())])),
        ]);
        let reply = server.handle(&request)[0].clone();
        assert!(reply.get("error").is_null(), "{reply}");
        reply.get("result").clone()
    }

    /// The text of a range in one of the files that a server knows.
    fn text_in(server: &Server, uri: &str, range: &Json) -> String {
        let doc = server.read(uri, Reach::Module).expect("a file");
        let (start, end) = (doc.byte(range.get("start")), doc.byte(range.get("end")));
        doc.text.at(Span::new(start, end)).to_string()
    }

    /// `web.kr Client.new: 5 limit` for each function in a reply: the file it is in, its name, and the
    /// lines of the calls with what is written there.
    fn calls_in(server: &mut Server, item: &Json, incoming: bool) -> Vec<String> {
        let reply = ask_calls(server, item, incoming);
        let show = |call: &Json| {
            let other = call.get(if incoming { "from" } else { "to" });
            let caller = if incoming { other } else { item };
            let calls = call.get("fromRanges").as_arr().iter().map(|range| {
                let caller = caller.get("uri").as_str().expect("a file");
                let line = range.get("start").get("line").as_usize().expect("a line");
                format!("{} {}", line + 1, text_in(server, caller, range))
            });
            let calls = calls.collect::<Vec<_>>().join(", ");
            format!("{}: {calls}", item_name(server, other))
        };
        reply.as_arr().iter().map(show).collect()
    }

    /// `web.kr Client.new`, once every part of the item is checked.
    fn item_name(server: &Server, item: &Json) -> String {
        let name = item.get("name").as_str().expect("a name");
        let uri = item.get("uri").as_str().expect("a file");
        let own_name = name.rsplit('.').next().unwrap_or_default();
        assert_eq!(text_in(server, uri, item.get("selectionRange")), own_name);
        let whole = text_in(server, uri, item.get("range"));
        let start = whole.split(own_name).next().unwrap_or_default();
        let is_test = own_name.starts_with("test \"") && start.is_empty();
        assert!(
            is_test || ["fn ", "pub fn ", "auto fn "].contains(&start),
            "{whole}"
        );
        assert!(whole.ends_with('}'), "{whole}");
        let is_method = item.get("kind").as_usize() == Some(6);
        assert_eq!(is_method, name.contains('.'));
        let file = uri.rsplit_once(TOP).map_or(uri, |(_, path)| &path[1..]);
        format!("{file} {name}")
    }

    /// The function at a place, as the call hierarchy starts with it.
    fn hierarchy_at(server: &mut Server, path: &str, at: (&str, &str)) -> Json {
        let reply = ask_in(server, path, at, "prepareCallHierarchy", &[]);
        assert!(reply.get("error").is_null(), "{reply}");
        let result = reply.get("result");
        assert!(result.is_null() || result.as_arr().len() == 1, "{result}");
        result.as_arr().first().cloned().unwrap_or(Json::Null)
    }

    #[test]
    fn who_calls_what_in_a_program() {
        let server = &mut opened(&PROGRAM);
        // For each place: the function, who calls it, and what it calls.
        for (path, at, name, incoming, outgoing) in [
            (
                "main.kr",
                ("fn ", "main"),
                "main.kr main",
                &[][..],
                &[
                    "web.kr Client.new: 6 new",
                    "net/http/get.kr get: 7 get",
                    "net/http/status.kr Box.of: 9 of",
                    "net/http/get.kr Page.size: 9 size",
                    "web.kr Headers.new: 15 new",
                    "web.kr limit: 15 limit",
                ][..],
            ),
            (
                "web.kr",
                ("pub fn ", "limit"),
                "web.kr limit",
                &[
                    "web.kr Client.new: 7 limit",
                    "web.kr hidden: 24 limit",
                    "main.kr main: 15 limit",
                ],
                &[],
            ),
            // The name in the import means the same function.
            (
                "main.kr",
                ("Jar, ", "limit"),
                "web.kr limit",
                &[
                    "main.kr main: 15 limit",
                    "web.kr Client.new: 7 limit",
                    "web.kr hidden: 24 limit",
                ],
                &[],
            ),
            // A private method, from its call.
            (
                "web.kr",
                ("self.", "secret"),
                "web.kr Client.secret",
                &["web.kr Client.left: 9 secret"],
                &[],
            ),
            // Nothing calls this one.
            (
                "web.kr",
                ("pub fn ", "left"),
                "web.kr Client.left",
                &[],
                &["web.kr Client.secret: 9 secret"],
            ),
            // A private function in another file of the same module.
            (
                "net/http/status.kr",
                ("fn ", "made"),
                "net/http/status.kr made",
                &["net/http/get.kr get: 12 made"],
                &[],
            ),
            (
                "main.kr",
                ("http.", "get"),
                "net/http/get.kr get",
                &["main.kr main: 7 get"],
                &["net/http/status.kr made: 12 made"],
            ),
        ] {
            let item = hierarchy_at(server, path, at);
            assert_eq!(item_name(server, &item), name, "{at:?}");
            assert_eq!(calls_in(server, &item, true), incoming, "{name}");
            assert_eq!(calls_in(server, &item, false), outgoing, "{name}");
        }
        // The module says where a function is from.
        let item = hierarchy_at(server, "main.kr", ("http.", "get"));
        assert_eq!(item.get("detail").as_str(), Some("net/http"));
        let calls = ask_calls(server, &item, true);
        let from = calls.as_arr()[0].get("from");
        assert_eq!(from.get("detail").as_str(), Some("main"));
    }

    #[test]
    fn call_hierarchy_goes_on_from_its_own_items() {
        let server = &mut opened(&PROGRAM);
        // `made` is private, and in a file that `main.kr` doesn't import by name.
        let main = hierarchy_at(server, "main.kr", ("fn ", "main"));
        let get = ask_calls(server, &main, false).as_arr()[1]
            .get("to")
            .clone();
        let made = ask_calls(server, &get, false).as_arr()[0].get("to").clone();
        assert_eq!(item_name(server, &made), "net/http/status.kr made");
        let callers = ["net/http/get.kr get: 12 made"];
        assert_eq!(calls_in(server, &made, true), callers);
        // And back up to `main`.
        let get = ask_calls(server, &made, true).as_arr()[0]
            .get("from")
            .clone();
        let main = ask_calls(server, &get, true).as_arr()[0]
            .get("from")
            .clone();
        assert_eq!(item_name(server, &main), "main.kr main");
        assert_eq!(calls_in(server, &main, true), Vec::<String>::new());
        assert_eq!(calls_in(server, &main, false).len(), 6);
    }

    /// The files of a module share what is private, so a test can be in another file than what it uses.
    const TESTED: [(&str, &str); 3] = [
        (
            "main.kr",
            "import \"util\"\n\nfn main() { print(util.double(2)) }\n",
        ),
        (
            "util/util.kr",
            "\
const LIMIT = 9

pub fn double(n: int) -> int { return n * 2 }

fn tested(n: int) -> int { return n + LIMIT }

fn nobody() {}

test \"here\" { assert(double(1) == 2) }
",
        ),
        (
            "util/util_test.kr",
            "\
const EXPECTED = 10

fn check(n: int) { assert(n == EXPECTED) }

fn before() {}

test \"there\" {
    check(tested(1))
    before()
}
",
        ),
    ];

    #[test]
    fn a_test_in_another_file_of_the_module() {
        let server = &mut opened(&TESTED);
        let unused = |server: &Server, path: &str| -> Vec<String> {
            let problems = server.docs[&uri(path)].problems();
            let message = |p: &Json| p.get("message").as_str().unwrap_or_default().to_string();
            problems.iter().map(message).collect()
        };
        assert_eq!(unused(server, "util/util.kr"), ["`nobody` is never called"]);
        assert_eq!(unused(server, "util/util_test.kr"), [""; 0]);

        let after = renamed(&TESTED, "util/util.kr", ("fn ", "tested"), "proven").expect("works");
        for (path, src) in TESTED {
            let want = src.replace("tested(", "proven(");
            assert!(after.contains(&(path.to_string(), want)), "{after:#?}");
        }

        // The function above a test isn't the one that calls something.
        let item = hierarchy_at(server, "util/util.kr", ("fn ", "tested"));
        let calls = calls_in(server, &item, true);
        assert_eq!(calls, ["util/util_test.kr test \"there\": 8 tested"]);
        let item = hierarchy_at(server, "util/util.kr", ("pub fn ", "double"));
        let calls = calls_in(server, &item, true);
        assert_eq!(
            calls,
            [
                "util/util.kr test \"here\": 9 double",
                "main.kr main: 3 double"
            ]
        );
        let item = hierarchy_at(server, "util/util_test.kr", ("fn ", "before"));
        assert_eq!(calls_in(server, &item, false), [""; 0]);
        // An editor can go on from the test, but nothing calls it.
        let test = ask_calls(server, &item, true).as_arr()[0]
            .get("from")
            .clone();
        assert_eq!(test.get("name").as_str(), Some("test \"there\""));
        for incoming in [true, false] {
            assert!(ask_calls(server, &test, incoming).as_arr().is_empty());
        }
    }

    /// A constant can call something too, which the compiler refuses. The function before it doesn't.
    #[test]
    fn calls_outside_of_functions() {
        let main = "\
fn target() -> int { return 1 }
fn unrelated() {}
const X = target()
test \"t\" { unrelated() }
const Y = target() + target()
fn main() { unrelated() }
const Z = target()
";
        let server = &mut opened(&[("main.kr", main)]);
        let item = hierarchy_at(server, "main.kr", ("fn ", "target"));
        assert_eq!(calls_in(server, &item, true), [""; 0]);
        for name in ["unrelated", "target"] {
            let item = hierarchy_at(server, "main.kr", ("fn ", name));
            assert_eq!(calls_in(server, &item, false), [""; 0], "{name}");
        }
        let item = hierarchy_at(server, "main.kr", ("fn ", "unrelated"));
        assert_eq!(
            calls_in(server, &item, true),
            [
                "main.kr test \"t\": 4 unrelated",
                "main.kr main: 6 unrelated"
            ]
        );
        let item = hierarchy_at(server, "main.kr", ("fn ", "main"));
        let calls = calls_in(server, &item, false);
        assert_eq!(calls, ["main.kr unrelated: 6 unrelated"]);
    }

    /// What each button in a file runs: the line, the title, the command and what goes with it.
    fn buttons(server: &mut Server, path: &str) -> Vec<String> {
        let reply = ask_in(server, path, ("", ""), "codeLens", &[]);
        let show = |lens: &Json| {
            let line = lens.get("range").get("start").get("line").as_usize();
            let command = lens.get("command");
            let word = |name: &str| command.get(name).as_str().expect(name).to_string();
            let arguments = command.get("arguments").as_arr();
            assert_eq!(arguments[0].as_str(), Some(&uri(path)[..]));
            let name = arguments.get(1).and_then(Json::as_str).unwrap_or("-");
            let line = line.expect("a line") + 1;
            format!("{line} {}: {} {name}", word("title"), word("command"))
        };
        reply.get("result").as_arr().iter().map(show).collect()
    }

    #[test]
    fn buttons_that_run_the_program_and_its_tests() {
        const MAIN: &str = "\
struct S {
    fn main(&self) {}
}

test \"adds \\\"up\\\"\" { assert(true) }

fn test(main: int) -> int { return main }

fn main() {
    S().main()
    print(test(1))
}
test \"second\" {
    assert(true)
}
";
        let want = [
            "5 Run test: kraken.runTest adds \"up\"",
            "9 Run: kraken.run -",
            "13 Run test: kraken.runTest second",
        ];
        let server = &mut opened(&[("main.kr", MAIN)]);
        assert_eq!(buttons(server, "main.kr"), want);
        // They stay while someone is typing.
        let typing = MAIN.replace("    print(test(1))", "    print(test(");
        tell(server, "didChange", "main.kr", &typing);
        assert_eq!(buttons(server, "main.kr"), want);
        tell(server, "didChange", "main.kr", "fn other() {}\n");
        assert_eq!(buttons(server, "main.kr"), [""; 0]);

        // `kraken` can only run a file that is on the disk.
        let new = "untitled:Untitled-1";
        let document = Json::obj([("uri", new.into()), ("text", "fn main() {}".into())]);
        let params = Json::obj([("textDocument", document)]);
        server.handle(&notification("textDocument/didOpen", params.clone()));
        let reply = server.request("textDocument/codeLens", &params);
        assert!(reply.expect("an answer").as_arr().is_empty());
    }

    /// The messages about each `kraken.toml`: the end of its address, and every problem in it with its
    /// line.
    fn about_manifests(sent: &[Json]) -> Vec<(String, Vec<String>)> {
        let params = sent.iter().map(|message| message.get("params"));
        let found = params.filter_map(|params| {
            let folder = params.get("uri").as_str()?.strip_suffix("/kraken.toml")?;
            let show = |problem: &Json| {
                let line = problem.get("range").get("start").get("line").as_usize();
                let message = problem.get("message").as_str().expect("a message");
                format!("{} {message}", line.expect("a line") + 1)
            };
            let problems = params.get("diagnostics").as_arr().iter().map(show);
            let name = folder.rsplit('/').next().unwrap_or_default();
            Some((name.to_string(), problems.collect()))
        });
        found.collect()
    }

    #[test]
    fn mistakes_in_the_manifest_of_a_project() {
        let folder = Folder::new("manifest");
        let write = |path: &str, text: &str| {
            let path = folder.0.join(path);
            fs::create_dir_all(path.parent().expect("a folder")).expect("a folder");
            fs::write(path, text).expect("a file");
        };
        let note = |server: &mut Server, method: &str, path: &str, text: &str| {
            let uri = uri_of(&folder.0.join(path));
            let document = Json::obj([("uri", uri.as_str().into()), ("text", text.into())]);
            let change = Json::obj([("text", text.into())]);
            let params = Json::obj([
                ("textDocument", document),
                ("contentChanges", vec![change].into()),
            ]);
            let method = format!("textDocument/{method}");
            about_manifests(&server.handle(&notification(&method, params)))
        };
        let on_the_disk = |server: &mut Server| {
            let method = "workspace/didChangeWatchedFiles";
            let params = Json::obj([("changes", Vec::new().into())]);
            about_manifests(&server.handle(&notification(method, params)))
        };
        let shop = |problems: &[&str]| {
            let problems = problems.iter().map(|p| p.to_string()).collect();
            vec![("shop".to_string(), problems)]
        };
        let good = "[package]\nname = \"shop\"\nversion = \"1.0.0\"\n";
        write("shop/kraken.toml", good);
        write("shop/src/main.kr", "fn main() {}\n");
        write("shop/src/web/web.kr", "pub fn f() {}\n");
        let server = &mut Server::default();
        assert_eq!(
            note(server, "didOpen", "shop/src/web/web.kr", "pub fn f() {}\n"),
            []
        );
        assert_eq!(on_the_disk(server), []);

        // Every mistake is shown once, and goes away when it is fixed.
        let wrong = "[package]\nname = \"shop\"\nversoin = \"1.0.0\"\nentry = \"src/app.kr\"\n";
        write("shop/kraken.toml", wrong);
        let mistakes = shop(&[
            "1 missing `version` in `[package]`",
            "3 unknown key `versoin` in `[package]`\nhelp: did you mean `version`?",
            "4 entry file `src/app.kr` does not exist",
        ]);
        assert_eq!(on_the_disk(server), mistakes);
        assert_eq!(on_the_disk(server), []);
        assert_eq!(
            note(
                server,
                "didChange",
                "shop/src/web/web.kr",
                "pub fn g() {}\n"
            ),
            []
        );
        // Saving a file can add the one that was missing.
        fs::remove_file(folder.0.join("shop/src/main.kr")).expect("removed");
        write("shop/kraken.toml", good);
        assert_eq!(on_the_disk(server)[0].1.len(), 1);
        write("shop/src/main.kr", "fn main() {}\n");
        assert_eq!(note(server, "didSave", "shop/src/main.kr", ""), shop(&[]));
        assert_eq!(note(server, "didSave", "shop/src/main.kr", ""), []);
        write("shop/kraken.toml", wrong);
        assert_eq!(on_the_disk(server), mistakes);
        // An editor that can't watch files gets the news with the next change.
        write("shop/kraken.toml", good);
        assert_eq!(
            note(server, "didChange", "shop/src/web/web.kr", "fn f() {}\n"),
            shop(&[])
        );

        // Parts that only a Mac can build are no mistake, on every computer.
        write("shop/mac/window.m", "");
        let c = "[c]\nsources = [\"mac/window.m\"]\nframeworks = [\"Metal\"";
        write("shop/kraken.toml", &format!("{good}{c}]\n"));
        assert_eq!(on_the_disk(server), []);
        write("shop/kraken.toml", &format!("{good}{c}, \"Cocoa.framework\"]\n"));
        let wrong = "6 `frameworks` needs only the name of a framework\nhelp: write `\"Cocoa\"`";
        assert_eq!(on_the_disk(server), shop(&[wrong]));
        write("shop/kraken.toml", good);
        assert_eq!(on_the_disk(server), shop(&[]));

        // Something that isn't about a place in the file.
        fs::remove_file(folder.0.join("shop/src/main.kr")).expect("removed");
        let missing = "1 cannot find default entry file `src/main.kr`\nhelp: create `src/main.kr`, or set `entry` in `[package]` inside `kraken.toml`";
        let missing = format!("{missing}. For a library, add `kraken = \"{}\"` there", this_middle());
        assert_eq!(on_the_disk(server), shop(&[&missing]));
        assert_eq!(
            note(server, "didClose", "shop/src/web/web.kr", ""),
            shop(&[])
        );
        assert_eq!(on_the_disk(server), []);

        // The place where a name was used first.
        write("shop/kraken.toml", &format!("{good}name = \"b\"\n"));
        let uri = uri_of(&folder.0.join("shop/src/web/web.kr"));
        let document = Json::obj([("uri", uri.as_str().into()), ("text", "".into())]);
        let params = Json::obj([("textDocument", document)]);
        let sent = server.handle(&notification("textDocument/didOpen", params));
        let first = &sent[1].get("params").get("diagnostics").as_arr()[0];
        let related = &first.get("relatedInformation").as_arr()[0];
        let start = related.get("location").get("range").get("start");
        assert_eq!(start.get("line").as_usize(), Some(1), "{first}");
        let message = first.get("message").as_str();
        assert_eq!(message, Some("duplicate key `name`\ndefined again here"));
    }

    fn this_middle() -> String {
        manifest::THIS_KRAKEN.rsplit_once('.').expect("has three numbers").0.to_string()
    }

    /// The files in `examples/` and `tests/` of a library are programs of their own, and use it as all others do.
    #[test]
    fn renaming_in_a_library_and_its_examples() {
        let folder = Folder::new("library_rename");
        let toml = format!("[package]\nname = \"my-paint\"\nversion = \"1.0.0\"\nkraken = \"{}\"\n", this_middle());
        let files = [
            ("src/p.kr", "pub struct Color { pub n: int }\npub fn red() -> Color { return Color(n: own()) }\nfn own() -> int { return 1 }\n"),
            ("src/names/n.kr", "import \"my_paint\"\npub fn find() -> int { return 1 }\n"),
            ("examples/show.kr", "import \"my_paint\"\nimport \"more\"\nfn main() { print(my_paint.red().n, more.two()) }\n"),
            ("examples/more/m.kr", "import red from \"my_paint\"\npub fn two() -> int { return red().n * 2 }\n"),
            ("examples/own.kr", "fn red() {}\nfn blue() {}\nfn main() { red() }\n"),
            ("tests/t.kr", "import red as r from \"my_paint\"\ntest \"red\" { assert(r().n == 1) }\n"),
        ];
        let write = |path: &str, text: &str| {
            let path = folder.0.join(path);
            fs::create_dir_all(path.parent().expect("a folder")).expect("a folder");
            fs::write(path, text).expect("a file");
        };
        write("kraken.toml", &toml);
        // Another project in here, which is not a part of the library.
        write("site/kraken.toml", "[package]\nname = \"site\"\nversion = \"1.0.0\"\n[dependencies]\nmy_paint = { path = \"..\" }\n");
        write("site/src/main.kr", "import \"my_paint\"\nfn main() { my_paint.red() }\n");
        files.iter().for_each(|(path, text)| write(path, text));
        let at = |path: &str| uri_of(&folder.0.join(path));
        let server = &mut Server::default();
        let renamed = |server: &mut Server, path: &str, place: (&str, &str), name: &str| {
            let text = fs::read_to_string(folder.0.join(path)).expect("a file");
            tell_of(server, "didOpen", &at(path), &text);
            let reply = ask_of(server, &at(path), place, "rename", &[("newName", name)]);
            tell_of(server, "didClose", &at(path), &text);
            if let Some(why) = reply.get("error").get("message").as_str() {
                return Err(why.to_string());
            }
            let changes = reply.get("result").get("changes");
            let Json::Obj(all) = changes else { panic!("{reply}") };
            assert!(all.iter().all(|(uri, _)| files.iter().any(|(path, _)| at(path) == *uri)), "{changes}");
            let after = files.iter().map(|(path, text)| (*path, changed(text, changes.get(&at(path)))));
            Ok(after.filter(|(path, new)| files.iter().any(|(there, old)| there == path && old != new)).collect::<Vec<_>>())
        };
        let want = |old: &str, new: &str| {
            let with = files[..4].iter().chain(&files[5..]).map(|(path, text)| (*path, text.replace(old, new)));
            with.filter(|(path, new)| files.iter().any(|(there, old)| there == path && old != new)).collect::<Vec<_>>()
        };
        // From the library, from an example, from a file that an example imports, and from a test.
        let green: Vec<_> = want("red()", "green()").into_iter().map(|(path, text)| (path, text.replace("import red", "import green"))).collect();
        let test = ("tests/t.kr", files[5].1.replace("import red", "import green"));
        let green: Vec<_> = green.into_iter().filter(|(path, _)| *path != "tests/t.kr").chain([test]).collect();
        for (path, place) in [("src/p.kr", ("fn ", "red")), ("examples/show.kr", ("my_paint.", "red")), ("examples/more/m.kr", ("return ", "red")), ("tests/t.kr", ("import ", "red"))] {
            assert_eq!(renamed(server, path, place, "green").as_ref(), Ok(&green), "{path}");
        }
        // The names of one file, and what is private, stay where they are.
        assert_eq!(renamed(server, "tests/t.kr", ("as ", "r"), "x").map(|all| all.len()), Ok(1));
        assert_eq!(renamed(server, "src/p.kr", ("fn ", "own"), "one"), Ok(want("own()", "one()")));
        assert_eq!(renamed(server, "site/src/main.kr", ("my_paint.", "red"), "green").unwrap_err(), "`red` is part of the library `my_paint`, and other programs can use it too");
        assert_eq!(renamed(server, "examples/own.kr", ("fn ", "red"), "green").map(|all| all.len()), Ok(1));

        let text = files[0].1;
        tell_of(server, "didOpen", &at("src/p.kr"), text);
        let reply = ask_of(server, &at("src/p.kr"), ("fn ", "red"), "references", &[]);
        let mut places: Vec<String> = reply.get("result").as_arr().iter().map(|place| place.get("uri").as_str().unwrap_or_default().replace(&at(""), "")).collect();
        places.sort();
        // In the test, these are the name, the `r` after it, and its use.
        assert_eq!(places, ["examples/more/m.kr", "examples/more/m.kr", "examples/show.kr", "src/p.kr", "tests/t.kr", "tests/t.kr", "tests/t.kr"]);
        // One example is in the way.
        write("examples/more/m.kr", &format!("{}fn blue() {{}}\n", files[3].1));
        let refused = renamed(server, "src/p.kr", ("fn ", "red"), "blue").unwrap_err();
        assert_eq!(refused, "`blue` is already the name of something else here (in `examples/more/m.kr`)");
        write("examples/more/m.kr", "import red from \"my_paint\"\nfn (");
        let refused = renamed(server, "src/p.kr", ("fn ", "red"), "green").unwrap_err();
        assert!(refused.starts_with("fix the syntax errors") && refused.contains("examples/"), "{refused}");
        // Without its libraries, no example finds this one, and so nobody knows what it uses.
        write("examples/more/m.kr", files[3].1);
        write("kraken.toml", &format!("{toml}[dependencies]\nnames = {{ path = \"../nobody\" }}\n"));
        let refused = renamed(server, "src/p.kr", ("fn ", "red"), "green").unwrap_err();
        let start = "repair `kraken.toml` first, so every use can be found: kraken.toml:6:18: the folder `";
        assert!(refused.starts_with(start) && refused.ends_with("/nobody` does not exist"), "{refused}");
        write("kraken.toml", &format!("{toml}[dependencies]\nnames = {{ path = \"site\" }}\n"));
        let refused = renamed(server, "src/p.kr", ("fn ", "red"), "green").unwrap_err();
        assert!(refused.starts_with("repair the libraries of this project first, so every use can be found: ") && refused.contains("site"), "{refused}");
        // Nothing else can use this one.
        assert_eq!(renamed(server, "src/p.kr", ("fn ", "own"), "one"), Ok(want("own()", "one()")));
    }

    #[test]
    fn libraries_of_a_project() {
        let folder = Folder::new("libraries");
        let write = |path: &str, text: &str| {
            let path = folder.0.join(path);
            fs::create_dir_all(path.parent().expect("a folder")).expect("a folder");
            fs::write(path, text).expect("a file");
        };
        let at = |path: &str| uri_of(&folder.0.join(path));
        let library = format!("[package]\nname = \"paint\"\nversion = \"1.0.0\"\nkraken = \"{}\"\n", this_middle());
        write("shop/kraken.toml", "[package]\nname = \"shop\"\nversion = \"1.0.0\"\n[dependencies]\ncolors = { path = \"../paint\" }\n");
        write("shop/src/web/w.kr", "");
        write("paint/kraken.toml", &library);
        write("paint/src/p.kr", "import \"names\"\n// A colour.\npub struct Color { pub n: int }\npub fn red() -> Color { return Color(n: names.find()) }\nfn own() {}\n");
        write("paint/src/names/n.kr", "pub fn find() -> int { return 1 }\n");
        let main = "import \"colors\"\n\nfn main() {\n    let c = colors.red()\n    print(c)\n    print(names.find())\n    colors.own()\n}\n";
        write("shop/src/main.kr", main);
        let server = &mut Server::default();
        let uri = &at("shop/src/main.kr");
        let messages = |sent: &[Json]| {
            let own = sent.iter().map(|m| m.get("params")).filter(|p| p.get("uri").as_str() == Some(uri));
            let all = own.flat_map(|p| p.get("diagnostics").as_arr().to_vec());
            all.map(|d| d.get("message").as_str().unwrap_or_default().to_string()).collect::<Vec<_>>()
        };
        let found = messages(&tell_of(server, "didOpen", uri, main));
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found[0].contains("`names`") && found[1].contains("function `own` is private to \"colors\""), "{found:?}");
        assert!(!found[1].contains("public"), "{found:?}");

        // What leads to the library.
        let mut ask = |after: &str, before: &str, method: &str, extra: &[(&str, &str)]| {
            ask_of(server, uri, (after, before), method, extra).get("result").clone()
        };
        let place = ask("colors.", "red", "definition", &[]);
        assert_eq!(place.get("uri").as_str(), Some(&at("paint/src/p.kr")[..]), "{place}");
        let hover = ask("let ", "c =", "hover", &[]).to_string();
        assert!(hover.contains("Color") && !hover.contains("::"), "{hover}");
        let labels = |reply: Json| {
            let items = reply.as_arr().iter();
            items.filter_map(|i| i.get("label").as_str().map(String::from)).collect::<Vec<_>>()
        };
        assert_eq!(labels(ask("import \"", "colors", "completion", &[])), ["web", "std", "colors"]);

        // Other programs can use it too, so nothing here changes its files.
        let refused = ask_of(server, uri, ("colors.", "red"), "rename", &[("newName", "blue")]);
        let refused = refused.get("error").get("message").as_str().unwrap_or_default().to_string();
        assert_eq!(refused, "`red` is part of the library `colors`, and other programs can use it too");

        // Only words that lead there are suggested.
        let doc = &server.docs[uri];
        let only: Json = vec!["quickfix".into()].into();
        let ways = doc.code_actions(&doc.range(Span::new(0, main.len())), &only, &server.open);
        let ways: Vec<&str> = ways.as_arr().iter().filter_map(|way| way.get("title").as_str()).collect();
        assert_eq!(ways, ["Import \"colors/names\""]);

        let inside = main.replace("import \"colors\"", "import \"colors/\"");
        tell_of(server, "didChange", uri, &inside);
        let reply = ask_of(server, uri, ("colors/", "\""), "completion", &[]);
        assert_eq!(labels(reply.get("result").clone()), ["names"]);
        tell_of(server, "didChange", uri, main);

        // An example of the library uses it by its own name.
        let show = "import \"paint\"\nfn main() { print(paint.red()) }\n";
        write("paint/examples/show.kr", show);
        let example = &at("paint/examples/show.kr");
        let sent = tell_of(server, "didOpen", example, show);
        let mut about = sent.iter().map(|m| m.get("params")).filter(|p| p.get("uri").as_str() == Some(example));
        assert!(about.next().is_some_and(|p| p.get("diagnostics").as_arr().is_empty()), "{sent:?}");
        let reply = ask_of(server, example, ("import \"", "paint"), "completion", &[]);
        assert_eq!(labels(reply.get("result").clone()), ["std", "paint"]);
        tell_of(server, "didClose", example, show);

        // A mistake in the library is shown where the project names it, and everything is checked again after it.
        let on_the_disk = |server: &mut Server| {
            let change = Json::obj([("uri", at("paint/kraken.toml").as_str().into())]);
            let params = Json::obj([("changes", vec![change].into())]);
            let mut sent = server.handle(&notification("workspace/didChangeWatchedFiles", params));
            sent.extend(std::iter::from_fn(|| server.check_next()));
            sent
        };
        write("paint/kraken.toml", &format!("{library}licence = 1\n"));
        let sent = on_the_disk(server);
        let there = "paint/kraken.toml:5:1: unknown key `licence` in `[package]`";
        let toml = about_manifests(&sent);
        assert_eq!(toml.len(), 1, "{toml:?}");
        assert!(toml[0].0 == "shop" && toml[0].1[0].starts_with("5 ") && toml[0].1[0].ends_with(there), "{toml:?}");
        let found = messages(&sent);
        assert!(found[0].starts_with("the libraries of this project can't be used") && found[0].contains(there), "{found:?}");
        write("paint/kraken.toml", &library);
        let sent = on_the_disk(server);
        assert_eq!(about_manifests(&sent), [("shop".to_string(), Vec::new())]);
        assert_eq!(messages(&sent).len(), 2);

        // In the library itself, all files directly in `src` are one module.
        let own = &at("paint/src/names/n.kr");
        tell_of(server, "didOpen", own, "import \"\"\npub fn find() -> int { return 1 }\n");
        let reply = ask_of(server, own, ("import \"", "\""), "completion", &[]);
        assert_eq!(labels(reply.get("result").clone()), ["std"]);
    }

    /// The copies of the standard library belong to no project, wherever the cache is.
    #[test]
    fn a_manifest_around_the_cache_says_nothing() {
        let cache = Folder::new("cache_with_manifest");
        let server = &mut with_library(&cache, &[]);
        fs::create_dir_all(&cache.0).expect("a folder");
        fs::write(cache.0.join("kraken.toml"), "wrong").expect("a file");
        let mut open = |path: PathBuf| {
            let document = Json::obj([
                ("uri", uri_of(&path).as_str().into()),
                ("text", "pub fn f() {}\n".into()),
            ]);
            let params = Json::obj([("textDocument", document)]);
            about_manifests(&server.handle(&notification("textDocument/didOpen", params)))
        };
        let folder = Library::inside(Some(cache.0.clone())).folder;
        assert_eq!(open(folder.expect("a folder").join("path/path.kr")), []);
        assert_eq!(open(cache.0.join("own.kr")).len(), 1);
    }

    /// `kraken run` only uses the settings of a `kraken.toml` if it isn't given a file.
    #[test]
    fn the_button_for_the_program_of_a_project() {
        let folder = Folder::new("entry");
        let shop = folder.0.join("my shop");
        let main = "fn main() {}\n";
        for path in ["app/server.kr", "tools/main.kr"] {
            let path = shop.join(path);
            fs::create_dir_all(path.parent().expect("a folder")).expect("a folder");
            fs::write(path, main).expect("a file");
        }
        let write = |entry: &str| {
            let text =
                format!("[package]\nname = \"shop\"\nversion = \"1.0.0\"\nentry = \"{entry}\"\n");
            fs::write(shop.join("kraken.toml"), text).expect("a file");
        };
        let run = |path: &str| {
            let doc = Doc::open(
                &uri_of(&shop.join(path)),
                main.to_string(),
                &OpenFiles::default(),
                Reach::Module,
            );
            let buttons = doc.run_buttons();
            let command = buttons.as_arr()[0].get("command").clone();
            let arguments = command.get("arguments").as_arr().iter();
            let arguments: Vec<_> = arguments
                .map(|a| a.as_str().unwrap_or("").to_string())
                .collect();
            assert_eq!(arguments[0], uri_of(&shop.join(path)));
            arguments.get(1).cloned()
        };
        write("app/server.kr");
        assert_eq!(run("app/server.kr"), Some(uri_of(&shop)));
        assert_eq!(run("tools/main.kr"), None);
        write("./tools/main.kr");
        assert_eq!(run("tools/main.kr"), Some(uri_of(&shop)));
        // With a mistake in the manifest, only the file by itself can run.
        write("nope.kr");
        assert_eq!(run("app/server.kr"), None);
    }

    /// The imports of a project start in the folder of its `entry`.
    #[test]
    fn another_entry_checks_the_open_files_again() {
        let folder = Folder::new("moved_entry");
        let shop = folder.0.join("shop");
        let http = "import \"util\"\n\npub fn code() -> int { return util.answer() }\n";
        let write = |path: &str, text: &str| {
            let path = shop.join(path);
            fs::create_dir_all(path.parent().expect("a folder")).expect("a folder");
            fs::write(path, text).expect("a file");
        };
        let manifest = |entry: &str| {
            format!("[package]\nname = \"shop\"\nversion = \"1.0.0\"\nentry = \"{entry}\"\n")
        };
        write("other.kr", "fn main() {}\n");
        write("app/server.kr", "fn main() {}\n");
        write("app/net/http.kr", http);
        write("app/util.kr", "pub fn answer() -> int { return 42 }\n");
        write("kraken.toml", &manifest("other.kr"));
        let mut server = Server {
            refreshes_buttons: true,
            ..Server::default()
        };
        let address = uri_of(&shop.join("app/net/http.kr"));
        let document = Json::obj([("uri", address.as_str().into()), ("text", http.into())]);
        let params = Json::obj([("textDocument", document)]);
        server.handle(&notification("textDocument/didOpen", params));
        let changed = |server: &mut Server, file: PathBuf| {
            let change = Json::obj([("uri", uri_of(&file).as_str().into())]);
            let params = Json::obj([("changes", vec![change].into())]);
            let method = "workspace/didChangeWatchedFiles";
            server.handle(&notification(method, params))
        };
        let mistakes = |server: &Server| {
            let problems = server.docs[&address].problems().into_iter();
            let messages = problems.map(|p| p.get("message").as_str().unwrap_or("").to_string());
            messages.collect::<Vec<_>>()
        };
        let before = mistakes(&server);
        assert!(
            before[0].starts_with("cannot find module \"util\""),
            "{before:?}"
        );

        write("kraken.toml", &manifest("app/server.kr"));
        // A file in another project says nothing about this one.
        changed(&mut server, folder.0.join("bank/kraken.toml"));
        assert!(server.check_next().is_none());
        let sent = changed(&mut server, shop.join("kraken.toml"));
        let methods: Vec<_> = sent.iter().map(|m| m.get("method").as_str()).collect();
        assert_eq!(methods, [Some("workspace/codeLens/refresh")]);
        let sent = server.check_next().expect("the open file is checked again");
        assert_eq!(sent.get("params").get("uri").as_str(), Some(&address[..]));
        assert_eq!(mistakes(&server), [""; 0]);
        // Another file with the project says nothing about its imports.
        for other in ["README.md", "app/kraken.toml.old", "not-kraken.toml"] {
            assert!(changed(&mut server, shop.join(other)).is_empty(), "{other}");
            assert!(server.unchecked.is_empty(), "{other}");
        }
        assert!(changed(&mut server, folder.0.join("bank/kraken.toml")).is_empty());

        // The editor can write the same folder in two ways.
        #[cfg(unix)]
        {
            let link = folder.0.join("link");
            std::os::unix::fs::symlink(&shop, &link).expect("a link");
            assert_eq!(changed(&mut server, link.join("kraken.toml")).len(), 1);
            assert_eq!(server.unchecked.len(), 1);
            assert!(server.check_next().is_some());
        }
        // Saving asks for them again too, but only if there is something new about the project.
        let saved = |server: &mut Server| {
            let document = Json::obj([("uri", address.as_str().into())]);
            let params = Json::obj([("textDocument", document)]);
            let sent = server.handle(&notification("textDocument/didSave", params));
            let methods = sent.iter().filter_map(|m| m.get("method").as_str());
            methods.map(str::to_string).collect::<Vec<_>>()
        };
        assert_eq!(saved(&mut server), [""; 0]);
        fs::remove_file(shop.join("app/server.kr")).expect("removed");
        let news = [
            "textDocument/publishDiagnostics",
            "workspace/codeLens/refresh",
        ];
        assert_eq!(saved(&mut server), news);
        assert_eq!(saved(&mut server), [""; 0]);
        // Not every editor knows how to ask for the buttons again.
        server.refreshes_buttons = false;
        assert!(changed(&mut server, shop.join("kraken.toml")).is_empty());
    }

    #[test]
    fn asking_the_editor_to_watch_the_manifests() {
        let start = |can_watch: bool| {
            let files = Json::obj([("dynamicRegistration", can_watch.into())]);
            let workspace = Json::obj([("didChangeWatchedFiles", files)]);
            let capabilities = Json::obj([("workspace", workspace)]);
            let params = Json::obj([("capabilities", capabilities)]);
            let mut server = Server::default();
            server.handle(&Json::obj([
                ("id", 1.into()),
                ("method", "initialize".into()),
                ("params", params),
            ]));
            server.handle(&notification("initialized", Json::obj([])))
        };
        assert!(start(false).is_empty());
        let sent = start(true);
        assert_eq!(sent.len(), 1);
        assert_eq!(
            sent[0].get("method").as_str(),
            Some("client/registerCapability")
        );
        let registration = &sent[0].get("params").get("registrations").as_arr()[0];
        let watchers = registration.get("registerOptions").get("watchers");
        let pattern = watchers.as_arr()[0].get("globPattern").as_str();
        assert_eq!(pattern, Some("**/kraken.toml"));
        assert_eq!(watchers.as_arr()[1].get("globPattern").as_str(), Some("**/kraken.lock"));
    }

    #[test]
    fn tests_in_the_outline() {
        let src = "|test \"first\" { assert(true) }\n\nfn main() {}\n\ntest \"last\" {\n    assert(true)\n}\n\nconst A = 1\n";
        let reply = ask(src, "documentSymbol", Vec::new());
        let items = reply.get("result").as_arr();
        let names: Vec<_> = items
            .iter()
            .filter_map(|i| i.get("name").as_str())
            .collect();
        assert_eq!(names, ["test \"first\"", "main", "test \"last\"", "A"]);
        let end = items[2].get("range").get("end").get("line").as_usize();
        assert_eq!(end, Some(6));
    }

    /// The text of each link in a file, and the end of the address that it leads to.
    fn links(server: &mut Server, path: &str) -> Vec<String> {
        let reply = ask_in(server, path, ("", ""), "documentLink", &[]);
        let result = reply.get("result").as_arr();
        let show = |link: &Json| {
            let text = text_in(server, &uri(path), link.get("range"));
            let target = link.get("target").as_str().expect("an address");
            let name = target.rsplit('/').next().expect("a name");
            assert_eq!(
                link.get("tooltip").as_str(),
                Some(&format!("Open {name}")[..])
            );
            let target = target.rsplit_once("/std-").map_or(target, |(_, rest)| {
                assert!(on_the_disk(link.get("target"), &Json::Null).0.is_file());
                rest.split_once('/').expect("a file").1
            });
            let top = uri("");
            format!(
                "{text}: {}",
                target.strip_prefix(&top[..]).unwrap_or(target)
            )
        };
        result.iter().map(show).collect()
    }

    #[test]
    fn links_to_what_is_imported() {
        let cache = Folder::new("links");
        let main = "\
import \"net/http\"
import \"net/http\" as web
import get from \"net/http\"
import { Box as Crate, get as fetch } from \"net/http\"
import { missing } from \"net/http\"
import Client from \"web\"
import \"nowhere\"
import \"std/http\"
import mime_type from \"std/http\"
import \"std/clock\"

fn main() { print(\"net/http\") }
";
        let mut files = PROGRAM.to_vec();
        files[0].1 = main;
        let server = &mut with_library(&cache, &files);
        // Neither of the two `http` modules has a file called `http.kr`, so the first one has to do.
        assert_eq!(
            links(server, "main.kr"),
            [
                "net/http: net/http/get.kr",
                "net/http: net/http/get.kr",
                "net/http: net/http/get.kr",
                "net/http: net/http/status.kr",
                "net/http: net/http/get.kr",
                "web: web.kr",
                "std/http: http/address.kr",
                "std/http: http/mime.kr",
                "std/clock: clock/clock.kr",
            ]
        );
        assert_eq!(links(server, "web.kr"), [""; 0]);
        assert_eq!(links(server, "net/http/get.kr"), ["web: web.kr"]);

        // Nobody has to run a copy of the standard library.
        let reply = ask_in(server, "main.kr", ("", ""), "documentLink", &[]);
        let copy = reply.get("result").as_arr()[7].get("target").clone();
        let document = Json::obj([("uri", copy), ("text", "fn main() {}\n".into())]);
        let params = Json::obj([("textDocument", document)]);
        server.handle(&notification("textDocument/didOpen", params.clone()));
        let reply = server.request("textDocument/codeLens", &params);
        assert!(reply.expect("an answer").is_null());
        // The file with the name of the module comes before the first one.
        let first = ("util/first.kr", "pub fn first() {}\n");
        let server = &mut opened(&[TESTED[0], first, TESTED[1]]);
        assert_eq!(links(server, "main.kr"), ["util: util/util.kr"]);
    }

    /// Someone can stop typing anywhere.
    #[test]
    fn buttons_and_links_in_half_a_file() {
        const MAIN: &str = "import \"util\"\n/* é */ import { double as twice } from \"util\"\r\n\ntest \"ü\" { assert(twice(1) == 2) }\n\n// Nobody.\nfn f() {}\n\nfn main() { print(util.double(1)) }\n";
        let server = &mut opened(&TESTED);
        let mut most = (0, 0);
        for (cut, _) in MAIN.char_indices() {
            let src = &MAIN[..cut];
            tell(server, "didChange", "main.kr", src);
            let found = (links(server, "main.kr"), buttons(server, "main.kr"));
            most = (most.0.max(found.0.len()), most.1.max(found.1.len()));
            for method in ["documentSymbol", "foldingRange"] {
                ask_in(server, "main.kr", ("", ""), method, &[]);
            }
            let doc = &server.docs[&uri("main.kr")];
            let whole = doc.range(Span::new(0, src.len()));
            doc.code_actions(&whole, &Json::Null, &server.open);
        }
        assert_eq!(most, (2, 2));
    }

    #[test]
    fn functions_that_call_themselves() {
        let server = &mut opened(&[(
            "main.kr",
            "\
fn count(n: int) -> int { return if n > 0 { count(n - 1) + count(n - 2) } else { 0 } }
fn even(n: int) -> bool { return n == 0 || odd(n - 1) }
fn odd(n: int) -> bool { return n != 0 && even(n - 1) }
struct Tree { kids: [Tree]
    fn size(&self) -> int { let mut n = 1; for kid in &self.kids { n += kid.size() }; return n }
}
fn main() { print(count(1), even(2)) }
",
        )]);
        let item = hierarchy_at(server, "main.kr", ("fn ", "count"));
        let itself = "main.kr count: 1 count, 1 count";
        let callers = [itself, "main.kr main: 7 count"];
        assert_eq!(calls_in(server, &item, true), callers);
        assert_eq!(calls_in(server, &item, false), [itself]);
        // Each reply is one step, so an editor can go around as often as it likes.
        let mut item = hierarchy_at(server, "main.kr", ("fn ", "even"));
        for (name, call) in [("odd", "2 odd"), ("even", "3 even"), ("odd", "2 odd")] {
            let calls = calls_in(server, &item, false);
            assert_eq!(calls, [format!("main.kr {name}: {call}")]);
            item = ask_calls(server, &item, false).as_arr()[0]
                .get("to")
                .clone();
        }
        let item = hierarchy_at(server, "main.kr", ("kid.", "size"));
        let itself = ["main.kr Tree.size: 5 size"];
        assert_eq!(calls_in(server, &item, true), itself);
        assert_eq!(calls_in(server, &item, false), itself);
    }

    #[test]
    fn call_hierarchy_with_other_names() {
        let server = &mut opened(&[
            (
                "main.kr",
                "\
import \"tools\" as kit
import { double as twice, Up, Same } from \"tools\"
fn main() {
    let f = twice
    print(twice(1), kit.double(2), f(3), (twice)(4))
    for n in (Up(n: 1)) { print(n) }
    print(Same() == Same())
}
",
            ),
            (
                "tools.kr",
                "\
pub fn double(n: int) -> int { return n * 2 }
pub struct Up { pub n: int
    fn next(&mut self) -> int? { return none }
}
pub struct Same {
    fn equals(&self, other: &Same) -> bool { return true }
}
",
            ),
        ]);
        let calls = ["main.kr main: 5 twice, 5 double, 5 f, 5 twice"];
        for (path, at) in [
            ("tools.kr", ("fn ", "double")),
            ("main.kr", ("import { ", "double")),
            ("main.kr", ("as ", "twice")),
            ("main.kr", ("kit.", "double")),
            ("main.kr", ("let ", "f")),
            ("main.kr", ("(2), ", "f")),
        ] {
            let item = hierarchy_at(server, path, at);
            assert_eq!(item_name(server, &item), "tools.kr double", "{at:?}");
            assert_eq!(calls_in(server, &item, true), calls, "{at:?}");
        }
        // A loop and `==` call these, even though they are private.
        let item = hierarchy_at(server, "tools.kr", ("fn ", "next"));
        assert_eq!(
            calls_in(server, &item, true),
            ["main.kr main: 6 (Up(n: 1))"]
        );
        let item = hierarchy_at(server, "tools.kr", ("fn ", "equals"));
        let calls = ["main.kr main: 7 Same() == Same()"];
        assert_eq!(calls_in(server, &item, true), calls);
    }

    #[test]
    fn call_hierarchy_counts_utf16_units() {
        let server = &mut opened(&[(
            "main.kr",
            "/* 😀 */ fn go() {} // 😀\nfn main() { print(\"😀é\"); go(); /* 😀 */ go() }\n",
        )]);
        let position = |line: usize, character: usize| {
            Json::obj([("line", line.into()), ("character", character.into())])
        };
        let range = |line: usize, (start, end): (usize, usize)| {
            Json::obj([
                ("start", position(line, start)),
                ("end", position(line, end)),
            ])
        };
        let item = hierarchy_at(server, "main.kr", ("; /* 😀 */ ", "go"));
        assert_eq!(item.get("range"), &range(0, (9, 19)));
        assert_eq!(item.get("selectionRange"), &range(0, (12, 14)));
        let calls = ask_calls(server, &item, true);
        let ranges: Json = vec![range(1, (26, 28)), range(1, (41, 43))].into();
        assert_eq!(calls.as_arr()[0].get("fromRanges"), &ranges);
        let main = calls.as_arr()[0].get("from");
        assert_eq!(main.get("range"), &range(1, (0, 47)));
        assert_eq!(main.get("selectionRange"), &range(1, (3, 7)));
        let calls = ask_calls(server, main, false);
        assert_eq!(calls.as_arr()[0].get("fromRanges"), &ranges);
        assert_eq!(calls.as_arr()[0].get("to"), &item);
    }

    #[test]
    fn places_without_a_function() {
        const SRC: &str = "\
import missing from \"nowhere\"
// double
struct User { name: str }
enum Shape { Circle(r: int) }
fn double(n: int) -> int { return n * 2 }
fn run[T](x: T, f: fn(int) -> int) {
    let user = User(name: str(\"double\"))
    let circle = Shape.Circle(1)
    print(user.name.len(), unknown(1), missing(2), x.go(), f(3))
}
";
        let server = &mut opened(&[("main.kr", SRC)]);
        for at in [
            ("import ", "missing"),
            ("from ", "\"nowhere"),
            ("// ", "double"),
            ("struct ", "User"),
            ("User { ", "name"),
            ("enum ", "Shape"),
            ("Shape { ", "Circle"),
            ("Shape { Circle(r: int) }", "\n"),
            ("double(", "n"),
            ("-> ", "int"),
            ("{ ", "return n"),
            ("n * ", "2"),
            ("run[", "T"),
            ("T, ", "f"),
            ("let ", "user"),
            ("= ", "User"),
            ("str(\"", "double"),
            ("Shape.", "Circle"),
            ("    ", "print"),
            ("name.", "len"),
            ("len(), ", "unknown"),
            ("unknown(1), ", "missing"),
            ("x.", "go"),
            ("go(), ", "f"),
        ] {
            assert_eq!(hierarchy_at(server, "main.kr", at), Json::Null, "{at:?}");
        }
        // After the end, and in a file that isn't open.
        for (uri, line) in [(uri("main.kr"), 99), (uri("other.kr"), 1)] {
            let params = Json::obj([
                ("textDocument", Json::obj([("uri", uri.into())])),
                ("position", Json::obj([("line", line.into())])),
            ]);
            let request = Json::obj([
                ("id", 1.into()),
                ("method", "textDocument/prepareCallHierarchy".into()),
                ("params", params),
            ]);
            let reply = &server.handle(&request)[0];
            assert!(reply.get("error").is_null(), "{reply}");
            assert!(reply.get("result").is_null(), "{reply}");
        }
        // Items that the server never made.
        let item = hierarchy_at(server, "main.kr", ("fn ", "double"));
        let with = |key: &str, value: Json| match item.clone() {
            Json::Obj(mut parts) => {
                parts.retain(|(k, _)| k != key);
                parts.push((key.to_string(), value));
                Json::Obj(parts)
            }
            _ => panic!("no item"),
        };
        let nowhere = Json::obj([("line", 7.into()), ("character", 3.into())]);
        let nowhere = Json::obj([("start", nowhere.clone()), ("end", nowhere)]);
        for item in [
            Json::Null,
            Json::obj([]),
            with("uri", Json::Null),
            with("uri", "untitled:Untitled-1".into()),
            with("uri", uri("gone.kr").into()),
            match with("name", "gone".into()) {
                Json::Obj(mut parts) => {
                    parts.retain(|(k, _)| k != "selectionRange");
                    parts.push(("selectionRange".to_string(), nowhere));
                    Json::Obj(parts)
                }
                _ => panic!("no item"),
            },
        ] {
            assert_eq!(ask_calls(server, &item, true), Json::Null, "{item}");
            assert_eq!(ask_calls(server, &item, false), Json::Null, "{item}");
        }
        // Some editors don't keep `data`, and one could send something else in it.
        for item in [
            with("data", Json::Null),
            with("data", uri("gone.kr").into()),
        ] {
            assert_eq!(ask_calls(server, &item, true), Json::Arr(Vec::new()));
        }
    }

    #[test]
    fn call_hierarchy_after_changes() {
        let server = &mut opened(&PROGRAM);
        let limit = hierarchy_at(server, "web.kr", ("pub fn ", "limit"));
        let web = PROGRAM[1].1;
        // The function moves, and gets another caller above it. None of this is saved.
        let new = format!("// More\n\nfn more() -> int {{ return limit() }}\n{web}");
        tell(server, "didChange", "web.kr", &new);
        let calls = [
            "web.kr more: 3 limit",
            "web.kr Client.new: 10 limit",
            "web.kr hidden: 27 limit",
            "main.kr main: 15 limit",
        ];
        assert_eq!(calls_in(server, &limit, true), calls);
        // Another file calls it, and `main.kr` stops doing that.
        let new = "import limit from \"web\"\npub fn last() -> int { return limit() }\n";
        tell(server, "didOpen", "a/b.kr", new);
        let main = PROGRAM[0].1.replace("limit(), ", "");
        tell(server, "didChange", "main.kr", &main);
        let calls = [&calls[..3], &["a/b.kr last: 2 limit"]].concat();
        assert_eq!(calls_in(server, &limit, true), calls);
        // With another name, it is still the function in the same place.
        let item = hierarchy_at(server, "web.kr", ("pub fn ", "limit"));
        let new = server.docs[&uri("web.kr")]
            .text
            .src
            .replace("limit", "most");
        tell(server, "didChange", "web.kr", &new);
        let calls = calls_in(server, &item, true);
        assert_eq!(calls[0], "web.kr more: 3 most");
        // And then it is gone.
        tell(server, "didChange", "web.kr", "\n\n");
        assert_eq!(ask_calls(server, &item, true), Json::Null);
        // A file with a mistake in it can still be asked about.
        tell(
            server,
            "didChange",
            "web.kr",
            &format!("fn a() {{ limit( }}\n{web}"),
        );
        let calls = calls_in(server, &limit, true);
        assert!(
            calls.contains(&"web.kr hidden: 25 limit".to_string()),
            "{calls:?}"
        );
    }

    /// The place helps if the name is gone, and never leads to another file or to a variable.
    #[test]
    fn call_hierarchy_with_the_same_names() {
        let server = &mut opened(&[
            (
                "main.kr",
                "import \"a\"\nimport \"b\"\nfn main() { a.help(); b.help() }\n",
            ),
            ("a.kr", "pub fn help() {}\n"),
            ("b.kr", "pub fn help() {}\n"),
        ]);
        let help = hierarchy_at(server, "main.kr", ("b.", "help"));
        assert_eq!(item_name(server, &help), "b.kr help");
        assert_eq!(calls_in(server, &help, true), ["main.kr main: 3 help"]);
        // The function moves, and a variable with its name is closer to where it was.
        let new = "fn go() -> int { let help = 1; return help }\npub fn help() { go() }\n";
        tell(server, "didChange", "b.kr", new);
        assert_eq!(calls_in(server, &help, true), ["main.kr main: 3 help"]);
        assert_eq!(calls_in(server, &help, false), ["b.kr go: 2 go"]);
        // It gets another name in its old place.
        tell(server, "didChange", "b.kr", "pub fn more() { more() }\n");
        assert_eq!(calls_in(server, &help, true), ["b.kr more: 1 more"]);
        // It is gone. The one in the other file isn't it.
        tell(
            server,
            "didChange",
            "b.kr",
            "fn go() {}\npub fn more() {}\n",
        );
        assert_eq!(calls_in(server, &help, true), Vec::<String>::new());
        tell(server, "didChange", "b.kr", "\nfn go() {}\n");
        assert_eq!(ask_calls(server, &help, true), Json::Null);
    }

    #[test]
    fn call_hierarchy_in_a_file_without_a_name() {
        let uri = "untitled:Untitled-1";
        let src = "fn go() {}\nfn main() { go() }\n";
        let mut server = Server::default();
        let start = server.handle(&Json::obj([
            ("id", 1.into()),
            ("method", "initialize".into()),
        ]));
        let can = start[0].get("result").get("capabilities");
        assert_eq!(can.get("callHierarchyProvider").as_bool(), Some(true));
        server.check(uri, src.to_string());
        let doc = &server.docs[uri];
        let item = doc.hierarchy_item(doc.function_at(3).expect("a function"));
        let callers = ask_calls(&mut server, &item, true);
        let main = callers.as_arr()[0].get("from");
        assert_eq!(main.get("name").as_str(), Some("main"));
        let calls = ask_calls(&mut server, main, false);
        assert_eq!(calls.as_arr()[0].get("to"), &item);
    }

    /// A program can start with any file. The files that it imports don't know that by themselves.
    #[test]
    fn call_hierarchy_without_a_main_file() {
        let server = &mut opened(&[
            ("tool.kr", "import \"net\"\nfn main() { net.get() }\n"),
            (
                "net/http.kr",
                "import trim from \"text\"\npub fn get() { trim() }\n",
            ),
            ("text.kr", "pub fn trim() {}\n"),
        ]);
        let get = hierarchy_at(server, "tool.kr", ("net.", "get"));
        assert_eq!(calls_in(server, &get, true), ["tool.kr main: 2 get"]);
        assert_eq!(calls_in(server, &get, false), ["text.kr trim: 2 trim"]);
        // An editor can write the address of the file in another way.
        let same = get.to_string().replace("/http.kr", "/%68ttp.kr");
        let same = Json::parse(&same).expect("an item");
        assert_ne!(same, get);
        assert_eq!(calls_in(server, &same, true), ["tool.kr main: 2 get"]);
        // The same with a new name for `get`.
        for path in ["tool.kr", "net/http.kr"] {
            let new = server.docs[&uri(path)].text.src.replace("get()", "read()");
            tell(server, "didChange", path, &new);
        }
        assert_eq!(calls_in(server, &get, true), ["tool.kr main: 2 read"]);
    }

    /// The files of the standard library are part of the compiler, so they aren't on the disk.
    #[test]
    fn call_hierarchy_in_the_standard_library() {
        let server = &mut opened(&[(
            "main.kr",
            "import mime_type from \"std/http\"\nfn main() { print(mime_type(\"a.css\")) }\n",
        )]);
        let name = |item: &Json| item.get("name").as_str().unwrap_or_default().to_string();
        let kind = hierarchy_at(server, "main.kr", ("print(", "mime_type"));
        assert_eq!(kind.get("detail").as_str(), Some("std/http"));
        let callers = ask_calls(server, &kind, true);
        assert_eq!(name(callers.as_arr()[0].get("from")), "main");
        // It goes on from there.
        let calls = ask_calls(server, &kind, false);
        let inner = calls.as_arr()[0].get("to");
        let callers = ask_calls(server, inner, true);
        let mut callers = callers.as_arr().iter().map(|call| name(call.get("from")));
        assert!(callers.any(|caller| caller == "mime_type"));
    }

    const USES_HTTP: &str = "\
import \"std/http\"
import mime_type from \"std/http\"
import Headers as Fields from \"std/http\"

fn main() {
    let fields = Fields.new()
    print(mime_type(\"a.css\"), http.Status.Ok, fields.items)
    print(http.is_token(\"a\"), missing)
}
";

    /// An empty folder for the files of one test. It is gone at the end.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Folder {
            let folder = env::temp_dir().join(format!("kraken_lsp_{name}_{}", process::id()));
            _ = fs::remove_dir_all(&folder);
            fs::create_dir_all(&folder).expect("a new folder");
            // The folder for temporary files is behind a link on a Mac.
            Folder(fs::canonicalize(folder).expect("a folder"))
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            _ = fs::remove_dir_all(&self.0);
        }
    }

    /// A server that keeps its copies of the standard library in this folder.
    /// The library has other names in another version. That is no mistake in a copy from there.
    #[test]
    fn a_library_file_of_an_older_version() {
        let cache = Folder::new("older_library");
        let mut server = with_library(&cache, &[]);
        let copies = server.open.library.folder.clone().expect("a folder");
        let copies = copies.parent().expect("a folder");
        for (folder, mistakes) in [("std-0123456789abcdef", 0), ("other", 1)] {
            let uri = uri_of(&copies.join(folder).join("text/text.kr"));
            let document = Json::obj([("uri", uri.as_str().into()), ("text", "pub fn old() { gone() }\n".into())]);
            let sent = server.handle(&notification("textDocument/didOpen", Json::obj([("textDocument", document)])));
            assert_eq!(sent[0].get("params").get("diagnostics").as_arr().len(), mistakes, "{folder}");
        }
    }

    /// A new program gets every text as the editor has it, and says what is wrong there now.
    #[test]
    fn a_server_goes_on_in_another_program() {
        let mut server = opened(&[("main.kr", "import \"lib\"\n\nfn main() { print(lib.size()) }\n"), ("lib.kr", "pub fn size() -> int { return 1 }\n")]);
        // Nothing is known about the editor yet.
        assert_eq!(server.state(), None);
        let editor = Json::parse(r#"{"capabilities": {"workspace": {"inlayHint": {"refreshSupport": true}, "didChangeWatchedFiles": {"dynamicRegistration": true}}}}"#);
        let ask = |method: &str, params: &Json| Json::obj([("id", 1.into()), ("method", method.into()), ("params", params.clone())]);
        server.handle(&ask("initialize", &editor.expect("JSON")));
        assert_eq!(server.state(), None);
        server.handle(&notification("initialized", Json::Null));
        tell(&mut server, "didChange", "lib.kr", "pub fn size() -> str { return str(\"ü\\n\") }\n\nfn wrong() -> int { return \"\" }\n");
        server.refreshed = 7;

        let state = server.state().expect("a state");
        assert!(!state.contains('\n'));
        let state = Json::parse(&state).expect("JSON");
        let (mut next, sent) = Server::from_state(&state);
        assert_eq!(next.state(), server.state().map(|state| state.replace("\"refreshed\":7", "\"refreshed\":8")));
        let problems = |path: &str| {
            let found = sent.iter().map(|message| message.get("params"));
            let mut found = found.filter(|params| params.get("uri").as_str() == Some(&uri(path)));
            let found = found.next().expect("an answer").get("diagnostics").as_arr().iter();
            // Without the warnings.
            found.filter(|problem| problem.get("severity").as_usize() == Some(1)).count()
        };
        assert_eq!((problems("main.kr"), problems("lib.kr")), (0, 1));
        let last = sent.last().and_then(|message| message.get("method").as_str());
        assert_eq!(last, Some("workspace/inlayHint/refresh"));
        let shown = ask_in(&mut next, "main.kr", ("print(lib", "size"), "hover", &[]);
        assert!(shown.to_string().contains("size() -> str"), "{shown}");

        next.handle(&ask("shutdown", &Json::Null));
        assert_eq!(next.state(), None);
    }

    #[test]
    fn what_an_editor_was_told_stays_true() {
        let has = |new: &str, old: &str| includes(&Json::parse(new).expect("JSON"), &Json::parse(old).expect("JSON"));
        assert!(has(r#"{"a": {"x": 1, "y": 2}, "b": true}"#, r#"{"a": {"x": 1}}"#));
        assert!(!has(r#"{"a": {"y": 2}}"#, r#"{"a": {"x": 1}}"#));
        assert!(!has(r#"{"a": false}"#, r#"{"a": true}"#));
        // The place of a name in a list is what the editor knows it by.
        assert!(!has(r#"{"a": ["x", "y"]}"#, r#"{"a": ["x"]}"#));
    }

    fn with_library(cache: &Folder, files: &[(&str, &str)]) -> Server {
        let mut server = Server::default();
        server.open.library = Library::inside(Some(cache.0.clone()));
        for (path, text) in files {
            tell(&mut server, "didOpen", path, text);
        }
        server
    }

    /// The file on the disk that a place is in, and the text there.
    fn on_the_disk(uri: &Json, range: &Json) -> (PathBuf, String) {
        let path = path_of(uri.as_str().expect("an address")).expect("a path");
        let text = Text::new(String::new(), fs::read_to_string(&path).expect("a file"), 0);
        let span = text.byte(range.get("start"))..text.byte(range.get("end"));
        (path, text.src[span].to_string())
    }

    /// The files of the standard library are part of the compiler, but an editor can only show a file
    /// that is on the disk.
    #[test]
    fn an_editor_can_open_the_standard_library() {
        let cache = Folder::new("library");
        let server = &mut with_library(&cache, &[("main.kr", USES_HTTP)]);
        let at = ("print(", "mime_type");
        let define = |server: &mut Server| {
            let found = ask_in(server, "main.kr", at, "definition", &[]);
            let found = found.get("result");
            on_the_disk(found.get("uri"), found.get("range"))
        };
        let (path, name) = define(server);
        assert_eq!(name, "mime_type");
        assert!(path.ends_with("http/mime.kr") && path.starts_with(&cache.0));
        assert!(fs::metadata(&path).unwrap().permissions().readonly());

        // Every place in an answer can be opened.
        let places = ask_in(server, "main.kr", at, "references", &[]);
        let mut files = Vec::new();
        for place in places.get("result").as_arr() {
            let uri = place.get("uri").as_str().unwrap_or_default();
            if uri != URI {
                let (path, name) = on_the_disk(place.get("uri"), place.get("range"));
                assert_eq!(name, "mime_type");
                files.push(path.file_name().unwrap().to_owned());
            }
        }
        assert_eq!(files, ["mime.kr", "response.kr"]);
        let item = hierarchy_at(server, "main.kr", at);
        let found = on_the_disk(item.get("uri"), item.get("selectionRange"));
        assert_eq!(found, (path.clone(), name));
        let called = ask_calls(server, &item, false);
        let called = called.as_arr()[0].get("to");
        let found = on_the_disk(called.get("uri"), called.get("selectionRange"));
        assert!(found.0.ends_with("path/path.kr") && found.1 == "extension");

        // Someone can empty the cache, or change a copy.
        fs::remove_dir_all(&cache.0).expect("removed");
        tell(server, "didChange", "main.kr", USES_HTTP);
        assert_eq!(define(server).0, path);
        let text = fs::read_to_string(&path).expect("a file");
        fs::remove_file(&path).expect("removed");
        fs::write(&path, "changed").expect("written");
        define(&mut with_library(&cache, &[("main.kr", USES_HTTP)]));
        assert_eq!(fs::read_to_string(&path).expect("a file"), text);
        let mut left = fs::read_dir(path.parent().unwrap()).unwrap().flatten();
        assert!(left.all(|file| file.path().extension().is_some_and(|e| e == "kr")));

        // One version of the library has one folder, and another version gets another one.
        let versions = fs::read_dir(cache.0.join("kraken")).unwrap();
        assert_eq!(versions.count(), 1);
        let name = folder_name(library_files());
        let changed = library_files().map(|[module, name, text]| match name {
            "mime.kr" => [module, name, "// changed"],
            _ => [module, name, text],
        });
        assert_ne!(folder_name(changed), name);
        assert_ne!(folder_name(library_files().skip(1)), name);
    }

    /// The modules that the runtime implements work like the others: their functions are offered and
    /// explained, and lead to a file that can be opened.
    #[test]
    fn modules_of_the_runtime() {
        const MAIN: &str = "\
import \"std/os\"
import \"std/clock\"
import \"std/fs\"
import { run, Output } from \"std/exec\"

fn main() {
    let home = os.env(\"HOME\")
    let start = clock.now_ms()
    let bytes = fs.read_bytes(\"a\") else []
    let done: Output = run(\"ls\", &[], 1000) else { return }
    print(home, start, bytes, done.stdout)
}
";
        let cache = Folder::new("runtime");
        let server = &mut with_library(&cache, &[("main.kr", MAIN)]);
        for (at, file, signature, about) in [
            (
                ("os.", "env"),
                "os/os.kr",
                "fn os.env(name: &str) -> str?",
                "environment variable",
            ),
            (
                ("clock.", "now_ms"),
                "clock/clock.kr",
                "fn clock.now_ms() -> int",
                "wall-clock time",
            ),
            (
                ("fs.", "read_bytes"),
                "fs/fs.kr",
                "fn fs.read_bytes(path: &str) -> [u8] fails str",
                "raw bytes",
            ),
            (
                (": ", "Output"),
                "exec/exec.kr",
                "struct Output",
                "captured result",
            ),
            (
                ("done.", "stdout"),
                "exec/exec.kr",
                "stdout: str",
                "standard output",
            ),
        ] {
            let found = ask_in(server, "main.kr", at, "definition", &[]);
            let found = found.get("result");
            let (path, name) = on_the_disk(found.get("uri"), found.get("range"));
            assert!(
                path.ends_with(file) && name == at.1,
                "{at:?}: {path:?} {name}"
            );
            let shown = ask_in(server, "main.kr", at, "hover", &[]);
            let shown = shown.get("result").get("contents").get("value");
            let shown = shown.as_str().unwrap_or_default().to_string();
            assert!(shown.contains(signature), "{at:?}: {shown}");
            assert!(shown.contains(about), "{at:?}: {shown}");
        }
        for (before, want) in [
            ("os.", &["args", "env", "exit"][..]),
            ("clock.", &["now_ms", "sleep_ms", "http_date"]),
            ("fs.", &["read_file", "read_bytes"]),
            ("done.", &["code", "stdout", "stderr", "timed_out"]),
        ] {
            let word = MAIN.split_once(before).unwrap().1;
            let word = &word[..word.find(|c| !is_word(c)).unwrap()];
            let found = ask_in(server, "main.kr", (before, word), "completion", &[]);
            let found = found.get("result").as_arr();
            let found: Vec<_> = found
                .iter()
                .filter_map(|i| i.get("label").as_str())
                .collect();
            assert!(
                want.iter().all(|name| found.contains(name)),
                "{before}: {found:?}"
            );
        }
        assert_eq!(errors_in(server, "main.kr"), [""; 0]);
    }

    /// An opened copy is a file like any other: it finds its own imports, and has no problems.
    #[test]
    fn the_standard_library_in_an_editor() {
        let cache = Folder::new("copies");
        let library = Library::inside(Some(cache.0.clone()));
        // Every copy is written before the threads start.
        let mime = Path::new("<std>/http/mime.kr");
        assert!(library.copy_of(mime).is_some());
        // Some modules are text in the compiler, and not files next to it.
        for file in ["http/mime.kr", "clock/clock.kr", "fs/fs.kr"] {
            let copy = library.copy_of(&Path::new(IN_PROGRAM).join(file));
            assert!(copy.is_some_and(|copy| copy.is_file()), "{file}");
        }
        // Only the library itself can have a function with the name of a built-in one, or a public
        // function that takes a pointer of C. And only in `std/sync` itself, the task of a function without a
        // result is `Task[void]` instead of `sync.Task[void]`, which the checker knows.
        let allowed = [
            "cannot redefine built-in function",
            "is `pub`, but it has a C pointer in it",
            "`void` cannot be used as a value type",
        ];
        let is_error = |p: &Json| {
            let message = p.get("message").as_str().unwrap_or_default();
            p.get("severity").as_usize() == Some(1)
                && !allowed.iter().any(|text| message.contains(text))
        };
        let files = Mutex::new(library_files());
        let (warnings, shown) = (Mutex::new(0), Mutex::new(0));
        let work = || {
            let mut server = with_library(&cache, &[]);
            loop {
                let next = files.lock().unwrap().next();
                let Some([module, name, text]) = next else {
                    break;
                };
                let copy = library.copy_of(&stdlib::virtual_path(module, name));
                let uri = uri_of(&copy.expect("a copy"));
                let sent = server.check(&uri, text.to_string());
                let problems = sent.get("params").get("diagnostics").to_string();
                assert_eq!(problems, "[]", "{module}/{name}");
                let doc = &server.docs[&uri];
                let errors: Vec<Json> = doc.problems().into_iter().filter(is_error).collect();
                assert_eq!(errors, [], "{module}/{name}");
                // Nothing offers to change it. The runtime modules have parameters that nothing uses.
                *warnings.lock().unwrap() += doc.lints().len();
                let params = [
                    ("textDocument", Json::obj([("uri", uri.as_str().into())])),
                    ("range", doc.range(Span::new(0, text.len()))),
                ];
                let hints = server.request("textDocument/inlayHint", &Json::obj(params.clone()));
                let hints = hints.expect("hints");
                *shown.lock().unwrap() += hints.as_arr().len();
                let edits = hints.as_arr().iter().map(|hint| hint.get("textEdits"));
                assert!(edits.into_iter().all(Json::is_null), "{module}/{name}");
                for method in ["codeAction", "formatting"] {
                    let method = format!("textDocument/{method}");
                    let reply = server.request(&method, &Json::obj(params.clone()));
                    assert_eq!(reply, Ok(Json::Null), "{module}/{name} {method}");
                }
            }
        };
        thread::scope(|scope| (0..4).for_each(|_| _ = scope.spawn(work)));
        assert!(warnings.into_inner().unwrap() > 0 && shown.into_inner().unwrap() > 50);
        let mut server = with_library(&cache, &[]);
        assert!(
            library
                .copy_of(Path::new("/home/std/http/mime.kr"))
                .is_none()
        );

        // The same file isn't listed twice when it is open and a program uses it.
        tell(&mut server, "didOpen", "main.kr", USES_HTTP);
        let copy = library.copy_of(mime).unwrap();
        let text = fs::read_to_string(&copy).expect("a file");
        // An editor can write the address in its own way.
        let uri = uri_of(&copy).replace("/mime.kr", "/%6Dime.kr");
        let document = Json::obj([("uri", uri.as_str().into()), ("text", text.into())]);
        let params = Json::obj([("textDocument", document)]);
        server.handle(&notification("textDocument/didOpen", params));
        let found = server.symbols("mime_type");
        let found: Vec<_> = (found.as_arr().iter())
            .map(|symbol| symbol.get("location").get("uri").as_str().unwrap())
            .collect();
        assert_eq!(found, [uri.as_str()]);
        tell(&mut server, "didChange", "main.kr", USES_HTTP);
        let place = ask_in(
            &mut server,
            "main.kr",
            ("print(", "mime"),
            "definition",
            &[],
        );
        assert_eq!(place.get("result").get("uri").as_str(), Some(uri.as_str()));
    }

    #[test]
    fn names_of_the_standard_library_stay() {
        let cache = Folder::new("names");
        let server = &mut with_library(&cache, &[("main.kr", USES_HTTP)]);
        let refused = |name: &str| {
            format!("`{name}` is part of the standard library, so it can't be renamed")
        };
        for (at, name) in [
            (("print(", "mime_type"), "mime_type"),
            (("import ", "mime_type"), "mime_type"),
            (("Fields.", "new"), "new"),
            (("http.", "Status"), "Status"),
            (("Status.", "Ok"), "Ok"),
            (("fields.", "items"), "items"),
            (("import ", "Headers"), "Headers"),
        ] {
            for (method, extra) in [
                ("rename", vec![("newName", "other")]),
                ("prepareRename", vec![]),
            ] {
                let reply = ask_in(server, "main.kr", at, method, &extra);
                let message = reply.get("error").get("message").as_str();
                assert_eq!(message, Some(refused(name).as_str()), "{method} {at:?}");
            }
        }
        // These names are only in this file.
        for (at, new, want) in [
            (
                ("Headers as ", "Fields"),
                "Lines",
                "import Headers as Lines from",
            ),
            (
                ("import \"std/", "http"),
                "web",
                "import \"std/http\" as web",
            ),
            (
                ("(\"a.css\"), ", "http"),
                "web",
                "import \"std/http\" as web",
            ),
            (("let ", "fields"), "lines", "let lines = Fields.new()"),
        ] {
            let reply = ask_in(server, "main.kr", at, "rename", &[("newName", new)]);
            let changes = reply.get("result").get("changes");
            assert!(
                matches!(changes, Json::Obj(files) if files.len() == 1),
                "{at:?}: {reply}"
            );
            let text = edited(USES_HTTP, changes.get(URI));
            assert!(text.contains(want), "{text}");
        }
        // Not even a local variable of a copy can change.
        let copy = server.open.library.copy_of(Path::new("<std>/http/mime.kr"));
        let uri = uri_of(&copy.expect("a copy"));
        let doc = server.read(&uri, Reach::Module).expect("a file");
        let symbols = doc.analysis.symbols.iter().filter(|s| s.file == 0);
        let mut count = 0;
        for symbol in symbols.filter(|s| s.kind.is_local()) {
            let reply = doc.rename(symbol.span.start, "other", &server.open);
            assert_eq!(reply, Err((-32803, refused(&symbol.name))));
            count += 1;
        }
        assert!(count > 0);
    }

    /// Something private in the standard library can't become `pub`.
    #[test]
    fn no_changes_to_the_standard_library() {
        let cache = Folder::new("private");
        let server = with_library(&cache, &[("main.kr", USES_HTTP)]);
        let doc = &server.docs[URI];
        let problems: Vec<&str> = doc.lints().iter().map(|l| l.message.as_str()).collect();
        assert!(
            problems.iter().any(|p| p.contains("private")),
            "{problems:?}"
        );
        let all = doc.range(Span::new(0, USES_HTTP.len()));
        let actions = doc.code_actions(&all, &Json::Null, &server.open);
        for action in actions.as_arr() {
            let changes = action.get("edit").get("changes");
            let is_here = matches!(changes, Json::Obj(files) if files.iter().all(|f| f.0 == URI));
            assert!(is_here, "{action}");
        }
    }

    /// The cache can be behind a link, and an editor can use either of the two paths.
    #[cfg(unix)]
    #[test]
    fn a_library_behind_a_link() {
        let folder = Folder::new("link");
        fs::create_dir(folder.0.join("real")).expect("a folder");
        std::os::unix::fs::symlink(folder.0.join("real"), folder.0.join("link")).expect("a link");
        // The first time, there is no folder for caches either.
        let mut server = Server::default();
        server.open.library = Library::inside(Some(folder.0.join("link/caches")));
        let server = &mut server;
        tell(server, "didOpen", "main.kr", USES_HTTP);
        let at = ("print(", "mime_type");
        let define = |server: &mut Server| {
            let found = ask_in(server, "main.kr", at, "definition", &[]);
            found.get("result").get("uri").as_str().unwrap().to_string()
        };
        let real = define(server);
        let path = path_of(&real).expect("a path");
        assert!(path.starts_with(folder.0.join("real/caches/kraken")) && path.is_file());
        let through_link = folder.0.join("link");
        let through_link = through_link.join(path.strip_prefix(folder.0.join("real")).unwrap());
        assert!(through_link.is_file());
        let clock = |path: &Path| path.with_file_name("../clock/clock.kr");
        for path in [&path, &through_link] {
            assert_eq!(real_path(path), real_path(&path_of(&real).unwrap()));
            let uri = uri_of(path);
            let text = fs::read_to_string(path).expect("a file");
            let request = |method: &str, extra: (&str, Json)| {
                let params = [
                    ("textDocument", Json::obj([("uri", uri.as_str().into())])),
                    extra,
                ];
                (format!("textDocument/{method}"), Json::obj(params))
            };
            let document =
                Json::obj([("uri", uri.as_str().into()), ("text", text.as_str().into())]);
            let open = Json::obj([("textDocument", document)]);
            server.handle(&notification("textDocument/didOpen", open.clone()));
            let doc = &server.docs[&uri];
            let start = doc
                .text
                .position(text.find("mime_type").expect("a function"));
            let whole = doc.range(Span::new(0, text.len()));
            for method in ["codeAction", "formatting"] {
                let (method, params) = request(method, ("range", whole.clone()));
                assert_eq!(server.request(&method, &params), Ok(Json::Null));
            }
            for method in ["prepareRename", "rename"] {
                let (method, params) = request(method, ("position", start.clone()));
                let mut params = params;
                if let Json::Obj(entries) = &mut params {
                    entries.push(("newName".to_string(), "other".into()));
                }
                let reply = server.request(&method, &params);
                assert!(reply.is_err_and(|(_, why)| why.contains("standard library")));
            }
            // It is one file, with the address that the editor has for it.
            let found = server.symbols("mime_type");
            assert_eq!(found.as_arr().len(), 1, "{found}");
            let place = found.as_arr()[0].get("location").get("uri").as_str();
            assert_eq!(place, Some(uri.as_str()));
            tell(server, "didChange", "main.kr", USES_HTTP);
            assert_eq!(define(server), uri);
            // The runtime modules have warnings that nobody can do anything about.
            let sent = server.check(&uri_of(&clock(path)), "fn a(b: int) {}".to_string());
            assert_eq!(sent.get("params").get("diagnostics").to_string(), "[]");
            server.docs.remove(&uri_of(&clock(path)));
            server.handle(&notification("textDocument/didClose", open));
            tell(server, "didChange", "main.kr", USES_HTTP);
            assert_eq!(define(server), real);
        }
        // A folder of the same name somewhere else isn't the library.
        let other = folder
            .0
            .join("other")
            .join(path.iter().rev().nth(2).unwrap());
        fs::create_dir_all(&other).expect("a folder");
        assert!(!server.open.library.has(&other.join("mime.kr")));
        assert!(
            !server
                .open
                .library
                .has(&folder.0.join("real/caches/main.kr"))
        );
    }

    #[test]
    fn a_library_without_a_folder() {
        let file = Path::new("<std>/http/mime.kr");
        assert!(Library::inside(None).copy_of(file).is_none());
        // A file is in the way.
        let cache = Folder::new("in_the_way");
        fs::write(cache.0.join("kraken"), "").expect("written");
        let library = Library::inside(Some(cache.0.clone()));
        assert!(library.copy_of(file).is_none() && library.has(file));

        let folder = |system: &str, set: &[(&str, &str)]| {
            let value = |name: &str| set.iter().find(|(n, _)| *n == name).map(|(_, v)| v.into());
            cache_folder(system, value).map(|path| path.to_string_lossy().replace('\\', "/"))
        };
        let home = ("HOME", "/home/me");
        let of = |system, set: &[_]| folder(system, set).unwrap_or_default();
        assert_eq!(of("macos", &[home]), "/home/me/Library/Caches");
        assert_eq!(of("linux", &[home]), "/home/me/.cache");
        let other = ("XDG_CACHE_HOME", "/cache");
        assert_eq!(of("linux", &[home, other]), "/cache");
        // A folder has to be the same one wherever the server was started.
        assert_eq!(
            of("linux", &[home, ("XDG_CACHE_HOME", "cache")]),
            "/home/me/.cache"
        );
        assert_eq!(folder("linux", &[("HOME", "")]), None);
        assert_eq!(folder("windows", &[home]), None);
    }

    /// Files that aren't open are read from the disk.
    #[test]
    fn call_hierarchy_in_closed_files() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("stdlib");
        let path = folder.join("test_deque.kr");
        let start = uri_of(&path);
        let mut server = Server::default();
        let text = fs::read_to_string(&path).expect("a program");
        server.check(&start, text.clone());
        let at = text.find(".push_back(").expect("a call") + 1;
        let doc = &server.docs[&start];
        let push = doc.hierarchy_item(doc.function_at(at).expect("a function"));
        let deque = uri_of(&folder.join("collections/deque.kr"));
        assert_eq!(push.get("uri").as_str(), Some(&deque[..]));
        assert!(!server.docs.contains_key(&deque));
        let names = |calls: &Json, side: &str| -> Vec<String> {
            let name = |call: &Json| Some(call.get(side).get("name").as_str()?.to_string());
            calls.as_arr().iter().filter_map(name).collect()
        };
        let calls = ask_calls(&mut server, &push, false);
        assert_eq!(names(&calls, "to"), ["Deque.make_room", "Deque.slot", "put_in"]);
        // `slot` is private, and called in a file that isn't open.
        let slot = calls.as_arr()[1].get("to").clone();
        let callers = names(&ask_calls(&mut server, &slot, true), "from");
        assert!(
            callers.contains(&"Deque.push_back".to_string()),
            "{callers:?}"
        );
        for call in ask_calls(&mut server, &push, true).as_arr() {
            let uri = call.get("from").get("uri").as_str().expect("a file");
            for range in call.get("fromRanges").as_arr() {
                assert_eq!(text_in(&server, uri, range), "push_back", "{uri}");
            }
        }
    }

    #[test]
    fn hover_in_a_program() {
        let server = &mut opened(&PROGRAM);
        for (path, at, want, doc) in [
            (
                "main.kr",
                ("let client = ", "Client"),
                "import Client from \"web\"\npub struct Client",
                "Talks to a server.",
            ),
            (
                "main.kr",
                ("Headers, ", "Cookie"),
                "import Cookie as Jar from \"web\"\npub struct Jar",
                "",
            ),
            (
                "main.kr",
                ("import \"net/", "http"),
                "import \"net/http\"",
                "Has `Box`, `Page`, `Status`, `get`.",
            ),
            (
                "main.kr",
                ("Client.", "new"),
                "pub fn Client.new(url: &str) -> Client",
                "Makes one.",
            ),
            (
                "main.kr",
                ("http.", "get"),
                "pub fn http.get(client: &Client, at: &str) -> http.Page",
                "Reads a page.",
            ),
            ("main.kr", ("let ", "client"), "let client: Client", ""),
            ("main.kr", ("let ", "page"), "let page: http.Page", ""),
            ("main.kr", ("let ", "jar"), "let jar: Jar", ""),
            ("main.kr", ("let ", "box"), "let box: http.Box[int]", ""),
            ("main.kr", ("let ", "inner"), "let inner: int", ""),
            (
                "main.kr",
                ("page.", "status"),
                "pub status: http.Status",
                "",
            ),
            ("main.kr", ("http.Status.", "Ok"), "http.Status.Ok", ""),
            ("main.kr", ("Bad(", "code"), "code: int", ""),
            (
                "net/http/get.kr",
                ("return ", "made"),
                "fn made(body: str, at: &str) -> Page",
                "",
            ),
            (
                "net/http/get.kr",
                ("status: ", "Status"),
                "pub enum Status",
                "",
            ),
            // `Client` isn't imported in this file, but `Page` is in the same module.
            ("net/http/status.kr", ("-> ", "Page"), "pub struct Page", ""),
        ] {
            let reply = ask_in(server, path, at, "hover", &[]);
            let shown = reply.get("result").get("contents").get("value");
            let want = match doc {
                "" => format!("```kraken\n{want}\n```"),
                _ => format!("```kraken\n{want}\n```\n\n{doc}"),
            };
            assert_eq!(shown.as_str(), Some(want.as_str()), "{path}: {at:?}");
        }
    }

    #[test]
    fn definition_and_references_in_a_program() {
        let server = &mut opened(&PROGRAM);
        for (path, at, want) in [
            ("main.kr", ("let client = ", "Client"), &["web.kr:2"][..]),
            ("main.kr", ("Headers, ", "Cookie"), &["web.kr:20"]),
            ("main.kr", ("let jar = ", "Jar"), &["web.kr:20"]),
            ("main.kr", ("http.", "get"), &["net/http/get.kr:12"]),
            ("main.kr", ("let page = ", "http"), &["main.kr:1"]),
            (
                "main.kr",
                ("import \"net/", "http"),
                &["net/http/get.kr:1", "net/http/status.kr:1"],
            ),
            ("main.kr", ("from \"", "web"), &["web.kr:1"]),
            (
                "net/http/get.kr",
                ("status: ", "Status"),
                &["net/http/status.kr:1"],
            ),
        ] {
            let reply = ask_in(server, path, at, "definition", &[]);
            assert_eq!(places_in(&reply), want, "{path}: {at:?}");
        }
        let client = [
            "main.kr:2",
            "main.kr:6",
            "net/http/get.kr:1",
            "net/http/get.kr:12",
            "web.kr:2",
            "web.kr:7",
            "web.kr:7",
        ];
        for (path, at, want) in [
            ("web.kr", ("pub struct ", "Client"), &client[..]),
            ("main.kr", ("let client = ", "Client"), &client),
            ("net/http/get.kr", ("client: &", "Client"), &client),
            (
                "web.kr",
                ("pub struct ", "Cookie"),
                &["main.kr:3", "main.kr:3", "main.kr:8", "web.kr:20"],
            ),
            (
                "main.kr",
                ("let jar = ", "Jar"),
                &["main.kr:3", "main.kr:8"],
            ),
            // Not `pub`, but another file of the module uses it.
            (
                "net/http/status.kr",
                ("fn ", "made"),
                &["net/http/get.kr:12", "net/http/status.kr:9"],
            ),
            (
                "net/http/status.kr",
                ("Status { ", "Ok"),
                &["main.kr:11", "net/http/status.kr:1", "net/http/status.kr:9"],
            ),
            (
                "net/http/get.kr",
                ("pub ", "body"),
                &["main.kr:11", "net/http/get.kr:4", "net/http/status.kr:9"],
            ),
        ] {
            let reply = ask_in(server, path, at, "references", &[]);
            assert_eq!(places_in(&reply), want, "{path}: {at:?}");
        }
    }

    /// The files after a change, or why it was refused.
    fn renamed(
        files: &[(&str, &str)],
        path: &str,
        at: (&str, &str),
        name: &str,
    ) -> Result<Vec<(String, String)>, String> {
        let reply = ask_in(&mut opened(files), path, at, "rename", &[("newName", name)]);
        if let Some(refused) = reply.get("error").get("message").as_str() {
            return Err(refused.to_string());
        }
        let changes = reply.get("result").get("changes");
        let after =
            |(path, src): &(&str, &str)| (path.to_string(), changed(src, changes.get(&uri(path))));
        Ok(files.iter().map(after).collect())
    }

    #[test]
    fn renaming_in_a_program() {
        // Each change is one word in one or more files: the file, the text before, and after.
        for (path, at, name, want) in [
            (
                "main.kr",
                ("let client = ", "Client"),
                "User",
                &[
                    ("main.kr", "import Client from", "import User from"),
                    ("main.kr", "= Client.new", "= User.new"),
                    ("web.kr", "struct Client {", "struct User {"),
                    (
                        "web.kr",
                        "-> Client { return Client(",
                        "-> User { return User(",
                    ),
                    ("net/http/get.kr", "import Client from", "import User from"),
                    ("net/http/get.kr", "client: &Client", "client: &User"),
                ][..],
            ),
            (
                "web.kr",
                ("pub struct ", "Cookie"),
                "Crumb",
                &[
                    ("main.kr", "Cookie as Jar", "Crumb as Jar"),
                    ("web.kr", "struct Cookie", "struct Crumb"),
                ],
            ),
            (
                "main.kr",
                ("Headers, ", "Cookie"),
                "Crumb",
                &[
                    ("main.kr", "Cookie as Jar", "Crumb as Jar"),
                    ("web.kr", "struct Cookie", "struct Crumb"),
                ],
            ),
            (
                "main.kr",
                ("let jar = ", "Jar"),
                "Tin",
                &[
                    ("main.kr", "Cookie as Jar", "Cookie as Tin"),
                    ("main.kr", "= Jar(", "= Tin("),
                ],
            ),
            (
                "main.kr",
                ("http.", "get"),
                "fetch",
                &[
                    ("main.kr", "http.get(", "http.fetch("),
                    ("net/http/get.kr", "fn get(", "fn fetch("),
                ],
            ),
            (
                "net/http/get.kr",
                ("return ", "made"),
                "built",
                &[
                    ("net/http/get.kr", "return made(", "return built("),
                    ("net/http/status.kr", "fn made(", "fn built("),
                ],
            ),
            (
                "main.kr",
                ("let page = ", "http"),
                "web",
                &[
                    ("main.kr", "\"net/http\"", "\"net/http\" as web"),
                    ("main.kr", "= http.get", "= web.get"),
                    ("main.kr", "= http.Box", "= web.Box"),
                    ("main.kr", "http.Status", "web.Status"),
                ],
            ),
        ] {
            let mut files: Vec<(String, String)> = Vec::new();
            for (file, src) in PROGRAM {
                let mut src = src.to_string();
                for (_, before, after) in want.iter().filter(|w| w.0 == file) {
                    assert_eq!(src.matches(before).count(), 1, "{before}");
                    src = src.replace(before, after);
                }
                files.push((file.to_string(), src));
            }
            assert_eq!(
                renamed(&PROGRAM, path, at, name),
                Ok(files),
                "{path}: {at:?}"
            );
        }
        for (path, at, name) in [
            // This is already imported in `main.kr`.
            ("web.kr", ("pub struct ", "Client"), "Headers"),
            ("web.kr", ("pub struct ", "Client"), "Jar"),
            // This is a private item of the module that imports it.
            ("web.kr", ("pub struct ", "Client"), "Status"),
            ("net/http/get.kr", ("pub fn ", "get"), "made"),
            ("net/http/get.kr", ("pub ", "body"), "length"),
        ] {
            let found = renamed(&PROGRAM, path, at, name);
            let want = format!("`{name}` is already the name of something else here");
            assert_eq!(found, Err(want), "{path}: {at:?}");
        }
        // The same name in two modules is fine.
        assert!(renamed(&PROGRAM, "web.kr", ("pub struct ", "Cookie"), "Page").is_ok());

        let mut broken = PROGRAM;
        broken[3].1 = "fn made(";
        assert_eq!(
            renamed(&broken, "web.kr", ("pub struct ", "Client"), "User"),
            Err(
                "fix the syntax errors of net/http/status.kr first, so every use can be found"
                    .to_string()
            )
        );
    }

    #[test]
    fn completion_in_a_program() {
        let main = |line: &str| {
            let mut files = PROGRAM;
            let src = files[0]
                .1
                .replace("    let inner", &format!("    {line}\n    let inner"));
            files[0].1 = src.leak();
            opened(&files)
        };
        let after = |line: &str| {
            let mut found = labels_in(&mut main(line), "main.kr", (line, ""));
            found.retain(|label| label != "copy" && label != "string");
            found.sort();
            found
        };
        assert_eq!(after("http."), ["Box", "Page", "Status", "get"]);
        assert_eq!(after("print(http."), ["Box", "Page", "Status", "get"]);
        // In front of a range, also if the line isn't finished yet.
        for rest in ["..]", "..", "..2"] {
            let start = "let part = page.body[http.";
            let mut server = main(&format!("{start}{rest}"));
            let found = labels_in(&mut server, "main.kr", (start, ""));
            assert!(found.contains(&"get".to_string()), "{rest}: {found:?}");
        }
        assert_eq!(after("http.Status."), ["Bad", "Ok"]);
        assert_eq!(after("page."), ["body", "size", "status"]);
        assert_eq!(
            after("http.get(&client, \"/\")."),
            ["body", "size", "status"]
        );
        assert_eq!(after("client."), ["left", "url"]);
        assert_eq!(after("Client."), ["new"]);
        assert_eq!(after("Jar."), [""; 0]);

        let mut files = PROGRAM;
        files[0].1 = files[0]
            .1
            .replace("Bad(code) { print(code) }", "http.")
            .leak();
        let at = ("print(page.body) }\n        http.", "");
        assert_eq!(labels_in(&mut opened(&files), "main.kr", at), ["Status"]);

        let names = labels_in(&mut opened(&PROGRAM), "main.kr", ("let inner = ", "box"));
        for name in ["Client", "Headers", "Jar", "http", "limit", "main", "page"] {
            assert!(names.contains(&name.to_string()), "{name}");
        }
        for name in ["Cookie", "Page", "get", "made", "hidden", "web"] {
            assert!(!names.contains(&name.to_string()), "{name}");
        }
        let names = labels_in(
            &mut opened(&PROGRAM),
            "net/http/get.kr",
            ("return ", "made"),
        );
        assert!(names.contains(&"made".to_string()) && names.contains(&"Status".to_string()));

        let own = labels_in(&mut opened(&PROGRAM), "web.kr", ("return self.", "secret"));
        assert!(own.contains(&"tries".to_string()) && own.contains(&"secret".to_string()));

        // Help while a call is being written.
        let line = "http.get(";
        let help = ask_in(&mut main(line), "main.kr", (line, ""), "signatureHelp", &[]);
        let help = help.get("result").get("signatures").as_arr()[0].clone();
        assert_eq!(
            help.get("label").as_str(),
            Some("get(client: &Client, at: &str) -> http.Page")
        );
    }

    #[test]
    fn completion_of_what_to_import() {
        let with = |import: &str| {
            let at = import.find('|').expect("a cursor");
            let mut files = PROGRAM.to_vec();
            let src = format!("{}\nfn main() {{}}", import.replacen('|', "", 1));
            files[0].1 = src.leak();
            files.push(("net/deep/er/x.kr", ""));
            files.push(("empty/folder/of/y.kr", ""));
            files.push(("my-notes/z.kr", ""));
            files.push(("target/z.kr", ""));
            labels_in(&mut opened(&files), "main.kr", (&import[..at], ""))
        };
        assert_eq!(with("import \"|\""), ["net", "web", "std"]);
        assert_eq!(with("import \"we|\""), ["net", "web", "std"]);
        assert_eq!(with("import \"net/|\""), ["deep", "http"]);
        assert_eq!(with("import { Client } from \"net/ht|\""), ["deep", "http"]);
        assert_eq!(with("import \"nope/|\""), [""; 0]);
        assert_eq!(with("import \"../|\""), [""; 0]);
        assert_eq!(with("import \"/|\""), [""; 0]);
        assert_eq!(with("import \"/ne|t\""), [""; 0]);
        assert_eq!(with("import \"web\"|"), ["as"]);

        assert_eq!(with("import | from \"web\""), [""; 0]);
        let all = ["Client", "Headers", "Cookie", "limit"];
        assert_eq!(with("import Cl| from \"web\""), all);
        assert_eq!(with("import {|} from \"web\""), all);
        assert_eq!(with("import { Client, | } from \"web\""), all[1..]);
        assert_eq!(
            with("import {\n    Client,\n    H|\n} from \"web\""),
            all[1..]
        );
        assert_eq!(with("import { Client | } from \"web\""), ["as"]);
        assert_eq!(with("import { Client as | } from \"web\""), [""; 0]);
        assert_eq!(with("import { | } from \"nope\""), [""; 0]);

        // A file can't import its own module.
        let mut server = opened(&PROGRAM);
        let found = labels_in(&mut server, "net/http/get.kr", ("from \"", "web"));
        assert_eq!(found, ["net", "web", "std"]);
        tell(
            &mut server,
            "didChange",
            "net/http/get.kr",
            "import \"net/\"",
        );
        let found = labels_in(&mut server, "net/http/get.kr", ("net/", ""));
        assert_eq!(found, [""; 0]);
    }

    #[test]
    fn problems_in_a_program() {
        let unused = |server: &Server, path: &str| -> Vec<String> {
            let lints = server.docs[&uri(path)].analysis.lints.iter();
            lints.map(|l| l.message.clone()).collect()
        };
        let server = opened(&PROGRAM);
        assert_eq!(unused(&server, "main.kr"), [""; 0]);
        assert_eq!(unused(&server, "web.kr"), ["`hidden` is never called"]);
        assert_eq!(unused(&server, "net/http/get.kr"), [""; 0]);
        // The other file of the module uses `made`.
        assert_eq!(
            unused(&server, "net/http/status.kr"),
            ["`forgotten` is never called"]
        );

        // Names in other files are none of this file's business.
        let mut files = PROGRAM;
        files[1].1 = "pub struct bad_name { pub Bad: int }\npub fn Worse[t](X: t) { let y = 1 }";
        files[0].1 =
            "import { bad_name, Worse } from \"web\"\nfn main() { Worse(bad_name(Bad: 1)) }";
        assert_eq!(unused(&opened(&files), "main.kr"), [""; 0]);

        // What isn't there is named, with what is.
        files[1].1 = PROGRAM[1].1;
        files[0].1 = "import \"web\"\nfn main() { print(web.Cleint.new(\"x\"), web.hidden()) }";
        let server = opened(&files);
        let doc = &server.docs[&uri("main.kr")];
        assert_eq!(doc.analysis.lints[0].message, "`web` has no `Cleint`");
        assert_eq!(
            doc.analysis.lints[0].help.as_deref(),
            Some("did you mean `Client`?")
        );
    }

    /// A mistake can point at other places, also in other files. Each one is a link in the editor.
    #[test]
    fn every_place_of_a_mistake_is_sent() {
        const LIB: &str = "pub fn show[T](x: T) -> str {\n    return f\"🦀{x.name}\"\n}\n";
        const MAIN: &str = "import \"lib\"\n\nstruct User { id: int }\n\nfn main() {\n    print(lib.show(User(id: 1)))\n}\n";
        let places = |problem: &Json| -> Vec<(String, usize, usize, String)> {
            let related = problem.get("relatedInformation").as_arr().iter();
            let place = |r: &Json| {
                let start = r.get("location").get("range").get("start");
                let text = |j: &Json| j.as_str().unwrap_or_default().to_string();
                let uri = text(r.get("location").get("uri"));
                let number = |name: &str| start.get(name).as_usize().expect("a number");
                let file = uri.rsplit('/').next().unwrap_or_default().to_string();
                let at = (number("line"), number("character"));
                (file, at.0, at.1, text(r.get("message")))
            };
            related.map(place).collect()
        };
        let place = |file: &str, line: usize, column: usize, text: &str| {
            (file.to_string(), line, column, text.to_string())
        };
        let problems = |sent: Vec<Json>| -> Vec<Json> {
            let first = sent.first().expect("something is sent");
            first.get("params").get("diagnostics").as_arr().to_vec()
        };

        // The generic code is in the other file, and what is wrong with it is only shown here. The
        // crab takes up two columns.
        let mut server = opened(&[("lib.kr", LIB)]);
        let sent = problems(tell(&mut server, "didOpen", "main.kr", MAIN));
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(
            sent[0].get("message").as_str(),
            Some(&*format!(
                "`User` has no field `name`\nnote: in `show[User]` (`T` is `User`), in the generic code at {TOP}/lib.kr:2:18"
            ))
        );
        assert_eq!(
            places(&sent[0]),
            [place("lib.kr", 1, 18, "the generic code")]
        );

        // Every part of a message, in the order that `kraken check` writes them.
        let doc = &server.docs[&uri("main.kr")];
        let there = doc.others[0].start;
        let error = Diagnostic::error("headline", Span::new(14, 20))
            .with_label(Span::new(there + 7, there + 11), "over there")
            .with_primary_label("next to it")
            .with_label(Span::new(28, 30), "")
            .with_label(Span::new(1_000_000, 1_000_001), "nowhere")
            .with_help("what to do")
            .with_note("why");
        let sent = doc.problem(&Lint::error("error", error));
        assert_eq!(
            sent.get("message").as_str(),
            Some("headline\nnext to it\nnote: why\nhelp: what to do")
        );
        assert_eq!(
            places(&sent),
            [
                place("lib.kr", 0, 7, "over there"),
                place("main.kr", 2, 14, "also here"),
            ]
        );

        // A mistake in another file that has to be fixed first.
        let broken = "pub fn show(\n";
        tell(&mut server, "didChange", "lib.kr", broken);
        let sent = problems(tell(&mut server, "didChange", "main.kr", MAIN));
        assert_eq!(
            sent[0].get("message").as_str(),
            Some("this can't be checked until `lib.kr` is fixed\nnote: line 2 there: unclosed `(`")
        );
        let there = place("lib.kr", 1, 0, "this has to be fixed first");
        assert_eq!(places(&sent[0]), [there]);
    }

    /// The library needs something that the type doesn't have, and every call is underlined for that.
    #[test]
    fn calls_with_the_same_mistake() {
        const TOP: &str = "import { is_sorted } from \"std/collections\"\npub struct User { pub age: int }\n";
        let main = format!("import {{ first }} from \"lib\"\n{TOP}fn main() {{\n    let a = [User(age: 1)]\n    print(is_sorted(&a), first())\n    print(is_sorted(&a))\n}}\n");
        let lib = format!("{TOP}pub fn first() -> bool {{\n    return is_sorted(&[User(age: 1)])\n}}\n");
        let server = opened(&[("lib.kr", &lib), ("main.kr", &main)]);
        let found = |path: &str| -> Vec<(usize, usize, usize)> {
            let problems = server.docs[&uri(path)].problems();
            let found = problems.iter().map(|problem| {
                let text = problem.get("message").as_str().expect("a text");
                assert!(text.starts_with("cannot compare `User` and `User` with `<`\ncalled here\n"), "{text}");
                let start = problem.get("range").get("start");
                let number = |name: &str| start.get(name).as_usize().expect("a number");
                (number("line"), number("character"), problem.get("relatedInformation").as_arr().len())
            });
            found.collect()
        };
        // Below each one is only the place in the library.
        assert_eq!(found("main.kr"), [(5, 10, 1), (6, 10, 1)]);
        assert_eq!(found("lib.kr"), [(3, 11, 1)]);
    }

    #[test]
    fn files_that_use_a_changed_file_are_checked_again() {
        let uris = |sent: &[Json]| -> Vec<String> {
            let uri_in = |m: &Json| m.get("params").get("uri").as_str().map(String::from);
            sent.iter().filter_map(uri_in).collect()
        };
        let mut server = opened(&PROGRAM);
        let all = |paths: &[&str]| paths.iter().map(|p| uri(p)).collect::<Vec<_>>();
        let sent = tell(&mut server, "didChange", "web.kr", "pub struct Client {}");
        let users = ["web.kr", "main.kr", "net/http/get.kr", "net/http/status.kr"];
        assert_eq!(uris(&sent), all(&users));
        let sent = tell(&mut server, "didChange", "main.kr", PROGRAM[0].1);
        assert_eq!(uris(&sent), all(&["main.kr"]));

        // A missing module can be added, and taken away again.
        let messages = |sent: &[Json], path: &str| -> Vec<String> {
            let is_it = |m: &&Json| m.get("params").get("uri").as_str() == Some(&uri(path));
            let found = sent
                .iter()
                .find(is_it)
                .expect(path)
                .get("params")
                .get("diagnostics");
            let found = found
                .as_arr()
                .iter()
                .filter(|d| d.get("code").as_str() == Some("import"));
            found
                .filter_map(|d| d.get("message").as_str().map(String::from))
                .collect()
        };
        let src = "import \"new\"\nfn main() { new.run() }";
        let sent = tell(&mut server, "didChange", "main.kr", src);
        assert!(messages(&sent, "main.kr")[0].starts_with("cannot find module \"new\""));
        let sent = tell(&mut server, "didOpen", "new.kr", "pub fn run() {}");
        assert_eq!(messages(&sent, "main.kr"), [""; 0]);
        let sent = tell(&mut server, "didClose", "new.kr", "");
        assert!(messages(&sent, "main.kr")[0].starts_with("cannot find module \"new\""));
    }

    /// Renames every name from every place where it is written, and looks for names that lost their
    /// meaning in any of the files.
    #[test]
    fn renaming_anything_in_a_program() {
        let open = |files: &[(String, String)]| {
            let files: Vec<_> = files
                .iter()
                .map(|(p, s)| (p.as_str(), s.as_str()))
                .collect();
            opened(&files)
        };
        // For each name: how often it is written, in all files.
        let count = |files: &[(String, String)], name: &str| -> usize {
            let words = files
                .iter()
                .flat_map(|(_, src)| lexer::lex(src).expect("lexes"));
            let is_it = |t: &Token| matches!(&t.kind, TokenKind::Ident(n) if n == name);
            words.filter(is_it).count()
        };
        let program = PROGRAM.map(|(path, src)| (path.to_string(), src.to_string()));
        let server = open(&program);
        thread::scope(|scope| {
            for (path, src) in &program {
                let doc = &server.docs[&uri(path)];
                let (server, program) = (&server, &program);
                scope.spawn(move || {
                    for token in lexer::lex(src).expect("lexes") {
                        let TokenKind::Ident(old) = &token.kind else {
                            continue;
                        };
                        let pos = token.span.start;
                        if doc.meaning_at(pos).is_none() || ["self", "main"].contains(&old.as_str())
                        {
                            continue;
                        }
                        let more = doc.with_every_use(pos, &server.open);
                        let whole = more.as_ref().unwrap_or(doc);
                        let is_upper = old.starts_with(|c: char| c.is_ascii_uppercase());
                        let new = if is_upper { "Zzz" } else { "zzz" };
                        let places = whole.places(pos, false);
                        let reply = whole.rename(pos, new, &server.open);
                        let reply = reply.unwrap_or_else(|e| panic!("{path}: {old}: {}", e.1));
                        let after = |(path, src): &(String, String)| {
                            (
                                path.clone(),
                                changed(src, reply.get("changes").get(&uri(path))),
                            )
                        };
                        let files: Vec<_> = program.iter().map(after).collect();
                        assert_eq!(count(&files, new), places.len(), "{path}: {old}");
                        for (path, doc) in open(&files).docs {
                            let mut lints = doc.analysis.lints.iter();
                            let lost = lints.find(|l| l.severity == Severity::Error);
                            assert_eq!(lost, None, "{path}: {old}");
                            let all = doc.analysis.symbols.len();
                            let before = server.docs[&path].analysis.symbols.len();
                            assert_eq!(all, before, "{path}: {old}");
                        }
                    }
                });
            }
        });
    }

    /// Takes out every word, or puts a wrong one there, in every file of a program.
    #[test]
    fn unfinished_programs_never_crash() {
        thread::scope(|scope| {
            for (i, (path, src)) in PROGRAM.iter().enumerate() {
                for word in ["", "0", "web"] {
                    scope.spawn(move || {
                        let open = opened(&PROGRAM).open;
                        for token in lexer::lex(src).expect("lexes") {
                            let (start, end) = (token.span.start, token.span.end);
                            let text = format!("{}{word}{}", &src[..start], &src[end..]);
                            let mut open = OpenFiles {
                                texts: open.texts.clone(),
                                ..OpenFiles::default()
                            };
                            let at = PathBuf::from(format!("{TOP}/{path}"));
                            open.texts.insert(at, text.clone());
                            let reach = match word {
                                "" => Reach::Program,
                                "0" => Reach::Imports,
                                _ => Reach::Module,
                            };
                            let doc = Doc::open(&uri(path), text.clone(), &open, reach);
                            doc.problems();
                            doc.completion(start, true);
                            doc.modules_at(start, &open.texts);
                            doc.signature_help(start);
                            doc.hover(start);
                            doc.definition(start);
                            doc.places(start, true);
                            doc.outline();
                            doc.semantic_tokens();
                            _ = doc.rename(start, "zzz", &open);
                            doc.code_actions(
                                &doc.range(Span::new(0, text.len())),
                                &Json::Null,
                                &open,
                            );
                            // The other files see it too.
                            let (other, src) = PROGRAM[usize::from(i == 0)];
                            Doc::open(&uri(other), src.to_string(), &open, Reach::Program)
                                .problems();
                        }
                    });
                }
            }
        });
    }

    /// The type of every variable is the same as when everything is written in one file.
    #[test]
    fn types_are_the_same_as_in_one_file() {
        let types = |doc: &Doc| -> Vec<(String, String)> {
            let is_local = |s: &&Symbol| s.file == 0 && s.kind.is_local();
            let locals = doc.analysis.symbols.iter().filter(is_local);
            let shown = |s: &Symbol| {
                s.ty.to_string()
                    .replace("http.", "")
                    .replace("Jar", "Cookie")
            };
            locals.map(|s| (s.name.clone(), shown(s))).collect()
        };
        let mut one = String::new();
        for (_, src) in PROGRAM {
            let lines = src.lines().filter(|line| !line.starts_with("import "));
            lines.for_each(|line| one.push_str(&format!("{line}\n")));
        }
        let one = one
            .replace("http.", "")
            .replace("Jar", "Cookie")
            .replace("pub ", "");
        assert_eq!(messages(&one), Some(Vec::new()), "{one}");
        let one = Doc::new("", one);
        let server = opened(&PROGRAM);
        let mut all = types(&one);
        let mut split = Vec::new();
        for (path, _) in PROGRAM {
            split.extend(types(&server.docs[&uri(path)]));
        }
        // The order depends on which files are read completely.
        split.sort();
        all.sort();
        assert_eq!(split, all);
        assert!(
            all.len() == 15 && all.iter().all(|(_, ty)| !ty.contains('?')),
            "{all:?}"
        );
    }

    /// The programs in several files that the compiler is tested with: name, files, and its messages.
    pub(crate) fn programs_in(text: &'static str) -> Vec<(String, Files, String)> {
        let programs = crate::checker::tests::programs(text).into_iter();
        let split = |file: &str| {
            let (path, text) = file.split_once('\n').unwrap_or((file, ""));
            (path.to_string(), text.to_string())
        };
        let files = |src: &str| {
            let src = format!("\n{src}");
            src.split("\n--- ").skip(1).map(split).collect()
        };
        programs
            .map(|(name, src, want)| (name.to_string(), files(&src), want))
            .collect()
    }

    fn open_all(files: &[(String, String)]) -> Server {
        let files: Vec<_> = files
            .iter()
            .map(|(p, s)| (p.as_str(), s.as_str()))
            .collect();
        opened(&files)
    }

    /// Other open files are checked when nothing else has to be done, or when someone asks about them.
    #[test]
    fn files_that_use_a_changed_one_are_checked_later() {
        let main = "import \"lib\"\n\nfn main() { print(lib.one()) }\n";
        let lib = "pub fn one() -> int { return 1 }\n";
        let mut server = opened(&[("main.kr", main), ("other.kr", main), ("lib.kr", lib)]);
        assert!(server.unchecked.is_empty());
        let about = |sent: &[Json]| -> Vec<(String, usize)> {
            let shown = sent.iter().map(|m| m.get("params"));
            let shown = shown.filter(|p| !p.get("diagnostics").is_null());
            let name = |p: &Json| p.get("uri").as_str().map(|u| u.replace(&uri(""), ""));
            shown
                .map(|p| {
                    (
                        name(p).expect("a file"),
                        p.get("diagnostics").as_arr().len(),
                    )
                })
                .collect()
        };
        let change = |server: &mut Server, text: &str| {
            let document = Json::obj([("uri", uri("lib.kr").as_str().into())]);
            let changes = vec![Json::obj([("text", text.into())])];
            let params = [
                ("textDocument", document),
                ("contentChanges", changes.into()),
            ];
            server.handle(&notification("textDocument/didChange", Json::obj(params)))
        };
        let sent = change(&mut server, "pub fn two() -> int { return 2 }\n");
        assert_eq!(about(&sent), [("lib.kr".to_string(), 0)]);
        // The answer already knows the new text, and the problems of that file come with it.
        let request = Json::obj([
            ("id", 1.into()),
            ("method", "textDocument/definition".into()),
            (
                "params",
                Json::obj([
                    (
                        "textDocument",
                        Json::obj([("uri", uri("main.kr").as_str().into())]),
                    ),
                    (
                        "position",
                        Json::obj([("line", 2.into()), ("character", 23.into())]),
                    ),
                ]),
            ),
        ]);
        let sent = server.handle(&request);
        assert!(sent[0].get("result").is_null(), "{}", sent[0]);
        assert_eq!(about(&sent[1..]), [("main.kr".to_string(), 1)]);
        let next = server.check_next().expect("one more file");
        assert_eq!(about(&[next]), [("other.kr".to_string(), 1)]);
        assert!(server.check_next().is_none());
        // Two changes need only one check of the others.
        change(&mut server, "pub fn on() -> int { return 1 }\n");
        change(&mut server, lib);
        let rest: Vec<Json> = std::iter::from_fn(|| server.check_next()).collect();
        let want = ["main.kr", "other.kr"].map(|name| (name.to_string(), 0));
        assert_eq!(about(&rest), want);
        let sent = server.handle(&request);
        assert!(!sent[0].get("result").is_null());
        assert_eq!(sent.len(), 1);
    }

    /// The types in a file can change with another file, and then the editor has to ask again.
    #[test]
    fn the_editor_asks_for_types_again() {
        let main = "import \"lib\"\n\nfn main() {\n    let a = lib.one()\n    print(a)\n}\n";
        let mut server = opened(&[
            ("main.kr", main),
            ("lib.kr", "pub fn one() -> int { return 1 }\n"),
        ]);
        let id = |message: Option<Json>| message.map(|m| m.get("id").to_string());
        assert_eq!(id(server.refresh()), None, "not every editor knows this");
        server.refreshes = true;
        assert_eq!(id(server.refresh()), Some("\"refresh 1\"".to_string()));
        assert_eq!(id(server.refresh()), None);
        // `tell` also checks the other files.
        tell(
            &mut server,
            "didChange",
            "lib.kr",
            "pub fn one() -> [int] { return [] }\n",
        );
        assert!(with_types(&server.docs[&uri("main.kr")]).contains("let a: [int] = lib"));
        assert_eq!(id(server.refresh()), Some("\"refresh 2\"".to_string()));
        server.has_new_types = true;
        server.unchecked.insert(uri("main.kr"));
        assert_eq!(id(server.refresh()), None);
        // A file that nobody else uses changes nothing.
        let mut server = Server {
            refreshes: true,
            ..opened(&[])
        };
        tell(&mut server, "didOpen", "main.kr", "fn main() {}\n");
        assert_eq!(id(server.refresh()), None);
    }

    /// After `shutdown`, nothing more is sent than the answers.
    #[test]
    fn nothing_is_checked_after_shutdown() {
        let main = "import \"lib\"\n\nfn main() { print(lib.one()) }\n";
        let mut server = opened(&[
            ("main.kr", main),
            ("lib.kr", "pub fn one() -> int { return 1 }\n"),
        ]);
        server.refreshes = true;
        let change = |text: &str| {
            let document = Json::obj([("uri", uri("lib.kr").into())]);
            let changes = vec![Json::obj([("text", text.into())])];
            Json::obj([
                ("method", "textDocument/didChange".into()),
                (
                    "params",
                    Json::obj([
                        ("textDocument", document),
                        ("contentChanges", changes.into()),
                    ]),
                ),
            ])
        };
        let request = |method: &str| Json::obj([("id", 1.into()), ("method", method.into())]);
        assert_eq!(
            server
                .handle(&change("pub fn one() -> str { return str(\"\") }\n"))
                .len(),
            1
        );
        assert_eq!(server.unchecked.len(), 1);
        let replies = server.handle(&request("shutdown"));
        assert_eq!(replies.len(), 1);
        assert!(replies[0].get("error").is_null(), "{}", replies[0]);
        assert!(server.check_next().is_none() && server.refresh().is_none());
        assert_eq!(server.handle(&change("nope")).len(), 0);
        assert!(server.check_next().is_none() && server.refresh().is_none());
        let replies = server.handle(&request("workspace/symbol"));
        assert_eq!(replies[0].get("error").get("code"), &Json::Num(-32600.0));
        assert!(!server.exit);
        server.handle(&Json::obj([("method", "exit".into())]));
        assert!(server.exit);
    }

    /// If more was typed in the meantime, only the last text has to be checked.
    #[test]
    fn only_the_newest_text_counts() {
        let message = |method: &str, path: &str| {
            let document = Json::obj([("uri", uri(path).as_str().into())]);
            notification(method, Json::obj([("textDocument", document)]))
        };
        let change = "textDocument/didChange";
        let first = message(change, "a.kr");
        assert!(is_replaced(&first, &message(change, "a.kr")));
        assert!(!is_replaced(&first, &message(change, "b.kr")));
        assert!(!is_replaced(&first, &message("textDocument/hover", "a.kr")));
        assert!(!is_replaced(
            &message("textDocument/didOpen", "a.kr"),
            &first
        ));
        assert!(!is_replaced(&message("textDocument/hover", "a.kr"), &first));
    }

    /// The errors that are shown in a file, as `main.kr:2:10 the message`.
    fn errors_in(server: &Server, path: &str) -> Vec<String> {
        let problems = server.docs[&uri(path)].problems();
        let errors = problems
            .iter()
            .filter(|p| p.get("severity").as_usize() == Some(1));
        let shown = |p: &Json| {
            let start = p.get("range").get("start");
            let (line, column) = (
                start.get("line").as_usize()?,
                start.get("character").as_usize()?,
            );
            let message = p.get("message").as_str()?.lines().next()?.to_string();
            Some(format!("{path}:{}:{} {message}", line + 1, column + 1))
        };
        errors.filter_map(shown).collect()
    }

    #[test]
    fn errors_are_the_same_as_the_compilers() {
        let mut all = programs_in(include_str!("../tests/programs/modules_refused.txt"));
        all.extend(programs_in(include_str!(
            "../tests/programs/traits_refused.txt"
        )));
        assert!(all.len() > 80);
        for (name, files, want) in all {
            let server = open_all(&files);
            let main = errors_in(&server, &files[0].0);
            for (path, _) in &files {
                let found = errors_in(&server, path);
                let here = format!("{path}:");
                for line in want.lines().filter(|line| line.starts_with(&here)) {
                    // A mistake in generic code can come from the way that `main.kr` uses it.
                    let message = line.split_once(' ').expect("a message").1;
                    let is_shown = found.contains(&line.to_string())
                        || main.iter().any(|shown| shown.ends_with(message));
                    assert!(is_shown, "{name}: {line}\n{found:#?}");
                }
                // Every file in a cycle says so, and the compiler reports it once. And if two modules
                // have the same `impl` and don't know each other, the file that imports both shows it.
                let says = |errors: &[String], text| errors.iter().any(|e| e.contains(text));
                if !says(&found, "import cycle") && !says(&main, "there are two `impl") {
                    let is_wrong = want.contains(&here);
                    assert_eq!(!found.is_empty(), is_wrong, "{name}: {found:#?}");
                }
            }
        }
    }

    /// Both files show it, and both are right again once one of them is changed.
    #[test]
    fn the_same_name_in_two_files_of_a_module() {
        let server = &mut opened(&[
            (
                "main.kr",
                "import \"shapes\"\nfn main() { print(shapes.count()) }\n",
            ),
            (
                "shapes/a.kr",
                "enum Part { One }\npub fn count() -> int { return when Part.One { One { 1 } } }\n",
            ),
            ("shapes/b.kr", "pub struct Part { pub name: str }\n"),
        ]);
        let a = ["shapes/a.kr:1:6 there are two types called `Part`"];
        assert_eq!(errors_in(server, "shapes/a.kr"), a);
        let b = ["shapes/b.kr:1:12 there are two types called `Part`"];
        assert_eq!(errors_in(server, "shapes/b.kr"), b);
        assert_eq!(errors_in(server, "main.kr"), [""; 0]);
        let problem = &server.docs[&uri("shapes/a.kr")].problems()[0];
        let other = &problem.get("relatedInformation").as_arr()[0];
        assert_eq!(other.get("message").as_str(), Some("also defined here"));
        let place = other.get("location").get("uri").as_str();
        assert_eq!(place, Some(&uri("shapes/b.kr")[..]));
        tell(server, "didChange", "shapes/b.kr", "pub struct Piece {}\n");
        for path in ["main.kr", "shapes/a.kr", "shapes/b.kr"] {
            assert_eq!(errors_in(server, path), [""; 0]);
        }
    }

    /// Names that other files use without importing them: arguments with a name, and what generic code
    /// uses of a type that it gets.
    const USED_FROM_AFAR: &str = "\
=== named_arguments
--- main.kr
import \"web\"
import connect as open from \"web\"

fn main() {
    let c = web.Client()
    print(web.connect(port: 80), c.send(port: 81), open(port: 82), web.Client.make(size: 1).send(2))
}
--- other.kr
import \"web\"

pub fn again() -> int {
    let c = web.Client()
    return web.connect(port: 90) + c.send(port: 91) + web.first[int](of: 1, or: 2)
}
--- web.kr
pub fn connect(port: int) -> int { return port + inner(port: port) }

fn inner(port: int) -> int { return port }

pub fn first[T](of: T, or: T) -> T { return of }

pub struct Client {
    pub fn make(size: int) -> Client { return Client() }

    pub fn send(&self, port: int) -> int { return port }
}

=== a_method_named_by_generic_code
--- main.kr
import \"lib\"

struct A {
    pub fn grow(&self, by: int) -> int { return by }
}

fn main() { print(lib.grow_it(&A())) }
--- lib.kr
pub fn grow_it[T](x: &T) -> int { return x.grow(by: 1) }

=== variants_named_by_generic_code
--- main.kr
import \"lib\"

enum Color { Red, Blue }

fn main() { print(lib.is_red(&Color.Red), lib.is_red(&Color.Blue)) }
--- lib.kr
pub fn is_red[T](x: &T) -> bool { return when x { Red { true } _ { false } } }

=== variants_named_by_generic_code_that_another_file_calls
--- main.kr
import \"app\"

fn main() { print(app.run()) }
--- app/color.kr
enum Color { Red, Mixed(red: int) }
--- app/run.kr
import \"lib\"

pub fn run() -> int { return lib.amount(&Color.Mixed(red: 3)) + lib.amount(&Color.Red) }
--- lib.kr
pub fn amount[T](x: &T) -> int { return when x { Red { 255 } Mixed(n) { *n } } }

=== variants_made_by_generic_code
--- main.kr
import \"lib\"

enum E { Empty, Val(num: int) }

fn main() {
    let e: E = lib.mk_val[E]()
    when e {
        Empty {}
        Val(n) { print(n) }
    }
}
--- lib.kr
import \"deep\"

pub fn mk_val[T]() -> T { return deep.make[T]() }
--- deep.kr
pub fn make[T]() -> T { return T.Val(num: 1) }
";

    /// Renames every name from every place, the way the server does it. Either the program still
    /// compiles, whichever of its files is opened, or the rename is refused for a good reason.
    #[test]
    fn renaming_anything_keeps_a_program_in_several_files_the_same() {
        let mut all = programs_in(include_str!("../tests/programs/modules_run.txt"));
        all.extend(programs_in(include_str!(
            "../tests/programs/loops_modules_run.txt"
        )));
        all.extend(programs_in(include_str!(
            "../tests/programs/traits_modules_run.txt"
        )));
        all.extend(programs_in(include_str!(
            "../tests/programs/limits_modules_run.txt"
        )));
        all.extend(programs_in(include_str!("../tests/programs/debug_run.txt")));
        all.extend(programs_in(include_str!("../tests/programs/try_run.txt")));
        for file in [include_str!("../tests/programs/hashable_run.txt"), include_str!("../tests/programs/equatable_run.txt")] {
            let one_file = |(name, src, want): (&str, String, String)| (name.to_string(), vec![("main.kr".to_string(), src)], want);
            all.extend(crate::checker::tests::programs(file).into_iter().map(one_file));
        }
        assert!(all.len() > 8);
        all.extend(programs_in(USED_FROM_AFAR));
        let mistakes = |files: &[(String, String)]| -> Vec<String> {
            let server = open_all(files);
            let found = files.iter().flat_map(|(path, _)| errors_in(&server, path));
            found.collect()
        };
        // Names that mean something in every program can't be renamed.
        let is_built_in = |name: &str| {
            ["self", "Self", "main", "_", "from", "void"].contains(&name)
                || PRIMITIVES.contains(&name)
                || BUILTIN_FUNCTIONS.iter().any(|b| b.0 == name)
                || METHODS.iter().any(|m| m.name == name)
        };
        let unknown = Mutex::new(Vec::new());
        let (renamed, refused) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let next = AtomicUsize::new(0);
        let work = || {
            while let Some((name, files, _)) = all.get(next.fetch_add(1, Relaxed)) {
                assert_eq!(mistakes(files), [""; 0], "{name}");
                let server = open_all(files);
                for (path, src) in files {
                    let doc = &server.docs[&uri(path)];
                    for token in lexer::lex(src).expect("lexes") {
                        let TokenKind::Ident(old) = &token.kind else {
                            continue;
                        };
                        let pos = token.span.start;
                        let place = format!("{name}: {path}: {old} at {pos}");
                        if doc.meaning_at(pos).is_none()
                            || ["self", "Self", "main"].contains(&old.as_str())
                        {
                            let is_open =
                                doc.analysis.unresolved.iter().any(|u| u.span.start == pos)
                                    || doc
                                        .analysis
                                        .unresolved_args
                                        .iter()
                                        .any(|u| u.1.span.start == pos);
                            let is_word =
                                ["auto", "const", "trait", "impl"].contains(&old.as_str());
                            if !is_built_in(old) && !is_open && !is_word {
                                unknown
                                    .lock()
                                    .unwrap()
                                    .push(format!("{name}: {path}: {old}"));
                            }
                            continue;
                        }
                        let is_upper = old.starts_with(|c: char| c.is_ascii_uppercase());
                        let new = if is_upper { "Zzz" } else { "zzz" };
                        let more = doc.with_every_use(pos, &server.open);
                        let doc = more.as_ref().unwrap_or(doc);
                        let reply = match doc.rename(pos, new, &server.open) {
                            Ok(reply) => reply,
                            Err((_, e)) if e.contains("is part of the standard library") => {
                                continue;
                            }
                            Err((_, e)) => {
                                // Changing the places that are known has to break something.
                                let is_right = [
                                    "can't tell",
                                    "`close` has to keep",
                                    "`next` has to keep",
                                    "`equals` has to keep",
                                    "`key` has to keep",
                                ];
                                let is_right = is_right.iter().any(|start| e.starts_with(start));
                                assert!(is_right, "{place}: {e}");
                                let places = doc.places(pos, false).into_iter();
                                let edits = places.map(|at| (at, new.to_string())).collect();
                                let reply = doc.edits(edits);
                                let after = after_edits(files, &reply);
                                // A type always has an `==` and a `string`, also without its own ones.
                                let is_broken = ["equals", "string"].contains(&old.as_str())
                                    || !mistakes(&after).is_empty();
                                assert!(is_broken, "{place}: {e}");
                                refused.fetch_add(1, Relaxed);
                                continue;
                            }
                        };
                        let after = after_edits(files, &reply);
                        assert_eq!(mistakes(&after), [""; 0], "{place}: {after:#?}");
                        renamed.fetch_add(1, Relaxed);
                    }
                }
            }
        };
        thread::scope(|scope| (0..4).for_each(|_| _ = scope.spawn(work)));
        // These are in generic code, which doesn't import the types it gets.
        let mut unknown = unknown.into_inner().unwrap();
        unknown.sort();
        let want = [
            "a_method_named_by_generic_code: lib.kr: by",
            "variants_made_by_generic_code: deep.kr: num",
        ];
        assert_eq!(unknown, want);
        let (renamed, refused) = (renamed.into_inner(), refused.into_inner());
        assert!(
            renamed > 400 && refused > 0 && refused < 60,
            "{renamed} {refused}"
        );
    }

    fn after_edits(files: &[(String, String)], reply: &Json) -> Files {
        let changes = reply.get("changes");
        let after =
            |(path, src): &(String, String)| (path.clone(), changed(src, changes.get(&uri(path))));
        files.iter().map(after).collect()
    }

    #[test]
    fn named_arguments_in_a_program() {
        let all = programs_in(USED_FROM_AFAR);
        let server = &mut open_all(&all[0].1);
        for (path, at) in [
            ("web.kr", ("connect(", "port")),
            ("main.kr", ("web.connect(", "port")),
            ("main.kr", ("open(", "port")),
        ] {
            let reply = ask_in(server, path, at, "references", &[]);
            let want = [
                "main.kr:6",
                "main.kr:6",
                "other.kr:5",
                "web.kr:1",
                "web.kr:1",
                "web.kr:1",
            ];
            assert_eq!(places_in(&reply), want, "{path}: {at:?}");
            let reply = ask_in(server, path, at, "definition", &[]);
            assert_eq!(places_in(&reply), ["web.kr:1"], "{path}: {at:?}");
            let reply = ask_in(server, path, at, "hover", &[]);
            let shown = reply.get("result").get("contents").get("value");
            assert_eq!(
                shown.as_str(),
                Some("```kraken\nport: int\n```"),
                "{path}: {at:?}"
            );
        }
    }

    /// The quick fixes for everything in a file: what they are called, and the files after each one.
    fn fixes_in(server: &Server, files: &[(String, String)], path: &str) -> Vec<(String, Files)> {
        let doc = &server.docs[&uri(path)];
        let all = doc.range(Span::new(0, doc.text.src.len()));
        let actions = doc.code_actions(&all, &Json::Null, &server.open);
        let title = |action: &Json| action.get("title").as_str().expect("a title").to_string();
        let after = |action: &Json| (title(action), after_edits(files, action.get("edit")));
        actions.as_arr().iter().map(after).collect()
    }

    fn all_errors(files: &[(String, String)]) -> Vec<String> {
        let server = open_all(files);
        let found = files.iter().flat_map(|(path, _)| errors_in(&server, path));
        found.collect()
    }

    /// Uses the quick fixes that start with one of these words until there are no errors left. Returns
    /// how many it took, or the errors that nothing fixes.
    fn repair(mut files: Files, words: &[&str]) -> Result<usize, Vec<String>> {
        for steps in 0..40 {
            let errors = all_errors(&files);
            if errors.is_empty() {
                return Ok(steps);
            }
            let server = open_all(&files);
            let fixes = files
                .iter()
                .flat_map(|(path, _)| fixes_in(&server, &files, path));
            // The standard library can have the same names, but these programs don't use it.
            let fixes = fixes.filter(|(title, _)| {
                words.iter().any(|w| title.starts_with(w)) && !title.contains("\"std/")
            });
            // A name that is fixed can bring out the next mistake in the same place.
            let left = fixes.map(|(title, after)| {
                let left = all_errors(&after);
                let is_better = left.len() <= errors.len() && left != errors;
                assert!(
                    is_better,
                    "{title}: {left:#?}\nbefore: {errors:#?}\n{files:#?}"
                );
                (left, after)
            });
            match left.min_by_key(|(left, _)| left.len()) {
                Some((_, after)) => files = after,
                None => return Err(errors),
            }
        }
        panic!("this takes too long: {files:#?}");
    }

    /// Takes something out of every program, once for each place, and puts it back with quick fixes.
    /// `places` finds what to take out of a file. Returns how often that worked, and where it didn't.
    fn take_out_and_repair(places: fn(&Doc) -> Vec<Span>, words: &[&str]) -> (usize, Vec<String>) {
        let mut all = programs_in(include_str!("../tests/programs/modules_run.txt"));
        all.extend(programs_in(include_str!(
            "../tests/programs/loops_modules_run.txt"
        )));
        all.extend(programs_in(include_str!(
            "../tests/programs/traits_modules_run.txt"
        )));
        all.extend(programs_in(USED_FROM_AFAR));
        let (next, repaired) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let failed = Mutex::new(Vec::new());
        let work = || {
            while let Some((name, files, _)) = all.get(next.fetch_add(1, Relaxed)) {
                let server = open_all(files);
                for (i, (path, src)) in files.iter().enumerate() {
                    for span in places(&server.docs[&uri(path)]) {
                        let mut files = files.clone();
                        files[i].1.replace_range(span.start..span.end, "");
                        let taken = &src[span.start..span.end];
                        match repair(files, words) {
                            Ok(steps) => _ = repaired.fetch_add(usize::from(steps > 0), Relaxed),
                            Err(errors) => {
                                let failure = format!("{name}: {path} without {taken}: {errors:?}");
                                failed.lock().unwrap().push(failure);
                            }
                        }
                    }
                }
            }
        };
        thread::scope(|scope| (0..4).for_each(|_| _ = scope.spawn(work)));
        (repaired.into_inner(), failed.into_inner().unwrap())
    }

    #[test]
    fn quick_fixes_put_every_import_back() {
        // Nothing says what a name was before `as`, so only the other ones can come back. Without its
        // import, `replace` is the built-in function, so nothing says that the import is missing.
        let imports = |doc: &Doc| {
            let is_built_in = |name: &Ident| BUILTIN_FUNCTIONS.iter().any(|b| b.0 == name.name);
            let is_lost = |import: &Import| match &import.kind {
                ImportKind::Module { alias } => alias.is_some(),
                ImportKind::Names { names, .. } => names
                    .iter()
                    .any(|n| n.alias.is_some() || is_built_in(&n.name)),
            };
            // `repair` leaves out the standard library.
            let is_lost = |import: &Import| is_lost(import) || import.path.name.starts_with("std/");
            let imports = doc.program.imports.iter().filter(|import| !is_lost(import));
            imports.map(|import| import.span).collect()
        };
        let (repaired, failed) = take_out_and_repair(imports, &["Import ", "Change to "]);
        assert!(repaired > 20, "{repaired}");
        assert_eq!(failed, [""; 0]);
    }

    #[test]
    fn quick_fixes_put_every_pub_back() {
        let words = |doc: &Doc| {
            let is_pub = |t: &&Token| t.kind == TokenKind::Pub;
            let places = doc.tokens.iter().filter(is_pub);
            places
                .map(|t| Span::new(t.span.start, t.span.end + 1))
                .collect()
        };
        let (repaired, failed) = take_out_and_repair(words, &["Add `pub` to "]);
        assert!(repaired > 60, "{repaired}");
        assert_eq!(failed, [""; 0]);
    }

    /// The quick fixes for one file of a program, with the text of that file after each one.
    fn fixes(files: &[(&str, &str)], path: &str) -> Vec<(String, String)> {
        let files: Files = files
            .iter()
            .map(|(p, s)| (p.to_string(), s.to_string()))
            .collect();
        let i = files.iter().position(|(p, _)| p == path).expect("the file");
        let found = fixes_in(&open_all(&files), &files, path).into_iter();
        found
            .map(|(title, after)| (title, after[i].1.clone()))
            .collect()
    }

    #[test]
    fn importing_a_missing_name() {
        let http = "pub struct Client { pub a: int }\npub enum Status { Ok }\npub fn ask() -> int { return 1 }\nstruct Hidden {}\n";
        let with = |main: &str| fixes(&[("main.kr", main), ("net/http/a.kr", http)], "main.kr");
        let one = |main: &str, title: &str, want: &str| {
            assert_eq!(
                with(main),
                [(title.to_string(), want.to_string())],
                "{main}"
            );
        };
        let client = "Import `Client` from \"net/http\"";
        let ask = "Import `ask` from \"net/http\"";
        // It goes before the first item and its comment, but after a comment about the file.
        one(
            "fn main() { ask() }\n",
            ask,
            "import ask from \"net/http\"\n\nfn main() { ask() }\n",
        );
        one(
            "// About main.\nfn main() { ask() }\n",
            ask,
            "import ask from \"net/http\"\n\n// About main.\nfn main() { ask() }\n",
        );
        one(
            "// The file.\n\n// About main.\nfn main() { ask() }\n",
            ask,
            "// The file.\n\nimport ask from \"net/http\"\n\n// About main.\nfn main() { ask() }\n",
        );
        one(
            "/* The\n\nfile. */\nfn main() { ask() }\n",
            ask,
            "import ask from \"net/http\"\n\n/* The\n\nfile. */\nfn main() { ask() }\n",
        );
        // It goes after the last import, and into the braces of one from the same module.
        let two = [
            ("main.kr", ""),
            ("net/http/a.kr", http),
            ("b.kr", "pub fn b() {}"),
        ];
        for (before, after) in [
            (
                "import \"b\" // why\n",
                "import \"b\" // why\nimport Client from \"net/http\"\n",
            ),
            (
                "import \"b\"; ",
                "import \"b\"; import Client from \"net/http\"; ",
            ),
            (
                "import \"b\" /* why */\n",
                "import \"b\"; import Client from \"net/http\" /* why */\n",
            ),
            (
                "import \"b\"\nimport ask from \"net/http\"\n",
                "import \"b\"\nimport { ask, Client } from \"net/http\"\n",
            ),
            (
                "import \"b\"\nimport { ask as load, } from \"net/http\"\n",
                "import \"b\"\nimport { ask as load, Client, } from \"net/http\"\n",
            ),
        ] {
            // This isn't formatted, so nothing else changes.
            let code = "fn main() { b.b( ); let c: Client = Client(a: 1); print(c.a) }\n";
            let mut files = two;
            let main = format!("{before}{code}");
            files[0].1 = &main;
            let found = fixes(&files, "main.kr");
            let found = found
                .iter()
                .find(|(title, _)| title == client)
                .expect(client);
            assert_eq!(found.1, format!("{after}{code}"));
        }
        // A module that is already imported, or a name that was imported with `as`.
        let titles = |main: &str| -> Vec<String> {
            let found = with(main).into_iter().map(|(title, _)| title);
            found
                .filter(|t| t.starts_with("Import") || t.starts_with("Change"))
                .collect()
        };
        let main =
            |import: &str, code: &str| format!("import {import}\n\nfn main() {{ {code} }}\n");
        assert_eq!(
            titles(&main("\"net/http\"", "ask()")),
            ["Change to `http.ask`", ask]
        );
        assert_eq!(
            titles(&main("\"net/http\" as web", "ask()")),
            ["Change to `web.ask`", ask]
        );
        assert_eq!(
            titles(&main("\"net/http\" as web", "http.ask()")),
            ["Change to `web`"]
        );
        assert_eq!(
            titles(&main("ask as load from \"net/http\"", "ask()")),
            ["Change to `load`"]
        );
        // Only what can be used there is offered.
        let status = "Import `Status` from \"net/http\"";
        assert_eq!(titles("fn main() { http.ask() }"), ["Import \"net/http\""]);
        assert_eq!(
            titles("fn main() { let s = Status.Ok }"),
            [status, "Import `Status` from \"std/http\""]
        );
        assert_eq!(titles("fn f(a: &[(Client)]) {}\nfn main() {}"), [client]);
        assert_eq!(
            titles("fn f(a: http.Client) {}\nfn main() {}"),
            ["Import \"net/http\""]
        );
        assert_eq!(titles("fn main() { let f = ask }"), [ask]);
        let when = "fn f() { when http.of() { Status.Ok {} } }\nfn main() {}";
        let found =
            titles(&format!("import \"net/http\"\n{when}").replace("http.of()", "http.Status.Ok"));
        assert_eq!(found[..2], ["Change to `http.Status`", status]);
        for nothing in [
            "fn main() { http.nope() }",
            "fn main() { Hidden() }",
            "fn main() { nope() }",
            "fn f(a: ask) {}\nfn main() {}",
            "fn main() { ask.x() }",
            // A variable hides the function, also if it were imported.
            "fn main() { let ask = 1; ask() }",
            "fn f(a: &int) -> &int from ask { return a }\nfn main() {}",
            "import \"net/http\"\nfn main() { http.Status.ask() }",
        ] {
            let found = titles(nothing);
            assert!(
                !found.iter().any(|t| t.contains("mport")),
                "{nothing}: {found:?}"
            );
        }
    }

    /// What is offered has to work, so there is nothing for these.
    #[test]
    fn imports_that_would_not_help() {
        let net = "pub struct Client { pub a: int }\npub fn ask() -> int { return 1 }\n";
        let foo = "pub struct Bar { pub x: int }\npub struct foo { pub x: int }\n";
        let titles = |main: &str| -> Vec<String> {
            let files = [("main.kr", main), ("net/http.kr", net), ("foo.kr", foo)];
            let found = fixes(&files, "main.kr").into_iter().map(|(t, _)| t);
            found
                .filter(|t| t.starts_with("Import") || t.starts_with("Change"))
                .collect()
        };
        for main in [
            // A function isn't a type.
            "fn f(_x: net.ask) {}\nfn main() {}",
            "fn main() { net.ask.new() }",
            "fn main() { when 1 { net.Client {} } }",
            "fn main() { when 1 { Client.Ok {} } }",
            "fn f(_x: Client.Client) {}\nfn main() {}",
            "fn main() { when 1 { Client.Client.Ok {} } }",
            // `foo` already means something here.
            "fn foo() {}\nfn f(_x: foo) {}\nfn main() { foo() }",
            "fn foo() {}\nfn f(_x: foo.Bar) {}\nfn main() { foo() }",
            "import Bar from \"foo\"\nfn foo(_b: Bar) {}\nfn f(_x: foo) {}\nfn main() {}",
            "import ask as foo from \"net\"\nfn f(_x: foo) {}\nfn main() { foo() }",
            // Nothing is called on the function itself.
            "fn main() {\n    ask\n        .foo()\n}",
        ] {
            assert_eq!(titles(main), Vec::<String>::new(), "{main}");
        }
        // This doesn't add a name.
        let main =
            "import \"foo\" as f\nfn foo() {}\nfn g(_x: foo, _y: foo.Bar) {}\nfn main() { foo() }";
        assert_eq!(titles(main), ["Change to `f.foo`", "Change to `f`"]);
        let one = |main: &str, want: &str| {
            let files = [("main.kr", main), ("net/http.kr", net)];
            let found = fixes(&files, "main.kr");
            assert_eq!(found.len(), 1, "{main}: {found:?}");
            assert_eq!(found[0].1, want);
        };
        // This `.` isn't part of the type.
        let main = "fn main() {\n    let _x = 1 as Client\n        .a\n}";
        let import = "import Client from \"net\"\n\n";
        one(main, &format!("{import}{main}"));
        // The `.` is on the next line.
        let main = "fn main() {\n    net\n        // why\n        .ask()\n}";
        one(main, &format!("import \"net\"\n\n{main}"));
        // Signs of a comment that are inside another one.
        let ask = "import ask from \"net\"\n\n";
        let code = "fn main() { print(ask()) }";
        for (above, below) in [
            ("// Note: */ closes a comment\n/* All\n\nof it */\n", ""),
            ("// Paths like /*\n\n", ""),
            ("/* a // b */\n\n", "// c\n"),
            ("/* a /* b */\n\n*/\n  \n", "/* c\n\n*/\n"),
            ("\u{FEFF}\r\n", "// c\r\n"),
        ] {
            let want = match above.starts_with("// Note") {
                true => format!("{ask}{above}{code}"),
                false => format!("{above}{ask}{below}{code}"),
            };
            one(&format!("{above}{below}{code}"), &want);
        }
    }

    #[test]
    fn importing_from_the_right_module() {
        let ask = "pub fn ask() -> int { return 1 }";
        let titles = |files: &[(&str, &str)], path: &str| -> Vec<String> {
            fixes(files, path)
                .into_iter()
                .map(|(title, _)| title)
                .collect()
        };
        // Two modules have it, and neither is better.
        let main = ("main.kr", "fn main() { ask() }");
        let files = [main, ("b.kr", ask), ("a/a.kr", ask), ("a/my-lib/c.kr", ask)];
        let want = ["Import `ask` from \"a\"", "Import `ask` from \"b\""];
        assert_eq!(titles(&files, "main.kr"), want);
        let server = opened(&files);
        let preferred = |server: &Server| -> Vec<Option<bool>> {
            let doc = &server.docs[URI];
            let actions = doc.code_actions(&doc.range(Span::new(0, 20)), &Json::Null, &server.open);
            let actions = actions.as_arr().iter();
            actions.map(|a| a.get("isPreferred").as_bool()).collect()
        };
        assert_eq!(preferred(&server), [Some(false); 2]);
        assert_eq!(preferred(&opened(&files[..2])), [Some(true)]);
        // `b` needs `a`, so `a` can't import it. `main` is never offered.
        let files = [
            ("main.kr", "pub fn go() {}\npub fn ask() {}\nfn main() {}"),
            ("a.kr", "pub fn x() { ask(); go() }"),
            ("b.kr", "import \"a\"\npub fn ask() { a.x() }"),
            ("c.kr", "import \"b\"\npub fn ask() { b.ask() }"),
            ("d.kr", ask),
        ];
        assert_eq!(titles(&files, "a.kr"), ["Import `ask` from \"d\""]);
        // Another file of the same module doesn't need an import.
        let files = [
            main,
            ("a/a.kr", ask),
            ("a/b.kr", "fn f() -> int { return ask() }"),
        ];
        assert!(
            !titles(&files, "a/b.kr")
                .iter()
                .any(|t| t.starts_with("Import"))
        );
        // A file that isn't saved has no program around it.
        let doc = Doc::new("untitled:1", "fn main() { ask() }".to_string());
        let all = doc.range(Span::new(0, 19));
        assert_eq!(
            doc.code_actions(&all, &Json::Null, &OpenFiles::default())
                .as_arr()
                .len(),
            0
        );
    }

    /// The compiler calls it `net/http.Client`, and the file can use any other name.
    #[test]
    fn making_something_public_by_any_name() {
        let net = "pub struct Client {\n    pub url: int\n    token: int\n\n    pub fn new() -> Client { return Client(url: 1, token: 2) }\n\n    fn secret(&self) -> int { return self.token }\n}\n\npub struct Box[T] {\n    pub v: T\n    T: int\n\n    pub fn of(v: T) -> Box[T] { return Box(v: v, T: 1) }\n}\n";
        let generic = "pub fn field[X](x: &X) -> int { return x.token }\npub fn call[X](x: &X) -> int { return x.secret() }\npub fn made[X]() -> X { return X(url: 1, token: 2) }\npub fn same[X](x: &X) -> int { return x.T }\n";
        let other =
            "import Client from \"net/http\"\npub fn client() -> Client { return Client.new() }\n";
        let repaired = |main: String, title: &str| {
            let files = [
                ("main.kr", main.as_str()),
                ("net/http/a.kr", net),
                ("lib.kr", generic),
                ("other.kr", other),
            ];
            let files = files.map(|(path, src)| (path.to_string(), src.to_string()));
            let found = fixes_in(&open_all(&files), &files, "main.kr").into_iter();
            let found: Vec<_> = found.filter(|(t, _)| t.starts_with("Add `pub`")).collect();
            assert_eq!(found.len(), 1, "{main}");
            assert_eq!(found[0].0, format!("Add `pub` to {title} in net/http/a.kr"));
            assert_eq!(all_errors(&found[0].1), Vec::<String>::new(), "{main}");
        };
        for (import, before) in [
            ("import \"net/http\"", "http."),
            ("import \"net/http\" as n", "n."),
            ("import { Client, Box } from \"net/http\"", ""),
            (
                "import { Client as OtherClient, Box as OtherBox } from \"net/http\"",
                "Other",
            ),
        ] {
            for (code, title) in [
                ("print(field(&@Client.new()))", "`token`"),
                ("print(call(&@Client.new()))", "`secret`"),
                ("let c = made[@Client]()\n    print(c.url)", "`token`"),
                ("print(same(&@Box.of(1)))", "`T`"),
                ("print(@Client(url: 1, token: 2).url)", "`token`"),
                ("print((@Client)(url: 1, token: 2).url)", "`token`"),
                ("print(@Box[int](v: 1, T: 2).v)", "`T`"),
                ("print(@Client.new().token)", "`token`"),
                ("print(@Box.of([1]).T)", "`T`"),
            ] {
                let code = code.replace('@', before);
                let main = format!("{import}\nfn main() {{\n    {code}\n}}\n");
                repaired(format!("{main}\n{generic}"), title);
                let from_lib = "import { field, call, made, same } from \"lib\"";
                repaired(format!("{from_lib}\n{main}"), title);
            }
        }
        // This `net` is another module, and nothing here imports `net/http`.
        let main = "import \"other\" as http\nimport \"lib\"\nfn main() { print(lib.field(&http.client())) }";
        repaired(main.to_string(), "`token`");
    }

    #[test]
    fn making_something_public() {
        let net = "pub struct Client {\n    pub url: int\n    token: int\n    tries: int\n\n    pub fn new() -> Client { return Client(url: 1, token: 2, tries: 3) }\n\n    fn secret(&self) -> int { return self.token + self.tries }\n}\n\nstruct Hidden { x: int }\n\n// Counts.\nfn inner() -> int { return Hidden(x: 1).x }\n";
        let files = |main: &str| -> Files {
            let files = [("main.kr", main), ("net/a.kr", net)];
            files
                .map(|(path, src)| (path.to_string(), src.to_string()))
                .to_vec()
        };
        for (main, title, before, after) in [
            (
                "print(net.inner())",
                "`inner` in net/a.kr",
                "\nfn inner",
                "\npub fn inner",
            ),
            (
                "let h: net.Hidden = 1",
                "`Hidden` in net/a.kr",
                "\nstruct Hidden",
                "\npub struct Hidden",
            ),
            (
                "print(net.Client.new().token)",
                "`token` in net/a.kr",
                "    token: int",
                "    pub token: int",
            ),
            (
                "print(net.Client.new().secret())",
                "`secret` in net/a.kr",
                "    fn secret",
                "    pub fn secret",
            ),
            (
                "let c = net.Client(url: 1, token: 2, tries: 3)",
                "`token` and `tries` in net/a.kr",
                "    token: int\n    tries: int",
                "    pub token: int\n    pub tries: int",
            ),
        ] {
            let files = files(&format!("import \"net\"\n\nfn main() {{ {main} }}\n"));
            let found = fixes_in(&open_all(&files), &files, "main.kr").into_iter();
            let found: Vec<_> = found.filter(|(t, _)| t.starts_with("Add `pub`")).collect();
            let want = net.replacen(before, after, 1);
            assert_eq!(found.len(), 1, "{main}");
            assert_eq!(found[0].0, format!("Add `pub` to {title}"));
            assert_eq!(
                found[0].1,
                [files[0].clone(), ("net/a.kr".to_string(), want)],
                "{main}"
            );
        }
        // In an import, and for a type that something public shows.
        let one = |main: &str, title: &str| {
            let files = files(main);
            let found = fixes_in(&open_all(&files), &files, "main.kr");
            let found = found.into_iter().find(|(t, _)| t.starts_with("Add `pub`"));
            let (found, after) = found.expect(main);
            assert_eq!(found, format!("Add `pub` to {title}"), "{main}");
            after
        };
        one(
            "import inner from \"net\"\nfn main() { inner() }",
            "`inner` in net/a.kr",
        );
        one(
            "import inner as other from \"net\"\nfn main() { other() }",
            "`inner` in net/a.kr",
        );
        one(
            "import \"net\" as n\nfn main() { n.Client(url: 1) }",
            "`token` and `tries` in net/a.kr",
        );
        let after = one(
            "struct Own {}\npub fn f(a: &[(Own)]) {}\nfn main() {}",
            "`Own`",
        );
        assert_eq!(
            after[0].1,
            "pub struct Own {}\npub fn f(a: &[(Own)]) {}\nfn main() {}"
        );
        // Generic code of another module needs it, and the mistake is shown where it is used.
        let files = [
            (
                "main.kr",
                "import \"lib\"\nstruct User { name: int }\nfn main() { print(lib.name_of(&User(name: 1))) }",
            ),
            (
                "lib.kr",
                "pub fn name_of[T](x: &T) -> int { return x.name }",
            ),
        ];
        let found = fixes(&files, "main.kr");
        let want = files[0].1.replace("{ name: int", "{ pub name: int");
        assert_eq!(found, [("Add `pub` to `name`".to_string(), want)]);
    }

    /// The results of a search, as `name (kind) container path:line`.
    fn symbols_in(server: &mut Server, query: &str) -> Vec<String> {
        let params = Json::obj([("query", query.into())]);
        let ask = Json::obj([
            ("id", 1.into()),
            ("method", "workspace/symbol".into()),
            ("params", params),
        ]);
        let reply = server.handle(&ask);
        let shown = |s: &Json| {
            let place = s.get("location");
            let path = place
                .get("uri")
                .as_str()?
                .trim_start_matches(&uri(""))
                .to_string();
            let line = place.get("range").get("start").get("line").as_usize()? + 1;
            let (name, kind) = (s.get("name").as_str()?, s.get("kind").as_usize()?);
            let container = s.get("containerName").as_str()?;
            Some(format!("{name} ({kind}) {container} {path}:{line}"))
        };
        let found = reply[0].get("result").as_arr().iter();
        found.map(|s| shown(s).expect("a symbol")).collect()
    }

    #[test]
    fn searching_for_a_name() {
        // Files that no open file imports are found too.
        let mut files = PROGRAM.to_vec();
        files.push((
            "tools/extra.kr",
            "pub fn client_count() -> int { return 1 }",
        ));
        let server = &mut opened(&files);
        let want = [
            "Client (23) web web.kr:2",
            "client_count (12) tools tools/extra.kr:1",
        ];
        assert_eq!(symbols_in(server, "client"), want);
        assert_eq!(symbols_in(server, "Client"), want);
        assert_eq!(
            symbols_in(server, "clcnt"),
            ["client_count (12) tools tools/extra.kr:1"]
        );
        assert_eq!(
            symbols_in(server, "secret"),
            ["secret (6) web.Client web.kr:11"]
        );
        assert_eq!(
            symbols_in(server, "bad"),
            ["Bad (22) net/http.Status net/http/status.kr:1"]
        );
        assert_eq!(
            symbols_in(server, "count")[0],
            "count (8) web.Headers web.kr:15"
        );
        assert_eq!(symbols_in(server, "nothing_like_it"), [""; 0]);
        // An empty search gives everything, with the members of types last.
        let all = symbols_in(server, "");
        let is_member = |s: &String| ["(6)", "(8)", "(22)"].iter().any(|kind| s.contains(kind));
        assert!(
            all.len() > 20 && all.is_sorted_by_key(is_member),
            "{all:#?}"
        );
        // What is typed counts, also with a mistake in it, and what is closed again doesn't.
        tell(
            server,
            "didChange",
            "web.kr",
            "pub fn brand_new() {}\nfn wrong(",
        );
        assert_eq!(symbols_in(server, "brand"), ["brand_new (12) web web.kr:1"]);
        assert_eq!(symbols_in(server, "secret"), [""; 0]);
        for (path, _) in &files {
            tell(server, "didClose", path, "");
        }
        assert_eq!(symbols_in(server, "brand"), [""; 0]);
    }

    #[test]
    fn searching_gives_the_best_names_first() {
        let names = ["get", "Get", "getter", "target", "g_e_t", "other"];
        let found = names.map(|name| distance(name, "get"));
        assert_eq!(found, [Some(0), Some(1), Some(2), Some(3), Some(4), None]);
        let many: String = (0..500).map(|i| format!("fn name{i}() {{}}\n")).collect();
        let server = &mut opened(&[("main.kr", &many)]);
        assert_eq!(symbols_in(server, "name").len(), MAX_SYMBOLS);
        assert_eq!(
            symbols_in(server, "name499"),
            ["name499 (12) main main.kr:500"]
        );
    }

    #[test]
    fn a_broken_file_is_named_where_it_is_imported() {
        let mut files = PROGRAM;
        files[3].1 = "pub enum Status { Ok }\nfn made(";
        let server = opened(&files);
        let message = "this can't be checked until `net/http/status.kr` is fixed";
        assert_eq!(
            errors_in(&server, "main.kr"),
            [format!("main.kr:1:8 {message}")]
        );
        // It is part of the same module, so there is no import.
        assert_eq!(
            errors_in(&server, "net/http/get.kr"),
            [format!("net/http/get.kr:1:1 {message}")]
        );
        assert_eq!(errors_in(&server, "web.kr"), [""; 0]);
        // A wrong import in another file is only shown there.
        files[3].1 = PROGRAM[3].1;
        files[1].1 = format!("import \"nope\"\n{}", PROGRAM[1].1).leak();
        let server = opened(&files);
        assert_eq!(errors_in(&server, "main.kr"), [""; 0]);
        assert_eq!(
            errors_in(&server, "web.kr"),
            ["web.kr:1:8 cannot find module \"nope\""]
        );
    }

    #[test]
    fn a_file_that_is_not_saved() {
        let problems = |src: &str| -> Vec<String> {
            let uri = "untitled:Untitled-1";
            let document = Json::obj([("uri", uri.into()), ("text", src.into())]);
            let params = Json::obj([("textDocument", document)]);
            let sent = Server::default().handle(&notification("textDocument/didOpen", params));
            assert_eq!(sent.len(), 1);
            let found = sent[0].get("params").get("diagnostics").as_arr().iter();
            let message = |d: &Json| d.get("message").as_str().map(String::from);
            found.filter_map(message).collect()
        };
        // Everything that is imported is unknown, so nothing else is said.
        let with_import =
            "import \"a\"\nimport { B } from \"b\"\nfn main() { let x: int = a.f(B(1), nope) }";
        let want = "this file has to be saved before its imports can be found";
        assert_eq!(problems(with_import), [want]);
        assert_eq!(
            problems("fn main() { nope() }"),
            ["cannot find function `nope`"]
        );
        assert_eq!(
            problems("import \"a\"\nfn main("),
            ["unclosed `(`\nexpected `)` before end of file"]
        );
    }

    #[test]
    fn addresses_of_files() {
        for (uri, path) in [
            ("file:///a/main.kr", "/a/main.kr"),
            ("file://localhost/a/main.kr", "/a/main.kr"),
            ("file:///my%20app/%C3%A9.kr", "/my app/é.kr"),
        ] {
            assert_eq!(path_of(uri), Some(PathBuf::from(path)), "{uri}");
        }
        for uri in [
            "untitled:Untitled-1",
            "file:///a%2",
            "file:///a%zz",
            "file://server/a",
            "file:///%ff",
        ] {
            assert_eq!(path_of(uri), None, "{uri}");
        }
        let path = Path::new("/my app/é #1%.kr");
        assert_eq!(uri_of(path), "file:///my%20app/%C3%A9%20%231%25.kr");
        assert_eq!(path_of(&uri_of(path)).as_deref(), Some(path));
    }

    /// The editor files are written by hand, so this finds words they are missing.
    #[test]
    fn editor_files_know_the_language() {
        let vscode = include_str!("../editors/vscode/syntaxes/kraken.tmLanguage.json");
        let nvim = include_str!("../editors/nvim/syntax/kraken.vim");
        let has = |file: &str, word: &str| file.split(|c| !is_word(c)).any(|w| w == word);
        // `\\bfrom` is `bfrom` when it is split into words, so take the escapes out first.
        let vscode_words = vscode.replace("\\\\b", " ");
        let nvim_words = nvim.replace("\\<", " ");
        for word in KEYWORDS
            .iter()
            .chain(&PRIMITIVES)
            .chain(&["void", "from", "self", "auto", "extern", "union"])
            .chain(&DECLARES)
        {
            assert!(has(&vscode_words, word), "VS Code: {word}");
            assert!(has(&nvim_words, word), "Neovim: {word}");
        }
        for (name, ..) in BUILTIN_FUNCTIONS {
            assert!(has(&vscode_words, name), "VS Code: {name}");
        }
        // Zed has a grammar, the parser made from it, and the colours for what it finds.
        let grammar = include_str!("../editors/zed/tree-sitter-kraken/grammar.js");
        let parser = include_str!("../editors/zed/tree-sitter-kraken/src/parser.c");
        let colours = include_str!("../editors/zed/languages/kraken/highlights.scm");
        // How formatted text and text over several lines start.
        assert!(vscode.contains(r#"\\bf\""#) && nvim.contains(r#"start=/\<f"/"#));
        assert!(vscode.contains(r#"\\bf\"\"\""#) && nvim.contains(r#"start=/\<f"""/"#));
        let words = KEYWORDS.iter().chain(&["from", "self", "auto", "extern", "union"]);
        for word in words.chain(&DECLARES) {
            let quoted = format!("\"{word}\"");
            assert!(grammar.contains(&quoted), "Zed's grammar: {word}");
            assert!(parser.contains(&quoted), "Zed's parser: {word}");
        }
        assert!(grammar.contains(r#"'f"""'"#) && parser.contains(r#""f\"\"\"""#));
        assert!(grammar.contains(r#"'f"'"#) && has(colours, "format_value"));
        for word in KEYWORDS
            .iter()
            .chain(&PRIMITIVES)
            .chain(&["void", "self", "auto"])
            .chain(&DECLARES)
        {
            let boolean = matches!(*word, "true" | "false");
            let word = if boolean { "boolean" } else { word };
            assert!(has(colours, word), "Zed's colours: {word}");
        }
        assert!(Json::parse(vscode).is_ok());
        // Agentman has its own copy of the VS Code file. Only the name is different.
        let patch = include_str!("../editors/agentman.patch");
        let copy = patch
            .lines()
            .skip_while(|l| *l != "+const kraken = {")
            .skip(1);
        let copy = copy.map(|l| l.strip_prefix('+').unwrap_or(l));
        let copy = copy.take_while(|l| !l.starts_with('}')).collect::<Vec<_>>();
        let original: Vec<&str> = vscode.trim_end().lines().skip(1).collect();
        let copy = copy
            .join("\n")
            .replace("\"name\": \"kraken\"", "\"name\": \"Kraken\"");
        assert_eq!(copy, original[..original.len() - 1].join("\n"));
    }

    const GENERIC: &str = "\
// Things on top of each other.
struct Stack[T] {
    items: [T]

    fn new() -> Stack[T] { return Stack[T](items: []) }

    fn push(&mut self from item, item: T) { self.items.push(item) }

    fn map[U](&self, to: U) -> Stack[U] { return Stack(items: [to]) }
}

enum Tree[K, V] { Empty, Leaf(key: K, value: V) }

struct Pair[A, B] {
    a: A
    b: B

    fn make[C](x: A, y: B, _c: C) -> Pair[A, B] { return Pair(a: x, b: y) }

    fn flip(&self) -> Pair[B, A] { return Pair.make(self.b.copy(), self.a.copy(), 1) }

    fn again(&self) -> Pair[B, A] { return self.flip() }
}

fn first[T](xs: &[T]) -> &T? { return xs.get(0) }
";

    fn generic(body: &str) -> String {
        format!("{GENERIC}\nfn main(s: &mut Stack[int], names: [str]) {{\n    {body}\n}}\n")
    }

    #[test]
    fn hover_on_generics() {
        let shown = |body: &str| hover(&generic(body));
        assert!(shown("St|ack[int].new()").contains("struct Stack[T]\n```\n\nThings on top"));
        assert!(shown("s.pu|sh(1)").contains("fn Stack[T].push(&mut self from item, item: T)"));
        assert!(shown("s.pu|sh(1)").ends_with("`T` is `int`."));
        assert!(shown("s.ma|p(true)").contains("fn Stack[T].map[U](&self, to: U) -> Stack[U]"));
        assert!(shown("s.ma|p(true)").ends_with("`T` is `int`, `U` is `bool`."));
        assert!(shown("fir|st(&names)").ends_with("`T` is `str`."));
        assert!(shown("let |a = first(&names)").contains("let a: &str?"));
        assert!(shown("let |a = s.map[[&str]]([])").contains("let a: Stack[[&str]]"));
        assert!(shown("let |a = Tree.Leaf(1, \"x\")").contains("let a: Tree[int, &str]"));
        assert!(shown("let |a = Tree[int, bool].Empty").contains("let a: Tree[int, bool]"));
        assert!(shown("Tree.Le|af(1, 2)").contains("Tree[K, V].Leaf(key: K, value: V)"));
        // The expected type decides before a literal does, and a guess is never shown as a fact.
        let more = "fn id[T](x: T) -> T { return x }\nfn wrap[T](v: T?) -> [T?] { return [v] }\n";
        for (body, want) in [
            ("let a = i|d(1)", "`T` is `int`."),
            ("let a: i32 = i|d(1)", "`T` is `i32`."),
            ("let a: u8 = id(i|d(1))", "`T` is `u8`."),
            (
                "let k: int? = 5\n    let a: [int??] = wr|ap(k)",
                "`T` is `int?`.",
            ),
            ("let a: Stack[str] = Stack.ne|w()", "`T` is `str`."),
        ] {
            let found = hover(&format!("{}{more}", generic(body)));
            assert!(found.ends_with(want), "{body}: {found}");
        }
        let default = "fn read[T = [int]](n: T?) -> T { return n else read(none) }\nfn main() {\n    BODY\n}\n";
        let shown = |body: &str| hover(&default.replace("BODY", body));
        assert!(shown("let |a = read(none)").contains("let a: [int]"));
        assert!(shown("let a = re|ad(none)").contains("fn read[T = [int]](n: T?) -> T"));
        assert!(shown("let a: str = re|ad(none)").ends_with("`T` is `str`."));
        // Inside the type itself, "`A` is `A`" says nothing, but "`A` is `B`" does.
        let again = hover(&GENERIC.replace("self.flip()", "self.fl|ip()"));
        assert!(again.ends_with("-> Pair[B, A]\n```"), "{again}");
        let make = hover(&GENERIC.replace("Pair.make(", "Pair.ma|ke("));
        assert!(
            make.ends_with("`A` is `B`, `B` is `A`, `C` is `int`."),
            "{make}"
        );
        let on_t = GENERIC.replace("items: [T]", "items: [|T]");
        assert!(hover(&on_t).contains("A type parameter of `Stack`."));
    }

    #[test]
    fn completion_with_generics() {
        let shown = |body: &str| labels(&generic(body));
        assert_eq!(shown("Stack[int].|"), ["new"]);
        assert_eq!(shown("Tree[int, str].|"), ["Empty", "Leaf"]);
        assert_eq!(shown("s.|"), ["items", "push", "map", "string"]);
        assert_eq!(
            shown("s.map[bool](true).|"),
            ["items", "push", "map", "copy", "string"]
        );
        let inside = GENERIC.replace("self.items.push(item)", "|");
        assert!(labels(&inside).contains(&"T".to_string()));
        assert!(!labels(&inside).contains(&"U".to_string()));
        assert!(!shown("|").contains(&"T".to_string()));
        for unfinished in [
            "fn f[T](x: |",
            "fn f[T](x: T) -> |",
            "struct S[T] {\n    a: |\n}",
            "struct S[T] {\n    a: int\n\n    fn f[U](&self, u: |\n}",
        ] {
            assert!(
                labels(unfinished).contains(&"T".to_string()),
                "{unfinished}"
            );
        }
        // Each name once, and not while it is being declared.
        for (src, times) in [
            ("fn f[T](x: T) {\n    let T = 1\n    |\n}", 1),
            ("fn f[T, T](x: |", 1),
            ("struct S[T] {\n    fn f[T](x: |", 1),
            ("fn f[T, |", 0),
            ("fn f[T, |]() {}", 0),
            ("struct S[T, |", 0),
            ("struct S[T] {\n    a: T\n\n    fn f[U, |", 1),
        ] {
            let found = labels(src).iter().filter(|l| *l == "T").count();
            assert_eq!(found, times, "{src}");
        }
        let after = "fn f[T](x: T) {}\n\nfn g(x: |";
        assert!(!labels(after).contains(&"T".to_string()));
    }

    #[test]
    fn signature_help_with_generics() {
        let label = |src: &str| {
            let result = ask(src, "signatureHelp", Vec::new()).get("result").clone();
            let first = result.get("signatures").as_arr().first().cloned();
            let label = first.and_then(|s| s.get("label").as_str().map(String::from));
            label.unwrap_or_default()
        };
        let help = |body: &str| label(&generic(body));
        assert_eq!(help("s.push(|)"), "push(item: int)");
        assert_eq!(help("s.push(|"), "push(item: int)");
        assert_eq!(help("first(|)"), "first[T](xs: &[T]) -> &T?");
        assert_eq!(help("first[&str](|)"), "first(xs: &[&str]) -> &&str?");
        assert_eq!(
            help("s.map[[str: int]](|)"),
            "map(to: [str: int]) -> Stack[[str: int]]"
        );
        assert_eq!(help("s.map(|)"), "map[U](to: U) -> Stack[U]");
        assert_eq!(help("Stack[bool](|)"), "Stack(items: [bool])");
        assert_eq!(
            help("Tree[int, str].Leaf(1, |)"),
            "Leaf(key: int, value: str)"
        );
        assert_eq!(help("[|]"), "");
        // Calls that aren't finished yet, also in formatted text that isn't.
        for (body, want) in [
            ("first[&str](|", "first(xs: &[&str]) -> &&str?"),
            ("print(first[&str](|", "first(xs: &[&str]) -> &&str?"),
            (
                "let a = first[[int; 4]](|",
                "first(xs: &[[int; 4]]) -> &[int; 4]?",
            ),
            ("first[/* c */ &str](|", "first(xs: &[&str]) -> &&str?"),
            ("Stack[bool](|", "Stack(items: [bool])"),
            ("Stack[Stack[int]](|", "Stack(items: [Stack[int]])"),
            ("Stack[int].new(|", "new() -> Stack[int]"),
            ("s.map[bool](|", "map(to: bool) -> Stack[bool]"),
            (
                "s.map[[str: int]](|",
                "map(to: [str: int]) -> Stack[[str: int]]",
            ),
            ("Tree[int, str].Leaf(1, |", "Leaf(key: int, value: str)"),
            ("Pair[int, &str](b: |)", "Pair(a: int, b: &str)"),
            (
                "Pair[int, str].make[bool](1, |",
                "make(x: int, y: str, _c: bool) -> Pair[int, str]",
            ),
            (
                "Pair.make[bool](|",
                "make(x: A, y: B, _c: bool) -> Pair[A, B]",
            ),
            // Nothing in the brackets yet.
            ("first[](|", "first[T](xs: &[T]) -> &T?"),
        ] {
            assert_eq!(help(body), want, "{body}");
            let body = body.trim_start_matches("let a = ");
            for start in ["", "let t = f\"{", "print(f\"hi {1} {", "let t = f\"{f\"{"] {
                let body = format!("{start}{body}");
                assert_eq!(help(&body), want, "{body}");
                // The end of the file can be missing too.
                let src = generic(&body);
                let end = src.find(&body).expect("the body") + body.len();
                assert_eq!(label(&src[..end]), want, "{body}");
            }
        }
    }

    /// Function values in a variable, a field, a list, an optional and a result.
    const HANDLERS: &str = "\
struct Request { path: str }

struct Route {
    path: str
    handler: fn(req: &Request, int) -> Request
    all: [fn(&str) -> str]
    maybe: (fn(int) -> int)?

    fn size(&self) -> usize { return self.path.len() }
}

fn double(n: int) -> int { return n * 2 }

fn choose(up: bool) -> fn(int) -> int { return double }

fn pick(names: &[str], key: &str) -> &str from names { return &names[0] }

";

    #[test]
    fn signature_help_for_function_values() {
        for (call, want, active) in [
            ("f(|", "f(int, &str) -> bool fails str", 0),
            ("f(1, |", "f(int, &str) -> bool fails str", 1),
            (
                "r.handler(&q, |",
                "handler(req: &Request, int) -> Request",
                1,
            ),
            ("r.all[0](|", "fn(&str) -> str", 0),
            ("rs[1].all[0](|", "fn(&str) -> str", 0),
            ("choose(true)(|", "fn(int) -> int", 0),
            ("choose(|", "choose(up: bool) -> fn(int) -> int", 0),
            ("(r.maybe else double)(|", "fn(int) -> int", 0),
            ("p(|", "p(names: &[str], key: &str) -> &str from names", 0),
            // This variable has the name of a function.
            ("double(|", "double(char)", 0),
            ("r.size(|", "size() -> usize", 0),
        ] {
            for start in ["", "print(1, ", "let t = f\"{", "if "] {
                for close in ["", ")"] {
                    let src = format!(
                        "{HANDLERS}fn main(r: &Route, rs: &[Route], q: Request, f: fn(int, &str) -> bool fails str, double: fn(char)) {{\n    let p = pick\n    {start}{call}{close}\n}}\n"
                    );
                    let result = ask(&src, "signatureHelp", Vec::new()).get("result").clone();
                    let first = result.get("signatures").as_arr().first().cloned();
                    let label = first.and_then(|s| s.get("label").as_str().map(String::from));
                    let got = (label, result.get("activeParameter").as_usize());
                    let want = (Some(want.to_string()), Some(active));
                    assert_eq!(got, want, "{start}{call}{close}");
                }
            }
        }
        for nothing in [
            "fn double(|",
            "fn g(|",
            "r.path(|",
            "r.maybe(|",
            "5(|",
            "r(|",
        ] {
            let src = format!("{HANDLERS}fn main(r: &Route) {{\n    {nothing}\n}}\n");
            let result = ask(&src, "signatureHelp", Vec::new()).get("result").clone();
            assert!(result.is_null(), "{nothing}");
        }
    }

    #[test]
    fn hover_and_completion_with_function_values() {
        let main = |body: &str| {
            format!(
                "{HANDLERS}fn main(r: &Route, q: &Request, f: fn(&str) -> str) {{\n    {body}\n}}\n"
            )
        };
        for (body, want) in [
            ("print(f|(\"a\"))", "f: fn(&str) -> str"),
            (
                "r.hand|ler(q, 1)",
                "handler: fn(req: &Request, int) -> Request",
            ),
            ("r.ma|ybe", "maybe: (fn(int) -> int)?"),
            ("let g| = double", "let g: fn(int) -> int"),
            (
                "let g| = pick",
                "let g: fn(names: &[str], key: &str) -> &str from names",
            ),
            ("let g| = Route.size", "let g: fn(&Route) -> usize"),
            ("let g = dou|ble", "fn double(n: int) -> int"),
            ("let g| = r.handler(q, 1).path", "let g: str"),
            ("let g| = |x: int| x + 1", "let g: fn(int) -> int"),
            (
                "let g| = |x: int| { return f\"{x}\" }",
                "let g: fn(int) -> str",
            ),
            (
                "let g| = |s: &str, n: int| { print(s, n) }",
                "let g: fn(&str, int)",
            ),
            ("let g| = || 1.5", "let g: fn() -> float"),
            (
                "let g| = |x: int| { if x > 1 { return 1 }\n x }",
                "let g: fn(int) -> int",
            ),
            (
                "let g| = |x: int| { if x > 1 { fail true }\n x }",
                "let g: fn(int) -> int fails bool",
            ),
        ] {
            let text = hover(&main(body));
            assert!(text.contains(&format!("\n{want}\n")), "{body}: {text}");
        }
        for (body, want) in [
            ("r.handler(q, 1).|", "path"),
            ("let g = r.all[0](\"a\").|", "trim"),
            ("if f(\"a\").|", "trim"),
            ("if f\"{f(\"a\")}\".|", "trim"),
            ("r.|", "handler"),
        ] {
            let found = labels(&main(body));
            assert!(found.contains(&want.to_string()), "{body}: {found:?}");
        }
    }

    /// What a call gives to a closure, and what the closure gives and fails with.
    #[test]
    fn hover_and_completion_in_closures() {
        let main = |body: &str| {
            format!(
                "struct User {{ name: str, age: int }}\n\nstruct Button {{ pressed: fn(&User) -> int }}\n\n\
                 fn each[T, R, E](items: &[T], f: &fn(&T) -> R fails E) -> [R] fails E from f {{\n    \
                 let mut all: [R] = []\n    for item in items {{ all.push(try f(item)) }}\n    return all\n}}\n\n\
                 fn ready(first: fn(int, &User), last: fn(int, &User)) {{ print(\"ready\") }}\n\n\
                 fn main() {{\n    let users = [User(name: \"Ada\", age: 36)]\n    {body}\n}}\n"
            )
        };
        for (body, want) in [
            ("let ages = each(&users, |u‸| u.age)", "u: &User"),
            ("let ages‸ = each(&users, |u| u.age)", "let ages: [int]"),
            (
                "let ages‸ = each(&users, |u| {\n if u.age > 9 { fail \"old\" }\n return u.age\n}) else { return }",
                "let ages: [int]",
            ),
            ("let b = Button(pressed: |u‸| u.age)", "u: &User"),
            ("let f: fn(&User) -> int = |u‸| u.age", "u: &User"),
            (
                "ready(|n, _u| print(n), |_n, u‸| print(u.name))",
                "u: &User",
            ),
            (
                "let next = each(&each(&users, |u| u.age), |a‸| a + 1)",
                "a: &int",
            ),
        ] {
            let text = hover(&main(body));
            assert!(text.contains(&format!("\n{want}\n")), "{body}: {text}");
        }
        for body in [
            "let ages = each(&users, |u| u.‸)",
            "let ages = each(&users, |u| {\n    u.‸\n})",
            "let b = Button(pressed: |u| u.‸)",
            "let f: fn(&User) -> int = |u| u.‸",
        ] {
            let found = labels(&main(body));
            assert!(
                ["name", "age"]
                    .iter()
                    .all(|want| found.iter().any(|l| l == want)),
                "{body}: {found:?}"
            );
        }
    }

    #[test]
    fn signature_help_in_unfinished_formatted_text() {
        let add = "add(a: int, b: int) -> int";
        for (call, want, active) in [
            ("add(|", add, 0),
            ("add(1, |", add, 1),
            ("add(b: |", add, 1),
            ("add(add(1, 2), |", add, 1),
            ("add([1, 2][0], |", add, 1),
            ("add({ 1 }, |", add, 1),
            ("add(1, 2) + add(|", add, 0),
            ("[add(1, |", add, 1),
            ("u.greet(|", "greet(prefix: &str) -> str", 0),
            ("read_file(|", "read_file(path: &str) -> str fails &str", 0),
        ] {
            for start in [
                "let s = f\"{",
                "print(1, f\"hi {",
                "let s = f\"{f\"{",
                "add(f\"{",
            ] {
                // The cursor is at the end of the line, or at the end of the file.
                for end in ["\n    let t = 1\n}\n", "\n}\n", "\n", ""] {
                    let src = format!(
                        "struct User {{\n    name: str\n\n    fn greet(&self, prefix: &str) -> str {{ return f\"{{prefix}}\" }}\n}}\n\nfn add(a: int, b: int) -> int {{ return a + b }}\n\nfn main(u: &User) {{\n    {start}{call}{end}"
                    );
                    let result = ask(&src, "signatureHelp", Vec::new()).get("result").clone();
                    let first = result.get("signatures").as_arr().first().cloned();
                    let label = first.and_then(|s| s.get("label").as_str().map(String::from));
                    let got = (label, result.get("activeParameter").as_usize());
                    assert_eq!(got, (Some(want.to_string()), Some(active)), "{src}");
                }
            }
        }
        // In the text itself, the call around it counts.
        let outer = |text: &str| {
            let src = format!("fn add(a: int, b: int) {{}}\nfn main() {{\n    {text}\n}}\n");
            let result = ask(&src, "signatureHelp", Vec::new()).get("result").clone();
            result.get("activeParameter").as_usize()
        };
        assert_eq!(outer("add(1, f\"{add(1, 2)} |"), Some(1));
        assert_eq!(outer("add(f\"{1}, |"), Some(0));
        assert_eq!(outer("let s = f\"{add(1, 2)}|"), None);
    }

    #[test]
    fn renaming_type_parameters() {
        let rename = |from: &str, new: &str| {
            let src = GENERIC.replacen(from, &from.replace('T', "|T"), 1);
            let reply = ask(&src, "rename", vec![("newName", new.into())]);
            match reply.get("error").get("message").as_str() {
                Some(error) => error.to_string(),
                None => edited(&src, reply.get("result").get("changes").get(URI)),
            }
        };
        let new = rename("items: [T]", "Item");
        assert!(new.contains("struct Stack[Item] {\n    items: [Item]"));
        assert!(new.contains("fn new() -> Stack[Item] { return Stack[Item](items: []) }"));
        assert!(new.contains("item: Item)"));
        // The `T` of another function is a different one.
        assert!(new.contains("fn first[T](xs: &[T]) -> &T?"));
        let taken = |name: &str| format!("`{name}` is already the name of something else here");
        assert_eq!(rename("items: [T]", "Tree"), taken("Tree"));
        assert_eq!(rename("items: [T]", "U"), taken("U"));
        let built_in = "`int` already means something in Kraken";
        assert_eq!(rename("items: [T]", "int"), built_in);
    }

    #[test]
    fn mistakes_in_generic_code_name_the_call() {
        let src = "fn add[T](a: T, b: T) -> T { return a + b }\n\nfn main() {\n    print(add(1, 2), add(true, false))\n}|";
        let (_, _, sent) = open(src);
        let problems = sent[0].get("params").get("diagnostics").as_arr().to_vec();
        let problem = problems
            .iter()
            .find(|p| {
                p.get("message")
                    .as_str()
                    .is_some_and(|m| m.contains("note: in `add[bool]` (`T` is `bool`)"))
            })
            .unwrap_or_else(|| panic!("{problems:?}"));
        let related = &problem.get("relatedInformation").as_arr()[0];
        let start = related.get("location").get("range").get("start");
        assert_eq!(start.get("line").as_usize(), Some(3));
    }

    #[test]
    fn completion_after_every_from() {
        for (src, want) in [
            (
                "fn pick(a: &str, b: &str) -> &str from a, |",
                &["a", "b"][..],
            ),
            (
                "fn pick(a: &str, b: &str) -> &str from a, | { return a }",
                &["a", "b"],
            ),
            (
                "fn pick(out: &mut [&str] from a, |, a: &str) {}",
                &["out", "a"],
            ),
            (
                "fn pick(a: &str, b: &str) fails &str from a, |",
                &["a", "b"],
            ),
            (
                "fn pick(p: &P, b: &str) -> &str from p.text, |",
                &["p", "b"],
            ),
            (
                "struct P {\n    text: &str\n    fn f(&self) -> &str from self.|\n}",
                &["text"],
            ),
            (
                "struct P { text: &str }\nfn f(p: &P) -> &str from p.|",
                &["text"],
            ),
            (
                "struct P { text: &str }\nfn f(p: &P) -> &str from p.|\n\nfn main() {}",
                &["text"],
            ),
            (
                "struct P { text: &str }\nfn f(a: &str, p: &P) -> &str from a, p.|",
                &["text"],
            ),
            (
                "struct P { text: &str }\nfn f(p: &P, out: &mut [&str] from p.|",
                &["text"],
            ),
            (
                "struct P { text: &str }\nfn f(out: &mut [&str] from p.|, p: &P)",
                &["text"],
            ),
        ] {
            assert_eq!(labels(src), want, "{src}");
        }
        // A comma that isn't in a `from`.
        assert!(labels("fn f(a: &str, b: |").contains(&"int".to_string()));
        assert!(labels("fn f(o: &mut [&str] from a, a: &str, b: |").contains(&"int".to_string()));
    }

    #[test]
    fn no_completion_in_comments_and_text() {
        let main = |body: &str| format!("fn main() {{\n    let man = 1\n    {body}\n}}\n");
        for body in [
            "let x = 1 // ma|",
            "// ma|",
            "/* ma| */",
            "/* a /* b */ ma| */",
            "/*\n    ma|\n    */",
            "/* never closed ma|",
            "let s = \"hello ma|",
            "let s = \"hello ma|\"",
            "let c = 'm|",
            "let s = \"a\" // it's ma|",
            "let s = f\"|\"",
            "let s = f\"|",
            "let s = f\"ma|\"",
            "let s = f\"ma|",
            "let s = f\"|ma {man}\"",
            "let s = f\"ma|{man}\"",
            "let s = f\"{man}|\"",
            "let s = f\"{man}|",
            "let s = f\"{man}ma|{man}\"",
            "let s = f\"{{ma|}}\"",
            "let s = f\"{f\"{man}ma|\"}\"",
            "let s = f\"{if man > 1 { 1 } else { 2 }}ma|\"",
            "let s = f\"{\"ma|\"}\"",
            "let s = f\"{man:|}\"",
            "let s = f\"{man:.|}\"",
            "let s = f\"{man:.2|}\"",
            "let s = f\"{man:0|4x}\"",
            "let s = f\"{man:|\"",
            "let s = \"\"\"\n    ma|\n    \"\"\"",
            "let s = \"\"\"\n    \"a\" ma|\n    \"\"\"",
            "let s = \"\"\"\n    ma|",
            "let s = \"\"\"\n    a\n    \"ma|",
            "let s = f\"\"\"\n    ma|\n    \"\"\"",
            "let s = f\"\"\"\n    ma|",
            "let s = f\"\"\"\n    {man} ma|\n    \"\"\"",
            "let s = f\"\"\"\n    {man}\n    \"ma|\" {man}\n    \"\"\"",
            "let s = f\"{man:.|",
        ] {
            assert_eq!(labels(&main(body)), Vec::<String>::new(), "{body}");
        }
        // Also with nothing after the cursor.
        let at_the_end = |text: &str| labels(&format!("fn main() {{\n    {text}|"));
        assert!(!at_the_end("ma").is_empty());
        for text in [
            "let s = \"ma",
            "let s = \"\"\"\n    ma",
            "let s = \"\"\"\n    \"a\" ma",
            "let s = \"\"\"\n    ma\"\"",
            "let s = f\"\"\"\n    ma",
            "let s = \"\"\"\n    \\\"\"\"",
            "let s = \"\"\"\n    \\\\\\\"\"\"",
        ] {
            assert_eq!(at_the_end(text), [""; 0], "{text}");
        }
        assert!(!at_the_end("let s = \"\"\"\n    \\\\\"\"\"").is_empty());
        for body in [
            "/* a */ ma|",
            "/* a */|",
            "// it's\n    ma|",
            "// A comment.\n    ma|",
            "// A comment.\n\n    // One more.\n    ma|",
            "/* A comment. */ ma|",
            "let x = 1 // Is one.\n    ma|",
            "let s = \"// a\" + ma|",
            "let x = 6 / ma|",
            "let s = f\"{ma|}\"",
            "let s = \"\"\"\n    a\n    \"\"\" + ma|",
            "let s = f\"\"\"\n    a {ma|}\n    \"\"\"",
            "let s = f\"\"\"\n    a {ma|\n    \"\"\"",
            "let s = f\"{ma|\"",
            "let s = f\"{ma|",
            "let s = f\"{|}\"",
            "let s = f\"{|\"",
            "let s = f\"a {{ {man} {f\"{ma|}\"}\"",
            "let s = f\"{if man > 1 { ma| } else { 2 }}\"",
            "let s = f\"{man}\" + ma|",
            "print(f\"{man} {g(ma|",
            "let s = f\"{man:.2} {ma|}\"",
            "let s = f\"{true ? 1 : ma|}\"",
            "let s = f\"{true ? 1 : ma|:.2}\"",
            "let s = f\"{f(a: ma|)}\"",
        ] {
            assert!(labels(&main(body)).contains(&"man".to_string()), "{body}");
        }
    }

    /// The label of the help for the call that the cursor is in, or nothing.
    fn help_in(src: &str) -> String {
        let result = ask(src, "signatureHelp", Vec::new()).get("result").clone();
        let first = result.get("signatures").as_arr().first().cloned();
        let label = first.and_then(|s| s.get("label").as_str().map(String::from));
        label.unwrap_or_default()
    }

    /// The analysis doesn't see a line that isn't finished, so the server looks up these names itself.
    #[test]
    fn members_in_unfinished_functions() {
        let start = "struct Item {\n    /// How heavy.\n    weight: int\n\n    fn size(&self) -> int { return 1 }\n}\n\nenum Shape {\n    /// With radius.\n    Circle(r: f64)\n    Dot\n}\n\nstruct CopyBox {\n    /// The copy count.\n    copy: int\n}\n\nfn first[T](x: &[T]) -> &T { return &x[0] }\n\nfn stop() {}\n";
        let on = |params: &str, line: &str| {
            let src = format!("{start}\nfn main({params}) {{\n    let s = Shape.Dot\n    {line}");
            let text = hover(&src);
            let code = text.strip_prefix("```kraken\n").unwrap_or(&text);
            let code = code.split("\n```").next().unwrap_or_default().to_string();
            (code, help_in(&src))
        };
        let copy = "copy() -> T";
        for ty in ["Item", "&Item", "&mut Item", "&&Item"] {
            let of_item = |line: &str| on(&format!("u: {ty}"), line).0;
            assert_eq!(of_item("let w = u.wei|ght"), "weight: int", "{ty}");
            assert_eq!(
                of_item("let w = u.si|ze("),
                "fn Item.size(&self) -> int",
                "{ty}"
            );
        }
        // A field called `copy` is only hidden by the built-in `copy()` in a call.
        for ty in ["CopyBox", "&CopyBox", "&mut CopyBox"] {
            let of_box = |line: &str| on(&format!("c: {ty}"), line);
            assert_eq!(of_box("let n = c.co|py").0, "copy: int", "{ty}");
        }
        let of_box = |line: &str| on("c: &CopyBox", line);
        assert_eq!(of_box("let n = c.co|py[0](").0, "copy: int");
        assert_eq!(of_box("let n = c.co|py(").0, copy);
        assert_eq!(of_box("let n = c.copy(|").1, copy);
        // A type has variants, and a value has fields.
        assert_eq!(on("", "Shape.Cir|cle(").0, "Shape.Circle(r: f64)");
        assert_eq!(on("", "Shape.Circle(|").1, "Circle(r: f64)");
        for line in [
            "s.Cir|cle(",
            "s.Circle(|",
            "let w = Item.wei|ght",
            "Item.weight(|",
        ] {
            assert_eq!(on("", line), Default::default(), "{line}");
        }
        // The types in brackets can be written in a call.
        let generic = "fn first[T](x: &[T]) -> &T";
        for line in [
            "fir|st(",
            "fir|st[int](",
            "fir|st[[int: str]](",
            "print(fir|st[int](",
        ] {
            assert_eq!(on("", line).0, generic, "{line}");
        }
        assert_eq!(on("", "let a = fir|st[int]"), Default::default());
        assert_eq!(on("first: &[fn()]", "fir|st[0](").0, "");
    }

    #[test]
    fn members_of_the_library_in_unfinished_functions() {
        let cache = Folder::new("unfinished");
        let on = |import: &str, line: &str, at: (&str, &str)| {
            let src = format!("import {import}\n\nfn main(done: &exec.Output) {{\n    {line}");
            let server = &mut with_library(&cache, &[("main.kr", &src)]);
            let reply = ask_in(server, "main.kr", at, "hover", &[]);
            let text = reply.get("result").get("contents").get("value").clone();
            text.as_str().unwrap_or_default().to_string()
        };
        let text = on("\"std/exec\"", "let s = done.stdout", ("done.", "stdout"));
        assert!(text.starts_with("```kraken\npub stdout: str"), "{text}");
        for (import, name) in [
            ("\"std/sync\"", "sync.channel"),
            ("channel from \"std/sync\"", "channel"),
        ] {
            let text = on(import, &format!("{name}[int]("), ("{\n", "channel"));
            assert!(text.contains("channel[T](room: usize)"), "{import}: {text}");
        }
    }

    /// The names in `fields()` of an `impl Codable` are the fields, for everything the editor does.
    #[test]
    fn the_names_in_the_list_for_json() {
        let cache = Folder::new("json-fields");
        let top = "import { Codable, Field } from \"std/json\"\n\n/// Somebody.\nstruct User {\n    /// The number.\n    id: int\n    name: str\n    age: int\n}\n\n";
        let rest = "\n\nfn main() { print(User(id: 1, name: str(\"id\"), age: 2).id) }\n";
        let with = |list: &str| {
            let function = format!("fn fields() -> [&str: [Field]] {{\n        return {list}\n    }}");
            format!("{top}impl Codable for User {{\n    {function}\n}}{rest}")
        };
        let files = |src: &str| with_library(&cache, &[("main.kr", src)]);

        let src = with("[\"id\": [Field.Name(\"id\")], \"name\": []]");
        let reply = ask_in(&mut files(&src), "main.kr", ("return [\"", "id"), "rename", &[("newName", "key")]);
        let after = changed(&src, reply.get("result").get("changes").get(&uri("main.kr")));
        let want = with("[\"key\": [Field.Name(\"id\")], \"name\": []]");
        let want = want.replace("    id: int", "    key: int").replace("User(id:", "User(key:");
        assert_eq!(after, want.replace(").id)", ").key)"));

        // The declaration, the list, `User(id: 1` and `.id`.
        let reply = ask_in(&mut files(&src), "main.kr", ("    ", "id: int"), "references", &[]);
        assert_eq!(reply.get("result").as_arr().len(), 4);
        let reply = ask_in(&mut files(&src), "main.kr", ("return [\"", "id"), "hover", &[]);
        let text = reply.get("result").get("contents").get("value").clone();
        assert!(text.as_str().unwrap_or_default().contains("The number."), "{text}");

        // What isn't there yet, also if the line isn't finished.
        for (list, at, want) in [
            ("[\"\"]", "return [\"", &["id", "name", "age"][..]),
            ("[\"id\": [], \"\": []]", "[], \"", &["name", "age"]),
            ("[\"id\": [], \"na", "[], \"na", &["name", "age"]),
            ("[\"id\": [], \"name\": []]", "return [\"i", &["id", "age"]),
            ("[\"id\": [Field.Name(\"\")]]", "Name(\"", &[]),
            ("[\"id\": [\"\"]]", "[\"id\": [\"", &[]),
            ("[\"id\": \"\"]", "[\"id\": \"", &[]),
        ] {
            let src = with(list);
            let reply = ask_in(&mut files(&src), "main.kr", (at, ""), "completion", &[]);
            let found: Vec<_> = reply.get("result").as_arr().iter().map(|i| i.get("label").to_string()).collect();
            let want: Vec<_> = want.iter().map(|name| format!("\"{name}\"")).collect();
            assert_eq!(found, want, "{list}");
        }
    }

    /// For an enum, the names in that list are the variants.
    #[test]
    fn the_variants_in_the_list_for_json() {
        let cache = Folder::new("json-variants");
        let with = |list: &str| {
            format!(
                "import {{ Codable, Field }} from \"std/json\"\n\nenum Shape {{\n    /// It is round.\n    Circle(r: float)\n    Empty\n    Line(int)\n}}\n\nimpl Codable for Shape {{\n    fn fields() -> [&str: [Field]] {{\n        return {list}\n    }}\n}}\n\nfn main() {{ print(Shape.Circle(r: 1.0), Shape.Empty) }}\n"
            )
        };
        let src = with("[\"Circle\": [Field.Name(\"Circle\")]]");
        let files = |src: &str| with_library(&cache, &[("main.kr", src)]);
        let reply = ask_in(&mut files(&src), "main.kr", ("return [\"", "Circle"), "rename", &[("newName", "Round")]);
        let after = changed(&src, reply.get("result").get("changes").get(&uri("main.kr")));
        let want = with("[\"Round\": [Field.Name(\"Circle\")]]");
        assert_eq!(after, want.replace("    Circle(r", "    Round(r").replace("Shape.Circle(", "Shape.Round("));
        let reply = ask_in(&mut files(&src), "main.kr", ("return [\"", "Circle"), "hover", &[]);
        let text = reply.get("result").get("contents").get("value").clone();
        assert!(text.as_str().unwrap_or_default().contains("It is round."), "{text}");

        let src = with("[\"Circle\": [], \"\": []]");
        let reply = ask_in(&mut files(&src), "main.kr", ("[], \"", ""), "completion", &[]);
        let found: Vec<_> = reply.get("result").as_arr().iter().map(|i| (i.get("label").to_string(), i.get("kind").as_usize())).collect();
        assert_eq!(found, [("\"Empty\"".to_string(), Some(VARIANT)), ("\"Line\"".to_string(), Some(VARIANT))]);
    }

    /// The type, the length and the modifiers of everything that has a colour.
    fn marks_in(src: &str) -> Vec<(String, usize, usize)> {
        let reply = ask(&format!("|{src}"), "semanticTokens/full", Vec::new());
        let data = reply.get("result").get("data");
        let data: Vec<_> = data.as_arr().iter().filter_map(Json::as_usize).collect();
        let marks = data.chunks(5);
        marks
            .map(|m| (TOKEN_TYPES[m[3]].to_string(), m[2], m[4]))
            .collect()
    }

    #[test]
    fn options_in_formatted_text_have_a_colour() {
        let lengths = |text: &str| -> Vec<usize> {
            let src = format!("fn main() {{\n    let x = 1\n    print({text})\n}}");
            let marks = marks_in(&src).into_iter();
            let options = marks.filter(|m| m.0 == "formatSpecifier");
            options.map(|m| m.1).collect()
        };
        for (text, want) in [
            (r#"f"{1.5:.2}""#, &[3][..]),
            (r#"f"{x:x} é {x:X} {x:04} {x:08x} {x}""#, &[2, 2, 3, 4]),
            (r#"f"{x > 0 ? 1 : 2}""#, &[]),
            (r#"f"{x > 0 ? 1 : 2:04}""#, &[3]),
            (r#"f"{f"{x:x}"}""#, &[2]),
            // Not an option, so the compiler refuses it.
            (r#"f"{x:q}""#, &[]),
            (r#"f"{x:}""#, &[]),
            (r#"f"{1.5:.99}""#, &[]),
            (r#""{x:x}""#, &[]),
        ] {
            assert_eq!(lengths(text), want, "{text}");
        }
        // The value in front of it keeps its own colour, and everything stays in order.
        let marks = marks_in("fn f(a: f64) -> str { return f\"{a:.1}{a:.2}\" }");
        let kinds: Vec<&str> = marks.iter().map(|m| &m.0[..]).collect();
        let (value, option) = ("parameter", "formatSpecifier");
        assert_eq!(kinds, ["function", value, value, option, value, option]);
        let legend = capabilities()
            .get("capabilities")
            .get("semanticTokensProvider")
            .clone();
        let types = legend.get("legend").get("tokenTypes").clone();
        assert_eq!(types.as_arr().last().and_then(Json::as_str), Some(option));
        // Editors don't know this type, so each of them needs to be told how it looks.
        for file in [
            include_str!("../editors/vscode/package.json"),
            include_str!("../editors/nvim/syntax/kraken.vim"),
            include_str!("../editors/zed/languages/kraken/semantic_token_rules.json"),
        ] {
            assert!(file.contains(option));
        }
    }

    #[test]
    fn hover_on_options_in_formatted_text() {
        for (text, want) in [
            (r#"f"{1.5:|.2}""#, "Writes 2 digits after the `.`."),
            (r#"f"{1.5|:.1}""#, "Writes 1 digit after the `.`."),
            (r#"f"{1.5:.|0}""#, "Rounds to a whole number."),
            (
                r#"f"{x:|04}""#,
                "Writes at least 4 characters, with zeros in front.",
            ),
            (
                r#"f"{x:|01}""#,
                "Writes at least 1 character, with zeros in front.",
            ),
            (
                r#"f"{x:|x}""#,
                "Writes a hexadecimal number, with `a` to `f`.",
            ),
            (
                r#"f"{x:0|2X}""#,
                "Writes a hexadecimal number, with `A` to `F`. It has at least 2 characters, with zeros in front.",
            ),
            (r#"f"{x:|q}""#, ""),
            (r#"f"|a{x:x}""#, ""),
        ] {
            let shown = hover(&format!(
                "fn main() {{\n    let x = 1\n    print({text})\n}}"
            ));
            let option = text.replace('|', "");
            let option = option.split_once(':').map_or("", |(_, rest)| rest);
            let option = option.trim_end_matches("}\"");
            match want {
                "" => assert_eq!(shown, "", "{text}"),
                _ => assert_eq!(
                    shown,
                    format!("```kraken\n:{option}\n```\n\n{want}"),
                    "{text}"
                ),
            }
        }
        // The value in front of it is still what it was, and so is the text around it.
        let shown = hover("fn main() {\n    let x = 1\n    print(f\"{|x:04}\")\n}");
        assert!(shown.contains("let x: int"), "{shown}");
    }

    /// The comment of a function is there while its arguments are written, in both places.
    #[test]
    fn comments_in_calls_that_are_not_finished() {
        const TOP: &str = "\
/// Goes in a box.
pub struct Item {
    /// How heavy it is.
    weight: int

    /// Makes one.
    fn new(weight: int) -> Item { return Item(weight: weight) }

    /// Adds some weight.
    fn add(&mut self, more: int) { self.weight += more }

    fn bare(&self, more: int) -> int { return more }
}

enum Shape {
    /// With its radius.
    Circle(r: f64)
    Dot
}

/// Weighs two.
fn both(a: &Item, b: &Item) -> int { return a.weight + b.weight }

fn main() {
    let mut item = Item.new(1)
    let list = [1]
    let _s = Shape.Dot
";
        for end in ["", "\n}\n", ")", ")\n}\n", ")\n    print(list.len())\n}\n"] {
            for (call, code, doc) in [
                ("both(", "fn both(a: &Item, b: &Item) -> int", "Weighs two."),
                ("Item(", "pub struct Item", "Goes in a box."),
                (
                    "Item.new(",
                    "fn Item.new(weight: int) -> Item",
                    "Makes one.",
                ),
                (
                    "item.add(",
                    "fn Item.add(&mut self, more: int)",
                    "Adds some weight.",
                ),
                ("item.bare(", "fn Item.bare(&self, more: int) -> int", ""),
                ("Shape.Circle(", "Shape.Circle(r: f64)", "With its radius."),
            ] {
                let (before, name) = match call.rsplit_once('.') {
                    Some((owner, name)) => (format!("{owner}."), name),
                    None => (String::new(), call),
                };
                let shown = hover(&format!("{TOP}    {before}|{name}{end}"));
                assert!(shown.contains(code), "{call}{end}: {shown}");
                assert!(
                    shown.ends_with(if doc.is_empty() { "```" } else { doc }),
                    "{shown}"
                );
                let help = ask(
                    &format!("{TOP}    {call}|{end}"),
                    "signatureHelp",
                    Vec::new(),
                );
                let first = help.get("result").get("signatures").as_arr()[0].clone();
                let text = first.get("documentation").get("value").as_str();
                assert_eq!(text.unwrap_or_default(), doc, "{call}{end}");
                assert_eq!(text.is_some(), !doc.is_empty());
            }
        }
        let built_in = |call: &str| {
            let help = ask(&format!("{TOP}    {call}|"), "signatureHelp", Vec::new());
            let first = help.get("result").get("signatures").as_arr()[0].clone();
            let doc = first.get("documentation").clone();
            assert_eq!(doc.get("kind").as_str(), Some("markdown"), "{call}");
            doc.get("value").as_str().unwrap_or_default().to_string()
        };
        let list = Ty::List(Box::new(Ty::Named("int".into())));
        let join = methods_on(&list)
            .find(|m| m.name == "contains")
            .expect("a method");
        assert_eq!(built_in("list.contains("), join.doc);
        let assert = BUILTIN_FUNCTIONS
            .iter()
            .find(|b| b.0 == "assert")
            .expect("a function");
        assert_eq!(built_in("assert("), assert.2);
    }

    /// What is new in a module is known here by itself, because this reads the module.
    #[test]
    fn files_in_pieces_and_numbers_of_any_size() {
        let main = |line: &str| {
            format!(
                "import \"std/fs\"\nimport {{ Json, BigInt }} from \"std/json\"\n\nfn f(file: &mut fs.File, big: &BigInt) {{\n    {line}\n}}\n\nfn main() {{}}\n"
            )
        };
        for (line, wanted) in [
            ("fs.|", &["open", "create", "open_append", "File", "read_file"][..]),
            ("file.|", &["read", "write_all", "write_str", "truncate", "sync"]),
            ("Json.|", &["Int", "BigInt", "Num", "from_digits"]),
            ("big.|", &["digits"]),
        ] {
            let found = labels(&main(line));
            let mut left = wanted
                .iter()
                .filter(|name| !found.contains(&name.to_string()));
            assert_eq!(left.next(), None, "{line}: {found:?}");
        }
        // It closes itself, so there can only be one.
        assert!(!labels(&main("file.|")).contains(&"copy".to_string()));
        for (line, wanted) in [
            (
                "let a = fs.op|en(\"a\")",
                "(path: &str) -> fs.File fails str",
            ),
            (
                "let a = Json.from_di|gits(\"1\")",
                "from_digits(text: &str) -> ",
            ),
            ("let a = Json.In|t(1)", "Int(value: int)"),
        ] {
            let found = hover(&main(line));
            assert!(found.contains(wanted), "{line}: {found}");
        }
    }

    /// Only the new name of a function is offered, but the old one is still known.
    #[test]
    fn a_function_with_a_new_name() {
        let main = |line: &str| format!("import \"std/sync\"\n\nfn main() {{\n    let count = sync.mutex(1)\n    {line}\n}}\n");
        let found = labels(&main("count.|"));
        let has = |name: &str| found.iter().any(|label| label == name);
        assert!(has("share") && !has("clone_handle"), "{found:?}");
        for line in ["let a = count.sha|re()", "let a = count.clone_ha|ndle()"] {
            let found = hover(&main(line));
            assert!(found.contains("share(&self) -> sync.Mutex[") && found.contains("another handle"), "{line}: {found}");
        }
        // The type of the result is known too.
        assert!(labels(&main("count.clone_handle().|")).contains(&"with_lock".to_string()));

        let old = main("print(count.clone_ha|ndle().with_lock(|n| *n))");
        let renamed = ask(&old, "rename", vec![("newName", "other".into())]);
        assert_eq!(
            renamed.get("error").get("message").as_str(),
            Some(
                "`clone_handle` is part of the standard library, so it can't be renamed. It is called `share` now, and a \
                 quick fix changes that"
            )
        );
        let (_, position, _) = open(&old);
        let range = Json::obj([("start", position.clone()), ("end", position)]);
        let reply = ask(&old, "codeAction", vec![("range", range)]);
        let first = &reply.get("result").as_arr()[0];
        assert_eq!(first.get("title").as_str(), Some("Rename to `share`"));
        assert!(first.get("isPreferred") == &Json::Bool(true));
        let fixed = edited(&old, first.get("edit").get("changes").get(URI));
        assert_eq!(fixed, main("print(count.share().with_lock(|n| *n))"));
    }

    /// `sync.catch_panic` returns a `bool` for a function without a result.
    #[test]
    fn a_caught_panic_with_and_without_a_result() {
        const START: &str = "import \"std/sync\"\nimport { catch_panic as caught } from \"std/sync\"\n\nstruct Job { n: int\n    fn run(self) { print(self.n) }\n    fn twice(self) -> int { return self.n * 2 }\n}\nstruct Hook { f: fn(int) }\nfn show(n: int) { print(n) }\nfn half(n: int) -> int { return n / 2 }\nfn checked(n: int) fails str { if n < 0 { fail \"below\" } }\nfn parsed(n: int) -> int fails str { if n < 0 { fail \"below\" }; return n }\nfn each[T](x: T) { print(1) }\nfn same[T](x: T) -> T { return x }\n";
        for (call, ty) in [
            ("sync.catch_panic(show, 1)", "bool"),
            ("caught(show, 1)", "bool"),
            ("sync.catch_panic(f: show, value: 1)", "bool"),
            ("sync.catch_panic(each, 1)", "bool"),
            ("sync.catch_panic(each[int], 1)", "bool"),
            ("sync.catch_panic(Job.run, Job(n: 1))", "bool"),
            ("sync.catch_panic(hook.f, 1)", "bool"),
            ("sync.catch_panic(all[0], 1)", "bool"),
            ("!sync.catch_panic(show, 1)", "bool"),
            ("sync.catch_panic(half, 1)", "int?"),
            ("caught(half, 1) else 0", "int"),
            ("sync.catch_panic(same[int], 1)", "int?"),
            ("sync.catch_panic(Job.twice, Job(n: 1))", "int?"),
            ("sync.catch_panic[int, int](half, 1)", "int?"),
            // The error comes out, so it is handled first.
            ("sync.catch_panic(checked, 1) else _ { return }", "bool"),
            ("sync.catch_panic(parsed, 1) else _ { return }", "int?"),
            (
                "sync.catch_panic(|| try parsed(1)) else _ { return }",
                "int?",
            ),
            (
                "sync.catch_panic(|| try checked(1)) else _ { return }",
                "bool",
            ),
            ("sync.catch_panic(|| half(1))", "int?"),
            ("sync.catch_panic(|| show(1))", "bool"),
        ] {
            let src = format!(
                "{START}\nfn main() {{\n    let hook = Hook(f: show)\n    let all = [show]\n    let resu|lt = {call}\n    print(result, hook.f == hook.f, all.len())\n}}\n"
            );
            let found = hover(&src);
            assert!(
                found.contains(&format!("let result: {ty}\n")),
                "{call}: {found}"
            );
        }
        // A `bool` that is wanted changes nothing.
        for code in [
            "let a: bool = sync.catch_panic(show, 1)\n    print(a)",
            "if sync.catch_panic(show, 1) { print(1) }",
            "while caught(show, 1) { break }",
        ] {
            let src = format!(
                "import \"std/sync\"\nimport {{ catch_panic as caught }} from \"std/sync\"\n\nfn show(n: int) {{ print(n) }}\n\nfn main() {{\n    sync.yield_now()\n    caught(show, 0)\n    {code}\n}}\n|"
            );
            let (_, _, sent) = open(&src);
            let problems = sent[0].get("params").get("diagnostics").as_arr();
            assert!(problems.is_empty(), "{code}: {problems:?}");
        }
    }

    /// The standard library in a program that doesn't use it yet.
    #[test]
    fn finding_a_module_of_the_standard_library() {
        let names = stdlib::module_names();
        for import in [
            "import \"std/|\"",
            "import Any from \"std/|\"",
            "import \"std/js|\"",
        ] {
            assert_eq!(
                labels(&format!("{import}\nfn main() {{}}")),
                names,
                "{import}"
            );
        }
        assert_eq!(labels("import \"std/json/|\"\nfn main() {}"), [""; 0]);
        // `std` is always the standard library, and never a folder of the program.
        let own = |main: &str| {
            let files = [
                ("main.kr", main),
                ("std/mine/mine.kr", "pub fn f() {}\n"),
                ("std/json/more/more.kr", "pub fn f() {}\n"),
                ("std/std.kr", "pub fn f() {}\n"),
                ("web/web.kr", "pub fn f() {}\n"),
            ];
            let at = main.split_once('\"').expect("quotes");
            let (path, _) = at.1.split_once('\"').expect("quotes");
            let at = ("\"", &main[at.0.len() + 1 + path.len()..]);
            let reply = ask_in(&mut opened(&files), "main.kr", at, "completion", &[]);
            let items = reply.get("result").as_arr().iter();
            let text = |i: &Json, key: &str| i.get(key).as_str().unwrap_or_default().to_string();
            let items = items.map(|i| (text(i, "label"), text(i, "documentation")));
            items.collect::<Vec<_>>()
        };
        let found = own("import \"std/\"\n\nfn main() {}\n");
        assert_eq!(
            found.iter().map(|i| &i.0).collect::<Vec<_>>(),
            names.iter().collect::<Vec<_>>()
        );
        assert_eq!(own("import \"std/json/\"\n\nfn main() {}\n"), []);
        let about = "The modules of the standard library.";
        let want = [("web", ""), ("std", about)].map(|(a, b)| (a.to_string(), b.to_string()));
        assert_eq!(own("import \"\"\n\nfn main() {}\n"), want);
        for module in library_modules() {
            let public = module
                .programs
                .iter()
                .flat_map(|p| &p.items)
                .filter_map(public_name);
            for name in public {
                assert!(
                    module.doc.contains(&format!("`{name}`")),
                    "{}: {name}",
                    module.path
                );
            }
        }
        let path = library_modules().iter().find(|m| m.path == "std/path");
        let doc = &path.expect("a module").doc;
        assert!(
            doc.starts_with("Works with paths such as `docs/index.html`"),
            "{doc}"
        );
        // This comment is about how the files work, for the ones who change them.
        let sync = library_modules().iter().find(|m| m.path == "std/sync");
        let doc = &sync.expect("a module").doc;
        assert!(!doc.contains("placeholder"), "{doc}");

        let main = "fn main() {\n    let a = json.parse(\"1\")\n    let b = Channel.new(1)\n    let c = nope.parse(1)\n}\n";
        let found = fixes(&[("main.kr", main)], "main.kr");
        let found: Vec<_> = found
            .iter()
            .filter(|(t, _)| t.starts_with("Import"))
            .collect();
        let want = [
            ("Import \"std/json\"", "import \"std/json\""),
            (
                "Import `Channel` from \"std/sync\"",
                "import Channel from \"std/sync\"",
            ),
        ];
        assert_eq!(found.len(), want.len(), "{found:?}");
        for ((title, after), (name, import)) in found.into_iter().zip(want) {
            assert_eq!(title, name);
            assert!(
                after.starts_with(&format!("{import}\n\nfn main")),
                "{after}"
            );
        }
        // It is already imported, under this name or another one.
        let change = |import: &str, code: &str| -> Vec<String> {
            let main = format!("import {import}\n\nfn main() {{ print({code}) }}\n");
            let found = fixes(&[("main.kr", &main)], "main.kr").into_iter();
            found
                .map(|(t, _)| t)
                .filter(|t| t.contains("std/") || t.contains("Change"))
                .collect()
        };
        assert_eq!(
            change("\"std/json\" as j", "json.parse(\"1\")"),
            ["Change to `j`"]
        );
        assert_eq!(
            change("\"std/sync\"", "Channel.new(1)"),
            [
                "Change to `sync.Channel`",
                "Import `Channel` from \"std/sync\""
            ]
        );
        // The modules of the program come first.
        let own = [
            ("main.kr", "fn main() { let s = Status.Ok; print(1) }"),
            ("web.kr", "pub enum Status { Ok }"),
        ];
        let titles = fixes(&own, "main.kr").into_iter().map(|(t, _)| t);
        let titles: Vec<_> = titles.filter(|t| t.starts_with("Import")).collect();
        let want = [
            "Import `Status` from \"web\"",
            "Import `Status` from \"std/http\"",
        ];
        assert_eq!(titles, want);
    }

    #[test]
    fn the_comment_about_a_module() {
        for (text, want) in [
            (
                "// About a.\n//   - More.\n\npub fn f() {}",
                "About a.\n  - More.",
            ),
            ("\u{FEFF}// About a.\r\n\r\npub fn f() {}", "About a."),
            (
                "/// About a.\n// How it works.\n\npub fn f() {}",
                "About a.",
            ),
            ("// Only this.", "Only this."),
            // This is about `f`.
            ("// About f.\npub fn f() {}", ""),
            ("pub fn f() {}\n// About g.\n\npub fn g() {}", ""),
            ("", ""),
        ] {
            assert_eq!(comment_at_the_start(text), want, "{text}");
        }
        let main = "import \"a\"\nimport \"b\"\nimport nope from \"a\"\nfn main() { a.f() }\n";
        let files = [
            ("main.kr", main),
            ("a/a.kr", "// About a.\n\npub fn f() {}\nfn hidden() {}\n"),
            ("a/more.kr", "// About this file.\n\npub struct S {}\n"),
            ("b.kr", "// About g.\nfn g() {}\n"),
        ];
        let server = &mut opened(&files);
        let mut shown = |at: (&str, &str)| -> String {
            let reply = ask_in(server, "main.kr", at, "hover", &[]);
            let shown = reply.get("result").get("contents").get("value").clone();
            shown.as_str().unwrap_or_default().to_string()
        };
        let about = "```kraken\nimport \"a\"\n```\n\nAbout a.\n\nHas `S`, `f`.";
        assert_eq!(shown(("import \"", "a\"")), about);
        assert_eq!(shown(("main() { ", "a.f")), about);
        assert_eq!(shown(("import \"", "b\"")), "```kraken\nimport \"b\"\n```");
        // The module has nothing with this name.
        assert_eq!(
            shown(("import ", "nope")),
            "```kraken\nimport nope from \"a\"\n```"
        );
    }

    /// Everything public in the standard library, in a call that isn't finished: hover and the help
    /// for the call know it, and they show the same comment.
    #[test]
    fn calls_to_the_standard_library() {
        let cache = Folder::new("calls");
        let work = |module: &LibraryModule| {
            let name = &module.path["std/".len()..];
            let mut places = Vec::new();
            let mut src = format!("import \"{}\"\n", module.path);
            let mut add = |params: &str, before: &str, f: &str| {
                let i = places.len();
                src.push_str(&format!("fn t{i}({params}) {{\n    {before}"));
                places.push((src.len(), f.to_string()));
                src.push_str(&format!("{f}(\n}}\n"));
            };
            for item in module.programs.iter().flat_map(|p| &p.items) {
                let Some(item_name) = public_name(item) else {
                    continue;
                };
                // Nobody can call the others.
                if !matches!(item, Item::Const(_) | Item::Enum(_) | Item::Trait(_)) {
                    add("", &format!("{name}."), item_name);
                }
                let given = match item {
                    Item::Struct(s) => s.type_params.len(),
                    Item::Enum(e) => e.type_params.len(),
                    _ => continue,
                };
                let given = vec!["int"; given].join(", ");
                let given = if given.is_empty() {
                    given
                } else {
                    format!("[{given}]")
                };
                let ty = format!("{name}.{item_name}");
                for f in item.functions().iter().filter(|f| f.is_pub) {
                    match f.params.first().is_some_and(|p| p.name.name == "self") {
                        true => add(&format!("v: {ty}{given}"), "v.", &f.name.name),
                        false => add("", &format!("{ty}."), &f.name.name),
                    }
                }
            }
            let server = with_library(&cache, &[("main.kr", &src)]);
            let doc = &server.docs[&uri("main.kr")];
            let mut commented = 0;
            for (at, f) in &places {
                let shown = doc.hover(*at);
                let shown = shown
                    .get("contents")
                    .get("value")
                    .as_str()
                    .unwrap_or_default();
                let line = src[..*at].lines().last().unwrap_or_default().trim();
                assert!(shown.contains(&f[..]), "{line}{f}: {shown}");
                let help = doc.signature_help(at + f.len() + 1);
                let first = help.get("signatures").as_arr().first().cloned();
                let first = first.unwrap_or_else(|| panic!("no help for {line}{f}"));
                let label = first.get("label").as_str().unwrap_or_default();
                assert!(label.starts_with(&f[..]), "{line}{f}: {label}");
                let text = first.get("documentation").get("value").as_str();
                let text = text.unwrap_or_default();
                let comment = shown
                    .split_once("\n```")
                    .map_or("", |(_, rest)| rest.trim());
                // Hover also says what each type parameter is.
                let rest = comment.strip_prefix(text).unwrap_or("different").trim();
                assert!(
                    rest.is_empty() || rest.starts_with('`'),
                    "{line}{f}: {comment}"
                );
                commented += usize::from(!text.is_empty());
            }
            // In a function that isn't closed yet, at the end of the file.
            let mut items = module.programs.iter().flat_map(|p| &p.items);
            let function = items.find_map(|item| match item {
                Item::Fn(f) if f.is_pub => Some(&f.name.name),
                _ => None,
            });
            if let Some(f) = function {
                let start = format!("import \"{}\"\nfn main() {{\n    {name}.", module.path);
                let server = with_library(&cache, &[("main.kr", &format!("{start}{f}("))]);
                let shown = server.docs[&uri("main.kr")].hover(start.len());
                let shown = shown
                    .get("contents")
                    .get("value")
                    .as_str()
                    .unwrap_or_default();
                assert!(
                    shown.contains(&format!("fn {name}.{f}")),
                    "{name}.{f}: {shown}"
                );
            }
            (places.len(), commented)
        };
        let found: Vec<(usize, usize)> = thread::scope(|scope| {
            // Only the library itself can call the functions in the module of the language's traits.
            let parts = library_modules().chunks(5);
            let parts = parts.map(|part| {
                let can_call = |m: &&LibraryModule| m.path != crate::modules::LANGUAGE_MODULE;
                scope.spawn(move || part.iter().filter(can_call).map(work).collect::<Vec<_>>())
            });
            let parts: Vec<_> = parts.collect();
            parts
                .into_iter()
                .flat_map(|part| part.join().expect("no panic"))
                .collect()
        });
        assert!(found.iter().all(|(all, _)| *all > 0), "{found:?}");
        let all: usize = found.iter().map(|f| f.0).sum();
        let commented: usize = found.iter().map(|f| f.1).sum();
        assert!(all > 250 && commented > 150, "{all} {commented}");
    }

    /// A variable hides a function with the same name, also in a function that isn't finished.
    #[test]
    fn signature_help_for_hidden_functions() {
        const START: &str = "struct Route { x: int }\nfn double(n: int) -> int { return n * 2 }\nfn first[T](xs: &[T]) -> int { return 1 }\nfn use_it(print: fn(char), double: fn(char), Route: fn(char)) {\n";
        for (body, want) in [
            ("    print(|", "print(char)"),
            ("    double(|", "double(char)"),
            ("    Route(|", "Route(char)"),
            ("    first(|", "first[T](xs: &[T]) -> int"),
            ("    let first = double\n    first(|", "first(char)"),
            (
                "    if true {\n        let first = double\n        first(|",
                "first(char)",
            ),
            (
                "    if true {\n        let first = double\n    }\n    first(|",
                "first[T](xs: &[T]) -> int",
            ),
            ("    let s = f\"{double(|", "double(char)"),
            (
                "    for first in [double] {\n        first(|",
                "first(char)",
            ),
        ] {
            let opened = body.matches("{\n").count() - body.matches("}\n").count();
            for end in ["", "\n", ")", &format!("\n{}}}\n", "}\n".repeat(opened))] {
                let src = format!("{START}{body}{end}");
                assert_eq!(help_in(&src), want, "{src}");
            }
        }
        // Outside of that function, nothing is hidden.
        for (call, want) in [
            ("double(|", "double(n: int) -> int"),
            ("Route(|", "Route(x: int)"),
        ] {
            let src = format!("{START}}}\nfn main() {{\n    {call}");
            assert_eq!(help_in(&src), want, "{src}");
        }
    }

    /// Every type has a method `copy`, and a method wins over a field with the same name.
    #[test]
    fn a_field_called_copy() {
        const START: &str = "struct C { copy: fn(int) -> int, run: fn(int) -> int }\nfn double(n: int) -> int { return n * 2 }\nfn main() {\n    let c = C(copy: double, run: double)\n    ";
        for end in ["", "\n}\n", ")", ")\n}\n", ")\n    print(1)\n}\n"] {
            let help = |call: &str| help_in(&format!("{START}{call}{end}"));
            assert_eq!(help("c.copy(|"), "copy() -> T", "{end}");
            assert_eq!(help("c.run(|"), "run(int) -> int", "{end}");
        }
        let src =
            format!("{START}let same = c.copy()\n    let f = same.copy\n    print(f(1))\n}}\n");
        let program = parser::parse(&lexer::lex(&src).expect("lexes")).expect("parses");
        assert!(crate::checker::check(&program).is_ok());
        assert!(hover(&src.replace("same =", "sa|me =")).contains("let same: C"));
        assert!(hover(&src.replace("f =", "|f =")).contains("let f: fn(int) -> int"));
        // `c.copy(1)` would mean something else than `c.run(1)`.
        let marked = src.replacen("run", "|run", 1);
        let reply = ask(&marked, "rename", vec![("newName", "copy".into())]);
        let refused = reply.get("error").get("message").as_str().map(String::from);
        assert_eq!(
            refused.as_deref(),
            Some("`copy` already means something in Kraken")
        );
    }

    /// The field after `from` can be in any struct if the type of the parameter is a `T`.
    #[test]
    fn renaming_a_field_of_a_type_parameter() {
        let src = "struct P { text: str, note: str }
struct Q { p: P, other: str }
struct Box[T] { f: fn(p: &T) -> &str from p.note }
fn g[T](f: fn(q: &T) -> &str from q.p.text, q: &T) -> &str from q { return f(q) }
fn pick(q: &Q) -> &str from q.p.text { return &q.p.text }
fn one(p: &P) -> &str from p.note { return &p.note }
fn main() {
    let q = Q(p: P(text: str(\"a\"), note: str(\"c\")), other: str(\"b\"))
    let b = Box(f: one)
    print(g(pick, &q), b.f(&q.p), q.other)
}
";
        let program = parser::parse(&lexer::lex(src).expect("lexes")).expect("parses");
        assert!(crate::checker::check(&program).is_ok());
        let rename = |old: &str| {
            let marked = src.replacen(old, &format!("|{old}"), 1);
            let reply = ask(&marked, "rename", vec![("newName", "new".into())]);
            let refused = reply.get("error").get("message").as_str();
            refused.unwrap_or_default().to_string()
        };
        let unclear = |name: &str, line: usize| {
            format!("can't tell which `{name}` line {line} means, so this could break it")
        };
        assert_eq!(rename("text"), unclear("text", 4));
        assert_eq!(rename("note"), unclear("note", 3));
        assert_eq!(rename("p: P"), unclear("p", 4));
        assert_eq!(rename("other"), "");
    }

    /// `from p.text` in a function type is about the field of a struct, as it is in a function.
    #[test]
    fn renaming_a_field_that_a_function_type_names() {
        let src = "struct In { a: str }
struct P { in: In, text: str }
fn one(p: &P) -> &str from p.text { return &p.text }
fn two(p: &P, out: &mut [&str] from p.in.a) { out.push(&p.in.a) }
struct S { f: fn(p: &P) -> &str from p.text }
fn main() {
    let f: fn(q: &P, r: &mut [&str] from q.in.a) = two
    let g: [fn(p: &P) -> int fails &str from p.text, p.in] = []
    let s = S(f: one)
    let p = P(in: In(a: str(\"a\")), text: str(\"b\"))
    let mut out: [&str] = []
    f(&p, &mut out)
    print(s.f(&p), g.len(), out[0])
}
"
        .replace("in: ", "inner: ")
        .replace(".in", ".inner");
        let compiles = |src: &str| {
            let program = parser::parse(&lexer::lex(src).expect("lexes")).expect("parses");
            let found = crate::checker::check(&program);
            assert!(found.is_ok(), "{:?}\n{src}", found.err());
        };
        compiles(&src);
        for (old, uses) in [("text", 6), ("inner", 6), ("a:", 5)] {
            let marked = src.replacen(old, &format!("|{old}"), 1);
            let reply = ask(&marked, "rename", vec![("newName", "other".into())]);
            let new = edited(&marked, reply.get("result").get("changes").get(URI));
            assert_eq!(new.matches("other").count(), uses, "{new}");
            compiles(&new);
        }
    }

    /// A function type starts with `fn` too, but it isn't the first line of a function.
    #[test]
    fn completion_around_function_types() {
        const TYPES: &str = "struct P {\n    text: &str\n\n    fn size(&self) -> int { return 1 }\n}\nfn one(p: &P) -> int { return 1 }\n";
        // Only the names of the function that the `from` belongs to.
        for (src, want) in [
            // The next parameter or field isn't part of the type.
            (
                "fn f(g: fn(a: &str) -> &str from a, b: &mut [&str] from |, c: &str) {}",
                &["g", "b", "c"][..],
            ),
            (
                "fn f(\n    g: fn(a: &str) -> &str from a,\n    b: &mut [&str] from |,\n) {}",
                &["g", "b"],
            ),
            ("fn f(g: fn(a: &str) -> &str? from |) {}", &["a"]),
            ("fn f(g: fn(a: &&str) -> &&str from |) {}", &["a"]),
            ("fn f(g: fn(a: &P) -> &&mut P from |) {}", &["a"]),
            ("fn f(g: fn(a: &P) -> &m.P fails &&str from |) {}", &["a"]),
            ("fn f(g: fn(a: &P) -> [&str: P] from |) {}", &["a"]),
            (
                "fn main(x: int) {\n    let s = f\"{x as fn(a: &str) -> &str from |",
                &["a"],
            ),
            (
                "fn main(x: int) {\n    let s = f\"{x as fn(a: &str, b: &str) -> &str from a, |",
                &["a", "b"],
            ),
            (
                "fn main(x: int) {\n    let s = f\"{x as fn(p: &P) -> &str from p.|",
                &["text"],
            ),
            (
                "fn main(x: int) {\n    let s = f\"{x as fn(a: &str) -> &str from |}\"\n}",
                &["a"],
            ),
            (
                "fn f(g: fn(a: &str, b: &str) -> &str from |",
                &["a", "b"][..],
            ),
            (
                "fn f(g: fn(a: &str, b: &str) -> &str from |, c: &str) {}",
                &["a", "b"],
            ),
            (
                "fn f(g: fn(a: &str, b: &str) -> &str from a, |",
                &["a", "b"],
            ),
            (
                "fn f(g: fn(a: &mut [&str] from |, b: &str), c: &str) {}",
                &["a", "b"],
            ),
            (
                "fn f(g: fn(a: &str) -> &str, b: &str) -> &str from | {}",
                &["g", "b"],
            ),
            (
                "fn f(g: fn(a: &str) -> &str from a, b: &str) -> &str from b, | {}",
                &["g", "b"],
            ),
            (
                "fn f(g: fn(a: &str) -> &str, b: &mut [&str] from |, c: &str) {}",
                &["g", "b", "c"],
            ),
            ("fn f(b: &str) -> fn(a: &str) -> &str from | {}", &["a"]),
            ("fn f(b: &str) -> (fn(a: &str) -> &str) from | {}", &["b"]),
            (
                "fn f(g: fn(h: fn(a: &str), b: &str) -> &str from |) {}",
                &["h", "b"],
            ),
            (
                "struct S {\n    g: fn(a: &str, b: &str) -> &str from |\n    c: int\n}",
                &["a", "b"],
            ),
            (
                "fn main() {\n    let g: fn(a: &str) -> &str from |\n    let p = P(text: \"\")\n}",
                &["a"],
            ),
            ("fn f(g: fn(p: &P, b: &str) -> &str from p.|) {}", &["text"]),
            ("fn f(g: fn(p: &P, b: &str) -> &str from p.|", &["text"]),
            (
                "fn f(p: &P, g: fn(&str) -> int) -> &str from p.|",
                &["text"],
            ),
            (
                "fn f(out: &mut [&str] from p.|, g: fn(&str) -> int, p: &P)",
                &["text"],
            ),
            (
                "fn f(g: fn(p: &P) -> &str, p: &P) -> &str from p.| {}",
                &["text"],
            ),
        ] {
            assert_eq!(labels(&format!("{TYPES}{src}")), want, "{src}");
        }
        // After the type, everything is as usual.
        for body in [
            "let g: fn(&P) -> int = one\n    |",
            "let g: fn(&P) -> int = |",
            "let g: [fn(&P) -> int] = [|]",
            "let g: fn(&P) -> int = one; |",
            "let g = p as fn(&P) -> int\n    |",
        ] {
            let found = labels(&format!("{TYPES}fn main(p: P) {{\n    {body}\n}}"));
            assert!(found.contains(&"one".to_string()), "{body}");
            assert!(!found.contains(&"from".to_string()), "{body}");
        }
        let body = "let g: fn(&P) -> int = one\n    p.|";
        let found = labels(&format!("{TYPES}fn main(p: P) {{\n    {body}\n}}"));
        assert_eq!(found, ["text", "size", "copy", "string"]);
        let field = "struct S {\n    g: fn(&P) -> int\n    h: |\n}";
        let found = labels(&format!("{TYPES}{field}"));
        assert!(found.contains(&"P".to_string()) && !found.contains(&"from".to_string()));
        // Only a function has a `self`.
        for src in ["struct S {\n    g: fn(|", "struct S { g: fn(int) -> | }"] {
            let found = labels(&format!("{TYPES}{src}"));
            assert!(found.contains(&"P".to_string()), "{src}");
            assert!(!found.contains(&"self".to_string()), "{src}");
        }
        for field in [
            "struct S { g: fn(a: &str) -> &str from a, h: | }",
            "struct S {\n    g: fn(a: &str) -> &str from a\n    h: |\n}",
            "struct S { g: fn(a: &str) -> int, h: |",
        ] {
            let found = labels(&format!("{TYPES}{field}"));
            assert!(found.contains(&"P".to_string()), "{field}");
            for word in ["from", "self"] {
                assert!(!found.contains(&word.to_string()), "{field}");
            }
        }
        // A result can say where it comes from.
        for src in [
            "fn f(g: fn(a: &str) -> &str |",
            "fn f(g: fn(a: &str) -> &str) -> &str | {}",
        ] {
            let found = labels(&format!("{TYPES}{src}"));
            assert!(found.contains(&"from".to_string()), "{src}");
        }
    }

    #[test]
    fn completion_on_values_of_every_shape() {
        let has = |body: &str, want: &str| {
            let src =
                format!("{TYPES}fn main(u: &User, text: &str, us: &[User]) {{\n    {body}\n}}\n");
            assert!(
                labels(&src).contains(&want.to_string()),
                "{body}: {:?}",
                labels(&src)
            );
        };
        has("if (u).|", "name");
        has("return (u).|", "name");
        has("print((u).|", "name");
        has("if ((u)).|", "name");
        has("if (us)[0].|", "name");
        has("for x in [1, 2].|", "len");
        has("if text\n        .trim()\n        .|", "trim");
        has("if text\n        .trim().|", "trim");
        has("print(us[0]\n        .name\n        .|", "len");
    }

    #[test]
    fn hover_knows_str_the_type_from_str_the_function() {
        for src in ["fn f(x: &s|tr) {}", "struct S { name: s|tr }"] {
            let text = hover(src);
            assert!(text.contains("owns its bytes") && !text.contains("str(text"));
        }
        assert!(hover("fn main() { let a = s|tr(\"x\") }").contains("str(text: &str) -> str"));
    }

    #[test]
    fn only_a_plain_function_can_become_main() {
        let rename = |src: &str| {
            let reply = ask(src, "rename", vec![("newName", "main".into())]);
            reply.get("error").get("message").as_str().map(String::from)
        };
        let no = Some("`main` can't take parameters, return a value or fail".to_string());
        assert_eq!(rename("fn |f(x: int) { print(x) }"), no);
        assert_eq!(rename("fn |f() -> int { return 1 }"), no);
        assert_eq!(rename("fn |f() fails &str { fail \"e\" }"), no);
        assert_eq!(rename("fn |f[T]() { let _xs: [T] = [] }"), no);
        assert_eq!(rename("fn |f() {}"), None);
        assert_eq!(
            rename("struct S {\n    fn |f(&self) -> int { return 1 }\n}"),
            None
        );
    }

    #[test]
    fn unusual_starts_and_ends_of_lines() {
        assert!(hover("\u{FEFF}// Doc.\nfn |main() {}").contains("Doc."));
        let doc = read("ab\r\ncd".to_string());
        let position = |line: usize, character: usize| {
            Json::obj([("line", line.into()), ("character", character.into())])
        };
        assert_eq!(doc.byte(&position(0, 99)), 2);
        assert_eq!(doc.byte(&position(1, 1)), 5);
    }

    /// Generic code can use a field or method of whatever `T` turns out to be.
    #[test]
    fn names_used_on_a_type_parameter() {
        let src = "struct A {\n    side: int\n\n    fn area(&self) -> int { return self.side }\n}\n\n\
            fn size[T](x: &T) -> int { return x.area() + x.side }\n\n\
            fn main() { print(size(&A(side: 1))) }\n";
        assert_eq!(messages(src), Some(Vec::new()));
        let (_, _, sent) = open(&format!("{src}|"));
        let problems = sent[0].get("params").get("diagnostics").as_arr();
        assert!(problems.is_empty(), "{problems:?}");
        for (from, to, name) in [
            ("fn area", "fn |area", "area"),
            ("    side", "    |side", "side"),
        ] {
            let src = src.replacen(from, to, 1);
            let reply = ask(&src, "rename", vec![("newName", "other".into())]);
            let error = reply.get("error").get("message").as_str().map(String::from);
            let want = format!("can't tell which `{name}` line 7 means, so this could break it");
            assert_eq!(error, Some(want));
        }
        // The names in `T(side: 1)` and `x.grow(by: 1)` belong to whatever type `T` is too.
        let src = "struct A {\n    side: int\n\n    fn grow(&self, by: int) -> int { return self.side + by }\n}\n\n\
            fn make[T]() -> T { return T(side: 1) }\n\n\
            fn grown[T](x: &T) -> int { return x.grow(by: 1) }\n\n\
            fn other(by: int) -> int { return by }\n\n\
            fn main() { print(grown(&make[A]()), other(by: 2)) }\n";
        assert_eq!(messages(src), Some(Vec::new()));
        let error = |from: &str, to: &str| {
            let src = src.replacen(from, to, 1);
            let reply = ask(&src, "rename", vec![("newName", "new".into())]);
            let error = reply.get("error").get("message").as_str().map(String::from);
            error.unwrap_or_default()
        };
        assert!(error("    side", "    |side").contains("`side` line 7"));
        assert!(error("self, by", "self, |by").contains("`by` line 9"));
        let error_in = |src: &str| {
            assert_eq!(messages(&src.replace('|', "")), Some(Vec::new()), "{src}");
            let reply = ask(src, "rename", vec![("newName", "New".into())]);
            let error = reply.get("error").get("message").as_str().map(String::from);
            error.unwrap_or_default()
        };
        // So do variants, their fields, and the patterns in a `when`.
        for (declared, line) in [
            ("enum E { |Empty, Val(num: int) }", 4),
            ("enum E { Empty, |Val(num: int) }", 5),
            ("enum E { Empty, Val(|num: int) }", 5),
        ] {
            let src = format!(
                "{declared}\nenum F {{ Empty }}\nstruct S {{ num: int }}\n\
                fn empty[T]() -> T {{ return T.Empty }}\n\
                fn val[T]() -> T {{ return T.Val(num: 1) }}\n\
                fn main() {{ print(empty[E]() == val[E](), S(num: 1).num, F.Empty == F.Empty) }}\n"
            );
            let error = error_in(&src);
            assert!(
                error.contains(&format!("line {line} ")),
                "{declared}: {error}"
            );
            // A field of a struct can't be meant there.
            let src = src.replace('|', "").replace("S { num", "S { |num");
            assert_eq!(error_in(&src), "", "{declared}");
        }
        let src = "enum E { |Empty, Val }\nenum F { Empty, Other }\n\
            fn f[T](x: &T) -> bool { return when x { Empty { true } _ { false } } }\n\
            fn main() { print(f(&E.Empty), f(&F.Empty)) }\n";
        assert!(error_in(src).contains("`Empty` line 3"));
        // Only one enum has a `Val`, so that one can be renamed everywhere.
        let src = src
            .replace('|', "")
            .replace("Val }", "|Val }")
            .replace("Empty {", "Val {");
        assert_eq!(error_in(&src.replace("f(&F.Empty)", "true")), "");
        // Another function with a parameter of that name is fine.
        assert_eq!(error("other(by", "other(|by"), "");
    }

    /// A name that is still being declared can be the same as a function that already exists.
    #[test]
    fn unfinished_declarations_are_not_calls() {
        let help = |src: &str| {
            let result = ask(src, "signatureHelp", Vec::new()).get("result").clone();
            let first = result.get("signatures").as_arr().first().cloned();
            first.and_then(|s| s.get("label").as_str().map(String::from))
        };
        let first = "fn first[T](xs: &[T]) -> &T? { return xs.get(0) }\n\n";
        for src in [
            "fn print(|",
            "fn print(|) {}",
            "fn str(a: int, |",
            "fn first[T](|",
            "struct Extra {\n    fn first[T](|\n}",
            "enum E { print(|",
            "enum E {\n    A(n: int)\n    first(|\n}",
            "enum E[T] { first(|",
        ] {
            assert_eq!(help(&format!("{first}{src}")), None, "{src}");
        }
        // Inside a body, even one in an enum, it's a call again.
        for src in [
            "fn main() { print(|",
            "enum E {\n    A\n\n    fn f(&self) { print(|",
            "enum E {\n    A\n\n    fn f(&self) -> E { print(|",
            "enum E { A }\n\nfn main(e: E) {\n    when e {\n        A { print(|",
        ] {
            let found = help(&format!("{first}{src}"));
            assert_eq!(found.as_deref(), Some("print(...)"), "{src}");
        }
        assert_eq!(hover("fn pri|nt("), "");
        assert!(hover("enum E { pri|nt(").contains("E.print"));
        assert!(hover("fn main() { pri|nt(").contains("print(...)"));
    }

    /// While someone is typing a call, only its name says what it means.
    #[test]
    fn hover_on_a_call_that_is_not_finished() {
        const OWN: &str = "/// My own.\nfn replace(text: &str) -> bool { return text == \"\" }\nfn assert(n: int) { print(n) }\nfn inc(n: int) -> int { return n + 1 }\n";
        for (call, want) in [
            ("repl|ace(\"hi\"", "fn replace(text: &str) -> bool"),
            ("ass|ert(1", "fn assert(n: int)"),
            ("in|c(in", "fn inc(n: int) -> int"),
            ("pri|nt(in", "print(...)"),
        ] {
            // The end of the function can be missing too.
            for end in ["", "\n}\n", "\n}\n\nfn next() {}\n"] {
                let src = format!("{OWN}fn main() {{\n    let _x = {call}{end}");
                let shown = hover(&src);
                assert!(shown.contains(&format!("\n{want}\n")), "{src}: {shown}");
                assert_eq!(shown.contains("My own."), call.contains("ace"), "{src}");
            }
        }
        // A finished call and one that isn't show the same.
        let file = |end: &str| format!("{OWN}fn main() {{ let _x = repl|ace(\"hi\"{end}");
        assert_eq!(hover(&file("")), hover(&file(") }")));

        // Something else has the name here. The last function doesn't have an end yet.
        for src in [
            "fn main() {\n    let replace = inc\n    let y = repl|ace(5",
            "fn main() {\n    let replace = inc\n    let y = repl|ace(5\n}\n",
            "fn main(replace: fn(int) -> int) {\n    let y = repl|ace(5",
            "fn main() {\n    for assert in [inc] {\n        ass|ert(5",
        ] {
            let shown = hover(src);
            let own = ["", "```kraken\nlet replace\n```"];
            assert!(own.contains(&&shown[..]), "{src}: {shown}");
            // The same goes for the help with its arguments.
            let (before, after) = src.split_once('|').expect("a cursor");
            let marked = format!("{before}{}", after.replacen('(', "(|", 1));
            let help = ask(&marked, "signatureHelp", Vec::new());
            let help = format!("{:?}", help.get("result"));
            assert!(!help.contains("value: T"), "{src}: {help}");
        }
        // A function that calls itself before it is finished.
        for rest in [
            "return repl|ace(n - 1",
            "if n > 0 {\n        return repl|ace(",
        ] {
            let shown = hover(&format!("fn replace(n: int) -> int {{\n    {rest}"));
            assert_eq!(shown, "```kraken\nfn replace(n: int) -> int\n```", "{rest}");
        }
        // The variable is only there in its own function.
        let src = "fn f() { let replace = 1 print(replace) }\nfn main() {\n    let y = repl|ace(5";
        assert!(hover(src).contains("replace(place: &mut T, value: T) -> T"));

        let util = "/// From util.\npub fn replace(text: &str) -> bool { return text == \"\" }\n";
        for (import, name) in [
            ("import { replace } from \"util\"", "replace"),
            ("import { replace as assert } from \"util\"", "assert"),
        ] {
            let hover = |end: &str| {
                let main = format!("{import}\n\nfn main() {{\n    let x = {name}(\"hi\"{end}");
                let server = &mut opened(&[("main.kr", &main), ("util.kr", util)]);
                let reply = ask_in(server, "main.kr", ("let x = ", name), "hover", &[]);
                let text = reply.get("result").get("contents").get("value").clone();
                text.as_str().expect("something to show").to_string()
            };
            let shown = hover("");
            assert!(
                shown.contains(&format!("fn {name}(text: &str) -> bool")),
                "{shown}"
            );
            assert!(shown.contains("From util."), "{shown}");
            assert_eq!(shown, hover(")\n    print(x)\n}\n"));
        }
    }
}
