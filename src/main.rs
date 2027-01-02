mod analysis;
mod arm_numbers;
mod ast;
mod c_code;
mod c_reach;
mod c_results;
mod cache;
mod calls;
mod checker;
mod clang;
mod closure_versions;
mod closures_here;
mod codegen_c;
mod cpu;
mod crashes;
mod cuts;
mod dependencies;
mod diagnostics;
mod docs;
mod doctor;
mod divisors;
mod examples;
mod fixed_tables;
mod format;
mod git;
mod handed_on;
mod index;
mod ir;
mod joined;
mod json;
mod kept_blocks;
mod kept_branches;
mod lexer;
mod libraries;
#[cfg(test)]
#[path = "../tests/common/limit.rs"]
mod limit;
mod lint;
mod lock;
mod lsp;
mod lsp_update;
mod manifest;
mod modules;
mod names;
mod objects;
mod parallel_build;
mod parser;
mod parts;
mod placement;
mod radix_sort;
mod reach;
mod releases;
mod runtime;
mod scaffold;
mod sha256;
mod slips;
mod span;
mod start_values;
mod stdlib;
mod store;
mod test_runner;
mod token;
mod types;
mod unused;
mod versions;

use std::collections::HashSet;
use std::env;
use std::fs;
use std::io::{self, IsTerminal, Read, Write};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{self, Command};
use std::thread;

use crate::cpu::Cpu;
use crate::diagnostics::{ColorMode, ErrorFormat, Failure, WHO_KILLS, how_stopped, suggest_similar, to_json, why};
use crate::json::Json;
use crate::lint::Severity;
use crate::manifest::Manifest;
use crate::span::{Diagnostic, SourceFile};

/// A sum of thousands of parts is as deep as it is long, and the compiler goes that deep. This much is only
/// set aside, and not used until something needs it. The longest sum that is allowed (3,500 parts) needs about 20 MB.
/// Without optimization, as in our tests, each step needs about four times as much.
const STACK_SIZE: usize = if cfg!(debug_assertions) { 256 } else { 64 } * 1024 * 1024;

fn main() {
    // It keeps the usual name, which is in the message when the compiler itself crashes.
    let compiler = thread::Builder::new().name("main".into()).stack_size(STACK_SIZE);
    match compiler.spawn(run_command) {
        Ok(compiler) => {
            if compiler.join().is_err() {
                process::exit(101);
            }
        }
        // The usual stack is enough for most programs.
        Err(_) => run_command(),
    }
}

/// A command, for `--help` and after a mistake.
struct Usage {
    name: &'static str,
    text: &'static str,
    options: &'static [&'static str],
}

const COMMANDS: [Usage; 20] = [
    Usage { name: "new", text: "usage: kraken new <name>", options: &[] },
    Usage { name: "docs", text: "usage: kraken docs [<name>] [--page [<page>]]\n       kraken docs --html\n       kraken docs --json [--packs <file>]", options: &["--page", "--html", "--json", "--packs"] },
    Usage { name: "lex", text: "usage: kraken lex <file.kr>", options: &[] },
    Usage { name: "ast", text: "usage: kraken ast <file.kr>", options: &[] },
    Usage {
        name: "check",
        text: "usage: kraken check [file.kr] [--error-format=human|json]",
        options: &["--error-format"],
    },
    Usage { name: "ir", text: "usage: kraken ir <file.kr>", options: &[] },
    Usage { name: "emit-c", text: "usage: kraken emit-c <file.kr>", options: &[] },
    Usage {
        name: "build",
        text: "usage: kraken build [file.kr] [-o <bin>] [--debug | --release] [--cpu=native|<name>] [--overflow=auto|check|wrap] [--error-format=human|json]",
        options: &["-o", "--debug", "--release", "--cpu", "--overflow", "--error-format"],
    },
    Usage {
        name: "run",
        text: "usage: kraken run [file.kr] [--debug | --release] [--cpu=native|<name>] [--overflow=auto|check|wrap] [-- <args>...]",
        options: &["--debug", "--release", "--cpu", "--overflow"],
    },
    Usage {
        name: "test",
        text: "usage: kraken test [paths] [--filter <pattern>] [--exact] [--debug | --release]",
        options: &["--filter", "--exact", "--debug", "--release"],
    },
    Usage {
        name: "fmt",
        text: "usage: kraken fmt [paths] [--check] [--stdin]",
        options: &["--check", "--stdin"],
    },
    Usage {
        name: "lint",
        text: "usage: kraken lint [paths] [--fix] [--error-format=human|json]",
        options: &["--fix", "--error-format"],
    },
    Usage { name: "search", text: "usage: kraken search [<words>]", options: &[] },
    Usage { name: "publish", text: "usage: kraken publish", options: &[] },
    Usage { name: "add", text: "usage: kraken add [<address>[@<version>] | <folder>] [--as <name>] [--allow <kinds>]", options: &["--as", "--allow"] },
    Usage { name: "remove", text: "usage: kraken remove <library>... [--allow <kinds>]", options: &["--allow"] },
    Usage { name: "update", text: "usage: kraken update [<library>...] [--allow <kinds>]", options: &["--allow"] },
    Usage { name: "reach", text: "usage: kraken reach [file.kr]", options: &[] },
    Usage { name: "lsp", text: "usage: kraken lsp", options: &[] },
    Usage { name: "doctor", text: "usage: kraken doctor", options: &[] },
];

/// The version and the commit that this compiler was built from: `0.2.0 (d9cdaff0, 2026-12-27)`.
const VERSION: &str = kraken_version::version!();

