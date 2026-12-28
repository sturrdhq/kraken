//! Parallel sharded C11 compilation, cached runtime object, and per-shard object caching.
//!
//! Small programs (below `SHARD_FN_THRESHOLD`) stay on the single-file `emit_c` + `compile_c`
//! fast path (one `clang` invocation, zero extra overhead). Larger programs are split into a
//! shared header (`kr_shared.h`), a cached precompiled runtime object (`runtime-<hash>.o`),
//! a globals/helpers shard, an optional stdlib/main shard, and user-function shards compiled
//! in parallel and cached by content SHA-256. In a release build, each of them also gets copies of the small
//! functions it calls from the others, so the compiler can inline those (see `with_copies_to_inline`).

use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use crate::cache::{self, Needed};
use crate::clang::clang;
use crate::calls::{self, Known, Pieces, Table};
use crate::c_code::CParts;
use crate::codegen_c::{self, Declared, SHOW_HELPERS, c_flags, clang_version_string, emit_c_sharded, is_std_runtime_fn_name};
use crate::cpu::Cpu;
use crate::diagnostics::{Failure, why};
use crate::ir::IrModule;
use crate::runtime::{KRAKEN_CALLS_C, KRAKEN_RUNTIME_H, KRAKEN_TEXT_H, awslc, libdeflate};
use crate::sha256::{Sha256, bytes_to_hex};
use crate::span::SourceFile;
use crate::types::TypeRegistry;

/// Minimum non-runtime function count before engaging sharded parallel compilation.
pub const SHARD_FN_THRESHOLD: usize = 60;

/// Bump whenever `runtime.c` or `KR_SHARED_RUNTIME_H` ABI changes.
const CACHE_SCHEMA_VERSION: &str = "kraken-parallel-c-v2";

#[derive(Debug, Clone, Copy, Default)]
#[allow(dead_code)]
pub struct BuildStats {
    pub sharded: bool,
    pub total_shards: usize,
    pub compiled_shards: usize,
    pub cached_shards: usize,
    pub runtime_cached: bool,
}

/// Counts user/library functions (excluding C-backed `std/os|clock|fs|exec|net|sqlite` wrappers).
pub fn non_runtime_fn_count(module: &IrModule) -> usize {
    module
        .functions
        .iter()
        .chain(module.tests.iter().map(|t| &t.func))
        .filter(|f| !is_std_runtime_fn_name(&f.name))
        .count()
}

/// Returns `true` when `module` is large enough to benefit from parallel sharded compilation.
pub fn should_shard(module: &IrModule) -> bool {
    non_runtime_fn_count(module) >= SHARD_FN_THRESHOLD
}

/// Builds `module` into a native executable at `out_bin`, with the parts that are written in C, selecting either the single-file fast
/// path (small programs) or the parallel sharded build with runtime + shard object caching.
#[allow(clippy::too_many_arguments)]
pub fn build_native(
    module: &IrModule,
    registry: &TypeRegistry,
    out_bin: &Path,
    release: bool,
    check_overflow: bool,
    test_mode: bool,
    werror: bool,
    c_parts: &CParts,
    cpu: &Cpu,
) -> Result<(), Failure> {
    build_native_with_stats(module, registry, out_bin, release, check_overflow, test_mode, werror, c_parts, cpu, None)
        .map(|_| ())
        .map_err(|message| c_parts.explain(&message).unwrap_or_else(|| explain(c_parts.with_file_names(&message))))
}

/// What the system, clang and the linker say on a full disk.
const NO_ROOM: &[&str] = &["No space left on device", "errno=28"];

/// The error for a build that failed with `message`. Without `clang`, only that is worth saying.
pub(crate) fn explain(message: String) -> Failure {
    if let Some(help) = cache::help(&message) {
        return Failure::new("build-failed", message).with_help(help);
    }
    if NO_ROOM.iter().any(|text| message.contains(text)) {
        let help = "free some space, then build again (`kraken doctor` shows the size of the cache)";
        return Failure::new("disk-full", format!("the disk is full\n{message}")).with_help(help);
    }
    let Err(err) = Command::new("clang").arg("--version").output() else {
        return Failure::new("build-failed", message);
    };
    let help = match err.kind() {
        io::ErrorKind::NotFound => "run `kraken doctor` for instructions on installing `clang`",
        _ => "run `kraken doctor` to check your setup",
    };
    Failure::new("no-clang", clang_not_run(&err)).with_help(help)
}

pub(crate) fn clang_not_run(err: &io::Error) -> String {
    match err.kind() {
        io::ErrorKind::NotFound => "could not run `clang`: command not found".to_string(),
        _ => format!("could not run `clang`: {}", why(err)),
    }
}

pub(crate) fn not_written(path: &Path, err: &io::Error) -> String {
    format!("could not write `{}`: {}", path.display(), why(err))
}

fn not_created(path: &Path, err: &io::Error) -> String {
    format!("could not create `{}`: {}", path.display(), why(err))
}

/// Same as `build_native`, returning build statistics for tests.
#[allow(clippy::too_many_arguments)]
fn build_native_with_stats(
    module: &IrModule,
    registry: &TypeRegistry,
    out_bin: &Path,
    release: bool,
    check_overflow: bool,
    test_mode: bool,
    werror: bool,
    c_parts: &CParts,
    cpu: &Cpu,
    cache_root_override: Option<&Path>,
) -> Result<BuildStats, String> {
    if !should_shard(module) {
        let (c_src, callers) = codegen_c::emit_program(module, registry, check_overflow, test_mode);
        let known = Known { callers: &callers, sources: &module.sources };
        codegen_c::compile_c(&c_src, out_bin, release, werror, c_parts, cpu, Some(known))?;
        return Ok(BuildStats {
            sharded: false,
            total_shards: 1,
            compiled_shards: 1,
            cached_shards: 0,
            runtime_cached: false,
        });
    }

    let sharded = emit_c_sharded(
        module,
        registry,
        check_overflow,
        test_mode,
        KR_SHARED_RUNTIME_H,
        KR_TASKS_SHARD_PREAMBLE,
    );

    let cache_root = match cache_root_override {
        Some(root) => root.to_path_buf(),
        None => cache::folder()?,
    };
    compile_sharded(&sharded, &module.sources, out_bin, Mode { release, werror, cpu }, c_parts, &cache_root)
}

/// Says if generated C has the header for TLS, so the program needs [`cached_tls_library`].
pub(crate) fn uses_tls(c: &str) -> bool {
    c.contains("#define KR_STD_TLS\n")
}

/// AWS-LC for this system and this `clang`, for programs that use TLS. It has about 410 files, so it is compiled
/// once and then kept in the cache.
pub(crate) fn cached_tls_library(cache_root: &Path, needed: &Needed) -> Result<PathBuf, String> {
    let platform = awslc::this_platform();
    let mut key = Sha256::new();
    for part in [CACHE_SCHEMA_VERSION, clang_version_string()?, &awslc::key(&platform)] {
        key.update(part.as_bytes());
        key.update(b"\0");
    }
    // A gzip file ends with a checksum of what is in it. That is much faster than reading all 5 MB for each build.
    key.update(&awslc::SOURCE[awslc::SOURCE.len() - 8..]);
    let name = format!("libawslc-{}.a", bytes_to_hex(&key.finalize()));
    if let Some(finished) = cache::finished(&name) {
        return Ok(finished);
    }
    let library = cache_root.join(name);
    make_tls_library_once(cache_root, &library, needed, |dir, out| awslc::build(&platform, dir, &[], out))?;
    Ok(library)
}

/// Says if generated C has the header for `std/compress`, so the program needs [`cached_compress_object`].
pub(crate) fn uses_compress(c: &str) -> bool {
    c.contains("#define KR_STD_COMPRESS\n")
}

/// libdeflate for this system and this `clang`, for programs that use `std/compress`. It is compiled once and then
/// kept in the cache.
pub(crate) fn cached_compress_object(cache_root: &Path, needed: &Needed) -> Result<PathBuf, String> {
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    let flags = [libdeflate::FLAGS, APART].concat();
    let mut key = Sha256::new();
    for part in [CACHE_SCHEMA_VERSION, clang_version_string()?].iter().chain(&flags) {
        key.update(part.as_bytes());
        key.update(b"\0");
    }
    key.update(libdeflate::SOURCE);
    let name = format!("libdeflate-{}.o", bytes_to_hex(&key.finalize()));
    if let Some(finished) = cache::finished(&name) {
        return Ok(finished);
    }
    let object = cache_root.join(name);
    if cache::has(&object) {
        return Ok(object);
    }
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    let source = cache_root.join(format!("tmp_libdeflate_{}_{count}.c", std::process::id()));
    let made = cache::make_folder(cache_root)
        .map_err(|e| not_created(cache_root, &e))
        .and_then(|()| fs::write(&source, libdeflate::SOURCE).map_err(|e| not_written(&source, &e)))
        .and_then(|()| compile_c_to_cached_obj(&source, None, None, &flags, &object, "libdeflate", needed));
    needed.add_if_gone(&source);
    let _ = fs::remove_file(&source);
    match made {
        Ok(()) => Ok(object),
        Err(reason) => Err(format!("could not build the compression library: {reason}")),
    }
}

/// Says that a program shows the list of functions that led to a crash.
pub(crate) const SHOWS_CALLS: &str = "-DKR_SHOWS_CALLS";

/// The code for that, compiled once and then kept in the cache.
pub(crate) fn cached_calls_object(cache_root: &Path, cleans_up: bool, needed: &Needed) -> Result<PathBuf, String> {
    // `-mno-outline` costs 152 bytes. With it, a test can look for moved code in the whole program.
    let mut flags = vec!["-std=c11", "-Oz", "-mno-outline"];
    if cleans_up {
        flags.extend(["-fexceptions", "-DKR_CLEANS_UP"]);
    }
    let mut key = Sha256::new();
    // It is the same with any clang, and asking for the version would take longer than all else here.
    for part in [CACHE_SCHEMA_VERSION].iter().chain(&flags) {
        key.update(part.as_bytes());
        key.update(b"\0");
    }
    key.update(KRAKEN_CALLS_C.as_bytes());
    let object = cache_root.join(format!("calls-{}.o", bytes_to_hex(&key.finalize())));
    if !cache::has(&object) {
        let source = object.with_extension("c");
        // If it can't be written because the disk is full, nothing is gone, and the program is built without the list.
        needed.add(cache_root);
        write_file_once(&source, KRAKEN_CALLS_C, "calls")?;
        needed.add(&source);
        compile_c_to_cached_obj(&source, None, None, &flags, &object, "calls", needed)?;
    }
    needed.add(&object);
    Ok(object)
}

/// Calls `make` with a new folder and the file to write, if there is no `library` yet. Of several builds at the same
/// time, only one makes it, and the others wait for it.
fn make_tls_library_once(
    cache_root: &Path,
    library: &Path,
    needed: &Needed,
    make: impl FnOnce(&Path, &Path) -> Result<(), String>,
) -> Result<(), String> {
    if cache::has(library) {
        return Ok(());
    }
    cache::make_folder(cache_root).map_err(|e| not_created(cache_root, &e))?;
    eprintln!("building the TLS library (cached for later builds; this can take a minute)");

    // The system unlocks it when the file is closed, also if this program is stopped.
    let lock_path = cache_root.join("libawslc.lock");
    let file = fs::OpenOptions::new().write(true).create(true).truncate(false).open(&lock_path);
    // Whoever empties the folder deletes this file too. Then another build can take a new lock and use the folder below.
    needed.add(&lock_path);
    let lock = file.and_then(|f| f.lock().map(|()| f));
    if library.is_file() {
        return Ok(());
    }
    // With the lock, a folder that is still there is from a build that was stopped. Some disks have no locks.
    let dir = cache_root.join(match &lock {
        Ok(_) => "libawslc-build".to_string(),
        Err(_) => format!("libawslc-build-{}", std::process::id()),
    });
    let _ = fs::remove_dir_all(&dir);
    let made = dir.join("libawslc.a");
    let result = cache::make_folder(&dir)
        .map_err(|e| not_created(&dir, &e))
        .and_then(|()| make(&dir, &made))
        .and_then(|()| fs::rename(&made, library).map_err(|e| not_written(library, &e)))
        .inspect(|()| cache::wrote(library));
    let number = |about: std::io::Result<fs::Metadata>| about.map(|about| about.ino()).ok();
    if lock.is_err() || lock.is_ok_and(|file| number(file.metadata()) == number(fs::metadata(&lock_path))) {
        let _ = fs::remove_dir_all(&dir);
    }
    result.map_err(|reason| {
        if reason.starts_with("TLS ") {
            return reason;
        }
        format!("could not build the TLS library: {reason}")
    })
}

/// For the linker in a release build, so that a program has no code that it doesn't use. The parts of a program see
/// each other's functions, and clang keeps all of those. Debug builds go without it: on Linux, they took 4 to 9%
/// longer with it when only the linker had something to do.
const DROP_UNUSED: &str =
    if cfg!(target_os = "macos") { "-Wl,-dead_strip" } else { "-Wl,--gc-sections" };

/// Leaves out what `calls::DESCRIBE` is for.
const NO_DEBUG_INFO: &str = "-Wl,-S";

/// On macOS, a program has a list of the names of all its functions for others, as a library has. Linux only does
/// that when asked. This leaves the list empty. `-no_exported_symbols` does the same, but only since Xcode 14.
const NO_NAMES: &[&str] =
    if cfg!(target_os = "macos") { &["-Wl,-exported_symbols_list,/dev/null"] } else { &[] };

/// For the linker in a release build. C code can load a library while the program runs, and that library can look
/// for functions of the program by their names. So a program with C parts keeps the list.
pub(crate) fn release_link_flags(c_parts: &CParts) -> Vec<&'static str> {
    let no_names = if c_parts.is_empty() { NO_NAMES } else { &[] };
    [&[DROP_UNUSED, NO_DEBUG_INFO], no_names].concat()
}

/// For each file, so that the linker can drop single functions. On macOS it always can.
pub(crate) const APART: &[&str] =
    if cfg!(target_os = "macos") { &[] } else { &["-ffunction-sections", "-fdata-sections"] };

/// For every file of a release build.
/// `-fno-math-errno`: Kraken never reads C's `errno` after a math function, so clang can use single instructions for
/// them (`fsqrt`, `frint*`).
/// `-mno-outline`: for ARM, Apple's clang moves equal pieces of code into small functions of their own to save space,
/// also out of loops, and each round then has two jumps more. Without that, the code of most programs changes by less
/// than 1%. In small ones it can be 4% bigger.
/// `-falign-functions=64`: each function starts at a new part of 64 bytes, which is how much a processor with x86-64 loads
/// at once. Without that, a change anywhere in a program moves all functions behind it, and the same loop can then take
/// up to 10% longer. The code gets 1 to 4% bigger.
pub(crate) const FAST: &[&str] = if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    &["-O3", "-fno-math-errno", "-mno-outline", "-falign-functions=64"]
} else {
    &["-O3", "-fno-math-errno", "-mno-outline"]
};

/// For a debugger, in a debug build. `calls.rs` reads version 4 too.
pub(crate) const DEBUG: &str = "-gdwarf-4";

/// On macOS, what a debugger needs stays in the object files. This puts it next to the program.
pub(crate) fn keep_debug_info(program: &Path) -> Result<(), String> {
    let mut to = program.as_os_str().to_owned();
    to.push(".dSYM");
    let out = Command::new("dsymutil").arg(program).arg("-o").arg(to).output();
    let out = out.map_err(|err| format!("could not run `dsymutil`: {}", why(&err)))?;
    if out.status.success() { Ok(()) } else { Err(format!("`dsymutil` failed:\n{}", String::from_utf8_lossy(&out.stderr))) }
}

/// For a program where a crash closes what its task owned.
pub(crate) const CLEANS_UP_FLAGS: [&str; 1] = ["-fexceptions"];

/// What finds the way back through the functions after a crash. On Linux it is a library of its own, and the
/// program has to work on a computer that doesn't have it.
#[cfg(target_os = "linux")]
pub(crate) const CLEANS_UP_LINK: &str = "-static-libgcc";

/// In a release build, the same flags as `codegen_c::compile_c` for a program in one file.
fn common_compile_flags(release: bool, werror: bool, cleans_up: bool, cpu: &Cpu) -> Vec<&str> {
    let mut flags = c_flags(werror);
    if release {
        flags.extend(FAST);
        flags.extend(APART);
        flags.extend(calls::DESCRIBE);
    } else {
        flags.push("-O0");
        flags.push(DEBUG);
    }
    if cleans_up {
        flags.extend(CLEANS_UP_FLAGS);
    }
    #[cfg(target_os = "linux")]
    flags.push("-fstack-clash-protection");
    flags.extend(cpu.flags());
    flags
}

fn runtime_compile_flags(release: bool, werror: bool, cleans_up: bool, cpu: &Cpu) -> Vec<&str> {
    let mut flags = c_flags(werror);
    if release {
        flags.extend(FAST);
        flags.extend(APART);
    } else {
        // Keep the shared runtime fast while retaining debug symbols in debug builds.
        flags.push("-O2");
        flags.push(DEBUG);
    }
    if cleans_up {
        flags.extend(CLEANS_UP_FLAGS);
    }
    #[cfg(target_os = "linux")]
    flags.push("-fstack-clash-protection");
    flags.extend(cpu.flags());
    flags.push(SHOWS_CALLS);
    flags
}

fn build_runtime_c(uses_tasks: bool, cleans_up: bool, uses_writers: bool) -> String {
    let mut src = String::with_capacity(KRAKEN_RUNTIME_H.len() + KRAKEN_TEXT_H.len() + 4096);
    if uses_tasks {
        src.push_str("#define KR_TASKS 1\n");
    }
    if uses_writers {
        src.push_str(codegen_c::USES_WRITERS);
    }
    if cleans_up {
        // `kr_crash` is in the piece with the tasks.
        src.push_str(codegen_c::CLEANS_UP);
        src.push_str("#define KR_CRASH_LINK extern\n");
    }
    src.push_str(codegen_c::SHOWS);
    // Export `kr_hash_keys` with external linkage so `kr_hash_u64` stays inlineable in shards
    // while sharing the single OS-randomized hash key initialized in `runtime.o`.
    let rt_body = KRAKEN_RUNTIME_H.replacen(
        "static KrHashKeys kr_hash_keys;",
        "extern KrHashKeys kr_hash_keys;\nKrHashKeys kr_hash_keys;",
        1,
    );
    src.push_str(&rt_body);
    src.push_str(KRAKEN_TEXT_H);
    src.push_str(SHOW_HELPERS);
    src.push_str(KR_RUNTIME_EXPORTS_C);
    if uses_tasks {
        src.push_str(KR_RUNTIME_TASKS_EXPORTS_C);
    }
    src
}

