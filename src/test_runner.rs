//! `kraken test`: discovers, compiles, and runs `test "name" { ... }` blocks in isolated subprocesses, and checks the examples in
//! the comments of a library.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::env;
use std::fs;
use std::io::{self, IsTerminal};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{self, Command, Output, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crate::ast::Item;
use crate::codegen_c::WHICH_EXAMPLE;
use crate::cpu::Cpu;
use crate::diagnostics::{ColorMode, Failure, WHO_KILLS, how_stopped, why};
use crate::examples::{self, Example, Goal};
use crate::lint::Style;
use crate::manifest::{self, Manifest};
use crate::modules::Project;
use crate::span::Diagnostic;
use crate::{c_code, ir, lexer, lint, modules, parallel_build, parser, print_usage, unknown_option, unused};

struct Options {
    paths: Vec<String>,
    filter: Option<String>,
    exact: bool,
    release: bool,
}

pub fn run(args: &[String]) {
    let opts = parse_args(args);
    let candidates = discover_sources(&opts.paths);

    let is_tty = io::stdout().is_terminal();
    let color = ColorMode::Auto.style(is_tty);
    let err_style = ColorMode::Auto.style(io::stderr().is_terminal());

    let started = Instant::now();

    let mut runner = Runner { opts: &opts, color, err_style, passed: 0, failed: 0, unreadable: 0, compile_errors: 0, libraries: HashMap::new(), shown: HashSet::new() };
    for (path, is_explicit) in &candidates {
        runner.run_tests(path, *is_explicit);
    }
    runner.run_examples(&candidates);
    let Runner { passed, failed, unreadable, compile_errors, .. } = runner;

    let total_elapsed = format_duration(started.elapsed());
    if passed + failed + unreadable + compile_errors == 0 {
        match &opts.filter {
            Some(filter) => println!("no tests matched filter `{filter}`"),
            None => println!("no tests found"),
        }
        return;
    }
    println!();
    let mut summary = format!("{passed} passed, {failed} failed");
    for (files, what) in [(unreadable, "could not be read"), (compile_errors, "failed to compile")] {
        if files > 0 {
            let noun = if files == 1 { "file" } else { "files" };
            summary.push_str(&format!(", {files} {noun} {what}"));
        }
    }
    println!("{summary} ({total_elapsed})");
    if failed + unreadable + compile_errors > 0 {
        process::exit(1);
    }
}

/// Why there is no program.
enum Stop {
    Mistakes(Vec<Diagnostic>),
    /// The whole message.
    Other(String),
}

impl Stop {
    fn in_c(problem: c_code::Problem, project: &Project, style: &Style) -> Stop {
        match problem {
            c_code::Problem::InProgram(mistakes) => Stop::Mistakes(mistakes),
            problem => Stop::Other(problem.render(project, style)),
        }
    }
}

/// A program that was built for tests or examples. Its file is removed in the end.
struct Built(PathBuf);

impl Drop for Built {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
        // On a Mac, clang makes a folder for debuggers next to it.
        let _ = fs::remove_dir_all(format!("{}.dSYM", self.0.display()));
    }
}

/// An example with the path and the text of its file, and its library.
type FoundExample<'a> = (&'a str, Rc<str>, Example, Rc<Manifest>);

struct Runner<'a> {
    opts: &'a Options,
    color: Style,
    err_style: Style,
    passed: usize,
    failed: usize,
    unreadable: usize,
    compile_errors: usize,
    /// The libraries that files belong to, by their folder, as an example uses them. None for a program, and for a
    /// `kraken.toml` with a mistake.
    libraries: HashMap<PathBuf, Option<Rc<Manifest>>>,
    /// Mistakes in the library itself, and in `kraken.toml`, that were shown before.
    shown: HashSet<String>,
}