const HELP: &str = concat!(
    "kraken ",
    env!("CARGO_PKG_VERSION"),
    "
usage:
  kraken new <name>                create a new Kraken project
  kraken docs [name]               look something up, such as `kraken docs split` (without a name: the language on one page)
  kraken lex <file.kr>             tokenize a Kraken source file
  kraken ast <file.kr>             parse and print the AST
  kraken check [file.kr]           type-check and safety-check a project or source file
  kraken ir <file.kr>              lower to Middle IR (kIR) and print
  kraken emit-c <file.kr>          generate C11 source to stdout
  kraken build [file.kr] [-o bin]  compile to a native executable (--debug / --release, --cpu=native, --overflow=auto|check|wrap)
  kraken run [file.kr] [-- args]   compile and run immediately (--debug / --release, --cpu=native, --overflow=auto|check|wrap)
  kraken test [paths]              run test blocks, and check the examples of a library (--filter <pat>, --exact, --debug)
  kraken fmt [paths]               format files in place (--check, --stdin)
  kraken lint [paths]              find mistakes and untidy code (--fix)
  kraken search [words]            find a library in the list at kraken.thesunset.live/packages
  kraken publish                   put your library into that list, or a new version of it
  kraken add [library]             add a library, such as example.com/ada/colors, or write `kraken.lock` after a change
  kraken remove <library>          remove a library
  kraken update [library]          take the newest version of a library, or show what is new
  kraken reach [file.kr]           show what can use files, the network, other programs or C code
  kraken lsp                       start the language server (editors run this)
  kraken doctor                    check your installation, clang, and standard library
  kraken --version                 print the compiler version

Inside a project (with `kraken.toml`), `check`, `build`, `run`, `test`, `fmt`, `lint`, and `reach` work without a path.
`check`, `build`, and `lint` also take `--error-format=human|json`.
"
);

fn usage_of(command: &str) -> &'static str {
    COMMANDS.iter().find(|known| known.name == command).map_or("", |known| known.text)
}

fn run_command() {
    let args: Vec<String> = env::args().collect();
    let Some(command) = args.get(1) else {
        eprint!("{HELP}");
        process::exit(1);
    };
    let args = &args[2..];
    // What comes after `--` is for the program, also if it is one of our options.
    let (args, for_program) = match args.iter().position(|arg| arg == "--") {
        Some(end) if command == "run" => (&args[..end], &args[end + 1..]),
        _ => (args, &[][..]),
    };
    // `kraken test` looks for it by itself, because the pattern after `--filter` can be anything.
    if !["lsp", "doctor", "fmt", "docs"].contains(&&command[..]) {
        releases::allow_downloads();
    }
    let asks_for_help = command != "test" && args.iter().any(|arg| arg == "-h" || arg == "--help");
    if asks_for_help && !usage_of(command).is_empty() {
        print_usage(command);
        return;
    }

    match command.as_str() {
        "lex" => run_lex(only_file(command, args)),
        "ast" => run_ast(only_file(command, args)),
        "check" => run_check(args),
        "ir" => run_ir(only_file(command, args)),
        "emit-c" => run_emit_c(only_file(command, args)),
        "new" => process::exit(scaffold::run(args)),
        "docs" => run_docs(args),
        "add" | "remove" | "update" => run_change(command, args),
        "search" | "publish" => run_index(command, args),
        "build" => run_build(args),
        "run" => run_exec(args, for_program),
        "test" => test_runner::run(&with_project_folder(args)),
        "fmt" => run_fmt(args),
        "lint" => run_lint(args),
        "reach" => run_reach(args),
        "lsp" => process::exit(lsp::run(args)),
        "doctor" => {
            if let Some(option) = args.iter().find(|arg| arg.starts_with('-')) {
                stop(unknown_option(command, option));
            }
            if !args.is_empty() {
                eprintln!("{}", usage_of(command));
                process::exit(1);
            }
            process::exit(doctor::run());
        }
        "-V" | "--version" => println!("kraken {VERSION}"),
        // The reader may close early, as `head` does. The same goes for `print_usage` and `run_docs`.
        "-h" | "--help" | "help" => drop(io::stdout().write_all(HELP.as_bytes())),
        other => stop(unknown_command(other)),
    }
}

fn run_docs(args: &[String]) {
    if args.iter().any(|arg| arg == "--html") {
        if args.len() > 1 {
            usage("docs");
        }
        releases::allow_downloads();
        let first = docs::pages::write(&open_project("docs", ErrorFormat::Human)).unwrap_or_else(|problem| stop_at(&problem, ErrorFormat::Human));
        let _ = writeln!(io::stdout(), "{}", first.display());
        return;
    }
    if args.iter().any(|arg| arg == "--json" || arg == "--packs") {
        // This is for programs, so it takes nothing else.
        let json = match &args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
            ["--json"] => docs::package::in_folder(&open_project("docs", ErrorFormat::Human)),
            ["--json", "--packs", file] => docs::package::in_packs(file),
            _ => usage("docs"),
        };
        let json = json.unwrap_or_else(|problem| stop_at(&problem, ErrorFormat::Human));
        drop(io::stdout().write_all(json.as_bytes()));
        return;
    }
    if let Some(option) = args.iter().find(|arg| arg.starts_with("--") && *arg != "--page") {
        stop(unknown_option("docs", option));
    }
    match docs::run(args) {
        Ok(text) => drop(io::stdout().write_all(text.as_bytes())),
        Err(failure) => stop(failure),
    }
}

/// `kraken search postgres` and `kraken publish`.
fn run_index(command: &str, args: &[String]) {
    if let Some(option) = args.iter().find(|arg| arg.starts_with('-')) {
        stop(unknown_option(command, option));
    }
    let said = match command {
        "search" => index::search(args).unwrap_or_else(|why| stop(Failure::new("no-answer", why))),
        _ if !args.is_empty() => usage(command),
        _ => index::publish(&open_project(command, ErrorFormat::Human)).unwrap_or_else(|problem| stop_at(&problem, ErrorFormat::Human)),
    };
    drop(io::stdout().write_all(said.as_bytes()));
}

pub fn print_usage(command: &str) {
    let _ = writeln!(io::stdout(), "{}", usage_of(command));
}