fn runtime_object_key(version: &str, flags: &[&str], cpu: &Cpu, runtime_c: &str) -> String {
    let mut h = Sha256::new();
    h.update(CACHE_SCHEMA_VERSION.as_bytes());
    h.update(b"\0runtime\0");
    h.update(version.as_bytes());
    h.update(b"\0");
    for f in flags {
        h.update(f.as_bytes());
        h.update(b"\0");
    }
    h.update(cpu.meaning.as_bytes());
    h.update(runtime_c.as_bytes());
    h.hex_digest()
}

fn compile_c_to_cached_obj(
    src_path: &Path,
    include_dir: Option<&Path>,
    pch_path: Option<&Path>,
    flags: &[&str],
    final_obj: &Path,
    label: &str,
    needed: &Needed,
) -> Result<(), String> {
    static TMP_SEQ: AtomicUsize = AtomicUsize::new(0);
    let pid = std::process::id();
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_obj = final_obj.with_file_name(format!("tmp_{label}_{pid}_{seq}.o"));

    let mut cmd = clang();
    cmd.args(flags);
    if let Some(inc) = include_dir {
        cmd.arg("-I").arg(inc);
    }
    if let Some(pch) = pch_path {
        cmd.arg("-include-pch").arg(pch);
    }
    cmd.arg("-c").arg(src_path).arg("-o").arg(&tmp_obj);

    let out = cmd.output().map_err(|e| {
        let _ = fs::remove_file(&tmp_obj);
        clang_not_run(&e)
    })?;
    if !out.status.success() {
        let _ = fs::remove_file(&tmp_obj);
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!("`clang` failed:\n{stderr}"));
    }

    if let Err(err) = fs::rename(&tmp_obj, final_obj) {
        let _ = fs::remove_file(&tmp_obj);
        needed.add(final_obj);
        if !final_obj.is_file() {
            return Err(not_written(final_obj, &err));
        }
    }
    needed.add(final_obj);
    cache::wrote(final_obj);
    Ok(())
}

struct CompileJob<'f> {
    src_path: PathBuf,
    obj_path: PathBuf,
    flags: Vec<&'f str>,
    include_dir: Option<PathBuf>,
    pch_path: Option<PathBuf>,
    label: String,
    weight: usize,
}

/// The time of every shared header. Clang refuses a compiled header if its source has another time than before. With
/// this one, a header that somebody deleted can be written again.
const HEADER_TIME: Duration = Duration::from_secs(1_000_000_000);

/// Atomically writes `contents` to `dest` only if `dest` does not already exist.
fn write_file_once(dest: &Path, contents: &str, label: &str) -> Result<(), String> {
    if dest.is_file() {
        return Ok(());
    }
    static ONCE_SEQ: AtomicUsize = AtomicUsize::new(0);
    let pid = std::process::id();
    let seq = ONCE_SEQ.fetch_add(1, Ordering::Relaxed);
    let parent = dest.parent().unwrap_or_else(|| Path::new("."));
    let tmp = parent.join(format!("tmp_{label}_{pid}_{seq}"));
    let write = |mut file: fs::File| file.write_all(contents.as_bytes()).and_then(|()| file.set_modified(UNIX_EPOCH + HEADER_TIME));
    fs::File::create(&tmp).and_then(write).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        not_written(&tmp, &e)
    })?;
    match fs::hard_link(&tmp, dest) {
        Ok(()) => {
            let _ = fs::remove_file(&tmp);
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            let _ = fs::remove_file(&tmp);
            Ok(())
        }
        Err(_) => {
            // Fallback on filesystems without hard links.
            if dest.is_file() {
                let _ = fs::remove_file(&tmp);
                return Ok(());
            }
            if let Err(err) = fs::rename(&tmp, dest)
                && !dest.is_file()
            {
                let _ = fs::remove_file(&tmp);
                return Err(not_written(dest, &err));
            }
            Ok(())
        }
    }
}