impl Runner<'_> {
    fn is_selected(&self, name: &str) -> bool {
        self.opts.filter.as_deref().is_none_or(|f| if self.opts.exact { name == f } else { name.contains(f) })
    }

    /// Runs the `test` blocks in a file.
    fn run_tests(&mut self, path: &str, is_explicit: bool) {
        let test_names = match find_test_names(path) {
            Ok(names) => names,
            Err(err) => {
                eprint!("{}", Failure::unreadable(path, &err).render());
                self.unreadable += 1;
                return;
            }
        };

        // When scanning directories, skip files that contain no `test` blocks.
        if test_names.is_empty() {
            if is_explicit {
                // Still report syntax errors if an explicitly passed file is broken.
                if let Ok(project) = modules::load(Path::new(path), &modules::Unsaved::new()) {
                    let errs: Vec<_> = project.errors().collect();
                    if !errs.is_empty() {
                        for e in errs {
                            eprintln!("{}\n", project.render_with(e, &self.err_style));
                        }
                        self.compile_errors += 1;
                    }
                }
            }
            return;
        }

        let selected: Vec<(usize, String)> =
            test_names.into_iter().enumerate().filter(|(_, name)| self.is_selected(name)).collect();
        if selected.is_empty() {
            return;
        }

        let project = match modules::load(Path::new(path), &modules::Unsaved::new()) {
            Ok(p) => p,
            Err(err) => {
                eprint!("{}", Failure::unreadable(path, &err).render());
                self.unreadable += 1;
                return;
            }
        };
        // The mistake itself, in place of one for each import.
        if let Some(problem) = &project.library_problem {
            self.show_once(&problem.render(&self.err_style));
            self.compile_errors += 1;
            return;
        }
        let load_errors: Vec<_> = project.errors().collect();
        if !load_errors.is_empty() {
            for error in load_errors {
                eprintln!("{}\n", project.render_with(error, &self.err_style));
            }
            self.compile_errors += 1;
            return;
        }
        let program = match compile(&project, path, true, self.opts.release, &self.err_style) {
            Ok(program) => program,
            Err(stop) => {
                match stop {
                    Stop::Mistakes(errors) => {
                        errors.iter().for_each(|error| eprintln!("{}\n", project.render_with(error, &self.err_style)));
                    }
                    Stop::Other(text) => eprint!("{text}"),
                }
                self.compile_errors += 1;
                return;
            }
        };

        for (idx, name) in &selected {
            let t0 = Instant::now();
            let output = Command::new(&program.0).arg(idx.to_string()).output();
            let result = match output {
                Ok(out) if out.status.success() => Ok(()),
                Ok(out) => Err(what_happened(&out, "test")),
                Err(err) => Err(format!("could not run test program: {}", why(&err))),
            };
            self.report(&format!("{path} :: {name}"), Some(t0.elapsed()), &result);
        }
    }

    /// Prints the line about a test, and what went wrong below it.
    fn report(&mut self, name: &str, time: Option<Duration>, result: &Result<(), String>) {
        let elapsed = time.map_or(String::new(), |time| format!(" ({})", format_duration(time)));
        match result {
            Ok(()) => {
                self.passed += 1;
                let label = if self.color.color { "\x1b[1;32mPASS\x1b[0m" } else { "PASS" };
                println!("  {label}  {name}{elapsed}");
            }
            Err(text) => {
                self.failed += 1;
                println!("  {}  {name}{elapsed}", self.color.error("FAIL"));
                text.lines().for_each(|line| println!("        {line}"));
            }
        }
    }

    /// Checks the examples in the comments of these files, if they belong to a library. Nobody can import a program.
    fn run_examples(&mut self, files: &[(String, bool)]) {
        let mut all: Vec<FoundExample> = Vec::new();
        for (path, _) in files {
            let Ok(src) = fs::read_to_string(path) else { continue };
            let examples: Vec<_> = examples::in_file(&src).into_iter().filter(|example| self.is_selected(&example.name)).collect();
            if !examples.is_empty()
                && let Some(library) = self.library_of(path)
            {
                let src: Rc<str> = src.into();
                all.extend(examples.into_iter().map(|example| (path.as_str(), src.clone(), example, library.clone())));
            }
        }
        let mut done: Vec<&Rc<Manifest>> = Vec::new();
        let mut are_right = HashMap::new();
        for (.., library) in &all {
            if !done.iter().any(|other| Rc::ptr_eq(other, library)) {
                done.push(library);
                let own: Vec<usize> = (0..all.len()).filter(|&i| Rc::ptr_eq(&all[i].3, library) && all[i].2.is_written_right()).collect();
                let (run, rest): (Vec<_>, Vec<_>) = own.into_iter().partition(|&i| matches!(all[i].2.goal(), Ok(Goal::Run | Goal::Panic)));
                let check = rest.into_iter().filter(|&i| all[i].2.goal() == Ok(Goal::Check)).collect();
                are_right.extend(self.try_together(&all, check, library, false));
                are_right.extend(self.try_together(&all, run, library, true));
            }
        }
        for (i, (path, src, example, library)) in all.iter().enumerate() {
            let name = format!("{path}:{} :: {}", example.line, example.name);
            if let Some(time) = are_right.get(&i) {
                self.report(&name, *time, &Ok(()));
                continue;
            }
            let t0 = Instant::now();
            let result = self.try_example(example, path, src, library);
            self.report(&name, Some(t0.elapsed()), &result);
        }
    }

    /// Most examples are right, and looking at all of them together is much faster than at one after the other. So the ones
    /// that only have to compile are checked as one program, and the ones that run are built as one. Gives the right ones,
    /// with the time of their run. What is wrong with another one is only known if it is tried alone.
    fn try_together(&self, all: &[FoundExample], mut some: Vec<usize>, library: &Manifest, run: bool) -> Vec<(usize, Option<Duration>)> {
        // One alone isn't faster this way.
        while some.len() > 1 {
            let project = modules::load_examples(some.iter().map(|&i| (all[i].0, all[i].2.text())).collect(), library);
            // `impl Show for Color` in one example, or in what it imports, would count in all others too.
            let mut groups: BTreeMap<Vec<usize>, Vec<usize>> = BTreeMap::new();
            for (number, &i) in some.iter().enumerate() {
                groups.entry(project.with_impls_for_others(number)).or_default().push(i);
            }
            if groups.len() > 1 {
                return groups.into_values().flat_map(|group| self.try_together(all, group, library, run)).collect();
            }
            let mut errors: Vec<_> = project.errors().cloned().collect();
            let mut program = None;
            if project.library_problem.is_some() {
                break;
            } else if errors.is_empty() && run {
                match compile(&project, all[some[0]].0, false, self.opts.release, &self.color) {
                    Ok(file) => program = Some(file),
                    Err(Stop::Mistakes(found)) => errors = found,
                    Err(Stop::Other(_)) => break,
                }
            } else if errors.is_empty() {
                errors = project.check().2;
            }
            if let Some(program) = program {
                let runs = some.iter().enumerate().filter_map(|(number, &i)| {
                    let t0 = Instant::now();
                    let result = run_alone(&program.0, number).and_then(|out| all[i].2.is_right(&out));
                    result.is_ok().then(|| (i, Some(t0.elapsed())))
                });
                return runs.collect();
            }
            if errors.is_empty() {
                return some.into_iter().map(|i| (i, None)).collect();
            }
            // A mistake that isn't in an example is in the library, so it is in the way of each.
            let wrong: Option<HashSet<usize>> = errors.iter().map(|error| file_of(&project, error).filter(|&file| file < some.len())).collect();
            let Some(wrong) = wrong else { break };
            let mut place = 0..;
            some.retain(|_| !wrong.contains(&place.next().unwrap_or_default()));
        }
        Vec::new()
    }

    /// The library whose users can import this file, as the project for a file that does.
    fn library_of(&mut self, path: &str) -> Option<Rc<Manifest>> {
        let root = manifest::root_of(Path::new(path))?;
        if !self.libraries.contains_key(&root) {
            let library = match manifest::load(root.clone()) {
                Ok(library) => library.entry.is_none().then(|| Rc::new(library.for_file(false))),
                Err(problem) => {
                    self.compile_errors += usize::from(self.show_once(&problem.render(&self.err_style)));
                    None
                }
            };
            self.libraries.insert(root.clone(), library);
        }
        let library = self.libraries[&root].clone();
        library.filter(|library| is_in(Path::new(path), &library.top))
    }

    /// Shows a mistake in a `kraken.toml`. False if that was done before.
    fn show_once(&mut self, text: &str) -> bool {
        let is_new = self.shown.insert(text.to_string());
        if is_new {
            eprintln!("{}\n", text.trim_end());
        }
        is_new
    }

    fn try_example(&mut self, example: &Example, path: &str, src: &str, library: &Manifest) -> Result<(), String> {
        let goal = example.goal()?;
        let plain = ColorMode::Never.style(false);
        let mut project = modules::load_examples(vec![(path, example.text())], library);
        if let Some(problem) = &project.library_problem {
            return Err(problem.render(&self.color).trim_end().to_string());
        }
        let show = |project: &Project, errors: &[Diagnostic], style: &Style| -> String {
            errors.iter().map(|error| format!("{}\n\n", project.render_with(error, style))).collect()
        };
        if goal == Goal::Lint {
            let mut errors: Vec<_> = project.errors().cloned().collect();
            let mut lints = if errors.is_empty() { lint::lints_of(&project) } else { Vec::new() };
            lints.iter_mut().for_each(|lint| examples::keep_written(&mut lint.notes, &mut lint.labels));
            example.show_in(&mut project, src, &mut errors);
            let text = show(&project, &errors, &plain) + &lint::as_text(&lints, &project);
            return if text.is_empty() { Err("`kraken lint` finds nothing in this example".to_string()) } else { example.says_all(&text) };
        }

        let is_run = matches!(goal, Goal::Run | Goal::Panic);
        let mut errors: Vec<_> = project.errors().cloned().collect();
        let mut program = None;
        if errors.is_empty() && (is_run || goal == Goal::Error(true)) {
            match compile(&project, path, false, self.opts.release, &self.color) {
                Ok(file) => program = Some(file),
                Err(Stop::Mistakes(found)) => errors = found,
                Err(Stop::Other(text)) if is_run => return Err(text.trim_end().to_string()),
                Err(Stop::Other(text)) => return example.says_all(&text),
            }
        } else if errors.is_empty() {
            errors = project.check().2;
        }
        // A mistake in the library is in the way of every example.
        let is_elsewhere = errors.iter().all(|error| file_of(&project, error) != Some(0));
        example.show_in(&mut project, src, &mut errors);
        match goal {
            Goal::Old if errors.is_empty() => return Err("this example still compiles, so nothing broke it".to_string()),
            Goal::Old => return Ok(()),
            Goal::Error(_) => {
                if errors.is_empty() {
                    return Err("this example has to be refused, but nothing is wrong with it".to_string());
                }
                return example.says_all(&show(&project, &errors, &plain));
            }
            _ => {}
        }
        if !errors.is_empty() {
            if let Some(import) = example.missing_import(library) {
                errors[0].help.get_or_insert(format!("write `{import}` as the first line, as everybody does who uses this library"));
            }
            let text = show(&project, &errors, &self.color).trim_end().to_string();
            if is_elsewhere && !self.shown.insert(text.clone()) {
                return Err("the same mistake in the library as above".to_string());
            }
            return Err(text);
        }
        let Some(program) = program else { return Ok(()) };
        run_alone(&program.0, 0).and_then(|out| example.is_right(&out))
    }
}

