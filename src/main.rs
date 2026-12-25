mod analysis;
mod ast;
mod checker;
mod codegen_c;
mod diagnostics;
mod doctor;
mod format;
mod ir;
mod json;
mod lexer;
mod lint;
mod lsp;
mod manifest;
mod modules;
mod names;
mod parallel_build;
mod parser;
mod parts;
mod radix_sort;
mod runtime;
mod scaffold;
mod span;
mod stdlib;
mod test_runner;
mod token;
mod types;

use std::env;
use std::fs;
use std::io::{self, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{self, Command};
use std::thread;

use crate::diagnostics::{ColorMode, ErrorFormat, failure_to_json, to_json};
use crate::json::Json;
use crate::lint::Severity;
use crate::manifest::Manifest;
use crate::span::{Diagnostic, SourceFile};

/// A sum of thousands of parts is as deep as it is long, and the compiler goes that deep. This much is only
/// set aside, and not used until something needs it.
const STACK_SIZE: usize = 64 * 1024 * 1024;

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

fn run_command() {
    let args: Vec<String> = env::args().collect();
    if args.len() < 2 {
        print_usage();
        process::exit(1);
    }

    match args[1].as_str() {
        "lex" => {
            if args.len() != 3 {
                eprintln!("usage: kraken lex <file.kr>");
                process::exit(1);
            }
            run_lex(&args[2]);
        }
        "ast" => {
            if args.len() != 3 {
                eprintln!("usage: kraken ast <file.kr>");
                process::exit(1);
            }
            run_ast(&args[2]);
        }
        "check" => run_check(&args[2..]),
        "ir" => {
            if args.len() != 3 {
                eprintln!("usage: kraken ir <file.kr>");
                process::exit(1);
            }
            run_ir(&args[2]);
        }
        "emit-c" => {
            if args.len() != 3 {
                eprintln!("usage: kraken emit-c <file.kr>");
                process::exit(1);
            }
            run_emit_c(&args[2]);
        }
        "new" => process::exit(scaffold::run(&args[2..])),
        "build" => run_build(&args[2..]),
        "run" => run_exec(&args[2..]),
        "test" => test_runner::run(&with_project_folder(&args[2..])),
        "fmt" => run_fmt(&args[2..]),
        "lint" => run_lint(&args[2..]),
        "lsp" => process::exit(lsp::run()),
        "doctor" => {
            if args.len() != 2 {
                eprintln!("usage: kraken doctor");
                process::exit(1);
            }
            process::exit(doctor::run());
        }
        "-V" | "--version" => println!("kraken {}", env!("CARGO_PKG_VERSION")),
        "-h" | "--help" | "help" => {
            print_usage();
        }
        other => {
            eprintln!("error: unknown command `{other}`");
            print_usage();
            process::exit(1);
        }
    }
}

fn print_usage() {
    eprintln!("Kraken compiler (v0.1)");
    eprintln!("usage:");
    eprintln!("  kraken new <name>                create a new Kraken project");
    eprintln!("  kraken lex <file.kr>             tokenize a Kraken source file");
    eprintln!("  kraken ast <file.kr>             parse and print the AST");
    eprintln!("  kraken check [file.kr]           type-check and safety-check a project or source file");
    eprintln!("  kraken ir <file.kr>              lower to Middle IR (kIR) and print");
    eprintln!("  kraken emit-c <file.kr>          generate C11 source to stdout");
    eprintln!("  kraken build [file.kr] [-o bin]  compile to a native executable (--debug / --release, --overflow=auto|check|wrap)");
    eprintln!("  kraken run [file.kr] [--debug]   compile and run immediately (--overflow=auto|check|wrap)");
    eprintln!("  kraken test [paths]              run test blocks (--filter <pat>, --exact, --debug)");
    eprintln!("  kraken fmt [paths]               format files in place (--check, --stdin)");
    eprintln!("  kraken lint [paths]              find mistakes and untidy code (--fix)");
    eprintln!("  kraken lsp              start the language server (editors run this)");
    eprintln!("  kraken doctor           check your installation, clang, and standard library");
    eprintln!("  kraken --version        print the compiler version");
    eprintln!(
        "Inside a project (with `kraken.toml`), `check`, `build`, `run`, `test`, `fmt`, and `lint` work without a path."
    );
    eprintln!("`check`, `build`, and `lint` also take `--error-format=human|json`");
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
        Err(err) => {
            eprintln!("error: could not read `{path}`: {err}");
            process::exit(1);
        }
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
            eprintln!("error: failed writing output: {err}");
            process::exit(1);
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
                eprintln!("error: `--error-format` requires a format (`human` or `json`)");
                process::exit(1);
            })
        }
        value => value.strip_prefix('=')?,
    };
    *i += 1;
    Some(ErrorFormat::parse(value).unwrap_or_else(|err| {
        eprintln!("error: {err}");
        process::exit(1);
    }))
}