fn ensure_cached_pch(
    pch_dir: &Path,
    header_hash_hex: &str,
    header_contents: &str,
    shard_flags: &[&str],
    needed: &Needed,
) -> Result<PathBuf, String> {
    static PCH_SEQ: AtomicUsize = AtomicUsize::new(0);
    cache::make_folder(pch_dir).map_err(|e| not_created(pch_dir, &e))?;
    needed.add(pch_dir);

    let cached_h = pch_dir.join(format!("header-{header_hash_hex}.h"));
    let cached_pch = pch_dir.join(format!("header-{header_hash_hex}.pch"));
    let written = write_file_once(&cached_h, header_contents, "pch_h");
    needed.add(&cached_h);
    written?;
    if cache::has(&cached_pch) {
        needed.add(&cached_pch);
        return Ok(cached_pch);
    }

    let pid = std::process::id();
    let seq = PCH_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_pch = pch_dir.join(format!("tmp_pch_{pid}_{seq}.pch"));

    let mut cmd = clang();
    cmd.args(shard_flags)
        .arg("-x")
        .arg("c-header")
        .arg(&cached_h)
        .arg("-o")
        .arg(&tmp_pch);
    let out = cmd.output().map_err(|e| {
        let _ = fs::remove_file(&tmp_pch);
        clang_not_run(&e)
    })?;
    if !out.status.success() {
        let _ = fs::remove_file(&tmp_pch);
        return Err(format!(
            "`clang` failed:\n{}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }

    let renamed = fs::rename(&tmp_pch, &cached_pch);
    needed.add(&cached_pch);
    if let Err(err) = renamed {
        let _ = fs::remove_file(&tmp_pch);
        if !cached_pch.is_file() {
            return Err(not_written(&cached_pch, &err));
        }
    }
    cache::wrote(&cached_pch);
    Ok(cached_pch)
}

/// The largest function that other files get a copy of, with the static functions it calls. See `size_of_code`.
const MAX_SHARED_FN: usize = 800;

/// A function up to this size without a call is hardly longer than a call of it, so there is always a copy.
const ALWAYS_SHARED_FN: usize = 100;

/// The most calls in one. Clang counts 25 for a call and only puts a function into another one up to 250, so a copy with
/// more calls would nearly always be for nothing.
const MAX_SHARED_CALLS: usize = 8;

/// The same for a function that only calculates, without a jump or a call. Its code is long in C and short for the
/// processor: `fe_sq` and `fe_mul` of `std/crypto` have 4,900 and 6,600 bytes, and `x25519` takes 20 % longer without a
/// copy of them in its loop.
const MAX_SHARED_CALCULATION: usize = 8000;

/// True if the function only calculates, from its start to its end.
fn is_calculation(function: &str) -> bool {
    let body = function.split_once('\n').map_or("", |(_, body)| body);
    !body.contains("goto ") && !body.contains("KR_UNLIKELY(") && number_of_calls(function) == 0
}

/// The bytes of C in a function that clang makes code from. What only declares a variable or tells clang what is always
/// true doesn't count, and neither do the marks in front of calls. A long name counts like a short one: the ones of the
/// library often have more than 40 bytes.
fn size_of_code(function: &str) -> usize {
    const ALWAYS: &str = "KR_ALWAYS(";
    const LONG_NAME: usize = 16;
    let size_of = |c: &str| {
        let names: usize = generated_names(c).map(|name| name.len().saturating_sub(LONG_NAME)).sum();
        c.len().saturating_sub(names + calls::size_of_marks(c))
    };
    let size_of_line = |line: &str| {
        let line = line.trim_start();
        if line.starts_with("KR_UNUSED ") {
            return 0;
        }
        let (mut size, mut rest) = (size_of(line), line);
        while let Some(at) = rest.find(ALWAYS) {
            rest = &rest[at..];
            let mut open = 0;
            let end = rest.find(|ch: char| {
                open += i32::from(ch == '(') - i32::from(ch == ')');
                ch == ')' && open == 0
            });
            // With the `)` and the `;`.
            let (condition, after) = rest.split_at(end.map_or(rest.len(), |end| (end + 2).min(rest.len())));
            size = size.saturating_sub(size_of(condition));
            rest = after;
        }
        size
    };
    // The first line is the head.
    function.lines().skip(1).map(size_of_line).sum()
}

/// How often a function calls a generated one.
fn number_of_calls(function: &str) -> usize {
    let body = function.split_once('\n').map_or("", |(_, body)| body);
    let word_before = |at: usize| body[..at].rsplit(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_').next();
    body.match_indices('(').filter(|(at, _)| word_before(*at).is_some_and(|word| word.starts_with("kr_"))).count()
}

/// The names in the loops of a function: between the start of a block and a jump back to it.
fn names_in_loops(function: &str) -> impl Iterator<Item = &str> {
    let lines: Vec<&str> = function.lines().collect();
    let mut blocks: HashMap<&str, usize> = HashMap::new();
    // How many loops start at each line, minus how many ended just before it.
    let mut changes = vec![0isize; lines.len() + 1];
    for (at, line) in lines.iter().enumerate() {
        if let Some((block, "")) = line.trim_start().split_once(":;") {
            blocks.insert(block, at);
        }
        for jump in line.split("goto ").skip(1) {
            if let Some(start) = jump.split(';').next().and_then(|to| blocks.get(to)) {
                changes[*start] += 1;
                changes[at + 1] -= 1;
            }
        }
    }
    let mut loops = 0;
    let in_loops = lines.into_iter().zip(changes).filter(move |(_, change)| {
        loops += change;
        loops > 0
    });
    in_loops.flat_map(|(line, _)| generated_names(line))
}

/// A function in one of the generated files.
struct CFn<'a> {
    file: usize,
    text: &'a str,
    /// Where it starts in its file.
    at: usize,
    /// See `size_of_code`.
    size: usize,
    /// Only seen in its own file, so a copy of a function that calls it needs a copy of this one too.
    is_static: bool,
}

/// The words in C code that can name something Kraken generated.
fn generated_names(c: &str) -> impl Iterator<Item = &str> {
    c.split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_')
        .filter(|word| ["kr_", "Kr", "KR_"].iter().any(|start| word.trim_start_matches('_').starts_with(start)))
}

/// What a line declares for a closure, if it does: the struct with its variables, or the places of its checks. Only
/// the file with the closure has them, so a copy needs them like a static function.
fn declared_for_closure(line: &str) -> Option<&str> {
    let name = match line.strip_prefix("typedef struct { ") {
        Some(fields) => fields.strip_suffix(';')?.rsplit(' ').next()?,
        None => line.strip_prefix("extern const KrAt ")?.split('[').next()?,
    };
    ["KrOutside_", "kr_at_"].iter().any(|start| name.starts_with(start)).then_some(name)
}

/// The functions in a generated file, by name, and every name the file has outside of them. A function starts
/// with a line that ends in `) {`, and ends with the first `}` that is not indented.
fn functions(file: usize, c: &str) -> (Vec<(&str, CFn<'_>)>, HashSet<&str>) {
    let mut found = Vec::new();
    let mut outside = HashSet::new();
    let mut at = 0;
    while at < c.len() {
        let line_end = c[at..].find('\n').map_or(c.len(), |len| at + len);
        let line = &c[at..line_end];
        let starts = line.ends_with(") {") && line.starts_with(|ch: char| ch.is_ascii_alphabetic());
        let end = if starts { c[line_end..].find("\n}\n").map(|len| line_end + len + 3) } else { None };
        let Some(end) = end else {
            outside.extend(generated_names(line));
            let end = (line_end + 1).min(c.len());
            if let Some(name) = declared_for_closure(line) {
                found.push((name, CFn { file, text: &c[at..end], at, size: 0, is_static: true }));
            }
            at = line_end + 1;
            continue;
        };
        // The name is the word before the first `(`.
        let before = &line[..line.find('(').unwrap_or(0)];
        let name = before.rsplit([' ', '*']).next().unwrap_or("");
        let is_static = before.split(' ').any(|word| word == "static");
        outside.extend(generated_names(line));
        let text = &c[at..end];
        found.push((name, CFn { file, text, at, size: size_of_code(text), is_static }));
        at = end;
    }
    (found, outside)
}

/// A file with a declaration of each function it names, right after the shared header. The header has none of them, so
/// that a new function only changes the files that use it.
fn with_declared(declared: &[Declared], c: &str) -> String {
    const HEADER: &str = "#include \"kr_shared.h\"\n";
    let Some(at) = c.find(HEADER).map(|at| at + HEADER.len()) else { return c.to_string() };
    let at = at + if c[at..].starts_with("#endif\n") { "#endif\n".len() } else { 0 };
    [&c[..at], &codegen_c::declared_for(declared, c), &c[at..]].concat()
}

/// The files, each with copies of the small functions it calls from other files. The compiler can inline them,
/// and never makes code for the copies themselves, so each function still has one definition for the linker.
/// Unlike `-flto`, this works with every linker, and files that did not change stay in the cache.
fn with_copies_to_inline<'a>(header: &'a str, declared: &'a [Declared], files: &[&'a str]) -> Vec<String> {
    let declared: HashSet<&str> = generated_names(header).chain(declared.iter().map(|one| &one.name[..])).collect();
    let (found, mut own): (Vec<_>, Vec<_>) = files.iter().enumerate().map(|(file, c)| functions(file, c)).unzip();
    for names in &mut own {
        names.retain(|name| !declared.contains(name));
    }
    // Two files can have different static functions with the same name.
    let mut statics: HashMap<(usize, &str), &CFn> = HashMap::new();
    let mut shared: HashMap<&str, &CFn> = HashMap::new();
    for (name, function) in found.iter().flatten() {
        if function.is_static {
            statics.insert((function.file, *name), function);
        } else if declared.contains(name) {
            shared.insert(*name, function);
        }
    }

    // The static functions that a function needs, in the order of their file, so nearly each is there before it is
    // called. Nothing if they are too large together, or need anything else that only their own file has.
    let statics_of = |first: &CFn<'a>| -> Option<Vec<&'a str>> {
        let mut names: Vec<&'a str> = Vec::new();
        let mut size = 0;
        let mut next = Some(first);
        let mut done = 0;
        while let Some(function) = next {
            size += function.size;
            // A variable that is `static` in a function must not exist twice.
            let body = &function.text[function.text.find('{').unwrap_or(0)..];
            let most = if names.is_empty() && is_calculation(function.text) { MAX_SHARED_CALCULATION } else { MAX_SHARED_FN };
            if size > most || function.text.contains("KR_NOINLINE") || body.contains("static ") {
                return None;
            }
            for word in generated_names(function.text).filter(|word| own[first.file].contains(word)) {
                if !statics.contains_key(&(first.file, word)) {
                    return None;
                }
                if !names.contains(&word) {
                    names.push(word);
                }
            }
            next = names.get(done).map(|name| statics[&(first.file, *name)]);
            done += 1;
        }
        names.sort_unstable_by_key(|name| statics[&(first.file, *name)].at);
        Some(names)
    };
    let with_few_calls = shared.iter().filter(|(_, function)| number_of_calls(function.text) <= MAX_SHARED_CALLS);
    let small: HashMap<&str, Vec<&str>> =
        with_few_calls.filter_map(|(name, function)| Some((*name, statics_of(function)?))).collect();

    let is_tiny = |function: &CFn| function.size <= ALWAYS_SHARED_FN && number_of_calls(function.text) == 0;
    let tiny: HashSet<&str> = small.keys().copied().filter(|name| is_tiny(shared[name])).collect();

    let with_copies = |(file, c): (usize, &&str)| {
        // After the line that includes the header, or nowhere if the file has none.
        let Some(start) = c.find("#endif\n").map(|at| at + "#endif\n".len()) else { return c.to_string() };
        let mut room = (c.len() / 4).max(16 * 1024);
        let mut out = c[..start].to_string();
        let mut seen: HashSet<&str> = HashSet::new();
        // The static functions that are in this file already, with the file each is from.
        let mut has: HashMap<&str, usize> = HashMap::new();
        has.extend(statics.keys().filter(|(home, _)| *home == file).map(|(home, name)| (*name, *home)));
        // A copy only pays off where a call is most of the work: in a loop, in a function that is small itself, or if the
        // copy is as short as the call. Anywhere else, it would only make the build longer.
        let calls_of = |function: &CFn<'a>| -> Vec<&'a str> {
            let is_small = function.size <= MAX_SHARED_FN;
            if is_small {
                return generated_names(function.text).collect();
            }
            let tiny = generated_names(function.text).filter(|name| tiny.contains(name));
            names_in_loops(function.text).chain(tiny).collect()
        };
        let mut calls: Vec<&str> = found[file].iter().flat_map(|(_, function)| calls_of(function)).collect();
        // A copy can call another small function, so this looks five calls deep. `random.pick` needs that many.
        for _ in 0..5 {
            let mut names = std::mem::take(&mut calls);
            names.retain(|name| small.contains_key(name) && shared[name].file != file && seen.insert(*name));
            // Always in the same order, or the cache would never have the file.
            names.sort_unstable_by_key(|name| (shared[name].size, *name));
            for name in names {
                let function = shared[name];
                let needed = &small[name];
                let size = function.size + needed.iter().map(|name| statics[&(function.file, *name)].size).sum::<usize>();
                let taken = needed.iter().any(|name| has.get(name).is_some_and(|home| *home != function.file));
                if taken || size > room {
                    continue;
                }
                room -= size;
                for (i, name) in needed.iter().enumerate() {
                    let copy = statics[&(function.file, *name)];
                    if has.insert(*name, function.file).is_none() {
                        // Two versions of functions with closures can call each other, so one is called before it is there.
                        for later in needed[i + 1..].iter().filter(|later| generated_names(copy.text).any(|name| name == **later)) {
                            let head = statics[&(function.file, *later)].text.split(" {\n").next().unwrap_or("");
                            out.push_str(head);
                            out.push_str(";\n");
                        }
                        out.push_str(copy.text);
                    }
                    calls.extend(calls_of(copy));
                }
                out.push_str("extern inline __attribute__((gnu_inline)) ");
                out.push_str(function.text);
                calls.extend(calls_of(function));
            }
        }
        out.push_str(&c[start..]);
        out
    };
    files.iter().enumerate().map(with_copies).collect()
}

/// Says if a file doesn't need the compiled shared header.
fn is_separate(label: &str) -> bool {
    matches!(label, "std_main" | "checks")
}

/// The pieces of machine code in an object file of the cache. They are in the cache too.
fn cached_pieces(object: &Path, c: &str) -> Option<Pieces> {
    let kept = object.with_extension("calls");
    if cache::has(&kept)
        && let Some(pieces) = fs::read_to_string(&kept).ok().and_then(|text| Pieces::from_text(&text))
    {
        return Some(pieces);
    }
    let pieces = Pieces::read(object, c)?;
    let _ = fs::write(&kept, pieces.to_text());
    Some(pieces)
}

/// How the C code is compiled.
#[derive(Clone, Copy)]
pub(crate) struct Mode<'a> {
    pub release: bool,
    /// A warning of clang is an error.
    pub werror: bool,
    pub cpu: &'a Cpu,
}

fn compile_sharded(
    sharded: &codegen_c::ShardedC,
    sources: &[(SourceFile, usize)],
    out_bin: &Path,
    mode: Mode,
    c_parts: &CParts,
    cache_root: &Path,
) -> Result<BuildStats, String> {
    cache::again_if_gone(cache_root, |needed| {
        compile_sharded_once(sharded, sources, out_bin, mode, c_parts, cache_root, needed)
    })
}

fn compile_sharded_once(
    sharded: &codegen_c::ShardedC,
    sources: &[(SourceFile, usize)],
    out_bin: &Path,
    Mode { release, werror, cpu }: Mode,
    c_parts: &CParts,
    cache_root: &Path,
    needed: &Needed,
) -> Result<BuildStats, String> {
    static BUILD_SEQ: AtomicUsize = AtomicUsize::new(0);

    let version = clang_version_string()?;
    let cache_root = cache_root.to_path_buf();
    let shards_cache_dir = cache_root.join("shards");
    let pch_cache_dir = cache_root.join("pch");
    cache::make_folder(&shards_cache_dir).map_err(|e| not_created(&shards_cache_dir, &e))?;
    needed.add(&shards_cache_dir);

    let shard_flags = common_compile_flags(release, werror, sharded.cleans_up, cpu);
    let rt_flags = runtime_compile_flags(release, werror, sharded.cleans_up, cpu);

    // Prepare runtime.o lookup.
    let runtime_c = build_runtime_c(sharded.uses_tasks, sharded.cleans_up, sharded.uses_writers);
    let rt_hash = runtime_object_key(version, &rt_flags, cpu, &runtime_c);
    let rt_obj_path = cache_root.join(format!("runtime-{rt_hash}.o"));
    let runtime_cached = cache::has(&rt_obj_path);
    if runtime_cached {
        needed.add(&rt_obj_path);
    }

    // Hash `kr_shared.h` + flags + clang version once as the shared prefix for all shard keys.
    let mut header_hasher = Sha256::new();
    header_hasher.update(CACHE_SCHEMA_VERSION.as_bytes());
    header_hasher.update(b"\0shard\0");
    header_hasher.update(version.as_bytes());
    header_hasher.update(b"\0");
    for f in &shard_flags {
        header_hasher.update(f.as_bytes());
        header_hasher.update(b"\0");
    }
    header_hasher.update(cpu.meaning.as_bytes());
    header_hasher.update(sharded.shared_header.as_bytes());
    let shared_prefix_hash = header_hasher.finalize();
    let shared_prefix_hex = bytes_to_hex(&shared_prefix_hash);

    let mut fn_shards: Vec<&str> = vec![&sharded.helpers_shard];
    fn_shards.extend(sharded.user_shards.iter().map(String::as_str));
    // The copies are part of the key in the cache, so a file is compiled again if a function in it changes.
    let with_copies = if release {
        with_copies_to_inline(&sharded.shared_header, &sharded.declared, &fn_shards)
    } else {
        Vec::new()
    };
    if release {
        fn_shards = with_copies.iter().map(String::as_str).collect();
    }
    let fn_shards: Vec<String> = fn_shards.iter().map(|c| with_declared(&sharded.declared, c)).collect();
    let std_main_shard = sharded.std_main_shard.as_ref().map(|c| with_declared(&sharded.declared, c));

    // Collect every shard's source in deterministic link order.
    let mut shard_sources: Vec<(String, &str)> =
        Vec::with_capacity(sharded.user_shards.len() + 2);
    shard_sources.push(("helpers".to_string(), &fn_shards[0]));
    if let Some(std_src) = &std_main_shard {
        shard_sources.push(("std_main".to_string(), std_src));
    }
    shard_sources.push(("checks".to_string(), &sharded.checks_shard));
    for (idx, src) in fn_shards[1..].iter().enumerate() {
        shard_sources.push((format!("shard_{idx}"), src));
    }

    let total_shards = shard_sources.len();
    let mut shard_obj_paths: Vec<PathBuf> = Vec::with_capacity(total_shards);
    let mut uncached_shards: Vec<(usize, String, &str, PathBuf)> = Vec::new();

    for (idx, (label, src)) in shard_sources.iter().enumerate() {
        let mut sh = Sha256::new();
        sh.update(&shared_prefix_hash);
        sh.update(src.as_bytes());
        let key = sh.hex_digest();
        let obj_path = shards_cache_dir.join(format!("shard-{key}.o"));
        if cache::has(&obj_path) {
            needed.add(&obj_path);
        } else {
            uncached_shards.push((idx, label.clone(), *src, obj_path.clone()));
        }
        shard_obj_paths.push(obj_path);
    }

    let compiled_shards = uncached_shards.len();
    let cached_shards = total_shards - compiled_shards;

    // Create a temporary workspace only if at least one C file needs compilation.
    let need_temp_dir = !runtime_cached || !uncached_shards.is_empty();
    // Beside clang, so nobody waits for it.
    let _tidying = need_temp_dir.then(|| cache::tidy(&cache_root));
    let build_dir = if need_temp_dir {
        let pid = std::process::id();
        let seq = BUILD_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!("kraken_par_{pid}_{seq}"));
        fs::create_dir_all(&dir).map_err(|e| not_created(&dir, &e))?;
        Some(dir)
    } else {
        None
    };

    // Guard ensuring temporary build directory cleanup on all exit paths.
    struct DirCleanup(Option<PathBuf>);
    impl Drop for DirCleanup {
        fn drop(&mut self) {
            if let Some(dir) = &self.0 {
                let _ = fs::remove_dir_all(dir);
            }
        }
    }
    let _cleanup = DirCleanup(build_dir.clone());

    let pch_disabled = env::var_os("KRAKEN_NO_PCH").is_some_and(|v| v == "1");
    let non_std_uncached = uncached_shards
        .iter()
        .filter(|(_, label, _, _)| !is_separate(label))
        .count();
    let cached_pch_candidate = pch_cache_dir.join(format!("header-{shared_prefix_hex}.pch"));
    let want_pch = !pch_disabled
        && non_std_uncached > 0
        && (cached_pch_candidate.is_file() || non_std_uncached >= 4);

    // Prepare temporary source files before entering parallel phase.
    let mut rt_src_path: Option<PathBuf> = None;
    let mut separate_jobs: Vec<CompileJob> = Vec::new();
    let mut shard_jobs: Vec<CompileJob> = Vec::new();

    if let Some(dir) = &build_dir {
        if !uncached_shards.is_empty() && (!want_pch || sharded.std_main_shard.is_some()) {
            let header_path = dir.join("kr_shared.h");
            fs::write(&header_path, &sharded.shared_header).map_err(|e| not_written(&header_path, &e))?;
        }

        if !runtime_cached {
            let p = dir.join("runtime.c");
            fs::write(&p, &runtime_c)
                .map_err(|e| not_written(&p, &e))?;
            rt_src_path = Some(p);
        }

        for (_idx, label, src, obj_path) in uncached_shards {
            let src_path = dir.join(format!("{label}.c"));
            fs::write(&src_path, src)
                .map_err(|e| not_written(&src_path, &e))?;
            let job = CompileJob {
                src_path,
                obj_path,
                flags: shard_flags.clone(),
                include_dir: Some(dir.clone()),
                pch_path: None,
                label: label.clone(),
                weight: src.len(),
            };
            if is_separate(&label) {
                separate_jobs.push(job);
            } else {
                shard_jobs.push(job);
            }
        }
    }

    // Phase 1: Build PCH (if needed) IN PARALLEL with `runtime.o`, `sqlite3.o`, libdeflate, AWS-LC, and the separate files!
    let sqlite_obj: Mutex<Option<Result<PathBuf, String>>> = Mutex::new(None);
    let tls_library: Mutex<Option<Result<PathBuf, String>>> = Mutex::new(None);
    let compress_obj: Mutex<Option<Result<PathBuf, String>>> = Mutex::new(None);
    let rt_res: Mutex<Option<Result<(), String>>> = Mutex::new(None);
    let separate_err: Mutex<Option<String>> = Mutex::new(None);
    let pch_res: Mutex<Option<Result<PathBuf, String>>> = Mutex::new(None);

    let need_phase1 = want_pch
        || rt_src_path.is_some()
        || sharded.uses_sqlite
        || sharded.uses_tls
        || sharded.uses_compress
        || !separate_jobs.is_empty();

    if need_phase1 {
        std::thread::scope(|s| {
            if want_pch {
                let pch_dir_ref = &pch_cache_dir;
                let hex_ref = &shared_prefix_hex;
                let hdr_ref = &sharded.shared_header;
                let flags_ref = &shard_flags;
                let slot = &pch_res;
                s.spawn(move || {
                    let res = ensure_cached_pch(pch_dir_ref, hex_ref, hdr_ref, flags_ref, needed);
                    *slot.lock().unwrap() = Some(res);
                });
            }
            if let Some(rt_src) = rt_src_path.as_deref() {
                let rt_obj_ref = &rt_obj_path;
                let rt_flags_ref = &rt_flags;
                let slot = &rt_res;
                s.spawn(move || {
                    let res = compile_c_to_cached_obj(
                        rt_src,
                        None,
                        None,
                        rt_flags_ref,
                        rt_obj_ref,
                        "runtime",
                        needed,
                    );
                    *slot.lock().unwrap() = Some(res);
                });
            }
            if sharded.uses_sqlite {
                let slot = &sqlite_obj;
                s.spawn(move || {
                    let res = codegen_c::cached_sqlite_object(release, &[], needed);
                    *slot.lock().unwrap() = Some(res);
                });
            }
            if sharded.uses_tls {
                let slot = &tls_library;
                let cache_ref = &cache_root;
                s.spawn(move || {
                    let res = cached_tls_library(cache_ref, needed);
                    *slot.lock().unwrap() = Some(res);
                });
            }
            if sharded.uses_compress {
                let slot = &compress_obj;
                let cache_ref = &cache_root;
                s.spawn(move || {
                    let res = cached_compress_object(cache_ref, needed);
                    *slot.lock().unwrap() = Some(res);
                });
            }
            for job in &separate_jobs {
                let slot = &separate_err;
                s.spawn(move || {
                    let res = compile_c_to_cached_obj(
                        &job.src_path,
                        job.include_dir.as_deref(),
                        None,
                        &job.flags,
                        &job.obj_path,
                        &job.label,
                        needed,
                    );
                    if let Err(err) = res {
                        *slot.lock().unwrap() = Some(err);
                    }
                });
            }
        });
    }

    if let Some(Err(e)) = rt_res.into_inner().unwrap() {
        return Err(e);
    }
    if let Some(e) = separate_err.into_inner().unwrap() {
        return Err(e);
    }
    let sqlite_path = match sqlite_obj.into_inner().unwrap() {
        Some(Ok(p)) => Some(p),
        Some(Err(e)) => return Err(e),
        None => None,
    };
    let tls_path = tls_library.into_inner().unwrap().transpose()?;
    let compress_path = compress_obj.into_inner().unwrap().transpose()?;
    [&sqlite_path, &tls_path, &compress_path].into_iter().flatten().for_each(|path| needed.add(path));
    let pch_path = match pch_res.into_inner().unwrap() {
        Some(Ok(p)) => Some(p),
        Some(Err(e)) => return Err(e),
        None => None,
    };

    // Phase 2: Compile all remaining user/helper shards in parallel (LPT: largest first).
    if let Some(pch) = &pch_path {
        for job in &mut shard_jobs {
            job.pch_path = Some(pch.clone());
        }
    }
    shard_jobs.sort_by(|a, b| b.weight.cmp(&a.weight));

    let first_err: Mutex<Option<String>> = Mutex::new(None);
    let next_job = AtomicUsize::new(0);
    let max_workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(1, 16);
    let worker_count = shard_jobs.len().min(max_workers);

    if worker_count > 0 {
        std::thread::scope(|s| {
            for _ in 0..worker_count {
                let jobs_ref = &shard_jobs;
                let next_ref = &next_job;
                let err_ref = &first_err;
                s.spawn(move || loop {
                    if err_ref.lock().unwrap().is_some() {
                        break;
                    }
                    let idx = next_ref.fetch_add(1, Ordering::Relaxed);
                    let Some(job) = jobs_ref.get(idx) else {
                        break;
                    };
                    if let Err(err) = compile_c_to_cached_obj(
                        &job.src_path,
                        job.include_dir.as_deref(),
                        job.pch_path.as_deref(),
                        &job.flags,
                        &job.obj_path,
                        &job.label,
                        needed,
                    ) {
                        let mut guard = err_ref.lock().unwrap();
                        if guard.is_none() {
                            *guard = Some(err);
                        }
                        break;
                    }
                });
            }
        });
    }

    if let Some(err) = first_err.into_inner().unwrap() {
        return Err(err);
    }

    // Final link step: invoke clang once over all cached/compiled `.o` files.
    let mut link = clang();
    let pieces: Vec<Pieces> =
        shard_obj_paths.iter().zip(&shard_sources).filter_map(|(object, (_, c))| cached_pieces(object, c)).collect();
    let known = Known { callers: &sharded.callers, sources };
    let table = env::temp_dir().join(format!("kraken_calls_{}_{}", std::process::id(), BUILD_SEQ.fetch_add(1, Ordering::Relaxed)));
    let calls = Table::new(&pieces, known).link(&table, &mut link);
    link.arg(cached_calls_object(&cache_root, sharded.cleans_up, needed)?);
    if release {
        link.args(release_link_flags(c_parts));
    }
    link.arg("-o").arg(out_bin).arg(&rt_obj_path);
    if let Some(sq) = &sqlite_path {
        link.arg(sq);
    }
    link.args(&compress_path);
    for obj in &shard_obj_paths {
        link.arg(obj);
    }
    if let Some(tls) = &tls_path {
        // After the files that use it, because the linker only takes what is missing at that moment.
        link.arg(tls).args(awslc::LINK);
        if sharded.asks_system {
            link.args(awslc::LINK_SYSTEM);
        }
    }
    c_parts.link(&mut link);
    link.arg("-lm");
    #[cfg(target_os = "linux")]
    if sharded.cleans_up {
        link.arg(CLEANS_UP_LINK);
    }
    #[cfg(target_os = "linux")]
    if sharded.uses_sqlite || sharded.uses_net || sharded.uses_tasks {
        link.arg("-lpthread");
        if sharded.uses_sqlite {
            link.arg("-ldl");
        }
    }

    let out = link
        .output()
        .map_err(|e| clang_not_run(&e));
    let _ = fs::remove_file(&table);
    let out = out?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!("`clang` failed:\n{stderr}"));
    }
    if let Some(calls) = calls {
        calls.finish(out_bin);
    }

    Ok(BuildStats {
        sharded: true,
        total_shards,
        compiled_shards,
        cached_shards,
        runtime_cached,
    })
}

// =============================================================================
// Shared Runtime Header (`kr_shared.h` prefix) & `runtime.o` Exports
// =============================================================================