fn unknown_command(name: &str) -> Failure {
    let is_option = name.starts_with('-');
    let found = match is_option {
        true => Failure::new("unknown-option", format!("unknown option `{name}`")),
        false => Failure::new("unknown-command", format!("unknown command `{name}`")),
    };
    if !is_option && name.ends_with(".kr") {
        return found.with_help(format!("run `kraken run {name}` to compile and run it"));
    }
    let similar = match name {
        "version" => Some("--version".to_string()),
        _ if is_option => suggest_similar(name, ["--version", "-V", "--help", "-h"]),
        _ => suggest_similar(name, COMMANDS.iter().map(|known| known.name).chain(["help"])),
    };
    found.with_help(match similar {
        Some(better) => format!("did you mean `{better}`?"),
        None if is_option => "run `kraken --help` to see available commands and options".to_string(),
        None => "run `kraken --help` to see available commands".to_string(),
    })
}

/// The error for an option that `command` doesn't have.
pub fn unknown_option(command: &str, option: &str) -> Failure {
    let found = Failure::new("unknown-option", format!("unknown option `{option}`"));
    let known = COMMANDS.iter().find(|known| known.name == command).map_or(&[][..], |known| known.options);
    let name = option.split('=').next().unwrap_or(option);
    match suggest_similar(name, known.iter().copied().chain(["--help"])) {
        Some(better) => found.with_help(format!("did you mean `{better}`?")),
        None if command == "run" => {
            found.with_help("to pass options to the program, put `--` before them").with_usage(usage_of(command))
        }
        None => found.with_usage(usage_of(command)),
    }
}

fn too_many_files(command: &str) -> Failure {
    let found = Failure::new("too-many-arguments", "expected a single source file").with_usage(usage_of(command));
    match command {
        "run" => found.with_help("to pass arguments to the program, put `--` before them"),
        _ => found,
    }
}

/// The file for a command that takes exactly one, and no options.
fn only_file<'a>(command: &str, args: &'a [String]) -> &'a str {
    if let Some(option) = args.iter().find(|arg| arg.starts_with('-')) {
        stop(unknown_option(command, option));
    }
    match args {
        [file] => file,
        [] => {
            eprintln!("{}", usage_of(command));
            process::exit(1);
        }
        _ => stop(too_many_files(command)),
    }
}

/// Says what went wrong, and stops.
fn stop(failure: Failure) -> ! {
    eprint!("{}", failure.render());
    process::exit(1)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OverflowMode {
    Auto,
    Check,
    Wrap,
}

impl OverflowMode {
    fn parse(s: &str) -> Result<Self, String> {
        match s {
            "auto" => Ok(Self::Auto),
            "check" => Ok(Self::Check),
            "wrap" => Ok(Self::Wrap),
            other => Err(format!(
                "invalid overflow mode `{other}` (expected `auto`, `check`, or `wrap`)"
            )),
        }
    }

    fn should_check(self, release: bool) -> bool {
        match self {
            Self::Auto => !release,
            Self::Check => true,
            Self::Wrap => false,
        }
    }
}

fn read_source(path: &str) -> SourceFile {
    match fs::read_to_string(path) {
        Ok(s) => SourceFile::new(path, s),
        Err(err) => stop(Failure::unreadable(path, &err)),
    }
}

fn print_errors(errors: &[Diagnostic], file: &SourceFile) {
    let style = ColorMode::Auto.style(io::stderr().is_terminal());
    for error in errors {
        eprintln!("{}\n", error.render_with(file, &style));
    }
}

fn write_stdout_line(out: &mut impl Write, line: &str) -> bool {
    match writeln!(out, "{line}") {
        Ok(()) => true,
        Err(err) if err.kind() == io::ErrorKind::BrokenPipe => false,
        Err(err) => {
            stop(Failure::new("unwritable-output", format!("could not write output: {}", why(&err))));
        }
    }
}

fn run_lex(path: &str) {
    let file = read_source(path);
    match lexer::lex(&file.src) {
        Ok(tokens) => {
            let mut out = io::stdout().lock();
            for tok in tokens {
                let (line, col) = file.line_col(tok.span.start);
                if !write_stdout_line(&mut out, &format!("{line:>4}:{col:<4} {}", tok.kind)) {
                    break;
                }
            }
        }
        Err(diagnostics) => {
            print_errors(&diagnostics, &file);
            process::exit(1);
        }
    }
}

fn run_ast(path: &str) {
    let file = read_source(path);
    let tokens = match lexer::lex(&file.src) {
        Ok(t) => t,
        Err(diagnostics) => {
            print_errors(&diagnostics, &file);
            process::exit(1);
        }
    };

    match parser::parse(&tokens) {
        Ok(program) => {
            let mut out = io::stdout().lock();
            for line in program.format_tree().lines() {
                if !write_stdout_line(&mut out, line) {
                    break;
                }
            }
        }
        Err(diagnostics) => {
            print_errors(&diagnostics, &file);
            process::exit(1);
        }
    }
}

/// The value of `--error-format` if that is the option at `args[*i]`. Moves `i` behind it.
fn error_format(args: &[String], i: &mut usize) -> Option<ErrorFormat> {
    let value = match args[*i].strip_prefix("--error-format")? {
        "" => {
            *i += 1;
            args.get(*i).map(String::as_str).unwrap_or_else(|| {
                stop(Failure::new("missing-value", "`--error-format` requires a format (`human` or `json`)"))
            })
        }
        value => value.strip_prefix('=')?,
    };
    *i += 1;
    Some(ErrorFormat::parse(value).unwrap_or_else(|err| stop(Failure::new("invalid-value", err))))
}

/// The value of `--overflow` if that is the option at `args[*i]`. Moves `i` behind it.
fn overflow_mode(args: &[String], i: &mut usize) -> Option<OverflowMode> {
    let value = match args[*i].strip_prefix("--overflow")? {
        "" => {
            *i += 1;
            args.get(*i).map(String::as_str).unwrap_or_else(|| {
                stop(Failure::new("missing-value", "`--overflow` requires a mode (`auto`, `check`, or `wrap`)"))
            })
        }
        value => value.strip_prefix('=')?,
    };
    *i += 1;
    Some(OverflowMode::parse(value).unwrap_or_else(|err| stop(Failure::new("invalid-value", err))))
}

/// The value of `--cpu` if that is the option at `args[*i]`. Moves `i` behind it.
fn cpu_name<'a>(args: &'a [String], i: &mut usize) -> Option<&'a str> {
    let value = match args[*i].strip_prefix("--cpu")? {
        "" => {
            *i += 1;
            args.get(*i).map_or("", String::as_str)
        }
        value => value.strip_prefix('=')?,
    };
    *i += 1;
    if value.is_empty() {
        stop(Failure::new("missing-value", "`--cpu` requires the name of a processor, or `native` for this one"));
    }
    Some(value)
}