/// The file with this mistake.
fn file_of(project: &Project, error: &Diagnostic) -> Option<usize> {
    project.files.partition_point(|file| file.start <= error.span.start).checked_sub(1)
}

/// True if this file is in that folder.
fn is_in(file: &Path, folder: &Path) -> bool {
    match (file.canonicalize(), manifest::here(folder).canonicalize()) {
        (Ok(file), Ok(folder)) => file.starts_with(folder),
        _ => false,
    }
}

/// Runs the example with this number in a new folder, so it can't leave files in the library.
fn run_alone(program: &Path, number: usize) -> Result<Output, String> {
    let folder = program.with_extension("folder");
    fs::create_dir(&folder).map_err(|err| format!("could not make a folder for this example: {}", why(&err)))?;
    let output = Command::new(program).env(WHICH_EXAMPLE, number.to_string()).current_dir(&folder).stdin(Stdio::null()).output();
    let _ = fs::remove_dir_all(&folder);
    output.map_err(|err| format!("could not run this example: {}", why(&err)))
}

/// What a program printed, and how it ended, if that isn't clear from it.
pub fn what_happened(out: &Output, what: &str) -> String {
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let mut lines: Vec<String> = Vec::new();
    for text in [&stdout, &stderr] {
        if !text.trim().is_empty() {
            lines.extend(text.lines().map(str::to_string));
        }
    }
    let is_silent = lines.is_empty();
    match how_stopped(out.status) {
        Some(how) if out.status.signal() == Some(9) => lines.push(format!("the {what} was {how}: {WHO_KILLS}")),
        // After a panic (6) the test has said why.
        Some(how) if is_silent || out.status.signal() != Some(6) => lines.push(format!("the {what} was {how}")),
        None if is_silent || what == "example" && stderr.trim().is_empty() => lines.push(format!("{what} process exited with {}", out.status)),
        _ => {}
    }
    lines.join("\n")
}