/// Minimal runtime header included by every shard. Heavy non-inline runtime logic
/// (stack guard, allocator slow paths & thread cleanup, UTF-8 validator, file reader,
/// float formatter, SipHash, Two-Way search, BigInt float parser) lives once in
/// `runtime.o`, keeping every shard free of heavy POSIX headers (`<pthread.h>`,
/// `<signal.h>`, `<sys/mman.h>`, `<unistd.h>`).
static KR_SHARED_RUNTIME_H: &str = concat!(
    r#"#define _POSIX_C_SOURCE 200809L
#if defined(__APPLE__) && !defined(_DARWIN_C_SOURCE)
#define _DARWIN_C_SOURCE 1
#elif defined(__linux__) && !defined(_GNU_SOURCE)
#define _GNU_SOURCE 1
#endif
#include <float.h>
#include <inttypes.h>
#include <limits.h>
#include <math.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef __int128 kr_i128;
typedef unsigned __int128 kr_u128;

#if defined(__GNUC__) || defined(__clang__)
#define KR_UNUSED __attribute__((unused))
#define KR_NOINLINE __attribute__((noinline))
#define KR_INLINE static inline __attribute__((always_inline))
#define KR_COLD __attribute__((cold))
#define KR_HIDDEN __attribute__((visibility("hidden")))
#define KR_CALM __attribute__((nothrow))
#define KR_LIKELY(x) __builtin_expect(!!(x), 1)
#define KR_UNLIKELY(x) __builtin_expect(!!(x), 0)
#else
#define KR_UNUSED
#define KR_NOINLINE
#define KR_INLINE static inline
#define KR_COLD
#define KR_HIDDEN
#define KR_CALM
#define KR_LIKELY(x) (x)
#define KR_UNLIKELY(x) (x)
#endif
#if defined(__has_attribute)
#if __has_attribute(nomerge)
#define KR_NOMERGE __attribute__((nomerge))
#endif
#endif
#if !defined(KR_NOMERGE)
#define KR_NOMERGE
#endif
#if defined(__has_attribute)
#if __has_attribute(not_tail_called)
#define KR_KEEPS_CALLER __attribute__((not_tail_called))
#endif
#endif
#if !defined(KR_KEEPS_CALLER)
#define KR_KEEPS_CALLER
#endif
/* These tell the compiler what is always true and what never runs, so that it can leave out a test. */
#if defined(__OPTIMIZE__) && defined(__GNUC__)
#define KR_ALWAYS(c) do { if (!(c)) __builtin_unreachable(); } while (0)
#define KR_NEVER __builtin_unreachable()
/* Behind an `if`, so that it stays a branch and becomes no conditional move. */
#define KR_KEEP_BRANCH __asm__ volatile("")
#else
#define KR_ALWAYS(c) ((void)0)
#define KR_NEVER kr_fatal("unreachable")
#define KR_KEEP_BRANCH ((void)0)
#endif
/* Fills `count` slots of a `Deque` that are empty with junk, so that reading one by mistake shows. Only without `-O`, or
 * with `-DKR_JUNK_IN_SLOTS` for tests. */
#if !defined(__OPTIMIZE__) || defined(KR_JUNK_IN_SLOTS)
#define KR_EMPTIED(slots, count) memset((slots), 0xAA, (count) * sizeof *(slots))
#define KR_EXPECTS_EMPTY(is_empty) do { if (!(is_empty)) kr_fatal("a slot isn't empty"); } while (0)
#else
#define KR_EMPTIED(slots, count) ((void)0)
#define KR_EXPECTS_EMPTY(is_empty) ((void)0)
#endif
/* `(KrOpt_x){true, value}` where a `KrOpt_x` has no `is_some` would put `true` into the value. */
#if defined(__clang__)
#pragma clang diagnostic error "-Wexcess-initializers"
#endif

#define KR_I128_MIN ((kr_i128)((kr_u128)1 << 127))
#define KR_I128_MAX ((kr_i128)(((kr_u128)1 << 127) - 1))
#define KR_U128_MAX (~(kr_u128)0)
#define KR_FMT_MOST 64u
#define KR_FMT_SPEC_MOST 360u
#define KR_STD_TEXT 1
#define KR_NOT_FOUND SIZE_MAX

typedef struct KrStrView {
    const uint8_t* ptr;
    size_t len;
} KrStrView;

typedef struct KrStr {
    uint8_t* ptr;
    size_t len;
    size_t cap;
} KrStr;
typedef struct KrShown {
    KrStr* text;
    struct KrShown* outer;
} KrShown;

/* `none` is the length SIZE_MAX, because an empty text has the pointer NULL. */
typedef struct KrOpt_strview {
    KrStrView val;
} KrOpt_strview;

typedef struct KrRes_str_strview {
    bool is_ok;
    union {
        KrStr ok;
        KrStrView err;
    } u;
} KrRes_str_strview;

typedef struct KrHashKeys {
    uint64_t sip[2];
    kr_u128 int_mul;
    uint64_t int_add;
    uint64_t int_mix;
    uint64_t loop_xor;
    uint64_t loop_mul;
} KrHashKeys;

typedef struct KrSplit {
    KrStrView text;
    KrStrView separator;
    size_t at;
    bool done;
} KrSplit;

typedef enum KrParse {
    KR_PARSE_OK = 0,
    KR_PARSE_EMPTY,
    KR_PARSE_BAD,
    KR_PARSE_TOO_LARGE,
} KrParse;

typedef struct KrAt {
    const char* file;
    unsigned line;
    unsigned col;
} KrAt;

/* Runtime symbols defined once in cached runtime.o */
extern KrHashKeys kr_hash_keys;

KR_NOINLINE KR_COLD KR_NOMERGE extern _Noreturn void kr_rt_panic(const char* msg);
KR_NOINLINE KR_COLD KR_NOMERGE extern _Noreturn void kr_rt_panic_at(const char* msg, const KrAt* at);
KR_NOINLINE KR_COLD KR_NOMERGE extern _Noreturn void kr_rt_panic_oob(size_t idx, size_t len, const KrAt* at);
KR_NOINLINE KR_COLD KR_NOMERGE extern _Noreturn void kr_rt_panic_array_oob(size_t idx, size_t len, const KrAt* at);
KR_NOINLINE KR_COLD KR_NOMERGE extern _Noreturn void kr_rt_panic_bytes(const char* of, size_t bytes, size_t idx, bool below, size_t len, const KrAt* at);
KR_NOINLINE KR_COLD KR_NOMERGE extern _Noreturn void kr_rt_panic_assert(KrStrView msg, const KrAt* at);
KR_NOINLINE KR_COLD KR_NOMERGE extern _Noreturn void kr_rt_panic_part(size_t from, size_t to, size_t len, const KrAt* at);
KR_NOINLINE KR_COLD KR_NOMERGE extern _Noreturn void kr_rt_panic_room(size_t more, const char* one, const char* many, const KrAt* at);
KR_CALM extern bool kr_rt_can_have(size_t bytes);
KR_NOINLINE extern size_t kr_rt_room(size_t len, size_t cap, size_t more, size_t size, const char* one, const char* many, const KrAt* at);

/* If the disk is full, for example, these crash. */
extern void kr_rt_print_u64(uint64_t v, char after);
extern void kr_rt_print_i64(int64_t v, char after);
extern void kr_rt_print_u128(kr_u128 v, char after);
extern void kr_rt_print_i128(kr_i128 v, char after);
extern void kr_rt_print_f32(float v, char after);
extern void kr_rt_print_f64(double v, char after);
extern void kr_rt_print_char(uint32_t v, char after);
extern void kr_rt_print_bool(bool v, char after);
extern void kr_rt_print_text(const uint8_t* text, size_t len, char after);
extern void kr_rt_show_out(KrStr* to);
extern void kr_rt_show_text(KrStr* to, const char* text, size_t len, bool prints);
extern void kr_rt_show_str(KrStr* to, KrStrView s, bool prints);
extern void kr_rt_show_quoted(KrStr* to, KrStrView s, bool prints);

/* None of the following crashes, or only in a way that ends the whole program. */
KR_NOINLINE KR_COLD KR_CALM extern _Noreturn void kr_rt_fatal(const char* msg);

#if defined(KR_CLEANS_UP)
#define KR_CRASH_LINK extern
KR_CALM extern void kr_crash_off(void);
KR_CALM extern void kr_crash_on(void);
#endif

KR_CALM extern void* kr_rt_xmalloc(size_t size);
KR_CALM extern void* kr_rt_xcalloc(size_t count, size_t size);
KR_CALM extern void kr_rt_free(void* ptr, size_t size);
KR_CALM extern void* kr_rt_xrealloc(void* ptr, size_t old_size, size_t new_size);

KR_CALM extern size_t kr_rt_utf8_valid_up_to(const uint8_t* p, size_t len);
KR_CALM extern KrRes_str_strview kr_rt_read_file(KrStrView path);

KR_CALM extern void kr_rt_random_bytes(uint8_t* out, size_t len);
KR_CALM extern uint64_t kr_rt_hash_bytes(const uint8_t* data, size_t len);
KR_CALM extern uint64_t kr_rt_hash_key_bytes(const uint8_t* data, size_t len, size_t cap);
KR_CALM extern uint64_t kr_rt_hash_u128(kr_u128 x, size_t cap);

KR_CALM extern size_t kr_rt_fmt_u64(uint64_t v, uint8_t* out);
KR_CALM extern size_t kr_rt_fmt_u128(kr_u128 v, uint8_t* out);
KR_CALM extern size_t kr_rt_fmt_i128(kr_i128 v, uint8_t* out);
KR_CALM extern size_t kr_rt_fmt_u128_zpad(kr_u128 v, size_t width, uint8_t* out);
KR_CALM extern size_t kr_rt_fmt_i128_zpad(kr_i128 v, size_t width, uint8_t* out);
KR_CALM extern size_t kr_rt_fmt_u128_hex(kr_u128 v, bool upper, size_t width, uint8_t* out);
KR_CALM extern size_t kr_rt_fmt_i128_hex(kr_i128 v, bool upper, size_t width, uint8_t* out);
KR_CALM extern size_t kr_rt_fmt_float_prec(double v, int prec, uint8_t* out);
KR_CALM extern size_t kr_rt_utf8_encode(uint32_t cp, uint8_t* out);
KR_CALM extern size_t kr_rt_fmt_f32(float v, uint8_t* out);
KR_CALM extern size_t kr_rt_fmt_f64(double v, uint8_t* out);

KR_CALM extern void kr_rt_show_start(KrShown* shown, KrStr* to);
KR_CALM extern void kr_rt_show_end(const KrShown* shown);
KR_CALM extern void kr_rt_show_quoted_char(KrStr* to, uint32_t c);
KR_CALM extern void kr_rt_print_error(KrStrView text);
struct iovec;
KR_CALM extern int kr_rt_out_all(int fd, struct iovec* parts, int count);
KR_CALM extern bool kr_rt_out_is_gone(int fd, int err);
KR_CALM extern bool kr_rt_c_printed(void);

KR_CALM extern KrStrView kr_rt_strview_trim_wide(KrStrView s);
KR_CALM extern size_t kr_rt_text_find(KrStrView s, KrStrView needle, size_t from);
KR_CALM extern size_t kr_rt_text_plain_end(KrStrView s, size_t start);
KR_CALM extern void kr_rt_text_add_quoted(KrStr* b, KrStrView s);
KR_CALM extern bool kr_rt_split_next(KrSplit* it, KrStrView* part);
KR_CALM extern bool kr_rt_split_part(KrStrView s, KrStrView separator, size_t* at, KrStrView* part);
KR_CALM extern KrStr kr_rt_text_replace(KrStrView s, KrStrView from, KrStrView to);
KR_CALM extern KrStr kr_rt_text_to_lower(KrStrView s);
KR_CALM extern KrStr kr_rt_text_to_upper(KrStrView s);
KR_CALM extern KrParse kr_rt_parse_float(KrStrView s, double* out);

KR_CALM extern void kr_rt_stack_guard_start(void);
KR_CALM extern void kr_rt_stack_guard_end(void);

#define kr_panic kr_rt_panic
#define kr_panic_at kr_rt_panic_at
#define kr_panic_oob kr_rt_panic_oob
#define kr_panic_array_oob kr_rt_panic_array_oob
#define kr_panic_bytes kr_rt_panic_bytes
#define kr_panic_assert kr_rt_panic_assert
#define kr_panic_part kr_rt_panic_part
#define kr_panic_room kr_rt_panic_room
#define kr_can_have kr_rt_can_have
#define kr_room kr_rt_room
#define kr_fatal kr_rt_fatal
#define kr_xmalloc kr_rt_xmalloc
#define kr_xcalloc kr_rt_xcalloc
#define kr_free kr_rt_free
#define kr_xrealloc kr_rt_xrealloc
#define kr_utf8_valid_up_to kr_rt_utf8_valid_up_to
#define kr_read_file kr_rt_read_file
#define kr_random_bytes kr_rt_random_bytes
#define kr_hash_bytes kr_rt_hash_bytes
#define kr_hash_key_bytes kr_rt_hash_key_bytes
#define kr_hash_u128 kr_rt_hash_u128
#define kr_fmt_u64 kr_rt_fmt_u64
#define kr_fmt_u128 kr_rt_fmt_u128
#define kr_fmt_i128 kr_rt_fmt_i128
#define kr_fmt_u128_zpad kr_rt_fmt_u128_zpad
#define kr_fmt_i128_zpad kr_rt_fmt_i128_zpad
#define kr_fmt_u128_hex kr_rt_fmt_u128_hex
#define kr_fmt_i128_hex kr_rt_fmt_i128_hex
#define kr_fmt_float_prec kr_rt_fmt_float_prec
#define kr_utf8_encode kr_rt_utf8_encode
#define kr_fmt_f32 kr_rt_fmt_f32
#define kr_fmt_f64 kr_rt_fmt_f64
#define kr_print_u64 kr_rt_print_u64
#define kr_print_i64 kr_rt_print_i64
#define kr_print_u128 kr_rt_print_u128
#define kr_print_i128 kr_rt_print_i128
#define kr_print_f32 kr_rt_print_f32
#define kr_print_f64 kr_rt_print_f64
#define kr_print_char kr_rt_print_char
#define kr_print_bool kr_rt_print_bool
#define kr_print_text kr_rt_print_text
#define kr_print_error kr_rt_print_error
#define kr_out_all kr_rt_out_all
#define kr_out_is_gone kr_rt_out_is_gone
#define KR_C_PRINTED kr_rt_c_printed()
#define kr_show_out kr_rt_show_out
#define kr_show_end kr_rt_show_end
#define kr_show_start kr_rt_show_start
#define kr_show_text kr_rt_show_text
#define kr_show_str kr_rt_show_str
#define kr_show_quoted kr_rt_show_quoted
#define kr_show_quoted_char kr_rt_show_quoted_char
#define KR_SHOW_MOST 65536u
#define kr_strview_trim_wide kr_rt_strview_trim_wide
#define kr_text_find kr_rt_text_find
#define kr_text_plain_end kr_rt_text_plain_end
#define kr_text_add_quoted kr_rt_text_add_quoted
#define kr_split_next kr_rt_split_next
#define kr_split_part kr_rt_split_part
#define kr_text_replace kr_rt_text_replace
#define kr_text_to_lower kr_rt_text_to_lower
#define kr_text_to_upper kr_rt_text_to_upper
#define kr_parse_float kr_rt_parse_float
#define kr_stack_guard_start kr_rt_stack_guard_start
#define kr_stack_guard_end kr_rt_stack_guard_end

/* Small hot inline helpers */
KR_UNUSED static inline KrStrView kr_strview_lit(const char* s, size_t len) {
    KrStrView v; v.ptr = (const uint8_t*)s; v.len = len; return v;
}
KR_UNUSED static inline KrStrView kr_str_as_view(const KrStr* s) {
    KrStrView v; v.ptr = s->ptr; v.len = s->len; return v;
}
KR_UNUSED static inline KrStr kr_view_as_str(KrStrView v) {
    return (KrStr){.ptr = (uint8_t*)v.ptr, .len = v.len, .cap = 0};
}
KR_UNUSED static inline KrStr kr_str_from_view(KrStrView v) {
    KrStr s; s.len = v.len; s.cap = v.len;
    if (v.len == 0) { s.ptr = NULL; }
    else { s.ptr = (uint8_t*)kr_xmalloc(v.len); memcpy(s.ptr, v.ptr, v.len); }
    return s;
}
KR_UNUSED static inline KrStr kr_str_clone(KrStr s) {
    return kr_str_from_view(kr_str_as_view(&s));
}
KR_UNUSED static KrStr kr_str_fit(KrStr s) {
    size_t spare = s.cap - s.len;
    if (spare > 0 && (s.cap <= 512 || spare >= 1024 || spare > s.len)) {
        s.ptr = (uint8_t*)kr_xrealloc(s.ptr, s.cap, s.len);
        s.cap = s.len;
    }
    return s;
}
KR_UNUSED static inline void kr_str_drop(KrStr* s) {
    if (s->ptr != NULL) {
        kr_free(s->ptr, s->cap);
    }
    s->ptr = NULL; s->len = 0; s->cap = 0;
}
#if defined(__OPTIMIZE__)
#define KR_FIXED(n) (__builtin_constant_p(n) && (n) > 0 && (n) <= 32)
#else
#define KR_FIXED(n) 0
#endif
KR_UNUSED KR_INLINE uint64_t kr_differ_8(const uint8_t* a, const uint8_t* b, size_t at) {
    uint64_t x, y;
    memcpy(&x, a + at, 8);
    memcpy(&y, b + at, 8);
    return x ^ y;
}
KR_UNUSED KR_INLINE uint32_t kr_differ_4(const uint8_t* a, const uint8_t* b, size_t at) {
    uint32_t x, y;
    memcpy(&x, a + at, 4);
    memcpy(&y, b + at, 4);
    return x ^ y;
}
KR_UNUSED KR_INLINE bool kr_same_fixed(const uint8_t* a, const uint8_t* b, size_t n) {
    if (n > 16) {
        uint64_t first = kr_differ_8(a, b, 0) | kr_differ_8(a, b, 8);
        return (first | kr_differ_8(a, b, n - 16) | kr_differ_8(a, b, n - 8)) == 0;
    }
    if (n >= 8) return (kr_differ_8(a, b, 0) | kr_differ_8(a, b, n - 8)) == 0;
    if (n >= 4) return (kr_differ_4(a, b, 0) | kr_differ_4(a, b, n - 4)) == 0;
    return ((a[0] ^ b[0]) | (a[n / 2] ^ b[n / 2]) | (a[n - 1] ^ b[n - 1])) == 0;
}
KR_UNUSED static inline bool kr_strview_same(KrStrView a, KrStrView b) {
    if (a.len != b.len) return false;
    if (a.len == 0 || a.ptr == b.ptr) return true;
    return memcmp(a.ptr, b.ptr, a.len) == 0;
}
KR_UNUSED KR_INLINE bool kr_strview_eq(KrStrView a, KrStrView b) {
    if (KR_FIXED(b.len)) return a.len == b.len && kr_same_fixed(a.ptr, b.ptr, b.len);
    if (KR_FIXED(a.len)) return a.len == b.len && kr_same_fixed(a.ptr, b.ptr, a.len);
    return kr_strview_same(a, b);
}
KR_UNUSED static inline int kr_strview_cmp(KrStrView a, KrStrView b) {
    size_t m = a.len < b.len ? a.len : b.len;
    int r = (m > 0 && a.ptr != b.ptr) ? memcmp(a.ptr, b.ptr, m) : 0;
    if (r != 0) return r;
    return (a.len > b.len) - (a.len < b.len);
}
KR_UNUSED static inline bool kr_str_eq(KrStr a, KrStr b) {
    return kr_strview_eq(kr_str_as_view(&a), kr_str_as_view(&b));
}
KR_UNUSED static inline int kr_str_cmp(KrStr a, KrStr b) {
    return kr_strview_cmp(kr_str_as_view(&a), kr_str_as_view(&b));
}
KR_UNUSED static inline bool kr_is_utf8_boundary(const uint8_t* ptr, size_t len, size_t idx) {
    if (idx == 0 || idx == len) return true;
    if (idx > len) return false;
    return (ptr[idx] & 0xC0u) != 0x80u;
}
KR_UNUSED static inline KrOpt_strview kr_strview_slice_opt(KrStrView s, size_t start, size_t end) {
    KrOpt_strview out;
    if (start > end || end > s.len ||
        !kr_is_utf8_boundary(s.ptr, s.len, start) ||
        !kr_is_utf8_boundary(s.ptr, s.len, end)) {
        out.val.ptr = NULL; out.val.len = SIZE_MAX; return out;
    }
    out.val.ptr = s.ptr + start; out.val.len = end - start; return out;
}
KR_UNUSED static inline KrStrView kr_strview_slice_checked(KrStrView s, size_t start, size_t end, const KrAt* at) {
    KrOpt_strview o = kr_strview_slice_opt(s, start, end);
    if (o.val.len == SIZE_MAX) {
        kr_panic_at("string slice out of bounds or not on UTF-8 character boundary", at);
    }
    return o.val;
}
/* White space as `trim` takes it away: what Unicode calls White_Space. */
KR_UNUSED static inline bool kr_is_space(uint32_t c) {
    if (c < 0x80u) return (c == ' ') | (c - '\t' < 5u);
    return c == 0x85u || c == 0xA0u || c == 0x1680u || c - 0x2000u <= 0xAu || c == 0x2028u || c == 0x2029u
        || c == 0x202Fu || c == 0x205Fu || c == 0x3000u;
}

KR_UNUSED static inline bool kr_is_ascii_space(uint8_t b) {
    return b == ' ' || b == '\t' || b == '\n' || b == '\r' || b == '\v' || b == '\f';
}
/* `trim` for bytes, where only the white space of ASCII counts. */
KR_UNUSED static inline KrStrView kr_bytes_trim(KrStrView s) {
    while (s.len > 0 && kr_is_ascii_space(s.ptr[0])) s.ptr++, s.len--;
    while (s.len > 0 && kr_is_ascii_space(s.ptr[s.len - 1])) s.len--;
    return s;
}
KR_UNUSED static inline KrStrView kr_strview_trim(KrStrView s) {
    size_t start = 0;
    size_t end = s.len;
    while (start < end && kr_is_ascii_space(s.ptr[start])) start++;
    while (end > start && kr_is_ascii_space(s.ptr[end - 1])) end--;
    KrStrView out;
    out.ptr = s.ptr + start;
    out.len = end - start;
    if (start < end && (s.ptr[start] >= 0x80u || s.ptr[end - 1] >= 0x80u)) return kr_strview_trim_wide(out);
    return out;
}
KR_UNUSED static inline bool kr_utf8_valid(KrStrView s) {
    return kr_utf8_valid_up_to(s.ptr, s.len) == s.len;
}
KR_UNUSED static inline uint64_t kr_hash_u64(uint64_t x, uint64_t salt) {
    x ^= salt;
    x = (uint64_t)(((kr_u128)(uint64_t)kr_hash_keys.int_mul * x) >> 64) + (uint64_t)(kr_hash_keys.int_mul >> 64) * x +
        kr_hash_keys.int_add;
    x ^= x >> 32;
    return x * kr_hash_keys.int_mix;
}
KR_UNUSED static inline int8_t kr_div_i8(int8_t a, int8_t b, const KrAt* at) {
    if (KR_UNLIKELY(b == 0)) kr_panic_at("division by zero", at);
    if (KR_UNLIKELY(a == INT8_MIN && b == -1)) kr_panic_at("integer overflow in division", at);
    return (int8_t)(a / b);
}
KR_UNUSED static inline int8_t kr_rem_i8(int8_t a, int8_t b, const KrAt* at) {
    if (KR_UNLIKELY(b == 0)) kr_panic_at("remainder by zero", at);
    if (KR_UNLIKELY(a == INT8_MIN && b == -1)) kr_panic_at("integer overflow in remainder", at);
    return (int8_t)(a % b);
}
KR_UNUSED static inline int16_t kr_div_i16(int16_t a, int16_t b, const KrAt* at) {
    if (KR_UNLIKELY(b == 0)) kr_panic_at("division by zero", at);
    if (KR_UNLIKELY(a == INT16_MIN && b == -1)) kr_panic_at("integer overflow in division", at);
    return (int16_t)(a / b);
}
KR_UNUSED static inline int16_t kr_rem_i16(int16_t a, int16_t b, const KrAt* at) {
    if (KR_UNLIKELY(b == 0)) kr_panic_at("remainder by zero", at);
    if (KR_UNLIKELY(a == INT16_MIN && b == -1)) kr_panic_at("integer overflow in remainder", at);
    return (int16_t)(a % b);
}
KR_UNUSED static inline int32_t kr_div_i32(int32_t a, int32_t b, const KrAt* at) {
    if (KR_UNLIKELY(b == 0)) kr_panic_at("division by zero", at);
    if (KR_UNLIKELY(a == INT32_MIN && b == -1)) kr_panic_at("integer overflow in division", at);
    return a / b;
}
KR_UNUSED static inline int32_t kr_rem_i32(int32_t a, int32_t b, const KrAt* at) {
    if (KR_UNLIKELY(b == 0)) kr_panic_at("remainder by zero", at);
    if (KR_UNLIKELY(a == INT32_MIN && b == -1)) kr_panic_at("integer overflow in remainder", at);
    return a % b;
}
KR_UNUSED static inline int64_t kr_div_i64(int64_t a, int64_t b, const KrAt* at) {
    if (KR_UNLIKELY(b == 0)) kr_panic_at("division by zero", at);
    if (KR_UNLIKELY(a == INT64_MIN && b == -1)) kr_panic_at("integer overflow in division", at);
    return a / b;
}
KR_UNUSED static inline int64_t kr_rem_i64(int64_t a, int64_t b, const KrAt* at) {
    if (KR_UNLIKELY(b == 0)) kr_panic_at("remainder by zero", at);
    if (KR_UNLIKELY(a == INT64_MIN && b == -1)) kr_panic_at("integer overflow in remainder", at);
    return a % b;
}
KR_UNUSED static inline ptrdiff_t kr_div_isize(ptrdiff_t a, ptrdiff_t b, const KrAt* at) {
    if (KR_UNLIKELY(b == 0)) kr_panic_at("division by zero", at);
    if (KR_UNLIKELY(a == PTRDIFF_MIN && b == -1)) kr_panic_at("integer overflow in division", at);
    return a / b;
}
KR_UNUSED static inline ptrdiff_t kr_rem_isize(ptrdiff_t a, ptrdiff_t b, const KrAt* at) {
    if (KR_UNLIKELY(b == 0)) kr_panic_at("remainder by zero", at);
    if (KR_UNLIKELY(a == PTRDIFF_MIN && b == -1)) kr_panic_at("integer overflow in remainder", at);
    return a % b;
}
KR_UNUSED static inline kr_i128 kr_div_i128(kr_i128 a, kr_i128 b, const KrAt* at) {
    if (KR_UNLIKELY(b == 0)) kr_panic_at("division by zero", at);
    if (KR_UNLIKELY(a == KR_I128_MIN && b == -1)) kr_panic_at("integer overflow in division", at);
    return a / b;
}
KR_UNUSED static inline kr_i128 kr_rem_i128(kr_i128 a, kr_i128 b, const KrAt* at) {
    if (KR_UNLIKELY(b == 0)) kr_panic_at("remainder by zero", at);
    if (KR_UNLIKELY(a == KR_I128_MIN && b == -1)) kr_panic_at("integer overflow in remainder", at);
    return a % b;
}
KR_UNUSED static inline uint64_t kr_div_u64(uint64_t a, uint64_t b, const KrAt* at) {
    if (KR_UNLIKELY(b == 0)) kr_panic_at("division by zero", at);
    return a / b;
}
KR_UNUSED static inline uint64_t kr_rem_u64(uint64_t a, uint64_t b, const KrAt* at) {
    if (KR_UNLIKELY(b == 0)) kr_panic_at("remainder by zero", at);
    return a % b;
}
KR_UNUSED static inline kr_u128 kr_div_u128(kr_u128 a, kr_u128 b, const KrAt* at) {
    if (KR_UNLIKELY(b == 0)) kr_panic_at("division by zero", at);
    return a / b;
}
KR_UNUSED static inline kr_u128 kr_rem_u128(kr_u128 a, kr_u128 b, const KrAt* at) {
    if (KR_UNLIKELY(b == 0)) kr_panic_at("remainder by zero", at);
    return a % b;
}
KR_UNUSED static inline bool kr_mul_ovf_u128(kr_u128 a, kr_u128 b, kr_u128* out) {
    *out = a * b;
    return a != 0 && b > KR_U128_MAX / a;
}
KR_UNUSED static inline bool kr_mul_ovf_i128(kr_i128 a, kr_i128 b, kr_i128* out) {
    *out = (kr_i128)((kr_u128)a * (kr_u128)b);
    if (a == 0 || b == 0) return false;
    if (a == -1) return b == KR_I128_MIN;
    if (b == -1) return a == KR_I128_MIN;
    kr_u128 ua = a < 0 ? ((kr_u128)0 - (kr_u128)a) : (kr_u128)a;
    kr_u128 ub = b < 0 ? ((kr_u128)0 - (kr_u128)b) : (kr_u128)b;
    bool neg = (a < 0) != (b < 0);
    kr_u128 limit = neg ? ((kr_u128)1 << 127) : (((kr_u128)1 << 127) - 1);
    return ub > limit / ua;
}
KR_UNUSED static inline int8_t kr_f64_to_i8(double v) {
    if (isnan(v)) return 0; if (v <= -128.0) return INT8_MIN; if (v >= 127.0) return INT8_MAX; return (int8_t)v;
}
KR_UNUSED static inline int16_t kr_f64_to_i16(double v) {
    if (isnan(v)) return 0; if (v <= -32768.0) return INT16_MIN; if (v >= 32767.0) return INT16_MAX; return (int16_t)v;
}
KR_UNUSED static inline int32_t kr_f64_to_i32(double v) {
    if (isnan(v)) return 0; if (v <= -2147483648.0) return INT32_MIN; if (v >= 2147483647.0) return INT32_MAX; return (int32_t)v;
}
KR_UNUSED static inline int64_t kr_f64_to_i64(double v) {
    if (isnan(v)) return 0; if (v <= -0x1p63) return INT64_MIN; if (v >= 0x1p63) return INT64_MAX; return (int64_t)v;
}
KR_UNUSED static inline ptrdiff_t kr_f64_to_isize(double v) {
    return sizeof(ptrdiff_t) == 8 ? (ptrdiff_t)kr_f64_to_i64(v) : (ptrdiff_t)kr_f64_to_i32(v);
}
KR_UNUSED static inline kr_i128 kr_f64_to_i128(double v) {
    if (isnan(v)) return 0; if (v <= -0x1p127) return KR_I128_MIN; if (v >= 0x1p127) return KR_I128_MAX; return (kr_i128)v;
}
KR_UNUSED static inline uint8_t kr_f64_to_u8(double v) {
    if (isnan(v) || v <= 0.0) return 0; if (v >= 255.0) return UINT8_MAX; return (uint8_t)v;
}
KR_UNUSED static inline uint16_t kr_f64_to_u16(double v) {
    if (isnan(v) || v <= 0.0) return 0; if (v >= 65535.0) return UINT16_MAX; return (uint16_t)v;
}
KR_UNUSED static inline uint32_t kr_f64_to_u32(double v) {
    if (isnan(v) || v <= 0.0) return 0; if (v >= 4294967295.0) return UINT32_MAX; return (uint32_t)v;
}
KR_UNUSED static inline uint64_t kr_f64_to_u64(double v) {
    if (isnan(v) || v <= 0.0) return 0; if (v >= 0x1p64) return UINT64_MAX; return (uint64_t)v;
}
KR_UNUSED static inline size_t kr_f64_to_usize(double v) {
    return sizeof(size_t) == 8 ? (size_t)kr_f64_to_u64(v) : (size_t)kr_f64_to_u32(v);
}
KR_UNUSED static inline kr_u128 kr_f64_to_u128(double v) {
    if (isnan(v) || v <= 0.0) return 0; if (v >= 0x1p128) return KR_U128_MAX; return (kr_u128)v;
}
#if defined(__aarch64__)
#define KR_KNOWS_ZEROS true
#else
#define KR_KNOWS_ZEROS false
#endif
#define KR_MIN_MAX(name, type, bits, op, c_name)                              \
    KR_UNUSED static inline type name(type a, type b) {                       \
        if (KR_KNOWS_ZEROS || a != b) return c_name(a, b);                    \
        bits x, y;                                                            \
        memcpy(&x, &a, sizeof(x));                                            \
        memcpy(&y, &b, sizeof(y));                                            \
        x = x op y; /* a and b are equal, so only the sign of a 0 can change */ \
        memcpy(&a, &x, sizeof(a));                                            \
        return a;                                                             \
    }
KR_MIN_MAX(kr_min_f32, float, uint32_t, |, fminf)
KR_MIN_MAX(kr_max_f32, float, uint32_t, &, fmaxf)
KR_MIN_MAX(kr_min_f64, double, uint64_t, |, fmin)
KR_MIN_MAX(kr_max_f64, double, uint64_t, &, fmax)
KR_UNUSED static inline size_t kr_fmt_i64(int64_t v, uint8_t* out) {
    if (v >= 0) return kr_fmt_u64((uint64_t)v, out);
    out[0] = '-';
    return 1u + kr_fmt_u64(0u - (uint64_t)v, out + 1);
}
KR_UNUSED static inline size_t kr_first_room(size_t item) { return item < 4u ? 16u / item : item <= 1024u ? 4u : 1u; }
KR_UNUSED static inline size_t kr_fmt_text(const char* text, uint8_t* out) {
    size_t len = strlen(text); memcpy(out, text, len); return len;
}
KR_UNUSED static inline size_t kr_fmt_bool(bool b, uint8_t* out) {
    memcpy(out, b ? "true" : "fals", 4);
    out[4] = 'e';
    return b ? 4u : 5u;
}
KR_UNUSED static inline size_t kr_fmt_char(uint32_t cp, uint8_t* out) { return kr_utf8_encode(cp, out); }
KR_UNUSED static inline void kr_print_strview(KrStrView v, char after) { kr_print_text(v.ptr, v.len, after); }
KR_UNUSED static inline void kr_show_room(KrStr* to, bool prints) {
    if (prints && KR_UNLIKELY(to->len >= KR_SHOW_MOST)) kr_show_out(to);
}
KR_UNUSED static inline void kr_show_own(KrStr* to, KrStr text, bool prints) {
    size_t copy = text.len < 16u ? 16u : text.len;
    if (!prints && to->ptr == NULL && text.len > 0 && text.cap <= copy) {
        *to = text;
        return;
    }
    kr_show_str(to, kr_str_as_view(&text), prints);
    kr_str_drop(&text);
}
KR_UNUSED static inline bool kr_text_contains(KrStrView s, KrStrView needle) {
    return kr_text_find(s, needle, 0) != KR_NOT_FOUND;
}
KR_UNUSED static inline bool kr_text_starts(KrStrView s, KrStrView start) {
    if (start.len == 0) return true;
    return start.len <= s.len && memcmp(s.ptr, start.ptr, start.len) == 0;
}
KR_UNUSED static inline bool kr_text_ends(KrStrView s, KrStrView end) {
    if (end.len == 0) return true;
    return end.len <= s.len && memcmp(s.ptr + (s.len - end.len), end.ptr, end.len) == 0;
}
KR_UNUSED KR_INLINE bool kr_text_starts_with(KrStrView s, KrStrView start) {
    if (KR_FIXED(start.len)) return start.len <= s.len && kr_same_fixed(s.ptr, start.ptr, start.len);
    return kr_text_starts(s, start);
}
KR_UNUSED KR_INLINE bool kr_text_ends_with(KrStrView s, KrStrView end) {
    if (KR_FIXED(end.len)) return end.len <= s.len && kr_same_fixed(s.ptr + (s.len - end.len), end.ptr, end.len);
    return kr_text_ends(s, end);
}
KR_UNUSED static inline KrSplit kr_text_split(KrStrView s, KrStrView separator) {
    return (KrSplit){.text = s, .separator = separator, .at = 0, .done = false};
}
KR_UNUSED static inline void kr_text_reserve(KrStr* b, size_t extra) {
    if (KR_UNLIKELY(extra > b->cap - b->len)) {
        if (KR_UNLIKELY(extra > SIZE_MAX - b->len)) kr_fatal("out of memory");
        size_t ncap = b->len + extra;
        if (b->cap <= SIZE_MAX / 2u && ncap < b->cap * 2u) ncap = b->cap * 2u;
        if (ncap < 16u) ncap = 16u;
        b->ptr = (uint8_t*)kr_xrealloc(b->ptr, b->cap, ncap);
        b->cap = ncap;
    }
}
KR_UNUSED static inline void kr_text_add(KrStr* b, KrStrView s) {
    if (s.len == 0) return;
    kr_text_reserve(b, s.len);
    memcpy(b->ptr + b->len, s.ptr, s.len);
    b->len += s.len;
}
KR_UNUSED static inline void kr_text_add_char(KrStr* b, uint32_t c) {
    if (KR_LIKELY(c <= 0x7Fu)) {
        size_t len = b->len;
        if (KR_UNLIKELY(len == b->cap)) kr_text_reserve(b, 1u);
        b->ptr[len] = (uint8_t)c;
        b->len = len + 1u;
        return;
    }
    kr_text_reserve(b, 2u + (c > 0x7FFu) + (c > 0xFFFFu));
    b->len += kr_utf8_encode(c, b->ptr + b->len);
}
KR_UNUSED static inline uint8_t* kr_text_write(uint8_t* at, KrStrView s) {
    if (s.len == 0) return at;
    memcpy(at, s.ptr, s.len);
    return at + s.len;
}
#define KR_TEXT_ADD(name, type)                                               \
    static void kr_text_add_grow_##name(KrStr* b, type v);                    \
    KR_UNUSED static void kr_text_add_##name(KrStr* b, type v) {              \
        if (KR_LIKELY(b->cap - b->len >= KR_FMT_MOST)) {                      \
            b->len += kr_fmt_##name(v, b->ptr + b->len);                      \
        } else {                                                              \
            kr_text_add_grow_##name(b, v);                                    \
        }                                                                     \
    }                                                                         \
    KR_UNUSED KR_NOINLINE static void kr_text_add_grow_##name(KrStr* b, type v) { \
        uint8_t text[KR_FMT_MOST];                                            \
        KrStr made = {text, 0, KR_FMT_MOST};                                  \
        kr_text_add_##name(&made, v);                                         \
        kr_text_add(b, (KrStrView){text, made.len});                          \
    }