/// The processor to build for. It decides how fast the code can be, so a debug build has none.
fn cpu_for(name: Option<&str>, release: bool) -> Result<Cpu, Failure> {
    match name {
        None => Ok(Cpu::default()),
        Some(_) if !release => {
            let found = Failure::new("cpu-in-debug-build", "`--cpu` only works for a release build");
            Err(found.with_help("leave out `--debug` or `--cpu`"))
        }
        Some(name) => Cpu::named(name),
    }
}

/// Ignores errors, because the reader may close early, as `head` does.
fn print_json(found: Vec<Json>) {
    let _ = writeln!(io::stdout(), "{}", Json::Arr(found));
}

/// Says what went wrong, and stops.
fn fail(format: ErrorFormat, failure: Failure) -> ! {
    match format {
        ErrorFormat::Human => stop(failure),
        ErrorFormat::Json => print_json(vec![failure.to_json()]),
    }
    process::exit(1)
}

/// The project that the current folder is in, for a command without a file. Stops if there is none, or if
/// something is wrong with its `kraken.toml`.
fn open_project(command: &str, format: ErrorFormat) -> Manifest {
    let Some(root) = manifest::find_root() else {
        // These never take a file.
        let no_file = if ["add", "remove", "update"].contains(&command) { "" } else { "no file was given, and " };
        let message = format!("{no_file}no `kraken.toml` was found in this folder or any parent folder");
        fail(format, Failure::new("no-project", message).with_usage(usage_of(command)));
    };
    let project = manifest::load(root).unwrap_or_else(|problem| stop_at(&problem, format));
    // Whoever writes a library sees here what would be refused in a program that uses it.
    if project.entry.is_none()
        && let Err(problem) = libraries::check(&project)
    {
        stop_at(&problem, format);
    }
    project
}

/// `kraken add example.com/ada/colors`, or only `kraken add` after a change in `kraken.toml`. `kraken remove colors`.
/// `kraken update colors`, or only `kraken update` to see what is new.
fn run_change(command: &str, args: &[String]) {
    let (mut names, mut word, mut kinds) = (Vec::new(), None, Vec::new());
    let mut typed = format!("kraken {command}");
    let mut left = args.iter();
    while let Some(arg) = left.next() {
        let (option, value) = arg.split_once('=').map_or((arg.as_str(), None), |(option, value)| (option, Some(value.to_string())));
        let mut value = || value.clone().or_else(|| left.next().cloned()).unwrap_or_else(|| usage(command));
        match option {
            "--allow" => kinds.extend(kinds_in(&value())),
            // One library has one name.
            "--as" if word.is_some() => usage(command),
            "--as" if command == "add" => {
                let value = value();
                typed += &format!(" --as {value}");
                word = Some(value);
            }
            _ if arg.starts_with('-') => stop(unknown_option(command, arg)),
            _ => {
                typed += &format!(" {arg}");
                if !names.contains(arg) {
                    names.push(arg.clone());
                }
            }
        }
    }
    let is_wrong = match command {
        "add" => names.len() > 1 || names.is_empty() && word.is_some(),
        "remove" => names.is_empty(),
        // This only shows something.
        _ => names.is_empty() && !kinds.is_empty(),
    };
    if is_wrong {
        usage(command);
    }
    let is_there = io::stdin().is_terminal() && io::stderr().is_terminal();
    let allowed = releases::Allowed { kinds, command: typed, ask: is_there.then_some(ask) };
    let project = open_project(command, ErrorFormat::Human);
    print_changes(match (command, &names[..]) {
        ("add", [library, ..]) => dependencies::add(&project, library, word.as_deref(), &allowed),
        ("add", _) => dependencies::lock(&project, &allowed),
        ("remove", _) => dependencies::remove(&project, &names, &allowed),
        (_, []) => dependencies::news(&project),
        _ => dependencies::update(&project, &names, &allowed),
    });
}