/// Ignores errors, because the reader may close early, as `head` does.
fn print_json(found: Vec<Json>) {
    let _ = writeln!(io::stdout(), "{}", Json::Arr(found));
}

/// Says what went wrong, and stops. `path` is the file that this is about.
fn fail(format: ErrorFormat, path: &str, message: &str) -> ! {
    match format {
        ErrorFormat::Human => eprintln!("error: {message}"),
        ErrorFormat::Json => print_json(vec![failure_to_json(Some(path), message)]),
    }
    process::exit(1)
}

/// The project that the current folder is in, for a command without a file. Stops if there is none, or if
/// something is wrong with its `kraken.toml`.
fn open_project(usage: &str, format: ErrorFormat) -> Manifest {
    let Some(root) = manifest::find_root() else {
        let message = "no file was given, and no `kraken.toml` was found in this folder or any parent folder";
        match format {
            ErrorFormat::Human => eprintln!("error: {message}\n{usage}"),
            ErrorFormat::Json => print_json(vec![failure_to_json(None, message)]),
        }
        process::exit(1);
    };
    manifest::load(root).unwrap_or_else(|problem| {
        match format {
            ErrorFormat::Human => {
                eprint!("{}", problem.render(&ColorMode::Auto.style(io::stderr().is_terminal())));
            }
            ErrorFormat::Json => print_json(problem.to_json()),
        }
        process::exit(1);
    })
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
fn check_program(path: &str, format: ErrorFormat) -> (ast::Program, types::TypeRegistry) {
    let project = match modules::load(Path::new(path), &modules::Unsaved::new()) {
        Ok(project) => project,
        Err(err) => fail(format, path, &format!("could not read `{path}`: {err}")),
    };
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
    (program, registry)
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
            eprintln!("error: unknown option `{}`", args[i]);
            process::exit(1);
        }
        if input.replace(&args[i]).is_some() {
            eprintln!("error: expected a single source file");
            process::exit(1);
        }
        i += 1;
    }
    let path = input.map(str::to_string).unwrap_or_else(|| {
        let usage = "usage: kraken check [file.kr] [--error-format=human|json]";
        open_project(usage, format).entry.display().to_string()
    });

    let (_, registry) = check_program(&path, format);
    if format == ErrorFormat::Json {
        print_json(Vec::new());
        return;
    }
    println!(
        "ok: {path} ({} structs, {} enums, {} functions)",
        registry.structs.len(),
        registry.enums.len(),
        registry.functions.len()
    );
}

fn run_ir(path: &str) {
    let (module, _) = compile_to_ir(path, ErrorFormat::Human);
    let mut out = io::stdout().lock();
    for line in module.format_ir().lines() {
        if !write_stdout_line(&mut out, line) {
            break;
        }
    }
}

fn compile_to_ir(path: &str, format: ErrorFormat) -> (ir::IrModule, types::TypeRegistry) {
    let (program, registry) = check_program(path, format);
    let module = ir::lower(&program, &registry);
    if let Err(errs) = ir::verify(&module) {
        let errs = errs.iter().map(|e| format!("internal IR error: {e}"));
        match format {
            ErrorFormat::Human => errs.for_each(|e| eprintln!("{e}")),
            ErrorFormat::Json => print_json(errs.map(|e| failure_to_json(Some(path), &e)).collect()),
        }
        process::exit(1);
    }
    (module, registry)
}

fn run_emit_c(path: &str) {
    let (module, registry) = compile_to_ir(path, ErrorFormat::Human);
    let c_src = codegen_c::emit_c(&module, &registry);
    let mut out = io::stdout().lock();
    let _ = out.write_all(c_src.as_bytes());
}