KR_TEXT_ADD(i64, int64_t)
KR_TEXT_ADD(u64, uint64_t)
KR_TEXT_ADD(i128, kr_i128)
KR_TEXT_ADD(u128, kr_u128)
KR_TEXT_ADD(f32, float)
KR_TEXT_ADD(f64, double)

KR_UNUSED static inline void kr_text_add_bool(KrStr* b, bool v) {
    kr_text_add(b, v ? (KrStrView){(const uint8_t*)"true", 4} : (KrStrView){(const uint8_t*)"false", 5});
}
KR_UNUSED static inline KrParse kr_parse_int(KrStrView s, int64_t* out) {
    size_t len = s.len;
    if (KR_UNLIKELY(len == 0)) return KR_PARSE_EMPTY;
    const uint8_t* p = s.ptr;
    uint8_t first = p[0];
    bool negative = first == '-';
    size_t i = (negative || first == '+') ? 1u : 0u;
    size_t digits = len - i;
    if (KR_UNLIKELY(digits == 0)) return KR_PARSE_BAD;
    if (KR_LIKELY(digits <= 18u)) {
        uint64_t value = 0;
        const uint8_t* cur = p + i;
        const uint8_t* end = p + len;
        do {
            uint64_t digit = (uint64_t)(uint8_t)(*cur++ - (uint8_t)'0');
            if (KR_UNLIKELY(digit > 9u)) return KR_PARSE_BAD;
            value = value * 10u + digit;
        } while (cur < end);
        *out = (int64_t)(negative ? 0u - value : value);
        return KR_PARSE_OK;
    }
    uint64_t limit = (uint64_t)INT64_MAX + (negative ? 1u : 0u);
    uint64_t value = 0;
    bool too_large = false;
    for (; i < len; i++) {
        uint64_t digit = (uint64_t)(uint8_t)(p[i] - (uint8_t)'0');
        if (KR_UNLIKELY(digit > 9u)) return KR_PARSE_BAD;
        if (value > (limit - digit) / 10u) too_large = true;
        if (!too_large) value = value * 10u + digit;
    }
    if (too_large) return KR_PARSE_TOO_LARGE;
    *out = (int64_t)(negative ? 0u - value : value);
    return KR_PARSE_OK;
}
"#,
    include_str!("runtime/writer_hooks.h"),
);