/// Asks a question at the terminal. Everything except `y` and `yes` is a no.
fn ask(question: &str) -> bool {
    eprint!("{question} [y/N] ");
    let mut answer = String::new();
    let _ = io::stdin().read_line(&mut answer);
    matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

/// What stands after `--allow`, such as `files,net`.
fn kinds_in(words: &str) -> Vec<reach::Kind> {
    let kind = |word: &str| {
        reach::Kind::from_word(word.trim()).unwrap_or_else(|| {
            let all: Vec<&str> = reach::Kind::ALL.into_iter().map(reach::Kind::word).collect();
            let message = format!("`{word}` is nothing that a library can reach");
            stop(Failure::new("invalid-value", message).with_help(format!("after `--allow`, write one or more of `{}`", all.join(","))))
        })
    };
    words.split(',').map(kind).collect()
}

fn print_changes(said: Result<Vec<String>, manifest::Problem>) {
    let said = said.unwrap_or_else(|problem| stop_at(&problem, ErrorFormat::Human));
    // Ignored, because the reader may close early, as `head` does.
    let _ = said.iter().try_for_each(|line| writeln!(io::stdout(), "{line}"));
}

fn usage(command: &str) -> ! {
    eprintln!("{}", usage_of(command));
    process::exit(1)
}

/// Says what is wrong with a project, and stops.
fn stop_at(problem: &manifest::Problem, format: ErrorFormat) -> ! {
    match format {
        ErrorFormat::Human => eprint!("{}", problem.render(&ColorMode::Auto.style(io::stderr().is_terminal()))),
        ErrorFormat::Json => print_json(problem.to_json()),
    }
    process::exit(1)
}

/// The file with `fn main` of a project. Stops if it is a library.
fn entry_of(project: &Manifest, command: &str, format: ErrorFormat) -> String {
    let Some(entry) = &project.entry else {
        let message = format!("`{}` is a library, so there is no program to {command}", project.name);
        let help = "use `kraken check` or `kraken test`, or write a program in `src/main.kr`";
        fail(format, Failure::new("no-program", message).with_help(help));
    };
    entry.display().to_string()
}

/// The arguments of `kraken test`, with the folder of the project if they don't name a path.
fn with_project_folder(args: &[String]) -> Vec<String> {
    let mut args = args.to_vec();
    let is_pattern = |i: usize| i > 0 && matches!(args[i - 1].as_str(), "--filter" | "-f");
    let has_path = (0..args.len()).any(|i| !args[i].starts_with('-') && !is_pattern(i));
    if !has_path {
        args.extend(project_folder());
    }
    args
}

/// The folder of the project, or nothing if that is the current folder or there is no project. Both of these
/// are what the commands use anyway.
fn project_folder() -> Option<String> {
    let root = manifest::find_root()?.display().to_string();
    (!root.is_empty()).then_some(root)
}

/// Loads and checks a file with everything it imports. Prints the mistakes and stops if there are any.
///
/// `manifest` is the project of the file, if it was opened already.
fn check_program(path: &str, manifest: Option<&Manifest>, format: ErrorFormat) -> (ast::Program, types::TypeRegistry, modules::Project) {
    let project = modules::load_program(Path::new(path), manifest);
    let project = project.unwrap_or_else(|err| fail(format, Failure::unreadable(path, &err)));
    // One file of a library is refused for the same reasons as all of them.
    if project.own_name.is_some()
        && let Some(Ok(library)) = manifest::root_of(Path::new(path)).map(manifest::load)
        && let Err(problem) = libraries::check(&library)
    {
        stop_at(&problem, format);
    }
    check_loaded(project, format)
}

fn check_loaded(project: modules::Project, format: ErrorFormat) -> (ast::Program, types::TypeRegistry, modules::Project) {
    if let Some(problem) = &project.library_problem {
        stop_at(problem, format);
    }
    let style = ColorMode::Auto.style(io::stderr().is_terminal());
    let stop_after = |errors: &[&Diagnostic]| {
        if errors.is_empty() {
            return;
        }
        match format {
            ErrorFormat::Human => {
                for error in errors {
                    eprintln!("{}\n", project.render_with(error, &style));
                }
            }
            ErrorFormat::Json => {
                let all = errors.iter().map(|error| to_json(error, Severity::Error, None, &project));
                print_json(all.collect());
            }
        }
        process::exit(1);
    };
    stop_after(&project.errors().collect::<Vec<_>>());
    let (program, registry, errors) = project.check();
    stop_after(&errors.iter().collect::<Vec<_>>());
    (program, registry, project)
}

fn run_check(args: &[String]) {
    let mut input: Option<&str> = None;
    let mut format = ErrorFormat::Human;
    let mut i = 0;
    while i < args.len() {
        if let Some(value) = error_format(args, &mut i) {
            format = value;
            continue;
        }
        if args[i].starts_with('-') {
            stop(unknown_option("check", &args[i]));
        }
        if input.replace(&args[i]).is_some() {
            stop(too_many_files("check"));
        }
        i += 1;
    }
    let project = if input.is_none() { Some(open_project("check", format)) } else { None };
    let (path, registry) = match project.as_ref().filter(|project| project.entry.is_none()) {
        // All files of a library count, because nothing has to import them.
        Some(library) => {
            let first = libraries::first_file(library).unwrap_or_default();
            let all = modules::load_all(&first, &modules::Unsaved::new());
            let all = all.unwrap_or_else(|err| fail(format, Failure::unreadable(&first.display().to_string(), &err)));
            (library.top.display().to_string(), check_loaded(all, format).1)
        }
        None => {
            let entry = project.as_ref().map(|project| entry_of(project, "check", format));
            let path = entry.or(input.map(str::to_string)).unwrap_or_default();
            let registry = check_program(&path, project.as_ref(), format).1;
            (path, registry)
        }
    };
    if format == ErrorFormat::Json {
        print_json(Vec::new());
        return;
    }
    println!(
        "ok: {path} ({}, {}, {})",
        count(registry.structs.len(), "struct"),
        count(registry.enums.len(), "enum"),
        count(registry.functions.len(), "function")
    );
}

/// Shows what each module of a program, and each library, can reach outside of it. A library that is opened itself is
/// one part, as in a program that uses it.
fn run_reach(args: &[String]) {
    let given = (!args.is_empty()).then(|| PathBuf::from(only_file("reach", args)));
    // A list with a gap is no list, so a mistake in `kraken.toml` ends this.
    let manifest = match &given {
        None => Some(open_project("reach", ErrorFormat::Human)),
        Some(path) => manifest::root_of(path)
            .map(|root| manifest::load(root).unwrap_or_else(|problem| stop_at(&problem, ErrorFormat::Human))),
    };
    // In a project, every file counts. A single program can lie next to others that have nothing to do with it.
    let load = if manifest.is_some() { modules::load_with_libraries } else { modules::load };
    let open = |path: &Path| match load(path, &modules::Unsaved::new()) {
        Ok(project) => project,
        Err(err) => stop(Failure::unreadable(&path.display().to_string(), &err)),
    };
    let has = |project: &modules::Project, file: &Path| {
        file.canonicalize().is_ok_and(|file| project.files.iter().any(|f| f.path.canonicalize().is_ok_and(|path| path == file)))
    };
    let start = manifest.as_ref().and_then(|manifest| manifest.entry.clone().or_else(|| libraries::first_file(manifest)));
    // The list is the same for every file of a project. An example or another `main.kr` in it is a program of its own.
    let project = match (start.map(|start| open(&start)), &given) {
        (Some(project), None) => project,
        (Some(project), Some(given)) if has(&project, given) => project,
        (_, given) => open(given.as_deref().unwrap_or(Path::new(""))),
    };
    if let Some(problem) = &project.library_problem {
        stop_at(problem, ErrorFormat::Human);
    }
    let settings = manifest.map(|manifest| manifest.c).unwrap_or_default();
    match reach::of(&project, &settings) {
        Ok(lists) => print!("{}", reach::render(&lists, &project)),
        Err(mistakes) => {
            let style = ColorMode::Auto.style(io::stderr().is_terminal());
            mistakes.iter().for_each(|mistake| eprintln!("{}\n", project.render_with(mistake, &style)));
            process::exit(1);
        }
    }
}

fn run_ir(path: &str) {
    let (module, ..) = compile_to_ir(path, None, true, ErrorFormat::Human);
    let mut out = io::stdout().lock();
    for line in module.format_ir().lines() {
        if !write_stdout_line(&mut out, line) {
            break;
        }
    }
}

fn compile_to_ir(
    path: &str,
    manifest: Option<&Manifest>,
    release: bool,
    format: ErrorFormat,
) -> (ir::IrModule, types::TypeRegistry, modules::Project) {
    let (program, registry, project) = check_program(path, manifest, format);
    let (module, registry) = lower_checked(path, &program, registry, &project, release, format).unwrap_or_else(|| {
        let (program, registry, _) = project.check_all();
        let lowered = lower_checked(path, &program, registry, &project, release, format);
        lowered.expect("all functions were checked")
    });
    (module, registry, project)
}

/// What a program does, without the parts of the standard library that it never uses. `None` if it uses a function that
/// wasn't checked.
fn lower_checked(
    path: &str,
    program: &ast::Program,
    mut registry: types::TypeRegistry,
    project: &modules::Project,
    release: bool,
    format: ErrorFormat,
) -> Option<(ir::IrModule, types::TypeRegistry)> {
    c_code::ask(project, &mut registry, release).unwrap_or_else(|problem| stop_at_c(&problem, project, format));
    let mut module = ir::lower(program, &registry);
    module.sources = project.shown_sources();
    if let Err(errs) = ir::verify(&module) {
        let failure = |e| Failure::new("internal-error", format!("internal IR error: {e}")).in_file(path);
        let errs = errs.iter().map(failure);
        match format {
            ErrorFormat::Human => errs.for_each(|e| eprint!("{}", e.render())),
            ErrorFormat::Json => print_json(errs.map(|e| e.to_json()).collect()),
        }
        process::exit(1);
    }
    if !unused::remove_unused_std(&mut module, &registry) {
        return None;
    }
    closures_here::keep_here(&mut module, &registry);
    closure_versions::write_out(&mut module);
    Some((module, registry))
}

/// Builds the C code that a program uses. Prints the mistakes and stops if there are any.
fn build_c(
    project: &modules::Project,
    registry: &types::TypeRegistry,
    module: &mut ir::IrModule,
    release: bool,
    format: ErrorFormat,
) -> c_code::CParts {
    c_code::build(project, registry, module, release).unwrap_or_else(|problem| stop_at_c(&problem, project, format))
}

fn stop_at_c(problem: &c_code::Problem, project: &modules::Project, format: ErrorFormat) -> ! {
    match format {
        ErrorFormat::Human => {
            eprint!("{}", problem.render(project, &ColorMode::Auto.style(io::stderr().is_terminal())));
        }
        ErrorFormat::Json => print_json(problem.to_json(project)),
    }
    process::exit(1);
}

fn run_emit_c(path: &str) {
    let (module, registry, _) = compile_to_ir(path, None, true, ErrorFormat::Human);
    let c_src = codegen_c::emit_c(&module, &registry);
    let mut out = io::stdout().lock();
    let _ = out.write_all(c_src.as_bytes());
}

fn run_build(args: &[String]) {
    let mut input: Option<String> = None;
    let mut output: Option<PathBuf> = None;
    let mut release = true;
    let mut overflow = None;
    let mut cpu = None;
    let mut format = ErrorFormat::Human;

    let mut i = 0;
    while i < args.len() {
        if let Some(value) = error_format(args, &mut i) {
            format = value;
            continue;
        }
        if let Some(mode) = overflow_mode(args, &mut i) {
            overflow = Some(mode);
            continue;
        }
        if let Some(name) = cpu_name(args, &mut i) {
            cpu = Some(name);
            continue;
        }
        match args[i].as_str() {
            "-o" => {
                let Some(path) = args.get(i + 1).filter(|path| !path.is_empty()) else {
                    stop(Failure::new("missing-value", "`-o` requires an output path"));
                };
                output = Some(PathBuf::from(path));
                i += 2;
            }
            "--debug" => {
                release = false;
                i += 1;
            }
            "--release" => {
                release = true;
                i += 1;
            }
            flag if flag.starts_with('-') => {
                stop(unknown_option("build", flag));
            }
            path => {
                if input.is_some() {
                    stop(too_many_files("build"));
                }
                input = Some(path.to_string());
                i += 1;
            }
        }
    }

    let cpu = cpu_for(cpu, release).unwrap_or_else(|failure| fail(format, failure));
    let mut project = None;
    let path = input.unwrap_or_else(|| {
        entry_of(project.insert(open_project("build", format)), "build", format)
    });
    let overflow = overflow.or(project.as_ref().and_then(|p| p.overflow)).unwrap_or(OverflowMode::Auto);

    let (mut module, registry, source) = compile_to_ir(&path, project.as_ref(), release, format);
    if !module.functions.iter().any(|f| f.name == "main") {
        fail(format, no_main(&path));
    }
    let out_bin = output.unwrap_or_else(|| {
        if let Some(project) = &project {
            let folder = project.root.join("target");
            if let Err(err) = fs::create_dir_all(&folder) {
                let shown = folder.display().to_string();
                let message = format!("could not create `{shown}`: {}", why(&err));
                fail(format, Failure::new("unwritable-file", message).in_file(&shown));
            }
            return folder.join(&project.name);
        }
        let stem = Path::new(&path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("a.out");
        PathBuf::from(stem)
    });
    let same_file = match (fs::canonicalize(&path), fs::canonicalize(&out_bin)) {
        (Ok(a), Ok(b)) => a == b,
        _ => Path::new(&path) == out_bin.as_path(),
    };
    if same_file {
        let out = out_bin.display();
        let message = format!("output path `{out}` would overwrite source file `{path}` (pass `-o <output>`)");
        fail(format, Failure::new("output-path", message).in_file(&path));
    }
    if let Some(problem) = output_problem(&out_bin) {
        fail(format, problem.in_file(&path));
    }
    let c_parts = build_c(&source, &registry, &mut module, release, format);
    if let Err(err) = parallel_build::build_native(
        &module,
        &registry,
        &out_bin,
        release,
        overflow.should_check(release),
        false,
        false,
        &c_parts,
        &cpu,
    ) {
        fail(format, err.in_file(&path));
    }
    match format {
        ErrorFormat::Human => println!("built: {}", out_bin.display()),
        ErrorFormat::Json => print_json(Vec::new()),
    }
}

fn no_main(path: &str) -> Failure {
    Failure::new("no-main", format!("`{path}` has no `fn main()` entry point"))
        .with_help(format!("add `fn main() {{ ... }}`, or use `kraken check {path}` to check a library file"))
        .in_file(path)
}

/// Why no program can be written to `out`, if `clang` would only say so in its own words.
fn output_problem(out: &Path) -> Option<Failure> {
    let shown = out.display();
    if out.is_dir() {
        return Some(Failure::new("output-path", format!("output path `{shown}` is a folder, not a file")));
    }
    let parent = out.parent().filter(|parent| !parent.as_os_str().is_empty() && !parent.is_dir())?;
    // With `a/b/bin`, `a` can be a file.
    if let Some(file) = parent.ancestors().find(|folder| folder.is_file()) {
        let file = file.display();
        let message = format!("output path `{shown}` cannot be created because `{file}` is a file, not a folder");
        return Some(Failure::new("output-path", message));
    }
    let parent = parent.display();
    Some(
        Failure::new("output-path", format!("output folder `{parent}` does not exist"))
            .with_help(format!("create `{parent}` first, or pass a different path to `-o`")),
    )
}

/// Compiles a program and runs it with the arguments `for_program`.
fn run_exec(args: &[String], for_program: &[String]) {
    let mut input: Option<String> = None;
    let mut release = true;
    let mut overflow = None;
    let mut cpu = None;

    let mut i = 0;
    while i < args.len() {
        if let Some(mode) = overflow_mode(args, &mut i) {
            overflow = Some(mode);
            continue;
        }
        if let Some(name) = cpu_name(args, &mut i) {
            cpu = Some(name);
            continue;
        }
        match args[i].as_str() {
            "--debug" => {
                release = false;
                i += 1;
            }
            "--release" => {
                release = true;
                i += 1;
            }
            flag if flag.starts_with('-') => {
                stop(unknown_option("run", flag));
            }
            path => {
                if input.is_some() {
                    stop(too_many_files("run"));
                }
                input = Some(path.to_string());
                i += 1;
            }
        }
    }
    let cpu = cpu_for(cpu, release).unwrap_or_else(|failure| stop(failure));
    let mut project = None;
    let path = input.unwrap_or_else(|| {
        entry_of(project.insert(open_project("run", ErrorFormat::Human)), "run", ErrorFormat::Human)
    });
    let overflow = overflow.or(project.as_ref().and_then(|p| p.overflow)).unwrap_or(OverflowMode::Auto);
    let (mut module, registry, source) = compile_to_ir(&path, project.as_ref(), release, ErrorFormat::Human);
    if !module.functions.iter().any(|f| f.name == "main") {
        stop(no_main(&path));
    }
    let c_parts = build_c(&source, &registry, &mut module, release, ErrorFormat::Human);
    let pid = process::id();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_bin = env::temp_dir().join(format!("kraken_run_{pid}_{nanos}"));
    if let Err(err) = parallel_build::build_native(
        &module,
        &registry,
        &tmp_bin,
        release,
        overflow.should_check(release),
        false,
        false,
        &c_parts,
        &cpu,
    ) {
        stop(err);
    }
    let status = Command::new(&tmp_bin).args(for_program).status();
    let _ = fs::remove_file(&tmp_bin);
    match status {
        Ok(status) => {
            if let Some(why) = cpu.why_stopped(status) {
                stop(why);
            }
            // After a panic (6) the program has said why. With Ctrl+C (2), or if nobody reads the output any more (13), a shell
            // says nothing either.
            if let Some(how) = how_stopped(status).filter(|_| !matches!(status.signal(), Some(2 | 6 | 13))) {
                let failure = Failure::new("stopped", format!("the program was {how}"));
                stop(if status.signal() == Some(9) { failure.with_help(WHO_KILLS) } else { failure });
            }
            process::exit(status.code().unwrap_or(1));
        }
        Err(err) => {
            stop(Failure::new("cannot-run", format!("could not run compiled program: {}", why(&err))));
        }
    }
}

/// Finds the `.kr` files in the given files and folders. No paths means the current folder.
fn find_sources(paths: &[&str]) -> Vec<String> {
    fn walk(path: &Path, files: &mut Vec<String>) {
        let Ok(entries) = fs::read_dir(path) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let hidden = entry.file_name().to_string_lossy().starts_with('.');
            // `file_type` doesn't follow links, so a link back to a parent folder can't loop.
            let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
            if is_dir && !hidden && entry.file_name() != "target" {
                walk(&path, files);
            } else if path.extension().is_some_and(|e| e == "kr") && path.is_file() {
                files.push(path.to_string_lossy().into_owned());
            }
        }
    }

    let mut files = Vec::new();
    for path in if paths.is_empty() { &["."] } else { paths } {
        if Path::new(path).is_dir() {
            walk(Path::new(path), &mut files);
        } else {
            files.push(path.to_string());
        }
    }
    files.sort();
    files.dedup();
    files
}

fn run_fmt(args: &[String]) {
    let mut check = false;
    let mut stdin = false;
    let mut paths = Vec::new();
    for arg in args {
        match arg.as_str() {
            "--check" => check = true,
            "--stdin" => stdin = true,
            flag if flag.starts_with('-') => {
                stop(unknown_option("fmt", flag));
            }
            path => paths.push(path),
        }
    }

    if stdin {
        let mut src = String::new();
        if let Err(err) = io::stdin().read_to_string(&mut src) {
            stop(Failure::new("unreadable-file", format!("could not read standard input: {}", why(&err))));
        }
        let file = SourceFile::new("<stdin>", src);
        match format_or_report(&file) {
            Some(out) => {
                let _ = io::stdout().lock().write_all(out.as_bytes());
            }
            None => process::exit(1),
        }
        return;
    }

    let folder = project_folder();
    if paths.is_empty() {
        paths.extend(folder.as_deref());
    }
    let (mut changed, mut failed) = (0, 0);
    let files = find_sources(&paths);
    for path in &files {
        let file = match fs::read_to_string(path) {
            Ok(src) => SourceFile::new(path.as_str(), src),
            Err(err) => {
                eprint!("{}", Failure::unreadable(path, &err).render());
                failed += 1;
                continue;
            }
        };
        match format_or_report(&file) {
            None => failed += 1,
            Some(out) if out == file.src => {}
            Some(_) if check => {
                changed += 1;
                println!("needs formatting: {path}");
            }
            Some(out) => match fs::write(path, out) {
                Ok(()) => {
                    changed += 1;
                    println!("formatted: {path}");
                }
                Err(err) => {
                    eprintln!("error: could not write `{path}`: {}", why(&err));
                    failed += 1;
                }
            },
        }
    }
    if changed == 0 && failed == 0 {
        println!("{} already formatted", count(files.len(), "file"));
    }
    if failed > 0 || (check && changed > 0) {
        process::exit(1);
    }
}

fn format_or_report(file: &SourceFile) -> Option<String> {
    match format::format_source(&file.src) {
        Ok(out) => Some(out),
        Err(format::FormatError::Syntax(diagnostics)) => {
            print_errors(&diagnostics, file);
            None
        }
        Err(format::FormatError::Mismatch) => {
            eprintln!(
                "error: `{}` was left alone because formatting it would have changed the program. This is a bug in `kraken fmt`.",
                file.name
            );
            None
        }
    }
}

fn run_lint(args: &[String]) {
    let mut fix = false;
    let mut format = ErrorFormat::Human;
    let mut paths = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if let Some(value) = error_format(args, &mut i) {
            format = value;
            continue;
        }
        match args[i].as_str() {
            "--fix" => fix = true,
            flag if flag.starts_with('-') => {
                stop(unknown_option("lint", flag));
            }
            path => paths.push(path),
        }
        i += 1;
    }

    let style = ColorMode::Auto.style(io::stdout().is_terminal());
    let (mut errors, mut warnings, mut fixable, mut fixed) = (0, 0, 0, 0);
    let folder = project_folder();
    if paths.is_empty() {
        paths.extend(folder.as_deref());
    }
    let files = find_sources(&paths);
    let mut report = String::new();
    let mut json = Vec::new();
    if fix {
        fixed += files.iter().map(|path| lint::put_characters_right(path)).sum::<usize>();
    }
    let mut shown = HashSet::new();
    for path in &files {
        let found = lint::run(path, fix, &style);
        if found.is_for_project && !shown.insert(found.text.clone()) {
            continue;
        }
        report.push_str(&found.text);
        json.extend(found.json);
        errors += found.errors;
        warnings += found.warnings;
        fixable += found.fixable;
        fixed += found.fixed;
    }

    if format == ErrorFormat::Json {
        print_json(json);
        process::exit(i32::from(errors > 0));
    }
    if fixed > 0 {
        report.push_str(&format!("fixed {}\n", count(fixed, "problem")));
    }
    if errors + warnings == 0 {
        report.push_str(&format!("{} checked, no problems\n", count(files.len(), "file")));
    } else {
        report.push_str(&format!(
            "{}, {}\n",
            count(errors, "error"),
            count(warnings, "warning")
        ));
        if fixable > 0 {
            report.push_str(&format!("`kraken lint --fix` can fix {fixable} of these\n"));
        }
    }
    // Ignored, because the reader may close early, as `head` does.
    let _ = io::stdout().lock().write_all(report.as_bytes());
    if errors > 0 {
        process::exit(1);
    }
}

fn count(n: usize, noun: &str) -> String {
    let s = if n == 1 { "" } else { "s" };
    format!("{n} {noun}{s}")
}