/// Builds a program from the tests in a file or, without `with_tests`, from its `fn main`.
fn compile(project: &Project, path: &str, with_tests: bool, release: bool, style: &Style) -> Result<Built, Stop> {
    let mut needs_all = false;
    let (mut module, registry) = loop {
        let (program, mut registry, check_errors) = if needs_all { project.check_all() } else { project.check() };
        if !check_errors.is_empty() {
            return Err(Stop::Mistakes(check_errors));
        }
        if let Err(problem) = c_code::ask(project, &mut registry, release) {
            return Err(Stop::in_c(problem, project, style));
        }
        let mut module = if with_tests { ir::lower_tests(&program, &registry) } else { ir::lower(&program, &registry) };
        module.sources = project.shown_sources();
        if !with_tests {
            // An example has no file of its own.
            module.sources[0].0.name = path.to_string();
        }
        if let Err(errs) = ir::verify(&module) {
            let text = errs.iter().map(|e| format!("error: internal IR error in `{path}`: {e}\n"));
            return Err(Stop::Other(text.collect()));
        }
        if unused::remove_unused_std(&mut module, &registry) {
            break (module, registry);
        }
        needs_all = true;
    };
    crate::closures_here::keep_here(&mut module, &registry);
    crate::closure_versions::write_out(&mut module);

    let c_parts = c_code::build(project, &registry, &mut module, release).map_err(|problem| Stop::in_c(problem, project, style))?;
    let built = Built(temp_binary_path());
    let (check_overflow, cpu) = (!release, Cpu::default());
    match parallel_build::build_native(&module, &registry, &built.0, release, check_overflow, with_tests, false, &c_parts, &cpu) {
        Ok(_) => Ok(built),
        Err(mut err) => {
            let what = if with_tests { "tests" } else { "an example" };
            err.message = format!("could not compile {what} in `{path}`: {}", err.message);
            Err(Stop::Other(err.render()))
        }
    }
}