/// Preamble injected into `std_main.c` when `KR_TASKS` (`std/net`) is enabled.
static KR_TASKS_SHARD_PREAMBLE: &str = r#"#include <errno.h>
#define KR_THREAD_DATA(type, name, where)               \
    KR_UNUSED KR_NOINLINE static type* name(void) {     \
        type* here = (where);                           \
        __asm__ volatile("" : "+r"(here) : : "memory"); \
        return here;                                    \
    }
KR_THREAD_DATA(int, kr_errno_here, &errno)
#undef errno
#define errno (*kr_errno_here())
extern void kr_rt_stack_guard_use(uintptr_t low, uintptr_t high);
extern void kr_rt_stack_guard_own(uintptr_t* low, uintptr_t* high);
#define kr_stack_guard_use kr_rt_stack_guard_use
#define kr_stack_guard_own kr_rt_stack_guard_own
"#;

/// Non-static wrappers appended to `runtime.c` exposing `KRAKEN_RUNTIME_H`,
/// `KRAKEN_TEXT_H`, and `SHOW_HELPERS` once from `runtime.o`.
static KR_RUNTIME_EXPORTS_C: &str = r#"
_Noreturn void kr_rt_panic(const char* msg) { kr_panic(msg); }
_Noreturn void kr_rt_panic_at(const char* msg, const KrAt* at) { kr_panic_at(msg, at); }
_Noreturn void kr_rt_panic_oob(size_t idx, size_t len, const KrAt* at) { kr_panic_oob(idx, len, at); }
_Noreturn void kr_rt_panic_array_oob(size_t idx, size_t len, const KrAt* at) { kr_panic_array_oob(idx, len, at); }
_Noreturn void kr_rt_panic_bytes(const char* of, size_t bytes, size_t idx, bool below, size_t len, const KrAt* at) { kr_panic_bytes(of, bytes, idx, below, len, at); }
_Noreturn void kr_rt_panic_assert(KrStrView msg, const KrAt* at) { kr_panic_assert(msg, at); }
_Noreturn void kr_rt_panic_part(size_t from, size_t to, size_t len, const KrAt* at) { kr_panic_part(from, to, len, at); }
_Noreturn void kr_rt_panic_room(size_t more, const char* one, const char* many, const KrAt* at) { kr_panic_room(more, one, many, at); }
bool kr_rt_can_have(size_t bytes) { return kr_can_have(bytes); }
size_t kr_rt_room(size_t len, size_t cap, size_t more, size_t size, const char* one, const char* many, const KrAt* at) { return kr_room(len, cap, more, size, one, many, at); }
_Noreturn void kr_rt_fatal(const char* msg) { kr_fatal(msg); }

void* kr_rt_xmalloc(size_t size) { return kr_xmalloc(size); }
void* kr_rt_xcalloc(size_t count, size_t size) { return kr_xcalloc(count, size); }
void kr_rt_free(void* ptr, size_t size) { kr_free(ptr, size); }
void* kr_rt_xrealloc(void* ptr, size_t old_size, size_t new_size) { return kr_xrealloc(ptr, old_size, new_size); }

size_t kr_rt_utf8_valid_up_to(const uint8_t* p, size_t len) { return kr_utf8_valid_up_to(p, len); }
KrRes_str_strview kr_rt_read_file(KrStrView path) { return kr_read_file(path); }

void kr_rt_random_bytes(uint8_t* out, size_t len) { kr_random_bytes(out, len); }
uint64_t kr_rt_hash_bytes(const uint8_t* data, size_t len) { return kr_hash_bytes(data, len); }
uint64_t kr_rt_hash_key_bytes(const uint8_t* data, size_t len, uint64_t salt) { return kr_hash_key_bytes(data, len, salt); }
uint64_t kr_rt_hash_u128(kr_u128 x, uint64_t salt) { return kr_hash_u128(x, salt); }

size_t kr_rt_fmt_u64(uint64_t v, uint8_t* out) { return kr_fmt_u64(v, out); }
size_t kr_rt_fmt_u128(kr_u128 v, uint8_t* out) { return kr_fmt_u128(v, out); }
size_t kr_rt_fmt_i128(kr_i128 v, uint8_t* out) { return kr_fmt_i128(v, out); }
size_t kr_rt_fmt_u128_zpad(kr_u128 v, size_t width, uint8_t* out) { return kr_fmt_u128_zpad(v, width, out); }
size_t kr_rt_fmt_i128_zpad(kr_i128 v, size_t width, uint8_t* out) { return kr_fmt_i128_zpad(v, width, out); }
size_t kr_rt_fmt_u128_hex(kr_u128 v, bool upper, size_t width, uint8_t* out) { return kr_fmt_u128_hex(v, upper, width, out); }
size_t kr_rt_fmt_i128_hex(kr_i128 v, bool upper, size_t width, uint8_t* out) { return kr_fmt_i128_hex(v, upper, width, out); }
size_t kr_rt_fmt_float_prec(double v, int prec, uint8_t* out) { return kr_fmt_float_prec(v, prec, out); }
size_t kr_rt_utf8_encode(uint32_t cp, uint8_t* out) { return kr_utf8_encode(cp, out); }
size_t kr_rt_fmt_f32(float v, uint8_t* out) { return kr_fmt_f32(v, out); }
size_t kr_rt_fmt_f64(double v, uint8_t* out) { return kr_fmt_f64(v, out); }

void kr_rt_print_u64(uint64_t v, char after) { kr_print_u64(v, after); }
void kr_rt_print_i64(int64_t v, char after) { kr_print_i64(v, after); }
void kr_rt_print_u128(kr_u128 v, char after) { kr_print_u128(v, after); }
void kr_rt_print_i128(kr_i128 v, char after) { kr_print_i128(v, after); }
void kr_rt_print_f32(float v, char after) { kr_print_f32(v, after); }
void kr_rt_print_f64(double v, char after) { kr_print_f64(v, after); }
void kr_rt_print_char(uint32_t v, char after) { kr_print_char(v, after); }
void kr_rt_print_bool(bool v, char after) { kr_print_bool(v, after); }
void kr_rt_print_text(const uint8_t* text, size_t len, char after) { kr_print_text(text, len, after); }
void kr_rt_print_error(KrStrView text) { kr_print_error(text); }
int kr_rt_out_all(int fd, struct iovec* parts, int count) { return kr_out_all(fd, parts, count); }
bool kr_rt_out_is_gone(int fd, int err) { return kr_out_is_gone(fd, err); }
bool kr_rt_c_printed(void) { return KR_C_PRINTED; }
void kr_rt_show_out(KrStr* to) { kr_show_out(to); }
void kr_rt_show_start(KrShown* shown, KrStr* to) { kr_show_start(shown, to); }
void kr_rt_show_end(const KrShown* shown) { kr_show_end(shown); }
void kr_rt_show_text(KrStr* to, const char* text, size_t len, bool prints) { kr_show_text(to, text, len, prints); }
void kr_rt_show_str(KrStr* to, KrStrView s, bool prints) { kr_show_str(to, s, prints); }
void kr_rt_show_quoted(KrStr* to, KrStrView s, bool prints) { kr_show_quoted(to, s, prints); }
void kr_rt_show_quoted_char(KrStr* to, uint32_t c) { kr_show_quoted_char(to, c); }

KrStrView kr_rt_strview_trim_wide(KrStrView s) { return kr_strview_trim_wide(s); }
size_t kr_rt_text_find(KrStrView s, KrStrView needle, size_t from) { return kr_text_find(s, needle, from); }
size_t kr_rt_text_plain_end(KrStrView s, size_t start) { return kr_text_plain_end(s, start); }
void kr_rt_text_add_quoted(KrStr* b, KrStrView s) { kr_text_add_quoted(b, s); }
bool kr_rt_split_next(KrSplit* it, KrStrView* part) { return kr_split_next(it, part); }
bool kr_rt_split_part(KrStrView s, KrStrView separator, size_t* at, KrStrView* part) { return kr_split_part(s, separator, at, part); }
KrStr kr_rt_text_replace(KrStrView s, KrStrView from, KrStrView to) { return kr_text_replace(s, from, to); }
KrStr kr_rt_text_to_lower(KrStrView s) { return kr_text_to_lower(s); }
KrStr kr_rt_text_to_upper(KrStrView s) { return kr_text_to_upper(s); }
KrParse kr_rt_parse_float(KrStrView s, double* out) { return kr_parse_float(s, out); }

void kr_rt_stack_guard_start(void) { kr_stack_guard_start(); }
void kr_rt_stack_guard_end(void) { kr_stack_guard_end(); }
"#;

static KR_RUNTIME_TASKS_EXPORTS_C: &str = r#"
void kr_rt_stack_guard_use(uintptr_t low, uintptr_t high) { kr_stack_guard_use(low, high); }
void kr_rt_stack_guard_own(uintptr_t* low, uintptr_t* high) { kr_stack_guard_own(low, high); }
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::{
        KRAKEN_BYTES_H, KRAKEN_CLOCK_H, KRAKEN_COMPRESS_H, KRAKEN_EXEC_H, KRAKEN_FS_H, KRAKEN_MAP_H, KRAKEN_NET_H,
        KRAKEN_OS_H, KRAKEN_RANDOM_H, KRAKEN_SQLITE_H, KRAKEN_SYNC_H, KRAKEN_SYS_H, KRAKEN_TLS_H,
        KRAKEN_WRITER_H,
    };

    #[test]
    fn runtime_c_exports_hash_keys_cleanly() {
        let rt = build_runtime_c(false, false, false);
        assert!(
            rt.contains("extern KrHashKeys kr_hash_keys;\nKrHashKeys kr_hash_keys;"),
            "expected kr_hash_keys export in runtime.c"
        );
        assert!(!rt.contains("static KrHashKeys kr_hash_keys;"));
    }

    /// The functions in C code, by name, as words and signs without comments. `KR_MIN_MAX(kr_min_f32, ..)` makes
    /// one too.
    fn c_functions(c: &str) -> HashMap<String, Vec<String>> {
        let mut code = String::new();
        let mut rest = c;
        while let Some((before, comment)) = rest.split_once("/*") {
            code.push_str(before);
            rest = comment.split_once("*/").map_or("", |(_, after)| after);
        }
        code.push_str(rest);
        let code: String = code.lines().map(|line| line.split("//").next().unwrap_or("").to_string() + "\n").collect();
        let words = |text: &str| {
            let mut all: Vec<String> = Vec::new();
            let mut is_word = false;
            for c in text.chars() {
                let goes_on = is_word && (c.is_ascii_alphanumeric() || c == '_');
                is_word = c.is_ascii_alphanumeric() || c == '_';
                match all.last_mut() {
                    Some(last) if goes_on => last.push(c),
                    _ if c.is_whitespace() => {}
                    _ => all.push(c.to_string()),
                }
            }
            all
        };
        let mut found = HashMap::new();
        let mut at = 0;
        for line in code.split_inclusive('\n') {
            let start = at;
            at += line.len();
            if let Some(name) = line.strip_prefix("KR_MIN_MAX(").and_then(|args| args.split(',').next()) {
                found.insert(name.to_string(), words(line));
                continue;
            }
            // A function can start in one line and have its `{` in a later one, but no `;` comes before it.
            let head = code[start..].split(['{', ';']).next().unwrap_or("");
            let is_function = code[start + head.len()..].starts_with('{') && head.trim_end().ends_with(')');
            if !line.starts_with(|c: char| c.is_ascii_alphabetic()) || !is_function {
                continue;
            }
            let Some(name) = head.split('(').next().and_then(|before| generated_names(before).last()) else { continue };
            let mut open = 0;
            let end = code[start..].find(|c| {
                open += i32::from(c == '{') - i32::from(c == '}');
                c == '}' && open == 0
            });
            let from = start + head.find(name).expect("found in it");
            found.insert(name.to_string(), words(&code[from..start + end.expect("a `}`") + 1]));
        }
        found
    }

    /// The header for the parts of a large program is written by hand. It needs each function of the runtime that
    /// the generated code can call, and its copies have to do the same as the ones in small programs.
    ///
    /// This doesn't see a function that is made by another macro than `KR_MIN_MAX`, a new `#define` that the generated
    /// code writes, and names that begin with a piece, such as `kr_{op}_f64`.
    #[test]
    fn the_shared_header_has_what_large_programs_need() {
        let runtime = c_functions(&[KRAKEN_RUNTIME_H, KRAKEN_TEXT_H, SHOW_HELPERS].concat());
        let copies = c_functions(KR_SHARED_RUNTIME_H);
        assert!(runtime.len() > 160 && copies.len() > 60, "{} {}", runtime.len(), copies.len());
        let different: Vec<_> = copies.keys().filter(|name| runtime.get(*name) != copies.get(*name)).collect();
        assert!(different.is_empty(), "not the same as in the runtime: {different:?}");
        let min_and_max = |c: &'static str| {
            let start = c.find("#if defined(__aarch64__)\n#define KR_KNOWS_ZEROS").expect("the start of the macro");
            let end = c[start..].find("\nKR_MIN_MAX(").expect("its first use");
            &c[start..start + end]
        };
        assert_eq!(min_and_max(KR_SHARED_RUNTIME_H), min_and_max(KRAKEN_RUNTIME_H));
        let defines = |c: &'static str| {
            let is_one = |line: &&str| ["#define KR_FIXED(", "#define KR_INLINE "].iter().any(|start| line.starts_with(start));
            c.lines().filter(is_one).collect::<Vec<_>>()
        };
        assert_eq!(defines(KR_SHARED_RUNTIME_H), defines(KRAKEN_RUNTIME_H));
        assert_eq!(defines(KR_SHARED_RUNTIME_H).len(), 4);

        // All that writes C code, and the C code that goes into the parts as it is. `std_main.c` has the last ones.
        let mut writers = vec![
            include_str!("codegen_c.rs").split("\n#[cfg(test)]\n").next().expect("the code before the tests"),
            include_str!("radix_sort.rs"),
        ];
        let std = [
            KRAKEN_MAP_H, KRAKEN_BYTES_H, KRAKEN_SYS_H, KRAKEN_FS_H, KRAKEN_OS_H, KRAKEN_CLOCK_H, KRAKEN_EXEC_H,
            KRAKEN_SYNC_H, KRAKEN_NET_H, KRAKEN_TLS_H, KRAKEN_SQLITE_H, KRAKEN_COMPRESS_H, KRAKEN_RANDOM_H,
            KRAKEN_WRITER_H,
        ];
        writers.extend(std);
        let has: HashSet<&str> = generated_names(KR_SHARED_RUNTIME_H).chain(generated_names(KR_TASKS_SHARD_PREAMBLE)).collect();
        // Only other functions of the runtime call these, although `kr_fmt_{write}` could be one of them.
        let inner = [
            "kr_fmt_decimal",
            "kr_fmt_special",
            "kr_fmt_short",
            "kr_fmt_eight_digits",
            "kr_fmt_sixteen_digits",
            "kr_show_escape",
            "kr_line_out",
            "kr_out_failed",
            "kr_show_cut",
            "kr_shown_here",
            "kr_show_is_open",
            "kr_crash",
        ];
        let names: HashSet<&str> = writers.iter().flat_map(|text| generated_names(text)).collect();
        // Names such as `kr_max_{ty}`: what is before the `{` and after the `}`.
        let mut patterns: HashSet<(&str, &str)> = HashSet::new();
        for text in &writers {
            for (at, _) in text.match_indices("kr_") {
                let word = text[at..].split(|c: char| !c.is_ascii_alphanumeric() && !"_{}".contains(c)).next().unwrap_or("");
                if let (Some((before, _)), Some((_, after))) = (word.split_once('{'), word.rsplit_once('}'))
                    && before.ends_with('_')
                    && before != "kr_"
                {
                    patterns.insert((before, after));
                }
            }
        }
        assert!(patterns.contains(&("kr_show_", "")), "{patterns:?}");
        let is_written = |name: &str| {
            let fits = |(before, after): &(&str, &str)| {
                name.len() > before.len() + after.len() && name.starts_with(before) && name.ends_with(after)
            };
            !inner.contains(&name) && (names.contains(name) || patterns.iter().any(fits))
        };
        let missing: Vec<_> = runtime.keys().filter(|name| !has.contains(name.as_str()) && is_written(name)).collect();
        assert!(missing.is_empty(), "not in the header: {missing:?}");
    }

    /// Without `-mno-outline`, each call in these loops took half as long again as in Rust.
    #[test]
    fn a_release_build_keeps_the_code_in_its_loops() {
        let src = "enum Light {
    Red
    Green
    Off(why: str)

    fn after(&self, by: int) -> int {
        return when self {
            Red { by ^ 1 }
            Green { by ^ 2 }
            Off(why) { why.len() as int }
        }
    }
}

