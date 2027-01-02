//! `kraken test`: discovers, compiles, and runs `test "name" { ... }` blocks in isolated subprocesses.

use std::env;
use std::fs;
use std::io::{self, IsTerminal};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{self, Command};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crate::ast::Item;
use crate::cpu::Cpu;
use crate::diagnostics::{ColorMode, Failure, WHO_KILLS, how_stopped, why};
use crate::{c_code, ir, lexer, modules, parallel_build, parser, print_usage, unknown_option, unused};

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
    let mut passed = 0usize;
    let mut failed = 0usize;
    let mut unreadable = 0usize;
    let mut compile_errors = 0usize;

    'files: for (path, is_explicit) in &candidates {
        let test_names = match find_test_names(path) {
            Ok(names) => names,
            Err(err) => {
                eprint!("{}", Failure::unreadable(path, &err).render());
                unreadable += 1;
                continue;
            }
        };

        // When scanning directories, skip files that contain no `test` blocks.
        if test_names.is_empty() {
            if *is_explicit {
                // Still report syntax errors if an explicitly passed file is broken.
                if let Ok(project) = modules::load(Path::new(path), &modules::Unsaved::new()) {
                    let errs: Vec<_> = project.errors().collect();
                    if !errs.is_empty() {
                        for e in errs {
                            eprintln!("{}\n", project.render_with(e, &err_style));
                        }
                        compile_errors += 1;
                    }
                }
            }
            continue;
        }

        let selected: Vec<(usize, String)> = test_names
            .into_iter()
            .enumerate()
            .filter(|(_, name)| {
                opts.filter
                    .as_deref()
                    .is_none_or(|f| if opts.exact { name == f } else { name.contains(f) })
            })
            .collect();
        if selected.is_empty() {
            continue;
        }

        let project = match modules::load(Path::new(path), &modules::Unsaved::new()) {
            Ok(p) => p,
            Err(err) => {
                eprint!("{}", Failure::unreadable(path, &err).render());
                unreadable += 1;
                continue;
            }
        };
        // The mistake itself, in place of one for each import.
        if let Some(problem) = &project.library_problem {
            eprintln!("{}\n", problem.render(&err_style).trim_end());
            compile_errors += 1;
            continue;
        }
        let load_errors: Vec<_> = project.errors().collect();
        if !load_errors.is_empty() {
            for error in load_errors {
                eprintln!("{}\n", project.render_with(error, &err_style));
            }
            compile_errors += 1;
            continue;
        }
        let mut needs_all = false;
        let (mut module, registry) = loop {
            let (program, mut registry, check_errors) = if needs_all { project.check_all() } else { project.check() };
            if !check_errors.is_empty() {
                for error in &check_errors {
                    eprintln!("{}\n", project.render_with(error, &err_style));
                }
                compile_errors += 1;
                continue 'files;
            }

            if let Err(problem) = c_code::ask(&project, &mut registry, opts.release) {
                eprint!("{}", problem.render(&project, &err_style));
                compile_errors += 1;
                continue 'files;
            }
            let mut module = ir::lower_tests(&program, &registry);
            module.sources = project.shown_sources();
            if let Err(errs) = ir::verify(&module) {
                for e in errs {
                    eprintln!("error: internal IR error in `{path}`: {e}");
                }
                compile_errors += 1;
                continue 'files;
            }
            if unused::remove_unused_std(&mut module, &registry) {
                break (module, registry);
            }
            needs_all = true;
        };
        crate::closures_here::keep_here(&mut module, &registry);
        crate::closure_versions::write_out(&mut module);

        let check_overflow = !opts.release;
        let c_parts = match c_code::build(&project, &registry, &mut module, opts.release) {
            Ok(c_parts) => c_parts,
            Err(problem) => {
                eprint!("{}", problem.render(&project, &err_style));
                compile_errors += 1;
                continue;
            }
        };
        let tmp_bin = temp_binary_path();
        if let Err(mut err) = parallel_build::build_native(
            &module,
            &registry,
            &tmp_bin,
            opts.release,
            check_overflow,
            true,
            false,
            &c_parts,
            &Cpu::default(),
        ) {
            err.message = format!("could not compile tests in `{path}`: {}", err.message);
            eprint!("{}", err.render());
            compile_errors += 1;
            continue;
        }

        for (idx, name) in &selected {
            let t0 = Instant::now();
            let output = Command::new(&tmp_bin).arg(idx.to_string()).output();
            let elapsed = format_duration(t0.elapsed());
            match output {
                Ok(out) if out.status.success() => {
                    passed += 1;
                    let label = if color.color {
                        "\x1b[1;32mPASS\x1b[0m"
                    } else {
                        "PASS"
                    };
                    println!("  {label}  {path} :: {name} ({elapsed})");
                }
                Ok(out) => {
                    failed += 1;
                    let label = color.error("FAIL");
                    println!("  {label}  {path} :: {name} ({elapsed})");
                    let stdout = String::from_utf8_lossy(&out.stdout);
                    let stderr = String::from_utf8_lossy(&out.stderr);
                    if !stdout.trim().is_empty() {
                        for line in stdout.lines() {
                            println!("        {line}");
                        }
                    }
                    if !stderr.trim().is_empty() {
                        for line in stderr.lines() {
                            println!("        {line}");
                        }
                    }
                    let is_silent = stdout.trim().is_empty() && stderr.trim().is_empty();
                    match how_stopped(out.status) {
                        Some(how) if out.status.signal() == Some(9) => println!("        the test was {how}: {WHO_KILLS}"),
                        // After a panic (6) the test has said why.
                        Some(how) if is_silent || out.status.signal() != Some(6) => println!("        the test was {how}"),
                        None if is_silent => println!("        test process exited with {}", out.status),
                        _ => {}
                    }
                }
                Err(err) => {
                    failed += 1;
                    let label = color.error("FAIL");
                    println!("  {label}  {path} :: {name} ({elapsed})");
                    println!("        could not run test program: {}", why(&err));
                }
            }
        }
        let _ = fs::remove_file(&tmp_bin);
    }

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