fn parse_args(args: &[String]) -> Options {
    let mut paths = Vec::new();
    let mut filter = None;
    let mut exact = false;
    let mut release = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--filter" | "-f" => {
                if i + 1 >= args.len() {
                    let message = format!("`{}` requires a pattern", args[i]);
                    eprint!("{}", Failure::new("missing-value", message).render());
                    process::exit(1);
                }
                filter = Some(args[i + 1].clone());
                i += 2;
            }
            flag if flag.starts_with("--filter=") => {
                filter = Some(flag["--filter=".len()..].to_string());
                i += 1;
            }
            "--exact" => {
                exact = true;
                i += 1;
            }
            "--debug" => {
                release = false;
                i += 1;
            }
            "--release" => {
                release = true;
                i += 1;
            }
            "-h" | "--help" => {
                print_usage("test");
                process::exit(0);
            }
            flag if flag.starts_with('-') => {
                eprint!("{}", unknown_option("test", flag).render());
                process::exit(1);
            }
            path => {
                paths.push(path.to_string());
                i += 1;
            }
        }
    }

    Options {
        paths,
        filter,
        exact,
        release,
    }
}

/// Discovers `.kr` files from `paths` (or `.` when empty), skipping hidden folders, `target/`,
/// and `tests/programs/` fixture directories. Each entry pairs the file path with whether it was
/// passed explicitly on the command line (as opposed to discovered via directory walk).
fn discover_sources(paths: &[String]) -> Vec<(String, bool)> {
    fn is_skipped_dir(path: &Path, name: &str) -> bool {
        if name.starts_with('.') || name == "target" {
            return true;
        }
        // Skip `tests/programs` fixture folders.
        if name == "programs"
            && path
                .parent()
                .and_then(|p| p.file_name())
                .is_some_and(|p| p == "tests")
        {
            return true;
        }
        false
    }

    fn walk(dir: &Path, out: &mut Vec<(String, bool)>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
            if is_dir {
                if !is_skipped_dir(&path, &name_str) {
                    walk(&path, out);
                }
            } else if path.extension().is_some_and(|e| e == "kr") && path.is_file() {
                let shown = path
                    .strip_prefix(".")
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .into_owned();
                out.push((shown, false));
            }
        }
    }

    let mut files = Vec::new();
    if paths.is_empty() {
        walk(Path::new("."), &mut files);
    } else {
        for raw in paths {
            let p = Path::new(raw);
            if p.is_dir() {
                walk(p, &mut files);
            } else {
                files.push((raw.clone(), true));
            }
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
    files.dedup_by(|a, b| a.0 == b.0);
    files
}

/// Returns the names of top-level `test "..." { ... }` items declared directly in `path`.
fn find_test_names(path: &str) -> io::Result<Vec<String>> {
    let src = fs::read_to_string(path)?;
    if !src.contains("test") {
        return Ok(Vec::new());
    }
    let (tokens, _) = lexer::lex_with_recovery(&src);
    let (program, _) = parser::parse_with_recovery(&tokens);
    let names = program
        .items
        .into_iter()
        .filter_map(|item| match item {
            Item::Test(t) => Some(t.name.name),
            _ => None,
        })
        .collect();
    Ok(names)
}

fn temp_binary_path() -> PathBuf {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let pid = process::id();
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    env::temp_dir().join(format!("kraken_test_{pid}_{nanos}_{seq}"))
}

fn format_duration(d: Duration) -> String {
    let ms = d.as_millis();
    if ms < 1000 {
        format!("{ms}ms")
    } else {
        format!("{:.2}s", d.as_secs_f64())
    }
}