fn main() {
    let text = str(\"100 200\")
    let words = text.split(\" \")
    let light = Light.Red
    let mut sum = 0
    if words.len() == 2 {
        for i in 0..(words[0].parse_int() else 1) { sum = (sum + light.after(i)) & 0xFFFFFFF }
    } else {
        for i in 0..(words[1].parse_int() else 1) { sum = (sum + light.after(i)) & 0xFFFFFFF }
    }
    print(sum)
}
";
        let dir = env::temp_dir().join(format!("kraken_loops_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (stats, out) = build_and_run(src, &dir.join("small"), true, &dir.join("cache"));
        assert!(!stats.sharded);
        assert_eq!(out, "4950\n");
        let _ = fs::remove_dir_all(&dir);
    }

    /// Such C code would run and read the wrong memory.
    #[test]
    fn a_pointer_of_the_wrong_type_stops_every_build() {
        let start = "typedef struct { int* data; long len; } View;\n";
        let wrong = [
            "long f(int** a) { View const* v = a; return v->len; }",
            "long f(int* a) { long b = a; return b; }",
            "int* f(long a) { return a; }",
        ];
        let harmless = "int f(int const* a) { int* b = a; return *b; }";
        let dir = env::temp_dir().join(format!("kraken_wrong_pointer_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (file, program) = (dir.join("part.c"), dir.join("program"));
        for release in [false, true] {
            let cpu = Cpu::default();
            for flags in [common_compile_flags(release, false, true, &cpu), runtime_compile_flags(release, false, true, &cpu)] {
                let compile = |code: &str| {
                    fs::write(&file, format!("{start}{code}\n")).unwrap();
                    compile_c_to_cached_obj(&file, None, None, &flags, &dir.join("part.o"), "part", &Needed::default())
                };
                for code in wrong {
                    let err = compile(code).expect_err(code);
                    assert!(err.contains("error: incompatible"), "{err}");
                }
                compile(harmless).unwrap();
            }
            let whole = |code: &str| {
                let code = format!("{start}{code}\nint main(void) {{ return 0; }}\n");
                codegen_c::compile_c(&code, &program, release, false, &CParts::default(), &cpu, None)
            };
            wrong.iter().for_each(|code| assert!(whole(code).is_err(), "{code}"));
            whole(harmless).unwrap();
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tiny_program_uses_single_file_and_large_program_shards_and_caches() {
        let dir = env::temp_dir().join(format!("kraken_par_unit_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let private_cache = dir.join("private-cache");

        let compile_src = |src: &str, out_bin: &Path| build_and_run(src, out_bin, false, &private_cache);

        // 1. Tiny 10-function program stays on single-file path.
        let mut tiny = String::new();
        for i in 0..9 {
            tiny.push_str(&format!("fn t_{i}(x: int) -> int {{ return x + {i} }}\n"));
        }
        tiny.push_str("fn main() { print(t_0(1) + t_8(2)) }\n");
        let tiny_bin = dir.join("tiny");
        let (tiny_stats, tiny_out) = compile_src(&tiny, &tiny_bin);
        assert!(!tiny_stats.sharded, "tiny program must stay on single-file path");
        assert_eq!(tiny_stats.total_shards, 1);
        assert_eq!(tiny_out, "11\n");

        // 2. Large 130-function program uses parallel sharding and caches shards cleanly.
        let gen_large = |delta: i64| {
            let mut s = String::new();
            for i in 0..130 {
                let extra = if i == 65 { delta } else { 0 };
                s.push_str(&format!(
                    "fn lf_{i}(x: int) -> int {{ return x + {i} + {extra} }}\n"
                ));
            }
            s.push_str("fn main() {\n    let mut sum = 0\n");
            for i in 0..130 {
                s.push_str(&format!("    sum += lf_{i}(1)\n"));
            }
            s.push_str("    print(sum)\n}\n");
            s
        };

        let large_bin = dir.join("large");
        let src_a = gen_large(0);
        let (s1, out1) = compile_src(&src_a, &large_bin);
        assert!(s1.sharded, "130-function program must use sharded build");
        assert!(s1.total_shards >= 3);

        // Identical rebuild -> 100% shard & runtime cache hit.
        let (s2, out2) = compile_src(&src_a, &large_bin);
        assert!(s2.sharded);
        assert_eq!(s2.compiled_shards, 0);
        assert_eq!(s2.cached_shards, s2.total_shards);
        assert!(s2.runtime_cached);
        assert_eq!(out1, out2);

        // Edit 1 function body -> only 1 shard recompiles!
        let src_b = gen_large(100);
        let (s3, out3) = compile_src(&src_b, &large_bin);
        assert!(s3.sharded);
        assert_eq!(s3.compiled_shards, 1, "editing 1 function should recompile only 1 shard");
        assert_eq!(s3.cached_shards, s3.total_shards - 1);
        assert!(s3.runtime_cached);
        assert_ne!(out1, out3);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn min_and_max_in_a_large_program() {
        let mut src = String::new();
        for i in 0..70 {
            src.push_str(&format!("fn f{i}(a: float, b: float) -> float {{ return a.max(b) - a.min(b) + {i}.0 }}\n"));
            src.push_str(&format!("fn g{i}(a: f32, b: f32) -> f32 {{ return a.min(b) + a.max(b) }}\n"));
        }
        src.push_str("fn main() {\n    let mut sum = 0.0\n");
        (0..70).for_each(|i| src.push_str(&format!("    sum += f{i}(1.0, 3.5) + (g{i}(0.5, 1.0) as float)\n")));
        src.push_str("    let zero = 0.0\n    let nan = zero / zero\n    print(sum, (-zero).max(zero), zero.min(-zero), nan.max(2.0))\n}\n");
        let dir = env::temp_dir().join(format!("kraken_min_max_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        for release in [false, true] {
            let (stats, out) = build_and_run(&src, &dir.join("large"), release, &dir.join("cache"));
            assert!(stats.sharded);
            assert_eq!(out, "2695 0 -0 2\n");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_full_disk_is_not_a_folder_that_somebody_emptied() {
        use std::os::unix::fs::PermissionsExt;

        let cache = env::temp_dir().join(format!("kraken_par_full_{}", std::process::id()));
        let _ = fs::remove_dir_all(&cache);
        cache::make_folder(&cache).unwrap();
        let is_one_gone = || {
            let needed = Needed::default();
            cached_calls_object(&cache, false, &needed).err().map(|_| needed.is_one_gone())
        };
        // Nothing can be written here either. Only root still can.
        fs::set_permissions(&cache, fs::Permissions::from_mode(0o500)).unwrap();
        if fs::write(cache.join("file"), "").is_err() {
            assert_eq!(is_one_gone(), Some(false), "so the program is built without the list");
        }
        fs::set_permissions(&cache, fs::Permissions::from_mode(0o700)).unwrap();
        fs::remove_dir_all(&cache).unwrap();
        assert_eq!(is_one_gone(), Some(true), "so the build runs again");
    }

    #[test]
    fn builds_work_while_others_clean_the_cache() {
        use std::sync::atomic::AtomicBool;

        let dir = env::temp_dir().join(format!("kraken_par_clean_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let cache = dir.join("cache");
        cache::make_folder(&cache).unwrap();
        let stop = AtomicBool::new(false);
        std::thread::scope(|s| {
            for _ in 0..2 {
                s.spawn(|| {
                    while !stop.load(Ordering::Relaxed) {
                        cache::empty(&cache);
                        std::thread::sleep(Duration::from_millis(20));
                    }
                });
            }
            let build = |program: usize| {
                let mut src: String = (0..130).map(|i| format!("fn f{i}(x: int) -> int {{ return x + {i} + {program} }}\n")).collect();
                src += "fn main() { print(f0(1) + f129(2)) }\n";
                // The second time, some files are in the cache and some are gone.
                for time in 0..2 {
                    let (_, out) = build_and_run(&src, &dir.join(format!("program_{program}")), false, &cache);
                    assert_eq!(out, format!("{}\n", 132 + 2 * program), "{program} {time}");
                }
            };
            let builds: Vec<_> = (0..4).map(|program| s.spawn(move || build(program))).collect();
            let results: Vec<_> = builds.into_iter().map(|build| build.join()).collect();
            stop.store(true, Ordering::Relaxed);
            assert!(results.iter().all(Result::is_ok), "a build failed");
        });
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_deleted_header_is_written_again() {
        let dir = env::temp_dir().join(format!("kraken_par_header_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let make = || ensure_cached_pch(&dir, "1", "int one;\n", &["-std=c11"], &Needed::default()).unwrap();
        let made = make();
        let time = || fs::metadata(&made).unwrap().modified().unwrap();
        let first = time();
        fs::remove_file(made.with_extension("h")).unwrap();
        std::thread::sleep(Duration::from_millis(1100));
        // The old compiled header still fits, so clang takes it.
        assert_eq!((make(), time()), (made.clone(), first));
        let source = dir.join("a.c");
        fs::write(&source, "int two(void) { return one; }\n").unwrap();
        let object = dir.join("a.o");
        compile_c_to_cached_obj(&source, None, Some(&made), &["-std=c11"], &object, "a", &Needed::default()).unwrap();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_full_disk_is_named() {
        let said = [
            "could not write `/a/b.o`: No space left on device",
            "`clang` failed:\nfatal error: error in backend: IO failure on output stream: No space left on device",
            "`clang` failed:\nld: write() failed, errno=28",
        ];
        for message in said {
            assert!(explain(message.to_string()).render().starts_with("error: the disk is full\n"), "{message}");
        }
        assert!(!explain("`clang` failed:\nerror: unknown type".to_string()).render().contains("disk"));
    }

    fn lowered(src: &str) -> (IrModule, TypeRegistry) {
        use crate::{checker, ir, lexer, parser};

        let tokens = lexer::lex(src).unwrap();
        let prog = parser::parse(&tokens).unwrap();
        let reg = checker::check(&prog).unwrap();
        let module = ir::lower(&prog, &reg);
        ir::verify(&module).unwrap();
        (module, reg)
    }

    /// Builds a program with a cache of its own and every warning as an error, and returns what it prints.
    fn build_and_run(src: &str, out_bin: &Path, release: bool, cache: &Path) -> (BuildStats, String) {
        let (module, reg) = lowered(src);
        let stats =
            build_native_with_stats(&module, &reg, out_bin, release, true, false, true, &CParts::default(), &Cpu::default(), Some(cache)).unwrap();
        if release {
            let names = Command::new("nm").arg(out_bin).output().unwrap();
            assert!(names.status.success());
            let names = String::from_utf8(names.stdout).unwrap();
            assert!(!names.contains("OUTLINED"), "clang moved code into its own functions");
            if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
                all_start_at_a_multiple_of_64(&names);
            }
        }
        let out = Command::new(out_bin).output().unwrap();
        assert!(out.status.success());
        (stats, String::from_utf8(out.stdout).unwrap())
    }

    /// `names` is what `nm` says about a program. The code for a crash is only small.
    fn all_start_at_a_multiple_of_64(names: &str) {
        let own = names.lines().filter_map(|line| match line.split(' ').collect::<Vec<_>>()[..] {
            [place, "t" | "T", name] if name.starts_with("kr_") => {
                Some((u64::from_str_radix(place, 16).unwrap(), name))
            }
            _ => None,
        });
        let own: Vec<(u64, &str)> = own.filter(|(_, name)| !KRAKEN_CALLS_C.contains(&format!(" {name}("))).collect();
        assert!(!own.is_empty(), "no functions: {names}");
        let others: Vec<_> = own.iter().filter(|(place, _)| place % 64 != 0).collect();
        assert!(others.is_empty(), "{others:?}");
    }

    #[test]
    fn the_tls_library_is_only_made_once() {
        let dir = env::temp_dir().join(format!("kraken_tls_unit_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let cache = dir.join("cache");
        let library = cache.join("libawslc-1.a");
        let in_cache = || {
            let mut names: Vec<String> = fs::read_dir(&cache)
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        };

        // Nothing stays behind if it fails, and the next build tries again.
        let failed = |reason: &str| {
            make_tls_library_once(&cache, &library, &Needed::default(), |dir, out| {
                fs::write(dir.join("half.o"), "half").unwrap();
                fs::write(out, "half").unwrap();
                Err(reason.to_string())
            })
        };
        let no_space = "could not build the TLS library: cannot pack AWS-LC: no space";
        assert_eq!(failed("cannot pack AWS-LC: no space"), Err(no_space.to_string()));
        let not_here = "TLS is not available for plan9-x86_64";
        assert_eq!(failed(not_here), Err(not_here.to_string()));
        assert_eq!(in_cache(), ["libawslc.lock"]);

        // Files of a build that was stopped are gone before the next one starts. Of several at once, one makes it.
        cache::make_folder(&cache.join("libawslc-build/crypto")).unwrap();
        let made = AtomicUsize::new(0);
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    make_tls_library_once(&cache, &library, &Needed::default(), |dir, out| {
                        assert_eq!(fs::read_dir(dir).unwrap().count(), 0);
                        made.fetch_add(1, Ordering::Relaxed);
                        std::thread::sleep(std::time::Duration::from_millis(50));
                        assert!(!library.exists());
                        fs::write(out, "library").map_err(|e| e.to_string())
                    })
                    .unwrap();
                    assert_eq!(fs::read_to_string(&library).unwrap(), "library");
                });
            }
        });
        assert_eq!(made.into_inner(), 1);
        assert_eq!(in_cache(), ["libawslc-1.a", "libawslc.lock", "written"]);

        // Somebody empties the folder meanwhile, and another build may start in the new one.
        for has_other in [false, true] {
            let runs = AtomicUsize::new(0);
            let result = cache::again_if_gone(&cache, |needed| {
                let _ = fs::remove_file(&library);
                make_tls_library_once(&cache, &library, needed, |_, out| {
                    if runs.fetch_add(1, Ordering::Relaxed) > 0 {
                        return fs::write(out, "library").map_err(|e| e.to_string());
                    }
                    fs::remove_dir_all(&cache).unwrap();
                    if has_other {
                        cache::make_folder(&cache.join("libawslc-build")).unwrap();
                        fs::write(cache.join("libawslc.lock"), "").unwrap();
                    }
                    Err("a file is missing".to_string())
                })
            });
            assert_eq!((result, runs.into_inner()), (Ok(()), 2), "{has_other}");
            assert_eq!(fs::read_to_string(&library).unwrap(), "library");
        }
        // The folder of that other build stays as it is.
        fs::remove_file(&library).unwrap();
        let theirs = cache.join("libawslc-build/theirs.o");
        let result = make_tls_library_once(&cache, &library, &Needed::default(), |_, _| {
            fs::remove_dir_all(&cache).unwrap();
            cache::make_folder(theirs.parent().unwrap()).unwrap();
            fs::write(cache.join("libawslc.lock"), "").unwrap();
            fs::write(&theirs, "").unwrap();
            Err("a file is missing".to_string())
        });
        assert!(result.is_err() && theirs.exists());
        // Any other mistake stays one, also if other builds wait for the lock.
        let runs = AtomicUsize::new(0);
        let result = cache::again_if_gone(&cache, |needed| {
            make_tls_library_once(&cache, &library, needed, |_, _| {
                runs.fetch_add(1, Ordering::Relaxed);
                let _ = fs::OpenOptions::new().write(true).open(cache.join("libawslc.lock")).unwrap().try_lock();
                Err("no space".to_string())
            })
        });
        assert_eq!((result.is_err(), runs.into_inner()), (true, 1));
        let _ = fs::remove_dir_all(&dir);
    }

    /// This calls AWS-LC from C. `tests/tls_bindings.rs` has programs with `std/tls`.
    #[test]
    fn programs_with_tls_are_linked_with_aws_lc() {
        use crate::runtime;

        let dir = env::temp_dir().join(format!("kraken_tls_link_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let header = "#include <stdio.h>\nextern const char* OpenSSL_version(int);\n\
                      extern const void* TLS_method(void);\n";
        let call = "__attribute__((constructor)) static void use_tls(void) {\n    \
                    printf(\"%s %d\\n\", OpenSSL_version(0), TLS_method() != NULL);\n    fflush(stdout);\n}\n";
        let run = |bin: &Path| {
            let out = Command::new(bin).output().unwrap();
            assert!(out.status.success());
            String::from_utf8(out.stdout).unwrap()
        };

        // The usual cache is empty in a new container, so Cargo's folder keeps the library for the next run.
        let tests = env::current_exe().unwrap();
        let kept = cached_tls_library(&tests.ancestors().nth(2).unwrap().join("tls-cache"), &Needed::default()).unwrap();
        let root = cache::folder().unwrap();
        let usual = root.join(kept.file_name().unwrap());
        if !usual.exists() {
            let new = usual.with_extension(std::process::id().to_string());
            fs::copy(&kept, &new).unwrap();
            fs::rename(&new, &usual).unwrap();
        }

        // A program in one file, with the real header. The system may not have a list of who to trust.
        let small_c = [
            "#define KR_TASKS 1\n",
            KRAKEN_RUNTIME_H,
            KRAKEN_TEXT_H,
            runtime::KRAKEN_SYS_H,
            runtime::KRAKEN_CLOCK_H,
            runtime::KRAKEN_SYNC_H,
            runtime::KRAKEN_NET_H,
            awslc::ASKS_SYSTEM,
            runtime::KRAKEN_TLS_H,
            "int main(void) {\n    KrTlsTrust* trust = NULL;\n    if (kr_tls_trust_system(&trust) == 0) ",
            "kr_tls_trust_drop(&trust);\n    puts(\"asked\");\n    return 0;\n}\n",
        ];
        for release in [false, true] {
            let small = dir.join(format!("small_{release}"));
            codegen_c::compile_c(&small_c.concat(), &small, release, true, &CParts::default(), &Cpu::default(), None).unwrap();
            assert_eq!(run(&small), "asked\n");
        }

        // And one in several files.

        let mut src: String = (0..70).map(|i| format!("fn f{i}(x: int) -> int {{ return x + {i} }}\n")).collect();
        src += "fn main() { print(f0(1) + f69(2)) }\n";
        let (module, reg) = lowered(&src);
        for release in [false, true] {
            let mut sharded = emit_c_sharded(&module, &reg, false, false, KR_SHARED_RUNTIME_H, KR_TASKS_SHARD_PREAMBLE);
            sharded.shared_header.insert_str(0, header);
            sharded.uses_tls = true;
            sharded.helpers_shard.push_str(call);
            let large = dir.join(format!("large_{release}"));
            let mode = Mode { release, werror: true, cpu: &Cpu::default() };
            compile_sharded(&sharded, &module.sources, &large, mode, &CParts::default(), &root).unwrap();
            assert_eq!(run(&large), "AWS-LC 5.19.0 1\n72\n");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_small_functions_that_can_be_copied_are() {
        let start = "#ifndef KR_SHARED_H\n#include \"kr_shared.h\"\n#endif\n\n";
        let names = ["small", "last", "table", "state", "count", "large", "cold", "odd", "caller"];
        let mut header = "#define KR_UNUSED __attribute__((unused))\n".to_string();
        header.extend(names.iter().map(|name| format!("extern int kr_fn_{name}(int v0);\n")));
        let last = "int kr_fn_last(int v0) {\n    return v0 + 1;\n}\n";
        let step = "KR_UNUSED static inline int kr_loop_step(int v0) {\n    return v0 * 2;\n}\n";
        let twice = "KR_UNUSED static inline int kr_loop_a(int v0) {\n    return kr_loop_step(kr_loop_step(v0));\n}\n";
        let small = "int kr_fn_small(int v0) {\n    return kr_loop_a(v0) + kr_fn_last(v0) + kr_loop_step(v0);\n}\n";
        let first = [
            start,
            last,
            step,
            twice,
            small,
            // A table in a function, a variable of the file, and a variable that has to exist only once.
            "int kr_fn_table(int v0) {\n    static const int _kr_aconst_0[1] = { 1 };\n    return _kr_aconst_0[v0];\n}\n",
            "static int kr_total;\nint kr_fn_state(int v0) {\n    return kr_total += v0;\n}\n",
            "int kr_fn_count(int v0) {\n    static int count = 0;\n    return count += v0;\n}\n",
            &format!("int kr_fn_large(int v0) {{\n    if (v0 < 3) goto bb1;\n{}bb1:;\n    return v0;\n}}\n", "    v0 = v0 * 3 + 1;\n".repeat(60)),
            "KR_NOINLINE int kr_fn_cold(int v0) {\n    return v0;\n}\n",
            // A static function that cannot be read, because of the bracket before its name.
            "__attribute__((unused)) static int kr_odd(int v0) {\n    return v0;\n}\n",
            "int kr_fn_odd(int v0) {\n    return kr_odd(v0);\n}\n",
        ]
        .concat();
        let calls: Vec<String> = names[..8].iter().map(|name| format!("kr_fn_{name}(v0)")).collect();
        let caller = format!("int kr_fn_caller(int v0) {{\n    return {};\n}}\n", calls.join(" + "));

        let files = with_copies_to_inline(&header, &[], &[&first, &format!("{start}{caller}")]);
        // The caller is small as well, but nothing in the first file calls it.
        assert_eq!(files[0], first);
        let copy = "extern inline __attribute__((gnu_inline)) ";
        let (start, rest) = start.split_at(start.len() - 1);
        assert_eq!(files[1], format!("{start}{copy}{last}{step}{twice}{copy}{small}{rest}{caller}"));
    }

    #[test]
    fn a_function_as_short_as_its_call_is_always_copied() {
        let start = "#ifndef KR_SHARED_H\n#include \"kr_shared.h\"\n#endif\n\n";
        let header = "extern int kr_fn_step(int v0);\nextern int kr_fn_caller(int v0);\n";
        let step = "    v0 = v0 * 3 + 1;\n";
        // The caller is large and has no loop, so other small functions stay calls.
        let long = step.repeat(MAX_SHARED_FN / step.trim().len() + 1);
        let caller = format!("{start}int kr_fn_caller(int v0) {{\n{long}    v0 = kr_fn_step(v0);\n    return v0;\n}}\n");
        let is_copied = |times: usize| {
            let first = format!("{start}int kr_fn_step(int v0) {{\n{}    return v0;\n}}\n", step.repeat(times));
            with_copies_to_inline(header, &[], &[&first, &caller])[1].contains("gnu_inline)) int kr_fn_step(")
        };
        assert!(is_copied(1));
        assert!(!is_copied(ALWAYS_SHARED_FN / step.trim().len() + 1));
    }

    #[test]
    fn a_long_calculation_is_copied() {
        let start = "#ifndef KR_SHARED_H\n#include \"kr_shared.h\"\n#endif\n\n";
        let step = "    v0 = v0 * 3 + 1;\n";
        let is_copied = |lines: &str| {
            let header = "extern int kr_fn_sum(int v0);\nextern int kr_fn_caller(int v0);\n";
            let first = format!("{start}int kr_fn_sum(int v0) {{\n{lines}    return v0;\n}}\n");
            let files = with_copies_to_inline(header, &[], &[&first, &format!("{start}int kr_fn_caller(int v0) {{\n    return kr_fn_sum(v0);\n}}\n")]);
            files[1].contains("gnu_inline)) int kr_fn_sum(")
        };
        // It has more than `MAX_SHARED_FN`.
        let long = step.repeat(MAX_SHARED_FN / step.trim().len() + 1);
        assert!(is_copied(&long));
        assert!(!is_copied(&format!("    if (v0 < 3) goto bb1;\n{long}bb1:;\n")));
        assert!(!is_copied(&format!("{long}    v0 = kr_fn_other(v0);\n")));
        assert!(!is_copied(&format!("{long}    if (KR_UNLIKELY(v0 > 9)) v0 = 3;\n")));
        assert!(!is_copied(&step.repeat(MAX_SHARED_CALCULATION / step.trim().len() + 1)));
    }

    #[test]
    fn long_names_and_declarations_do_not_make_a_function_large() {
        let short = "int kr_fn_f(int v0) {\n    KrP v1;\n    v1 = kr_g(v0);\n    return kr_h(v1);\n}\n";
        let long = "int kr_fn_std_Fcollections_K_KDeque_LP_R_M_look_at(int v0) {\n    KR_UNUSED KrP v2;\n    KrP v1;\n    \
                    KR_ALWAYS(v0 >= 0 && (v0 < 9 || kr_g(v0) > 1));v1 = kr_g(v0);\n    return kr_h(v1);\n}\n";
        assert_eq!(size_of_code(short), size_of_code(long));
        let marked = short.replace("kr_g", &format!("{}kr_g", calls::mark(1))).replace("kr_h", &format!("{}kr_h", calls::mark(12)));
        assert_eq!(size_of_code(short), size_of_code(&marked));
        // From 16 bytes on, a longer name doesn't count more.
        let size_with = |name: &str| size_of_code(&short.replace("kr_h", name));
        assert_eq!(size_with("kr_1234567890123"), size_of_code(short) + 12);
        assert_eq!(size_with(&format!("kr_{}", "1234567890".repeat(9))), size_of_code(short) + 12);
        // More code does.
        assert!(size_of_code(&short.replace("kr_g(v0)", "kr_g(v0) * 2")) > size_of_code(short));
    }

    #[test]
    fn a_function_with_many_calls_is_not_copied() {
        let start = "#ifndef KR_SHARED_H\n#include \"kr_shared.h\"\n#endif\n\n";
        let header = "extern int kr_fn_few(int v0);\nextern int kr_fn_many(int v0);\nextern int kr_fn_caller(int v0);\n";
        let function = |name: &str, calls: usize| {
            let mark = calls::mark(1);
            format!("int kr_fn_{name}(int v0) {{\n    (void)(v0);\n{}    return v0;\n}}\n", format!("    v0 = {mark}kr_g(v0);\n").repeat(calls))
        };
        assert_eq!(number_of_calls(&function("few", MAX_SHARED_CALLS)), MAX_SHARED_CALLS);
        let first = [start, &function("few", MAX_SHARED_CALLS), &function("many", MAX_SHARED_CALLS + 1)].concat();
        let caller = format!("{start}int kr_fn_caller(int v0) {{\n    return kr_fn_few(v0) + kr_fn_many(v0);\n}}\n");
        let files = with_copies_to_inline(header, &[], &[&first, &caller]);
        assert_eq!(files[0], first);
        assert!(files[1].contains("extern inline __attribute__((gnu_inline)) int kr_fn_few(int v0) {"), "{}", files[1]);
        assert!(!files[1].contains("int kr_fn_many(int v0) {"), "{}", files[1]);
    }

    #[test]
    fn copies_are_five_calls_deep() {
        let start = "#ifndef KR_SHARED_H\n#include \"kr_shared.h\"\n#endif\n\n";
        let functions = |names: std::ops::RangeInclusive<usize>, make: fn(usize) -> String| names.map(make).collect::<String>();
        let header = functions(0..=7, |n| format!("extern int kr_fn_call{n}(int v0);\n"));
        let chain = functions(1..=7, |n| {
            let body = if n == 7 { "v0".to_string() } else { format!("kr_fn_call{}(v0)", n + 1) };
            format!("int kr_fn_call{n}(int v0) {{\n    return {body};\n}}\n")
        });
        let caller = format!("{start}int kr_fn_call0(int v0) {{\n    return kr_fn_call1(v0);\n}}\n");
        let files = with_copies_to_inline(&header, &[], &[&format!("{start}{chain}"), &caller]);
        let is_copied = |n: &usize| files[1].contains(&format!("gnu_inline)) int kr_fn_call{n}(int v0) {{"));
        assert_eq!((1..=7).filter(is_copied).collect::<Vec<_>>(), [1, 2, 3, 4, 5]);
    }

    #[test]
    fn copies_that_call_each_other_are_declared_first() {
        let start = "#ifndef KR_SHARED_H\n#include \"kr_shared.h\"\n#endif\n\n";
        let header = "#define KR_UNUSED\n#define KR_HIDDEN\ntypedef struct { int line; } KrAt;\ntypedef int KrClosure_f;\n\
                      extern int kr_fn_owner(int v0);\nextern int kr_fn_caller(int v0);\n";
        let version = |name: &str, other: &str| {
            format!(
                "KR_UNUSED static int kr_fn_{name}(int v0) {{\n    KrOutside_odd k1;\n    kr_check(&kr_at_odd[0]);\n    \
                 return v0 > 0 ? kr_fn_{other}(v0 - 1) : 0;\n}}\n"
            )
        };
        let places = "typedef struct { KrClosure_f head; int* c0; } KrOutside_odd;\nextern const KrAt kr_at_odd[] KR_HIDDEN;\n";
        let declared = [places, "KR_UNUSED static int kr_fn_even(int v0);\nKR_UNUSED static int kr_fn_odd(int v0);\n"].concat();
        let owner = "int kr_fn_owner(int v0) {\n    return kr_fn_even(v0);\n}\n";
        let first = [start, &declared, &version("odd", "even"), &version("even", "odd"), owner].concat();
        let caller = format!("{start}int kr_fn_caller(int v0) {{\n    return kr_fn_owner(v0);\n}}\n");
        let files = with_copies_to_inline(header, &[], &[&first, &caller]);
        let copy = files[1].strip_prefix(start.trim_end()).unwrap().trim_start();
        let even = "KR_UNUSED static int kr_fn_even(int v0);\n";
        assert!(copy.starts_with(&[places, even, &version("odd", "even"), &version("even", "odd"), "extern inline"].concat()), "{copy}");
    }

    #[test]
    fn a_large_function_gets_copies_for_its_loops_only() {
        let start = "#ifndef KR_SHARED_H\n#include \"kr_shared.h\"\n#endif\n\n";
        let names = ["before", "in_loop", "inner", "between", "second", "after", "deep"];
        let mut header: String = names.iter().map(|name| format!("extern int kr_fn_{name}(int v0);\n")).collect();
        header.push_str("extern int kr_fn_caller(int v0);\n");
        let mut first = start.to_string();
        // More than `ALWAYS_SHARED_FN`, or a copy of it would be everywhere.
        let sum = format!("v0{}", " + 1".repeat(ALWAYS_SHARED_FN / 4));
        for name in &names[..6] {
            // A copy is small, so it gets what it calls, in a loop or not.
            let body = if *name == "inner" { "kr_fn_deep(v0)" } else { &sum };
            first += &format!("int kr_fn_{name}(int v0) {{\n    return {body};\n}}\n");
        }
        let last = format!("{start}int kr_fn_deep(int v0) {{\n    return v0 * 7;\n}}\n");
        let caller = |more: usize| {
            format!(
                "{start}int kr_fn_caller(int v0) {{\nbb0:;\n    v0 = kr_fn_before(v0);\n    goto bb1;\nbb1:;\n    \
                 if (v0 > 9) goto bb4;\n    v0 = kr_fn_in_loop(v0);\nbb2:;\n    v0 = kr_fn_inner(v0);\n    \
                 if (v0 % 3) goto bb2;\n    goto bb1;\nbb4:;\n    v0 = kr_fn_between(v0);\nbb5:;\n    \
                 v0 = kr_fn_second(v0);\n    if (v0 % 5) goto bb5; else goto bb6;\nbb6:;\n{}    \
                 return kr_fn_after(v0);\n}}\n",
                "    v0 = v0 * 3 + 1;\n".repeat(more)
            )
        };
        let copies = |more: usize| -> Vec<&str> {
            let files = with_copies_to_inline(&header, &[], &[&first, &last, &caller(more)]);
            let is_copied = |name: &&str| files[2].contains(&format!("gnu_inline)) int kr_fn_{name}(int v0) {{"));
            names.into_iter().filter(is_copied).collect()
        };
        assert_eq!(copies(60), ["in_loop", "inner", "second", "deep"]);
        assert_eq!(copies(0), names);
    }

    /// The shared header and the parts of a program, as clang gets them.
    fn header_and_parts(src: &str) -> (String, Vec<String>) {
        let (module, reg) = lowered(src);
        let c = emit_c_sharded(&module, &reg, false, false, KR_SHARED_RUNTIME_H, KR_TASKS_SHARD_PREAMBLE);
        let parts: Vec<&str> = c.user_shards.iter().map(String::as_str).collect();
        let parts = with_copies_to_inline(&c.shared_header, &c.declared, &parts);
        (c.shared_header, parts.iter().map(|part| with_declared(&c.declared, part)).collect())
    }

    #[test]
    fn a_new_function_only_changes_the_parts_that_use_it() {
        let program = |new: &str, call: &str| {
            let mut src = String::new();
            for i in 0..300 {
                let (new, call) = if i == 150 { (new, call) } else { ("", "") };
                src += &format!("{new}fn f{i}(xs: &[int]) -> int {{\n    let x = xs[{i}]\n    {call}\n    return x + {i}\n}}\n");
            }
            header_and_parts(&(src + "fn main() { print(f0(&[1])) }\n"))
        };
        let (header, parts) = program("", "");
        assert!((6..=16).contains(&parts.len()), "{}", parts.len());
        assert!(!header.contains("kr_fn_f1("));
        for (new, call) in [
            ("", "print(x)"),
            ("fn brand_new(x: int) -> int { return x * 3 }\n", ""),
            ("fn brand_new(xs: &[int]) -> int { return xs[7] * 3 }\n", "print(brand_new(xs))"),
        ] {
            let (new_header, new_parts) = program(new, call);
            assert_eq!(header, new_header, "{new}{call}");
            let changed = new_parts.iter().filter(|part| !parts.contains(part)).count();
            assert!((1..=2).contains(&changed), "{new}{call}: {changed} of {}", new_parts.len());
        }
    }

    /// `never_inline` in `codegen_c.rs` knows this function by its name.
    #[test]
    fn the_multiplication_that_stays_a_call_is_in_the_library() {
        assert!(include_str!("../stdlib/crypto/ed25519.kr").contains("\nfn fe_times("));
    }

    #[test]
    fn a_part_declares_what_it_names() {
        // The header needs the `==` of the struct, because it has the helpers for lists of it.
        let mut src = "struct Id { n: int\n    fn equals(&self, other: &Id) -> bool { return self.n == other.n } }\n".to_string();
        src += &(0..99).map(|i| format!("fn f{i}(x: int) -> int {{ return x + {i} }}\n")).collect::<String>();
        src += "fn main() { print(f0(1) + f98(2), [Id(n: 1)].len()) }\n";
        let (header, parts) = header_and_parts(&src);
        let line = |i: usize| format!("extern int64_t kr_fn_f{i}(int64_t v0);\n");
        let main = parts.iter().find(|part| part.contains("kr_fn_main(void) {")).unwrap();
        assert!(!header.contains(&line(0)) && main.contains(&line(0)) && main.contains(&line(98)), "{main}");
        assert_eq!(parts.iter().filter(|part| part.contains(&line(50))).count(), 1);
    }

    #[test]
    fn a_changed_closure_is_in_one_part() {
        let program = |closures: &str| {
            let mut src = "fn each(xs: &[int], f: &mut fn(int)) { for x in xs { f(x) } }\n".to_string();
            for i in 0..200 {
                let body = if i == 90 { closures.to_string() } else { format!("each(xs, |x| t += x * k + {i})") };
                src += &format!(
                    "fn f{i}(xs: &[int], k: int) -> int {{\n    let m = k * 2\n    let mut t = 0\n    {body}\n    return t + m\n}}\n"
                );
            }
            src += "fn main() { print(f0(&[1], 1)) }\n";
            let (mut module, reg) = lowered(&src);
            crate::closure_versions::write_out(&mut module);
            let c = emit_c_sharded(&module, &reg, false, false, KR_SHARED_RUNTIME_H, KR_TASKS_SHARD_PREAMBLE);
            (c.shared_header, c.user_shards)
        };
        let (header, parts) = program("each(xs, |x| t += x * k)");
        assert!(parts.len() > 4);
        for changed in [
            "each(xs, |x| t += x * k * 3)",
            "each(xs, |x| t += x * k + m)",
            "each(xs, |x| t += x * k)\n    each(xs, |x| t += x + m)",
        ] {
            let (new_header, new_parts) = program(changed);
            assert_eq!(header, new_header, "{changed}");
            assert_eq!(parts.iter().zip(&new_parts).filter(|(old, new)| old != new).count(), 1, "{changed}");
            assert_eq!(parts.len(), new_parts.len());
        }
    }

    #[test]
    fn a_changed_function_is_also_new_where_it_was_copied() {
        let dir = env::temp_dir().join(format!("kraken_par_inline_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let cache = dir.join("cache");
        // `small` and `table` are in the first file of functions, and `caller` in the last.
        let program = |add: i64, prime: i64| {
            let mut s = format!(
                "fn small(x: int) -> int {{ return x * 3 + {add} }}\n\
                 fn table(i: int) -> int {{\n    let primes = [2, 3, 5, 7, 11, {prime}]\n    return primes[i]\n}}\n"
            );
            for i in 0..130 {
                s.push_str(&format!("fn f_{i}(x: int) -> int {{ return x + {i} }}\n"));
            }
            s.push_str("fn caller(x: int) -> int { return small(x) + small(x + 1) * 1000 + table(5) * 1000000 }\n");
            s.push_str("fn main() {\n    let mut sum = 0\n");
            for i in 0..130 {
                s.push_str(&format!("    sum += f_{i}(1)\n"));
            }
            s.push_str("    print(sum, caller(1))\n}\n");
            s
        };
        let bin = dir.join("program");
        let run = |add, prime, release| build_and_run(&program(add, prime), &bin, release, &cache);

        let (first, out) = run(1, 13, true);
        assert!(first.sharded);
        assert_eq!(out, "8515 13007004\n");
        // The file with `small`, and the one with a copy of it.
        let (stats, out) = run(2, 13, true);
        assert_eq!((stats.compiled_shards, out.as_str()), (2, "8515 13008005\n"));
        // A function with a table is never copied.
        let (stats, out) = run(2, 17, true);
        assert_eq!((stats.compiled_shards, out.as_str()), (1, "8515 17008005\n"));
        // All of the first program is still in the cache.
        let (stats, out) = run(1, 13, true);
        assert_eq!((stats.compiled_shards, out.as_str()), (0, "8515 13007004\n"));

        // A debug build has no copies.
        assert_eq!(run(1, 13, false).1, "8515 13007004\n");
        let (stats, out) = run(2, 13, false);
        assert_eq!((stats.compiled_shards, out.as_str()), (1, "8515 13008005\n"));
        let _ = fs::remove_dir_all(&dir);
    }
}