fn run_build(args: &[String]) {
    let mut input: Option<String> = None;
    let mut output: Option<PathBuf> = None;
    let mut release = true;
    let mut overflow = None;
    let mut format = ErrorFormat::Human;

    let mut i = 0;
    while i < args.len() {
        if let Some(value) = error_format(args, &mut i) {
            format = value;
            continue;
        }
        match args[i].as_str() {
            "-o" => {
                if i + 1 >= args.len() {
                    eprintln!("error: `-o` requires an output path");
                    process::exit(1);
                }
                output = Some(PathBuf::from(&args[i + 1]));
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
            "--overflow" => {
                if i + 1 >= args.len() {
                    eprintln!("error: `--overflow` requires a mode (`auto`, `check`, or `wrap`)");
                    process::exit(1);
                }
                overflow = match OverflowMode::parse(&args[i + 1]) {
                    Ok(m) => Some(m),
                    Err(err) => {
                        eprintln!("error: {err}");
                        process::exit(1);
                    }
                };
                i += 2;
            }
            flag if flag.starts_with("--overflow=") => {
                let val = &flag["--overflow=".len()..];
                overflow = match OverflowMode::parse(val) {
                    Ok(m) => Some(m),
                    Err(err) => {
                        eprintln!("error: {err}");
                        process::exit(1);
                    }
                };
                i += 1;
            }
            flag if flag.starts_with('-') => {
                eprintln!("error: unknown option `{flag}`");
                process::exit(1);
            }
            path => {
                if input.is_some() {
                    eprintln!("error: expected a single source file");
                    process::exit(1);
                }
                input = Some(path.to_string());
                i += 1;
            }
        }
    }

    let mut project = None;
    let path = input.unwrap_or_else(|| {
        let usage = "usage: kraken build [file.kr] [-o <bin>] [--debug | --release] [--overflow=auto|check|wrap] [--error-format=human|json]";
        project.insert(open_project(usage, format)).entry.display().to_string()
    });
    let overflow = overflow.or(project.as_ref().and_then(|p| p.overflow)).unwrap_or(OverflowMode::Auto);

    let (module, registry) = compile_to_ir(&path, format);
    if !module.functions.iter().any(|f| f.name == "main") {
        fail(format, &path, &format!("`{path}` has no `fn main()` entry point"));
    }
    let out_bin = output.unwrap_or_else(|| {
        if let Some(project) = &project {
            let folder = project.root.join("target");
            if let Err(err) = fs::create_dir_all(&folder) {
                let shown = folder.display().to_string();
                fail(format, &shown, &format!("could not create `{shown}`: {err}"));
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
        fail(format, &path, &message);
    }
    if let Err(err) = parallel_build::build_native(
        &module,
        &registry,
        &out_bin,
        release,
        overflow.should_check(release),
        false,
        false,
    ) {
        fail(format, &path, &err);
    }
    match format {
        ErrorFormat::Human => println!("built: {}", out_bin.display()),
        ErrorFormat::Json => print_json(Vec::new()),
    }
}

fn run_exec(args: &[String]) {
    let mut input: Option<String> = None;
    let mut release = true;
    let mut overflow = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--debug" => {
                release = false;
                i += 1;
            }
            "--release" => {
                release = true;
                i += 1;
            }
            "--overflow" => {
                if i + 1 >= args.len() {
                    eprintln!("error: `--overflow` requires a mode (`auto`, `check`, or `wrap`)");
                    process::exit(1);
                }
                overflow = match OverflowMode::parse(&args[i + 1]) {
                    Ok(m) => Some(m),
                    Err(err) => {
                        eprintln!("error: {err}");
                        process::exit(1);
                    }
                };
                i += 2;
            }
            flag if flag.starts_with("--overflow=") => {
                let val = &flag["--overflow=".len()..];
                overflow = match OverflowMode::parse(val) {
                    Ok(m) => Some(m),
                    Err(err) => {
                        eprintln!("error: {err}");
                        process::exit(1);
                    }
                };
                i += 1;
            }
            flag if flag.starts_with('-') => {
                eprintln!("error: unknown option `{flag}`");
                process::exit(1);
            }
            path => {
                if input.is_some() {
                    eprintln!("error: expected a single source file");
                    process::exit(1);
                }
                input = Some(path.to_string());
                i += 1;
            }
        }
    }
    let mut project = None;
    let path = input.unwrap_or_else(|| {
        let usage = "usage: kraken run [file.kr] [--debug | --release] [--overflow=auto|check|wrap]";
        project.insert(open_project(usage, ErrorFormat::Human)).entry.display().to_string()
    });
    let overflow = overflow.or(project.as_ref().and_then(|p| p.overflow)).unwrap_or(OverflowMode::Auto);
    let (module, registry) = compile_to_ir(&path, ErrorFormat::Human);
    if !module.functions.iter().any(|f| f.name == "main") {
        eprintln!("error: `{path}` has no `fn main()` entry point");
        process::exit(1);
    }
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
    ) {
        eprintln!("error: {err}");
        process::exit(1);
    }
    let status = Command::new(&tmp_bin).status();
    let _ = fs::remove_file(&tmp_bin);
    match status {
        Ok(st) => process::exit(st.code().unwrap_or(1)),
        Err(err) => {
            eprintln!("error: failed to run compiled binary: {err}");
            process::exit(1);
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
                eprintln!("error: unknown option `{flag}`\nusage: kraken fmt [paths] [--check] [--stdin]");
                process::exit(1);
            }
            path => paths.push(path),
        }
    }

    if stdin {
        let mut src = String::new();
        if let Err(err) = io::stdin().read_to_string(&mut src) {
            eprintln!("error: could not read standard input: {err}");
            process::exit(1);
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
                eprintln!("error: could not read `{path}`: {err}");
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
                    eprintln!("error: could not write `{path}`: {err}");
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
                "error: `{}` was left alone, because formatting it would have changed the program. This is a bug in `kraken fmt`.",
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
                eprintln!(
                    "error: unknown option `{flag}`\nusage: kraken lint [paths] [--fix] [--error-format=human|json]"
                );
                process::exit(1);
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
    for path in &files {
        let found = lint::run(path, fix, &style);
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
