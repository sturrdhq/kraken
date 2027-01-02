//! Stage 5: C11 Code Generator & Native `clang` Driver.
//! Translates backend-independent `kIR` (`IrModule`) into clean, warning-free C11
//! with `restrict` pointers, null-pointer-optimized `&T?`, automatic boxed recursive
//! types (`T?` and recursive enum payloads), stack-safe iterative drop/copy/eq,
//! fast sized-free allocation, and bounds-check elision.

use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::arm_numbers;
use crate::ast::{BinaryOp, FormatSpec, UnaryOp};
use crate::c_code::CParts;
use crate::cache::{self, Needed};
use crate::calls::{self, Caller, Known, Pieces, Table, functions_in, only_used};
use crate::clang::{self, clang};
use crate::closure_versions::names_in;
use crate::cpu::Cpu;
use crate::c_reach::ReachesC;
use crate::crashes::{self, Crashes, Guard};
use crate::cuts;
use crate::ir::{
    BlockId, Case, FloatMathBinary, FloatMathUnary, IntMathOp, IntUnaryOp, IrBlock, IrCallee, IrConst, IrEnum, IrFormatPart,
    IrFunction, IrInst, IrLocal, IrLoopRegion, IrModule, IrPlace, IrStart, IrStruct, IrTerm, IrVariant, IrWay, LocalId,
    Pred, Printed, SHOW, is_way_from_c,
};
use crate::joined::{given_for_good, stays_inside, taken};
use crate::kept_blocks::{Blocks, Kept, kept_blocks};
use crate::kept_branches::kept_branches;
use crate::names::{main_number, module_of, outermost, without_modules};
use crate::parallel_build::{self, Mode};
use crate::objects::{OWN_COPY, make_own_copy};
use crate::runtime::{
    COMPRESS_NAMES_H, KR_AT_TYPE, KRAKEN_BYTES_H, KRAKEN_CLOCK_H, KRAKEN_CLOSURES_H, KRAKEN_COMPRESS_H, KRAKEN_CRYPTO_H, KRAKEN_EXEC_H, KRAKEN_FS_H,
    KRAKEN_LETTERS_H, KRAKEN_LETTERS_TABLE_H, KRAKEN_MAP_H, KRAKEN_NET_H, KRAKEN_OS_H, KRAKEN_RANDOM_H, KRAKEN_RUNTIME_H, KRAKEN_SQLITE_H, KRAKEN_SYNC_H, KRAKEN_SYS_H,
    KRAKEN_JSON_EQUAL_H, KRAKEN_TEXT_H, KRAKEN_TLS_H, KRAKEN_WIDE_H, KRAKEN_WRITER_H, SQLITE_NAMES_H, TLS_NAMES_H, awslc, sixteen_h,
};
use crate::span::Span;
use crate::start_values::{Place, declared_later, written_before_read};
use crate::types::{
    ARGUMENT_BY_ADDRESS, CLayout, CPlace, CWay, ConstVal, FloatType, FnSig, FnType, IntType, ItemsOp, LetterOp, ListOp, NumberOp,
    RESULT_BY_ADDRESS, TEXT_OF, TextOp, TotalOp, Type, TypeRegistry, bytes_view, is_nullable_pointer, is_shown_in_steps, is_view,
};

mod made_keys;

/// How a value of a type lies in memory.
#[derive(Clone)]
struct Layout {
    size: usize,
    /// Its address is a multiple of this number.
    align: usize,
    /// How many values its bytes could have that no program ever makes. A `T?` uses one of them for `none`.
    free: u64,
    /// Where these values would be: as C writes it behind the name of the value, and how many bytes stand before it.
    at: String,
    offset: usize,
    /// The next one of them.
    next: Free,
}

/// The size and the alignment of a union of these.
fn largest(parts: &[Layout]) -> (usize, usize) {
    let align = parts.iter().map(|part| part.align).max().unwrap_or(1);
    (parts.iter().map(|part| part.size).max().unwrap_or(0).next_multiple_of(align), align)
}

/// The type of `head`: the first field of a type with this alignment, which takes `width` bytes, and the gap behind it.
/// A new value sets both at once, because clang copies a gap that was never set in pieces, which is slow.
fn head_type(align: usize, width: usize) -> Option<&'static str> {
    match align {
        8.. => Some("uint64_t"),
        4 if width < 4 => Some("uint32_t"),
        2 => Some("uint16_t"),
        _ => None,
    }
}

/// A pointer to a `bool` in a struct of C, where C can have written any number. Another task can read it at the same time.
const C_BOOL: &str = "#ifndef KR_C_BOOL
#define KR_C_BOOL
KR_UNUSED static inline bool* kr_c_bool(const uint8_t* at) {
    uint8_t* p = (uint8_t*)(uintptr_t)at;
    if (__atomic_load_n(p, __ATOMIC_RELAXED) > 1) __atomic_store_n(p, 1, __ATOMIC_RELAXED);
    return (bool*)p;
}
static const uint8_t kr_c_true = 1;
// The same for a pointer that only reads. In a union, that number can also be a part of something else, so it stays.
KR_UNUSED static inline bool const* kr_c_bool_read(const uint8_t* at) {
    return (bool const*)(__atomic_load_n(at, __ATOMIC_RELAXED) > 1 ? &kr_c_true : at);
}
#endif
";

/// In C, that the first byte of `head` is the lowest one.
const HEAD_ORDER: &str =
    "_Static_assert(__BYTE_ORDER__ == __ORDER_LITTLE_ENDIAN__, \"the first field is the first byte of head\");";

/// How C knows which case an enum has.
enum Tag {
    /// A field of this type.
    Field(&'static str),
    /// The largest case has a place with free values. The other cases stand in front of that place or behind it, and
    /// each has a free value there: the first case the first one, and so on.
    Inside {
        large: usize,
        cases: usize,
        /// The place, seen from the enum.
        place: Layout,
        /// How many bytes stand before the values of each case.
        skips: Vec<usize>,
    },
}

/// A value that no program ever makes.
#[derive(Clone, Copy)]
enum Free {
    /// Of a length or a capacity: that much less than the largest number.
    Size(u64),
    /// Of a pointer.
    Null,
    /// Of a `char`, or the tag of an enum with very many cases.
    Number(u64),
    /// Of the byte of a `bool` or a tag. C makes 0 or 1 from everything that is written as a `bool`.
    Byte(u64),
}

/// The type of the slots in `Deque`, see `bare_slots`.
const RING_SLOT: &str = "std/collections::RingSlot";

/// Emits a self-contained C11 translation unit from `module` (wrapping integer arithmetic).
pub fn emit_c(module: &IrModule, registry: &TypeRegistry) -> String {
    emit_c_with_overflow(module, registry, false)
}

/// Emits a self-contained C11 translation unit from `module`, optionally inserting runtime
/// overflow checks on integer `+`, `-`, `*`, and signed unary `-`.
pub fn emit_c_with_overflow(
    module: &IrModule,
    registry: &TypeRegistry,
    check_overflow: bool,
) -> String {
    emit_program(module, registry, check_overflow, false).0
}

/// The variable of the system that says which one runs if several examples are one program.
pub const WHICH_EXAMPLE: &str = "KRAKEN_EXAMPLE";

/// Emits a program in one file and says which functions it has. With `test_mode`, it runs the test with the number
/// in `argv[1]` instead of `fn main()`.
pub(crate) fn emit_program(
    module: &IrModule,
    registry: &TypeRegistry,
    check_overflow: bool,
    test_mode: bool,
) -> (String, Vec<Caller>) {
    let slots = OnceCell::new();
    let mut cg = CGenerator::new(module, registry, &slots, check_overflow, test_mode);
    cg.generate();
    (cg.out, cg.callers)
}

/// The lines for everything that the C code names, in the same order for every file.
pub(crate) fn declared_for(declared: &[Declared], c: &str) -> String {
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let named: HashSet<&str> = c.split(|c| !is_word(c)).filter(|word| word.starts_with("kr_")).collect();
    declared.iter().filter(|one| named.contains(&one.name[..])).map(|one| &one.line[..]).collect()
}

/// At the start of a program where a crash closes what its task owned. Without `-fexceptions`, a crash would close
/// nothing and say nothing about it, so such a build of the C code from `kraken emit-c` has to fail.
pub(crate) const CLEANS_UP: &str = "#define KR_CLEANS_UP 1
#if !defined(__EXCEPTIONS)
#error \"this program needs the flag -fexceptions, so that a panic in a task closes what the task owned\"
#endif
";

/// At the start of a program with `SHOW_HELPERS`.
pub(crate) const SHOWS: &str = "#define KR_SHOWS 1\n";

/// At the start of a program that collects output, see `runtime/writer_hooks.h`.
pub(crate) const USES_WRITERS: &str = "#define KR_WRITERS 1\n";

/// The line that declares something in C, and its name there.
pub(crate) struct Declared {
    pub name: String,
    pub line: String,
}

/// Sharded C11 translation units produced for parallel compilation.
pub(crate) struct ShardedC {
    pub shared_header: String,
    /// What declares each function, and the places of its checks. Each part only gets the ones it names, because with all
    /// of them in the header, one new function would be a change for every part.
    pub declared: Vec<Declared>,
    pub helpers_shard: String,
    pub std_main_shard: Option<String>,
    pub user_shards: Vec<String>,
    /// Where each check is in the source. It is on its own, because it changes with every new line.
    pub checks_shard: String,
    pub callers: Vec<Caller>,
    pub uses_tasks: bool,
    /// A crash ends only its task, and closes what the task owned.
    pub cleans_up: bool,
    pub uses_writers: bool,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub uses_net: bool,
    pub uses_sqlite: bool,
    pub uses_tls: bool,
    /// See `crashes::asks_system`.
    pub asks_system: bool,
    pub uses_compress: bool,
}

/// Emits a shared header (`kr_shared.h`), a globals/helpers shard, an optional stdlib/main shard,
/// and user-function shards for parallel compilation. With `cut_again`, long files of the program are cut once more.
pub(crate) fn emit_c_sharded(
    module: &IrModule,
    registry: &TypeRegistry,
    check_overflow: bool,
    test_mode: bool,
    cut_again: bool,
    runtime_header_prefix: &str,
    tasks_shard_preamble: &str,
) -> ShardedC {
    let slots = OnceCell::new();
    let mut cg = CGenerator::new(module, registry, &slots, check_overflow, test_mode);
    cg.sharded = true;
    cg.cut_again = cut_again;
    cg.generate_sharded(runtime_header_prefix, tasks_shard_preamble)
}

pub(crate) fn is_std_runtime_fn_name(name: &str) -> bool {
    let module = crate::names::module_of(name).strip_prefix("std/");
    matches!(
        module,
        Some(
            "os" | "clock"
                | "math"
                | "fs"
                | "exec"
                | "net"
                | "sqlite"
                | "sync"
                | "tls"
                | "compress"
                | "encoding"
                | "hash"
        )
    )
}

fn fnv1a_128_update(h: &mut u128, bytes: &[u8]) {
    const PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013B;
    for &b in bytes {
        *h ^= u128::from(b);
        *h = h.wrapping_mul(PRIME);
    }
}

pub(crate) fn clang_version_string() -> Result<&'static str, String> {
    static VERSION: OnceLock<Result<String, String>> = OnceLock::new();
    let res = VERSION.get_or_init(|| {
        let out = clang()
            .arg("--version")
            .output()
            .map_err(|err| clang::not_run("clang", &err))?;
        if !out.status.success() {
            let failed = || format!("`clang --version` failed:\n{}", String::from_utf8_lossy(&out.stderr));
            return Err(clang::stopped("clang", &out).unwrap_or_else(failed));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    });
    res.as_deref().map_err(Clone::clone)
}

/// Compiles bundled `sqlite3.c` once into a cached `.o` file keyed by source, flags,
/// `clang --version`, build mode, and extra compiler flags. Uses atomic rename so concurrent
/// builds never observe a partial object file.
pub(crate) fn cached_sqlite_object(
    release: bool,
    extra_flags: &[&str],
    needed: &Needed,
) -> Result<PathBuf, String> {
    static SQLITE_TMP_COUNT: AtomicUsize = AtomicUsize::new(0);
    let extra_flags = [if release { parallel_build::APART } else { &[] }, extra_flags].concat();
    let version = clang_version_string()?;
    let mut h: u128 = 0x6C62_272E_07BB_0142_62B8_2175_6295_C58D;
    fnv1a_128_update(&mut h, crate::runtime::sqlite::SOURCE);
    fnv1a_128_update(&mut h, &[0xFF]);
    for flag in crate::runtime::sqlite::FLAGS.iter().chain(&[OWN_COPY]) {
        fnv1a_128_update(&mut h, flag.as_bytes());
        fnv1a_128_update(&mut h, &[0]);
    }
    fnv1a_128_update(&mut h, &[0xFE]);
    fnv1a_128_update(&mut h, version.as_bytes());
    fnv1a_128_update(&mut h, &[u8::from(release)]);
    for flag in &extra_flags {
        fnv1a_128_update(&mut h, flag.as_bytes());
        fnv1a_128_update(&mut h, &[0]);
    }

    let name = format!("sqlite3-{h:032x}.o");
    if let Some(finished) = cache::finished(&name) {
        return Ok(finished);
    }
    let cache_dir = cache::folder()?;
    let obj_path = cache_dir.join(name);
    if cache::has(&obj_path) {
        return Ok(obj_path);
    }

    let pid = std::process::id();
    let seq = SQLITE_TMP_COUNT.fetch_add(1, Ordering::Relaxed);
    let src_path = cache_dir.join(format!("sqlite3_src_{pid}_{seq}.c"));
    let tmp_obj = cache_dir.join(format!("sqlite3_tmp_{pid}_{seq}.o"));

    fs::write(&src_path, crate::runtime::sqlite::SOURCE).map_err(|e| {
        needed.add_if_gone(&src_path);
        format!(
            "failed to write temporary SQLite source `{}`: {e}",
            src_path.display()
        )
    })?;

    let mut cmd = clang();
    cmd.args(crate::runtime::sqlite::FLAGS);
    if !release {
        cmd.arg("-g");
    }
    cmd.args(&extra_flags)
        .arg("-c")
        .arg(&src_path)
        .arg("-o")
        .arg(&tmp_obj);
    let done = clang::run(&mut cmd);
    needed.add_if_gone(&src_path);
    let _ = fs::remove_file(&src_path);
    let made = done.and_then(|()| make_own_copy(std::slice::from_ref(&tmp_obj)).inspect_err(|_| needed.add_if_gone(&tmp_obj)));
    if let Err(err) = made {
        let _ = fs::remove_file(&tmp_obj);
        return Err(format!("could not compile SQLite: {err}"));
    }

    if let Err(err) = fs::rename(&tmp_obj, &obj_path) {
        needed.add_if_gone(&tmp_obj);
        let _ = fs::remove_file(&tmp_obj);
        if !obj_path.is_file() {
            return Err(format!(
                "failed to cache SQLite object `{}`: {err}",
                obj_path.display()
            ));
        }
    }
    cache::wrote(&obj_path);
    Ok(obj_path)
}

/// The first flags for the C code of every program, also for its parts and the runtime.
pub(crate) fn c_flags(werror: bool) -> Vec<&'static str> {
    // `-ffp-contract=off`: by default, clang makes one instruction out of `a * b + c` on ARM and rounds only
    // once. That gives another number than on x86-64, and than in Rust.
    let mut flags = vec!["-std=c11", "-fwrapv", "-ffp-contract=off"];
    // See `KR_FLOAT_TO` in runtime.rs. On x86-64, a loop over a list would take up to three times as long with it.
    if cfg!(target_arch = "aarch64") {
        flags.extend(["-fno-strict-float-cast-overflow", "-DKR_CASTS_FIT"]);
    }
    flags.extend(["-Wall", "-Wextra"]);
    flags.extend_from_slice(if werror {
        &["-Werror"]
    } else {
        // With a pointer of the wrong type, the program reads the wrong memory. That is a mistake of this compiler,
        // so it stops the build. For clang, a missing `const` belongs to the same group, but it does no harm.
        &[
            "-Werror=incompatible-pointer-types",
            "-Wno-error=incompatible-pointer-types-discards-qualifiers",
            "-Werror=int-conversion",
            // Each part of a program only declares the functions it names. If one was missing, a clang before version 16
            // would only warn and take 32 bits of the result.
            "-Werror=implicit-function-declaration",
        ]
    });
    flags
}

/// Compiles generated C11 source into a native executable using `clang`. With `known`, a crash of the program can say
/// which functions led to it.
pub fn compile_c(
    c_source: &str,
    out_bin: &Path,
    release: bool,
    werror: bool,
    c_parts: &CParts,
    cpu: &Cpu,
    known: Option<Known>,
) -> Result<(), String> {
    let mode = Mode { release, werror, cpu };
    let once = |needed: &Needed| compile_c_once(c_source, out_bin, mode, c_parts, known, needed);
    let has_library = ["SQLITE", "TLS", "COMPRESS"].iter().any(|name| c_source.contains(&format!("#define KR_STD_{name}\n")));
    let needs_cache = has_library || !c_parts.is_empty();
    if !needs_cache && known.is_none() {
        return once(&Needed::default());
    }
    let root = match cache::folder() {
        // Then only the list of a crash is missing.
        Err(_) if !needs_cache => return once(&Needed::default()),
        root => root?,
    };
    // Somebody who only builds small programs from now on still has the files of a large one.
    let _tidying = cache::tidy(&root);
    cache::again_if_gone(&root, once)
}

fn compile_c_once(
    c_source: &str,
    out_bin: &Path,
    Mode { release, werror, cpu }: Mode,
    c_parts: &CParts,
    known: Option<Known>,
    needed: &Needed,
) -> Result<(), String> {
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    let uses_sqlite = c_source.contains("#define KR_STD_SQLITE\n");
    let sqlite_obj = if uses_sqlite {
        Some(cached_sqlite_object(release, &[], needed)?)
    } else {
        None
    };
    let tls_library = if parallel_build::uses_tls(c_source) {
        Some(parallel_build::cached_tls_library(&cache::folder()?, needed)?)
    } else {
        None
    };
    let compress_obj = if parallel_build::uses_compress(c_source) {
        Some(parallel_build::cached_compress_object(&cache::folder()?, needed)?)
    } else {
        None
    };
    [&sqlite_obj, &tls_library, &compress_obj].into_iter().flatten().for_each(|path| needed.add(path));

    let pid = std::process::id();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    // Two threads can read the same time, so the count keeps their files apart.
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let folder = std::env::temp_dir().join(format!("kraken_gen_{pid}_{nanos}_{count}"));
    let failed = |path: &Path, e| format!("failed to write temporary C file `{}`: {e}", path.display());
    fs::create_dir(&folder).map_err(|e| failed(&folder, e))?;
    let folder = Cleanup(folder);
    // On Linux, the name of the C file is in the program. It is always the same, so the same code gives the same program.
    let c_path = folder.0.join("program.c");
    fs::write(&c_path, c_source).map_err(|e| failed(&c_path, e))?;

    let mut cmd = clang();
    cmd.args(c_flags(werror));
    if release {
        cmd.args(parallel_build::FAST);
        cmd.args(cpu.flags());
    } else {
        cmd.arg("-O0").arg(parallel_build::DEBUG);
    }
    if c_source.contains(CLEANS_UP) {
        cmd.args(parallel_build::CLEANS_UP_FLAGS);
    }
    // Without this, a function with large arrays can move past the end of its
    // thread's stack without touching the guard there, and then change another
    // thread's data. On macOS clang always checks.
    #[cfg(target_os = "linux")]
    cmd.arg("-fstack-clash-protection");
    let pieces;
    let mut table = None;
    // Without a cache folder, the program still works.
    let mut no_list = None;
    let cleans_up = c_source.contains(CLEANS_UP);
    let make_object = |root: PathBuf| parallel_build::cached_calls_object(&root, cleans_up, needed);
    let calls_object = match known.map(|_| cache::folder().and_then(make_object)) {
        // Somebody has just emptied the folder, so the next run can make it.
        Some(Err(problem)) if needed.is_one_gone() => return Err(problem),
        Some(Err(problem)) => {
            no_list = Some(problem);
            None
        }
        made => made.and_then(Result::ok),
    };
    if let (Some(known), Some(calls_object)) = (known, &calls_object) {
        // What the table needs is only in the object file.
        let object = folder.0.join("program.o");
        if release {
            cmd.args(calls::DESCRIBE);
        }
        clang::run(cmd.args([parallel_build::SHOWS_CALLS, "-c"]).arg(&c_path).arg("-o").arg(&object))?;
        // With `-O3`, the linker on macOS would put equal functions together, and the list could show the name of the
        // wrong one.
        cmd = clang();
        pieces = Pieces::read(&object, c_source);
        if let Some(pieces) = &pieces {
            let file = folder.0.join("calls");
            let linked = Table::new(std::slice::from_ref(pieces), known).link(&file, &mut cmd);
            table = linked.map_err(|problem| no_list = Some(problem)).ok();
        } else {
            no_list = Some(calls::NOT_READ.to_string());
        }
        cmd.arg(&object).arg(calls_object);
    } else {
        cmd.arg(&c_path);
    }
    if release {
        cmd.args(parallel_build::release_link_flags(c_parts));
    }
    cmd.arg("-o").arg(out_bin);
    if let Some(obj) = &sqlite_obj {
        cmd.arg(obj);
    }
    cmd.args(&compress_obj);
    if let Some(tls) = &tls_library {
        cmd.arg(tls).args(awslc::LINK);
        if c_source.contains(awslc::ASKS_SYSTEM) {
            cmd.args(awslc::LINK_SYSTEM);
        }
    }
    c_parts.link(&mut cmd);
    cmd.arg("-lm");
    #[cfg(target_os = "linux")]
    if c_source.contains(CLEANS_UP) {
        cmd.arg(parallel_build::CLEANS_UP_LINK);
    }
    #[cfg(target_os = "linux")]
    if uses_sqlite
        || c_source.contains("#define KR_STD_NET\n")
        || c_source.contains("#define KR_STD_SYNC\n")
    {
        cmd.arg("-lpthread");
        if uses_sqlite {
            cmd.arg("-ldl");
        }
    }

    clang::run(&mut cmd)?;
    if table.is_some_and(|table| table.finish(out_bin).is_none()) {
        no_list = Some(calls::NOT_FINISHED.to_string());
    }
    if let Some(why) = no_list {
        calls::say_no_list(&why);
    }
    // clang does this itself if it makes the program from the C code in one step.
    if cfg!(target_os = "macos") && !release && calls_object.is_some() {
        parallel_build::keep_debug_info(out_bin)?;
    }
    Ok(())
}

// =============================================================================
// C11 Generator
// =============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum ValueDefKey {
    Struct(String),
    Enum(String),
    Array(Type, usize),
    Optional(Type),
    Fallible(Type, Type),
    MapEntry(Type, Type),
}

/// Whether clang gets the hint that the code of `f` belongs into its callers. Without it, a closure that is called at several
/// places often stays a call, and what it changes outside then has to be in memory each time. rustc gives every closure this
/// hint. Here a long one doesn't get it: it would be there once for each call, and the call is only a small part of its time.
fn is_short_closure(f: &IrFunction) -> bool {
    f.closure.is_some() && f.blocks.iter().map(|block| block.insts.len()).sum::<usize>() <= 100
}

/// The locals that say where a loop over a map is. `next_key` also has a `MapNext`, but its position is a number that
/// the program keeps.
fn map_loops(f: &IrFunction) -> HashSet<LocalId> {
    let insts = || f.blocks.iter().flat_map(|bb| &bb.insts);
    let mut loops: HashSet<LocalId> =
        insts().filter_map(|inst| if let IrInst::MapNext { pos, .. } = inst { Some(*pos) } else { None }).collect();
    for inst in insts() {
        if let IrInst::StorePlace { val, .. } = inst {
            loops.remove(val);
        }
    }
    loops
}

/// For `m[key] += 1`, and everything else that changes a value in place.
const NO_KEY: &str = "map key not found (`get_or_insert(key, value)` adds a missing one)";

/// The names in C for one kind of map.
struct MapNames {
    map: String,
    entry: String,
    prefix: String,
    key: String,
    val: String,
    /// What a search takes.
    lookup: String,
}

#[derive(Default)]
struct SccEmitted {
    drop_emitted: HashSet<Type>,
    clone_emitted: HashSet<Type>,
    eq_emitted: HashSet<Type>,
}

/// With more than this to close in one function, there is one guard for all, see `guards_of`.
const MANY_TO_CLOSE: usize = 16;

/// How many levels of a value that contains itself are dropped by calls in calls. What is deeper takes a loop. Each part that reaches the
/// last of these levels starts that loop once more, which takes longer than either way alone. So few parts should get there: with 24
/// levels, an enum with 24 took 40 % longer. If each level only had two parts, 64 levels would be more than any memory holds. On ARM, a
/// level takes about 100 bytes of the C stack.
const NEAR: usize = 64;

/// A value that contains itself is freed at once if it holds no other of its kind. It looks at up to so many places for that.
const LEAF_PARTS: usize = 8;

/// How many parts the loop for the deeper levels can remember without memory of its own.
const ON_STACK: usize = 16;

/// Each part that can be moved away on its own counts, because clang writes out the closing of each one.
fn many_to_close(guards: &[Guard]) -> bool {
    guards.iter().map(|guard| guard.parts.as_ref().map_or(1, Vec::len)).sum::<usize>() > MANY_TO_CLOSE
}

/// What a function that starts a task needs if the task can't start, see `CGenerator::unstarted`.
#[derive(Default)]
struct Unstarted {
    closes: String, // a function
    before: String,
    after: &'static str,
}

/// What the guards of a function need in C.
#[derive(Default)]
struct Guards {
    /// Their types and functions, which go before the function.
    before: String,
    /// The guards themselves, which go after its locals.
    inside: String,
    /// The locals that are in the struct `kr_own`. Their names stand for its fields.
    in_struct: BTreeSet<LocalId>,
}

impl Guards {
    /// After a function, its locals have no other meaning.
    fn after(&self) -> String {
        self.in_struct.iter().map(|id| format!("#undef v{id}\n")).collect()
    }
}

#[derive(Debug, Clone)]
struct HoistedBuf {
    root_local: LocalId,
    ptr_name: String,
    len_name: String,
    elem_ty: Type,
    is_ref: bool,
    is_mut: bool,
    is_str: bool,
}

#[derive(Debug, Clone)]
struct StructRefPromo {
    elem_ref: LocalId,
    elem_ty: Type,
    elem_var: String,
    ptr_name: String,
    idx_local: LocalId,
}

#[derive(Debug, Clone)]
struct ScalarBufPromo {
    buf_keys: Vec<LocalId>,
    elem_ty: Type,
    scalar_var: String,
    ptr_name: String,
    idx_local: LocalId,
}

#[derive(Debug, Clone)]
struct LoopPromoPlan {
    body_blocks: Vec<BlockId>,
    body_entry: BlockId,
    step_bb: BlockId,
    idx_aliases: HashSet<LocalId>,
    struct_ref: Option<StructRefPromo>,
    scalar_bufs: Vec<ScalarBufPromo>,
}

struct LoopOutlinePlan {
    helper_name: String,
    exit_bb: BlockId,
    entry_bb: BlockId,
    fn_hoists_used: Vec<HoistEntry>,
    live_ins: Vec<LocalId>,
    live_outs: Vec<LocalId>,
    local_vars: Vec<LocalId>,
    internal_targeted_bbs: HashSet<BlockId>,
    exit_targeted: bool,
    promo: Option<LoopPromoPlan>,
}

/// What the code generator knows about the function that is being written. It is made new for each function, so that
/// nothing of the one before can stay.
#[derive(Default)]
struct OfFunction<'a> {
    /// The variables of the function that is being written.
    locals: &'a [IrLocal],
    /// Per-function / per-loop hoisted `restrict` data-pointer and length bindings.
    hoisted_bufs: HashMap<LocalId, HoistedBuf>,
    /// Hoisted parameter alias locals whose copy-init instructions are skipped inside `__noalias`.
    skipped_alias_defs: HashSet<LocalId>,
    /// The locals that say where a loop over a map is.
    map_loops: HashSet<LocalId>,
    /// How many tables it has so far. They are counted for each function, so its code doesn't depend on those before it.
    tables: usize,
    kept_branches: HashSet<BlockId>,
    /// The blocks of memory that the function uses twice.
    kept: Kept,
    /// The locals of the function that start without a value in C.
    empty_at_first: HashSet<LocalId>,
    /// The guarded locals that are always written before they are read, in a function with many of them.
    written_first: HashSet<LocalId>,
    /// Whether the function that is being written has a struct `kr_own`.
    has_struct: bool,
    /// The calls whose result a function gives back as it is, see `handed_on_at`.
    handed_on: HashSet<(BlockId, usize)>,
    /// The calls that must not become a jump, if others in this function can, see `is_part_of_param`.
    comes_back: HashSet<(BlockId, usize)>,
    /// The locals of this function that are declared where they get their value.
    declared_later: HashSet<LocalId>,
    /// The arguments that a function of the program gets itself, and not a copy, see `joined`.
    given_for_good: HashSet<(BlockId, usize, LocalId)>,
    /// The locals of this function that are only a name for a part of another one, see `joined::stays_inside`.
    inside: BTreeMap<LocalId, LocalId>,
    /// The locals of this function that hold a struct of C which is copied in pieces.
    on_the_way: HashSet<LocalId>,
    /// The arguments in this function that C can get itself, see `structs_given_away`.
    given_away: HashSet<(BlockId, usize, LocalId)>,
    /// Where a block of C starts and which instruction is its last one, see `blocks_for_results`.
    result_blocks: HashMap<(BlockId, usize), usize>,
    /// The large structs of this function that go to C on x86-64 or come from there, see `structs_by_value`.
    by_value: HashSet<LocalId>,
    /// The instruction that is written out now.
    here: (BlockId, usize),
    /// When emitting an outlined `kr_loop_` helper, jumps to this block redirect to `_kr_loop_exit`.
    active_exit_bb: Option<BlockId>,
    /// Active struct-element register promotion for the block currently being emitted.
    active_struct_promo: Option<StructRefPromo>,
    /// Active scalar-buffer element register promotions (`buf_local -> scalar_var`).
    active_scalar_promos: HashMap<LocalId, String>,
    /// Induction variable locals/aliases matching `active_scalar_promos`.
    active_scalar_promo_idxs: HashSet<LocalId>,
    /// Per-block folded single-use pure scalar C expressions.
    folded_exprs: HashMap<LocalId, String>,
    /// Function-wide folded immutable scalar `Const` expressions.
    fn_const_exprs: HashMap<LocalId, String>,
    /// Function-wide immutable integer constants for safe constant-divisor `div`/`rem`.
    fn_const_ints: HashMap<LocalId, (u128, bool, IntType)>,
    /// Per-function pure drop-flag elision decisions (`(block_id, inst_idx) -> DropAction`).
    active_drop_actions: HashMap<(BlockId, usize), DropAction>,
    /// Per-function locals whose address is taken (never tracked in `const_ints`).
    addr_taken: HashSet<LocalId>,
    /// Per-block known compile-time integer constants for safe constant-divisor `div`/`rem`.
    const_ints: HashMap<LocalId, (u128, bool, IntType)>,
}

/// A check that can stop the program, for the table with the places of all checks.
#[derive(Clone, Copy)]
struct Check {
    /// Which one it is in its function.
    number: usize,
    /// Which of its numbers can be negative, as `below` in `KrAt`.
    below: u8,
    /// It is a part with `..=`.
    with_last: bool,
}

struct CGenerator<'a> {
    module: &'a IrModule,
    registry: &'a TypeRegistry,
    /// The checks in the function that is being written, and what that function is called in C.
    checks: RefCell<HashMap<Span, Check>>,
    checks_of: String,
    /// The checks of the functions that are done.
    all_checks: Vec<(String, Vec<(Span, Check)>)>,
    /// The calls in the function that is being written, and the functions that are done, with theirs.
    calls: RefCell<Vec<Span>>,
    callers: Vec<Caller>,
    /// The functions in the C code that belongs to no function of the program.
    used: HashSet<String>,
    structs_by_name: HashMap<String, &'a IrStruct>,
    enums_by_name: HashMap<String, &'a IrEnum>,
    /// If the C code goes into several files, the functions that only one of them uses.
    in_one_file: HashSet<String>,
    /// See `crashes::has_tls`.
    has_tls: bool,
    /// See `crashes::asks_system`.
    asks_system: bool,
    /// The structs of C that are a part of a union.
    in_unions: HashSet<String>,
    /// The functions that C calls and that can wait, in a program with tasks. True for one that C keeps.
    waits_in_c: HashMap<&'a str, bool>,
    /// The functions that C calls with a closure that it could call again before the closure is done.
    called_again_by_c: HashSet<&'a str>,
    /// The functions that C calls with a closure that C can free while it runs.
    freed_while_it_runs: HashSet<&'a str>,
    /// The functions that can have a `&` to a value of C. `None` if these can be all.
    gets_from_c: Option<HashSet<String>>,
    /// The structs and enums that `layout_of` knows already.
    layouts: RefCell<HashMap<Type, Layout>>,
    /// The answers of `holds_only_numbers` and of `has_gaps`.
    only_numbers: RefCell<HashMap<Type, bool>>,
    /// Whether an enum that contains itself has anything else to free. Without it, enums in enums take twice as long for each
    /// level. See `scc_parts`.
    has_others: RefCell<HashMap<Type, bool>>,
    gaps: RefCell<HashMap<Type, bool>>,
    tags: RefCell<HashMap<String, Rc<Tag>>>,
    check_overflow: bool,
    test_mode: bool,
    sharded: bool,
    /// Long C files are cut once more, which only pays in a build with `--release`.
    cut_again: bool,
    out: String,

    /// What belongs to the function that is being written.
    func: OfFunction<'a>,
    /// The structs of C that are copied in pieces on their way from one call to the next, see `emit_copies`.
    in_pieces: HashSet<&'a str>,
    /// Set if the program can start tasks, so that a crash closes what its task owns.
    crashes: Option<Crashes<'a>>,
    /// For each function of the program that shows a value: whether it does nothing else, see `crashes::only_shows`.
    only_show: RefCell<HashMap<String, bool>>,
    reaches_c: ReachesC<'a>,
    /// Monotonic counters for unique `static const` literal storage arrays/structs.
    list_const_counter: usize,
    array_const_counter: usize,

    /// Monomorphized container & composite types discovered across the module (in stable order).
    lists: Vec<Type>,
    list_set: HashSet<Type>,
    arrays: Vec<(Type, usize)>,
    fn_types: Vec<Type>,
    array_set: HashSet<(Type, usize)>,
    maps: Vec<(Type, Type)>,
    /// The ones that the program calls `get_or_insert` of.
    maps_with_get_or_insert: Vec<(Type, Type)>,
    /// The keys and parts of keys that already have their functions, see `made_keys.rs`.
    same_keys: HashSet<Type>,
    hashed_keys: HashSet<Type>,
    has_word_keys: bool,
    /// The types whose `key` gives something that has to be closed, with the function for that.
    ended_keys: HashSet<Type>,
    /// Whether there is a function already that frees the new table of a map after a crash.
    has_new_tables: bool,
    number_ops: Vec<NumberOp>,
    map_set: HashSet<(Type, Type)>,
    optionals: Vec<Type>,
    opt_set: HashSet<Type>,
    fallibles: Vec<(Type, Type)>,
    fallible_set: HashSet<(Type, Type)>,
    all_value_types: Vec<Type>,
    /// The types that have a function to show their values.
    shown_types: Vec<Type>,
    all_value_set: HashSet<Type>,
}

impl Layout {
    fn full(size: usize, align: usize) -> Layout {
        Layout { size, align, free: 0, at: String::new(), offset: 0, next: Free::Null }
    }

    /// The same place, seen from a value that has this one at `at`, behind `before` bytes.
    fn inside(mut self, at: &str, before: usize) -> Layout {
        self.at.insert_str(0, at);
        self.offset += before;
        self
    }

    /// After the next `count` free values are in use.
    fn without(mut self, count: usize) -> Layout {
        self.free = self.free.saturating_sub(count as u64);
        self.next = self.next.after(count);
        self
    }

    /// C code that is true if the free value `free` stands at this place in `value`.
    fn has(&self, value: &str, free: Free) -> String {
        match free {
            Free::Byte(byte) => format!("(*(const uint8_t*)&{value}{} == {byte}u)", self.at),
            _ => format!("({value}{} == {})", self.at, free.in_c()),
        }
    }

    /// C code that says which free value stands there, counted from the next one. Any other value is a larger number.
    fn number_of(&self, value: &str) -> String {
        match self.next {
            Free::Byte(first) => format!("((uint32_t)*(const uint8_t*)&{value}{} - {first}u)", self.at),
            Free::Number(first) => format!("((uint32_t){value}{} - {first}u)", self.at),
            first => format!("({} - {value}{})", first.in_c(), self.at),
        }
    }

    /// The statement that puts it there.
    fn put(&self, value: &str, free: Free) -> String {
        match free {
            Free::Byte(byte) => format!("*(uint8_t*)&{value}{} = {byte}u;", self.at),
            _ => format!("{value}{} = {};", self.at, free.in_c()),
        }
    }
}

impl Free {
    fn after(self, count: usize) -> Free {
        let count = count as u64;
        match self {
            Free::Size(less) => Free::Size(less + count),
            Free::Null => Free::Null,
            Free::Number(number) => Free::Number(number + count),
            Free::Byte(byte) => Free::Byte(byte + count),
        }
    }

    fn width(self) -> usize {
        match self {
            Free::Size(_) | Free::Null => 8,
            Free::Number(_) => 4,
            Free::Byte(_) => 1,
        }
    }

    fn in_c(self) -> String {
        match self {
            Free::Size(0) => "SIZE_MAX".to_string(),
            Free::Size(less) => format!("SIZE_MAX - {less}u"),
            Free::Null => "NULL".to_string(),
            Free::Number(number) | Free::Byte(number) => format!("{number}u"),
        }
    }
}

impl<'a> CGenerator<'a> {
    fn new(
        module: &'a IrModule,
        registry: &'a TypeRegistry,
        slots: &'a OnceCell<Vec<IrStruct>>,
        check_overflow: bool,
        test_mode: bool,
    ) -> Self {
        let mut structs_by_name = HashMap::new();
        for s in &module.structs {
            structs_by_name.insert(s.name.clone(), s);
        }
        let mut enums_by_name = HashMap::new();
        for e in &module.enums {
            enums_by_name.insert(e.name.clone(), e);
        }
        let tls = crashes::tls_that_runs(module, registry);
        let has_tls = crashes::has_tls(module, registry, &tls);
        let starts_tasks = crashes::starts_tasks(module, registry, has_tls);
        let waits_in_c = match starts_tasks {
            true => crashes::called_by_c_that_wait(module, registry),
            false => HashMap::new(),
        };
        let mut cg = Self {
            module,
            registry,
            checks: RefCell::default(),
            checks_of: String::new(),
            all_checks: Vec::new(),
            calls: RefCell::default(),
            callers: Vec::new(),
            used: HashSet::new(),
            structs_by_name,
            enums_by_name,
            in_one_file: HashSet::new(),
            has_tls,
            asks_system: crashes::asks_system(&tls),
            in_unions: registry.structs_in_unions(),
            called_again_by_c: crashes::called_again_by_c(module, registry, &waits_in_c),
            freed_while_it_runs: crashes::freed_while_it_runs(module, registry),
            gets_from_c: crashes::gets_from_c(module, registry),
            waits_in_c,
            layouts: RefCell::default(),
            only_numbers: RefCell::default(),
            has_others: RefCell::default(),
            gaps: RefCell::default(),
            tags: RefCell::default(),
            check_overflow,
            test_mode,
            sharded: false,
            cut_again: false,
            out: String::with_capacity(16 * 1024),
            func: OfFunction::default(),
            in_pieces: HashSet::new(),
            crashes: starts_tasks.then(|| Crashes::new(module, registry, check_overflow)),
            only_show: RefCell::default(),
            reaches_c: ReachesC::new(module, registry),
            list_const_counter: 0,
            array_const_counter: 0,
            lists: Vec::new(),
            list_set: HashSet::new(),
            arrays: Vec::new(),
            fn_types: Vec::new(),
            array_set: HashSet::new(),
            maps: Vec::new(),
            maps_with_get_or_insert: Vec::new(),
            same_keys: HashSet::new(),
            hashed_keys: HashSet::new(),
            has_word_keys: false,
            ended_keys: HashSet::new(),
            has_new_tables: false,
            number_ops: Vec::new(),
            map_set: HashSet::new(),
            optionals: Vec::new(),
            opt_set: HashSet::new(),
            fallibles: Vec::new(),
            fallible_set: HashSet::new(),
            all_value_types: Vec::new(),
            shown_types: Vec::new(),
            all_value_set: HashSet::new(),
        };
        for s in slots.get_or_init(|| cg.bare_slots()) {
            cg.structs_by_name.insert(s.name.clone(), s);
        }
        cg.layouts.take();
        cg
    }

    fn all_functions(&self) -> impl Iterator<Item = &'a IrFunction> + use<'a> {
        self.module
            .functions
            .iter()
            .chain(self.module.tests.iter().map(|t| &t.func))
    }

    fn uses_std_module(&self, prefix: &str) -> bool {
        self.module
            .functions
            .iter()
            .any(|f| f.name.starts_with(prefix))
    }

    fn uses_std_os(&self) -> bool {
        self.uses_std_module("std/os::")
    }

    /// Whether the program collects output, see `runtime/writer.h`.
    fn uses_writers(&self) -> bool {
        self.uses_std_module("std/os::Writer.")
    }

    fn uses_std_clock(&self) -> bool {
        self.uses_std_module("std/clock::") || self.uses_std_module("std/uuid::next_time")
    }

    fn uses_std_fs(&self) -> bool {
        self.uses_std_module("std/fs::")
    }

    fn uses_std_exec(&self) -> bool {
        self.uses_std_module("std/exec::")
    }

    fn emit_net_runtime(&mut self) {
        // A function of the library is only in the program if something calls it.
        if self.module.functions.iter().any(|f| f.name == "std/net::stopping_ms") {
            self.out.push_str("#define KR_STOP_TIME 1\n");
        }
        self.out.push_str(KRAKEN_NET_H);
    }

    fn uses_std_net(&self) -> bool {
        self.uses_std_module("std/net::")
    }

    fn uses_std_sqlite(&self) -> bool {
        self.uses_std_module("std/sqlite::")
    }

    fn uses_std_compress(&self) -> bool {
        self.uses_std_module("std/compress::")
    }

    /// `std/encoding` and `std/hash` share one part of the runtime.
    fn uses_std_bytes(&self) -> bool {
        self.uses_std_module("std/encoding::") || self.uses_std_module("std/hash::")
    }

    /// A function of the library is only in the program if something calls it.
    fn uses_std_crypto(&self) -> bool {
        self.module.functions.iter().any(|f| [CHACHA20_FIRST, CHACHA20_MANY, POLY1305_MANY, ARGON2_BLOCKS, SHA512_FAST].contains(&f.name.as_str()))
    }

    fn uses_std_sync(&self) -> bool {
        self.uses_std_module("std/sync::") || self.module.functions.iter().any(IrFunction::starts_task)
    }

    /// What the runtime has to know before all of its parts, if a task can wait in a function that C calls.
    fn emit_called_by_c(&mut self) {
        if self.waits_in_c.is_empty() {
            return;
        }
        self.out.push_str(CALLED_BY_C);
    }

    /// Whether the program calls `is_letter()` for a `char`. Only then it gets the table of all letters.
    fn asks_for_letters(&self) -> bool {
        let is_question = |i: &IrInst| matches!(i, IrInst::Is { pred: Pred::Char(LetterOp::Letter), .. });
        self.all_functions().flat_map(|f| &f.blocks).flat_map(|b| &b.insts).any(is_question)
    }

    /// The part of the runtime for `std/random`, if the program has this module. `before` is what C has to know before it.
    fn emit_random_runtime(&mut self, before: &str, has_tasks: bool) {
        if !self.module.functions.iter().any(|f| f.name == RANDOM_STEP) {
            return;
        }
        self.out.push_str(before);
        if has_tasks {
            self.out.push_str("#define KR_RANDOM_TASKS 1\n");
        }
        self.out.push_str(KRAKEN_RANDOM_H);
    }

    /// The part of the runtime for closures that are kept, if the program has any.
    fn emit_kept_runtime(&mut self, has_tasks: bool) {
        if self.registry.counted.is_empty() {
            return;
        }
        // C can call what it keeps from any thread.
        let is_value = |(_, _, ty): &(LocalId, String, Type)| self.is_counted(ty);
        let is_in_c = self.module.functions.iter().any(|f| f.is_kept_by_c() && f.params.iter().any(is_value));
        if has_tasks || is_in_c {
            self.out.push_str("#define KR_CLOSURE_TASKS 1\n");
        }
        self.out.push_str(KRAKEN_CLOSURES_H);
    }

    /// True for a value of a type that can be a closure with variables of its own.
    fn is_counted(&self, ty: &Type) -> bool {
        matches!(ty, Type::Fn(f) if self.registry.is_counted(f))
    }

    /// The C type of a closure of the function type `ty`, which starts with its code.
    fn closure_type(&self, ty: &Type) -> String {
        let Type::Fn(f) = ty else { panic!("compiler bug: `{ty}` is no function") };
        self.c_type(&Type::Fn(Box::new(FnType { is_closure: true, ..(**f).clone() })))
    }

    /// C code that calls the function value `f` of the type `ty`. If the type can be a closure with variables of its own,
    /// that is found out first. The result goes to `to`, which is `v5 = ` or nothing.
    fn call_of_value(&self, ty: &Type, f: &str, args: &[String], to: &str) -> String {
        let plain = format!("{to}{f}({});", args.join(", "));
        if !self.is_counted(ty) {
            return plain;
        }
        let code = self.closure_type(ty);
        let args: String = args.iter().map(|arg| format!(", {arg}")).collect();
        format!(
            "if (kr_is_closure((uintptr_t){f})) {{\n\
             \x20       {code} const* closure = ({code} const*)kr_closure_of((uintptr_t){f});\n\
             \x20       {to}closure->code(closure{args});\n\
             \x20   }} else {plain}"
        )
    }

    /// C code for a block that owns the function value `f` of the type `ty`: it is closed at the end, also after a crash.
    fn own_value(&self, ty: &Type, f: &str) -> String {
        if self.is_counted(ty) { format!("    KR_OWN_CLOSURE({f});\n") } else { String::new() }
    }

    /// Writes the struct with the variables of each closure that is kept, and the function that closes them.
    fn emit_kept_closures(&mut self, with_bodies: bool) {
        for f in self.all_functions() {
            let Some(closure) = f.closure.as_ref().filter(|closure| closure.owns) else { continue };
            let name = c_fn_name(&f.name);
            if !with_bodies {
                let of_field = |id: &LocalId| format!(" {} c{id};", self.c_type(&f.locals[*id].ty));
                let fields: String = closure.captured.iter().map(of_field).collect();
                let head = self.closure_type(&Type::Fn(Box::new(closure.ty.clone())));
                writeln!(self.out, "typedef struct {{ {head} head;{fields} }} KrOutside_{name};").unwrap();
                writeln!(self.out, "{}void kr_close_{name}(KrClosureBlock* kept);", self.decl_linkage()).unwrap();
                continue;
            }
            writeln!(self.out, "{}void kr_close_{name}(KrClosureBlock* kept) {{", self.linkage()).unwrap();
            let drops: Vec<String> = closure
                .captured
                .iter()
                .filter_map(|id| self.emit_drop_call(&f.locals[*id].ty, &format!("&closure->c{id}")))
                .collect();
            if !drops.is_empty() {
                writeln!(self.out, "    KrOutside_{name}* closure = (KrOutside_{name}*)(kept + 1);").unwrap();
            }
            for drop in drops {
                writeln!(self.out, "    {drop};").unwrap();
            }
            writeln!(self.out, "    kr_free(kept, sizeof(KrClosureBlock) + sizeof(KrOutside_{name}));\n}}").unwrap();
        }
    }

    /// True if a copy of a value is only its bits, without a helper.
    fn is_bits(&self, ty: &Type) -> bool {
        is_scalar_copy(ty) && !self.is_counted(ty)
    }

    fn linkage(&self) -> &'static str {
        if self.sharded {
            ""
        } else {
            "KR_UNUSED static "
        }
    }

    fn decl_linkage(&self) -> &'static str {
        if self.sharded {
            "extern "
        } else {
            "KR_UNUSED static "
        }
    }

    /// The same for `f`. One that is only used in its own file is dropped if the C compiler merges all calls of it.
    fn linkage_of<'l>(&self, f: &IrFunction, other: &'l str) -> &'l str {
        if self.in_one_file.contains(&f.name) { "KR_UNUSED static " } else { other }
    }

    /// The functions that only the functions in the same group use. See `IrFunction::with_next`.
    fn used_in_one_file(&self) -> HashSet<String> {
        let mut group_of = HashMap::new();
        let mut group = 0;
        for f in self.all_functions() {
            // A function that only C code can write goes into the file with the runtime.
            group_of.insert(&f.name[..], if f.starts_task() { usize::MAX } else { group });
            group += usize::from(!f.with_next);
        }
        let mut own: HashSet<String> = self.all_functions().filter(|f| f.with_next).map(|f| f.name.clone()).collect();
        if own.is_empty() {
            return own;
        }
        for f in self.all_functions() {
            for name in crate::closure_versions::names_in(f) {
                if group_of.get(name) != group_of.get(&f.name[..]) {
                    own.remove(name);
                }
            }
        }
        own
    }

    fn generate_sharded(
        &mut self,
        runtime_header_prefix: &str,
        tasks_shard_preamble: &str,
    ) -> ShardedC {
        self.collect_types();
        self.shown_types = self.find_shown_types();
        self.in_one_file = self.used_in_one_file();

        let uses_os = self.uses_std_os();
        let uses_clock_mod = self.uses_std_clock();
        let uses_fs = self.uses_std_fs();
        let uses_exec = self.uses_std_exec();
        let uses_tls = self.has_tls;
        let uses_net = uses_tls || self.uses_std_net();
        let uses_sqlite = self.uses_std_sqlite();
        let uses_compress = self.uses_std_compress();
        let uses_bytes = self.uses_std_bytes();
        let uses_crypto = self.uses_std_crypto();
        let uses_sync_mod = self.uses_std_sync();
        let uses_sys = uses_os || uses_fs || uses_exec || uses_net || uses_sqlite || uses_compress;
        let uses_clock = uses_clock_mod || uses_exec || uses_net || uses_sqlite || uses_sync_mod;
        let uses_sync = uses_net || uses_sync_mod;
        let needs_std_shard = uses_sys || uses_clock || uses_sync || uses_bytes || uses_crypto;

        // 1. Shared header (`kr_shared.h`)
        self.out.push_str("#ifndef KR_SHARED_H\n#define KR_SHARED_H\n");
        if self.uses_writers() {
            self.out.push_str(USES_WRITERS);
        }
        if self.crashes.is_some() {
            self.out.push_str(CLEANS_UP);
            self.emit_called_by_c();
        }
        self.out.push_str(runtime_header_prefix);
        self.out.push_str(KRAKEN_WIDE_H);
        if self.check_overflow {
            self.out.push_str(CHECKED_INT_HELPERS);
        }
        self.emit_kept_runtime(uses_sync);
        self.emit_random_runtime("#define KR_RANDOM_PARTS 1\n", uses_sync);
        if self.asks_for_letters() {
            self.out.push_str("#define KR_LETTERS_PARTS 1\n");
            self.out.push_str(KRAKEN_LETTERS_H);
        }
        self.out.push_str("\n/* Generated Types */\n");
        self.emit_forward_typedefs();
        self.emit_container_headers();
        self.emit_value_type_defs_topo();
        self.emit_kept_closures(false);
        self.emit_const_extern_decls();
        self.emit_helper_decls();
        self.used.extend(functions_in(&self.out));
        self.emit_c_fn_decls();
        let after = self.out.len();
        self.emit_sharded_inline_container_helpers();
        self.used.extend(functions_in(&self.out[after..]));
        let declared = self.fn_decls();
        // Some of these helpers call functions of the program, such as a type's own `==`.
        let here = declared_for(&declared, &self.out[after..]);
        self.out.insert_str(after, &here);
        self.out.push_str("#endif /* KR_SHARED_H */\n");
        let shared_header = std::mem::take(&mut self.out);

        // 2. Optional stdlib runtime wrappers + main shard
        let all_fns: Vec<&IrFunction> = self.all_functions().collect();
        let mut user_fns: Vec<&IrFunction> = Vec::with_capacity(all_fns.len());
        let std_main_shard = if needs_std_shard {
            if uses_sync {
                self.out.push_str("#define KR_TASKS 1\n");
            }
            self.out.push_str("#include \"kr_shared.h\"\n");
            if uses_sync {
                self.out.push_str(tasks_shard_preamble);
            }
            if uses_sys {
                self.out.push_str(KRAKEN_SYS_H);
            }
            if uses_clock {
                self.out.push_str(KRAKEN_CLOCK_H);
            }
            if uses_os {
                self.out.push_str(KRAKEN_OS_H);
            }
            if uses_fs {
                self.out.push_str(KRAKEN_FS_H);
            }
            if uses_exec {
                self.out.push_str(KRAKEN_EXEC_H);
            }
            if uses_sync {
                self.out.push_str(KRAKEN_SYNC_H);
                self.emit_sync_box_defs();
            }
            if self.uses_writers() {
                self.out.push_str(KRAKEN_WRITER_H);
            }
            if uses_net {
                self.emit_net_runtime();
            }
            if uses_tls {
                if self.asks_system {
                    self.out.push_str(awslc::ASKS_SYSTEM);
                }
                self.out.push_str(TLS_NAMES_H);
                self.out.push_str(KRAKEN_TLS_H);
            }
            if uses_sqlite {
                self.out.push_str(SQLITE_NAMES_H);
                self.out.push_str(KRAKEN_SQLITE_H);
            }
            if uses_compress {
                self.out.push_str(COMPRESS_NAMES_H);
                self.out.push_str(KRAKEN_COMPRESS_H);
            }
            if uses_bytes {
                self.out.push_str(sixteen_h());
                self.out.push_str(KRAKEN_BYTES_H);
            }
            if uses_crypto {
                self.out.push_str(KRAKEN_CRYPTO_H);
            }
            self.out.push('\n');
            for f in &all_fns {
                // The other parts of the program can only get copies of small functions that are not in this one.
                let start = self.out.len();
                if self.needs_no_system_header(f) || !self.try_emit_std_runtime_fn(f) {
                    user_fns.push(f);
                } else {
                    self.name_values(f, start);
                }
            }
            self.emit_c_main_if_present();
            self.used.extend(functions_in(&self.out));
            Some(std::mem::take(&mut self.out))
        } else {
            user_fns.extend(all_fns);
            None
        };

        // Keep any primitive `std/collections::sort` instantiations together with the static
        // radix sort helpers in `helpers_shard` so they inline cleanly without duplicate symbols.
        let mut radix_sort_fns: Vec<&IrFunction> = Vec::new();
        let mut non_radix_fns: Vec<&IrFunction> = Vec::with_capacity(user_fns.len());
        for f in user_fns {
            if crate::radix_sort::dispatch_stmt(self.registry, f).is_some() {
                radix_sort_fns.push(f);
            } else {
                non_radix_fns.push(f);
            }
        }

        // 3. Globals + non-inline helpers shard (+ radix sort helpers if used)
        self.out
            .push_str("#ifndef KR_SHARED_H\n#include \"kr_shared.h\"\n#endif\n\n");
        self.emit_random_runtime("#define KR_RANDOM_HERE 1\n", false);
        if self.asks_for_letters() {
            self.out.push_str("#define KR_LETTERS const\n");
            self.out.push_str(KRAKEN_LETTERS_TABLE_H);
        }
        self.emit_consts();
        self.emit_sharded_non_inline_helper_defs();
        if !radix_sort_fns.is_empty() {
            crate::radix_sort::emit_helpers(&mut self.out, self.module, self.registry);
            for f in radix_sort_fns {
                self.emit_fn(f);
            }
        }
        if !needs_std_shard {
            self.emit_c_main_if_present();
        }
        self.used.extend(functions_in(&self.out));
        let helpers_shard = std::mem::take(&mut self.out);

        // 4. Partition user functions into deterministic contiguous shards.
        // Separate a large `main()` into its own shard so it never creates a tail straggler
        // and editing a helper function never forces `main()` to recompile.
        let mut big_main: Option<Vec<&IrFunction>> = None;
        let mut groups: Vec<Vec<&IrFunction>> = Vec::with_capacity(non_radix_fns.len());
        let mut group = Vec::new();
        for f in non_radix_fns {
            group.push(f);
            if f.with_next {
                continue;
            }
            let group = std::mem::take(&mut group);
            if !self.test_mode && f.name == "main" {
                let inst_count: usize = f.blocks.iter().map(|b| b.insts.len()).sum();
                if inst_count >= 400 {
                    big_main = Some(group);
                    continue;
                }
            }
            groups.push(group);
        }
        groups.extend(Some(group).filter(|group| !group.is_empty()));

        // A function counts once with all its closures, so one more closure doesn't move a cut.
        let mut source = 0;
        let mut functions: Vec<(&str, usize)> = Vec::with_capacity(groups.len());
        for f in groups.iter().filter_map(|group| group.last()) {
            if let Some(at) = f.declared_at {
                source = self.module.sources.partition_point(|(_, start)| *start <= at);
            }
            functions.push((&f.name, source));
        }
        let mut chunks: Vec<Vec<&IrFunction>> = big_main.into_iter().collect();
        chunks.extend(cuts::files(&functions, self.cut_again).into_iter().map(|file| groups[file].concat()));
        let mut user_shards = Vec::with_capacity(chunks.len());
        for chunk in chunks {
            self.out
                .push_str("#ifndef KR_SHARED_H\n#include \"kr_shared.h\"\n#endif\n\n");
            // What only this part needs isn't in the header, or a change of a closure would be one for all parts.
            for f in chunk.iter().filter(|f| self.in_one_file.contains(&f.name)).copied().collect::<Vec<_>>() {
                self.emit_closure_struct(f);
                self.emit_places_decl(f);
                writeln!(self.out, "{};", self.fn_decl_sig_string(f)).unwrap();
            }
            for f in chunk {
                self.emit_fn(f);
            }
            user_shards.push(std::mem::take(&mut self.out));
        }

        self.out.push_str(KR_AT_TYPE);
        self.emit_checks();
        let checks_shard = std::mem::take(&mut self.out);

        ShardedC {
            shared_header,
            declared,
            helpers_shard,
            std_main_shard,
            user_shards,
            checks_shard,
            callers: only_used(std::mem::take(&mut self.callers), std::mem::take(&mut self.used)),
            uses_tasks: uses_sync,
            cleans_up: self.crashes.is_some(),
            uses_writers: self.uses_writers(),
            uses_net,
            uses_sqlite,
            uses_tls,
            asks_system: self.asks_system,
            uses_compress,
        }
    }

    fn generate(&mut self) {
        self.collect_types();
        self.shown_types = self.find_shown_types();

        let uses_os = self.uses_std_os();
        let uses_clock_mod = self.uses_std_clock();
        let uses_fs = self.uses_std_fs();
        let uses_exec = self.uses_std_exec();
        let uses_tls = self.has_tls;
        let uses_net = uses_tls || self.uses_std_net();
        let uses_sqlite = self.uses_std_sqlite();
        let uses_compress = self.uses_std_compress();
        let uses_bytes = self.uses_std_bytes();
        let uses_crypto = self.uses_std_crypto();
        let uses_sync_mod = self.uses_std_sync();
        let uses_sys = uses_os || uses_fs || uses_exec || uses_net || uses_sqlite || uses_compress;
        let uses_clock = uses_clock_mod || uses_exec || uses_net || uses_sqlite || uses_sync_mod;
        let uses_sync = uses_net || uses_sync_mod;

        if uses_sync {
            self.out.push_str("#define KR_TASKS 1\n");
        }
        if self.uses_writers() {
            self.out.push_str(USES_WRITERS);
        }
        if self.crashes.is_some() {
            self.out.push_str(CLEANS_UP);
            self.emit_called_by_c();
        }
        if !self.shown_types.is_empty() {
            self.out.push_str(SHOWS);
        }
        self.out.push_str(KRAKEN_RUNTIME_H);
        self.out.push_str(KRAKEN_WIDE_H);
        if self.check_overflow {
            self.out.push_str(CHECKED_INT_HELPERS);
        }
        let mut insts = self.all_functions().flat_map(|f| &f.blocks).flat_map(|b| &b.insts);
        let uses_text_inst = |i: &IrInst| match i {
            IrInst::Format { .. }
            | IrInst::AddFormat { .. }
            | IrInst::SplitNext { .. }
            | IrInst::PartOf { separator: Some(_), .. } => true,
            IrInst::Call { callee: IrCallee::Text(op), .. } => {
                !matches!(op, TextOp::Bytes | TextOp::OfBytes | TextOp::AsText | TextOp::TrimBytes | TextOp::CharFrom | TextOp::FromUtf8 | TextOp::TakeUtf8)
            }
            _ => false,
        };
        let is_in_text_h = |f: &IrFunction| in_text_h(self.template_of(f)).is_some();
        if uses_sys || insts.any(uses_text_inst) || self.all_functions().any(is_in_text_h) {
            self.out.push_str(KRAKEN_TEXT_H);
        }
        if !self.shown_types.is_empty() {
            self.out.push_str(SHOW_HELPERS);
        }
        if uses_sys {
            self.out.push_str(KRAKEN_SYS_H);
        }
        if uses_clock {
            self.out.push_str(KRAKEN_CLOCK_H);
        }
        if uses_os {
            self.out.push_str(KRAKEN_OS_H);
        }
        if uses_fs {
            self.out.push_str(KRAKEN_FS_H);
        }
        if uses_exec {
            self.out.push_str(KRAKEN_EXEC_H);
        }
        if uses_sync {
            self.out.push_str(KRAKEN_SYNC_H);
        }
        if self.uses_writers() {
            self.out.push_str(KRAKEN_WRITER_H);
        }
        if uses_net {
            self.emit_net_runtime();
        }
        if uses_tls {
            if self.asks_system {
                self.out.push_str(awslc::ASKS_SYSTEM);
            }
            self.out.push_str(TLS_NAMES_H);
            self.out.push_str(KRAKEN_TLS_H);
        }
        if uses_sqlite {
            self.out.push_str(SQLITE_NAMES_H);
            self.out.push_str(KRAKEN_SQLITE_H);
        }
        if uses_compress {
            self.out.push_str(COMPRESS_NAMES_H);
            self.out.push_str(KRAKEN_COMPRESS_H);
        }
        if uses_bytes {
            self.out.push_str(KRAKEN_BYTES_H);
        }
        if uses_crypto {
            self.out.push_str(KRAKEN_CRYPTO_H);
        }
        self.emit_kept_runtime(uses_sync);
        self.emit_random_runtime("", uses_sync);
        if self.asks_for_letters() {
            self.out.push_str("#define KR_LETTERS static const\n");
            self.out.push_str(KRAKEN_LETTERS_TABLE_H);
            self.out.push_str(KRAKEN_LETTERS_H);
        }
        self.out.push_str("\n/* ============================================================================\n");
        self.out.push_str(" * Generated Types\n");
        self.out.push_str(" * ============================================================================ */\n\n");

        self.emit_forward_typedefs();
        self.emit_container_headers();
        self.emit_value_type_defs_topo();
        self.emit_kept_closures(false);
        self.emit_sync_box_defs();
        self.emit_consts();
        self.emit_helper_decls();
        self.emit_helper_defs();
        crate::radix_sort::emit_helpers(&mut self.out, self.module, self.registry);
        self.emit_fn_decls();
        self.emit_fn_defs();
        self.emit_c_main_if_present();
        self.emit_checks();
    }

    // -------------------------------------------------------------------------
    // Type discovery
    // -------------------------------------------------------------------------

    fn collect_types(&mut self) {
        // Always register basic str/strview types and `List(StrView)` when `StrLines` is used.
        for s in &self.module.structs {
            self.register_type(&Type::Struct(s.name.clone()));
            for (_, ty) in &s.fields {
                self.register_type(ty);
            }
        }
        for e in &self.module.enums {
            self.register_type(&Type::Enum(e.name.clone()));
            for v in &e.variants {
                for (_, ty) in &v.fields {
                    self.register_type(ty);
                }
            }
        }
        for c in &self.module.consts {
            self.register_type(&c.ty);
        }
        for f in self.all_functions() {
            for (_, _, ty) in &f.params {
                self.register_type(ty);
            }
            self.register_type(&f.return_type);
            if let Some(et) = &f.error_type {
                self.register_type(et);
                self.register_type(&Type::Fallible {
                    ok: Box::new(f.return_type.clone()),
                    err: Box::new(et.clone()),
                });
            }
            for loc in &f.locals {
                self.register_type(&loc.ty);
            }
            for bb in &f.blocks {
                for inst in &bb.insts {
                    self.collect_inst_types(f, inst);
                }
            }
        }
    }

    fn collect_inst_types(&mut self, f: &IrFunction, inst: &IrInst) {
        match inst {
            IrInst::MakeSome { opt_ty, .. }
            | IrInst::MakeNone { opt_ty, .. }
            | IrInst::IsSome { opt_ty, .. }
            | IrInst::UnwrapSome { opt_ty, .. }
            | IrInst::UnwrapSomeRef { opt_ty, .. }
            | IrInst::TakeOptional { opt_ty, .. } => self.register_type(opt_ty),
            IrInst::MakeOk { res_ty, .. }
            | IrInst::MakeErr { res_ty, .. }
            | IrInst::IsOk { res_ty, .. }
            | IrInst::UnwrapOk { res_ty, .. }
            | IrInst::UnwrapErr { res_ty, .. } => self.register_type(res_ty),
            IrInst::ListNew { elem_ty, .. }
            | IrInst::ListConst { elem_ty, .. }
            | IrInst::ListInit { elem_ty, .. }
            | IrInst::ListPush { elem_ty, .. }
            | IrInst::ListPop { elem_ty, .. }
            | IrInst::ListChange { elem_ty, .. }
            | IrInst::ListLen { elem_ty, .. }
            | IrInst::ListGet { elem_ty, .. }
            | IrInst::ListEnd { elem_ty, .. }
            | IrInst::ListTotal { elem_ty, array: None, .. }
            | IrInst::ListContains { elem_ty, .. }
            | IrInst::ListSwap { elem_ty, .. } => {
                self.register_type(&Type::List(Box::new(elem_ty.clone())));
            }
            IrInst::Reserve { ty, .. } => self.register_type(ty),
            IrInst::ReadNumber { op, data_ty, .. } | IrInst::WriteNumber { op, data_ty, .. } => {
                if !self.number_ops.contains(op) {
                    self.number_ops.push(*op);
                }
                self.register_type(data_ty);
            }
            IrInst::ListJoin { elem_ty, .. } => {
                self.register_type(&Type::List(Box::new(elem_ty.clone())));
                self.register_type(&Type::Str);
            }
            IrInst::ArrayInit { elem_ty, elems, .. } => {
                self.register_type(&Type::Array(Box::new(elem_ty.clone()), elems.len()));
            }
            IrInst::ArrayConst { elem_ty, len, .. }
            | IrInst::ArrayRepeat { elem_ty, len, .. }
            | IrInst::ArrayGet { elem_ty, len, .. }
            | IrInst::ArrayContains { elem_ty, len, .. }
            | IrInst::ListTotal { elem_ty, array: Some(len), .. }
            | IrInst::ArraySwap { elem_ty, len, .. } => {
                self.register_type(&Type::Array(Box::new(elem_ty.clone()), *len));
            }
            IrInst::MapNew { key_ty, val_ty, .. }
            | IrInst::MapSet { key_ty, val_ty, .. }
            | IrInst::MapGet { key_ty, val_ty, .. }
            | IrInst::MapContains { key_ty, val_ty, .. }
            | IrInst::MapRemove { key_ty, val_ty, .. }
            | IrInst::MapLen { key_ty, val_ty, .. } => {
                self.register_type(&Type::Map(Box::new(key_ty.clone()), Box::new(val_ty.clone())));
            }
            IrInst::MapGetOrInsert { key_ty, val_ty, .. } => {
                self.register_type(&Type::Map(Box::new(key_ty.clone()), Box::new(val_ty.clone())));
                let map = (key_ty.clone(), val_ty.clone());
                if !self.maps_with_get_or_insert.contains(&map) {
                    self.maps_with_get_or_insert.push(map);
                }
            }
            IrInst::StrLines { dst, .. } if !has_bytes(&f.locals[*dst].ty) => {
                self.register_type(&Type::List(Box::new(Type::StrView)));
            }
            IrInst::StrByte { .. } => {
                self.register_type(&Type::Optional(Box::new(Type::Int(IntType::U8))));
            }
            IrInst::Call { dst: Some(dst), callee: IrCallee::Text(_), .. } if has_bytes(&f.locals[*dst].ty) => {}
            IrInst::Call { callee: IrCallee::Text(op), .. } => self.register_type(&op.sig().result()),
            IrInst::StrSlice { .. } => {
                self.register_type(&Type::Optional(Box::new(Type::StrView)));
            }
            IrInst::ReadFile { .. } => {
                self.register_type(&Type::Fallible {
                    ok: Box::new(Type::Str),
                    err: Box::new(Type::StrView),
                });
            }
            IrInst::CloneVal { src_ty, dst_ty, .. } => {
                self.register_type(src_ty);
                self.register_type(dst_ty);
            }
            IrInst::Print { args } => {
                for (_, ty) in args {
                    self.register_type(ty);
                }
            }
            IrInst::IntMath {
                op: IntMathOp::CheckedAdd | IntMathOp::CheckedSub | IntMathOp::CheckedMul,
                ty,
                ..
            } => {
                self.register_type(&Type::Optional(Box::new(Type::Int(*ty))));
            }
            IrInst::DropPlace { ty, .. } => self.register_type(ty),
            IrInst::DropParts { parts, .. } => parts.iter().for_each(|part| self.register_type(&part.ty)),
            IrInst::Cast { to, .. } => self.register_type(to),
            _ => {}
        }
    }

    fn register_type(&mut self, ty: &Type) {
        if matches!(ty, Type::Void | Type::Never | Type::Unknown | Type::Error | Type::Range(_)) {
            return;
        }
        if self.all_value_set.insert(ty.clone()) {
            self.all_value_types.push(ty.clone());
        }
        match ty {
            Type::List(inner) => {
                self.register_type(inner);
                if self.list_set.insert((**inner).clone()) {
                    self.lists.push((**inner).clone());
                    // Register helper return types for `.pop()` and `.get()`.
                    self.register_type(&Type::Optional(inner.clone()));
                    let get_ref = Type::make_ref(false, (**inner).clone());
                    self.register_type(&Type::Optional(Box::new(get_ref)));
                }
            }
            Type::Array(inner, len) => {
                self.register_type(inner);
                if self.array_set.insert(((**inner).clone(), *len)) {
                    self.arrays.push(((**inner).clone(), *len));
                    let get_ref = Type::make_ref(false, (**inner).clone());
                    self.register_type(&Type::Optional(Box::new(get_ref)));
                }
            }
            Type::Map(k, v) => {
                self.register_type(k);
                self.register_type(v);
                if self.map_set.insert(((**k).clone(), (**v).clone())) {
                    self.maps.push(((**k).clone(), (**v).clone()));
                    self.register_type(&Type::Optional(v.clone()));
                    let get_ref = Type::make_ref(false, (**v).clone());
                    self.register_type(&Type::Optional(Box::new(get_ref)));
                }
            }
            Type::Optional(inner) => {
                self.register_type(inner);
                if !is_nullable_pointer(ty) && self.opt_set.insert((**inner).clone()) {
                    self.optionals.push((**inner).clone());
                }
            }
            Type::Fallible { ok, err } => {
                self.register_type(ok);
                self.register_type(err);
                if self.fallible_set.insert(((**ok).clone(), (**err).clone())) {
                    self.fallibles.push(((**ok).clone(), (**err).clone()));
                }
            }
            Type::Ref { inner, .. } => {
                self.register_type(inner);
            }
            Type::Fn(f) => {
                f.params.iter().for_each(|ty| self.register_type(ty));
                self.register_type(&fn_result(f));
                // The function types inside it are in the list by now.
                if !self.fn_types.contains(ty) {
                    self.fn_types.push(ty.clone());
                    if self.is_counted(ty) {
                        // A value of this type can be a closure.
                        self.fn_types.push(Type::Fn(Box::new(FnType { is_closure: true, ..(**f).clone() })));
                    }
                }
            }
            _ => {}
        }
    }

    // -------------------------------------------------------------------------
    // C Type Naming & Mangling
    // -------------------------------------------------------------------------

    fn mangle(&self, ty: &Type) -> String {
        match ty {
            Type::Int(it) => it.as_str().to_string(),
            Type::Float(ft) => ft.as_str().to_string(),
            Type::Char => "char".to_string(),
            Type::Bool => "bool".to_string(),
            Type::Str => "str".to_string(),
            Type::StrView => "strview".to_string(),
            Type::Void | Type::Never => "void".to_string(),
            Type::Struct(n) => mangled_type("S", n),
            Type::Enum(n) => mangled_type("E", n),
            Type::List(i) => format!("L_{}", self.mangle(i)),
            Type::Array(i, len) => format!("A{len}_{}", self.mangle(i)),
            Type::Map(k, v) => format!("M_{}__{}", self.mangle(k), self.mangle(v)),
            Type::Optional(i) => {
                if is_nullable_pointer(ty) {
                    format!("ON_{}", self.mangle(i))
                } else {
                    format!("O_{}", self.mangle(i))
                }
            }
            Type::Ref { mutable: true, inner } => format!("Rm_{}", self.mangle(inner)),
            Type::Ref { mutable: false, inner } => format!("Rc_{}", self.mangle(inner)),
            Type::CPtr { mutable: true, inner } => format!("Cm_{}", self.mangle(inner)),
            Type::CPtr { mutable: false, inner } => format!("Cc_{}", self.mangle(inner)),
            Type::Fallible { ok, err } => format!("R_{}__{}", self.mangle(ok), self.mangle(err)),
            Type::Fn(f) => {
                let name = escape(&f.to_string());
                format!("{}{}_{name}", if f.is_closure { "Fc" } else { "F" }, name.len())
            }
            Type::Range(_) | Type::Unknown | Type::Error => "err".to_string(),
        }
    }

    fn c_type(&self, ty: &Type) -> String {
        match ty {
            Type::Int(IntType::I8) => "int8_t".into(),
            Type::Int(IntType::I16) => "int16_t".into(),
            Type::Int(IntType::I32) => "int32_t".into(),
            Type::Int(IntType::I64) => "int64_t".into(),
            Type::Int(IntType::I128) => "kr_i128".into(),
            Type::Int(IntType::Isize) => "ptrdiff_t".into(),
            Type::Int(IntType::U8) => "uint8_t".into(),
            Type::Int(IntType::U16) => "uint16_t".into(),
            Type::Int(IntType::U32) => "uint32_t".into(),
            Type::Int(IntType::U64) => "uint64_t".into(),
            Type::Int(IntType::U128) => "kr_u128".into(),
            Type::Int(IntType::Usize) => "size_t".into(),
            Type::Float(FloatType::F32) => "float".into(),
            Type::Float(FloatType::F64) => "double".into(),
            Type::Char => "uint32_t".into(),
            Type::Bool => "bool".into(),
            Type::Str => "KrStr".into(),
            Type::StrView => "KrStrView".into(),
            Type::Void | Type::Never => "void".into(),
            Type::Struct(n) => c_type_name("KrS", n),
            Type::Enum(n) => c_type_name("KrE", n),
            Type::List(i) => format!("KrList_{}", self.mangle(i)),
            Type::Array(_, _) => format!("KrArr_{}", self.mangle(ty)),
            Type::Map(k, v) => format!("KrMap_{}__{}", self.mangle(k), self.mangle(v)),
            closure if closure.as_closure().is_some() => format!("{} const*", self.c_type(closure.behind_pointers())),
            Type::Ref { mutable: true, inner } => format!("{}*", self.c_type(inner)),
            view if is_view(view) => self.view_type(view),
            // East-const ensures `&(&mut T)` is `T* const*`, compatible with `T**` without warnings.
            Type::Ref { mutable: false, inner } => format!("{} const*", self.c_type(inner)),
            // The code of the program never looks behind it, and it doesn't know the header.
            Type::CPtr { .. } => "void*".into(),
            Type::Optional(inner) => {
                if is_nullable_pointer(ty) {
                    self.c_type(inner)
                } else if **inner == Type::StrView {
                    "KrOpt_strview".into()
                } else {
                    format!("KrOpt_{}", self.mangle(inner))
                }
            }
            Type::Fallible { ok, err } => {
                if **ok == Type::Str && **err == Type::StrView {
                    "KrRes_str_strview".into()
                } else {
                    format!("KrRes_{}__{}", self.mangle(ok), self.mangle(err))
                }
            }
            Type::Fn(f) if f.is_closure => format!("KrClosure_{}", closure_key(f)),
            Type::Fn(f) => format!("KrFn_{}", escape(&f.to_string())),
            Type::Range(_) | Type::Unknown | Type::Error => "int64_t".into(),
        }
    }

    /// The C type of a `&[T]`.
    fn view_type(&self, view: &Type) -> String {
        format!("KrView_{}", self.mangle(item_of(behind_refs(view))))
    }

    /// The value `v{id}` as an argument for a C function, for its small one or for the function `itself`. A pointer to a list
    /// leads to its first item.
    fn c_argument(&self, id: LocalId, itself: bool) -> String {
        let value = self.val_expr(id);
        let ty = self.local_type(id);
        match ty {
            // Some functions in C take no null, also if there are no items.
            view if is_view(view) => format!("kr_c_items(({value}).data)"),
            Type::Ref { inner, .. } if matches!(**inner, Type::List(_)) => format!("kr_c_items(({value})->data)"),
            Type::Ref { .. } | Type::Fn(_) => format!("(void*)({value})"),
            Type::Optional(inner) if inner.as_closure().is_some() => format!("(void*)({value})"),
            Type::Optional(inner) if inner.as_fn().is_some() => format!("(void*)({value}.val)"),
            _ if itself => value,
            _ => match self.way_to_c(ty) {
                CWay::Itself => value,
                CWay::Words(_) => format!("kr_words_{}({value})", self.c_type(ty)),
                CWay::Pointer if value == format!("v{id}") => format!("&{value}"),
                // An array has a place in memory for any value.
                CWay::Pointer => format!("({}[1]){{{value}}}", self.c_type(ty)),
            },
        }
    }

    fn way_to_c(&self, ty: &Type) -> CWay {
        if let Type::Struct(name) = ty { self.registry.way_to_c(name) } else { CWay::Itself }
    }

    fn way_from_c(&self, ty: &Type) -> CWay {
        if let Type::Struct(name) = ty { self.registry.way_from_c(name) } else { CWay::Itself }
    }

    /// The type of `v{id}`.
    fn local_type(&self, id: LocalId) -> &'a Type {
        &self.func.locals[id].ty
    }

    /// A `&T` to `place`, which holds a `T`.
    fn ref_to(&self, target: &Type, place: &str) -> String {
        match target {
            Type::List(item) => format!("kr_view_{}(&({place}))", self.mangle(item)),
            _ => format!("&({place})"),
        }
    }

    /// What `pointer`, of the type `ty`, points at.
    fn behind(&self, ty: &Type, pointer: &str) -> String {
        if !is_view(ty) {
            return format!("(*{pointer})");
        }
        let m = self.mangle(item_of(behind_refs(ty)));
        format!("(*kr_view_{m}_as_list(&(KrList_{m}){{ NULL, 0, 0 }}, {pointer}))")
    }

    /// `v{id}`, up to one of the fields of its list: `v1->` or `v1.`.
    fn fields_of(&self, id: LocalId, is_ref: bool) -> String {
        let is_pointer = is_ref && !is_view(self.local_type(id));
        format!("v{id}{}", if is_pointer { "->" } else { "." })
    }

    /// A pointer to the list in `v{id}`, or to the one that it points at.
    fn list_pointer(&self, id: LocalId, is_ref: bool) -> String {
        match self.local_type(id) {
            view if is_view(view) => format!("&{}", self.behind(view, &format!("v{id}"))),
            _ if is_ref => format!("v{id}"),
            _ => format!("&v{id}"),
        }
    }

    /// The value `v{id}` that `contains` looks for among items of the type `item`.
    fn looked_for(&self, id: LocalId, item: &Type, is_ref: bool) -> String {
        match item {
            Type::Str | Type::StrView => format!("v{id}"),
            Type::List(_) => self.list_pointer(id, is_ref),
            _ if is_ref => format!("v{id}"),
            _ => format!("&v{id}"),
        }
    }

    /// The type of what is in `place`.
    fn place_type(&self, place: &IrPlace) -> &'a Type {
        const NOT_A_VIEW: &Type = &Type::Unknown;
        match place {
            IrPlace::Local(id) => self.local_type(*id),
            IrPlace::Deref(id) => match self.local_type(*id) {
                Type::Ref { inner, .. } => inner,
                _ => NOT_A_VIEW,
            },
            IrPlace::Field { struct_name, field_name, .. } => {
                let fields = self.structs_by_name.get(struct_name).map(|s| &s.fields);
                let field = fields.and_then(|fields| fields.iter().find(|(name, _)| name == field_name));
                field.map_or(NOT_A_VIEW, |(_, ty)| ty)
            }
            IrPlace::Index { base, auto_deref_count, .. } => {
                let mut ty = self.place_type(base);
                for _ in 0..*auto_deref_count {
                    let Type::Ref { inner, .. } = ty else { return NOT_A_VIEW };
                    ty = inner;
                }
                match ty {
                    Type::List(item) | Type::Array(item, _) | Type::Map(_, item) => item,
                    _ => NOT_A_VIEW,
                }
            }
            IrPlace::Const(_) => NOT_A_VIEW,
        }
    }

    /// The `&[T]` whose list `count` pointers behind `base` is. `None` if it is found another way.
    fn view_of(&self, base: &IrPlace, count: usize, mutable: bool) -> Option<String> {
        if let (IrPlace::Deref(id), 0) = (base, count) {
            return is_view(self.local_type(*id)).then(|| format!("v{id}"));
        }
        let mut ty = self.place_type(base);
        for _ in 1..count {
            let Type::Ref { inner, .. } = ty else { return None };
            ty = inner;
        }
        let stars = "*".repeat(count.checked_sub(1)?);
        is_view(ty).then(|| format!("({stars}({}))", self.emit_place(base, mutable)))
    }

    fn c_param_type(&self, ty: &Type) -> String {
        match ty {
            Type::Ref {
                mutable: true,
                inner,
            } if ty.as_closure().is_none() => format!("{}* restrict", self.c_type(inner)),
            other => self.c_type(other),
        }
    }

    // -------------------------------------------------------------------------
    // Section 1: Forward typedefs & pointer-based container headers
    // -------------------------------------------------------------------------

    fn emit_forward_typedefs(&mut self) {
        for s in &self.module.structs {
            writeln!(self.out, "typedef struct {0} {0};", c_type_name("KrS", &s.name)).unwrap();
        }
        for e in &self.module.enums {
            writeln!(self.out, "typedef struct {0} {0};", c_type_name("KrE", &e.name)).unwrap();
        }
        for elem in &self.lists {
            let m = self.mangle(elem);
            writeln!(self.out, "typedef struct KrList_{m} KrList_{m};\ntypedef struct KrView_{m} KrView_{m};").unwrap();
        }
        for (elem, len) in &self.arrays {
            let m = self.mangle(&Type::Array(Box::new(elem.clone()), *len));
            writeln!(self.out, "typedef struct KrArr_{m} KrArr_{m};").unwrap();
        }
        if !self.maps.is_empty() {
            self.out.push_str(KRAKEN_MAP_H);
        }
        for (k, v) in &self.maps {
            let km = self.mangle(k);
            let vm = self.mangle(v);
            writeln!(
                self.out,
                "typedef struct KrMapEntry_{km}__{vm} KrMapEntry_{km}__{vm};"
            )
            .unwrap();
            writeln!(
                self.out,
                "typedef struct KrMap_{km}__{vm} KrMap_{km}__{vm};"
            )
            .unwrap();
        }
        for inner in &self.optionals {
            if *inner == Type::StrView || self.registry.is_boxed_optional(inner) {
                continue;
            }
            let m = self.mangle(inner);
            writeln!(self.out, "typedef struct KrOpt_{m} KrOpt_{m};").unwrap();
        }
        // Boxed recursive optionals (`T?` where `T` participates in an inline cycle) are
        // uniformly nullable owned heap pointers (`T*`, NULL == none) everywhere in the program.
        for inner in &self.optionals {
            if !self.registry.is_boxed_optional(inner) {
                continue;
            }
            let m = self.mangle(inner);
            let ct = self.c_type(inner);
            writeln!(self.out, "typedef {ct}* KrOpt_{m};").unwrap();
        }
        for (ok, err) in &self.fallibles {
            if *ok == Type::Str && *err == Type::StrView {
                continue;
            }
            let om = self.mangle(ok);
            let em = self.mangle(err);
            writeln!(
                self.out,
                "typedef struct KrRes_{om}__{em} KrRes_{om}__{em};"
            )
            .unwrap();
        }
        // Every type that a function can take or give has a name by now.
        let mut closures = HashSet::new();
        for ty in &self.fn_types {
            let Type::Fn(f) = ty else {
                continue;
            };
            // `noescape` belongs to the type of a function, so it has to be here too.
            let param = |ty| self.c_type(ty) + if self.is_given_by_address(ty) { " KR_ITS_OWN" } else { "" };
            let mut params: Vec<String> = f.params.iter().map(param).collect();
            if f.is_closure {
                let name = self.c_type(ty);
                if closures.insert(name.clone()) {
                    params.insert(0, format!("{name} const*"));
                    let result = self.c_type(&fn_result(f));
                    writeln!(self.out, "typedef struct {name} {name};").unwrap();
                    writeln!(self.out, "typedef {result} (*{name}_code)({});", params.join(", ")).unwrap();
                    writeln!(self.out, "struct {name} {{ {name}_code code; }};").unwrap();
                }
                continue;
            }
            let params = if params.is_empty() { "void".to_string() } else { params.join(", ") };
            let result = self.c_type(&fn_result(f));
            writeln!(self.out, "typedef {result} (*{})({params});", self.c_type(ty)).unwrap();
        }
        // A closure is a struct that starts with its code. After that come pointers to the variables outside.
        for f in self.all_functions() {
            if !self.in_one_file.contains(&f.name) {
                self.emit_closure_struct(f);
            }
        }
        self.out.push('\n');
    }

    /// Writes the struct for a closure that points to what it uses. `emit_kept_closures` writes the one for a kept closure.
    fn emit_closure_struct(&mut self, f: &IrFunction) {
        let Some(closure) = f.closure.as_ref().filter(|closure| !closure.owns) else { return };
        let captured: String =
            closure.captured.iter().map(|id| format!(" {}* c{id};", self.c_type(&f.locals[*id].ty))).collect();
        let head = self.c_type(&Type::Fn(Box::new(closure.ty.clone())));
        writeln!(self.out, "typedef struct {{ {head} head;{captured} }} KrOutside_{};", c_fn_name(&f.name)).unwrap();
    }

    /// Declares the places of the checks in `f`, which are in a file of their own.
    fn emit_places_decl(&mut self, f: &IrFunction) {
        if !self.module.sources.is_empty() {
            writeln!(self.out, "extern const KrAt kr_at_{}[] KR_HIDDEN;", c_fn_name(&f.name)).unwrap();
        }
    }

    fn emit_container_headers(&mut self) {
        for elem in &self.lists {
            let m = self.mangle(elem);
            let ct = self.c_type(elem);
            writeln!(
                self.out,
                "struct KrList_{m} {{ {ct}* data; size_t len; size_t cap; }};\n\
                 struct KrView_{m} {{ {ct} const* data; size_t len; }};\n\
                 KR_UNUSED static inline KrView_{m} kr_view_{m}(KrList_{m} const* l) {{\n\
                 \x20   return (KrView_{m}){{ l->data, l->len }};\n\
                 }}\n\
                 KR_UNUSED static inline KrList_{m}* kr_view_{m}_as_list(KrList_{m}* l, KrView_{m} v) {{\n\
                 \x20   *l = (KrList_{m}){{ ({ct}*)v.data, v.len, v.len }};\n\
                 \x20   return l;\n\
                 }}"
            )
            .unwrap();
        }
        for (k, v) in &self.maps {
            let km = self.mangle(k);
            let vm = self.mangle(v);
            writeln!(
                self.out,
                "struct KrMap_{km}__{vm} {{ KrMapEntry_{km}__{vm}* entries; size_t len; size_t cap; size_t left; }};"
            )
            .unwrap();
        }
        self.out.push('\n');
    }

    // -------------------------------------------------------------------------
    // Section 2: Topologically sorted inline value struct/enum/opt/res/entry defs
    // -------------------------------------------------------------------------

    fn emit_value_type_defs_topo(&mut self) {
        let mut keys = Vec::new();
        for s in &self.module.structs {
            keys.push(ValueDefKey::Struct(s.name.clone()));
        }
        for e in &self.module.enums {
            keys.push(ValueDefKey::Enum(e.name.clone()));
        }
        for (elem, len) in &self.arrays {
            keys.push(ValueDefKey::Array(elem.clone(), *len));
        }
        for inner in &self.optionals {
            if *inner != Type::StrView && !self.registry.is_boxed_optional(inner) {
                keys.push(ValueDefKey::Optional(inner.clone()));
            }
        }
        for (ok, err) in &self.fallibles {
            if !(*ok == Type::Str && *err == Type::StrView) {
                keys.push(ValueDefKey::Fallible(ok.clone(), err.clone()));
            }
        }
        for (k, v) in &self.maps {
            keys.push(ValueDefKey::MapEntry(k.clone(), v.clone()));
        }

        let mut emitted = HashSet::new();
        for k in keys {
            self.emit_value_def_recursive(&k, &mut emitted);
        }
        self.out.push('\n');
    }

    fn emit_const_extern_decls(&mut self) {
        if self.module.consts.is_empty() {
            return;
        }
        self.out.push_str("/* Top-level compile-time constant declarations */\n");
        for c in &self.module.consts {
            let ct = self.c_type(&c.ty);
            let cname = c_const_name(&c.name);
            writeln!(self.out, "extern const {ct} {cname};").unwrap();
        }
        self.out.push('\n');
    }

    fn emit_sync_box_defs(&mut self) {
        if !self.uses_std_sync() {
            return;
        }
        let mut emitted = HashSet::new();
        for s in &self.module.structs {
            let Some((template, args)) = self.registry.instances.get(&s.name) else {
                continue;
            };
            let Some(elem_ty) = args.first() else {
                continue;
            };
            if template == "std/sync::Task" {
                let m = self.mangle(elem_ty);
                let result = if *elem_ty == Type::Void { String::new() } else { format!(" {} result;", self.c_type(elem_ty)) };
                writeln!(self.out, "typedef struct KrTaskOf_{m} {{ KrJoin join;{result} }} KrTaskOf_{m};").unwrap();
                emitted.insert(format!("task {m}"));
                continue;
            }
            if template != "std/sync::Mutex" {
                continue;
            }
            let m = self.mangle(elem_ty);
            if !emitted.insert(m.clone()) {
                continue;
            }
            let ct = self.c_type(elem_ty);
            writeln!(
                self.out,
                "typedef struct KrMBox_{m} {{ KrMutex lock; {ct} val; }} KrMBox_{m};"
            )
            .unwrap();
        }
        if !emitted.is_empty() {
            self.out.push('\n');
        }
    }

    fn emit_consts(&mut self) {
        if self.module.consts.is_empty() {
            return;
        }
        self.out.push_str("/* Top-level compile-time constants */\n");
        let prefix = self.linkage();
        for c in &self.module.consts {
            let ct = self.c_type(&c.ty);
            let cname = c_const_name(&c.name);
            let init = self.emit_const_val_init(&c.ty, &c.value);
            writeln!(self.out, "{prefix}const {ct} {cname} = {init};").unwrap();
        }
        self.out.push('\n');
    }

    fn emit_const_val_init(&self, ty: &Type, val: &ConstVal) -> String {
        match val {
            ConstVal::Int(mag, neg, it) => emit_int_const(*mag, *neg, *it),
            ConstVal::Float(v, ft) => emit_float_const(*v, *ft),
            ConstVal::Char(ch) => format!("((uint32_t){}u)", *ch as u32),
            ConstVal::InC => unreachable!("clang has given the value"),
            ConstVal::Bool(b) => {
                if *b {
                    "true".into()
                } else {
                    "false".into()
                }
            }
            ConstVal::StrView(s) => {
                let escaped = escape_c_str(s);
                format!("{{ (const uint8_t*)\"{escaped}\", {}u }}", s.len())
            }
            ConstVal::Array { elem_ty, elems } => {
                if elems.is_empty() {
                    "{ 0 }".into()
                } else {
                    let items: Vec<String> = elems
                        .iter()
                        .map(|e| self.emit_const_val_init(elem_ty, e))
                        .collect();
                    format!("{{ {{ {} }} }}", items.join(", "))
                }
            }
            ConstVal::ArrayRepeat { elem_ty, elem, len } => {
                if *len == 0 {
                    "{ 0 }".into()
                } else if is_zero_const_val(elem) {
                    emit_zero_const_init(ty)
                } else {
                    let one = self.emit_const_val_init(elem_ty, elem);
                    let items = vec![one; *len];
                    format!("{{ {{ {} }} }}", items.join(", "))
                }
            }
        }
    }

    fn inline_deps_of_type(&self, ty: &Type, out: &mut Vec<ValueDefKey>) {
        match ty {
            Type::Struct(n) => out.push(ValueDefKey::Struct(n.clone())),
            Type::Enum(n) => out.push(ValueDefKey::Enum(n.clone())),
            Type::Array(inner, len) => out.push(ValueDefKey::Array((**inner).clone(), *len)),
            Type::Optional(inner)
                if !is_nullable_pointer(ty)
                    && !self.registry.is_boxed_optional(inner)
                    && **inner != Type::StrView =>
            {
                out.push(ValueDefKey::Optional((**inner).clone()));
            }
            Type::Fallible { ok, err } if !(**ok == Type::Str && **err == Type::StrView) => {
                out.push(ValueDefKey::Fallible((**ok).clone(), (**err).clone()));
            }
            _ => {}
        }
    }

    fn layout_of(&self, ty: &Type) -> Layout {
        let number = |size| Layout::full(size, size);
        // The free values are in the last field of each. An empty text has the pointer NULL, so that isn't one.
        let with_size = |size, at: &str| {
            Layout { free: 1 << 63, at: at.to_string(), offset: size - 8, next: Free::Size(0), ..Layout::full(size, 8) }
        };
        match ty {
            Type::Bool => Layout { free: 254, next: Free::Byte(2), ..number(1) },
            Type::Char => {
                Layout { free: u64::from(u32::MAX) - 0x0010_FFFF, next: Free::Number(0x0011_0000), ..number(4) }
            }
            Type::Int(int) => number(match int {
                IntType::I8 | IntType::U8 => 1,
                IntType::I16 | IntType::U16 => 2,
                IntType::I32 | IntType::U32 => 4,
                IntType::I64 | IntType::U64 | IntType::Isize | IntType::Usize => 8,
                IntType::I128 | IntType::U128 => 16,
            }),
            Type::Float(FloatType::F32) => number(4),
            Type::Str | Type::List(_) => with_size(24, ".cap"),
            Type::Map(..) => with_size(32, ".left"),
            Type::StrView => with_size(16, ".len"),
            view if is_view(view) => with_size(16, ".len"),
            Type::Ref { .. } | Type::Fn(_) => Layout { free: 1, ..number(8) },
            Type::Struct(_) | Type::Enum(_) => {
                if let Some(known) = self.layouts.borrow().get(ty) {
                    return known.clone();
                }
                let layout = match ty {
                    Type::Enum(name) => self.layout_of_enum(name),
                    Type::Struct(name) => match (self.registry.c_layouts.get(name), self.structs_by_name.get(name)) {
                        // C can write any bytes into it, so none of its values is free.
                        (Some(c), _) => Layout::full(c.size, c.align),
                        (None, Some(s)) if !s.fields.is_empty() => {
                            self.layout_of_fields(&s.fields, None, 0, &|i| format!(".f_{}", s.fields[i].0))
                        }
                        _ => number(1),
                    },
                    _ => unreachable!(),
                };
                self.layouts.borrow_mut().insert(ty.clone(), layout.clone());
                layout
            }
            Type::Array(_, 0) => number(1),
            Type::Array(item, len) => {
                let item = self.layout_of(item);
                Layout { size: item.size * len, ..item.inside(".data[0]", 0) }
            }
            Type::Optional(inner) if !is_nullable_pointer(ty) && !self.is_opt_boxed(ty) => {
                let inner = self.layout_of(inner);
                if inner.free > 0 {
                    return inner.without(1).inside(".val", 0);
                }
                let (size, at) = (inner.align + inner.size, ".is_some".to_string());
                Layout { free: 254, at, next: Free::Byte(2), ..Layout::full(size, inner.align) }
            }
            Type::Fallible { ok, err } => {
                let ok = if **ok == Type::Void { Layout::full(0, 1) } else { self.layout_of(ok) };
                let err = self.layout_of(err);
                let align = ok.align.max(err.align);
                Layout::full((align + ok.size.max(err.size)).next_multiple_of(align), align)
            }
            _ => number(8),
        }
    }

    /// The layout of a struct with these fields behind its first `skip` bytes. `of` is the enum if it is one of its cases.
    fn layout_of_fields<N>(
        &self,
        fields: &[(N, Type)],
        of: Option<&str>,
        skip: usize,
        name: &dyn Fn(usize) -> String,
    ) -> Layout {
        let mut all = Layout::full(skip, 1);
        for (i, (_, field)) in self.order_in_memory(fields, of) {
            let field = self.layout_of_field(field, of);
            let before = all.size.next_multiple_of(field.align);
            let (size, align) = (before + field.size, all.align.max(field.align));
            if field.free > 0 && field.free >= all.free {
                all = field.inside(&name(i), before);
            }
            (all.size, all.align) = (size, align);
        }
        all.size = all.size.next_multiple_of(all.align);
        all
    }

    fn layout_of_enum(&self, name: &str) -> Layout {
        let count = self.enums_by_name.get(name).map_or(0, |e| e.variants.len());
        match &*self.tag_of(name) {
            Tag::Inside { place, .. } => place.clone().without(if count == 1 { 0 } else { count }),
            Tag::Field(ty) => {
                let width = if *ty == "uint8_t" { 1 } else { 4 };
                let (free, next) = match width {
                    1 => (256 - count as u64, Free::Byte(count as u64)),
                    _ => (1 << 31, Free::Number(count as u64)),
                };
                let (size, align) = largest(&self.layouts_of_cases(name, width));
                Layout { free, at: ".tag".to_string(), next, ..Layout::full(size.max(width), align.max(width)) }
            }
        }
    }

    /// The layout of the values of each case, behind the first `skip` bytes.
    fn layouts_of_cases(&self, name: &str, skip: usize) -> Vec<Layout> {
        let cases = self.enums_by_name.get(name).map_or(&[][..], |e| &e.variants);
        let of_case = |(i, case): (usize, &IrVariant)| {
            self.layout_of_fields(&case.fields, Some(name), skip, &|field| format!(".u.c{i}.f{field}"))
        };
        cases.iter().enumerate().map(of_case).collect()
    }

    fn tag_of(&self, name: &str) -> Rc<Tag> {
        if let Some(known) = self.tags.borrow().get(name) {
            return known.clone();
        }
        let tag = Rc::new(self.new_tag_of(name));
        self.tags.borrow_mut().insert(name.to_string(), tag.clone());
        tag
    }

    /// The tag is a field, unless the enum is smaller without one.
    fn new_tag_of(&self, name: &str) -> Tag {
        let mut cases = self.layouts_of_cases(name, 0);
        let count = cases.len();
        let (field, width) = if count <= 256 { ("uint8_t", 1) } else { ("int32_t", 4) };
        let Some(large) = (0..count).max_by_key(|&i| (cases[i].size, cases[i].free)) else { return Tag::Field(field) };
        let place = cases[large].clone();
        // NULL is only one value, so there can be only one other case.
        let is_enough = count == 1
            || place.free >= count as u64
            || count == 2 && place.free == 1 && matches!(place.next, Free::Null);
        if !is_enough || place.size == 0 {
            return Tag::Field(field);
        }
        let end = place.offset + place.next.width();
        let mut skips = vec![0; count];
        for (i, behind) in self.layouts_of_cases(name, end).into_iter().enumerate() {
            if i != large && cases[i].size > place.offset {
                (skips[i], cases[i]) = (end, behind);
            }
        }
        let (size, align) = largest(&cases);
        if size >= largest(&self.layouts_of_cases(name, width)).0 {
            return Tag::Field(field);
        }
        Tag::Inside { large, cases: count, place: Layout { size, align, ..place }, skips }
    }

    /// C code for the number of the case that `value` has.
    fn tag(&self, name: &str, value: &str) -> String {
        match &*self.tag_of(name) {
            Tag::Field(_) => format!("{value}.tag"),
            Tag::Inside { cases: 1, .. } => "0".to_string(),
            Tag::Inside { large, cases: 2, place, .. } => {
                let other = 1 - large;
                format!("({} ? {other} : {large})", place.has(value, place.next.after(other)))
            }
            Tag::Inside { large, cases, place, .. } => {
                let number = place.number_of(value);
                format!("({number} < {cases}u ? (int32_t){number} : {large})")
            }
        }
    }

    fn head_of(&self, name: &str) -> Option<&'static str> {
        let Tag::Field(ty) = &*self.tag_of(name) else { return None };
        head_type(self.layout_of(&Type::Enum(name.to_string())).align, if *ty == "uint8_t" { 1 } else { 4 })
    }

    /// The same for the `is_some` of a `T?` that has one.
    fn head_of_optional(&self, opt: &Type) -> Option<&'static str> {
        head_type(self.layout_of(opt).align, 1)
    }

    /// The statement that makes `value` have this case. A tag in a field comes before the values of the case, and one
    /// inside of them after them.
    fn put_tag(&self, name: &str, value: &str, case: usize) -> String {
        match &*self.tag_of(name) {
            Tag::Field(_) if self.head_of(name).is_some() => format!("{value}.head = {case}u;"),
            Tag::Field(_) => format!("{value}.tag = {case};"),
            Tag::Inside { large, place, .. } if case != *large => place.put(value, place.next.after(case)),
            Tag::Inside { .. } => format!("KR_ALWAYS({} == {case});", self.tag(name, value)),
        }
    }

    /// The layout of a field. In a case of the enum `of`, a value that contains the enum itself is a pointer.
    fn layout_of_field(&self, field: &Type, of: Option<&str>) -> Layout {
        if of.is_some_and(|name| self.registry.is_boxed_enum_field(name, field)) {
            return Layout { free: 1, ..Layout::full(8, 8) };
        }
        self.layout_of(field)
    }

    /// The order of the fields in memory: sorted by alignment, so that there are no more gaps than needed, and the
    /// one with the most free values is the last one of its alignment. What a program prints, compares and closes has
    /// the order of its source, and C code of others never looks into a struct.
    fn order_in_memory<'f, N>(&self, fields: &'f [(N, Type)], of: Option<&str>) -> Vec<(usize, &'f (N, Type))> {
        let layouts: Vec<_> = fields.iter().map(|(_, ty)| self.layout_of_field(ty, of)).collect();
        let last = (0..fields.len()).max_by_key(|&i| (layouts[i].free, layouts[i].align));
        let mut order: Vec<_> = fields.iter().enumerate().collect();
        order.sort_by_key(|&(i, _)| (layouts[i].align, Some(i) == last));
        order
    }

    fn start_value(&self, id: LocalId) -> &'static str {
        if self.func.empty_at_first.contains(&id) { "" } else { "={0}" }
    }

    /// Declares the result `id` of a function that can fail, if that isn't done at the start of the function. It starts
    /// without a value if both of its parts are written right after this.
    fn declare_result(&mut self, id: LocalId, ty: &Type, has_value: bool) {
        if self.func.declared_later.contains(&id) {
            let start = if has_value { "" } else { "={0}" };
            writeln!(self.out, "    KR_UNUSED {} v{id}{start};", self.c_type(ty)).unwrap();
        }
    }

    /// Whether a local of this type may start without a value in C, see `start_values.rs`. It holds no pointer and
    /// nothing that has to be closed, so a mistake could give a wrong number, but never touch other memory. Without gaps
    /// there is nothing to gain. Nor is there for an array, which clang fills faster if it starts with zeros.
    fn may_start_empty(&self, ty: &Type) -> bool {
        matches!(ty, Type::Struct(_) | Type::Enum(_) | Type::Optional(_))
            && self.holds_only_numbers(ty)
            && self.has_gaps(ty)
    }

    fn holds_only_numbers(&self, ty: &Type) -> bool {
        once_for_each_type(&self.only_numbers, ty, || match ty {
            Type::Bool | Type::Char | Type::Int(_) | Type::Float(_) => true,
            Type::Array(item, _) => self.holds_only_numbers(item),
            Type::Optional(inner) => {
                !is_nullable_pointer(ty) && !self.is_opt_boxed(ty) && self.holds_only_numbers(inner)
            }
            Type::Struct(name) => {
                let fields = self.structs_by_name.get(name).map(|s| &s.fields);
                !self.needs_drop(ty)
                    && fields.is_some_and(|fields| fields.iter().all(|(_, ty)| self.holds_only_numbers(ty)))
            }
            Type::Enum(name) => {
                let cases = self.enums_by_name.get(name).map(|e| &e.variants);
                let is_number = |ty| !self.registry.is_boxed_enum_field(name, ty) && self.holds_only_numbers(ty);
                !self.needs_drop(ty)
                    && cases.is_some_and(|cases| cases.iter().flat_map(|case| &case.fields).all(|(_, ty)| is_number(ty)))
            }
            _ => false,
        })
    }

    /// Whether a new value can leave some of its bytes as they were.
    fn has_gaps(&self, ty: &Type) -> bool {
        once_for_each_type(&self.gaps, ty, || match ty {
            Type::Array(item, _) => self.has_gaps(item),
            Type::Optional(inner) => {
                let inside = self.layout_of(inner);
                inside.free == 0 || inside.size > inside.next.width() || self.has_gaps(inner)
            }
            Type::Struct(name) => {
                let Some(s) = self.structs_by_name.get(name) else { return true };
                let filled: usize = s.fields.iter().map(|(_, ty)| self.layout_of(ty).size).sum();
                filled < self.layout_of(ty).size || s.fields.iter().any(|(_, ty)| self.has_gaps(ty))
            }
            Type::Enum(name) => {
                self.enums_by_name.get(name).is_none_or(|e| e.variants.iter().any(|case| !case.fields.is_empty()))
            }
            _ => false,
        })
    }

    /// The type `RingSlot[T]` of `Deque` holds a `T?`, and `none` is an empty slot. If `none` has no place in the bytes of
    /// `T`, it would need more room for that: an `int?` is twice as large as an `int`. But `Deque` knows from its length
    /// which slots are empty. So such a slot is only a `T` in C, and an empty one has any bytes. A `T` that has to be
    /// closed is left out, because closing the list goes through all slots.
    ///
    /// The bodies of the functions that use the field of a slot are in `emit_slot_fn`.
    fn bare_slots(&self) -> Vec<IrStruct> {
        let mut slots = Vec::new();
        for s in &self.module.structs {
            let Some((template, args)) = self.registry.instances.get(&s.name) else { continue };
            let [item] = args.as_slice() else { continue };
            if template == RING_SLOT && self.layout_of(item).free == 0 && !self.needs_drop(item) {
                slots.push(IrStruct { name: s.name.clone(), fields: vec![("value".to_string(), item.clone())] });
            }
        }
        slots
    }

    /// The `T` of this type, if it is a slot of `Deque` that is only a `T` in C.
    fn bare_slot(&self, ty: &Type) -> Option<&Type> {
        let Type::Struct(name) = ty else { return None };
        self.registry.instances.get(name).filter(|(template, _)| template == RING_SLOT)?;
        let (_, item) = self.structs_by_name.get(name)?.fields.first()?;
        (*item != self.registry.structs.get(name)?.fields.first()?.1).then_some(item)
    }

    /// For the function that makes more room in a `Deque`, which is needed so rarely. With its code inside, `push_back` is so
    /// large that clang makes a call out of it, and that takes more time than adding a value. The same goes for the way to
    /// the next node of a `BTreeMap`, which would be a part of `next`. Also for the function that makes the text of an error
    /// for a `try`: without it, every `try` would have a copy.
    fn never_inline(&self, name: &str) -> &'static str {
        // Without this, it would depend on the cuts between the parts whether each point of the curve gets a copy of it. And
        // the entry of the JSON reader would move to its only caller, and take the room of functions that run more often. It has to
        // be short, because `true` would wait for all that a list prepares, so what it calls stays a call too.
        let stays_a_call =
            ["std/crypto::fe_times", "std/json::any_value", "std/json::open_value", "std/json::single_value"].contains(&name);
        if self.sharded && stays_a_call {
            return "KR_NOINLINE ";
        }
        // There is one version for each part of a large JSON value. Together in one function, clang would need minutes.
        if name.starts_with("std/json::json_part") || name.starts_with("std/json::member_part") {
            return "KR_NOINLINE ";
        }
        match self.registry.written_from.get(name).map(String::as_str) {
            Some("std/collections::double" | "std/collections::next_above") => "KR_NOINLINE KR_COLD ",
            Some(TEXT_OF) => "KR_NOINLINE ",
            _ => "",
        }
    }

    /// C code has no places. If it stops the program, the message has the place where it was called, so the function that
    /// did that must not be gone.
    fn keeps_caller(&self, f: &IrFunction) -> &'static str {
        if f.starts_task() || crate::crashes::is_in_c(self.registry, &f.name) { "KR_KEEPS_CALLER " } else { "" }
    }

    /// Writes the function in `btree.kr` that says if a key is a text. Kraken has no way to ask that about a `K`.
    fn emit_is_text(&mut self, f: &IrFunction) {
        let (key, _, ty) = &f.params[0];
        // In several lines, or the other parts of a large program would get no copy of it.
        let is_text = ty.behind_pointers().is_text();
        writeln!(self.out, "{} {{\n    (void)v{key};\n    return {is_text};\n}}\n", self.fn_sig_string(f)).unwrap();
    }

    /// Writes `are_equal` in `equal.kr`, with `json_equal.h` before it. In its own body is only the call of the function for what is
    /// rare, so that one is always in the program too.
    fn emit_json_equal(&mut self, f: &IrFunction) {
        let (left, right) = (f.params[0].0, f.params[1].0);
        let pointer = self.c_type(&f.params[0].2);
        let value = self.c_type(f.params[0].2.behind_pointers());
        let calls = f.blocks.iter().flat_map(|block| &block.insts).find_map(|inst| match inst {
            IrInst::Call { callee: IrCallee::Function(name), .. } => Some(c_fn_name(name)),
            _ => None,
        });
        let slowly = calls.expect("`are_equal` only calls `equal_slowly`");
        writeln!(self.out, "#define KR_JSON_SLOWLY(a, b) {slowly}(({pointer})(a), ({pointer})(b))").unwrap();
        self.out.push_str(KRAKEN_JSON_EQUAL_H);
        // The header has structs of its own for the same memory. The number of a field here is the number of its kind there.
        let members = "((__typeof__(((KrJsonAs*)0)->u.c7.f0.data))0)";
        let same = [
            ("sizeof(KrJsonAs)".to_string(), "sizeof(KrJsonValue)"),
            ("offsetof(KrJsonAs, tag)".to_string(), "offsetof(KrJsonValue, kind)"),
            ("offsetof(KrJsonAs, u.c1.f0)".to_string(), "offsetof(KrJsonValue, flag)"),
            ("offsetof(KrJsonAs, u.c2.f0)".to_string(), "offsetof(KrJsonValue, u)"),
            ("offsetof(KrJsonAs, u.c4.f0)".to_string(), "offsetof(KrJsonValue, u)"),
            ("offsetof(KrJsonAs, u.c5.f0.ptr)".to_string(), "offsetof(KrJsonValue, u)"),
            ("offsetof(KrJsonAs, u.c5.f0.len)".to_string(), "offsetof(KrJsonValue, len)"),
            ("offsetof(KrJsonAs, u.c6.f0.data)".to_string(), "offsetof(KrJsonValue, u)"),
            ("offsetof(KrJsonAs, u.c6.f0.len)".to_string(), "offsetof(KrJsonValue, len)"),
            ("offsetof(KrJsonAs, u.c7.f0.data)".to_string(), "offsetof(KrJsonValue, u)"),
            ("offsetof(KrJsonAs, u.c7.f0.len)".to_string(), "offsetof(KrJsonValue, len)"),
            (format!("sizeof(*{members})"), "sizeof(KrJsonMember)"),
            (format!("offsetof(__typeof__(*{members}), f_value)"), "offsetof(KrJsonMember, value)"),
            (format!("offsetof(__typeof__(*{members}), f_name.ptr)"), "offsetof(KrJsonMember, name)"),
            (format!("offsetof(__typeof__(*{members}), f_name.len)"), "offsetof(KrJsonMember, len)"),
        ];
        writeln!(self.out, "typedef {value} KrJsonAs;").unwrap();
        for (ours, there) in same {
            writeln!(self.out, "_Static_assert({ours} == {there}, \"json_equal.h\");").unwrap();
        }
        let call = format!("kr_json_equal((const KrJsonValue*)v{left}, (const KrJsonValue*)v{right})");
        writeln!(self.out, "{} {{\n    return {call};\n}}\n", self.fn_sig_string(f)).unwrap();
    }

    /// Writes one of the functions in `deque.kr` that use the field of a slot, if this slot is only a `T` in C.
    fn emit_slot_fn(&mut self, f: &IrFunction, name: &str) -> bool {
        let result = Self::fn_ret_type(f);
        let slot = match (name, f.params.first().map(|(_, _, ty)| ty)) {
            ("put_in" | "take_out" | "look_at" | "look_at_mut", Some(Type::Ref { inner, .. })) => &**inner,
            ("open_slots", Some(Type::Ref { inner, .. })) => match &**inner {
                Type::List(item) => &**item,
                _ => return false,
            },
            _ => return false,
        };
        let is_bare = self.bare_slot(slot).is_some();
        if !is_bare && name != "put_in" {
            return false;
        }
        let (result_ct, first) = (self.c_type(&result), format!("v{}", f.params[0].0));
        let body = match name {
            "put_in" => {
                let Type::Struct(slot) = slot else { unreachable!() };
                let ty = &self.structs_by_name[slot].fields[0].1;
                let (place, value) = (format!("{first}->f_value"), format!("v{}", f.params[1].0));
                if is_bare {
                    format!("{place} = {value};")
                } else if is_nullable_pointer(ty) {
                    format!("KR_EXPECTS_EMPTY({place} == NULL); {place} = {value};")
                } else if self.is_opt_boxed(ty) {
                    return false;
                } else {
                    format!("KR_EXPECTS_EMPTY(!{}); {}", self.holds(ty, &place), self.put_some(ty, &place, &value))
                }
            }
            "take_out" => format!(
                "{result_ct} _taken; {} KR_EMPTIED(&{first}->f_value, 1); return _taken;",
                self.put_some(&result, "_taken", &format!("{first}->f_value"))
            ),
            "look_at" | "look_at_mut" => format!("return &{first}->f_value;"),
            "open_slots" => {
                let count = format!("v{}", f.params[1].0);
                format!(
                    "if ({first}->cap - {first}->len < {count}) kr_fatal(\"no room for the slots\");
    KR_EMPTIED({first}->data + {first}->len, {count});
    {first}->len += {count};"
                )
            }
            _ => unreachable!(),
        };
        writeln!(self.out, "{} {{\n    {body}\n}}\n", self.fn_sig_string(f)).unwrap();
        true
    }

    /// The value of `T` that means `none` in this `T?`: where it is, and what stands there. Without one, or if the `T?`
    /// is a pointer, there is a field `is_some`.
    fn sign_of_none(&self, opt: &Type) -> Option<Layout> {
        let Type::Optional(inner) = opt else { return None };
        let inner = self.layout_of(inner);
        (inner.free > 0).then(|| inner.inside(".val", 0))
    }

    /// C code that is true if `place` holds a value. `opt` is no pointer in C, here and in the next three.
    fn holds(&self, opt: &Type, place: &str) -> String {
        match self.sign_of_none(opt) {
            None => format!("{place}.is_some"),
            Some(sign) => format!("(!{})", sign.has(place, sign.next)),
        }
    }

    /// The statement that puts `none` into `place`.
    fn put_none(&self, opt: &Type, place: &str) -> String {
        match self.sign_of_none(opt) {
            None if self.head_of_optional(opt).is_some() => format!("{place}.head = 0;"),
            None => format!("{place}.is_some = false;"),
            Some(sign) => sign.put(place, sign.next),
        }
    }

    /// The statement after `place.val` got its value.
    fn has_value(&self, opt: &Type, place: &str) -> String {
        match self.sign_of_none(opt) {
            None if self.head_of_optional(opt).is_some() => format!("{place}.head = 1;"),
            None => format!("{place}.is_some = true;"),
            Some(_) => format!("KR_ALWAYS({});", self.holds(opt, place)),
        }
    }

    /// A new `T?` with a field `is_some`: a value if `is_some` is true in C.
    fn number_or_none(&self, opt: &Type, is_some: &str, value: &str) -> String {
        let field = if self.head_of_optional(opt).is_some() { "head" } else { "is_some" };
        format!("({}){{.{field} = {is_some}, .val = {value}}}", self.c_type(opt))
    }

    /// The statements that put a value into `place`.
    fn put_some(&self, opt: &Type, place: &str, value: &str) -> String {
        format!("{place}.val = {value}; {}", self.has_value(opt, place))
    }

    fn emit_value_def_recursive(&mut self, key: &ValueDefKey, emitted: &mut HashSet<ValueDefKey>) {
        if !emitted.insert(key.clone()) {
            return;
        }
        let mut deps = Vec::new();
        match key {
            ValueDefKey::Struct(n) => {
                if let Some(s) = self.structs_by_name.get(n) {
                    for (_, fty) in &s.fields {
                        self.inline_deps_of_type(fty, &mut deps);
                    }
                }
            }
            ValueDefKey::Enum(n) => {
                if let Some(e) = self.enums_by_name.get(n) {
                    for v in &e.variants {
                        for (_, fty) in &v.fields {
                            if !self.registry.is_boxed_enum_field(n, fty) {
                                self.inline_deps_of_type(fty, &mut deps);
                            }
                        }
                    }
                }
            }
            ValueDefKey::Array(inner, len) => {
                if *len > 0 {
                    self.inline_deps_of_type(inner, &mut deps);
                }
            }
            ValueDefKey::Optional(inner) => {
                self.inline_deps_of_type(inner, &mut deps);
            }
            ValueDefKey::Fallible(ok, err) => {
                self.inline_deps_of_type(ok, &mut deps);
                self.inline_deps_of_type(err, &mut deps);
            }
            ValueDefKey::MapEntry(k, v) => {
                self.inline_deps_of_type(k, &mut deps);
                self.inline_deps_of_type(v, &mut deps);
            }
        }
        for d in deps {
            self.emit_value_def_recursive(&d, emitted);
        }

        match key {
            ValueDefKey::Struct(n) => {
                if let Some(&s) = self.structs_by_name.get(n) {
                    // clang then also knows that a field of a struct can be in the same place as something else.
                    let in_union = if self.in_unions.contains(n) { "__attribute__((may_alias)) " } else { "" };
                    writeln!(self.out, "struct {in_union}{} {{", c_type_name("KrS", &s.name)).unwrap();
                    if let Some(layout) = self.registry.c_layouts.get(n) {
                        self.emit_c_fields(s, layout);
                    } else if s.fields.is_empty() {
                        writeln!(self.out, "    uint8_t _dummy;").unwrap();
                    } else {
                        for (_, (fname, fty)) in self.order_in_memory(&s.fields, None) {
                            writeln!(self.out, "    {} f_{fname};", self.c_type(fty)).unwrap();
                        }
                    }
                    writeln!(self.out, "}};").unwrap();
                    if let Some(layout) = self.registry.c_layouts.get(n) {
                        self.emit_c_places(s, layout);
                    }
                }
            }
            ValueDefKey::Enum(n) => {
                if let Some(&e) = self.enums_by_name.get(n) {
                    let name = c_type_name("KrE", &e.name);
                    let tag = self.tag_of(&e.name);
                    writeln!(self.out, "struct {name} {{").unwrap();
                    if e.variants.iter().all(|v| v.fields.is_empty()) {
                        let Tag::Field(ty) = &*tag else { unreachable!() };
                        writeln!(self.out, "    {ty} tag;").unwrap();
                    } else {
                        // Each case begins with the tag, so that small values stand in the gap behind it. The cases come
                        // before `tag`, because `{0}` only has to set the first part of a union.
                        writeln!(self.out, "    union {{ union {{").unwrap();
                        for (vidx, v) in e.variants.iter().enumerate() {
                            if v.fields.is_empty() {
                                continue;
                            }
                            let first = match &*tag {
                                Tag::Field(ty) => format!(" {ty} _tag;"),
                                Tag::Inside { skips, .. } if skips[vidx] > 0 => format!(" uint8_t _skip[{}];", skips[vidx]),
                                Tag::Inside { .. } => String::new(),
                            };
                            writeln!(self.out, "        struct {{{first}").unwrap();
                            for (fidx, (_, fty)) in self.order_in_memory(&v.fields, Some(&e.name)) {
                                let ptr = if self.registry.is_boxed_enum_field(&e.name, fty) {
                                    "*"
                                } else {
                                    ""
                                };
                                writeln!(
                                    self.out,
                                    "            {}{ptr} f{fidx};",
                                    self.c_type(fty)
                                )
                                .unwrap();
                            }
                            // Not `v`: that is the name of a local, and in a function with `kr_own` it is a macro.
                            writeln!(self.out, "        }} c{vidx};").unwrap();
                        }
                        let last = match &*tag {
                            Tag::Field(ty) => format!(" {ty} tag;"),
                            Tag::Inside { .. } => String::new(),
                        };
                        let head = self.head_of(&e.name).map(|ty| format!(" {ty} head;")).unwrap_or_default();
                        writeln!(self.out, "    }} u;{last}{head} }};").unwrap();
                    }
                    writeln!(self.out, "}};").unwrap();
                    if self.head_of(&e.name).is_some() {
                        writeln!(self.out, "{HEAD_ORDER}").unwrap();
                    }
                    // If one of these were wrong, a case would write over the place that says which case it is.
                    if let Tag::Inside { large, cases, place, skips } = &*tag && *cases > 1 {
                        writeln!(
                            self.out,
                            "_Static_assert(sizeof({name}) == {} && offsetof({name}, {}) == {}, \"where the tag is\");",
                            place.size,
                            &place.at[1..],
                            place.offset
                        )
                        .unwrap();
                        for (i, case) in e.variants.iter().enumerate() {
                            if i != *large && !case.fields.is_empty() && skips[i] == 0 {
                                writeln!(
                                    self.out,
                                    "_Static_assert(sizeof((({name}*)NULL)->u.c{i}) <= {}, \"in front of the tag\");",
                                    place.offset
                                )
                                .unwrap();
                            }
                        }
                    }
                }
            }
            ValueDefKey::Array(inner, len) => {
                let m = self.mangle(&Type::Array(Box::new(inner.clone()), *len));
                if *len == 0 {
                    writeln!(self.out, "struct KrArr_{m} {{ uint8_t _empty; }};").unwrap();
                } else {
                    let ct = self.c_type(inner);
                    writeln!(self.out, "struct KrArr_{m} {{ {ct} data[{len}]; }};").unwrap();
                }
            }
            ValueDefKey::Optional(inner) => {
                let m = self.mangle(inner);
                let ct = self.c_type(inner);
                let opt = Type::Optional(Box::new(inner.clone()));
                let flag = match (self.sign_of_none(&opt), self.head_of_optional(&opt)) {
                    (Some(_), _) => String::new(),
                    (None, Some(head)) => format!("union {{ bool is_some; {head} head; }}; "),
                    (None, None) => "bool is_some; ".to_string(),
                };
                if flag.contains("head") {
                    writeln!(self.out, "{HEAD_ORDER}").unwrap();
                }
                writeln!(
                    self.out,
                    "struct KrOpt_{m} {{ {flag}{ct} val; }};"
                )
                .unwrap();
            }
            ValueDefKey::Fallible(ok, err) => {
                let om = self.mangle(ok);
                let em = self.mangle(err);
                let ect = self.c_type(err);
                if *ok == Type::Void {
                    writeln!(
                        self.out,
                        "struct KrRes_{om}__{em} {{ bool is_ok; {ect} err; }};"
                    )
                    .unwrap();
                } else {
                    let oct = self.c_type(ok);
                    writeln!(
                        self.out,
                        "struct KrRes_{om}__{em} {{ bool is_ok; union {{ {oct} ok; {ect} err; }} u; }};"
                    )
                    .unwrap();
                }
            }
            ValueDefKey::MapEntry(k, v) => {
                let km = self.mangle(k);
                let vm = self.mangle(v);
                let kct = self.c_type(k);
                let vct = self.c_type(v);
                writeln!(
                    self.out,
                    "struct KrMapEntry_{km}__{vm} {{ {kct} key; {} }};",
                    if self.has_nothing(v) { String::new() } else { format!("{vct} val;") }
                )
                .unwrap();
            }
        }
    }

    /// The fields of a struct of C, in the places that they have there.
    fn emit_c_fields(&mut self, s: &IrStruct, layout: &CLayout) {
        if layout.is_union {
            // The first one is as large as the union, so that `{0}` and a copy are about all of it.
            writeln!(self.out, "    union {{\n        _Alignas({}) uint8_t all[{}];", layout.align, layout.size).unwrap();
            for ((name, ty), CPlace { at, .. }) in s.fields.iter().zip(&layout.fields) {
                let ty = if *ty == Type::Bool { "uint8_t".to_string() } else { self.c_type(ty) };
                // A field of a part without a name can be further back.
                match at {
                    0 => writeln!(self.out, "        {ty} f_{name};"),
                    at => writeln!(self.out, "        struct {{ uint8_t gap_{name}[{at}]; {ty} f_{name}; }};"),
                }
                .unwrap();
            }
            self.out.push_str("    };\n");
            return;
        }
        let mut order: Vec<_> = s.fields.iter().zip(&layout.fields).collect();
        order.sort_by_key(|(_, place)| place.at);
        let mut align = match order.iter().all(|(_, place)| place.align < layout.align) {
            true => format!("_Alignas({}) ", layout.align),
            false => String::new(),
        };
        let mut end = 0usize;
        for (i, ((name, ty), place)) in order.into_iter().enumerate() {
            // The room between two fields is no field that the program should know about, unless it wrote `..`.
            let after = if layout.has_more { end } else { end.next_multiple_of(place.align) };
            if after < place.at {
                writeln!(self.out, "    {align}uint8_t gap{i}[{}];", place.at - end).unwrap();
                align.clear();
            }
            // C can write any number there. Reading it into a `bool` makes that 0 or 1.
            let ty = if *ty == Type::Bool { "uint8_t".to_string() } else { self.c_type(ty) };
            writeln!(self.out, "    {align}{ty} f_{name};").unwrap();
            align.clear();
            end = place.at + place.size;
        }
        let after = if layout.has_more { end } else { end.next_multiple_of(layout.align) };
        if after < layout.size {
            writeln!(self.out, "    {align}uint8_t gap[{}];", layout.size - end).unwrap();
        }
    }

    /// Stops clang if a struct isn't as C has it.
    fn emit_c_places(&mut self, s: &IrStruct, layout: &CLayout) {
        let name = c_type_name("KrS", &s.name);
        write!(self.out, "_Static_assert(sizeof(struct {name}) == {}", layout.size).unwrap();
        write!(self.out, " && _Alignof(struct {name}) == {}", layout.align).unwrap();
        for ((field, _), place) in s.fields.iter().zip(&layout.fields) {
            write!(self.out, " && offsetof(struct {name}, f_{field}) == {}", place.at).unwrap();
        }
        writeln!(self.out, ", \"the same places as in C\");").unwrap();
        if s.fields.iter().any(|(_, ty)| *ty == Type::Bool) {
            self.out.push_str(C_BOOL);
        }
    }

    /// Whether this is a `bool` in a struct of C, where it can be any number.
    fn is_c_bool(&self, struct_name: &str, field: &str) -> bool {
        let is_bool = |s: &&IrStruct| s.fields.iter().any(|(name, ty)| name == field && *ty == Type::Bool);
        self.registry.c_layouts.contains_key(struct_name) && self.structs_by_name.get(struct_name).is_some_and(is_bool)
    }

    // -------------------------------------------------------------------------
    // Section 3: Drop, Clone, Eq, List, Map, and Print Helpers
    // -------------------------------------------------------------------------

    fn needs_drop(&self, ty: &Type) -> bool {
        self.registry.needs_drop(ty)
    }

    /// The type of a field in an enum, if the field is a pointer to a block.
    fn boxed_field(&self, enum_name: &str, variant: usize, field: usize) -> Option<&Type> {
        let (_, ty) = self.enums_by_name.get(enum_name)?.variants.get(variant)?.fields.get(field)?;
        self.registry.is_boxed_enum_field(enum_name, ty).then_some(ty)
    }

    fn is_opt_boxed(&self, ty: &Type) -> bool {
        matches!(ty, Type::Optional(inner) if self.registry.is_boxed_optional(inner))
    }

    fn emit_helper_decls(&mut self) {
        let decl = self.decl_linkage();
        let types = self.all_value_types.clone();
        for ty in &types {
            let m = self.mangle(ty);
            let ct = self.c_type(ty);
            if self.needs_drop(ty) && *ty != Type::Str {
                writeln!(self.out, "{decl}void kr_drop_{m}({ct}* v){};", self.never_crashes()).unwrap();
            }
            if self.crashes.is_some()
                && let Some(drop) = self.emit_drop_call(ty, "&lost")
            {
                // A copy is closed, so that the value itself never needs an address and can stay in registers.
                writeln!(
                    self.out,
                    "typedef struct {{ const {ct}* v; const bool* on; }} KrGuard_{m};\n\
                     KR_UNUSED static inline __attribute__((always_inline)) void kr_guard_{m}(KrGuard_{m}* g) {{\n\
                     \x20   if (KR_UNLIKELY(*g->on)) {{ {ct} lost = *g->v; {drop}; }}\n\
                     }}"
                )
                .unwrap();
            }
            if self.registry.can_explicit_copy(ty) && !matches!(ty, Type::Str | Type::StrView) && !self.is_bits(ty) {
                writeln!(self.out, "{decl}{ct} kr_clone_{m}({ct} v);").unwrap();
            }
            if needs_eq_helper(ty) {
                writeln!(self.out, "{};", self.eq_helper_decl_sig(ty)).unwrap();
            }
        }
        for ty in &self.shown_types {
            writeln!(self.out, "{decl}{};", self.show_helper_sig(ty)).unwrap();
        }
        if self.sharded {
            if self.list_set.contains(&Type::StrView) {
                writeln!(self.out, "extern KrList_strview kr_strview_lines(KrStrView s);").unwrap();
            }
            if self.splits_text() {
                writeln!(
                    self.out,
                    "extern KrList_strview kr_strview_split(KrStrView s, KrStrView separator);"
                )
                .unwrap();
            }
            for key in self.map_key_kinds() {
                self.emit_map_key_decls(&key);
            }
            let maps = self.maps.clone();
            for (k, v) in &maps {
                self.emit_map_method_decls(k, v);
            }
            let mut list_joins: Vec<Type> = Vec::new();
            for inst in self
                .all_functions()
                .flat_map(|f| &f.blocks)
                .flat_map(|b| &b.insts)
            {
                if let IrInst::ListJoin { elem_ty, .. } = inst
                    && !list_joins.contains(elem_ty)
                {
                    list_joins.push(elem_ty.clone());
                }
            }
            for elem in &list_joins {
                let m = self.mangle(elem);
                writeln!(
                    self.out,
                    "extern KrStr kr_list_{m}_join(const KrList_{m}* l, KrStrView sep);"
                )
                .unwrap();
            }
        } else {
            // Freeing a value that closes itself calls its `close`, comparing one can call its `equals`, showing one its `string`,
            // and a map the `key` of its keys.
            for f in &self.module.functions {
                let is_used = match f.name.rsplit_once('.') {
                    Some((owner, "close")) => self.registry.closes_itself(owner),
                    Some((owner, "equals")) => self.registry.has_equals(owner),
                    Some(_) if self.registry.is_own_key(&f.name) => true,
                    Some((owner, name)) => self.registry.own_string(owner) == Some(name.trim_end_matches(SHOW)),
                    _ => false,
                };
                if is_used {
                    writeln!(self.out, "{};", self.fn_sig_string(f)).unwrap();
                }
            }
        }
        self.out.push('\n');
    }

    fn emit_sharded_inline_container_helpers(&mut self) {
        let lists = self.lists.clone();
        for elem in &lists {
            self.emit_list_methods(elem);
        }

        let mut changes: Vec<(ListOp, Type)> = Vec::new();
        for inst in self.all_functions().flat_map(|f| &f.blocks).flat_map(|b| &b.insts) {
            if let IrInst::ListChange { op, elem_ty, .. } = inst {
                let op = if *op == ListOp::Clear { ListOp::Truncate } else { *op };
                if !changes.iter().any(|(o, ty)| *o == op && ty == elem_ty) {
                    changes.push((op, elem_ty.clone()));
                }
            }
        }
        for (op, elem) in &changes {
            self.emit_list_change(*op, elem);
        }
        self.emit_reserve_helpers();
        self.emit_number_ops();

        let arrays = self.arrays.clone();
        for (elem, len) in &arrays {
            self.emit_array_methods(elem, *len);
        }

        let mut has_text_next = false;
        let mut has_lines_next = false;
        let mut list_contains: Vec<Type> = Vec::new();
        let mut array_contains: Vec<(Type, usize)> = Vec::new();
        for inst in self
            .all_functions()
            .flat_map(|f| &f.blocks)
            .flat_map(|b| &b.insts)
        {
            match inst {
                IrInst::TextNext { .. } => has_text_next = true,
                IrInst::StrLines { .. } | IrInst::LinesNext { .. } | IrInst::PartOf { separator: None, .. } => has_lines_next = true,
                IrInst::ListContains { elem_ty, .. } => {
                    if !list_contains.contains(elem_ty) {
                        list_contains.push(elem_ty.clone());
                    }
                }
                IrInst::ArrayContains { elem_ty, len, .. } => {
                    let key = (elem_ty.clone(), *len);
                    if !array_contains.contains(&key) {
                        array_contains.push(key);
                    }
                }
                _ => {}
            }
        }
        if has_text_next {
            self.out.push_str(TEXT_NEXT);
        }
        if has_lines_next || self.list_set.contains(&Type::StrView) {
            self.out.push_str(LINES_NEXT);
        }
        self.emit_parts_helpers();
        for elem in &list_contains {
            self.emit_list_find(elem);
        }
        for (elem, len) in &array_contains {
            self.emit_array_find(elem, *len);
        }

        let maps = self.maps.clone();
        for (k, v) in &maps {
            self.emit_map_lookups(k, v);
        }
        self.out.push('\n');
    }

    /// Whether the program has a list of the parts of `text.split(",")`. The one for bytes is made where it is needed.
    fn splits_text(&self) -> bool {
        self.all_functions().any(|f| {
            f.blocks.iter().flat_map(|b| &b.insts).any(|inst| match inst {
                IrInst::Call { dst: Some(dst), callee: IrCallee::Text(TextOp::Split), .. } => !has_bytes(&f.locals[*dst].ty),
                _ => false,
            })
        })
    }

    /// The functions that count parts or find one, if the program needs them.
    fn emit_parts_helpers(&mut self) {
        let insts = self.all_functions().flat_map(|f| &f.blocks).flat_map(|b| &b.insts);
        let needed: BTreeSet<(bool, bool)> = insts
            .filter_map(|inst| match inst {
                IrInst::PartOf { separator, index, .. } => Some((separator.is_none(), index.is_none())),
                _ => None,
            })
            .collect();
        needed.into_iter().for_each(|(of_lines, counts)| self.out.push_str(&parts_helper(of_lines, counts)));
    }

    fn emit_sharded_non_inline_helper_defs(&mut self) {
        self.emit_kept_closures(true);
        if self.list_set.contains(&Type::StrView) {
            self.emit_str_lines_helper();
        }
        if self.splits_text() {
            self.out.push_str(TEXT_SPLIT_EXTERN);
        }

        self.emit_all_map_key_methods();
        let maps = self.maps.clone();
        for (k, v) in &maps {
            self.emit_map_methods(k, v);
        }

        let scc_dispatch = self.emit_recursive_scc_helpers();

        let types = self.all_value_types.clone();
        for ty in &types {
            if self.needs_drop(ty) && *ty != Type::Str && !scc_dispatch.drop_emitted.contains(ty) {
                self.emit_drop_helper(ty);
            }
            if self.registry.can_explicit_copy(ty)
                && !matches!(ty, Type::Str | Type::StrView)
                && !self.is_bits(ty)
                && !scc_dispatch.clone_emitted.contains(ty)
            {
                self.emit_clone_helper(ty);
            }
            if needs_eq_helper(ty) && !scc_dispatch.eq_emitted.contains(ty) {
                self.emit_eq_helper(ty);
            }
        }
        for ty in self.shown_types.clone() {
            self.emit_show_helper(&ty);
        }
        let mut list_joins: Vec<Type> = Vec::new();
        for inst in self
            .all_functions()
            .flat_map(|f| &f.blocks)
            .flat_map(|b| &b.insts)
        {
            if let IrInst::ListJoin { elem_ty, .. } = inst
                && !list_joins.contains(elem_ty)
            {
                list_joins.push(elem_ty.clone());
            }
        }
        for elem in &list_joins {
            self.emit_list_join(elem);
        }
        self.out.push('\n');
    }

    fn emit_helper_defs(&mut self) {
        self.emit_kept_closures(true);
        // 1. Monomorphized List methods
        let lists = self.lists.clone();
        for elem in &lists {
            self.emit_list_methods(elem);
        }

        let mut changes: Vec<(ListOp, Type)> = Vec::new();
        for inst in self.all_functions().flat_map(|f| &f.blocks).flat_map(|b| &b.insts) {
            if let IrInst::ListChange { op, elem_ty, .. } = inst {
                let op = if *op == ListOp::Clear { ListOp::Truncate } else { *op };
                if !changes.iter().any(|(o, ty)| *o == op && ty == elem_ty) {
                    changes.push((op, elem_ty.clone()));
                }
            }
        }
        for (op, elem) in &changes {
            self.emit_list_change(*op, elem);
        }
        self.emit_reserve_helpers();
        self.emit_number_ops();

        // 1b. Monomorphized fixed-size Array methods
        let arrays = self.arrays.clone();
        for (elem, len) in &arrays {
            self.emit_array_methods(elem, *len);
        }

        let mut insts = self.all_functions().flat_map(|f| &f.blocks).flat_map(|b| &b.insts);
        if insts.any(|inst| matches!(inst, IrInst::TextNext { .. })) {
            self.out.push_str(TEXT_NEXT);
        }

        let mut insts = self.all_functions().flat_map(|f| &f.blocks).flat_map(|b| &b.insts);
        let has_lines_next =
            insts.any(|inst| matches!(inst, IrInst::StrLines { .. } | IrInst::LinesNext { .. } | IrInst::PartOf { separator: None, .. }));
        if has_lines_next || self.list_set.contains(&Type::StrView) {
            self.out.push_str(LINES_NEXT);
        }
        self.emit_parts_helpers();

        // Emit `kr_strview_lines` whenever `List(StrView)` is used
        if self.list_set.contains(&Type::StrView) {
            self.emit_str_lines_helper();
        }
        if self.splits_text() {
            self.out.push_str(TEXT_SPLIT);
        }

        // 2. Monomorphized Map methods
        self.emit_all_map_key_methods();
        let maps = self.maps.clone();
        for (k, v) in &maps {
            self.emit_map_lookups(k, v);
        }
        for (k, v) in &maps {
            self.emit_map_methods(k, v);
        }

        // 3. Stack-safe iterative engines for every owned recursive SCC
        let scc_dispatch = self.emit_recursive_scc_helpers();

        // 4. Per-type drop, clone, and eq helpers (delegating recursive SCC types to the iterative engines)
        let types = self.all_value_types.clone();
        for ty in &types {
            if self.needs_drop(ty) && *ty != Type::Str && !scc_dispatch.drop_emitted.contains(ty) {
                self.emit_drop_helper(ty);
            }
            if self.registry.can_explicit_copy(ty)
                && !matches!(ty, Type::Str | Type::StrView)
                && !self.is_bits(ty)
                && !scc_dispatch.clone_emitted.contains(ty)
            {
                self.emit_clone_helper(ty);
            }
            if needs_eq_helper(ty) && !scc_dispatch.eq_emitted.contains(ty) {
                self.emit_eq_helper(ty);
            }
        }
        for ty in self.shown_types.clone() {
            self.emit_show_helper(&ty);
        }

        // 5. On-demand list/array `.contains()` and `[str]`/`[&str]` `.join()` helpers
        let mut list_contains: Vec<Type> = Vec::new();
        let mut array_contains: Vec<(Type, usize)> = Vec::new();
        let mut list_joins: Vec<Type> = Vec::new();
        for inst in self
            .all_functions()
            .flat_map(|f| &f.blocks)
            .flat_map(|b| &b.insts)
        {
            match inst {
                IrInst::ListContains { elem_ty, .. } => {
                    if !list_contains.contains(elem_ty) {
                        list_contains.push(elem_ty.clone());
                    }
                }
                IrInst::ArrayContains { elem_ty, len, .. } => {
                    let key = (elem_ty.clone(), *len);
                    if !array_contains.contains(&key) {
                        array_contains.push(key);
                    }
                }
                IrInst::ListJoin { elem_ty, .. } => {
                    if !list_joins.contains(elem_ty) {
                        list_joins.push(elem_ty.clone());
                    }
                }
                _ => {}
            }
        }
        for elem in &list_contains {
            self.emit_list_find(elem);
        }
        for (elem, len) in &array_contains {
            self.emit_array_find(elem, *len);
        }
        for elem in &list_joins {
            self.emit_list_join(elem);
        }
        self.out.push('\n');
    }

    fn emit_list_find(&mut self, elem: &Type) {
        let m = self.mangle(elem);
        self.emit_find(&format!("kr_list_{m}_find"), &format!("KrList_{m}"), elem, "xs->len");
    }

    fn emit_array_find(&mut self, elem: &Type, len: usize) {
        let array = Type::Array(Box::new(elem.clone()), len);
        let (m, ct) = (self.mangle(&array), self.c_type(&array));
        self.emit_find(&format!("kr_arr_{m}_find"), &ct, elem, &format!("{len}ULL"));
    }

    /// The function behind `contains` and `index_of`: the position of the first item of `xs` that equals
    /// `val`, or `SIZE_MAX`.
    fn emit_find(&mut self, name: &str, holder: &str, elem: &Type, len: &str) {
        let val = match elem {
            Type::Str | Type::StrView => "KrStrView val".to_string(),
            _ => format!("{} const* val", self.c_type(elem)),
        };
        let equal = match elem {
            Type::Str => "kr_strview_eq(kr_str_as_view(&xs->data[i]), val)".to_string(),
            Type::StrView => "kr_strview_eq(xs->data[i], val)".to_string(),
            _ if needs_eq_helper(elem) && self.registry.is_compared_by_address(elem) => {
                format!("kr_eq_{}(&xs->data[i], val)", self.mangle(elem))
            }
            _ => self.emit_eq_expr(elem, "xs->data[i]", "(*val)"),
        };
        let code = match elem {
            _ if len == "0ULL" => "    (void)xs; (void)val;\n    return SIZE_MAX;".to_string(),
            Type::Int(IntType::U8 | IntType::I8) => format!(
                "    if ({len} == 0) return SIZE_MAX;\n\
                 \x20   void const* at = memchr(xs->data, (unsigned char)*val, {len});\n\
                 \x20   return at == NULL ? SIZE_MAX : (size_t)((uint8_t const*)at - (uint8_t const*)xs->data);"
            ),
            _ => format!(
                "    for (size_t i = 0; i < {len}; i++) {{\n\
                 \x20       if ({equal}) return i;\n\
                 \x20   }}\n\
                 \x20   return SIZE_MAX;"
            ),
        };
        writeln!(self.out, "KR_UNUSED static inline size_t {name}({holder} const* xs, {val}) {{\n{code}\n}}\n")
            .unwrap();
    }

    /// Writes what `contains` or `index_of` gives. `found` is a call of a function from `emit_find`.
    fn emit_found(&mut self, dst: LocalId, position: bool, found: &str) {
        let code = if position {
            let opt = Type::Optional(Box::new(Type::Int(IntType::Usize)));
            let (some, none) = (self.number_or_none(&opt, "true", "at"), self.number_or_none(&opt, "false", "0"));
            format!("{{ size_t at = {found}; v{dst} = at != SIZE_MAX ? {some} : {none}; }}")
        } else {
            format!("v{dst} = {found} != SIZE_MAX;")
        };
        writeln!(self.out, "    {code}").unwrap();
    }

    /// Writes `xs.sum()`, `xs.min()` or `xs.max()` as a loop at its place, for the `len` items at `data`.
    fn emit_total(&mut self, dst: LocalId, op: TotalOp, (data, len): (&str, &str), item: &Type, at: Span) {
        let ct = self.c_type(item);
        let items = format!("const {ct}* _xs = {data}; size_t _n = {len};");
        if op == TotalOp::Sum {
            let next = match item {
                Type::Int(it) if self.check_overflow => format!("kr_add_{}(_sum, _xs[_i], {})", it.as_str(), self.at(at)),
                _ => format!("({ct})(_sum + _xs[_i])"),
            };
            writeln!(self.out, "    {{ {items} {ct} _sum = 0; for (size_t _i = 0; _i < _n; _i++) _sum = {next}; v{dst} = _sum; }}").unwrap();
            return;
        }
        let (name, sign) = if op == TotalOp::Min { ("min", "<") } else { ("max", ">") };
        // Where the best item so far is, for a value that isn't a number: these are compared by a function.
        let is_better = match item {
            Type::Str => Some(format!("kr_str_cmp(_xs[_i], *_best) {sign} 0")),
            Type::StrView => Some(format!("kr_strview_cmp(_xs[_i], *_best) {sign} 0")),
            ty if *ty == bytes_view() => {
                let text = |bytes: &str| format!("(KrStrView){{ {bytes}.data, {bytes}.len }}");
                Some(format!("kr_strview_cmp({}, {}) {sign} 0", text("_xs[_i]"), text("(*_best)")))
            }
            _ => None,
        };
        let opt = self.local_type(dst).clone();
        let place = format!("v{dst}");
        // In generic code, a number comes as a pointer too.
        let by_value = opt == Type::Optional(Box::new(item.clone()));
        let is_better = is_better.or_else(|| (!by_value).then(|| match item {
            // As `kr_max_f64`: a number is better than a nan, and 0.0 is larger than -0.0.
            Type::Float(_) => {
                let (minus, plus) = if op == TotalOp::Min { ("_xs[_i]", "*_best") } else { ("*_best", "_xs[_i]") };
                let is_better_zero = format!("_xs[_i] == *_best && signbit({minus}) && !signbit({plus})");
                format!("_xs[_i] {sign} *_best || (*_best != *_best && _xs[_i] == _xs[_i]) || ({is_better_zero})")
            }
            _ => format!("_xs[_i] {sign} *_best"),
        }));
        let (best, some) = match (&is_better, item) {
            (Some(is_better), _) => {
                let some = if is_nullable_pointer(&opt) {
                    format!("{place} = _best;")
                } else {
                    let value = match item {
                        _ if by_value => "*_best".to_string(),
                        Type::Str => "kr_str_as_view(_best)".to_string(),
                        _ => self.ref_to(item, "*_best"),
                    };
                    self.put_some(&opt, &place, &value)
                };
                (format!("const {ct}* _best = &_xs[0]; for (size_t _i = 1; _i < _n; _i++) if ({is_better}) _best = &_xs[_i];"), some)
            }
            (None, Type::Float(ty)) => {
                (format!("{ct} _best = kr_{name}_of_{}(_xs, _n);", ty.as_str()), self.put_some(&opt, &place, "_best"))
            }
            (None, _) => {
                let next = format!("_best = _xs[_i] {sign} _best ? _xs[_i] : _best;");
                let some = self.put_some(&opt, &place, "_best");
                let one_by_one = if ct == "int64_t" || ct == "uint64_t" || ct == "size_t" { "KR_ONE_BY_ONE " } else { "" };
                let short = match &*ct {
                    "int32_t" => format!("KR_IF_SHORT({name}, i32, 4) "),
                    "uint32_t" => format!("KR_IF_SHORT({name}, u32, 4) "),
                    "int64_t" => format!("KR_IF_SHORT({name}, i64, 2) "),
                    "uint64_t" | "size_t" => format!("KR_IF_SHORT({name}, u64, 2) "),
                    _ => String::new(),
                };
                (format!("{ct} _best = _xs[0]; {short}{one_by_one}for (size_t _i = KR_FIRST(_n); _i < _n; _i++) {next}"), some)
            }
        };
        let none = match &opt {
            opt if is_nullable_pointer(opt) => format!("{place} = NULL;"),
            opt if *opt == Type::Optional(Box::new(Type::StrView)) => {
                format!("{place}.val.ptr = NULL; {}", self.put_none(opt, &place))
            }
            opt => self.put_none(opt, &place),
        };
        writeln!(self.out, "    {{ {items} if (_n > 0) {{ {best} {some} }} else {{ {none} }} }}").unwrap();
    }

    fn emit_list_join(&mut self, elem: &Type) {
        let link = self.linkage();
        let m = self.mangle(elem);
        let list_ct = format!("KrList_{m}");
        writeln!(
            self.out,
            "{link}KrStr kr_list_{m}_join(const {list_ct}* l, KrStrView sep) {{\n\
             \x20   if (l->len == 0) return (KrStr){{ NULL, 0, 0 }};\n\
             \x20   size_t total = 0;\n\
             \x20   for (size_t i = 0; i < l->len; i++) {{\n\
             \x20       if (KR_UNLIKELY(l->data[i].len > SIZE_MAX - total)) kr_fatal(\"out of memory\");\n\
             \x20       total += l->data[i].len;\n\
             \x20   }}\n\
             \x20   /* A short separator is one write of 8 bytes, and the next item covers what is too much. */\n\
             \x20   uint64_t short_sep = 0;\n\
             \x20   if (l->len > 1u && sep.len > 0) {{\n\
             \x20       size_t seps = l->len - 1u;\n\
             \x20       if (KR_UNLIKELY(seps > (SIZE_MAX - total) / sep.len)) kr_fatal(\"out of memory\");\n\
             \x20       total += seps * sep.len;\n\
             \x20       if (sep.len <= 8u) short_sep = kr_short_text(sep.ptr, sep.len);\n\
             \x20   }}\n\
             \x20   if (total == 0) return (KrStr){{ NULL, 0, 0 }};\n\
             \x20   uint8_t* buf = (uint8_t*)kr_xmalloc(total);\n\
             \x20   uint8_t* to = buf;\n\
             \x20   uint8_t* end = buf + total;\n\
             \x20   for (size_t i = 0; i < l->len; i++) {{\n\
             \x20       if (i > 0 && sep.len > 0) {{\n\
             \x20           if (KR_LIKELY(sep.len <= 8u && end - to >= 8)) memcpy(to, &short_sep, 8);\n\
             \x20           else kr_put_text(to, sep.ptr, sep.len);\n\
             \x20           to += sep.len;\n\
             \x20       }}\n\
             \x20       to = kr_put_text(to, l->data[i].ptr, l->data[i].len);\n\
             \x20   }}\n\
             \x20   return (KrStr){{ buf, total, total }};\n\
             }}\n"
        )
        .unwrap();
    }

    /// For a function in C that closes something. In a program with tasks, clang would otherwise add code for
    /// a crash in it. But if a `close` that runs by itself crashes, the whole program ends.
    fn never_crashes(&self) -> &'static str {
        if self.crashes.is_some() { " __attribute__((nothrow))" } else { "" }
    }

    /// Writes the guards of the function `f`, which close its values if the task crashes.
    ///
    /// Usually each value has a guard of its own, and then most values stay in registers. But clang writes out the
    /// closing for each call that can crash, and with 100 texts and 300 calls that took 7 seconds. So if there are many,
    /// they are in one struct, see `guards_of_many`.
    /// The locals in `given` have their value already.
    fn guards_of(&mut self, f: &IrFunction, guards: &[Guard], given: &[LocalId]) -> Guards {
        let mut out = Guards::default();
        let body = std::mem::take(&mut self.out);
        if many_to_close(guards) {
            self.guards_of_many(f, guards, given, &mut out);
        } else {
            for guard in guards {
                self.guard_alone(f, guard, &mut out.inside);
            }
        }
        out.before = std::mem::replace(&mut self.out, body);
        out
    }

    /// A value that can lose parts has a type of its own.
    fn guard_alone(&mut self, f: &IrFunction, guard: &Guard, inside: &mut String) {
        let Guard { local, flag, parts } = guard;
        let (ty, ct) = (&f.locals[*local].ty, self.c_type(&f.locals[*local].ty));
        let Some(parts) = parts else {
            let m = self.mangle(ty);
            writeln!(inside, "    KR_UNUSED __attribute__((cleanup(kr_guard_{m}))) KrGuard_{m} g{local} = {{ &v{local}, &v{flag} }};").unwrap();
            return;
        };
        let gone = guard.gone();
        let name = format!("{}_{local}", c_fn_name(&f.name));
        let fields: String = gone.iter().map(|id| format!(" const bool* v{id};")).collect();
        let copies: String = gone.iter().map(|id| format!(" const bool v{id} = *g->v{id};")).collect();
        write!(
            self.out,
            "typedef struct {{ const {ct}* v; const bool* on;{fields} }} KrGuard_{name};\n\
             KR_UNUSED static inline __attribute__((always_inline)) void kr_guard_{name}(KrGuard_{name}* g) {{\n\
             \x20   if (KR_LIKELY(!*g->on)) return;\n\
             \x20   {ct} v{local} = *g->v;{copies}\n"
        )
        .unwrap();
        self.emit_inst(f, &IrInst::DropParts { flag: None, parts: parts.clone() });
        self.out.push_str("}\n");
        let addresses: String = gone.iter().map(|id| format!(", &v{id}")).collect();
        writeln!(inside, "    KR_UNUSED __attribute__((cleanup(kr_guard_{name}))) KrGuard_{name} g{local} = {{ &v{local}, &v{flag}{addresses} }};").unwrap();
    }

    /// The values and their flags are in one struct, which stays in memory, and functions close them. So clang writes
    /// nothing out for each call. Each `return` says before that everything is closed.
    ///
    /// Lists and maps that change in place still have a guard of their own, or a loop that fills one would get slower. But a
    /// `close` can look at a list that was declared before it. So the values with a `close` before such a list are in
    /// another function than the ones behind it, and everything closes in the same order as without a crash.
    fn guards_of_many(&mut self, f: &IrFunction, guards: &[Guard], given: &[LocalId], out: &mut Guards) {
        let changed = crate::crashes::changed_in_place(f);
        let registry = self.registry;
        let only_frees = |guard: &Guard| registry.only_frees(&f.locals[guard.local].ty);
        let can_be_alone = |guard: &&Guard| guard.parts.is_none() && changed.contains(&guard.local) && only_frees(guard);
        let alone: HashSet<LocalId> =
            guards.iter().filter(can_be_alone).take(MANY_TO_CLOSE).map(|guard| guard.flag).collect();
        let together: Vec<&Guard> = guards.iter().filter(|guard| !alone.contains(&guard.flag)).collect();
        // A loop can be a function of its own in C, with other values of the same function.
        let own = format!("KrOwn_{}_{}", c_fn_name(&f.name), together[0].local);
        self.struct_of_many(f, &own, &together, given, out);
        // What is declared last in C closes first.
        let (mut open, mut lists): (Vec<&Guard>, Vec<&Guard>) = (Vec::new(), Vec::new());
        for guard in guards {
            if alone.contains(&guard.flag) {
                lists.push(guard);
                continue;
            }
            if !lists.is_empty() && !only_frees(guard) {
                if !open.iter().all(|guard| only_frees(guard)) {
                    self.guard_together(f, &own, &std::mem::take(&mut open), &mut out.inside);
                }
                for list in lists.drain(..) {
                    self.guard_alone(f, list, &mut out.inside);
                }
            }
            open.push(guard);
        }
        self.guard_together(f, &own, &open, &mut out.inside);
        for list in lists {
            self.guard_alone(f, list, &mut out.inside);
        }
        for id in &out.in_struct {
            writeln!(out.inside, "#define v{id} kr_own.v{id}").unwrap();
        }
    }

    /// The struct `own` with these values and their flags.
    fn struct_of_many(&mut self, f: &IrFunction, own: &str, guards: &[&Guard], given: &[LocalId], out: &mut Guards) {
        let flags: BTreeSet<LocalId> = guards.iter().flat_map(|guard| guard.flags()).collect();
        let values: BTreeSet<LocalId> = guards.iter().map(|guard| guard.local).collect();
        let names: String = flags.iter().map(|id| format!(", v{id}")).collect();
        let fields: String = values.iter().map(|id| format!(" {} v{id};", self.local_c_type(f, *id))).collect();
        writeln!(self.out, "typedef struct {{ bool done{names};{fields} }} {own};").unwrap();
        writeln!(out.inside, "    {own} kr_own;").unwrap();
        writeln!(out.inside, "    __builtin_memset(&kr_own, 0, {});", flags.len() + 1).unwrap();
        out.in_struct = values.into_iter().chain(flags).collect();
        for id in &out.in_struct {
            if given.contains(id) && self.is_given_by_address(&f.locals[*id].ty) {
                // From here on, the name stands for the value in the struct, and not for the one behind the address.
                writeln!(out.inside, "#undef v{id}\n    kr_own.v{id} = *p{id};").unwrap();
            } else if given.contains(id) {
                writeln!(out.inside, "    kr_own.v{id} = v{id};").unwrap();
            } else if f.locals[*id].ty != Type::Bool && !self.func.written_first.contains(id) {
                writeln!(out.inside, "    kr_own.v{id} = ({}){{0}};", self.local_c_type(f, *id)).unwrap();
            }
        }
    }

    /// One guard for all of these, which are in the struct `own`.
    fn guard_together(&mut self, f: &IrFunction, own: &str, guards: &[&Guard], inside: &mut String) {
        let name = format!("{}_{}", c_fn_name(&f.name), guards[0].flag);
        writeln!(self.out, "KR_UNUSED static __attribute__((noinline, cold, minsize, nothrow)) void kr_lost_{name}(const {own}* own) {{").unwrap();
        for guard in guards.iter().rev() {
            let Guard { local, flag, parts } = guard;
            let ct = self.local_c_type(f, *local);
            let copies: String = guard.gone().iter().map(|id| format!(" const bool v{id} = own->v{id};")).collect();
            writeln!(self.out, "    if (own->v{flag}) {{\n    {ct} v{local} = own->v{local};{copies}").unwrap();
            let close = match parts {
                Some(parts) => IrInst::DropParts { flag: None, parts: parts.clone() },
                None => IrInst::Drop { local: *local, flag: None },
            };
            self.emit_inst(f, &close);
            self.out.push_str("    }\n");
        }
        writeln!(
            self.out,
            "}}\n\
             KR_UNUSED static inline __attribute__((always_inline)) void kr_guard_{name}({own}* const* own) {{\n\
             \x20   if (KR_UNLIKELY(!(*own)->done)) kr_lost_{name}(*own);\n\
             }}"
        )
        .unwrap();
        writeln!(inside, "    KR_UNUSED __attribute__((cleanup(kr_guard_{name}))) {own}* const kr_own_{} = &kr_own;", guards[0].flag).unwrap();
    }

    fn emit_drop_call(&self, ty: &Type, ptr_expr: &str) -> Option<String> {
        if !self.needs_drop(ty) {
            return None;
        }
        if *ty == Type::Str {
            Some(format!("kr_str_drop({ptr_expr})"))
        } else {
            Some(format!("kr_drop_{}({ptr_expr})", self.mangle(ty)))
        }
    }

    fn emit_clone_expr(&self, ty: &Type, val_expr: &str) -> String {
        if *ty == Type::Str {
            format!("kr_str_clone({val_expr})")
        } else if *ty == Type::StrView || self.is_bits(ty) {
            val_expr.to_string()
        } else if self.registry.can_explicit_copy(ty) {
            format!("kr_clone_{}({val_expr})", self.mangle(ty))
        } else {
            val_expr.to_string()
        }
    }

    fn emit_eq_expr(&self, ty: &Type, a: &str, b: &str) -> String {
        match ty {
            Type::Str => format!("kr_str_eq({a}, {b})"),
            Type::StrView => format!("kr_strview_eq({a}, {b})"),
            view if is_view(view) => {
                self.emit_eq_expr(behind_refs(view), &self.behind(view, a), &self.behind(view, b))
            }
            t if needs_eq_helper(t) && self.registry.is_compared_by_address(t) => {
                format!("kr_eq_{}(&{a}, &{b})", self.mangle(t))
            }
            t if needs_eq_helper(t) => format!("kr_eq_{}({a}, {b})", self.mangle(t)),
            // Functions can't be compared, so nothing calls the code that this is for.
            Type::Ref { .. } if matches!(behind_refs(ty), Type::Fn(_)) => format!("{a} == {b}"),
            Type::Ref { inner, .. } => self.emit_eq_expr(inner, &format!("(*{a})"), &format!("(*{b})")),
            _ => format!("{a} == {b}"),
        }
    }

    /// The hash of a key in C. `val` is a pointer to a key that is made of others.
    fn emit_hash_expr(&self, ty: &Type, val: &str, salt: &str) -> String {
        match ty {
            Type::Str | Type::StrView => format!("kr_hash_key_bytes(({val}).ptr, ({val}).len, {salt})"),
            Type::Int(IntType::I128 | IntType::U128) => format!("kr_hash_u128((kr_u128)({val}), {salt})"),
            _ if ty.is_made_of_keys() => format!("kr_key_hash_{}({val}, {salt})", self.mangle(ty)),
            _ => format!("kr_hash_u64((uint64_t)({val}), {salt})"),
        }
    }

    /// The functions for `data.read_u32_le(at)` and `data.write_u32_le(at, n)`, for the ones that the program uses.
    /// `memcpy` is a macro on the Mac, with a check that keeps clang from writing several numbers at once in a loop.
    fn emit_number_ops(&mut self) {
        if self.number_ops.is_empty() {
            return;
        }
        self.out.push_str(
            "KR_UNUSED static inline uint8_t* kr_bytes_at(uint8_t const* d, size_t len, size_t bytes, size_t idx, bool below, const char* of, const KrAt* at) {\n\
             \x20   if (KR_UNLIKELY(len < bytes || idx > len - bytes)) kr_panic_bytes(of, bytes, idx, below, len, at);\n\
             \x20   return (uint8_t*)d + idx;\n\
             }\n",
        );
        for op in &self.number_ops {
            let (name, bits, bytes) = (op.name(), op.number.bits(), op.bytes());
            let n = if op.big_first { format!("__builtin_bswap{bits}(n)") } else { "n".to_string() };
            if op.writes {
                write!(
                    self.out,
                    "KR_UNUSED static inline void kr_{name}(uint8_t* d, uint{bits}_t n) {{\n    uint{bits}_t ordered = {n};\n    __builtin_memcpy(d, &ordered, {bytes});\n}}\n"
                )
            } else {
                write!(
                    self.out,
                    "KR_UNUSED static inline uint{bits}_t kr_{name}(uint8_t const* d) {{\n    uint{bits}_t n;\n    __builtin_memcpy(&n, d, {bytes});\n    return {n};\n}}\n"
                )
            }
            .unwrap();
        }
    }

    fn emit_array_methods(&mut self, elem: &Type, len: usize) {
        let arr_ty = Type::Array(Box::new(elem.clone()), len);
        let m = self.mangle(&arr_ty);
        let ct = self.c_type(elem);
        let arr_ct = self.c_type(&arr_ty);
        let got = Type::Optional(Box::new(Type::make_ref(false, elem.clone())));
        let get_ret = self.c_type(&got);

        if len == 0 {
            writeln!(
                self.out,
                "KR_UNUSED static inline {ct}* kr_arr_{m}_idx_mut({arr_ct}* a, size_t idx, const KrAt* at) {{\n\
                 \x20   (void)a; kr_panic_array_oob(idx, 0, at); return ({ct}*)NULL;\n\
                 }}\n\
                 KR_UNUSED static inline {ct} const* kr_arr_{m}_idx_const({arr_ct} const* a, size_t idx, const KrAt* at) {{\n\
                 \x20   (void)a; kr_panic_array_oob(idx, 0, at); return ({ct} const*)NULL;\n\
                 }}"
            )
            .unwrap();
            if matches!(elem, Type::Str | Type::List(_)) {
                writeln!(
                    self.out,
                    "KR_UNUSED static inline {get_ret} kr_arr_{m}_get({arr_ct} const* a, size_t idx) {{\n\
                     \x20   (void)a; (void)idx;\n\
                     \x20   {get_ret} o = {{0}};\n\
                     \x20   {}\n\
                     \x20   return o;\n\
                     }}",
                    self.put_none(&got, "o")
                )
                .unwrap();
            } else {
                writeln!(
                    self.out,
                    "KR_UNUSED static inline {get_ret} kr_arr_{m}_get({arr_ct} const* a, size_t idx) {{\n\
                     \x20   (void)a; (void)idx; return NULL;\n\
                     }}"
                )
                .unwrap();
            }
            writeln!(
                self.out,
                "KR_UNUSED static inline void kr_arr_{m}_swap({arr_ct}* a, size_t i, size_t j, const KrAt* at_i, const KrAt* at_j) {{\n\
                 \x20   (void)a; (void)j; (void)at_j; kr_panic_array_oob(i, 0, at_i);\n\
                 }}"
            )
            .unwrap();
        } else {
            writeln!(
                self.out,
                "KR_UNUSED static inline {ct}* kr_arr_{m}_idx_mut({arr_ct}* a, size_t idx, const KrAt* at) {{\n\
                 \x20   if (KR_UNLIKELY(idx >= {len}ULL)) kr_panic_array_oob(idx, {len}ULL, at);\n\
                 \x20   return &a->data[idx];\n\
                 }}\n\
                 KR_UNUSED static inline {ct} const* kr_arr_{m}_idx_const({arr_ct} const* a, size_t idx, const KrAt* at) {{\n\
                 \x20   if (KR_UNLIKELY(idx >= {len}ULL)) kr_panic_array_oob(idx, {len}ULL, at);\n\
                 \x20   return &a->data[idx];\n\
                 }}"
            )
            .unwrap();
            if matches!(elem, Type::Str | Type::List(_)) {
                let item = match elem {
                    Type::Str => "kr_str_as_view(&a->data[idx])".to_string(),
                    _ => self.ref_to(elem, "a->data[idx]"),
                };
                writeln!(
                    self.out,
                    "KR_UNUSED static inline {get_ret} kr_arr_{m}_get({arr_ct} const* a, size_t idx) {{\n\
                     \x20   {get_ret} o = {{0}};\n\
                     \x20   if (idx >= {len}ULL) {{ {none} return o; }}\n\
                     \x20   {some}\n\
                     \x20   return o;\n\
                     }}",
                    none = self.put_none(&got, "o"),
                    some = self.put_some(&got, "o", &item)
                )
                .unwrap();
            } else {
                writeln!(
                    self.out,
                    "KR_UNUSED static inline {get_ret} kr_arr_{m}_get({arr_ct} const* a, size_t idx) {{\n\
                     \x20   if (idx >= {len}ULL) return NULL;\n\
                     \x20   return &a->data[idx];\n\
                     }}"
                )
                .unwrap();
            }
            let swap_body = if self.is_bits(elem) {
                format!("    {{ {ct} _tmp = a->data[i]; a->data[i] = a->data[j]; a->data[j] = _tmp; }}")
            } else {
                format!("    if (i != j) {{ {ct} _tmp = a->data[i]; a->data[i] = a->data[j]; a->data[j] = _tmp; }}")
            };
            writeln!(
                self.out,
                "KR_UNUSED static inline void kr_arr_{m}_swap({arr_ct}* a, size_t i, size_t j, const KrAt* at_i, const KrAt* at_j) {{\n\
                 \x20   if (KR_UNLIKELY(i >= {len}ULL)) kr_panic_array_oob(i, {len}ULL, at_i);\n\
                 \x20   if (KR_UNLIKELY(j >= {len}ULL)) kr_panic_array_oob(j, {len}ULL, at_j);\n\
                 {swap_body}\n\
                 }}"
            )
            .unwrap();
        }
    }

    fn emit_list_methods(&mut self, elem: &Type) {
        let m = self.mangle(elem);
        let ct = self.c_type(elem);
        let list_ct = format!("KrList_{m}");
        let opt_elem_ty = Type::Optional(Box::new(elem.clone()));
        let opt_elem_ct = self.c_type(&opt_elem_ty);
        let opt_elem_npo = is_nullable_pointer(&opt_elem_ty);
        let opt_elem_boxed = self.is_opt_boxed(&opt_elem_ty);
        let get_ref_ty = Type::make_ref(false, elem.clone());
        let opt_get = Type::Optional(Box::new(get_ref_ty));
        let opt_get_ct = self.c_type(&opt_get);
        let opt_get_npo = is_nullable_pointer(&opt_get);

        // new
        writeln!(
            self.out,
            "KR_UNUSED static inline {list_ct} kr_list_{m}_new(void) {{\n    {list_ct} l = {{ NULL, 0, 0 }};\n    return l;\n}}"
        )
        .unwrap();

        // grow (out-of-line, takes data/ocap/ncap by value so `&l` never escapes and LLVM keeps l->len in SSA) + push (hot inline).
        // It is not KR_COLD: a function that fills a list always gets here, and Apple's clang makes all of such a function small
        // instead of fast.
        writeln!(
            self.out,
            "KR_UNUSED KR_NOINLINE static {ct}* kr_list_{m}_grow({ct}* data, size_t ocap, size_t ncap) {{\n\
             \x20   if (KR_UNLIKELY(ncap > SIZE_MAX / sizeof({ct}))) kr_fatal(\"out of memory\");\n\
             \x20   return ({ct}*)kr_xrealloc(data, ocap * sizeof({ct}), ncap * sizeof({ct}));\n\
             }}\n\
             KR_UNUSED static inline void kr_list_{m}_push({list_ct}* l, {ct} val) {{\n\
             \x20   if (KR_UNLIKELY(l->len == l->cap)) {{\n\
             \x20       size_t ncap = l->cap == 0 ? kr_first_room(sizeof({ct})) : l->cap * 2u;\n\
             \x20       l->data = kr_list_{m}_grow(l->data, l->cap, ncap);\n\
             \x20       l->cap = ncap;\n\
             \x20   }}\n\
             \x20   l->data[l->len++] = val;\n\
             }}"
        )
        .unwrap();

        // pop
        if opt_elem_npo {
            writeln!(
                self.out,
                "KR_UNUSED static inline {opt_elem_ct} kr_list_{m}_pop({list_ct}* l) {{\n\
                 \x20   if (l->len == 0) return NULL;\n\
                 \x20   return l->data[--l->len];\n\
                 }}"
            )
            .unwrap();
        } else if opt_elem_boxed {
            writeln!(
                self.out,
                "KR_UNUSED static inline {opt_elem_ct} kr_list_{m}_pop({list_ct}* l) {{\n\
                 \x20   if (l->len == 0) return NULL;\n\
                 \x20   {ct}* _box = ({ct}*)kr_xmalloc(sizeof({ct}));\n\
                 \x20   *_box = l->data[--l->len];\n\
                 \x20   return _box;\n\
                 }}"
            )
            .unwrap();
        } else {
            writeln!(
                self.out,
                "KR_UNUSED static inline {opt_elem_ct} kr_list_{m}_pop({list_ct}* l) {{\n\
                 \x20   {opt_elem_ct} o;\n\
                 \x20   if (l->len == 0) {{ {none} return o; }}\n\
                 \x20   {some}\n\
                 \x20   return o;\n\
                 }}",
                none = self.put_none(&opt_elem_ty, "o"),
                some = self.put_some(&opt_elem_ty, "o", "l->data[--l->len]")
            )
            .unwrap();
        }

        // get
        if *elem == Type::Str {
            writeln!(
                self.out,
                "KR_UNUSED static inline KrOpt_strview kr_list_{m}_get(const {list_ct}* l, size_t idx) {{\n\
                 \x20   KrOpt_strview o;\n\
                 \x20   if (idx >= l->len) {{ o.val.ptr = NULL; {none} return o; }}\n\
                 \x20   {some}\n\
                 \x20   return o;\n\
                 }}",
                none = self.put_none(&opt_get, "o"),
                some = self.put_some(&opt_get, "o", "kr_str_as_view(&l->data[idx])")
            )
            .unwrap();
        } else if opt_get_npo {
            writeln!(
                self.out,
                "KR_UNUSED static inline {opt_get_ct} kr_list_{m}_get(const {list_ct}* l, size_t idx) {{\n\
                 \x20   if (idx >= l->len) return NULL;\n\
                 \x20   return &l->data[idx];\n\
                 }}"
            )
            .unwrap();
        } else {
            writeln!(
                self.out,
                "KR_UNUSED static inline {opt_get_ct} kr_list_{m}_get(const {list_ct}* l, size_t idx) {{\n\
                 \x20   {opt_get_ct} o;\n\
                 \x20   if (idx >= l->len) {{ {none} return o; }}\n\
                 \x20   {some}\n\
                 \x20   return o;\n\
                 }}",
                none = self.put_none(&opt_get, "o"),
                some = self.put_some(&opt_get, "o", &self.ref_to(elem, "l->data[idx]"))
            )
            .unwrap();
        }

        // bounds-checked index helpers (const and mut), plus pointer+len variants for hoisted buffers
        let swap_body = if self.is_bits(elem) {
            format!("    {{ {ct} _tmp = l->data[i]; l->data[i] = l->data[j]; l->data[j] = _tmp; }}")
        } else {
            format!("    if (i != j) {{ {ct} _tmp = l->data[i]; l->data[i] = l->data[j]; l->data[j] = _tmp; }}")
        };
        let ptr_swap_body = if self.is_bits(elem) {
            format!("    {{ {ct} _tmp = d[i]; d[i] = d[j]; d[j] = _tmp; }}")
        } else {
            format!("    if (i != j) {{ {ct} _tmp = d[i]; d[i] = d[j]; d[j] = _tmp; }}")
        };
        let ptr_get_def = if *elem == Type::Str {
            format!(
                "KR_UNUSED static inline KrOpt_strview kr_ptr_{m}_get(const {ct}* d, size_t len, size_t idx) {{\n\
                 \x20   KrOpt_strview o;\n\
                 \x20   if (idx >= len) {{ o.val.ptr = NULL; {none} return o; }}\n\
                 \x20   {some}\n\
                 \x20   return o;\n\
                 }}\n",
                none = self.put_none(&opt_get, "o"),
                some = self.put_some(&opt_get, "o", "kr_str_as_view(&d[idx])")
            )
        } else if opt_get_npo {
            format!(
                "KR_UNUSED static inline {opt_get_ct} kr_ptr_{m}_get({ct} const* d, size_t len, size_t idx) {{\n\
                 \x20   if (idx >= len) return NULL;\n\
                 \x20   return &d[idx];\n\
                 }}\n"
            )
        } else {
            format!(
                "KR_UNUSED static inline {opt_get_ct} kr_ptr_{m}_get({ct} const* d, size_t len, size_t idx) {{\n\
                 \x20   {opt_get_ct} o;\n\
                 \x20   if (idx >= len) {{ {none} return o; }}\n\
                 \x20   {some}\n\
                 \x20   return o;\n\
                 }}\n",
                none = self.put_none(&opt_get, "o"),
                some = self.put_some(&opt_get, "o", &self.ref_to(elem, "d[idx]"))
            )
        };
        writeln!(
            self.out,
            "KR_UNUSED static inline {ct} const* kr_list_{m}_idx_const(const {list_ct}* l, size_t idx, const KrAt* at) {{\n\
             \x20   if (KR_UNLIKELY(idx >= l->len)) kr_panic_oob(idx, l->len, at);\n\
             \x20   return &l->data[idx];\n\
             }}\n\
             KR_UNUSED static inline {ct} const* kr_view_{m}_at(KrView_{m} v, size_t idx, const KrAt* at) {{\n\
             \x20   if (KR_UNLIKELY(idx >= v.len)) kr_panic_oob(idx, v.len, at);\n\
             \x20   return &v.data[idx];\n\
             }}\n\
             KR_UNUSED static inline {ct}* kr_list_{m}_idx_mut({list_ct}* l, size_t idx, const KrAt* at) {{\n\
             \x20   if (KR_UNLIKELY(idx >= l->len)) kr_panic_oob(idx, l->len, at);\n\
             \x20   return &l->data[idx];\n\
             }}\n\
             KR_UNUSED static inline void kr_list_{m}_swap({list_ct}* l, size_t i, size_t j, const KrAt* at_i, const KrAt* at_j) {{\n\
             \x20   if (KR_UNLIKELY(i >= l->len)) kr_panic_oob(i, l->len, at_i);\n\
             \x20   if (KR_UNLIKELY(j >= l->len)) kr_panic_oob(j, l->len, at_j);\n\
             {swap_body}\n\
             }}\n\
             KR_UNUSED static inline {ct} const* kr_ptr_{m}_idx_const({ct} const* d, size_t len, size_t idx, const KrAt* at) {{\n\
             \x20   if (KR_UNLIKELY(idx >= len)) kr_panic_oob(idx, len, at);\n\
             \x20   return &d[idx];\n\
             }}\n\
             KR_UNUSED static inline {ct}* kr_ptr_{m}_idx_mut({ct}* d, size_t len, size_t idx, const KrAt* at) {{\n\
             \x20   if (KR_UNLIKELY(idx >= len)) kr_panic_oob(idx, len, at);\n\
             \x20   return &d[idx];\n\
             }}\n\
             KR_UNUSED static inline void kr_ptr_{m}_swap({ct}* d, size_t len, size_t i, size_t j, const KrAt* at_i, const KrAt* at_j) {{\n\
             \x20   if (KR_UNLIKELY(i >= len)) kr_panic_oob(i, len, at_i);\n\
             \x20   if (KR_UNLIKELY(j >= len)) kr_panic_oob(j, len, at_j);\n\
             {ptr_swap_body}\n\
             }}\n\
             {ptr_get_def}"
        )
        .unwrap();
    }

    /// The lists, texts and maps that have a `.reserve(n)` in the program.
    fn reserved_types(&self) -> Vec<Type> {
        let mut types: Vec<Type> = Vec::new();
        for inst in self.all_functions().flat_map(|f| &f.blocks).flat_map(|b| &b.insts) {
            if let IrInst::Reserve { ty, .. } = inst
                && !types.contains(ty)
            {
                types.push(ty.clone());
            }
        }
        types
    }

    /// True if the program calls `get_or_insert` of a map with this kind of key.
    fn has_get_or_insert(&self, k: &Type) -> bool {
        self.maps_with_get_or_insert.iter().any(|(key, _)| self.map_keys(key) == self.map_keys(k))
    }

    /// `reserve` for lists and `str`. The one for maps is in `emit_map_key_methods`.
    fn emit_reserve_helpers(&mut self) {
        for ty in self.reserved_types() {
            let (name, data, item, words) = match &ty {
                Type::List(item) => (format!("kr_list_{}", self.mangle(item)), "data", self.c_type(item), r#""item", "items""#),
                Type::Str => ("kr_str".to_string(), "ptr", "uint8_t".to_string(), r#""byte", "bytes""#),
                _ => continue,
            };
            let object = self.c_type(&ty);
            writeln!(
                self.out,
                "KR_UNUSED static inline void {name}_reserve({object}* l, size_t more, const KrAt* at) {{\n\
                 \x20   if (more <= l->cap - l->len) return;\n\
                 \x20   size_t cap = kr_room(l->len, l->cap, more, sizeof({item}), {words}, at);\n\
                 \x20   l->{data} = ({item}*)kr_xrealloc(l->{data}, l->cap * sizeof({item}), cap * sizeof({item}));\n\
                 \x20   l->cap = cap;\n\
                 }}\n"
            )
            .unwrap();
        }
    }

    /// The function for one of the methods in `ListOp`. Only the ones that are used are written out.
    fn emit_list_change(&mut self, op: ListOp, elem: &Type) {
        let m = self.mangle(elem);
        let ct = self.c_type(elem);
        let list = format!("KrList_{m}");
        let opt = self.c_type(&Type::Optional(Box::new(elem.clone())));
        // Makes room for the items of `other`.
        let grow = format!(
            "\x20   if (other.len > SIZE_MAX - l->len) kr_fatal(\"out of memory\");\n\
             \x20   size_t len = l->len + other.len;\n\
             \x20   if (len > l->cap) {{\n\
             \x20       size_t ncap = len > l->cap * 2u ? len : l->cap * 2u;\n\
             \x20       if (ncap > SIZE_MAX / sizeof({ct})) kr_fatal(\"out of memory\");\n\
             \x20       l->data = ({ct}*)kr_xrealloc(l->data, l->cap * sizeof({ct}), ncap * sizeof({ct}));\n\
             \x20       l->cap = ncap;\n\
             \x20   }}\n"
        );
        // For less than 64 bytes, or a few items of one or two bytes, memmove takes up to twice as long as a loop. Without
        // the empty line of assembly, clang makes a call of memmove from the loop.
        let few = match self.layout_of(elem).size {
            0..=3 => 8,
            size => 64usize.div_ceil(size),
        };
        let or_move_few = |start: &str, step: &str| {
            format!(
                "if (l->len - 1 - i < {few}u) {{\n\
                 \x20       for ({start}) {{ {step}; __asm__ volatile(\"\" : : : \"memory\"); }}\n\
                 \x20   }} else"
            )
        };
        let code = match op {
            ListOp::Insert => format!(
                "void kr_list_{m}_insert({list}* l, size_t i, {ct} val, const KrAt* at) {{\n\
                 \x20   if (i > l->len) kr_panic_oob(i, l->len, at);\n\
                 \x20   kr_list_{m}_push(l, val);\n\
                 \x20   if (i + 1 == l->len) return;\n\
                 \x20   {} memmove(&l->data[i] + 1, &l->data[i], (l->len - 1 - i) * sizeof({ct}));\n\
                 \x20   l->data[i] = val;\n\
                 }}",
                or_move_few("size_t k = l->len - 1; k > i; k--", "l->data[k] = l->data[k - 1]")
            ),
            // The item goes to the end first, so `pop` can make the optional.
            ListOp::Remove => format!(
                "{opt} kr_list_{m}_remove({list}* l, size_t i) {{\n\
                 \x20   {list} none = {{ NULL, 0, 0 }};\n\
                 \x20   if (i >= l->len) return kr_list_{m}_pop(&none);\n\
                 \x20   {ct} val = l->data[i];\n\
                 \x20   {} memmove(&l->data[i], &l->data[i] + 1, (l->len - 1 - i) * sizeof({ct}));\n\
                 \x20   l->data[l->len - 1] = val;\n\
                 \x20   return kr_list_{m}_pop(l);\n\
                 }}",
                or_move_few("size_t k = i; k + 1 < l->len; k++", "l->data[k] = l->data[k + 1]")
            ),
            ListOp::Append => format!(
                "void kr_list_{m}_append({list}* l, {list} other) {{\n\
                 {grow}\
                 \x20   if (other.len != 0) memcpy(&l->data[l->len], other.data, other.len * sizeof({ct}));\n\
                 \x20   l->len = len;\n\
                 \x20   if (other.data != NULL) kr_free(other.data, other.cap * sizeof({ct}));\n\
                 }}"
            ),
            // The other list stays as it is, so items with memory of their own are copied one by one.
            ListOp::Extend => {
                let copy = if self.needs_drop(elem) {
                    let item = self.emit_clone_expr(elem, "other.data[i]");
                    format!("for (size_t i = 0; i < other.len; i++) l->data[l->len + i] = {item};")
                } else {
                    format!("if (other.len != 0) memcpy(&l->data[l->len], other.data, other.len * sizeof({ct}));")
                };
                format!(
                    "void kr_list_{m}_extend({list}* l, KrView_{m} other) {{\n\
                     {grow}\
                     \x20   {copy}\n\
                     \x20   l->len = len;\n\
                     }}"
                )
            }
            // The list is short already when the items go away, from the first one to the last.
            ListOp::Truncate | ListOp::Clear => {
                let drop = self.emit_drop_call(elem, "&l->data[i]");
                let drops = drop.map_or(String::new(), |drop| {
                    format!("\x20   for (size_t i = len; i < old; i++) {drop};\n")
                });
                let old = if drops.is_empty() { "" } else { "\x20   size_t old = l->len;\n" };
                format!(
                    "void kr_list_{m}_truncate({list}* l, size_t len) {{\n\
                     \x20   if (len >= l->len) return;\n\
                     {old}\x20   l->len = len;\n\
                     {drops}}}"
                )
            }
            // The list ends in front of them while the items go away, from the first one to the last.
            ListOp::RemoveRange => {
                let drop = self.emit_drop_call(elem, "&l->data[i]");
                let drops = drop.map_or(String::new(), |drop| {
                    format!("\x20   l->len = from;\n\x20   for (size_t i = from; i < to; i++) {drop};\n")
                });
                format!(
                    "void kr_list_{m}_remove_range({list}* l, size_t from, size_t to, const KrAt* at) {{\n\
                     \x20   size_t len = l->len;\n\
                     \x20   if (KR_UNLIKELY(from > to || to > len)) kr_panic_part(from, to, len, at);\n\
                     \x20   if (from == to) return;\n\
                     {drops}\
                     \x20   if (to < len) memmove(&l->data[from], &l->data[to], (len - to) * sizeof({ct}));\n\
                     \x20   l->len = len - (to - from);\n\
                     }}"
                )
            }
            ListOp::Reverse => format!(
                "void kr_list_{m}_reverse({list}* l) {{\n\
                 \x20   for (size_t i = 0; i < l->len / 2; i++) {{\n\
                 \x20       {ct} val = l->data[i];\n\
                 \x20       l->data[i] = l->data[l->len - 1 - i];\n\
                 \x20       l->data[l->len - 1 - i] = val;\n\
                 \x20   }}\n\
                 }}"
            ),
        };
        writeln!(self.out, "KR_UNUSED static inline {code}\n").unwrap();
    }

    fn emit_str_lines_helper(&mut self) {
        let link = self.linkage();
        writeln!(
            self.out,
            "{link}KrList_strview kr_strview_lines(KrStrView s) {{\n\
             \x20   KrList_strview out = kr_list_strview_new();\n\
             \x20   size_t pos = 0;\n\
             \x20   KrStrView line;\n\
             \x20   while (kr_lines_next(s, &pos, &line)) {{\n\
             \x20       kr_list_strview_push(&out, line);\n\
             \x20   }}\n\
             \x20   return out;\n\
             }}\n"
        )
        .unwrap();
    }

    /// The names and types that all functions of one kind of map need.
    fn map_names(&self, k: &Type, v: &Type) -> MapNames {
        let kind = format!("{}__{}", self.mangle(k), self.mangle(v));
        MapNames {
            map: format!("KrMap_{kind}"),
            entry: format!("KrMapEntry_{kind}"),
            prefix: format!("kr_map_{kind}"),
            key: self.c_type(k),
            val: self.c_type(v),
            lookup: self.lookup_type(k),
        }
    }

    /// One type for each kind of key that the maps have. The functions that only need the key and the size of an entry
    /// aren't copied for each kind of value.
    fn map_key_kinds(&self) -> Vec<Type> {
        let mut kinds: Vec<Type> = Vec::new();
        for (k, _) in &self.maps {
            let k = if *k == Type::Str { &Type::StrView } else { k };
            if !kinds.contains(k) {
                kinds.push(k.clone());
            }
        }
        kinds
    }

    /// The start of the names of these functions. A `str` starts with its `&str`, so both have the same ones.
    fn map_keys(&self, k: &Type) -> String {
        format!("kr_keys_{}", self.mangle(if *k == Type::Str { &Type::StrView } else { k }))
    }

    /// True if each search calls a function anyway, for the hash. Then all of the search is in there.
    ///
    /// For other keys, the program looks at the first 8 marks in place, at each `m[key]`. That makes reading faster: 2.7 ns,
    /// and 3.3 ns if all of it is in the function. The price is 76 to 155 bytes of machine code for each place, measured in
    /// two programs with 300 of them: 64,320 and not 41,516 bytes, with 10 functions that read and add entries, and 77,328
    /// and not 30,912, with all of them in `main`.
    fn hash_is_a_call(k: &Type) -> bool {
        k.is_made_of_keys() || matches!(k, Type::Str | Type::StrView | Type::Int(IntType::I128 | IntType::U128))
    }

    fn emit_all_map_key_methods(&mut self) {
        let reserved = self.reserved_types();
        for key in self.map_key_kinds() {
            let reserve = reserved.iter().any(|ty| matches!(ty, Type::Map(k, _) if self.map_keys(k) == self.map_keys(&key)));
            self.emit_map_key_methods(&key, reserve);
        }
    }

    fn emit_map_key_decls(&mut self, k: &Type) {
        let (keys, key) = (self.map_keys(k), self.lookup_type(k));
        let hash = if Self::hash_is_a_call(k) { "" } else { ", uint64_t hash" };
        writeln!(
            self.out,
            "extern KrMapPut {keys}_put(void* map, size_t entry, {key} key);\n\
             extern void {keys}_reserve(void* map, size_t entry, size_t more, const KrAt* at);\n\
             extern size_t {keys}_find(const void* entries, size_t cap, size_t entry, {key} key{hash});"
        )
        .unwrap();
        if self.has_get_or_insert(k) && !Self::hash_is_a_call(k) {
            writeln!(self.out, "extern size_t {keys}_add(void* map, size_t entry, {key} key, uint64_t hash);").unwrap();
        }
    }

    /// The functions that only need the key and the size of an entry. In C they get a map as a `KrMapAny`.
    fn emit_map_key_methods(&mut self, k: &Type, reserve: bool) {
        let link = self.linkage();
        self.emit_made_key(k);
        let (keys, key) = (self.map_keys(k), self.lookup_type(k));
        let hash = self.emit_hash_expr(k, "key", "salt");
        let is_pointer = k.is_made_of_keys();
        let same = if is_pointer { format!("kr_same_{}(found, key)", self.mangle(k)) } else { self.emit_eq_expr(k, "found", "key") };
        // The key of an entry comes first.
        let read = |name: &str, from: &str| match is_pointer {
            true => format!("{name} = ({key})(void const*)({from});"),
            false => format!("memcpy(&{name}, {from}, sizeof({name}));"),
        };
        let (read_found, read_key) = (read("found", "entries + i * entry"), read("key", "from"));
        let (hash_param, find_hash) = if Self::hash_is_a_call(k) {
            ("", format!("    uint64_t salt = kr_map_salt((const uint8_t*)entries + cap * entry, cap);\n    uint64_t hash = {hash};\n"))
        } else {
            (", uint64_t hash", String::new())
        };
        writeln!(
            self.out,
            "KR_UNUSED static inline size_t {keys}_search(const uint8_t* entries, size_t cap, size_t entry, {key} key, uint64_t hash) {{\n\
             \x20   const uint8_t* marks = entries + cap * entry;\n\
             \x20   size_t mask = kr_map_mask(cap);\n\
             \x20   size_t at = kr_map_start(hash, mask);\n\
             \x20   for (size_t step = 8u;; step += 8u) {{\n\
             \x20       uint64_t group = kr_map_group(marks, at);\n\
             \x20       for (uint64_t hits = kr_map_hits(group, hash); hits != 0; hits &= hits - 1u) {{\n\
             \x20           size_t i = at + kr_map_first(hits);\n\
             \x20           {key} found;\n\
             \x20           {read_found}\n\
             \x20           if (KR_LIKELY({same})) return i;\n\
             \x20       }}\n\
             \x20       if (KR_LIKELY(kr_map_empty(group) != 0)) return KR_MAP_NOWHERE;\n\
             \x20       at = (at + step) & mask;\n\
             \x20   }}\n\
             }}\n\
             KR_NOINLINE {link}size_t {keys}_find(const void* entries, size_t cap, size_t entry, {key} key{hash_param}) {{\n\
             {find_hash}\
             \x20   return {keys}_search((const uint8_t*)entries, cap, entry, key, hash);\n\
             }}"
        )
        .unwrap();
        let (new_table, new_is_used) = self.emit_new_table_guard(k);
        // `grow` moves all entries to a new table. If there also is a new key, it gives the slot of the key, which is
        // already marked.
        writeln!(
            self.out,
            "KR_UNUSED KR_NOINLINE static size_t {keys}_grow(void* map, size_t entry, size_t cap, bool add, {key} new_key) {{\n\
             \x20   KrMapAny m = kr_map_read(map);\n\
             \x20   if (m.cap < 8u && cap <= 8u) {{\n\
             \x20       uint64_t hash = 0;\n\
             \x20       if (add) {{\n\
             \x20           {key} key = new_key;\n\
             \x20           uint64_t salt = kr_map_salt(NULL, cap);\n\
             \x20           hash = {hash};\n\
             \x20       }}\n\
             \x20       uint8_t* marks = cap == 0 ? kr_map_begin(map, entry) : kr_map_widen(map, entry, cap, add);\n\
             \x20       if (add) kr_map_mark(marks, cap, m.len, hash);\n\
             \x20       return m.len;\n\
             \x20   }}\n\
             \x20   uint8_t* entries = (uint8_t*)kr_map_table(cap, entry);\n\
             {new_table}\
             \x20   uint8_t* marks = entries + cap * entry;\n\
             \x20   uint64_t salt = kr_map_salt(marks, cap);\n\
             \x20   uint64_t counts = 0;\n\
             \x20   KrMapLoop loop = {{ 0, 0 }};\n\
             \x20   while (true) {{\n\
             \x20       bool more = kr_map_go(m.entries, entry, m.cap, &loop);\n\
             \x20       const uint8_t* from = NULL;\n\
             \x20       size_t to = KR_MAP_NOWHERE;\n\
             \x20       {key} key = new_key;\n\
             \x20       if (more) {{\n\
             \x20           from = (const uint8_t*)m.entries + kr_map_at(loop) * entry;\n\
             \x20           {read_key}\n\
             \x20       }}\n\
             \x20       if (more || add) {{\n\
             \x20           uint64_t hash = {hash};\n\
             \x20           to = kr_map_place_next(marks, cap, hash, &counts);\n\
             \x20           marks[to] = (uint8_t)(hash >> 57);\n\
             \x20       }}\n\
             \x20       if (!more) {{\n\
             {new_is_used}\
             \x20           kr_map_free(m.entries, m.cap, entry);\n\
             \x20           kr_map_write(map, offsetof(KrMapAny, cap), cap);\n\
             \x20           kr_map_write(map, offsetof(KrMapAny, len), m.len + add);\n\
             \x20           kr_map_write(map, offsetof(KrMapAny, left), kr_map_room(cap) - m.len - add);\n\
             \x20           memcpy(map, &entries, sizeof(entries));\n\
             \x20           return to;\n\
             \x20       }}\n\
             \x20       kr_map_move(entries + to * entry, from, entry);\n\
             \x20   }}\n\
             }}\n\
             KR_NOINLINE {link}KrMapPut {keys}_put(void* map, size_t entry, {key} key) {{\n\
             \x20   KrMapAny m = kr_map_read(map);\n\
             \x20   if (KR_LIKELY(m.cap != 0)) {{\n\
             \x20       uint8_t* marks = (uint8_t*)m.entries + m.cap * entry;\n\
             \x20       uint64_t salt = kr_map_salt(marks, m.cap);\n\
             \x20       uint64_t hash = {hash};\n\
             \x20       size_t i = {keys}_search((const uint8_t*)m.entries, m.cap, entry, key, hash);\n\
             \x20       if (i != KR_MAP_NOWHERE) return (KrMapPut){{ i, true }};\n\
             \x20       i = kr_map_take(marks, m.cap, hash, &m.left);\n\
             \x20       if (KR_LIKELY(i != KR_MAP_NOWHERE)) {{\n\
             \x20           kr_map_write(map, offsetof(KrMapAny, len), m.len + 1u);\n\
             \x20           kr_map_write(map, offsetof(KrMapAny, left), m.left);\n\
             \x20           return (KrMapPut){{ i, false }};\n\
             \x20       }}\n\
             \x20   }}\n\
             \x20   return (KrMapPut){{ {keys}_grow(map, entry, kr_map_grown(m.cap, m.len, entry), true, key), false }};\n\
             }}"
        )
        .unwrap();
        if self.has_get_or_insert(k) && !Self::hash_is_a_call(k) {
            // Takes a slot for a key that isn't in the map.
            writeln!(
                self.out,
                "KR_NOINLINE {link}size_t {keys}_add(void* map, size_t entry, {key} key, uint64_t hash) {{\n\
                 \x20   KrMapAny m = kr_map_read(map);\n\
                 \x20   if (KR_LIKELY(m.cap != 0)) {{\n\
                 \x20       size_t i = kr_map_take((uint8_t*)m.entries + m.cap * entry, m.cap, hash, &m.left);\n\
                 \x20       if (KR_LIKELY(i != KR_MAP_NOWHERE)) {{\n\
                 \x20           kr_map_write(map, offsetof(KrMapAny, len), m.len + 1u);\n\
                 \x20           kr_map_write(map, offsetof(KrMapAny, left), m.left);\n\
                 \x20           return i;\n\
                 \x20       }}\n\
                 \x20   }}\n\
                 \x20   return {keys}_grow(map, entry, kr_map_grown(m.cap, m.len, entry), true, key);\n\
                 }}"
            )
            .unwrap();
        }
        if reserve {
            let none = if is_pointer { "none = NULL;" } else { "none;\n    memset(&none, 0, sizeof(none));" };
            writeln!(
                self.out,
                "KR_NOINLINE {link}void {keys}_reserve(void* map, size_t entry, size_t more, const KrAt* at) {{\n\
                 \x20   KrMapAny m = kr_map_read(map);\n\
                 \x20   if (more <= m.left) return;\n\
                 \x20   {key} {none}\n\
                 \x20   {keys}_grow(map, entry, kr_map_cap_for(&m, entry, more, at), false, none);\n\
                 }}"
            )
            .unwrap();
        }
    }

    fn emit_map_method_decls(&mut self, k: &Type, v: &Type) {
        let MapNames { map, prefix, key, val, lookup, .. } = self.map_names(k, v);
        let removed = self.c_type(&Type::Optional(Box::new(v.clone())));
        writeln!(
            self.out,
            "extern void {prefix}_set({map}* m, {key} key, {val} val);\n\
             extern {removed} {prefix}_remove({map}* m, {lookup} key);"
        )
        .unwrap();
    }

    /// True for a struct without fields. A map doesn't store such a value, so a `Set` only stores its keys.
    fn has_nothing(&self, ty: &Type) -> bool {
        matches!(ty, Type::Struct(name) if self.structs_by_name.get(name).is_some_and(|s| s.fields.is_empty()))
    }

    /// The value of an entry in C. If the entries don't have one, all of them share one that nobody writes.
    fn entry_val(&self, k: &Type, v: &Type, entry: &str) -> String {
        if self.has_nothing(v) { format!("{}_nothing", self.map_names(k, v).prefix) } else { format!("{entry}.val") }
    }

    /// Whether a `Set` takes the new one of two equal values of type `k` and frees the old one. Nobody can tell them apart if
    /// all of a value counts and there is no pointer in it, which `same_place` could ask for. The blocks that this frees are
    /// the next ones to be used. The old values often lie in memory in the order in which the set was filled, and the new ones
    /// at random, if their blocks come from a set that ended. So this keeps a program that fills large sets of texts again and
    /// again from getting slower. Without anything to free, it would only be work.
    fn set_takes_new(&self, k: &Type, v: &Type) -> bool {
        let types = self.registry;
        let own_rule = !types.by_key(k).is_empty() || types.compares_by_function(k);
        self.has_nothing(v) && self.needs_drop(k) && !own_rule && !types.contains_borrow(k)
    }

    /// `m.get_or_insert(key, value)`. A new key isn't hashed or searched again: one call does both, or the search in place
    /// also gives the hash. A `str` key comes as a `&str`, and `own` has it too if the map can keep it. Otherwise a new one is
    /// copied.
    fn emit_map_get_or_insert(&mut self, k: &Type, v: &Type) {
        let MapNames { map, entry, prefix, val, lookup, .. } = self.map_names(k, v);
        let keys = self.map_keys(k);
        let entry_val = self.entry_val(k, v, "m->entries[slot]");
        let set_val = if self.has_nothing(v) { "(void)val;".to_string() } else { format!("{entry_val} = val;") };
        let (find, is_new) = if Self::hash_is_a_call(k) {
            let put = format!("KrMapPut put = {keys}_put(m, sizeof({entry}), key);\n    size_t slot = put.slot;");
            (put, "!put.old")
        } else {
            // The first group of slots is searched in place, like in `_find`.
            let hash = self.emit_hash_expr(k, "key", "kr_map_salt(m->entries + m->cap, m->cap)");
            let is_it = self.emit_eq_expr(k, "m->entries[i].key", "key");
            let search = format!(
                "size_t slot = KR_MAP_NOWHERE;\n\
                 \x20   uint64_t hash = 0;\n\
                 \x20   if (KR_LIKELY(m->cap != 0)) {{\n\
                 \x20       hash = {hash};\n\
                 \x20       size_t at = kr_map_start(hash, kr_map_mask(m->cap));\n\
                 \x20       uint64_t group = kr_map_group((const uint8_t*)(m->entries + m->cap), at);\n\
                 \x20       uint64_t hits = kr_map_hits(group, hash);\n\
                 \x20       size_t i = hits != 0 ? at + kr_map_first(hits) : KR_MAP_NOWHERE;\n\
                 \x20       if (KR_LIKELY(hits != 0 ? {is_it} : kr_map_empty(group) != 0)) slot = i;\n\
                 \x20       else slot = {keys}_find(m->entries, m->cap, sizeof({entry}), key, hash);\n\
                 \x20   }}\n\
                 \x20   bool is_new = slot == KR_MAP_NOWHERE;\n\
                 \x20   if (KR_UNLIKELY(is_new)) slot = {keys}_add(m, sizeof({entry}), key, hash);"
            );
            (search, "is_new")
        };
        // The key that isn't needed is in `own` afterwards.
        let swap = match self.set_takes_new(k, v) {
            true => format!("{} old = m->entries[slot].key; m->entries[slot].key = *own; *own = old; ", self.c_type(k)),
            false => String::new(),
        };
        let (own, store_key, drop_key) = match k {
            Type::Str => (
                ", KrStr* own",
                "own != NULL ? *own : kr_str_from_view(key)",
                format!("        if (own != NULL) {{ {swap}kr_str_drop(own); }}\n"),
            ),
            k if k.is_made_of_keys() => {
                let drop = self.emit_drop_call(k, "own").map(|drop| format!("        {swap}{drop};\n"));
                (", KEY* own", "*key", drop.unwrap_or_else(|| "        (void)own;\n".to_string()))
            }
            _ => ("", "key", String::new()),
        };
        let own = own.replace("KEY", &self.c_type(k));
        let drop_val = self.emit_drop_call(v, "&val").map(|drop| format!("        {drop};\n")).unwrap_or_default();
        let drop = match format!("{drop_key}{drop_val}") {
            none if none.is_empty() => none,
            drop => format!(" else {{\n{drop}    }}"),
        };
        writeln!(
            self.out,
            "KR_UNUSED static inline {val}* {prefix}_get_or_insert({map}* m, {lookup} key{own}, {val} val) {{\n\
             \x20   {find}\n\
             \x20   if (KR_UNLIKELY({is_new})) {{\n\
             \x20       m->entries[slot].key = {store_key};\n\
             \x20       {set_val}\n\
             \x20   }}{drop}\n\
             \x20   return &{entry_val};\n\
             }}"
        )
        .unwrap();
    }

    /// The small functions of a map.
    fn emit_map_lookups(&mut self, k: &Type, v: &Type) {
        let MapNames { map, entry, prefix, val, lookup, .. } = self.map_names(k, v);
        let keys = self.map_keys(k);
        let entry_val = self.entry_val(k, v, "m->entries[i]");
        if self.has_nothing(v) {
            writeln!(self.out, "KR_UNUSED static {val} {prefix}_nothing;").unwrap();
        }
        // Most searches end in the first group of slots, so only that part is copied to each place that uses a map.
        let find = if Self::hash_is_a_call(k) {
            format!("    return {keys}_find(m->entries, m->cap, sizeof({entry}), key);")
        } else {
            let hash = self.emit_hash_expr(k, "key", "kr_map_salt(m->entries + m->cap, m->cap)");
            let is_lookup = self.emit_eq_expr(k, "m->entries[i].key", "key");
            format!(
                "    uint64_t hash = {hash};\n\
             \x20   size_t at = kr_map_start(hash, kr_map_mask(m->cap));\n\
             \x20   uint64_t group = kr_map_group((const uint8_t*)(m->entries + m->cap), at);\n\
             \x20   uint64_t hits = kr_map_hits(group, hash);\n\
             \x20   if (hits != 0) {{\n\
             \x20       size_t i = at + kr_map_first(hits);\n\
             \x20       if (KR_LIKELY({is_lookup})) return i;\n\
             \x20   }} else if (KR_LIKELY(kr_map_empty(group) != 0)) {{\n\
             \x20       return KR_MAP_NOWHERE;\n\
             \x20   }}\n\
             \x20   return {keys}_find(m->entries, m->cap, sizeof({entry}), key, hash);"
            )
        };
        writeln!(
            self.out,
            "KR_UNUSED static inline size_t {prefix}_find(const {map}* m, {lookup} key) {{\n\
             \x20   if (m->len == 0) return KR_MAP_NOWHERE;\n\
             {find}\n\
             }}"
        )
        .unwrap();
        let got = Type::Optional(Box::new(Type::make_ref(false, v.clone())));
        let got_ct = self.c_type(&got);
        let get = if is_nullable_pointer(&got) {
            format!("    return i == KR_MAP_NOWHERE ? NULL : &{entry_val};")
        } else {
            let value = match v {
                Type::Str => "kr_str_as_view(&m->entries[i].val)".to_string(),
                _ => self.ref_to(v, &entry_val),
            };
            format!(
                "    {got_ct} o;\n\
                 \x20   if (i != KR_MAP_NOWHERE) {{ {some} }} else {{ {none} }}\n\
                 \x20   return o;",
                none = self.put_none(&got, "o"),
                some = self.put_some(&got, "o", &value)
            )
        };
        writeln!(
            self.out,
            "KR_UNUSED static inline {map} {prefix}_new(void) {{\n\
             \x20   {map} m = {{ NULL, 0, 0, 0 }};\n\
             \x20   return m;\n\
             }}\n\
             KR_UNUSED static inline bool {prefix}_contains(const {map}* m, {lookup} key) {{\n\
             \x20   return {prefix}_find(m, key) != KR_MAP_NOWHERE;\n\
             }}\n\
             KR_UNUSED static inline {got_ct} {prefix}_get(const {map}* m, {lookup} key) {{\n\
             \x20   size_t i = {prefix}_find(m, key);\n\
             {get}\n\
             }}\n\
             KR_UNUSED static inline {val}* {prefix}_idx_mut({map}* m, {lookup} key, const KrAt* at) {{\n\
             \x20   size_t i = {prefix}_find(m, key);\n\
             \x20   if (KR_UNLIKELY(i == KR_MAP_NOWHERE)) kr_panic_at(\"{NO_KEY}\", at);\n\
             \x20   return &{entry_val};\n\
             }}\n\
             KR_UNUSED static inline {val} const* {prefix}_idx_const(const {map}* m, {lookup} key, const KrAt* at) {{\n\
             \x20   size_t i = {prefix}_find(m, key);\n\
             \x20   if (KR_UNLIKELY(i == KR_MAP_NOWHERE)) kr_panic_at(\"map key not found\", at);\n\
             \x20   return &{entry_val};\n\
             }}"
        )
        .unwrap();
        if self.maps_with_get_or_insert.contains(&(k.clone(), v.clone())) {
            self.emit_map_get_or_insert(k, v);
        }
    }

    fn emit_map_methods(&mut self, k: &Type, v: &Type) {
        let link = self.linkage();
        let MapNames { map, entry, prefix, key, val, lookup } = self.map_names(k, v);
        let keys = self.map_keys(k);
        let key_view = match k {
            Type::Str => "kr_str_as_view(&key)",
            k if k.is_made_of_keys() => "&key",
            _ => "key",
        };
        let drop_key = self.emit_drop_call(k, "&m->entries[i].key").map(|c| format!("{c}; ")).unwrap_or_default();
        let entry_val = self.entry_val(k, v, "m->entries[i]");
        let set_val = if self.has_nothing(v) { "(void)val;".to_string() } else { "m->entries[i].val = val;".to_string() };
        let drop_val = self.emit_drop_call(v, &format!("&{entry_val}")).map(|c| format!("{c}; ")).unwrap_or_default();
        let drop_old = if drop_key.is_empty() && drop_val.is_empty() {
            String::new()
        } else {
            format!("    if (put.old) {{ {drop_key}{drop_val}}}\n")
        };

        writeln!(
            self.out,
            "{link}void {prefix}_set({map}* m, {key} key, {val} val) {{\n\
             \x20   KrMapPut put = {keys}_put(m, sizeof({entry}), {key_view});\n\
             \x20   size_t i = put.slot;\n\
             {drop_old}\
             \x20   m->entries[i].key = key;\n\
             \x20   {set_val}\n\
             }}"
        )
        .unwrap();

        // If its group has an empty slot, no search goes on after the group. Then the slot can be empty again too.
        let removed = Type::Optional(Box::new(v.clone()));
        let removed_ct = self.c_type(&removed);
        let (nothing, value) = if is_nullable_pointer(&removed) {
            ("return NULL;".to_string(), format!("    return {entry_val};"))
        } else if self.is_opt_boxed(&removed) {
            (
                "return NULL;".to_string(),
                format!(
                    "    {val}* box = ({val}*)kr_xmalloc(sizeof({val}));\n\
                     \x20   *box = {entry_val};\n\
                     \x20   return box;"
                ),
            )
        } else {
            (
                format!("{{ {removed_ct} none; {} return none; }}", self.put_none(&removed, "none")),
                format!(
                    "    {removed_ct} o;\n\
                     \x20   {}\n\
                     \x20   return o;",
                    self.put_some(&removed, "o", &entry_val)
                ),
            )
        };
        writeln!(
            self.out,
            "{link}{removed_ct} {prefix}_remove({map}* m, {lookup} key) {{\n\
             \x20   size_t i = {prefix}_find(m, key);\n\
             \x20   if (i == KR_MAP_NOWHERE) {nothing}\n\
             \x20   uint8_t* marks = (uint8_t*)(m->entries + m->cap);\n\
             \x20   if (KR_LIKELY(kr_map_empty(kr_map_group(marks, i & ~(size_t)7)) != 0)) {{\n\
             \x20       marks[i] = KR_MAP_EMPTY;\n\
             \x20       m->left++;\n\
             \x20   }} else {{\n\
             \x20       marks[i] = KR_MAP_REMOVED;\n\
             \x20   }}\n\
             \x20   m->len--;\n\
             \x20   {drop_key}\n\
             {value}\n\
             }}\n"
        )
        .unwrap();
    }

    fn direct_scc_of(&self, ty: &Type) -> Option<usize> {
        match ty {
            Type::Struct(n) | Type::Enum(n) => self.registry.owned_scc_id.get(n).copied(),
            Type::List(inner) | Type::Optional(inner) => self.direct_scc_of(inner),
            Type::Array(inner, len) => {
                if *len > 0 {
                    self.direct_scc_of(inner)
                } else {
                    None
                }
            }
            Type::Map(_, v) => self.direct_scc_of(v),
            _ => None,
        }
    }

    fn emit_recursive_scc_helpers(&mut self) -> SccEmitted {
        let mut emitted = SccEmitted::default();
        let num_sccs = self.registry.owned_sccs.len();
        for scc_id in 0..num_sccs {
            let scc_types: Vec<Type> = self
                .all_value_types
                .iter()
                .filter(|ty| self.direct_scc_of(ty) == Some(scc_id))
                .cloned()
                .collect();
            if scc_types.is_empty() {
                continue;
            }
            self.emit_scc_drop(scc_id, &scc_types, &mut emitted.drop_emitted);
            let can_clone_scc = self.registry.owned_sccs[scc_id].iter().all(|name| {
                if self.structs_by_name.contains_key(name) {
                    self.registry.can_explicit_copy(&Type::Struct(name.clone()))
                } else {
                    self.registry.can_explicit_copy(&Type::Enum(name.clone()))
                }
            });
            if can_clone_scc {
                self.emit_scc_clone(scc_id, &scc_types, &mut emitted.clone_emitted);
            }
            self.emit_scc_eq(scc_id, &scc_types, &mut emitted.eq_emitted);
        }
        emitted
    }

    /// Checks whether SCC `scc_id` qualifies for Tier 1 zero-allocation intrusive box drop:
    /// a single named struct or enum whose ONLY recursive fields are direct boxed self-pointers
    /// (`T?` for struct/enum, or boxed enum payload `T`). Returns `Some((ty, max_children))`.
    fn check_tier1_drop(&self, scc_id: usize) -> Option<(Type, usize)> {
        let members = &self.registry.owned_sccs[scc_id];
        if members.len() != 1 {
            return None;
        }
        let name = &members[0];
        if let Some(&s) = self.structs_by_name.get(name) {
            let self_ty = Type::Struct(name.clone());
            let opt_self = Type::Optional(Box::new(self_ty.clone()));
            if !self.is_opt_boxed(&opt_self) {
                return None;
            }
            let mut rec_count = 0usize;
            for (_, fty) in &s.fields {
                if self.direct_scc_of(fty) == Some(scc_id) {
                    if *fty == opt_self {
                        rec_count += 1;
                    } else {
                        return None;
                    }
                }
            }
            if rec_count == 0 {
                return None;
            }
            Some((self_ty, rec_count))
        } else if let Some(&e) = self.enums_by_name.get(name) {
            let self_ty = Type::Enum(name.clone());
            let opt_self = Type::Optional(Box::new(self_ty.clone()));
            let mut max_ch = 0usize;
            for var in &e.variants {
                let mut ch = 0usize;
                for (_, fty) in &var.fields {
                    if self.direct_scc_of(fty) == Some(scc_id) {
                        if (*fty == self_ty && self.registry.is_boxed_enum_field(name, fty))
                            || (*fty == opt_self && self.is_opt_boxed(&opt_self))
                        {
                            ch += 1;
                        } else {
                            return None;
                        }
                    }
                }
                max_ch = max_ch.max(ch);
            }
            if max_ch == 0 {
                return None;
            }
            Some((self_ty, max_ch))
        } else {
            None
        }
    }

    fn emit_tier1_extract_body(&mut self, self_ty: &Type, scc_id: usize, ptr_var: &str, max_ch: usize) {
        let ct = self.c_type(self_ty);
        match self_ty {
            Type::Struct(name) => {
                if let Some(&s) = self.structs_by_name.get(name) {
                    for (fname, fty) in &s.fields {
                        if self.direct_scc_of(fty) == Some(scc_id) {
                            if max_ch == 1 {
                                writeln!(self.out, "        _next = {ptr_var}->f_{fname};").unwrap();
                            } else {
                                writeln!(
                                    self.out,
                                    "        if ({ptr_var}->f_{fname} != NULL) _ch[_nch++] = {ptr_var}->f_{fname};"
                                )
                                .unwrap();
                            }
                            writeln!(self.out, "        {ptr_var}->f_{fname} = NULL;").unwrap();
                        } else if let Some(dc) =
                            self.emit_drop_call(fty, &format!("&{ptr_var}->f_{fname}"))
                        {
                            writeln!(self.out, "        {dc};").unwrap();
                        }
                    }
                }
            }
            Type::Enum(name) => {
                if let Some(&e) = self.enums_by_name.get(name) {
                    writeln!(self.out, "        switch ({}) {{", self.tag(name, &format!("(*{ptr_var})"))).unwrap();
                    for (vidx, var) in e.variants.iter().enumerate() {
                        let mut lines: Vec<String> = Vec::new();
                        for (fidx, (_, fty)) in var.fields.iter().enumerate() {
                            if self.direct_scc_of(fty) == Some(scc_id) {
                                if max_ch == 1 {
                                    lines.push(format!("_next = {ptr_var}->u.c{vidx}.f{fidx};"));
                                } else {
                                    lines.push(format!(
                                        "if ({ptr_var}->u.c{vidx}.f{fidx} != NULL) _ch[_nch++] = {ptr_var}->u.c{vidx}.f{fidx};"
                                    ));
                                }
                                lines.push(format!("{ptr_var}->u.c{vidx}.f{fidx} = NULL;"));
                            } else if let Some(dc) =
                                self.emit_drop_call(fty, &format!("&{ptr_var}->u.c{vidx}.f{fidx}"))
                            {
                                lines.push(format!("{dc};"));
                            }
                        }
                        if !lines.is_empty() {
                            writeln!(self.out, "            case {vidx}:").unwrap();
                            for l in lines {
                                writeln!(self.out, "                {l}").unwrap();
                            }
                            writeln!(self.out, "                break;").unwrap();
                        }
                    }
                    writeln!(self.out, "            default: break;").unwrap();
                    writeln!(self.out, "        }}").unwrap();
                }
            }
            _ => {
                let _ = ct;
            }
        }
    }

    fn emit_scc_drop(
        &mut self,
        scc_id: usize,
        scc_types: &[Type],
        drop_emitted: &mut HashSet<Type>,
    ) {
        // Tier 1: zero-allocation intrusive box drop for pure single-type boxed SCCs.
        if let Some((self_ty, max_ch)) = self.check_tier1_drop(scc_id) {
            let ct = self.c_type(&self_ty);
            let m = self.mangle(&self_ty);
            let opt_ty = Type::Optional(Box::new(self_ty.clone()));
            let opt_m = self.mangle(&opt_ty);
            let opt_ct = self.c_type(&opt_ty);

            if max_ch == 1 {
                writeln!(
                    self.out,
                    "KR_UNUSED static void kr_scc{scc_id}_drop_box({ct}* cur) {{\n\
                     \x20   while (cur != NULL) {{\n\
                     \x20       {ct}* _next = NULL;"
                )
                .unwrap();
                self.emit_tier1_extract_body(&self_ty, scc_id, "cur", 1);
                writeln!(
                    self.out,
                    "        kr_free(cur, sizeof({ct}));\n\
                     \x20       cur = _next;\n\
                     \x20   }}\n\
                     }}"
                )
                .unwrap();
            } else {
                let rem_n = max_ch - 1;
                writeln!(
                    self.out,
                    "typedef struct KrDF_scc{scc_id} {{\n\
                     \x20   struct KrDF_scc{scc_id}* next;\n\
                     \x20   {ct}* rem[{rem_n}];\n\
                     }} KrDF_scc{scc_id};\n\
                     _Static_assert(sizeof(KrDF_scc{scc_id}) <= sizeof({ct}), \"intrusive drop frame fits\");\n\
                     KR_UNUSED static void kr_scc{scc_id}_drop_box({ct}* cur) {{\n\
                     \x20   KrDF_scc{scc_id}* head = NULL;\n\
                     \x20   while (cur != NULL) {{\n\
                     \x20       {ct}* _ch[{max_ch}];\n\
                     \x20       size_t _nch = 0;"
                )
                .unwrap();
                self.emit_tier1_extract_body(&self_ty, scc_id, "cur", max_ch);
                writeln!(
                    self.out,
                    "        if (_nch == 0) {{\n\
                     \x20           kr_free(cur, sizeof({ct}));\n\
                     \x20           cur = NULL;\n\
                     \x20           while (head != NULL) {{\n\
                     \x20               KrDF_scc{scc_id} fr;\n\
                     \x20               memcpy(&fr, head, sizeof(fr));\n\
                     \x20               size_t found = (size_t)-1;\n\
                     \x20               for (size_t i = 0; i < {rem_n}u; i++) {{\n\
                     \x20                   if (fr.rem[i] != NULL) {{ found = i; break; }}\n\
                     \x20               }}\n\
                     \x20               if (found != (size_t)-1) {{\n\
                     \x20                   cur = fr.rem[found];\n\
                     \x20                   fr.rem[found] = NULL;\n\
                     \x20                   bool more = false;\n\
                     \x20                   for (size_t i = found + 1u; i < {rem_n}u; i++) {{\n\
                     \x20                       if (fr.rem[i] != NULL) {{ more = true; break; }}\n\
                     \x20                   }}\n\
                     \x20                   if (more) {{\n\
                     \x20                       memcpy(head, &fr, sizeof(fr));\n\
                     \x20                   }} else {{\n\
                     \x20                       KrDF_scc{scc_id}* done = head;\n\
                     \x20                       head = fr.next;\n\
                     \x20                       kr_free(done, sizeof({ct}));\n\
                     \x20                   }}\n\
                     \x20                   break;\n\
                     \x20               }} else {{\n\
                     \x20                   KrDF_scc{scc_id}* done = head;\n\
                     \x20                   head = fr.next;\n\
                     \x20                   kr_free(done, sizeof({ct}));\n\
                     \x20               }}\n\
                     \x20           }}\n\
                     \x20       }} else if (_nch == 1) {{\n\
                     \x20           kr_free(cur, sizeof({ct}));\n\
                     \x20           cur = _ch[0];\n\
                     \x20       }} else {{\n\
                     \x20           KrDF_scc{scc_id} fr;\n\
                     \x20           fr.next = head;\n\
                     \x20           for (size_t i = 0; i < {rem_n}u; i++) {{\n\
                     \x20               fr.rem[i] = (i + 1u < _nch) ? _ch[i + 1u] : NULL;\n\
                     \x20           }}\n\
                     \x20           memcpy(cur, &fr, sizeof(fr));\n\
                     \x20           head = (KrDF_scc{scc_id}*)cur;\n\
                     \x20           cur = _ch[0];\n\
                     \x20       }}\n\
                     \x20   }}\n\
                     }}"
                )
                .unwrap();
            }

            // Entry point for value `T`
            let link = self.linkage();
            writeln!(self.out, "{link}void kr_drop_{m}({ct}* v) {{").unwrap();
            if max_ch == 1 {
                writeln!(self.out, "    {ct}* _next = NULL;").unwrap();
                self.emit_tier1_extract_body(&self_ty, scc_id, "v", 1);
                writeln!(self.out, "    if (_next != NULL) kr_scc{scc_id}_drop_box(_next);").unwrap();
            } else {
                writeln!(self.out, "    {ct}* _ch[{max_ch}];\n    size_t _nch = 0;").unwrap();
                self.emit_tier1_extract_body(&self_ty, scc_id, "v", max_ch);
                writeln!(
                    self.out,
                    "    for (size_t i = 0; i < _nch; i++) kr_scc{scc_id}_drop_box(_ch[i]);"
                )
                .unwrap();
            }
            writeln!(self.out, "}}").unwrap();
            drop_emitted.insert(self_ty.clone());

            // Entry point for boxed `T?` if present in `all_value_types`
            if self.all_value_set.contains(&opt_ty) {
                writeln!(
                    self.out,
                    "{link}void kr_drop_{opt_m}({opt_ct}* v) {{\n\
                     \x20   if (*v != NULL) {{ kr_scc{scc_id}_drop_box(*v); *v = NULL; }}\n\
                     }}"
                )
                .unwrap();
                drop_emitted.insert(opt_ty);
            }
            return;
        }

        // Tier 3: General stack-safe iterative worklist drop for any SCC shape (lists, maps,
        // mutual structs/enums, arrays of optionals, mixed routes).
        // Every worklist item is a fixed 40-byte heap-edge descriptor (Box / ListSlice / MapSlice).
        let mut box_types: Vec<Type> = Vec::new();
        let mut box_idx: HashMap<Type, usize> = HashMap::new();
        let mut list_elems: Vec<Type> = Vec::new();
        let mut list_idx: HashMap<Type, usize> = HashMap::new();
        let mut map_kvs: Vec<(Type, Type)> = Vec::new();
        let mut map_idx: HashMap<(Type, Type), usize> = HashMap::new();

        let mut add_box = |ty: &Type| {
            if !box_idx.contains_key(ty) {
                let id = box_types.len();
                box_idx.insert(ty.clone(), id);
                box_types.push(ty.clone());
            }
        };
        for ty in scc_types {
            match ty {
                Type::Optional(inner) if self.is_opt_boxed(ty) => add_box(inner),
                Type::Enum(name) => {
                    if let Some(&e) = self.enums_by_name.get(name) {
                        for var in &e.variants {
                            for (_, fty) in &var.fields {
                                if self.registry.is_boxed_enum_field(name, fty) {
                                    add_box(fty);
                                }
                            }
                        }
                    }
                }
                Type::List(elem) => {
                    if !list_idx.contains_key(elem.as_ref()) {
                        let id = list_elems.len();
                        list_idx.insert((**elem).clone(), id);
                        list_elems.push((**elem).clone());
                    }
                }
                Type::Map(k, v) => {
                    let kv = ((**k).clone(), (**v).clone());
                    if !map_idx.contains_key(&kv) {
                        let id = map_kvs.len();
                        map_idx.insert(kv.clone(), id);
                        map_kvs.push(kv);
                    }
                }
                _ => {}
            }
        }

        // Assign contiguous tag numbers: boxes [0..B), lists [B..B+L), maps [B+L..B+L+M)
        let b_off = 0usize;
        let l_off = box_types.len();
        let m_off = l_off + list_elems.len();

        // Worklist struct + stack helper
        writeln!(
            self.out,
            "typedef struct {{\n\
             \x20   uint32_t kind;\n\
             \x20   union {{\n\
             \x20       void* box_ptr;\n\
             \x20       struct {{ void* data; size_t idx; size_t len; size_t cap; }} list;\n\
             \x20       struct {{ void* entries; size_t idx; size_t cap; }} map;\n\
             \x20   }} u;\n\
             }} KrDW_scc{scc_id};\n\
             typedef struct {{\n\
             \x20   KrDW_scc{scc_id} inline_buf[{ON_STACK}];\n\
             \x20   KrDW_scc{scc_id}* buf;\n\
             \x20   size_t len;\n\
             \x20   size_t cap;\n\
             \x20   uint32_t near; /* so many more levels are dropped by a call in a call */\n\
             }} KrDStk_scc{scc_id};\n\
             KR_UNUSED static inline void kr_dstk{scc_id}_push(KrDStk_scc{scc_id}* s, KrDW_scc{scc_id} item) {{\n\
             \x20   if (s->len == s->cap) {{\n\
             \x20       size_t ncap = s->cap * 2u;\n\
             \x20       if (ncap > SIZE_MAX / sizeof(KrDW_scc{scc_id})) kr_fatal(\"out of memory\");\n\
             \x20       if (s->buf == s->inline_buf) {{\n\
             \x20           KrDW_scc{scc_id}* nb = (KrDW_scc{scc_id}*)kr_xmalloc(ncap * sizeof(KrDW_scc{scc_id}));\n\
             \x20           memcpy(nb, s->inline_buf, s->len * sizeof(KrDW_scc{scc_id}));\n\
             \x20           s->buf = nb;\n\
             \x20       }} else {{\n\
             \x20           s->buf = (KrDW_scc{scc_id}*)kr_xrealloc(s->buf, s->cap * sizeof(KrDW_scc{scc_id}), ncap * sizeof(KrDW_scc{scc_id}));\n\
             \x20       }}\n\
             \x20       s->cap = ncap;\n\
             \x20   }}\n\
             \x20   s->buf[s->len++] = item;\n\
             }}\n\
             KR_UNUSED static inline void kr_dstk{scc_id}_push_box(KrDStk_scc{scc_id}* s, uint32_t kind, void* ptr) {{\n\
             \x20   KrDW_scc{scc_id} it; it.kind = kind; it.u.box_ptr = ptr; kr_dstk{scc_id}_push(s, it);\n\
             }}\n\
             KR_UNUSED static inline void kr_dstk{scc_id}_push_list(KrDStk_scc{scc_id}* s, uint32_t kind, void* data, size_t idx, size_t len, size_t cap) {{\n\
             \x20   KrDW_scc{scc_id} it; it.kind = kind; it.u.list.data = data; it.u.list.idx = idx; it.u.list.len = len; it.u.list.cap = cap; kr_dstk{scc_id}_push(s, it);\n\
             }}\n\
             KR_UNUSED static inline void kr_dstk{scc_id}_push_map(KrDStk_scc{scc_id}* s, uint32_t kind, void* entries, size_t idx, size_t cap) {{\n\
             \x20   KrDW_scc{scc_id} it; it.kind = kind; it.u.map.entries = entries; it.u.map.idx = idx; it.u.map.cap = cap; kr_dstk{scc_id}_push(s, it);\n\
             }}"
        )
        .unwrap();

        // Forward-declare acyclic inline expanders for all Struct/Enum members of this SCC
        let members = self.registry.owned_sccs[scc_id].clone();
        for name in &members {
            let ty = if self.structs_by_name.contains_key(name) {
                Type::Struct(name.clone())
            } else {
                Type::Enum(name.clone())
            };
            let m = self.mangle(&ty);
            let ct = self.c_type(&ty);
            writeln!(
                self.out,
                "KR_UNUSED static void kr_scc{scc_id}_dexp_{m}({ct}* v, KrDStk_scc{scc_id}* stk);"
            )
            .unwrap();
        }

        let enums = members.iter().filter(|name| self.enums_by_name.contains_key(*name));
        let enums: Vec<(String, String)> = enums
            .map(|name| (name.clone(), Type::Enum(name.clone())))
            .map(|(name, ty)| (name, format!("kr_scc{scc_id}_leaf_{}({} const* v)", self.mangle(&ty), self.c_type(&ty))))
            .collect();
        for (_, head) in &enums {
            writeln!(self.out, "KR_UNUSED static inline bool {head};").unwrap();
        }
        for (name, _) in &enums {
            self.emit_scc_leaf(scc_id, name);
        }

        // One function for each kind of box, list and map: it drops the value and all that it owns. The first levels are calls in
        // calls. That is fast, and the fields close in their order. The last of these levels runs the loop below, which needs no
        // more of the C stack, however deep the value is. It also ends there, so a wide value never leaves much on `stk`.
        let boxes = box_types.iter().enumerate().map(|(i, ty)| (b_off + i, self.c_type(ty)));
        let lists = list_elems.iter().enumerate().map(|(i, ty)| (l_off + i, self.c_type(ty)));
        let maps = map_kvs.iter().enumerate().map(|(i, (k, v))| {
            (m_off + i, format!("KrMapEntry_{}__{}", self.mangle(k), self.mangle(v)))
        });
        let heads: Vec<String> = boxes
            .map(|(tag, ct)| format!("{tag}({ct}* d, KrDStk_scc{scc_id}* stk)"))
            .chain(lists.map(|(tag, ct)| format!("{tag}({ct}* d, size_t len, size_t cap, KrDStk_scc{scc_id}* stk)")))
            .chain(maps.map(|(tag, ct)| format!("{tag}({ct}* d, size_t cap, KrDStk_scc{scc_id}* stk)")))
            .collect();
        for head in &heads {
            writeln!(self.out, "KR_UNUSED static void kr_scc{scc_id}_go_{head};").unwrap();
        }
        writeln!(self.out, "KR_UNUSED static void kr_scc{scc_id}_drop_run(KrDStk_scc{scc_id}* stk, size_t from);").unwrap();

        // Define acyclic inline expanders for all Struct/Enum members
        for name in &members {
            if let Some(&s) = self.structs_by_name.get(name) {
                let ty = Type::Struct(name.clone());
                let m = self.mangle(&ty);
                let ct = self.c_type(&ty);
                let fields = s.fields.clone();
                writeln!(
                    self.out,
                    "KR_UNUSED static void kr_scc{scc_id}_dexp_{m}({ct}* v, KrDStk_scc{scc_id}* stk) {{\n    (void)v; (void)stk;"
                )
                .unwrap();
                for (fname, fty) in &fields {
                    self.emit_scc_drop_field(
                        scc_id,
                        fty,
                        &format!("(&v->f_{fname})"),
                        &box_idx,
                        b_off,
                        &list_idx,
                        l_off,
                        &map_idx,
                        m_off,
                        0,
                        "    ",
                    );
                }
                writeln!(self.out, "}}").unwrap();
            } else if let Some(&e) = self.enums_by_name.get(name) {
                let ty = Type::Enum(name.clone());
                let m = self.mangle(&ty);
                let ct = self.c_type(&ty);
                let variants = e.variants.clone();
                writeln!(
                    self.out,
                    "KR_UNUSED static void kr_scc{scc_id}_dexp_{m}({ct}* v, KrDStk_scc{scc_id}* stk) {{\n    (void)v; (void)stk;\n    switch ({}) {{",
                    self.tag(name, "(*v)")
                )
                .unwrap();
                for (vidx, var) in variants.iter().enumerate() {
                    if var.fields.is_empty() {
                        continue;
                    }
                    writeln!(self.out, "        case {vidx}:").unwrap();
                    for (fidx, (_, fty)) in var.fields.iter().enumerate() {
                        if self.registry.is_boxed_enum_field(name, fty) {
                            let tag = b_off + box_idx[fty];
                            writeln!(
                                self.out,
                                "            if (v->u.c{vidx}.f{fidx} != NULL) {{ kr_scc{scc_id}_go_{tag}(v->u.c{vidx}.f{fidx}, stk); v->u.c{vidx}.f{fidx} = NULL; }}"
                            )
                            .unwrap();
                        } else {
                            self.emit_scc_drop_field(
                                scc_id,
                                fty,
                                &format!("(&v->u.c{vidx}.f{fidx})"),
                                &box_idx,
                                b_off,
                                &list_idx,
                                l_off,
                                &map_idx,
                                m_off,
                                0,
                                "            ",
                            );
                        }
                    }
                    writeln!(self.out, "            break;").unwrap();
                }
                writeln!(self.out, "        default: break;\n    }}\n}}").unwrap();
            }
        }

        for (i, head) in heads.iter().enumerate() {
            let push = if i < l_off {
                format!("kr_dstk{scc_id}_push_box(stk, {i}u, d);")
            } else if i < m_off {
                format!("kr_dstk{scc_id}_push_list(stk, {i}u, d, 0, len, cap);")
            } else {
                format!("kr_dstk{scc_id}_push_map(stk, {i}u, d, 0, cap);")
            };
            writeln!(
                self.out,
                "KR_UNUSED static void kr_scc{scc_id}_go_{head} {{\n\
                 \x20   if (stk->near == 0) {{\n\
                 \x20       {push}\n\
                 \x20       return;\n\
                 \x20   }}\n\
                 \x20   stk->near--;"
            )
            .unwrap();
            let loops = format!("size_t from = stk->len;\n        {push}\n        kr_scc{scc_id}_drop_run(stk, from);");
            writeln!(self.out, "    if (stk->near == 0) {{\n        {loops}\n    }} else {{").unwrap();
            let (ty, value, indent, bytes) = if i < l_off {
                (box_types[i].clone(), "d", "        ", "sizeof(*d)")
            } else if i < m_off {
                writeln!(self.out, "        for (size_t i = 0; i < len; i++) {{").unwrap();
                (list_elems[i - l_off].clone(), "(&d[i])", "            ", "cap * sizeof(*d)")
            } else {
                let (key, value) = &map_kvs[i - m_off];
                let next = "kr_map_next(d, sizeof(*d), cap";
                writeln!(self.out, "        for (size_t i = {next}, 0); i < cap; i = {next}, i + 1u)) {{").unwrap();
                if let Some(drop_key) = self.emit_drop_call(key, "&d[i].key") {
                    writeln!(self.out, "            {drop_key};").unwrap();
                }
                (value.clone(), "(&d[i].val)", "            ", "kr_map_bytes(cap, sizeof(*d))")
            };
            self.emit_scc_drop_field(
                scc_id, &ty, value, &box_idx, b_off, &list_idx, l_off, &map_idx, m_off, 0, indent,
            );
            if i >= l_off {
                writeln!(self.out, "        }}").unwrap();
            }
            writeln!(self.out, "        kr_free(d, {bytes});\n    }}\n    stk->near++;\n}}").unwrap();
        }

        // The loop. It ends when `stk` has as many values as at the start.
        writeln!(
            self.out,
            "KR_UNUSED static void kr_scc{scc_id}_drop_run(KrDStk_scc{scc_id}* stk, size_t from) {{\n\
             \x20   while (stk->len > from) {{\n\
             \x20       KrDW_scc{scc_id} w = stk->buf[--stk->len];\n\
             \x20       switch (w.kind) {{"
        )
        .unwrap();

        for (i, bty) in box_types.iter().enumerate() {
            let tag = b_off + i;
            let bct = self.c_type(bty);
            writeln!(
                self.out,
                "            case {tag}u: {{\n\
                 \x20               {bct}* _p = ({bct}*)w.u.box_ptr;"
            )
            .unwrap();
            self.emit_scc_drop_field(
                scc_id,
                bty,
                "_p",
                &box_idx,
                b_off,
                &list_idx,
                l_off,
                &map_idx,
                m_off,
                0,
                "                ",
            );
            writeln!(
                self.out,
                "                kr_free(_p, sizeof({bct}));\n\
                 \x20               break;\n\
                 \x20           }}"
            )
            .unwrap();
        }

        for (i, elem) in list_elems.iter().enumerate() {
            let tag = l_off + i;
            let ect = self.c_type(elem);
            writeln!(
                self.out,
                "            case {tag}u: {{\n\
                 \x20               {ect}* _d = ({ect}*)w.u.list.data;\n\
                 \x20               size_t _idx = w.u.list.idx;\n\
                 \x20               size_t _len = w.u.list.len;\n\
                 \x20               size_t _cap = w.u.list.cap;\n\
                 \x20               if (_idx >= _len) {{\n\
                 \x20                   kr_free(_d, _cap * sizeof({ect}));\n\
                 \x20               }} else if (_idx + 1u < _len) {{\n\
                 \x20                   kr_dstk{scc_id}_push_list(stk, {tag}u, _d, _idx + 1u, _len, _cap);"
            )
            .unwrap();
            self.emit_scc_drop_field(
                scc_id,
                elem,
                "(&_d[_idx])",
                &box_idx,
                b_off,
                &list_idx,
                l_off,
                &map_idx,
                m_off,
                0,
                "                    ",
            );
            writeln!(self.out, "                }} else {{").unwrap();
            self.emit_scc_drop_field(
                scc_id,
                elem,
                "(&_d[_idx])",
                &box_idx,
                b_off,
                &list_idx,
                l_off,
                &map_idx,
                m_off,
                0,
                "                    ",
            );
            writeln!(
                self.out,
                "                    kr_free(_d, _cap * sizeof({ect}));\n\
                 \x20               }}\n\
                 \x20               break;\n\
                 \x20           }}"
            )
            .unwrap();
        }

        for (i, (k, v)) in map_kvs.iter().enumerate() {
            let tag = m_off + i;
            let km = self.mangle(k);
            let vm = self.mangle(v);
            let entry_ct = format!("KrMapEntry_{km}__{vm}");
            let dk = self.emit_drop_call(k, "&_e[_idx].key");
            writeln!(
                self.out,
                "            case {tag}u: {{\n\
                 \x20               {entry_ct}* _e = ({entry_ct}*)w.u.map.entries;\n\
                 \x20               size_t _idx = w.u.map.idx;\n\
                 \x20               size_t _cap = w.u.map.cap;\n\
                 \x20               _idx = kr_map_next(_e, sizeof({entry_ct}), _cap, _idx);\n\
                 \x20               if (_idx >= _cap) {{\n\
                 \x20                   kr_free(_e, kr_map_bytes(_cap, sizeof({entry_ct})));\n\
                 \x20               }} else {{"
            )
            .unwrap();
            if let Some(c) = dk {
                writeln!(self.out, "                    {c};").unwrap();
            }
            writeln!(
                self.out,
                "                    size_t _ni = kr_map_next(_e, sizeof({entry_ct}), _cap, _idx + 1u);\n\
                 \x20                   if (_ni < _cap) {{\n\
                 \x20                       kr_dstk{scc_id}_push_map(stk, {tag}u, _e, _ni, _cap);"
            )
            .unwrap();
            self.emit_scc_drop_field(
                scc_id,
                v,
                "(&_e[_idx].val)",
                &box_idx,
                b_off,
                &list_idx,
                l_off,
                &map_idx,
                m_off,
                0,
                "                        ",
            );
            writeln!(self.out, "                    }} else {{").unwrap();
            self.emit_scc_drop_field(
                scc_id,
                v,
                "(&_e[_idx].val)",
                &box_idx,
                b_off,
                &list_idx,
                l_off,
                &map_idx,
                m_off,
                0,
                "                        ",
            );
            writeln!(
                self.out,
                "                        kr_free(_e, kr_map_bytes(_cap, sizeof({entry_ct})));\n\
                 \x20                   }}\n\
                 \x20               }}\n\
                 \x20               break;\n\
                 \x20           }}"
            )
            .unwrap();
        }

        writeln!(
            self.out,
            "            default: break;\n\
             \x20       }}\n\
             \x20   }}\n\
             }}"
        )
        .unwrap();

        // Emit `kr_drop_{m}` entry wrappers for every type in `scc_types` that needs drop
        let link = self.linkage();
        for ty in scc_types {
            if !self.needs_drop(ty) || *ty == Type::Str {
                continue;
            }
            let m = self.mangle(ty);
            let ct = self.c_type(ty);
            writeln!(
                self.out,
                "{link}void kr_drop_{m}({ct}* v) {{\n\
                 {}\
                 \x20   KrDStk_scc{scc_id} _stk;\n\
                 \x20   _stk.buf = _stk.inline_buf; _stk.len = 0; _stk.cap = {ON_STACK}u; _stk.near = {NEAR}u;\n\
                 \x20   KrDStk_scc{scc_id}* stk = &_stk;",
                self.scc_leaf_exit(scc_id, ty)
            )
            .unwrap();
            self.emit_scc_drop_field(
                scc_id,
                ty,
                "v",
                &box_idx,
                b_off,
                &list_idx,
                l_off,
                &map_idx,
                m_off,
                0,
                "    ",
            );
            writeln!(
                self.out,
                "    if (_stk.buf != _stk.inline_buf) kr_free(_stk.buf, _stk.cap * sizeof(KrDW_scc{scc_id}));\n}}"
            )
            .unwrap();
            drop_emitted.insert(ty.clone());
        }
    }

    /// The first lines of the function that frees a value of a type that contains itself: if this one contains no other, such as
    /// a tree without children, only its other fields are freed, in their order. The rest of the function is for values in values
    /// and prepares a list for them, which took longer than all of this.
    fn scc_leaf_exit(&self, scc_id: usize, ty: &Type) -> String {
        if let Type::Enum(name) = ty {
            let mut cases = String::new();
            for i in 0..self.enums_by_name[name].variants.len() {
                let Some((empty, others)) = self.scc_variant_parts(scc_id, name, i, "v") else {
                    writeln!(cases, "        case {i}: break;").unwrap();
                    continue;
                };
                if empty.is_empty() && others.is_empty() {
                    continue;
                }
                let goes_on = if empty.is_empty() { String::new() } else { format!("if (!({})) break; ", empty.join(" && ")) };
                let others: String = others.iter().map(|drop| format!("{drop}; ")).collect();
                writeln!(cases, "        case {i}: {goes_on}{others}return;").unwrap();
            }
            return format!("    switch ({}) {{\n{cases}        default: return;\n    }}\n", self.tag(name, "(*v)"));
        }
        let (mut empty, mut others) = (Vec::new(), Vec::new());
        if !self.scc_parts(scc_id, ty, "v", &mut empty, &mut others) || empty.is_empty() {
            return String::new();
        }
        let others: String = others.iter().map(|drop| format!("        {drop};\n")).collect();
        format!("    if ({}) {{\n{others}        return;\n    }}\n", empty.join(" && "))
    }

    /// `kr_scc0_leaf_E_Kind`: whether an enum contains no other value of its kind.
    fn emit_scc_leaf(&mut self, scc_id: usize, name: &str) {
        let ty = Type::Enum(name.to_string());
        let mut cases = String::new();
        for i in 0..self.enums_by_name[name].variants.len() {
            match self.scc_variant_parts(scc_id, name, i, "v") {
                Some((empty, _)) if empty.is_empty() => {}
                Some((empty, _)) => writeln!(cases, "        case {i}: return {};", empty.join(" && ")).unwrap(),
                None => writeln!(cases, "        case {i}: return false;").unwrap(),
            }
        }
        writeln!(
            self.out,
            "KR_UNUSED static inline bool kr_scc{scc_id}_leaf_{}({} const* v) {{\n    switch ({}) {{\n{cases}        default: return true;\n    }}\n}}",
            self.mangle(&ty),
            self.c_type(&ty),
            self.tag(name, "(*v)")
        )
        .unwrap();
    }

    /// What `scc_parts` gives for the fields of one variant. `None` if it always contains another value of its kind, or if the
    /// check would take too long.
    fn scc_variant_parts(&self, scc_id: usize, name: &str, i: usize, at: &str) -> Option<(Vec<String>, Vec<String>)> {
        let (mut empty, mut others) = (Vec::new(), Vec::new());
        let mut fields = self.enums_by_name[name].variants[i].fields.iter().enumerate();
        let fits = fields.all(|(f, (_, ty))| {
            !self.registry.is_boxed_enum_field(name, ty)
                && self.scc_parts(scc_id, ty, &format!("(&{at}->u.c{i}.f{f})"), &mut empty, &mut others)
        });
        fits.then_some((empty, others))
    }

    /// For `scc_leaf_exit`: what has to be true if the value contains no other of its kind, and what frees its other fields.
    /// `false` if there is more to look at than `LEAF_PARTS`.
    fn scc_parts(&self, scc_id: usize, ty: &Type, at: &str, empty: &mut Vec<String>, others: &mut Vec<String>) -> bool {
        if self.direct_scc_of(ty) != Some(scc_id) {
            others.extend(self.emit_drop_call(ty, at));
            return true;
        }
        match ty {
            Type::Struct(name) => {
                let fields = &self.structs_by_name[name].fields;
                return fields.iter().all(|(field, ty)| self.scc_parts(scc_id, ty, &format!("(&{at}->f_{field})"), empty, others));
            }
            Type::Array(item, len) => {
                return *len <= LEAF_PARTS
                    && (0..*len).all(|i| self.scc_parts(scc_id, item, &format!("(&{at}->data[{i}])"), empty, others));
            }
            Type::Enum(name) => {
                let m = self.mangle(ty);
                empty.push(format!("kr_scc{scc_id}_leaf_{m}({at})"));
                let has_others = || {
                    let mut variants = 0..self.enums_by_name[name].variants.len();
                    variants.any(|i| self.scc_variant_parts(scc_id, name, i, "v").is_some_and(|(_, others)| !others.is_empty()))
                };
                if once_for_each_type(&self.has_others, ty, has_others) {
                    // It only needs the list for other values of its kind, and there are none.
                    others.push(format!("kr_scc{scc_id}_dexp_{m}({at}, NULL)"));
                }
            }
            Type::Optional(_) if self.is_opt_boxed(ty) => empty.push(format!("*{at} == NULL")),
            Type::Optional(_) => empty.push(format!("!({})", self.holds(ty, &format!("(*{at})")))),
            Type::List(_) => empty.push(format!("{at}->data == NULL")),
            Type::Map(..) => empty.push(format!("{at}->entries == NULL")),
            _ => return false,
        }
        empty.len() <= LEAF_PARTS
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_scc_drop_field(
        &mut self,
        scc_id: usize,
        ty: &Type,
        ptr_expr: &str,
        box_idx: &HashMap<Type, usize>,
        b_off: usize,
        list_idx: &HashMap<Type, usize>,
        l_off: usize,
        map_idx: &HashMap<(Type, Type), usize>,
        m_off: usize,
        depth: usize,
        indent: &str,
    ) {
        if self.direct_scc_of(ty) != Some(scc_id) {
            if let Some(dc) = self.emit_drop_call(ty, ptr_expr) {
                writeln!(self.out, "{indent}{dc};").unwrap();
            }
            return;
        }
        match ty {
            Type::Struct(_) | Type::Enum(_) => {
                let m = self.mangle(ty);
                writeln!(self.out, "{indent}kr_scc{scc_id}_dexp_{m}({ptr_expr}, stk);").unwrap();
            }
            Type::Optional(inner) => {
                if self.is_opt_boxed(ty) {
                    let tag = b_off + box_idx[inner.as_ref()];
                    writeln!(
                        self.out,
                        "{indent}if (*{ptr_expr} != NULL) {{ kr_scc{scc_id}_go_{tag}(*{ptr_expr}, stk); *{ptr_expr} = NULL; }}"
                    )
                    .unwrap();
                } else {
                    let place = format!("(*{ptr_expr})");
                    writeln!(self.out, "{indent}if ({}) {{", self.holds(ty, &place)).unwrap();
                    self.emit_scc_drop_field(
                        scc_id,
                        inner,
                        &format!("(&{ptr_expr}->val)"),
                        box_idx,
                        b_off,
                        list_idx,
                        l_off,
                        map_idx,
                        m_off,
                        depth + 1,
                        &format!("{indent}    "),
                    );
                    writeln!(self.out, "{indent}    {}\n{indent}}}", self.put_none(ty, &place)).unwrap();
                }
            }
            Type::List(elem) => {
                let tag = l_off + list_idx[elem.as_ref()];
                writeln!(
                    self.out,
                    "{indent}if ({ptr_expr}->data != NULL) {{\n\
                     {indent}    kr_scc{scc_id}_go_{tag}({ptr_expr}->data, {ptr_expr}->len, {ptr_expr}->cap, stk);\n\
                     {indent}    {ptr_expr}->data = NULL; {ptr_expr}->len = 0; {ptr_expr}->cap = 0;\n\
                     {indent}}}"
                )
                .unwrap();
            }
            Type::Map(k, v) => {
                let kv = ((**k).clone(), (**v).clone());
                let tag = m_off + map_idx[&kv];
                writeln!(
                    self.out,
                    "{indent}if ({ptr_expr}->entries != NULL) {{\n\
                     {indent}    kr_scc{scc_id}_go_{tag}({ptr_expr}->entries, {ptr_expr}->cap, stk);\n\
                     {indent}    {ptr_expr}->entries = NULL; {ptr_expr}->len = 0; {ptr_expr}->cap = 0; {ptr_expr}->left = 0;\n\
                     {indent}}}"
                )
                .unwrap();
            }
            Type::Array(elem, len) if *len > 0 => {
                let iv = format!("_ai{depth}");
                writeln!(
                    self.out,
                    "{indent}for (size_t {iv} = 0; {iv} < {len}ULL; {iv}++) {{"
                )
                .unwrap();
                self.emit_scc_drop_field(
                    scc_id,
                    elem,
                    &format!("(&{ptr_expr}->data[{iv}])"),
                    box_idx,
                    b_off,
                    list_idx,
                    l_off,
                    map_idx,
                    m_off,
                    depth + 1,
                    &format!("{indent}    "),
                );
                writeln!(self.out, "{indent}}}").unwrap();
            }
            _ => {}
        }
    }

    fn emit_scc_clone(
        &mut self,
        scc_id: usize,
        scc_types: &[Type],
        clone_emitted: &mut HashSet<Type>,
    ) {
        let mut item_types: Vec<Type> = Vec::new();
        let mut item_idx: HashMap<Type, usize> = HashMap::new();
        let mut list_elems: Vec<Type> = Vec::new();
        let mut list_idx: HashMap<Type, usize> = HashMap::new();
        let mut map_kvs: Vec<(Type, Type)> = Vec::new();
        let mut map_idx: HashMap<(Type, Type), usize> = HashMap::new();

        let mut add_item = |ty: &Type| {
            if !item_idx.contains_key(ty) {
                let id = item_types.len();
                item_idx.insert(ty.clone(), id);
                item_types.push(ty.clone());
            }
        };
        for ty in scc_types {
            match ty {
                Type::Optional(inner) if self.is_opt_boxed(ty) => add_item(inner),
                Type::Enum(name) => {
                    if let Some(&e) = self.enums_by_name.get(name) {
                        for var in &e.variants {
                            for (_, fty) in &var.fields {
                                if self.registry.is_boxed_enum_field(name, fty) {
                                    add_item(fty);
                                }
                            }
                        }
                    }
                }
                Type::List(elem) => {
                    if !list_idx.contains_key(elem.as_ref()) {
                        let id = list_elems.len();
                        list_idx.insert((**elem).clone(), id);
                        list_elems.push((**elem).clone());
                    }
                }
                Type::Map(k, v) => {
                    let kv = ((**k).clone(), (**v).clone());
                    if !map_idx.contains_key(&kv) {
                        let id = map_kvs.len();
                        map_idx.insert(kv.clone(), id);
                        map_kvs.push(kv);
                    }
                }
                _ => {}
            }
        }

        let i_off = 0usize;
        let l_off = item_types.len();
        let m_off = l_off + list_elems.len();

        writeln!(
            self.out,
            "typedef struct {{\n\
             \x20   uint32_t kind;\n\
             \x20   union {{\n\
             \x20       struct {{ const void* src; void* dst; }} item;\n\
             \x20       struct {{ const void* src; void* dst; size_t idx; size_t len; }} list;\n\
             \x20       struct {{ const void* src; void* dst; size_t idx; size_t cap; }} map;\n\
             \x20   }} u;\n\
             }} KrCW_scc{scc_id};\n\
             typedef struct {{\n\
             \x20   KrCW_scc{scc_id} inline_buf[64];\n\
             \x20   KrCW_scc{scc_id}* buf;\n\
             \x20   size_t len;\n\
             \x20   size_t cap;\n\
             }} KrCStk_scc{scc_id};\n\
             KR_UNUSED static inline void kr_cstk{scc_id}_push(KrCStk_scc{scc_id}* s, KrCW_scc{scc_id} item) {{\n\
             \x20   if (s->len == s->cap) {{\n\
             \x20       size_t ncap = s->cap * 2u;\n\
             \x20       if (ncap > SIZE_MAX / sizeof(KrCW_scc{scc_id})) kr_fatal(\"out of memory\");\n\
             \x20       if (s->buf == s->inline_buf) {{\n\
             \x20           KrCW_scc{scc_id}* nb = (KrCW_scc{scc_id}*)kr_xmalloc(ncap * sizeof(KrCW_scc{scc_id}));\n\
             \x20           memcpy(nb, s->inline_buf, s->len * sizeof(KrCW_scc{scc_id}));\n\
             \x20           s->buf = nb;\n\
             \x20       }} else {{\n\
             \x20           s->buf = (KrCW_scc{scc_id}*)kr_xrealloc(s->buf, s->cap * sizeof(KrCW_scc{scc_id}), ncap * sizeof(KrCW_scc{scc_id}));\n\
             \x20       }}\n\
             \x20       s->cap = ncap;\n\
             \x20   }}\n\
             \x20   s->buf[s->len++] = item;\n\
             }}\n\
             KR_UNUSED static inline void kr_cstk{scc_id}_push_item(KrCStk_scc{scc_id}* s, uint32_t kind, const void* src, void* dst) {{\n\
             \x20   KrCW_scc{scc_id} it; it.kind = kind; it.u.item.src = src; it.u.item.dst = dst; kr_cstk{scc_id}_push(s, it);\n\
             }}\n\
             KR_UNUSED static inline void kr_cstk{scc_id}_push_list(KrCStk_scc{scc_id}* s, uint32_t kind, const void* src, void* dst, size_t idx, size_t len) {{\n\
             \x20   KrCW_scc{scc_id} it; it.kind = kind; it.u.list.src = src; it.u.list.dst = dst; it.u.list.idx = idx; it.u.list.len = len; kr_cstk{scc_id}_push(s, it);\n\
             }}\n\
             KR_UNUSED static inline void kr_cstk{scc_id}_push_map(KrCStk_scc{scc_id}* s, uint32_t kind, const void* src, void* dst, size_t idx, size_t cap) {{\n\
             \x20   KrCW_scc{scc_id} it; it.kind = kind; it.u.map.src = src; it.u.map.dst = dst; it.u.map.idx = idx; it.u.map.cap = cap; kr_cstk{scc_id}_push(s, it);\n\
             }}"
        )
        .unwrap();

        let members = self.registry.owned_sccs[scc_id].clone();
        for name in &members {
            let ty = if self.structs_by_name.contains_key(name) {
                Type::Struct(name.clone())
            } else {
                Type::Enum(name.clone())
            };
            let m = self.mangle(&ty);
            let ct = self.c_type(&ty);
            writeln!(
                self.out,
                "KR_UNUSED static void kr_scc{scc_id}_cexp_{m}(const {ct}* src, {ct}* dst, KrCStk_scc{scc_id}* stk);"
            )
            .unwrap();
        }

        for name in &members {
            if let Some(&s) = self.structs_by_name.get(name) {
                let ty = Type::Struct(name.clone());
                let m = self.mangle(&ty);
                let ct = self.c_type(&ty);
                let fields = s.fields.clone();
                writeln!(
                    self.out,
                    "KR_UNUSED static void kr_scc{scc_id}_cexp_{m}(const {ct}* src, {ct}* dst, KrCStk_scc{scc_id}* stk) {{\n    (void)stk;\n    *dst = *src;"
                )
                .unwrap();
                for (fname, fty) in &fields {
                    self.emit_scc_clone_field(
                        scc_id,
                        fty,
                        &format!("(&src->f_{fname})"),
                        &format!("(&dst->f_{fname})"),
                        &item_idx,
                        i_off,
                        &list_idx,
                        l_off,
                        &map_idx,
                        m_off,
                        0,
                        "    ",
                    );
                }
                writeln!(self.out, "}}").unwrap();
            } else if let Some(&e) = self.enums_by_name.get(name) {
                let ty = Type::Enum(name.clone());
                let m = self.mangle(&ty);
                let ct = self.c_type(&ty);
                let variants = e.variants.clone();
                writeln!(
                    self.out,
                    "KR_UNUSED static void kr_scc{scc_id}_cexp_{m}(const {ct}* src, {ct}* dst, KrCStk_scc{scc_id}* stk) {{\n    (void)stk;\n    *dst = *src;\n    switch ({}) {{",
                    self.tag(name, "(*src)")
                )
                .unwrap();
                for (vidx, var) in variants.iter().enumerate() {
                    if var.fields.is_empty() {
                        continue;
                    }
                    writeln!(self.out, "        case {vidx}:").unwrap();
                    for (fidx, (_, fty)) in var.fields.iter().enumerate() {
                        if self.registry.is_boxed_enum_field(name, fty) {
                            let tag = i_off + item_idx[fty];
                            let fct = self.c_type(fty);
                            writeln!(
                                self.out,
                                "            {{ {fct}* _b = ({fct}*)kr_xmalloc(sizeof({fct})); dst->u.c{vidx}.f{fidx} = _b; kr_cstk{scc_id}_push_item(stk, {tag}u, src->u.c{vidx}.f{fidx}, _b); }}"
                            )
                            .unwrap();
                        } else {
                            self.emit_scc_clone_field(
                                scc_id,
                                fty,
                                &format!("(&src->u.c{vidx}.f{fidx})"),
                                &format!("(&dst->u.c{vidx}.f{fidx})"),
                                &item_idx,
                                i_off,
                                &list_idx,
                                l_off,
                                &map_idx,
                                m_off,
                                0,
                                "            ",
                            );
                        }
                    }
                    writeln!(self.out, "            break;").unwrap();
                }
                writeln!(self.out, "        default: break;\n    }}\n}}").unwrap();
            }
        }

        // Worklist runner
        writeln!(
            self.out,
            "KR_UNUSED static void kr_scc{scc_id}_clone_run(KrCStk_scc{scc_id}* stk) {{\n\
             \x20   while (stk->len > 0) {{\n\
             \x20       KrCW_scc{scc_id} w = stk->buf[--stk->len];\n\
             \x20       switch (w.kind) {{"
        )
        .unwrap();

        for (i, ity) in item_types.iter().enumerate() {
            let tag = i_off + i;
            let ict = self.c_type(ity);
            writeln!(
                self.out,
                "            case {tag}u: {{\n\
                 \x20               const {ict}* _sp = (const {ict}*)w.u.item.src;\n\
                 \x20               {ict}* _dp = ({ict}*)w.u.item.dst;"
            )
            .unwrap();
            self.emit_scc_clone_field(
                scc_id,
                ity,
                "_sp",
                "_dp",
                &item_idx,
                i_off,
                &list_idx,
                l_off,
                &map_idx,
                m_off,
                0,
                "                ",
            );
            writeln!(self.out, "                break;\n            }}").unwrap();
        }

        for (i, elem) in list_elems.iter().enumerate() {
            let tag = l_off + i;
            let ect = self.c_type(elem);
            writeln!(
                self.out,
                "            case {tag}u: {{\n\
                 \x20               const {ect}* _sd = (const {ect}*)w.u.list.src;\n\
                 \x20               {ect}* _dd = ({ect}*)w.u.list.dst;\n\
                 \x20               size_t _idx = w.u.list.idx;\n\
                 \x20               size_t _len = w.u.list.len;\n\
                 \x20               if (_idx + 1u < _len) {{\n\
                 \x20                   kr_cstk{scc_id}_push_list(stk, {tag}u, _sd, _dd, _idx + 1u, _len);\n\
                 \x20               }}"
            )
            .unwrap();
            self.emit_scc_clone_field(
                scc_id,
                elem,
                "(&_sd[_idx])",
                "(&_dd[_idx])",
                &item_idx,
                i_off,
                &list_idx,
                l_off,
                &map_idx,
                m_off,
                0,
                "                ",
            );
            writeln!(self.out, "                break;\n            }}").unwrap();
        }

        for (i, (k, v)) in map_kvs.iter().enumerate() {
            let tag = m_off + i;
            let km = self.mangle(k);
            let vm = self.mangle(v);
            let entry_ct = format!("KrMapEntry_{km}__{vm}");
            let ck = self.emit_clone_expr(k, "_se[_idx].key");
            writeln!(
                self.out,
                "            case {tag}u: {{\n\
                 \x20               const {entry_ct}* _se = (const {entry_ct}*)w.u.map.src;\n\
                 \x20               {entry_ct}* _de = ({entry_ct}*)w.u.map.dst;\n\
                 \x20               size_t _idx = w.u.map.idx;\n\
                 \x20               size_t _cap = w.u.map.cap;\n\
                 \x20               _idx = kr_map_next(_se, sizeof({entry_ct}), _cap, _idx);\n\
                 \x20               if (_idx < _cap) {{\n\
                 \x20                   _de[_idx].key = {ck};\n\
                 \x20                   size_t _ni = kr_map_next(_se, sizeof({entry_ct}), _cap, _idx + 1u);\n\
                 \x20                   if (_ni < _cap) {{\n\
                 \x20                       kr_cstk{scc_id}_push_map(stk, {tag}u, _se, _de, _ni, _cap);\n\
                 \x20                   }}"
            )
            .unwrap();
            self.emit_scc_clone_field(
                scc_id,
                v,
                "(&_se[_idx].val)",
                "(&_de[_idx].val)",
                &item_idx,
                i_off,
                &list_idx,
                l_off,
                &map_idx,
                m_off,
                0,
                "                    ",
            );
            writeln!(self.out, "                }}\n                break;\n            }}")
                .unwrap();
        }

        writeln!(
            self.out,
            "            default: break;\n\
             \x20       }}\n\
             \x20   }}\n\
             \x20   if (stk->buf != stk->inline_buf) {{\n\
             \x20       kr_free(stk->buf, stk->cap * sizeof(KrCW_scc{scc_id}));\n\
             \x20   }}\n\
             }}"
        )
        .unwrap();

        let link = self.linkage();
        for ty in scc_types {
            if !self.registry.can_explicit_copy(ty) || matches!(ty, Type::Str | Type::StrView) || self.is_bits(ty) {
                continue;
            }
            let m = self.mangle(ty);
            let ct = self.c_type(ty);
            writeln!(
                self.out,
                "{link}{ct} kr_clone_{m}({ct} v) {{\n\
                 \x20   {ct} out = {{0}};\n\
                 \x20   KrCStk_scc{scc_id} _stk;\n\
                 \x20   _stk.buf = _stk.inline_buf; _stk.len = 0; _stk.cap = 64u;\n\
                 \x20   KrCStk_scc{scc_id}* stk = &_stk;"
            )
            .unwrap();
            self.emit_scc_clone_field(
                scc_id,
                ty,
                "(&v)",
                "(&out)",
                &item_idx,
                i_off,
                &list_idx,
                l_off,
                &map_idx,
                m_off,
                0,
                "    ",
            );
            writeln!(self.out, "    kr_scc{scc_id}_clone_run(stk);\n    return out;\n}}").unwrap();
            clone_emitted.insert(ty.clone());
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_scc_clone_field(
        &mut self,
        scc_id: usize,
        ty: &Type,
        src_ptr: &str,
        dst_ptr: &str,
        item_idx: &HashMap<Type, usize>,
        i_off: usize,
        list_idx: &HashMap<Type, usize>,
        l_off: usize,
        map_idx: &HashMap<(Type, Type), usize>,
        m_off: usize,
        depth: usize,
        indent: &str,
    ) {
        if self.direct_scc_of(ty) != Some(scc_id) {
            if !self.is_bits(ty) && *ty != Type::StrView {
                let c = self.emit_clone_expr(ty, &format!("(*{src_ptr})"));
                writeln!(self.out, "{indent}*{dst_ptr} = {c};").unwrap();
            } else {
                writeln!(self.out, "{indent}*{dst_ptr} = *{src_ptr};").unwrap();
            }
            return;
        }
        match ty {
            Type::Struct(_) | Type::Enum(_) => {
                let m = self.mangle(ty);
                writeln!(
                    self.out,
                    "{indent}kr_scc{scc_id}_cexp_{m}({src_ptr}, {dst_ptr}, stk);"
                )
                .unwrap();
            }
            Type::Optional(inner) => {
                if self.is_opt_boxed(ty) {
                    let tag = i_off + item_idx[inner.as_ref()];
                    let ict = self.c_type(inner);
                    writeln!(
                        self.out,
                        "{indent}if (*{src_ptr} == NULL) {{\n\
                         {indent}    *{dst_ptr} = NULL;\n\
                         {indent}}} else {{\n\
                         {indent}    {ict}* _b = ({ict}*)kr_xmalloc(sizeof({ict}));\n\
                         {indent}    *{dst_ptr} = _b;\n\
                         {indent}    kr_cstk{scc_id}_push_item(stk, {tag}u, *{src_ptr}, _b);\n\
                         {indent}}}"
                    )
                    .unwrap();
                } else {
                    let (src, dst) = (format!("(*{src_ptr})"), format!("(*{dst_ptr})"));
                    writeln!(self.out, "{indent}if (!{}) {{\n{indent}    {}", self.holds(ty, &src), self.put_none(ty, &dst))
                        .unwrap();
                    writeln!(self.out, "{indent}}} else {{").unwrap();
                    self.emit_scc_clone_field(
                        scc_id,
                        inner,
                        &format!("(&{src_ptr}->val)"),
                        &format!("(&{dst_ptr}->val)"),
                        item_idx,
                        i_off,
                        list_idx,
                        l_off,
                        map_idx,
                        m_off,
                        depth + 1,
                        &format!("{indent}    "),
                    );
                    if self.sign_of_none(ty).is_none() {
                        writeln!(self.out, "{indent}    {}", self.has_value(ty, &dst)).unwrap();
                    }
                    writeln!(self.out, "{indent}}}").unwrap();
                }
            }
            Type::List(elem) => {
                let tag = l_off + list_idx[elem.as_ref()];
                let ect = self.c_type(elem);
                writeln!(
                    self.out,
                    "{indent}{dst_ptr}->len = {src_ptr}->len;\n\
                     {indent}if ({src_ptr}->len == 0) {{\n\
                     {indent}    {dst_ptr}->data = NULL; {dst_ptr}->cap = 0;\n\
                     {indent}}} else {{\n\
                     {indent}    size_t _cap = {src_ptr}->len;\n\
                     {indent}    {dst_ptr}->cap = _cap;\n\
                     {indent}    {dst_ptr}->data = ({ect}*)kr_xmalloc(_cap * sizeof({ect}));\n\
                     {indent}    kr_cstk{scc_id}_push_list(stk, {tag}u, {src_ptr}->data, {dst_ptr}->data, 0, {src_ptr}->len);\n\
                     {indent}}}"
                )
                .unwrap();
            }
            Type::Map(k, v) => {
                let kv = ((**k).clone(), (**v).clone());
                let tag = m_off + map_idx[&kv];
                let km = self.mangle(k);
                let vm = self.mangle(v);
                let entry_ct = format!("KrMapEntry_{km}__{vm}");
                writeln!(
                    self.out,
                    "{indent}if ({src_ptr}->len == 0) {{\n\
                     {indent}    {dst_ptr}->entries = NULL; {dst_ptr}->len = 0; {dst_ptr}->cap = 0; {dst_ptr}->left = 0;\n\
                     {indent}}} else {{\n\
                     {indent}    const uint8_t* _marks = (const uint8_t*)({src_ptr}->entries + {src_ptr}->cap);\n\
                     {indent}    size_t _cap = kr_map_copy_cap(_marks, {src_ptr}->cap, {src_ptr}->len, sizeof({entry_ct}));\n\
                     {indent}    {dst_ptr}->entries = ({entry_ct}*)kr_xmalloc(kr_map_bytes(_cap, sizeof({entry_ct})));\n\
                     {indent}    kr_map_copy_marks((uint8_t*)({dst_ptr}->entries + _cap), _marks, _cap);\n\
                     {indent}    {dst_ptr}->len = {src_ptr}->len;\n\
                     {indent}    {dst_ptr}->cap = _cap;\n\
                     {indent}    {dst_ptr}->left = {src_ptr}->left + _cap - {src_ptr}->cap;\n\
                     {indent}    kr_cstk{scc_id}_push_map(stk, {tag}u, {src_ptr}->entries, {dst_ptr}->entries, 0, {src_ptr}->cap);\n\
                     {indent}}}"
                )
                .unwrap();
            }
            Type::Array(elem, len) if *len > 0 => {
                let iv = format!("_ai{depth}");
                writeln!(
                    self.out,
                    "{indent}for (size_t {iv} = 0; {iv} < {len}ULL; {iv}++) {{"
                )
                .unwrap();
                self.emit_scc_clone_field(
                    scc_id,
                    elem,
                    &format!("(&{src_ptr}->data[{iv}])"),
                    &format!("(&{dst_ptr}->data[{iv}])"),
                    item_idx,
                    i_off,
                    list_idx,
                    l_off,
                    map_idx,
                    m_off,
                    depth + 1,
                    &format!("{indent}    "),
                );
                writeln!(self.out, "{indent}}}").unwrap();
            }
            _ => {
                writeln!(self.out, "{indent}*{dst_ptr} = *{src_ptr};").unwrap();
            }
        }
    }

    fn emit_scc_eq(&mut self, scc_id: usize, scc_types: &[Type], eq_emitted: &mut HashSet<Type>) {
        let mut pair_types: Vec<Type> = Vec::new();
        let mut pair_idx: HashMap<Type, usize> = HashMap::new();
        let mut list_elems: Vec<Type> = Vec::new();
        let mut list_idx: HashMap<Type, usize> = HashMap::new();
        let mut map_kvs: Vec<(Type, Type)> = Vec::new();
        let mut map_idx: HashMap<(Type, Type), usize> = HashMap::new();

        let mut add_pair = |ty: &Type| {
            if !pair_idx.contains_key(ty) {
                let id = pair_types.len();
                pair_idx.insert(ty.clone(), id);
                pair_types.push(ty.clone());
            }
        };
        for ty in scc_types {
            match ty {
                Type::Optional(inner) if self.is_opt_boxed(ty) => add_pair(inner),
                Type::Enum(name) => {
                    if let Some(&e) = self.enums_by_name.get(name) {
                        for var in &e.variants {
                            for (_, fty) in &var.fields {
                                if self.registry.is_boxed_enum_field(name, fty) {
                                    add_pair(fty);
                                }
                            }
                        }
                    }
                }
                Type::List(elem) => {
                    if !list_idx.contains_key(elem.as_ref()) {
                        let id = list_elems.len();
                        list_idx.insert((**elem).clone(), id);
                        list_elems.push((**elem).clone());
                    }
                }
                Type::Map(k, v) => {
                    let kv = ((**k).clone(), (**v).clone());
                    if !map_idx.contains_key(&kv) {
                        let id = map_kvs.len();
                        map_idx.insert(kv.clone(), id);
                        map_kvs.push(kv);
                    }
                }
                _ => {}
            }
        }

        let p_off = 0usize;
        let l_off = pair_types.len();
        let m_off = l_off + list_elems.len();

        writeln!(
            self.out,
            "typedef struct {{\n\
             \x20   uint32_t kind;\n\
             \x20   union {{\n\
             \x20       struct {{ const void* a; const void* b; }} pair;\n\
             \x20       struct {{ const void* a; const void* b; size_t idx; size_t len; }} list;\n\
             \x20       struct {{ const void* a; const void* b; size_t idx; }} map;\n\
             \x20   }} u;\n\
             }} KrEW_scc{scc_id};\n\
             typedef struct {{\n\
             \x20   KrEW_scc{scc_id} inline_buf[64];\n\
             \x20   KrEW_scc{scc_id}* buf;\n\
             \x20   size_t len;\n\
             \x20   size_t cap;\n\
             }} KrEStk_scc{scc_id};\n\
             KR_UNUSED static inline void kr_estk{scc_id}_push(KrEStk_scc{scc_id}* s, KrEW_scc{scc_id} item) {{\n\
             \x20   if (s->len == s->cap) {{\n\
             \x20       size_t ncap = s->cap * 2u;\n\
             \x20       if (ncap > SIZE_MAX / sizeof(KrEW_scc{scc_id})) kr_fatal(\"out of memory\");\n\
             \x20       if (s->buf == s->inline_buf) {{\n\
             \x20           KrEW_scc{scc_id}* nb = (KrEW_scc{scc_id}*)kr_xmalloc(ncap * sizeof(KrEW_scc{scc_id}));\n\
             \x20           memcpy(nb, s->inline_buf, s->len * sizeof(KrEW_scc{scc_id}));\n\
             \x20           s->buf = nb;\n\
             \x20       }} else {{\n\
             \x20           s->buf = (KrEW_scc{scc_id}*)kr_xrealloc(s->buf, s->cap * sizeof(KrEW_scc{scc_id}), ncap * sizeof(KrEW_scc{scc_id}));\n\
             \x20       }}\n\
             \x20       s->cap = ncap;\n\
             \x20   }}\n\
             \x20   s->buf[s->len++] = item;\n\
             }}\n\
             KR_UNUSED static inline void kr_estk{scc_id}_push_pair(KrEStk_scc{scc_id}* s, uint32_t kind, const void* a, const void* b) {{\n\
             \x20   KrEW_scc{scc_id} it; it.kind = kind; it.u.pair.a = a; it.u.pair.b = b; kr_estk{scc_id}_push(s, it);\n\
             }}\n\
             KR_UNUSED static inline void kr_estk{scc_id}_push_list(KrEStk_scc{scc_id}* s, uint32_t kind, const void* a, const void* b, size_t idx, size_t len) {{\n\
             \x20   KrEW_scc{scc_id} it; it.kind = kind; it.u.list.a = a; it.u.list.b = b; it.u.list.idx = idx; it.u.list.len = len; kr_estk{scc_id}_push(s, it);\n\
             }}\n\
             KR_UNUSED static inline void kr_estk{scc_id}_push_map(KrEStk_scc{scc_id}* s, uint32_t kind, const void* a, const void* b, size_t idx) {{\n\
             \x20   KrEW_scc{scc_id} it; it.kind = kind; it.u.map.a = a; it.u.map.b = b; it.u.map.idx = idx; kr_estk{scc_id}_push(s, it);\n\
             }}"
        )
        .unwrap();

        let members = self.registry.owned_sccs[scc_id].clone();
        for name in &members {
            let ty = if self.structs_by_name.contains_key(name) {
                Type::Struct(name.clone())
            } else {
                Type::Enum(name.clone())
            };
            let m = self.mangle(&ty);
            let ct = self.c_type(&ty);
            writeln!(
                self.out,
                "KR_UNUSED static bool kr_scc{scc_id}_eexp_{m}(const {ct}* a, const {ct}* b, KrEStk_scc{scc_id}* stk);"
            )
            .unwrap();
            if self.registry.has_equals(name) {
                writeln!(
                    self.out,
                    "KR_UNUSED static bool kr_scc{scc_id}_eexp_{m}(const {ct}* a, const {ct}* b, KrEStk_scc{scc_id}* stk) {{\n    (void)stk;\n    return {};\n}}",
                    self.equals_call(name, "a", "b")
                )
                .unwrap();
            }
        }

        for name in members.iter().filter(|name| !self.registry.has_equals(name)) {
            if let Some(&s) = self.structs_by_name.get(name) {
                let ty = Type::Struct(name.clone());
                let m = self.mangle(&ty);
                let ct = self.c_type(&ty);
                let fields = s.fields.clone();
                writeln!(
                    self.out,
                    "KR_UNUSED static bool kr_scc{scc_id}_eexp_{m}(const {ct}* a, const {ct}* b, KrEStk_scc{scc_id}* stk) {{\n    (void)a; (void)b; (void)stk;"
                )
                .unwrap();
                // Check non-SCC fields first for immediate O(1) fail-fast on mismatches
                for (fname, fty) in &fields {
                    if self.direct_scc_of(fty) != Some(scc_id) {
                        let eq = self.emit_eq_expr(
                            fty,
                            &format!("a->f_{fname}"),
                            &format!("b->f_{fname}"),
                        );
                        writeln!(self.out, "    if (!({eq})) return false;").unwrap();
                    }
                }
                for (fname, fty) in &fields {
                    if self.direct_scc_of(fty) == Some(scc_id) {
                        self.emit_scc_eq_field(
                            scc_id,
                            fty,
                            &format!("(&a->f_{fname})"),
                            &format!("(&b->f_{fname})"),
                            &pair_idx,
                            p_off,
                            &list_idx,
                            l_off,
                            &map_idx,
                            m_off,
                            0,
                            "    ",
                        );
                    }
                }
                writeln!(self.out, "    return true;\n}}").unwrap();
            } else if let Some(&e) = self.enums_by_name.get(name) {
                let ty = Type::Enum(name.clone());
                let m = self.mangle(&ty);
                let ct = self.c_type(&ty);
                let variants = e.variants.clone();
                writeln!(
                    self.out,
                    "KR_UNUSED static bool kr_scc{scc_id}_eexp_{m}(const {ct}* a, const {ct}* b, KrEStk_scc{scc_id}* stk) {{\n    (void)stk;\n    if ({a_tag} != {b_tag}) return false;\n    switch ({a_tag}) {{",
                    a_tag = self.tag(name, "(*a)"),
                    b_tag = self.tag(name, "(*b)")
                )
                .unwrap();
                for (vidx, var) in variants.iter().enumerate() {
                    if var.fields.is_empty() {
                        continue;
                    }
                    writeln!(self.out, "        case {vidx}:").unwrap();
                    // Check non-SCC fields first for immediate O(1) fail-fast
                    for (fidx, (_, fty)) in var.fields.iter().enumerate() {
                        if !self.registry.is_boxed_enum_field(name, fty)
                            && self.direct_scc_of(fty) != Some(scc_id)
                        {
                            let eq = self.emit_eq_expr(
                                fty,
                                &format!("a->u.c{vidx}.f{fidx}"),
                                &format!("b->u.c{vidx}.f{fidx}"),
                            );
                            writeln!(self.out, "            if (!({eq})) return false;").unwrap();
                        }
                    }
                    for (fidx, (_, fty)) in var.fields.iter().enumerate() {
                        if self.registry.is_boxed_enum_field(name, fty) {
                            let tag = p_off + pair_idx[fty];
                            writeln!(
                                self.out,
                                "            kr_estk{scc_id}_push_pair(stk, {tag}u, a->u.c{vidx}.f{fidx}, b->u.c{vidx}.f{fidx});"
                            )
                            .unwrap();
                        } else if self.direct_scc_of(fty) == Some(scc_id) {
                            self.emit_scc_eq_field(
                                scc_id,
                                fty,
                                &format!("(&a->u.c{vidx}.f{fidx})"),
                                &format!("(&b->u.c{vidx}.f{fidx})"),
                                &pair_idx,
                                p_off,
                                &list_idx,
                                l_off,
                                &map_idx,
                                m_off,
                                0,
                                "            ",
                            );
                        }
                    }
                    writeln!(self.out, "            return true;").unwrap();
                }
                writeln!(self.out, "        default: return true;\n    }}\n}}").unwrap();
            }
        }

        // Helper for step evaluation so `return false` short-circuits cleanly without `goto`
        writeln!(
            self.out,
            "KR_UNUSED static bool kr_scc{scc_id}_eq_step(KrEW_scc{scc_id} w, KrEStk_scc{scc_id}* stk) {{\n\
             \x20   (void)stk;\n\
             \x20   switch (w.kind) {{"
        )
        .unwrap();

        for (i, pty) in pair_types.iter().enumerate() {
            let tag = p_off + i;
            let pct = self.c_type(pty);
            writeln!(
                self.out,
                "        case {tag}u: {{\n\
                 \x20           const {pct}* _ap = (const {pct}*)w.u.pair.a;\n\
                 \x20           const {pct}* _bp = (const {pct}*)w.u.pair.b;"
            )
            .unwrap();
            self.emit_scc_eq_field(
                scc_id,
                pty,
                "_ap",
                "_bp",
                &pair_idx,
                p_off,
                &list_idx,
                l_off,
                &map_idx,
                m_off,
                0,
                "            ",
            );
            writeln!(self.out, "            return true;\n        }}").unwrap();
        }

        for (i, elem) in list_elems.iter().enumerate() {
            let tag = l_off + i;
            let ect = self.c_type(elem);
            writeln!(
                self.out,
                "        case {tag}u: {{\n\
                 \x20           const {ect}* _da = (const {ect}*)w.u.list.a;\n\
                 \x20           const {ect}* _db = (const {ect}*)w.u.list.b;\n\
                 \x20           size_t _idx = w.u.list.idx;\n\
                 \x20           size_t _len = w.u.list.len;\n\
                 \x20           if (_idx + 1u < _len) {{\n\
                 \x20               kr_estk{scc_id}_push_list(stk, {tag}u, _da, _db, _idx + 1u, _len);\n\
                 \x20           }}"
            )
            .unwrap();
            self.emit_scc_eq_field(
                scc_id,
                elem,
                "(&_da[_idx])",
                "(&_db[_idx])",
                &pair_idx,
                p_off,
                &list_idx,
                l_off,
                &map_idx,
                m_off,
                0,
                "            ",
            );
            writeln!(self.out, "            return true;\n        }}").unwrap();
        }

        for (i, (k, v)) in map_kvs.iter().enumerate() {
            let tag = m_off + i;
            let km = self.mangle(k);
            let vm = self.mangle(v);
            let map_ct = format!("KrMap_{km}__{vm}");
            let prefix = format!("kr_map_{km}__{vm}");
            let got_ref = Type::make_ref(false, v.clone());
            let got_ty = self.c_type(&Type::Optional(Box::new(got_ref.clone())));
            let (is_missing, got) = match is_view(&got_ref) {
                true => {
                    let got = Type::Optional(Box::new(got_ref.clone()));
                    (format!("!{}", self.holds(&got, "_got")), format!("(&{})", self.behind(&got_ref, "_got.val")))
                }
                false => ("_got == NULL".to_string(), "_got".to_string()),
            };
            // As in the `==` of other maps: `_get` takes a text as a view, and a key that is made of others by its address.
            let lookup_key = match k {
                Type::Str => "kr_str_as_view(&_ma->entries[_idx].key)",
                k if k.is_made_of_keys() => "&_ma->entries[_idx].key",
                _ => "_ma->entries[_idx].key",
            };
            writeln!(
                self.out,
                "        case {tag}u: {{\n\
                 \x20           const {map_ct}* _ma = (const {map_ct}*)w.u.map.a;\n\
                 \x20           const {map_ct}* _mb = (const {map_ct}*)w.u.map.b;\n\
                 \x20           size_t _idx = w.u.map.idx;\n\
                 \x20           _idx = kr_map_next(_ma->entries, sizeof(*_ma->entries), _ma->cap, _idx);\n\
                 \x20           if (_idx < _ma->cap) {{\n\
                 \x20               {got_ty} _got = {prefix}_get(_mb, {lookup_key});\n\
                 \x20               if ({is_missing}) return false;\n\
                 \x20               size_t _ni = kr_map_next(_ma->entries, sizeof(*_ma->entries), _ma->cap, _idx + 1u);\n\
                 \x20               if (_ni < _ma->cap) {{\n\
                 \x20                   kr_estk{scc_id}_push_map(stk, {tag}u, _ma, _mb, _ni);\n\
                 \x20               }}"
            )
            .unwrap();
            self.emit_scc_eq_field(
                scc_id,
                v,
                "(&_ma->entries[_idx].val)",
                &got,
                &pair_idx,
                p_off,
                &list_idx,
                l_off,
                &map_idx,
                m_off,
                0,
                "                ",
            );
            writeln!(self.out, "            }}\n            return true;\n        }}").unwrap();
        }

        // An own `equals` can crash in the middle, so the list of what is left to compare is freed there too.
        let (guard, end) = match self.crashes.is_some() {
            true => (format!("__attribute__((cleanup(kr_estk{scc_id}_end))) "), String::new()),
            false => (String::new(), format!("    kr_estk{scc_id}_end(stk);\n")),
        };
        writeln!(
            self.out,
            "        default: return true;\n\
             \x20   }}\n\
             }}\n\
             KR_UNUSED static inline void kr_estk{scc_id}_end(KrEStk_scc{scc_id}* stk) {{\n\
             \x20   if (stk->buf != stk->inline_buf) {{\n\
             \x20       kr_free(stk->buf, stk->cap * sizeof(KrEW_scc{scc_id}));\n\
             \x20   }}\n\
             }}\n\
             KR_UNUSED static bool kr_scc{scc_id}_eq_run(KrEStk_scc{scc_id}* stk, bool init_ok) {{\n\
             \x20   bool res = init_ok;\n\
             \x20   while (res && stk->len > 0) {{\n\
             \x20       KrEW_scc{scc_id} w = stk->buf[--stk->len];\n\
             \x20       if (!kr_scc{scc_id}_eq_step(w, stk)) res = false;\n\
             \x20   }}\n\
             {end}\
             \x20   return res;\n\
             }}"
        )
        .unwrap();

        for ty in scc_types {
            if !needs_eq_helper(ty) {
                continue;
            }
            let by_pointer = self.registry.is_compared_by_address(ty);
            writeln!(
                self.out,
                "{} {{\n\
                 \x20   {guard}KrEStk_scc{scc_id} _stk;\n\
                 \x20   _stk.buf = _stk.inline_buf; _stk.len = 0; _stk.cap = 64u;\n\
                 \x20   KrEStk_scc{scc_id}* stk = &_stk;\n\
                 \x20   bool _ok = true;",
                self.eq_helper_sig(ty)
            )
            .unwrap();
            self.emit_scc_eq_entry_check(
                scc_id,
                ty,
                if by_pointer { "a" } else { "(&a)" },
                if by_pointer { "b" } else { "(&b)" },
                &pair_idx,
                p_off,
                &list_idx,
                l_off,
                &map_idx,
                m_off,
            );
            writeln!(self.out, "    return kr_scc{scc_id}_eq_run(stk, _ok);\n}}").unwrap();
            eq_emitted.insert(ty.clone());
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_scc_eq_entry_check(
        &mut self,
        scc_id: usize,
        ty: &Type,
        a_ptr: &str,
        b_ptr: &str,
        pair_idx: &HashMap<Type, usize>,
        p_off: usize,
        list_idx: &HashMap<Type, usize>,
        l_off: usize,
        map_idx: &HashMap<(Type, Type), usize>,
        m_off: usize,
    ) {
        match ty {
            Type::Struct(_) | Type::Enum(_) => {
                let m = self.mangle(ty);
                writeln!(
                    self.out,
                    "    _ok = kr_scc{scc_id}_eexp_{m}({a_ptr}, {b_ptr}, stk);"
                )
                .unwrap();
            }
            Type::Optional(inner) => {
                if self.is_opt_boxed(ty) {
                    let tag = p_off + pair_idx[inner.as_ref()];
                    writeln!(
                        self.out,
                        "    if (*{a_ptr} == NULL && *{b_ptr} == NULL) {{ _ok = true; }}\n\
                         \x20   else if (*{a_ptr} == NULL || *{b_ptr} == NULL) {{ _ok = false; }}\n\
                         \x20   else {{ kr_estk{scc_id}_push_pair(stk, {tag}u, *{a_ptr}, *{b_ptr}); }}"
                    )
                    .unwrap();
                } else {
                    writeln!(
                        self.out,
                        "    if ({a_has} != {b_has}) {{ _ok = false; }}\n\
                         \x20   else if ({a_has}) {{",
                        a_has = self.holds(ty, &format!("(*{a_ptr})")),
                        b_has = self.holds(ty, &format!("(*{b_ptr})"))
                    )
                    .unwrap();
                    self.emit_scc_eq_entry_check(
                        scc_id,
                        inner,
                        &format!("(&{a_ptr}->val)"),
                        &format!("(&{b_ptr}->val)"),
                        pair_idx,
                        p_off,
                        list_idx,
                        l_off,
                        map_idx,
                        m_off,
                    );
                    writeln!(self.out, "    }}").unwrap();
                }
            }
            Type::List(elem) => {
                let tag = l_off + list_idx[elem.as_ref()];
                writeln!(
                    self.out,
                    "    if ({a_ptr}->len != {b_ptr}->len) {{ _ok = false; }}\n\
                     \x20   else if ({a_ptr}->len > 0) {{ kr_estk{scc_id}_push_list(stk, {tag}u, {a_ptr}->data, {b_ptr}->data, 0, {a_ptr}->len); }}"
                )
                .unwrap();
            }
            Type::Map(k, v) => {
                let kv = ((**k).clone(), (**v).clone());
                let tag = m_off + map_idx[&kv];
                writeln!(
                    self.out,
                    "    if ({a_ptr}->len != {b_ptr}->len) {{ _ok = false; }}\n\
                     \x20   else if ({a_ptr}->len > 0) {{ kr_estk{scc_id}_push_map(stk, {tag}u, {a_ptr}, {b_ptr}, 0); }}"
                )
                .unwrap();
            }
            Type::Array(elem, len) if *len > 0 => {
                // One counter for each array that this one is inside of.
                let iv = format!("_ai{}", a_ptr.matches("->data[").count());
                writeln!(
                    self.out,
                    "    for (size_t {iv} = 0; _ok && {iv} < {len}ULL; {iv}++) {{"
                )
                .unwrap();
                self.emit_scc_eq_entry_check(
                    scc_id,
                    elem,
                    &format!("(&{a_ptr}->data[{iv}])"),
                    &format!("(&{b_ptr}->data[{iv}])"),
                    pair_idx,
                    p_off,
                    list_idx,
                    l_off,
                    map_idx,
                    m_off,
                );
                writeln!(self.out, "    }}").unwrap();
            }
            _ => {
                let eq = self.emit_eq_expr(ty, &format!("(*{a_ptr})"), &format!("(*{b_ptr})"));
                writeln!(self.out, "    _ok = ({eq});").unwrap();
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_scc_eq_field(
        &mut self,
        scc_id: usize,
        ty: &Type,
        a_ptr: &str,
        b_ptr: &str,
        pair_idx: &HashMap<Type, usize>,
        p_off: usize,
        list_idx: &HashMap<Type, usize>,
        l_off: usize,
        map_idx: &HashMap<(Type, Type), usize>,
        m_off: usize,
        depth: usize,
        indent: &str,
    ) {
        if self.direct_scc_of(ty) != Some(scc_id) {
            let eq = self.emit_eq_expr(ty, &format!("(*{a_ptr})"), &format!("(*{b_ptr})"));
            writeln!(self.out, "{indent}if (!({eq})) return false;").unwrap();
            return;
        }
        match ty {
            Type::Struct(_) | Type::Enum(_) => {
                let m = self.mangle(ty);
                writeln!(
                    self.out,
                    "{indent}if (!kr_scc{scc_id}_eexp_{m}({a_ptr}, {b_ptr}, stk)) return false;"
                )
                .unwrap();
            }
            Type::Optional(inner) => {
                if self.is_opt_boxed(ty) {
                    let tag = p_off + pair_idx[inner.as_ref()];
                    writeln!(
                        self.out,
                        "{indent}if (*{a_ptr} != NULL || *{b_ptr} != NULL) {{\n\
                         {indent}    if (*{a_ptr} == NULL || *{b_ptr} == NULL) return false;\n\
                         {indent}    kr_estk{scc_id}_push_pair(stk, {tag}u, *{a_ptr}, *{b_ptr});\n\
                         {indent}}}"
                    )
                    .unwrap();
                } else {
                    writeln!(
                        self.out,
                        "{indent}if ({a_has} != {b_has}) return false;\n\
                         {indent}if ({a_has}) {{",
                        a_has = self.holds(ty, &format!("(*{a_ptr})")),
                        b_has = self.holds(ty, &format!("(*{b_ptr})"))
                    )
                    .unwrap();
                    self.emit_scc_eq_field(
                        scc_id,
                        inner,
                        &format!("(&{a_ptr}->val)"),
                        &format!("(&{b_ptr}->val)"),
                        pair_idx,
                        p_off,
                        list_idx,
                        l_off,
                        map_idx,
                        m_off,
                        depth + 1,
                        &format!("{indent}    "),
                    );
                    writeln!(self.out, "{indent}}}").unwrap();
                }
            }
            Type::List(elem) => {
                let tag = l_off + list_idx[elem.as_ref()];
                writeln!(
                    self.out,
                    "{indent}if ({a_ptr}->len != {b_ptr}->len) return false;\n\
                     {indent}if ({a_ptr}->len > 0) kr_estk{scc_id}_push_list(stk, {tag}u, {a_ptr}->data, {b_ptr}->data, 0, {a_ptr}->len);"
                )
                .unwrap();
            }
            Type::Map(k, v) => {
                let kv = ((**k).clone(), (**v).clone());
                let tag = m_off + map_idx[&kv];
                writeln!(
                    self.out,
                    "{indent}if ({a_ptr}->len != {b_ptr}->len) return false;\n\
                     {indent}if ({a_ptr}->len > 0) kr_estk{scc_id}_push_map(stk, {tag}u, {a_ptr}, {b_ptr}, 0);"
                )
                .unwrap();
            }
            Type::Array(elem, len) if *len > 0 => {
                let iv = format!("_ai{depth}");
                writeln!(
                    self.out,
                    "{indent}for (size_t {iv} = 0; {iv} < {len}ULL; {iv}++) {{"
                )
                .unwrap();
                self.emit_scc_eq_field(
                    scc_id,
                    elem,
                    &format!("(&{a_ptr}->data[{iv}])"),
                    &format!("(&{b_ptr}->data[{iv}])"),
                    pair_idx,
                    p_off,
                    list_idx,
                    l_off,
                    map_idx,
                    m_off,
                    depth + 1,
                    &format!("{indent}    "),
                );
                writeln!(self.out, "{indent}}}").unwrap();
            }
            _ => {
                let eq = self.emit_eq_expr(ty, &format!("(*{a_ptr})"), &format!("(*{b_ptr})"));
                writeln!(self.out, "{indent}if (!({eq})) return false;").unwrap();
            }
        }
    }

    fn emit_drop_helper(&mut self, ty: &Type) {
        let m = self.mangle(ty);
        let ct = self.c_type(ty);
        let link = self.linkage();
        writeln!(self.out, "{link}void kr_drop_{m}({ct}* v) {{").unwrap();
        match ty {
            Type::Fn(_) => writeln!(self.out, "    kr_closure_drop((uintptr_t)*v);").unwrap(),
            Type::List(elem) => {
                let ect = self.c_type(elem);
                writeln!(self.out, "    if (v->data != NULL) {{").unwrap();
                if let Some(dc) = self.emit_drop_call(elem, "&v->data[i]") {
                    writeln!(
                        self.out,
                        "        for (size_t i = 0; i < v->len; i++) {dc};"
                    )
                    .unwrap();
                }
                writeln!(self.out, "        kr_free(v->data, v->cap * sizeof({ect}));").unwrap();
                writeln!(self.out, "    }}").unwrap();
                writeln!(self.out, "    v->data = NULL; v->len = 0; v->cap = 0;").unwrap();
            }
            Type::Array(elem, len) => {
                if *len > 0
                    && let Some(dc) = self.emit_drop_call(elem, "&v->data[i]")
                {
                    writeln!(
                        self.out,
                        "    for (size_t i = 0; i < {len}ULL; i++) {dc};"
                    )
                    .unwrap();
                } else {
                    writeln!(self.out, "    (void)v;").unwrap();
                }
            }
            Type::Map(k, v) => {
                let km = self.mangle(k);
                let vm = self.mangle(v);
                let entry_ct = format!("KrMapEntry_{km}__{vm}");
                writeln!(self.out, "    if (v->entries != NULL) {{").unwrap();
                let dk = self.emit_drop_call(k, "&v->entries[i].key");
                let dv = self.emit_drop_call(v, &format!("&{}", self.entry_val(k, v, "v->entries[i]")));
                if dk.is_some() || dv.is_some() {
                    writeln!(
                        self.out,
                        "        KrMapLoop loop = {{ 0, 0 }};\n\
                         \x20       while (kr_map_go(v->entries, sizeof({entry_ct}), v->cap, &loop)) {{"
                    )
                    .unwrap();
                    // A value without fields is not in the entry.
                    if dk.is_some() || !self.has_nothing(v) {
                        writeln!(self.out, "            size_t i = kr_map_at(loop);").unwrap();
                    }
                    if let Some(c) = dk {
                        writeln!(self.out, "            {c};").unwrap();
                    }
                    if let Some(c) = dv {
                        writeln!(self.out, "            {c};").unwrap();
                    }
                    writeln!(self.out, "        }}").unwrap();
                }
                writeln!(
                    self.out,
                    "        kr_free(v->entries, kr_map_bytes(v->cap, sizeof({entry_ct})));"
                )
                .unwrap();
                writeln!(self.out, "    }}").unwrap();
                writeln!(
                    self.out,
                    "    v->entries = NULL; v->len = 0; v->cap = 0; v->left = 0;"
                )
                .unwrap();
            }
            Type::Struct(name) if self.registry.closes_itself(name) => {
                // `close` frees the fields as well.
                let key = format!("{name}.close");
                let itself = if self.is_given_by_address(ty) { "v" } else { "*v" };
                let call = format!("{}({itself})", c_fn_name(&key));
                let error = self.registry.functions[&key].error_type.clone();
                let result = error.map(|err| Type::Fallible { ok: Box::new(Type::Void), err: Box::new(err) });
                if self.crashes.is_some() {
                    self.out.push_str("    kr_crash_off();\n");
                }
                match result.map(|ty| (self.c_type(&ty), self.emit_drop_call(&ty, "&failed"))) {
                    // Nobody is there to handle the error, so it is freed.
                    Some((ct, Some(drop))) => writeln!(self.out, "    {ct} failed = {call};\n    {drop};").unwrap(),
                    _ => writeln!(self.out, "    {call};").unwrap(),
                }
                if self.crashes.is_some() {
                    self.out.push_str("    kr_crash_on();\n");
                }
            }
            Type::Struct(name) => {
                if let Some(&s) = self.structs_by_name.get(name) {
                    let mut any = false;
                    for (fname, fty) in &s.fields {
                        if let Some(dc) = self.emit_drop_call(fty, &format!("&v->f_{fname}")) {
                            writeln!(self.out, "    {dc};").unwrap();
                            any = true;
                        }
                    }
                    if !any {
                        writeln!(self.out, "    (void)v;").unwrap();
                    }
                }
            }
            Type::Enum(name) => {
                if let Some(&e) = self.enums_by_name.get(name) {
                    writeln!(self.out, "    switch ({}) {{", self.tag(name, "(*v)")).unwrap();
                    for (vidx, var) in e.variants.iter().enumerate() {
                        let mut drops: Vec<String> = Vec::new();
                        for (fidx, (_, fty)) in var.fields.iter().enumerate() {
                            if self.registry.is_boxed_enum_field(name, fty) {
                                let fct = self.c_type(fty);
                                let inner_drop = self
                                    .emit_drop_call(fty, &format!("v->u.c{vidx}.f{fidx}"))
                                    .map(|c| format!("{c}; "))
                                    .unwrap_or_default();
                                drops.push(format!(
                                    "if (v->u.c{vidx}.f{fidx} != NULL) {{ {inner_drop}kr_free(v->u.c{vidx}.f{fidx}, sizeof({fct})); v->u.c{vidx}.f{fidx} = NULL; }}"
                                ));
                            } else if let Some(dc) =
                                self.emit_drop_call(fty, &format!("&v->u.c{vidx}.f{fidx}"))
                            {
                                drops.push(format!("{dc};"));
                            }
                        }
                        if !drops.is_empty() {
                            writeln!(self.out, "        case {vidx}:").unwrap();
                            for d in drops {
                                writeln!(self.out, "            {d}").unwrap();
                            }
                            writeln!(self.out, "            break;").unwrap();
                        }
                    }
                    writeln!(self.out, "        default: break;").unwrap();
                    writeln!(self.out, "    }}").unwrap();
                }
            }
            Type::Optional(inner) => {
                if self.is_opt_boxed(ty) {
                    let ict = self.c_type(inner);
                    writeln!(self.out, "    if (*v != NULL) {{").unwrap();
                    if let Some(dc) = self.emit_drop_call(inner, "(*v)") {
                        writeln!(self.out, "        {dc};").unwrap();
                    }
                    writeln!(self.out, "        kr_free(*v, sizeof({ict}));").unwrap();
                    writeln!(self.out, "        *v = NULL;").unwrap();
                    writeln!(self.out, "    }}").unwrap();
                } else if let Some(dc) = self.emit_drop_call(inner, "&v->val") {
                    writeln!(self.out, "    if ({}) {dc};", self.holds(ty, "(*v)")).unwrap();
                    writeln!(self.out, "    {}", self.put_none(ty, "(*v)")).unwrap();
                } else {
                    writeln!(self.out, "    (void)v;").unwrap();
                }
            }
            Type::Fallible { ok, err } => {
                writeln!(self.out, "    if (v->is_ok) {{").unwrap();
                if **ok != Type::Void
                    && let Some(dc) = self.emit_drop_call(ok, "&v->u.ok")
                {
                    writeln!(self.out, "        {dc};").unwrap();
                }
                writeln!(self.out, "    }} else {{").unwrap();
                let err_ptr = if **ok == Type::Void { "&v->err" } else { "&v->u.err" };
                if let Some(dc) = self.emit_drop_call(err, err_ptr) {
                    writeln!(self.out, "        {dc};").unwrap();
                }
                writeln!(self.out, "    }}").unwrap();
            }
            _ => {
                writeln!(self.out, "    (void)v;").unwrap();
            }
        }
        writeln!(self.out, "}}").unwrap();
    }

    fn emit_clone_helper(&mut self, ty: &Type) {
        let m = self.mangle(ty);
        let ct = self.c_type(ty);
        let link = self.linkage();
        writeln!(self.out, "{link}{ct} kr_clone_{m}({ct} v) {{").unwrap();
        match ty {
            Type::Fn(_) => writeln!(self.out, "    return ({ct})kr_closure_copy((uintptr_t)v);").unwrap(),
            Type::List(elem) => {
                let em = self.mangle(elem);
                let ect = self.c_type(elem);
                // Without memory of their own, the items can be copied all at once.
                let copy = if self.needs_drop(elem) {
                    let clone_el = self.emit_clone_expr(elem, "v.data[i]");
                    format!("for (size_t i = 0; i < v.len; i++) out.data[i] = {clone_el};")
                } else {
                    format!("memcpy(out.data, v.data, v.len * sizeof({ect}));")
                };
                writeln!(
                    self.out,
                    "    {ct} out = kr_list_{em}_new();\n\
                     \x20   if (v.len == 0) return out;\n\
                     \x20   if (v.len > SIZE_MAX / sizeof({ect})) kr_fatal(\"out of memory\");\n\
                     \x20   out.data = ({ect}*)kr_xmalloc(v.len * sizeof({ect}));\n\
                     \x20   {copy}\n\
                     \x20   out.len = v.len; out.cap = v.len;\n\
                     \x20   return out;"
                )
                .unwrap();
            }
            Type::Array(elem, len) => {
                if *len > 0 && !self.is_bits(elem) && **elem != Type::StrView {
                    let clone_el = self.emit_clone_expr(elem, "v.data[i]");
                    writeln!(
                        self.out,
                        "    {ct} out = v;\n\
                         \x20   for (size_t i = 0; i < {len}ULL; i++) out.data[i] = {clone_el};\n\
                         \x20   return out;"
                    )
                    .unwrap();
                } else {
                    writeln!(self.out, "    return v;").unwrap();
                }
            }
            Type::Map(k, v) => {
                let km = self.mangle(k);
                let vm = self.mangle(v);
                let entry_ct = format!("KrMapEntry_{km}__{vm}");
                // Every entry keeps its slot, so nothing has to be searched.
                writeln!(
                    self.out,
                    "    if (v.len == 0) return kr_map_{km}__{vm}_new();\n\
                     \x20   {ct} out = v;\n\
                     \x20   const uint8_t* marks = (const uint8_t*)(v.entries + v.cap);\n\
                     \x20   out.cap = kr_map_copy_cap(marks, v.cap, v.len, sizeof({entry_ct}));\n\
                     \x20   out.left = v.left + out.cap - v.cap;\n\
                     \x20   out.entries = ({entry_ct}*)kr_xmalloc(kr_map_bytes(out.cap, sizeof({entry_ct})));\n\
                     \x20   kr_map_copy_marks((uint8_t*)(out.entries + out.cap), marks, out.cap);"
                )
                .unwrap();
                if self.is_bits(k) && (self.is_bits(v) || self.has_nothing(v)) {
                    writeln!(
                        self.out,
                        "    memcpy(out.entries, v.entries, (out.cap < v.cap ? out.cap : v.cap) * sizeof({entry_ct}));"
                    )
                    .unwrap();
                } else {
                    let ck = self.emit_clone_expr(k, "v.entries[i].key");
                    let set_val = if self.has_nothing(v) {
                        String::new()
                    } else {
                        format!("out.entries[i].val = {};", self.emit_clone_expr(v, "v.entries[i].val"))
                    };
                    writeln!(
                        self.out,
                        "    KrMapLoop loop = {{ 0, 0 }};\n\
                         \x20   while (kr_map_go(v.entries, sizeof({entry_ct}), v.cap, &loop)) {{\n\
                         \x20       size_t i = kr_map_at(loop);\n\
                         \x20       out.entries[i].key = {ck};\n\
                         \x20       {set_val}\n\
                         \x20   }}"
                    )
                    .unwrap();
                }
                writeln!(self.out, "    return out;").unwrap();
            }
            Type::Struct(name) => {
                writeln!(self.out, "    {ct} out = v;").unwrap();
                if let Some(&s) = self.structs_by_name.get(name) {
                    for (fname, fty) in &s.fields {
                        if !self.is_bits(fty) && *fty != Type::StrView {
                            let c = self.emit_clone_expr(fty, &format!("v.f_{fname}"));
                            writeln!(self.out, "    out.f_{fname} = {c};").unwrap();
                        }
                    }
                }
                writeln!(self.out, "    return out;").unwrap();
            }
            Type::Enum(name) => {
                writeln!(self.out, "    {ct} out = v;").unwrap();
                if let Some(&e) = self.enums_by_name.get(name) {
                    let has_payload = e.variants.iter().any(|var| !var.fields.is_empty());
                    if has_payload {
                        writeln!(self.out, "    switch ({}) {{", self.tag(name, "v")).unwrap();
                        for (vidx, var) in e.variants.iter().enumerate() {
                            if var.fields.is_empty() {
                                continue;
                            }
                            writeln!(self.out, "        case {vidx}:").unwrap();
                            for (fidx, (_, fty)) in var.fields.iter().enumerate() {
                                if self.registry.is_boxed_enum_field(name, fty) {
                                    let fct = self.c_type(fty);
                                    let c = self.emit_clone_expr(
                                        fty,
                                        &format!("(*v.u.c{vidx}.f{fidx})"),
                                    );
                                    writeln!(
                                        self.out,
                                        "            {{ {fct}* _b = ({fct}*)kr_xmalloc(sizeof({fct})); *_b = {c}; out.u.c{vidx}.f{fidx} = _b; }}"
                                    )
                                    .unwrap();
                                } else if !self.is_bits(fty) && *fty != Type::StrView {
                                    let c = self.emit_clone_expr(
                                        fty,
                                        &format!("v.u.c{vidx}.f{fidx}"),
                                    );
                                    writeln!(self.out, "            out.u.c{vidx}.f{fidx} = {c};")
                                        .unwrap();
                                }
                            }
                            writeln!(self.out, "            break;").unwrap();
                        }
                        writeln!(self.out, "        default: break;").unwrap();
                        writeln!(self.out, "    }}").unwrap();
                    }
                }
                writeln!(self.out, "    return out;").unwrap();
            }
            Type::Optional(inner) => {
                if is_nullable_pointer(ty) {
                    writeln!(self.out, "    return v;").unwrap();
                } else if self.is_opt_boxed(ty) {
                    let ict = self.c_type(inner);
                    let c = self.emit_clone_expr(inner, "(*v)");
                    writeln!(
                        self.out,
                        "    if (v == NULL) return NULL;\n\
                         \x20   {ict}* _b = ({ict}*)kr_xmalloc(sizeof({ict}));\n\
                         \x20   *_b = {c};\n\
                         \x20   return _b;"
                    )
                    .unwrap();
                } else {
                    let c = self.emit_clone_expr(inner, "v.val");
                    writeln!(
                        self.out,
                        "    {ct} out = v;\n    if ({}) out.val = {c};\n    return out;",
                        self.holds(ty, "v")
                    )
                    .unwrap();
                }
            }
            _ => {
                writeln!(self.out, "    return v;").unwrap();
            }
        }
        writeln!(self.out, "}}").unwrap();
    }

    /// How the helper that compares two values of type `ty` starts.
    fn eq_helper_sig(&self, ty: &Type) -> String {
        let (m, ct) = (self.mangle(ty), self.c_type(ty));
        let link = self.linkage();
        if self.registry.is_compared_by_address(ty) {
            return format!("{link}bool kr_eq_{m}({ct} const* a, {ct} const* b)");
        }
        format!("{link}bool kr_eq_{m}({ct} a, {ct} b)")
    }

    fn eq_helper_decl_sig(&self, ty: &Type) -> String {
        let (m, ct) = (self.mangle(ty), self.c_type(ty));
        let decl = self.decl_linkage();
        if self.registry.is_compared_by_address(ty) {
            // In another file, clang can't see that `a == b` and then `a != b` ask the same thing.
            let pure = if self.sharded && self.only_reads(ty, &mut Vec::new()) { " __attribute__((__pure__))" } else { "" };
            return format!("{decl}bool kr_eq_{m}({ct} const* a, {ct} const* b){pure}");
        }
        format!("{decl}bool kr_eq_{m}({ct} a, {ct} b)")
    }

    /// Whether comparing two values of type `ty` changes nothing at all. An `equals` can do anything, and a value that contains
    /// itself needs memory for the way through it. `seen` are the types around this one.
    fn only_reads(&self, ty: &Type, seen: &mut Vec<Type>) -> bool {
        match ty {
            Type::Int(_) | Type::Float(_) | Type::Char | Type::Bool | Type::Str | Type::StrView | Type::CPtr { .. } => return true,
            Type::Struct(name) | Type::Enum(name) if self.registry.has_equals(name) => return false,
            _ if seen.contains(ty) => return false,
            _ => seen.push(ty.clone()),
        }
        let reads = match ty {
            Type::List(inner) | Type::Array(inner, _) | Type::Optional(inner) | Type::Ref { inner, .. } => self.only_reads(inner, seen),
            Type::Struct(name) => self
                .structs_by_name
                .get(name)
                .is_some_and(|s| s.fields.iter().all(|(_, field)| self.only_reads(field, seen))),
            _ => false,
        };
        seen.pop();
        reads
    }

    /// Calls the `equals` of the type `name` with two pointers.
    fn equals_call(&self, name: &str, a: &str, b: &str) -> String {
        let key = format!("{name}.equals");
        if self.module.functions.iter().any(|f| f.name == key) {
            return format!("{}({a}, {b})", c_fn_name(&key));
        }
        // The program never compares these, so this version of `equals` was never written out.
        format!("((void){a}, (void){b}, kr_fatal(\"`{key}` is missing\"), false)")
    }

    fn emit_eq_helper(&mut self, ty: &Type) {
        writeln!(self.out, "{} {{", self.eq_helper_sig(ty)).unwrap();
        let (a, b) = if self.registry.is_compared_by_address(ty) { ("(*a)", "(*b)") } else { ("a", "b") };
        match ty {
            Type::Struct(name) | Type::Enum(name) if self.registry.has_equals(name) => {
                writeln!(self.out, "    return {};", self.equals_call(name, "a", "b")).unwrap();
            }
            Type::Struct(name) => {
                if let Some(&s) = self.structs_by_name.get(name) {
                    if s.fields.is_empty() {
                        writeln!(self.out, "    (void)a; (void)b; return true;").unwrap();
                    } else {
                        for (fname, fty) in &s.fields {
                            let is_c_bool = self.is_c_bool(name, fname);
                            let of = |value: &str| match is_c_bool {
                                true => format!("({value}.f_{fname} != 0)"),
                                false => format!("{value}.f_{fname}"),
                            };
                            let eq = self.emit_eq_expr(fty, &of(a), &of(b));
                            writeln!(self.out, "    if (!({eq})) return false;").unwrap();
                        }
                        writeln!(self.out, "    return true;").unwrap();
                    }
                } else {
                    writeln!(self.out, "    (void)a; (void)b; return true;").unwrap();
                }
            }
            Type::Enum(name) => {
                let (a_tag, b_tag) = (self.tag(name, a), self.tag(name, b));
                writeln!(self.out, "    if ({a_tag} != {b_tag}) return false;").unwrap();
                if let Some(&e) = self.enums_by_name.get(name) {
                    let has_payload = e.variants.iter().any(|var| !var.fields.is_empty());
                    if has_payload {
                        writeln!(self.out, "    switch ({a_tag}) {{").unwrap();
                        for (vidx, var) in e.variants.iter().enumerate() {
                            if var.fields.is_empty() {
                                continue;
                            }
                            writeln!(self.out, "        case {vidx}:").unwrap();
                            for (fidx, (_, fty)) in var.fields.iter().enumerate() {
                                let (ae, be) = if self.registry.is_boxed_enum_field(name, fty) {
                                    (
                                        format!("(*{a}.u.c{vidx}.f{fidx})"),
                                        format!("(*{b}.u.c{vidx}.f{fidx})"),
                                    )
                                } else {
                                    (
                                        format!("{a}.u.c{vidx}.f{fidx}"),
                                        format!("{b}.u.c{vidx}.f{fidx}"),
                                    )
                                };
                                let eq = self.emit_eq_expr(fty, &ae, &be);
                                writeln!(self.out, "            if (!({eq})) return false;")
                                    .unwrap();
                            }
                            writeln!(self.out, "            return true;").unwrap();
                        }
                        writeln!(self.out, "        default: return true;").unwrap();
                        writeln!(self.out, "    }}").unwrap();
                    } else {
                        writeln!(self.out, "    return true;").unwrap();
                    }
                } else {
                    writeln!(self.out, "    return true;").unwrap();
                }
            }
            Type::List(elem) if is_plain(elem) => {
                writeln!(
                    self.out,
                    "    if ({a}.len != {b}.len) return false;\n\
                     \x20   return {a}.data == {b}.data || {a}.len == 0 || memcmp({a}.data, {b}.data, {a}.len * sizeof(*{a}.data)) == 0;"
                )
                .unwrap();
            }
            Type::List(elem) => {
                let eq = self.emit_eq_expr(elem, &format!("{a}.data[i]"), &format!("{b}.data[i]"));
                writeln!(
                    self.out,
                    "    if ({a}.len != {b}.len) return false;\n\
                     \x20   for (size_t i = 0; i < {a}.len; i++) if (!({eq})) return false;\n\
                     \x20   return true;"
                )
                .unwrap();
            }
            // For a few bytes, clang turns this into one or two loads. In a loop that ends early, it would compare one by one.
            Type::Array(elem, len) if *len > 0 && is_plain(elem) => {
                writeln!(self.out, "    return memcmp({a}.data, {b}.data, sizeof({a}.data)) == 0;").unwrap();
            }
            Type::Array(elem, len) => {
                if *len == 0 {
                    writeln!(self.out, "    (void)a; (void)b; return true;").unwrap();
                } else {
                    let eq = self.emit_eq_expr(elem, &format!("{a}.data[i]"), &format!("{b}.data[i]"));
                    writeln!(
                        self.out,
                        "    for (size_t i = 0; i < {len}ULL; i++) if (!({eq})) return false;\n\
                         \x20   return true;"
                    )
                    .unwrap();
                }
            }
            Type::Map(k, v) => {
                let km = self.mangle(k);
                let vm = self.mangle(v);
                let prefix = format!("kr_map_{km}__{vm}");
                let got_ref = Type::make_ref(false, (**v).clone());
                let got_ty = self.c_type(&Type::Optional(Box::new(got_ref.clone())));
                let value = self.entry_val(k, v, &format!("{a}.entries[i]"));
                let is_there = self.holds(&Type::Optional(Box::new(got_ref.clone())), "got");
                let (got_present, eq_val) = match &**v {
                    Type::Str => (is_there, format!("kr_strview_eq(kr_str_as_view(&{value}), got.val)")),
                    Type::List(_) => (is_there, self.emit_eq_expr(v, &value, &self.behind(&got_ref, "got.val"))),
                    _ => ("got != NULL".to_string(), self.emit_eq_expr(v, &value, "*got")),
                };
                let lookup_key = match &**k {
                    Type::Str => format!("kr_str_as_view(&{a}.entries[i].key)"),
                    k if k.is_made_of_keys() => format!("&{a}.entries[i].key"),
                    _ => format!("{a}.entries[i].key"),
                };
                writeln!(
                    self.out,
                    "    if ({a}.len != {b}.len) return false;\n\
                     \x20   KrMapLoop loop = {{ 0, 0 }};\n\
                     \x20   while (kr_map_go({a}.entries, sizeof(*{a}.entries), {a}.cap, &loop)) {{\n\
                     \x20       size_t i = kr_map_at(loop);\n\
                     \x20       {got_ty} got = {prefix}_get(&{b}, {lookup_key});\n\
                     \x20       if (!({got_present}) || !({eq_val})) return false;\n\
                     \x20   }}\n\
                     \x20   return true;"
                )
                .unwrap();
            }
            Type::Optional(inner) => {
                if is_nullable_pointer(ty) || self.is_opt_boxed(ty) {
                    // A pointer that can be `none` is the pointer itself, and a box is a pointer to the value.
                    let eq = match is_nullable_pointer(ty) {
                        true => self.emit_eq_expr(inner, a, b),
                        false => self.emit_eq_expr(inner, &format!("(*{a})"), &format!("(*{b})")),
                    };
                    writeln!(
                        self.out,
                        "    if ({a} == NULL && {b} == NULL) return true;\n\
                         \x20   if ({a} == NULL || {b} == NULL) return false;\n\
                         \x20   return {eq};"
                    )
                    .unwrap();
                } else {
                    let eq = self.emit_eq_expr(inner, &format!("{a}.val"), &format!("{b}.val"));
                    writeln!(
                        self.out,
                        "    if ({a_has} != {b_has}) return false;\n\
                         \x20   if (!{a_has}) return true;\n\
                         \x20   return {eq};",
                        a_has = self.holds(ty, a),
                        b_has = self.holds(ty, b)
                    )
                    .unwrap();
                }
            }
            _ => {
                writeln!(self.out, "    return a == b;").unwrap();
            }
        }
        writeln!(self.out, "}}").unwrap();
    }

    // -------------------------------------------------------------------------
    // Section 4: Function Declarations & Bodies
    // -------------------------------------------------------------------------

    fn fn_ret_type(f: &IrFunction) -> Type {
        match &f.error_type {
            Some(err_ty) => Type::Fallible {
                ok: Box::new(f.return_type.clone()),
                err: Box::new(err_ty.clone()),
            },
            None => f.return_type.clone(),
        }
    }

    fn fn_sig_string(&self, f: &IrFunction) -> String {
        let ret_ct = self.c_type(&Self::fn_ret_type(f));
        let mut params = self.closure_param(f);
        for (id, _, ty) in &f.params {
            params.push(self.param(f, *id, ty));
        }
        let plist = if params.is_empty() {
            "void".to_string()
        } else {
            params.join(", ")
        };
        let linkage = self.linkage_of(f, self.linkage());
        let hint = if is_short_closure(f) {
            "inline "
        } else if !self.sharded && f.name == "std/json::Parser.rest_of_float" {
            // Two functions read numbers, and with two callers clang makes a call out of it. In several files it is one anyway.
            "inline __attribute__((always_inline)) "
        } else {
            ""
        };
        let (never_inline, keeps_caller) = (self.never_inline(&f.name), self.keeps_caller(f));
        format!("{never_inline}{keeps_caller}{linkage}{hint}{ret_ct} {}({plist})", c_fn_name(&f.name))
    }

    /// Where the value is that `inst` takes out of an enum, an optional or a result, if it has no block of memory of its own.
    fn taken_from(&self, inst: &IrInst) -> String {
        match inst {
            IrInst::EnumField { scrutinee, variant_idx, field_idx, is_ref, .. } => {
                format!("v{scrutinee}{}u.c{variant_idx}.f{field_idx}", if *is_ref { "->" } else { "." })
            }
            IrInst::UnwrapSome { opt, .. } => format!("v{opt}.val"),
            IrInst::UnwrapOk { res, .. } => format!("v{res}.u.ok"),
            IrInst::UnwrapErr { res, res_ty: Type::Fallible { ok, .. }, .. } if **ok == Type::Void => format!("v{res}.err"),
            IrInst::UnwrapErr { res, .. } => format!("v{res}.u.err"),
            _ => unreachable!("this takes nothing out of a value"),
        }
    }

    /// Whether a function of the program gets the address of a value of this type, and not the value. All of them do this in
    /// the same way, so that a function value can be any of them.
    fn is_given_by_address(&self, ty: &Type) -> bool {
        ARGUMENT_BY_ADDRESS && self.registry.is_large(ty)
    }

    /// `value` as an argument of this type for a function of the program. It is a place in memory that nothing needs after
    /// the call.
    fn given(&self, ty: &Type, value: &str) -> String {
        if self.is_given_by_address(ty) { format!("&{value}") } else { value.to_string() }
    }

    /// A parameter of `f` in C. If it is the address of a large value, nobody else has that value, and the function keeps no
    /// pointer to it.
    ///
    /// `KR_READABLE` is `static 1` on x86-64. It tells clang that everything a `&` points to can be read as long as the
    /// function runs, as rustc does with `dereferenceable`. So it may read a neighbour in an array before it knows whether the
    /// program needs it, and an `if` becomes a calculation without a guess: a search on a board of 7 x 6 takes 93 instead of
    /// 108 ms. On ARM it is empty, because there the calculation can take longer than the guess: a hash map written in Kraken
    /// took 246 instead of 186 M cycles.
    ///
    /// This is true for every `&` of Kraken, because a borrow lasts until the call is over, and nothing else can free or
    /// change the value until then. A task can't have a `&` from outside, and what a `Mutex` or `Shared` holds isn't in the
    /// value itself. (Rust leaves it out for an `UnsafeCell`, which is.) It isn't true for what C gives to a function that it
    /// calls: that can be null, and C can free it before the function is done.
    fn param(&self, f: &IrFunction, id: LocalId, ty: &Type) -> String {
        if !f.is_called_by_c() && self.is_given_by_address(ty) {
            return format!("{} KR_ITS_OWN p{id}", self.c_type(ty));
        }
        let Type::Ref { mutable, inner } = ty else {
            return format!("{} v{id}", self.param_type(f, ty));
        };
        let is_c_struct = matches!(&**inner, Type::Struct(name) if self.registry.c_structs.contains(name));
        let is_from_c = is_c_struct || self.gets_from_c.as_ref().is_none_or(|names| names.contains(&f.name));
        if is_from_c || ty.as_closure().is_some() || is_view(ty) {
            return format!("{} v{id}", self.param_type(f, ty));
        }
        let to = self.c_type(inner);
        if *mutable { format!("{to} v{id}[restrict KR_READABLE]") } else { format!("{to} const v{id}[KR_READABLE]") }
    }

    /// In the code of `f`, which starts at `start`: makes `v3` stand for the value behind the address `p3`, and `v5` for the
    /// part of another variable where its value is.
    fn name_values(&mut self, f: &IrFunction, start: usize) {
        if f.is_called_by_c() {
            return;
        }
        let by_address = f.params.iter().filter(|(_, _, ty)| self.is_given_by_address(ty));
        let mut places: Vec<(LocalId, String)> = by_address.map(|(id, _, _)| (*id, format!("*p{id}"))).collect();
        if !self.func.inside.is_empty() {
            let insts = f.blocks.iter().flat_map(|block| &block.insts);
            places.extend(insts.filter_map(|inst| taken(inst).filter(|(id, _)| self.func.inside.contains_key(id)).map(|(id, _)| (id, self.taken_from(inst)))));
        }
        if places.is_empty() {
            return;
        }
        let names: String = places.iter().map(|(id, place)| format!("#define v{id} ({place})\n")).collect();
        let ends: String = places.iter().map(|(id, _)| format!("#undef v{id}\n")).collect();
        let code = self.out.split_off(start);
        // The version of it with `restrict` pointers comes first, and has the same parameters.
        let (own, other) = (self.fn_sig_string(f), format!(" {}{NOALIAS}(", c_fn_name(&f.name)));
        let mut is_inside = false;
        for line in code.split_inclusive('\n') {
            // All of it is inside of the body, because another part of the program can get a copy of the function.
            if is_inside && line == "}\n" {
                self.out.push_str(&ends);
                is_inside = false;
            }
            self.out.push_str(line);
            if line.ends_with(") {\n") && (line.contains(&own) || line.contains(&other)) {
                self.out.push_str(&names);
                is_inside = true;
            }
        }
    }

    /// The C type of a parameter of `f`. If C calls it, a `bool` is only a byte there, because C could give any number.
    fn param_type(&self, f: &IrFunction, ty: &Type) -> String {
        match ty {
            Type::Bool if f.is_called_by_c() => "uint8_t".to_string(),
            ty => self.c_param_type(ty),
        }
    }

    /// After a call of C, which could have written any number into a `bool` behind the pointer `v{id}`: makes that 0 or 1.
    /// Nothing if there is none, or if the type of the parameter, `wanted`, doesn't let C write there. C only gets the first
    /// item of a list, so nobody knows which ones it has changed.
    fn repair_bools(&self, id: LocalId, wanted: &Type) -> Option<String> {
        if let Type::CPtr { mutable: false, .. } | Type::Ref { mutable: false, .. } = wanted.in_sum() {
            return None;
        }
        let Type::Ref { mutable: true, inner } = self.local_type(id) else { return None };
        let value = self.val_expr(id);
        match &**inner {
            Type::Bool => Some(format!("kr_c_bool_at({value});")),
            Type::Array(item, len) if **item == Type::Bool => Some(format!("kr_c_bools({value}, {len}u);")),
            Type::List(item) if **item == Type::Bool => Some(format!("kr_c_bools(({value})->data, ({value})->len);")),
            _ => None,
        }
    }

    /// The closure itself, as the first parameter of its code.
    fn closure_param(&self, f: &IrFunction) -> Vec<String> {
        let closure = f.closure.iter();
        closure.map(|c| format!("{} const* closure", self.c_type(&Type::Fn(Box::new(c.ty.clone()))))).collect()
    }

    fn fn_decl_sig_string(&self, f: &IrFunction) -> String {
        let ret_ct = self.c_type(&Self::fn_ret_type(f));
        let mut params = self.closure_param(f);
        for (id, _, ty) in &f.params {
            params.push(self.param(f, *id, ty));
        }
        let plist = if params.is_empty() {
            "void".to_string()
        } else {
            params.join(", ")
        };
        let linkage = self.linkage_of(f, self.decl_linkage());
        format!("{}{}{linkage}{ret_ct} {}({plist})", self.never_inline(&f.name), self.keeps_caller(f), c_fn_name(&f.name))
    }

    /// The functions in C that this program calls. Most are small ones that call the real one, see `c_code`.
    fn emit_c_fn_decls(&mut self) {
        let mut names: Vec<&String> = self.registry.c_functions.iter().collect();
        if names.is_empty() {
            return;
        }
        names.sort();
        self.out.push_str(C_ITEMS);
        // Whether C can write a `bool` of Kraken, or gives one of its own that Kraken can change.
        let is_bool = |ty: &Type| match ty.in_sum() {
            Type::CPtr { mutable: true, inner } | Type::Ref { mutable: true, inner } => **inner == Type::Bool,
            _ => false,
        };
        let has_bool = |ty: &Type| {
            let f = ty.in_sum().behind_pointers().as_fn();
            is_bool(ty) || f.is_some_and(|f| f.params.iter().any(is_bool))
        };
        let sigs = names.iter().filter_map(|name| self.registry.functions.get(*name));
        if sigs.flat_map(|sig| &sig.params).any(|(_, ty, _)| has_bool(ty)) {
            self.out.push_str(C_BOOLS);
        }
        if self.crashes.is_some() {
            self.out.push_str(C_EDGE);
        }
        if !self.waits_in_c.is_empty() {
            self.out.push_str(HOLDS);
        }
        let functions = names.into_iter().filter_map(|name| self.registry.functions.get(name));
        let (itself, functions): (Vec<&FnSig>, Vec<&FnSig>) =
            functions.partition(|sig| self.registry.calls_itself(&sig.name));
        self.emit_words(&functions);
        if !itself.is_empty() {
            self.out.push_str(C_NAMES);
            self.emit_copies(&itself);
        }
        for sig in itself {
            let types: Vec<String> = sig.params.iter().map(|(_, ty, _)| self.c_type(ty)).collect();
            let types = if types.is_empty() { "void".to_string() } else { types.join(", ") };
            // That of a library can have another name for the linker.
            let name = self.module.c_names.get(&sig.name).cloned().unwrap_or_else(|| without_modules(&sig.name));
            let result = self.c_type(&sig.return_type);
            let c_name = c_fn_name(&sig.name);
            writeln!(self.out, "KR_CALM {result} {c_name}({types}) KR_C_NAME(\"{name}\");").unwrap();
            if sig.params.iter().any(|(_, ty, _)| self.goes_by_address(ty)) {
                let types = sig.params.iter().map(|(_, ty, _)| {
                    if self.goes_by_address(ty) { format!("{}*", self.c_type(ty)) } else { self.c_type(ty) }
                });
                let types = types.collect::<Vec<_>>().join(", ");
                writeln!(self.out, "KR_CALM {result} {c_name}{IN_PLACE}({types}) KR_C_NAME(\"{name}\");").unwrap();
            }
            if RESULT_BY_ADDRESS && self.registry.gives_in_memory(&sig.name) {
                let types: String = sig.params.iter().map(|(_, ty, _)| format!(", {}", self.c_type(ty))).collect();
                writeln!(self.out, "KR_CALM void {c_name}{INTO}({result}*{types}) KR_C_NAME(\"{name}\");").unwrap();
            }
        }
        for sig in functions {
            // The small function knows the real type of a function pointer.
            let c_type = |ty: &Type| if ty.in_sum().as_fn().is_some() { "void*".to_string() } else { self.c_type(ty) };
            let types: Vec<String> = sig
                .params
                .iter()
                .map(|(_, ty, _)| match self.way_to_c(ty) {
                    CWay::Itself => c_type(ty),
                    CWay::Words(count) => format!("KrWords{count}"),
                    // C is done with it when it returns.
                    CWay::Pointer => format!("{} const* __attribute__((noescape))", c_type(ty)),
                })
                .collect();
            let types = if types.is_empty() { "void".to_string() } else { types.join(", ") };
            let result = match self.way_from_c(&sig.return_type) {
                CWay::Words(count) => format!("KrWords{count}"),
                // Whatever C gives as a `bool`, the call makes it 0 or 1.
                _ if sig.return_type == Type::Bool => "uint8_t".to_string(),
                _ => self.c_type(&sig.return_type),
            };
            // A function that C calls can crash, and the list then names who called C.
            let calls_back = sig.params.iter().any(|(_, ty, _)| ty.in_sum().as_fn().is_some());
            let keeps_caller = if calls_back { "KR_KEEPS_CALLER " } else { "" };
            writeln!(self.out, "{keeps_caller}KR_CALM {result} {}({types});", c_fn_name(&sig.name)).unwrap();
        }
    }

    /// The functions that copy a struct from one variable to another, for those that a C function takes or gives in memory.
    /// For a copy like `a = b`, clang splits the struct into its fields and puts some of them into registers, which costs
    /// more than the call itself. In pieces of 16 bytes, all of it goes the same way.
    fn emit_copies(&mut self, functions: &[&'a FnSig]) {
        let mut names = BTreeSet::new();
        for sig in functions {
            let types = sig.params.iter().map(|(_, ty, _)| ty).chain([&sig.return_type]);
            names.extend(types.filter_map(|ty| if let Type::Struct(name) = ty { Some(name.as_str()) } else { None }));
        }
        let size = |name: &str| self.registry.c_layouts[name].size;
        names.retain(|name| (17..=MOST_IN_PIECES).contains(&size(name)));
        if names.is_empty() {
            return;
        }
        self.out.push_str(C_PIECES);
        for name in &names {
            let ty = c_type_name("KrS", name);
            let mut lines = String::new();
            let (mut at, size) = (0, size(name));
            let (whole, half) = match self.registry.smallest_part(name) {
                8.. => ("KrPiece2x8", "KrPiece8"),
                _ => ("KrPiece4x4", "KrPiece2x4"),
            };
            for (piece, len) in [(whole, 16), (half, 8), ("KrPiece4", 4), ("KrPiece1", 1)] {
                while size - at >= len {
                    write!(lines, " KR_PIECE({piece}, {at})").unwrap();
                    at += len;
                }
            }
            let is_plain = if self.registry.goes_by_address(name) { "" } else { " && !defined(__aarch64__)" };
            write!(
                self.out,
                "KR_UNUSED static inline __attribute__((always_inline)) void kr_copy_{ty}({ty}* to, {ty} const* from) {{\n\
                 #if defined(__OPTIMIZE__){is_plain}\n   {lines}\n#else\n    *to = *from;\n#endif\n}}\n"
            )
            .unwrap();
        }
        self.in_pieces = names.into_iter().collect();
    }

    /// Whether a C function gets the address of a copy for an argument of this type. Then a value that nothing reads
    /// afterwards doesn't have to be copied, because the function may change what it gets.
    fn goes_by_address(&self, ty: &Type) -> bool {
        cfg!(target_arch = "aarch64") && matches!(ty, Type::Struct(name) if self.registry.goes_by_address(name))
    }

    /// The locals that get a struct from a C function which writes it into the memory of the caller.
    fn structs_from_c(&self, f: &IrFunction) -> HashSet<LocalId> {
        let insts = f.blocks.iter().flat_map(|block| &block.insts);
        insts
            .filter_map(|inst| match inst {
                IrInst::Call { dst, callee: IrCallee::Function(name), .. } if self.registry.gives_in_memory(name) => {
                    *dst
                }
                _ => None,
            })
            .collect()
    }

    /// The locals that get a value from a function of the program which writes it into the memory of the caller.
    fn large_results(&self, f: &IrFunction) -> HashSet<LocalId> {
        let insts = f.blocks.iter().flat_map(|block| &block.insts);
        let results = insts.filter_map(|inst| match inst {
            IrInst::Call { dst, callee: IrCallee::Function(name), .. } if !self.registry.c_by_name.contains(name) => *dst,
            _ => None,
        });
        results.filter(|id| self.registry.is_large(&f.locals[*id].ty)).collect()
    }

    /// The arguments that a C function on ARM can get itself, and not a copy. It may change them, so nothing can read their
    /// values afterwards: either this call is all that ever reads the local, as in `draw(turn(ball))`, or the next
    /// instruction with the local writes all of it, as in `ball = turn(ball)`. Each has the place of the call with it.
    fn structs_given_away(&self, f: &IrFunction) -> HashSet<(BlockId, usize, LocalId)> {
        let given: HashSet<LocalId> = f.given().collect();
        let by_address = |inst: &IrInst| -> Vec<LocalId> {
            let IrInst::Call { callee: IrCallee::Function(name), args, .. } = inst else { return Vec::new() };
            let is_possible = |arg: &LocalId| {
                self.goes_by_address(&f.locals[*arg].ty)
                    && args.iter().filter(|other| *other == arg).count() == 1
                    && !given.contains(arg)
                    && !self.func.addr_taken.contains(arg)
            };
            if !self.registry.calls_itself(name) {
                return Vec::new();
            }
            args.iter().copied().filter(is_possible).collect()
        };
        let insts = f.blocks.iter().flat_map(|block| &block.insts);
        let wanted: HashSet<LocalId> = insts.flat_map(by_address).collect();
        let mut found = HashSet::new();
        if wanted.is_empty() {
            return found;
        }
        let (mut writes, mut reads) = (HashMap::new(), HashMap::new());
        for block in &f.blocks {
            for inst in &block.insts {
                visit_inst_reads(inst, &mut |id| *reads.entry(id).or_insert(0) += 1);
                visit_inst_defs(inst, &mut |id| *writes.entry(id).or_insert(0) += 1);
            }
            visit_term_reads(&block.term, &mut |id| *reads.entry(id).or_insert(0) += 1);
        }
        let is_only_for_this = |id: &LocalId| writes.get(id) == Some(&1) && reads.get(id) == Some(&1);
        for block in &f.blocks {
            let mut written = HashSet::new();
            for (at, inst) in block.insts.iter().enumerate() {
                let all = by_address(inst).into_iter().filter(|id| is_only_for_this(id) && written.contains(id));
                found.extend(all.map(|id| (block.id, at, id)));
                visit_inst_defs(inst, &mut |id| _ = written.insert(id));
            }
            // From the end to the start: the locals that are written before anything reads them.
            written.clear();
            for (at, inst) in block.insts.iter().enumerate().rev() {
                visit_inst_defs(inst, &mut |id| _ = written.insert(id));
                let all = by_address(inst).into_iter().filter(|id| written.contains(id));
                found.extend(all.map(|id| (block.id, at, id)));
                visit_inst_reads(inst, &mut |id| _ = written.remove(&id));
            }
        }
        found
    }

    /// Declares what an instruction writes here, if that isn't done at the start of the function.
    fn declare_now(&mut self, f: &IrFunction, inst: &IrInst) {
        visit_inst_defs(inst, &mut |id| {
            if self.func.declared_later.remove(&id) {
                writeln!(self.out, "    KR_UNUSED {} v{id};", self.declared_type(f, id)).unwrap();
            }
        });
    }

    /// The large structs on the way to C or back that only one of the next instructions reads, as in `ball = turn(ball)`,
    /// `draw(turn(ball))` or `game.ball = turn(game.ball)`: where the first one is made, and the instruction that reads
    /// the last one. Each variable of a function keeps its own place on the stack until the end. With a block of C around
    /// these instructions, they share one. Also gives the copies for the arguments, which are declared in the block too.
    fn blocks_for_results(
        &self,
        f: &IrFunction,
        fold_plan: &FnFoldPlan,
        can_move: impl Fn(&LocalId) -> bool,
    ) -> (HashMap<(BlockId, usize), usize>, HashSet<LocalId>) {
        let (mut found, mut inside) = (HashMap::new(), HashSet::new());
        let is_direct = |inst: &IrInst| matches!(inst, IrInst::Call { callee: IrCallee::Function(name), .. } if self.registry.calls_itself(name));
        if !f.blocks.iter().flat_map(|block| &block.insts).any(is_direct) {
            return (found, inside);
        }
        let (mut reads, mut writes) = (HashMap::new(), HashMap::new());
        for block in &f.blocks {
            for inst in &block.insts {
                visit_inst_reads(inst, &mut |id| *reads.entry(id).or_insert(0) += 1);
                visit_inst_defs(inst, &mut |id| *writes.entry(id).or_insert(0) += 1);
            }
            visit_term_reads(&block.term, &mut |id| *reads.entry(id).or_insert(0) += 1);
        }
        let is_for_one = |id: &LocalId| reads.get(id) == Some(&1) && writes.get(id) == Some(&1);
        let result = |inst: &IrInst| match inst {
            IrInst::Call { dst: Some(dst), callee: IrCallee::Function(name), .. }
                if self.registry.gives_in_memory(name) && self.func.declared_later.contains(dst) && is_for_one(dst) =>
            {
                Some(*dst)
            }
            _ => None,
        };
        let reads_it = |inst: &IrInst, id: LocalId| {
            let mut is_read = false;
            visit_inst_reads(inst, &mut |read| is_read |= read == id);
            is_read
        };
        for block in &f.blocks {
            let insts = &block.insts;
            let folded = fold_plan.foldable_insts.get(&block.id);
            let writes_code = |at: &usize| folded.is_none_or(|folded| !folded.contains(at));
            let mut free = 0; // all before this is in another block already
            for first in 0..insts.len() {
                if first < free || !is_direct(&insts[first]) {
                    continue;
                }
                // Each result goes to the next instruction, and the last one keeps nothing in the block.
                let mut last = first;
                while let Some(dst) = result(&insts[last]).filter(|_| is_direct(&insts[last])) {
                    match (last + 1..insts.len()).find(writes_code).filter(|next| reads_it(&insts[*next], dst)) {
                        Some(next) => last = next,
                        None => break,
                    }
                }
                let can_end = matches!(
                    &insts[last],
                    IrInst::CopyLocal { .. }
                        | IrInst::StorePlace { .. }
                        | IrInst::LoadPlace { .. }
                        | IrInst::Call { callee: IrCallee::Function(_), .. }
                );
                if !can_end {
                    continue;
                }
                let mut start = first;
                for at in (free..first).rev().filter(writes_code) {
                    let is_argument = |copy: &LocalId| {
                        insts[first..=last].iter().any(|inst| is_direct(inst) && reads_it(inst, *copy))
                            && self.registry.is_large_in_c(&f.locals[*copy].ty)
                            && is_for_one(copy)
                            && can_move(copy)
                            && !self.func.addr_taken.contains(copy)
                            && !self.func.skipped_alias_defs.contains(copy)
                    };
                    let Some(copy) = self::copy(&insts[at]).filter(is_argument) else { break };
                    inside.insert(copy);
                    start = at;
                }
                if start < last {
                    found.insert((block.id, start), last);
                    free = last + 1;
                }
            }
        }
        (found, inside)
    }

    /// The structs that don't fit in registers and that a C function on x86-64 gets or gives.
    fn structs_by_value(&self, f: &IrFunction) -> HashSet<LocalId> {
        let mut found = HashSet::new();
        for inst in f.blocks.iter().flat_map(|block| &block.insts) {
            if let IrInst::Call { dst, callee: IrCallee::Function(name), args, .. } = inst
                && RESULT_BY_ADDRESS
                && self.registry.calls_itself(name)
            {
                let is_large = |id: &LocalId| self.registry.is_large_in_c(&f.locals[*id].ty);
                found.extend(args.iter().chain(dst).copied().filter(is_large));
            }
        }
        found
    }

    /// The type of a local where it is declared. clang copies a large struct with `rep movsq` to the place for the
    /// arguments, and that takes up to 30% longer if the place doesn't start at a multiple of 64. With one such variable,
    /// clang starts that place at a multiple of 64 too. It takes up to 63 bytes of stack for each variable.
    ///
    /// Two fields of 8 bytes are often copied at once, which is slower if they don't start at a multiple of 16. clang does
    /// this by itself for a struct that starts as zero, but not for one that is declared with its value. But a variable with
    /// an alignment of its own can't be in the place for the result from the start, so what the function returns gets none.
    fn declared_type(&self, f: &IrFunction, id: LocalId) -> String {
        let ty = self.local_c_type(f, id);
        let is_long = || self.size_in_c(self.local_type(id)) > MOST_ANYWHERE;
        let is_struct = || matches!(&f.locals[id].ty, Type::Struct(_)) && self.registry.is_large(&f.locals[id].ty);
        let is_returned = || f.blocks.iter().any(|block| matches!(block.term, IrTerm::Return(Some(result)) if result == id));
        if self.func.by_value.contains(&id) && is_long() {
            format!("_Alignas(64) {ty}")
        } else if self.func.declared_later.contains(&id) && is_struct() && !is_returned() {
            format!("_Alignas(16) {ty}")
        } else {
            ty
        }
    }

    fn size_in_c(&self, ty: &Type) -> usize {
        match ty {
            Type::Struct(name) => self.registry.c_layouts.get(name).map_or(0, |layout| layout.size),
            _ => 0,
        }
    }

    /// Whether `dst = place` reads an item for a C function that wants it at a multiple of 8, and the item is at one, but
    /// clang can't know that because of its type, such as four `f32`. Without that, clang makes one more copy.
    /// All memory of a list starts at a multiple of 16. A `&[T]` can lead to an array in a struct.
    fn is_item_at_8(&self, dst: LocalId, place: &IrPlace) -> bool {
        let is_in_list = matches!(place, IrPlace::Index { container_ty: Type::List(_), auto_deref_count: 0, .. });
        is_in_list && self.func.by_value.contains(&dst) && self.size_in_c(self.local_type(dst)).is_multiple_of(8)
    }

    /// Writes `dst = src` in pieces, if both are on the way from one call to the next.
    fn copies_in_pieces(&mut self, dst: LocalId, src: LocalId) -> bool {
        let is_variable = |id| self.func.on_the_way.contains(&id) && self.val_expr(id) == format!("v{id}");
        let Type::Struct(name) = self.local_type(dst) else { return false };
        if !is_variable(dst) || !is_variable(src) {
            return false;
        }
        writeln!(self.out, "    kr_copy_{}(&v{dst}, &v{src});", c_type_name("KrS", name)).unwrap();
        true
    }

    /// The locals with a struct that a call of C gives, or that go to one, and those between two calls. Where the program
    /// changes one field in between, clang copies better if it knows the fields.
    fn structs_on_the_way(&self, f: &IrFunction) -> HashSet<LocalId> {
        let mut found = HashSet::new();
        if self.in_pieces.is_empty() {
            return found;
        }
        let is_one =
            |id: &LocalId| matches!(&f.locals[*id].ty, Type::Struct(name) if self.in_pieces.contains(&name[..]));
        let (mut copies, mut changed) = (Vec::new(), HashSet::new());
        for inst in f.blocks.iter().flat_map(|block| &block.insts) {
            match inst {
                IrInst::StorePlace { place: IrPlace::Local(dst), val } if is_one(dst) => copies.push((*dst, *val)),
                IrInst::StorePlace { place, .. } => changed.extend(place_root_local_cg(place)),
                IrInst::Call { dst, callee: IrCallee::Function(name), args, .. }
                    if self.registry.calls_itself(name) =>
                {
                    found.extend(args.iter().chain(dst).copied().filter(is_one));
                }
                IrInst::CopyLocal { dst, src } if is_one(dst) => copies.push((*dst, *src)),
                _ => {}
            }
        }
        for all in [&mut found, &mut changed] {
            loop {
                let before = all.len();
                for (dst, src) in &copies {
                    if all.contains(dst) || all.contains(src) {
                        all.extend([*dst, *src]);
                    }
                }
                if all.len() == before {
                    break;
                }
            }
        }
        found.retain(|id| !changed.contains(id) || self.size_in_c(&f.locals[*id].ty) > MOST_IN_FIELDS);
        found
    }

    /// What turns a struct into numbers and back, for each struct that goes to C or comes from there in this way.
    fn emit_words(&mut self, functions: &[&FnSig]) {
        let mut found = BTreeMap::new();
        for sig in functions {
            let args = sig.params.iter().map(|(_, ty, _)| (ty, self.way_to_c(ty)));
            for (ty, way) in args.chain([(&sig.return_type, self.way_from_c(&sig.return_type))]) {
                if let CWay::Words(count) = way {
                    found.insert(self.c_type(ty), count);
                }
            }
        }
        for count in found.values().collect::<BTreeSet<_>>() {
            writeln!(self.out, "typedef struct {{ uint64_t all[{count}]; }} KrWords{count};").unwrap();
        }
        for (ty, count) in &found {
            write!(
                self.out,
                "KR_UNUSED static inline KrWords{count} kr_words_{ty}({ty} v) {{\n    \
                 KrWords{count} words;\n    memcpy(&words, &v, sizeof(v));\n    return words;\n}}\n\
                 KR_UNUSED static inline {ty} kr_of_words_{ty}(KrWords{count} words) {{\n    \
                 {ty} v;\n    memcpy(&v, &words, sizeof(v));\n    return v;\n}}\n"
            )
            .unwrap();
        }
    }

    fn emit_fn_decls(&mut self) {
        self.emit_c_fn_decls();
        self.out.push_str("/* Forward function declarations */\n");
        for f in self.all_functions() {
            if !self.in_one_file.contains(&f.name) {
                writeln!(self.out, "{};", self.fn_decl_sig_string(f)).unwrap();
                self.emit_places_decl(f);
            }
        }
        self.out.push('\n');
    }

    /// The same for a program in parts, in the order of the program.
    fn fn_decls(&self) -> Vec<Declared> {
        let mut declared = Vec::new();
        for f in self.all_functions().filter(|f| !self.in_one_file.contains(&f.name)) {
            declared.push(Declared { name: c_fn_name(&f.name), line: format!("{};\n", self.fn_decl_sig_string(f)) });
            if !self.module.sources.is_empty() {
                let name = format!("kr_at_{}", c_fn_name(&f.name));
                declared.push(Declared { line: format!("extern const KrAt {name}[] KR_HIDDEN;\n"), name });
            }
        }
        declared
    }

    fn emit_fn_defs(&mut self) {
        for f in self.all_functions() {
            self.emit_fn(f);
        }
    }

    /// A pointer to the place of a check. Only a check that fails reads what is there.
    ///
    /// The code has only the number of the check in its function, so it stays the same if the function moves to
    /// another line.
    fn at(&self, at: Span) -> String {
        // Code that the compiler makes has places after the end of all files.
        let is_in_a_file = self.module.sources.last().is_some_and(|(file, start)| at.start <= start + file.src.len());
        if !is_in_a_file || at == Span::default() {
            return "NULL".into();
        }
        let mut checks = self.checks.borrow_mut();
        let next = Check { number: checks.len(), below: 0, with_last: false };
        let number = checks.entry(at).or_insert(next).number;
        format!("&kr_at_{}[{number}]", self.checks_of)
    }

    /// The same for the check of an index, or of the start and the end of a part. The table also gets which of these numbers
    /// can be negative, so that the message shows `-1` and not a very large number.
    fn at_index(&self, at: Span, numbers: &[LocalId]) -> String {
        let place = self.at(at);
        if let Some(check) = self.checks.borrow_mut().get_mut(&at) {
            for (i, number) in numbers.iter().enumerate() {
                check.below |= u8::from(can_be_negative(self.local_type(*number))) << i;
            }
        }
        place
    }

    /// The same for a part that can have a `..=`, with the type of its last position.
    fn at_part(&self, at: Span, numbers: &[LocalId], last: Option<IntType>) -> String {
        let place = self.at_index(at, numbers);
        if let (Some(last), Some(check)) = (last, self.checks.borrow_mut().get_mut(&at)) {
            check.with_last = true;
            check.below |= u8::from(can_be_negative(&Type::Int(last))) << 1;
        }
        place
    }

    /// The condition of an `assert`, as the program has it, for its message. One in several lines becomes one line, and one
    /// with a comment in it isn't shown.
    fn condition(&self, at: Span) -> Option<String> {
        // In `assert(on)` with `on: &bool`, the checker has put a `*` in front.
        let at = at.shown();
        let sources = &self.module.sources;
        let (file, start) = sources.get(sources.partition_point(|(_, start)| *start <= at.start).checked_sub(1)?)?;
        let is_in_the_file = at != Span::default() && at.end - start <= file.src.len();
        let text = is_in_the_file.then(|| file.slice(Span::new(at.start - start, at.end - start)))?;
        let lines: Vec<&str> = text.lines().map(str::trim).collect();
        (lines.len() == 1 || !text.contains("//")).then(|| lines.join(" "))
    }

    /// Goes in front of a call, for the list of functions that a crash shows. `calls.rs` reads it.
    ///
    /// It is only a number for the same reason as in `at`.
    fn call_at(&self, at: Span) -> String {
        let mut calls = self.calls.borrow_mut();
        calls.push(at);
        calls::mark(calls.len())
    }

    /// The tables with the places of all checks.
    fn emit_checks(&mut self) {
        let sources = &self.module.sources;
        for (name, checks) in &self.all_checks {
            writeln!(self.out, "const KrAt kr_at_{name}[] KR_HIDDEN = {{").unwrap();
            for (at, check) in checks {
                let (file, start) = &sources[sources.partition_point(|(_, start)| *start <= at.start) - 1];
                let text = file.slice(Span::new(at.start - start, at.end - start));
                // The text between two values can start with a space, a `)` or a comment.
                let mut rest = text.trim_start_matches(|c: char| c == ')' || c.is_whitespace());
                while let Some((_, after)) = rest.strip_prefix("//").and_then(|comment| comment.split_once('\n')) {
                    rest = after.trim_start_matches(|c: char| c == ')' || c.is_whitespace());
                }
                let (line, col) = file.line_col(at.start - start + text.len() - rest.len());
                writeln!(self.out, "    {{\"{}\", {line}, {col}, {}, {}}},", escape_c_str(&file.name), check.below, u8::from(check.with_last)).unwrap();
            }
            self.out.push_str("};\n");
        }
    }

    fn val_expr(&self, id: LocalId) -> String {
        self.func.folded_exprs
            .get(&id)
            .or_else(|| self.func.fn_const_exprs.get(&id))
            .cloned()
            .unwrap_or_else(|| format!("v{id}"))
    }

    fn hoist_ptr_type(&self, h: &HoistEntry) -> (&'static str, String) {
        let restrict = if h.is_shared { "" } else { " restrict" };
        if h.is_str {
            ("ptr", format!("uint8_t const*{restrict}"))
        } else {
            let ct = self.c_type(&h.elem_ty);
            if h.is_mut {
                ("data", format!("{ct}*{restrict}"))
            } else {
                ("data", format!("{ct} const*{restrict}"))
            }
        }
    }

    fn emit_promo_var_decls(&mut self, promo: &LoopPromoPlan) {
        if let Some(sr) = &promo.struct_ref {
            let ct = self.c_type(&sr.elem_ty);
            writeln!(self.out, "    KR_UNUSED {ct} {} = {{0}};", sr.elem_var).unwrap();
        }
        for sp in &promo.scalar_bufs {
            let ct = self.c_type(&sp.elem_ty);
            writeln!(self.out, "    KR_UNUSED {ct} {} = {{0}};", sp.scalar_var).unwrap();
        }
    }

    fn emit_block_with_promo(
        &mut self,
        f: &IrFunction,
        bb: &IrBlock,
        fold_plan: &FnFoldPlan,
        promo: Option<&LoopPromoPlan>,
        next_bb: Option<BlockId>,
    ) {
        if let Some(p) = promo {
            self.func.active_struct_promo = p.struct_ref.clone();
            self.func.active_scalar_promos.clear();
            for sp in &p.scalar_bufs {
                for &k in &sp.buf_keys {
                    self.func.active_scalar_promos.insert(k, sp.scalar_var.clone());
                }
            }
            self.func.active_scalar_promo_idxs = p.idx_aliases.clone();
            if bb.id == p.body_entry {
                for sp in &p.scalar_bufs {
                    writeln!(
                        self.out,
                        "    {} = {}[(size_t)v{}];",
                        sp.scalar_var, sp.ptr_name, sp.idx_local
                    )
                    .unwrap();
                }
            }
            if bb.id == p.step_bb {
                if let Some(sr) = &p.struct_ref {
                    writeln!(
                        self.out,
                        "    {}[(size_t)v{}] = {};",
                        sr.ptr_name, sr.idx_local, sr.elem_var
                    )
                    .unwrap();
                }
                for sp in &p.scalar_bufs {
                    writeln!(
                        self.out,
                        "    {}[(size_t)v{}] = {};",
                        sp.ptr_name, sp.idx_local, sp.scalar_var
                    )
                    .unwrap();
                }
            }
        }
        self.emit_block_body(f, bb, fold_plan, next_bb);
        if promo.is_some() {
            self.func.active_struct_promo = None;
            self.func.active_scalar_promos.clear();
            self.func.active_scalar_promo_idxs.clear();
        }
    }

    fn local_c_type(&self, f: &IrFunction, id: LocalId) -> String {
        if self.func.map_loops.contains(&id) { "KrMapLoop".to_string() } else { self.c_type(&f.locals[id].ty) }
    }

    /// The name of the C function for `retain` or `sort_by` with the closure in this local, without the function around it.
    fn items_fn(&self, op: ItemsOp, closure: LocalId) -> String {
        format!("kr_{}_{}_{closure}", op.name(), self.checks_of)
    }

    /// Writes the C functions for `retain` and `sort_by` in `f`. Each call gets its own, so that the C compiler can put the
    /// code of the closure in there.
    fn emit_items_fns(&mut self, f: &IrFunction) {
        let mut done = HashSet::new();
        for inst in f.blocks.iter().flat_map(|block| &block.insts) {
            let IrInst::Call { callee: IrCallee::List { op, item, function }, args, .. } = inst else { continue };
            let closure = args[1];
            if !done.insert((*op, closure)) {
                continue;
            }
            let ty = &f.locals[closure].ty;
            let (_, takes) = ty.as_closure().expect("a closure");
            let value_at = |at: &str| match &takes.params[0] {
                Type::StrView if *item == Type::Str => format!("kr_str_as_view({at})"),
                Type::Ref { .. } if takes.params[0] != *item => self.ref_to(item, &format!("*({at})")),
                // The closure closes what it gets, and the list keeps its own.
                ty if self.registry.counts_copies(ty) => self.emit_clone_expr(ty, &format!("*({at})")),
                _ => format!("*({at})"),
            };
            // The closure can change what it gets.
            let item_at = |at: &str| match &takes.params[0] {
                ty if self.is_given_by_address(ty) => format!("({}[1]){{{}}}", self.c_type(ty), value_at(at)),
                _ => value_at(at),
            };
            let (a, b) = (item_at("a"), item_at("b"));
            let code = function.as_ref().map_or("f->code".to_string(), |name| c_fn_name(name));
            let end = format!("{}_{closure}", self.checks_of);
            let (ct, head) = (self.c_type(item), self.c_type(ty.behind_pointers()));
            write!(self.out, "typedef {ct} ITEM_{end};\ntypedef {head} const* CLOSURE_{end};\n").unwrap();
            let template = match op {
                ItemsOp::Retain => {
                    let close = self.emit_drop_call(item, "(a)");
                    let (closes, close) = (close.is_some(), close.unwrap_or("((void)(a))".to_string()));
                    writeln!(self.out, "#define KEEP_{end}(a) {code}(f, {a})").unwrap();
                    writeln!(self.out, "#define CLOSES_{end} {closes}\n#define CLOSE_{end}(a) {close}").unwrap();
                    include_str!("c_code/retain.h")
                }
                ItemsOp::SortBy => {
                    writeln!(self.out, "#define BEFORE_{end}(a, b) {code}(f, {a}, {b})").unwrap();
                    include_str!("c_code/sort_by.h")
                }
            };
            // Without the comment for the readers of the template.
            let template = template.split_once("*/\n").map_or(template, |(_, code)| code);
            writeln!(self.out, "{}", template.replace("_X", &format!("_{end}"))).unwrap();
        }
    }

    /// Declares the structs of the closures in `f` that are made for the variables `here`.
    fn declare_closures(&mut self, f: &IrFunction, here: impl Fn(&LocalId) -> bool) {
        for inst in f.blocks.iter().flat_map(|block| &block.insts) {
            if let IrInst::MakeClosure { dst, function, .. } = inst
                && here(dst)
            {
                writeln!(self.out, "    KR_UNUSED KrOutside_{} k{dst};", c_fn_name(function)).unwrap();
            }
        }
    }

    fn emit_outlined_loop_helper(
        &mut self,
        f: &IrFunction,
        ridx: usize,
        lh: &LoopHoistRegion,
        outline: &LoopOutlinePlan,
        fold_plan: &FnFoldPlan,
        guards: &[Guard],
    ) {
        let guards: Vec<Guard> = guards.iter().filter(|guard| outline.local_vars.contains(&guard.local)).cloned().collect();
        let given = [outline.live_ins.as_slice(), &outline.live_outs].concat();
        let guards = self.guards_of(f, &guards, &given);
        self.out.push_str(&guards.before);
        let mut params = Vec::new();
        let mut void_suppressions = Vec::new();

        for fh in &outline.fn_hoists_used {
            let (_, ptr_ty) = self.hoist_ptr_type(fh);
            let pn = format!("_d_v{}", fh.root_local);
            let ln = format!("_l_v{}", fh.root_local);
            params.push(format!("{ptr_ty} {pn}"));
            params.push(format!("size_t {ln}"));
            void_suppressions.push(pn);
            void_suppressions.push(ln);
        }
        for h in &lh.entries {
            let (_, ptr_ty) = self.hoist_ptr_type(h);
            let pn = format!("_d{ridx}_v{}", h.root_local);
            let ln = format!("_l{ridx}_v{}", h.root_local);
            params.push(format!("{ptr_ty} {pn}"));
            params.push(format!("size_t {ln}"));
            void_suppressions.push(pn);
            void_suppressions.push(ln);
        }
        for &id in &outline.live_ins {
            let ct = self.local_c_type(f, id);
            params.push(format!("{ct} v{id}"));
            void_suppressions.push(format!("v{id}"));
        }
        for &id in &outline.live_outs {
            let ct = self.local_c_type(f, id);
            params.push(format!("{ct}* restrict _out_v{id}"));
            void_suppressions.push(format!("_out_v{id}"));
        }

        let plist = if params.is_empty() {
            "void".to_string()
        } else {
            params.join(", ")
        };
        writeln!(
            self.out,
            "KR_UNUSED static inline void {}({plist}) {{",
            outline.helper_name
        )
        .unwrap();
        for name in &void_suppressions {
            writeln!(self.out, "    (void){name};").unwrap();
        }
        for &id in &outline.live_outs {
            let ct = self.local_c_type(f, id);
            // Also if the loop only sets it: a loop that doesn't get there leaves the old value.
            writeln!(self.out, "    KR_UNUSED {ct} v{id} = *_out_v{id};").unwrap();
        }
        for &id in outline.local_vars.iter().filter(|id| !guards.in_struct.contains(id)) {
            let ct = self.declared_type(f, id);
            let start = self.start_value(id);
            writeln!(self.out, "    KR_UNUSED {ct} v{id}{start};").unwrap();
        }
        self.declare_closures(f, |id| outline.local_vars.contains(id));
        self.out.push_str(&guards.inside);
        if let Some(promo) = &outline.promo {
            self.emit_promo_var_decls(promo);
        }

        let saved_hoisted = std::mem::take(&mut self.func.hoisted_bufs);
        for fh in &outline.fn_hoists_used {
            let hb = HoistedBuf {
                root_local: fh.root_local,
                ptr_name: format!("_d_v{}", fh.root_local),
                len_name: format!("_l_v{}", fh.root_local),
                elem_ty: fh.elem_ty.clone(),
                is_ref: fh.is_ref,
                is_mut: fh.is_mut,
                is_str: fh.is_str,
            };
            self.func.hoisted_bufs.insert(fh.root_local, hb.clone());
            for &alias in &fh.aliases {
                self.func.hoisted_bufs.insert(alias, hb.clone());
            }
        }
        for h in &lh.entries {
            let hb = HoistedBuf {
                root_local: h.root_local,
                ptr_name: format!("_d{ridx}_v{}", h.root_local),
                len_name: format!("_l{ridx}_v{}", h.root_local),
                elem_ty: h.elem_ty.clone(),
                is_ref: h.is_ref,
                is_mut: h.is_mut,
                is_str: h.is_str,
            };
            self.func.hoisted_bufs.insert(h.root_local, hb.clone());
            for &alias in &h.aliases {
                self.func.hoisted_bufs.insert(alias, hb.clone());
            }
        }
        self.func.active_exit_bb = Some(outline.exit_bb);

        let helper_bbs: Vec<BlockId> = lh
            .region
            .body_blocks
            .iter()
            .copied()
            .filter(|&body_id| {
                body_id == outline.entry_bb || outline.internal_targeted_bbs.contains(&body_id)
            })
            .collect();
        let mut helper_labels: HashSet<BlockId> = HashSet::new();
        let needs_entry_jump = helper_bbs.first().copied() != Some(outline.entry_bb);
        if needs_entry_jump {
            helper_labels.insert(outline.entry_bb);
        }
        for (idx, &body_id) in helper_bbs.iter().enumerate() {
            let next_bb = helper_bbs.get(idx + 1).copied();
            record_term_labels(
                &f.blocks[body_id].term,
                next_bb,
                Some(outline.exit_bb),
                &mut helper_labels,
            );
        }

        if needs_entry_jump {
            writeln!(self.out, "    goto bb{};", outline.entry_bb).unwrap();
        }
        for (idx, &body_id) in helper_bbs.iter().enumerate() {
            let next_bb = helper_bbs.get(idx + 1).copied();
            if helper_labels.contains(&body_id) {
                writeln!(self.out, "bb{body_id}:;").unwrap();
            }
            self.emit_block_with_promo(
                f,
                &f.blocks[body_id],
                fold_plan,
                outline.promo.as_ref(),
                next_bb,
            );
        }
        if outline.exit_targeted {
            writeln!(self.out, "_kr_loop_exit:;").unwrap();
            for &id in &outline.live_outs {
                writeln!(self.out, "    *_out_v{id} = v{id};").unwrap();
            }
            let done = if guards.in_struct.is_empty() { "" } else { "kr_own.done = true; " };
            writeln!(self.out, "    {done}return;").unwrap();
        }
        writeln!(self.out, "{}}}\n", guards.after()).unwrap();

        self.func.active_exit_bb = None;
        self.func.hoisted_bufs = saved_hoisted;
    }

    /// Writes a function, and remembers which others are in its code.
    fn emit_fn(&mut self, f: &'a IrFunction) {
        let (start, before) = (self.out.len(), self.callers.len());
        self.func = OfFunction {
            locals: &f.locals,
            map_loops: map_loops(f),
            kept_branches: kept_branches(f),
            ..OfFunction::default()
        };
        self.emit_code_of(f);
        self.name_values(f, start);
        self.func = OfFunction::default();
        let uses = functions_in(&self.out[start..]);
        match self.callers.get_mut(before) {
            Some(caller) => caller.uses = uses,
            None => self.used.extend(uses),
        }
    }

    fn emit_code_of(&mut self, f: &'a IrFunction) {
        if f.is_called_by_c() {
            return self.emit_way_from_c(f);
        }
        if self.try_emit_std_runtime_fn(f) {
            return;
        }

        let cname = c_fn_name(&f.name);
        self.checks_of.clone_from(&cname);
        self.emit_items_fns(f);
        let param_ids: HashSet<LocalId> = f.given().collect();

        // Only consider basic blocks actually targeted by a jump/branch/switch (plus entry `bb0`).
        let mut targeted_bbs: HashSet<usize> = HashSet::new();
        for bb in &f.blocks {
            match &bb.term {
                IrTerm::Jump(t) => {
                    targeted_bbs.insert(*t);
                }
                IrTerm::Branch {
                    then_bb, else_bb, ..
                }
                | IrTerm::BranchLikely {
                    then_bb, else_bb, ..
                } => {
                    targeted_bbs.insert(*then_bb);
                    targeted_bbs.insert(*else_bb);
                }
                IrTerm::SwitchTag {
                    cases, default_bb, ..
                } => {
                    for (_, t) in cases {
                        targeted_bbs.insert(*t);
                    }
                    if !self.has_all_cases(bb) {
                        targeted_bbs.insert(*default_bb);
                    }
                }
                IrTerm::Return(_) | IrTerm::Unreachable => {}
            }
        }

        let may_start_empty =
            f.locals.iter().filter(|local| self.may_start_empty(&local.ty)).map(|local| local.id).collect();
        self.func.empty_at_first = written_before_read(f, &targeted_bbs, &may_start_empty);

        // Analyze function-entry hoistable `&[T]` / `&mut [T]` / `&str` parameters,
        // loop-region hoistable local buffers, and intra-block single-use expression folding.
        // C can have a pointer to the items as well, so then only the loops without C get a buffer of their own.
        let has_own_buffers = f.closure.is_none() && !self.reaches_c.in_function(f);
        let fn_hoists = if has_own_buffers { analyze_fn_hoistable_params(f) } else { Vec::new() };
        let fn_hoist_map: HashMap<LocalId, &HoistEntry> = fn_hoists
            .iter()
            .map(|h| (h.root_local, h))
            .collect();
        let mut hoisted_alias_ids: HashSet<LocalId> = HashSet::new();
        self.func.hoisted_bufs.clear();
        for h in &fn_hoists {
            let hb = HoistedBuf {
                root_local: h.root_local,
                ptr_name: format!("_d_v{}", h.root_local),
                len_name: format!("_l_v{}", h.root_local),
                elem_ty: h.elem_ty.clone(),
                is_ref: h.is_ref,
                is_mut: h.is_mut,
                is_str: h.is_str,
            };
            self.func.hoisted_bufs.insert(h.root_local, hb.clone());
            for &alias in &h.aliases {
                self.func.hoisted_bufs.insert(alias, hb.clone());
                hoisted_alias_ids.insert(alias);
            }
        }

        let loop_hoists = plan_loop_region_hoists(f, &targeted_bbs, &self.func.hoisted_bufs, &self.reaches_c);
        let mut region_by_preheader: HashMap<BlockId, usize> = HashMap::new();
        let mut region_body_blocks: HashSet<BlockId> = HashSet::new();
        for (idx, lh) in loop_hoists.iter().enumerate() {
            region_by_preheader.insert(lh.region.preheader, idx);
            for &bid in &lh.region.body_blocks {
                region_body_blocks.insert(bid);
            }
        }

        self.func.addr_taken = collect_fn_addr_taken(f, &targeted_bbs);
        // Something outside has a pointer to each of these.
        self.func.addr_taken.extend(f.captured());
        let fold_plan = analyze_fn_folding(
            f,
            &targeted_bbs,
            self.check_overflow,
            &self.func.hoisted_bufs,
            &self.func.addr_taken,
        );

        // Populate function-wide immutable scalar `Const` folding maps before emitting
        // outlined loop helpers or the function body.
        self.func.fn_const_exprs.clear();
        self.func.fn_const_ints.clear();
        for (&id, cval) in &fold_plan.fn_const_locals {
            let cexpr = self.emit_const(cval);
            let wrapped = if cexpr.starts_with('(') && cexpr.ends_with(')') {
                cexpr
            } else {
                format!("({cexpr})")
            };
            self.func.fn_const_exprs.insert(id, wrapped);
        }
        self.func.fn_const_ints = fold_plan.fn_const_ints.clone();

        // Plan `static inline` loop-region helpers so Clang lowers loop-scoped `restrict`
        // pointers into real LLVM `noalias` parameter attributes.
        let mut loop_outlines: Vec<Option<LoopOutlinePlan>> = Vec::with_capacity(loop_hoists.len());
        let mut outlined_preheaders: HashSet<BlockId> = HashSet::new();
        for (ridx, lh) in loop_hoists.iter().enumerate() {
            let outline = plan_loop_outline(
                f,
                &cname,
                ridx,
                lh,
                &fn_hoists,
                &self.func.hoisted_bufs,
                &fold_plan,
                &targeted_bbs,
                &self.func.addr_taken,
                self.check_overflow,
                &self.structs_by_name,
                self.registry,
            );
            if outline.is_some() {
                outlined_preheaders.insert(lh.region.preheader);
            }
            loop_outlines.push(outline);
        }

        // A crash in the middle of a round would lose what is still in the registers, and C doesn't see it there.
        let needs_memory = |region: &IrLoopRegion| {
            self.reaches_c.in_blocks(f, &region.body_blocks)
                || self.crashes.as_ref().is_some_and(|crashes| crashes.can_crash_in(f, &region.body_blocks))
        };
        for (outline, lh) in loop_outlines.iter_mut().zip(&loop_hoists) {
            if let Some(outline) = outline
                && needs_memory(&lh.region)
            {
                outline.promo = None;
            }
        }

        let guards = self.crashes.as_ref().map_or(Vec::new(), |crashes| crashes.guards(f));
        // Each loop with braces of its own is written right after the block before it.
        let mut in_braces: HashMap<BlockId, Place> = HashMap::new();
        for (at, region) in loop_hoists.iter().map(|lh| &lh.region).enumerate() {
            let own = [region.preheader].into_iter().chain(region.body_blocks.iter().copied());
            let place = |(n, id)| (id, Place { braces: Some(at), order: (region.preheader, n) });
            in_braces.extend(own.enumerate().map(place));
        }
        let place = |id| in_braces.get(&id).copied().unwrap_or(Place { braces: None, order: (id, 0) });
        let (from_c, large) = (self.structs_from_c(f), self.large_results(f));
        self.func.on_the_way = self.structs_on_the_way(f);
        self.func.by_value = self.structs_by_value(f);
        // A loop that is a function of its own has variables of its own, and C functions get their structs in another way.
        let is_elsewhere = |id: &LocalId| {
            let in_loop = |outline: &LoopOutlinePlan| {
                [&outline.local_vars, &outline.live_ins, &outline.live_outs].iter().any(|ids| ids.contains(id))
            };
            self.func.on_the_way.contains(id)
                || self.func.by_value.contains(id)
                || self.func.hoisted_bufs.contains_key(id)
                || loop_outlines.iter().flatten().any(in_loop)
        };
        let mut inside = stays_inside(f, self.registry);
        inside.retain(|id, outer| !is_elsewhere(id) && !is_elsewhere(outer));
        let inside = inside;
        // What a crash has to close needs its place from the start of the function on, and then the place around it too.
        let is_guarded = |id: &LocalId| guards.iter().any(|guard| guard.local == *id);
        let not_guarded = inside.iter().filter(|(id, _)| !is_guarded(id)).map(|(id, outer)| (*id, *outer)).collect();
        self.func.declared_later = declared_later(f, &targeted_bbs, &from_c, &large, &not_guarded, place);
        self.func.declared_later.retain(|id| {
            !param_ids.contains(id)
                && !hoisted_alias_ids.contains(id)
                && !self.func.hoisted_bufs.contains_key(id)
                && !guards.iter().any(|guard| guard.local == *id)
                && !loop_outlines.iter().flatten().any(|outline| outline.local_vars.contains(id))
        });
        let is_in_struct = many_to_close(&guards);
        let outermost = |id: LocalId| std::iter::successors(Some(id), |inner| inside.get(inner).copied()).last();
        let is_possible = |id: &LocalId| {
            !is_guarded(id) || !is_in_struct && !outermost(*id).is_some_and(|outer| self.func.declared_later.contains(&outer))
        };
        self.func.inside = inside.iter().filter(|(id, _)| is_possible(id)).map(|(id, outer)| (*id, *outer)).collect();
        // The values of a loop that is a function of its own are guarded there.
        let (loop_guards, guards): (Vec<Guard>, Vec<Guard>) = guards.into_iter().partition(|guard| {
            loop_outlines.iter().flatten().any(|outline| outline.local_vars.contains(&guard.local))
        });

        self.func.written_first = if many_to_close(&guards) || many_to_close(&loop_guards) {
            let guarded = guards.iter().chain(&loop_guards).map(|guard| guard.local).collect();
            written_before_read(f, &targeted_bbs, &guarded)
        } else {
            HashSet::new()
        };

        self.func.given_away = self.structs_given_away(f);
        self.func.given_for_good = if ARGUMENT_BY_ADDRESS { given_for_good(f, self.registry) } else { HashSet::new() };
        let can_move = |id: &LocalId| {
            !param_ids.contains(id)
                && !hoisted_alias_ids.contains(id)
                && !fold_plan.folded_locals.contains(id)
                && !loop_outlines.iter().flatten().any(|outline| outline.local_vars.contains(id))
        };
        let (result_blocks, inside) = self.blocks_for_results(f, &fold_plan, can_move);
        self.func.result_blocks = result_blocks;
        self.func.declared_later.extend(inside);

        // Eliminate dead pure drop flags across non-outlined blocks.
        let guarded = guards.iter().flat_map(Guard::flags).collect();
        let (drop_actions, dead_drop_flags) =
            analyze_pure_drop_flags(f, &targeted_bbs, &param_ids, &self.func.addr_taken, &loop_outlines, &guarded);
        self.func.active_drop_actions = drop_actions;
        let elsewhere = loop_hoists.iter().zip(&loop_outlines).filter(|(_, outline)| outline.is_some());
        let elsewhere = elsewhere.flat_map(|(lh, _)| lh.region.body_blocks.iter().copied().chain([lh.region.preheader])).collect();
        self.func.kept = kept_blocks(f, &BlocksIn { writer: self, f, elsewhere });

        // Plan element register promotion for non-outlined innermost loops.
        let mut fn_loop_promos: Vec<LoopPromoPlan> = Vec::new();
        let mut promo_by_bb: HashMap<BlockId, usize> = HashMap::new();
        for (ridx, region) in f.loop_regions.iter().enumerate() {
            if outlined_preheaders.contains(&region.preheader) {
                continue;
            }
            if region.body_blocks.iter().any(|b| promo_by_bb.contains_key(b)) {
                continue;
            }
            if needs_memory(region) {
                continue;
            }
            let combined_hoisted = if let Some(&lh_idx) = region_by_preheader.get(&region.preheader) {
                let mut m = self.func.hoisted_bufs.clone();
                for h in &loop_hoists[lh_idx].entries {
                    let hb = HoistedBuf {
                        root_local: h.root_local,
                        ptr_name: format!("_d{lh_idx}_v{}", h.root_local),
                        len_name: format!("_l{lh_idx}_v{}", h.root_local),
                        elem_ty: h.elem_ty.clone(),
                        is_ref: h.is_ref,
                        is_mut: h.is_mut,
                        is_str: h.is_str,
                    };
                    m.insert(h.root_local, hb.clone());
                    for &alias in &h.aliases {
                        m.insert(alias, hb.clone());
                    }
                }
                m
            } else {
                self.func.hoisted_bufs.clone()
            };
            if let Some(promo) = analyze_loop_elem_promo(
                f,
                region,
                ridx,
                &targeted_bbs,
                &combined_hoisted,
                &self.func.addr_taken,
                self.check_overflow,
                &self.structs_by_name,
                self.registry,
            ) {
                let pidx = fn_loop_promos.len();
                for &bid in &promo.body_blocks {
                    promo_by_bb.insert(bid, pidx);
                }
                fn_loop_promos.push(promo);
            }
        }

        // Emit outlined `static inline` loop-region helpers before the function body.
        self.func.skipped_alias_defs = if fn_hoists.is_empty() {
            HashSet::new()
        } else {
            hoisted_alias_ids.clone()
        };
        for (ridx, lh) in loop_hoists.iter().enumerate() {
            if let Some(outline) = &loop_outlines[ridx] {
                self.emit_outlined_loop_helper(f, ridx, lh, outline, &fold_plan, &loop_guards);
            }
        }

        // Track which locals/params are actually referenced in reachable blocks so we can
        // skip dead declarations and redundant `(void)v{id};` lines.
        let mut live_locals = vec![false; f.locals.len()];
        for bb in &f.blocks {
            if bb.id != 0 && !targeted_bbs.contains(&bb.id) {
                continue;
            }
            for (ii, inst) in bb.insts.iter().enumerate() {
                if self.func.active_drop_actions.get(&(bb.id, ii)) == Some(&DropAction::Skip) {
                    continue;
                }
                if self.func.active_drop_actions.get(&(bb.id, ii)) == Some(&DropAction::DropUnconditional)
                {
                    if let IrInst::Drop { local, .. } = inst {
                        live_locals[*local] = true;
                    }
                    continue;
                }
                visit_inst_defs(inst, &mut |id| live_locals[id] = true);
                visit_inst_reads(inst, &mut |id| live_locals[id] = true);
            }
            visit_term_reads(&bb.term, &mut |id| live_locals[id] = true);
        }
        for guard in &guards {
            guard.flags().chain([guard.local]).for_each(|id| live_locals[id] = true);
        }
        for lh in &loop_hoists {
            for h in &lh.entries {
                live_locals[h.root_local] = true;
            }
        }
        for outline in loop_outlines.iter().flatten() {
            for &id in &outline.live_ins {
                live_locals[id] = true;
            }
            for &id in &outline.live_outs {
                live_locals[id] = true;
            }
        }

        let given: Vec<LocalId> = f.given().collect();
        let guards = self.guards_of(f, &guards, &given);
        self.out.push_str(&guards.before);
        let kept = self.declare_kept(&cname);
        self.func.has_struct = !guards.in_struct.is_empty();
        self.func.handed_on = f.blocks.iter().filter_map(|bb| self.handed_on_at(bb)).collect();
        let gives_whole = self.func.given_for_good.iter().any(|(_, _, arg)| is_param(f, *arg));
        let parts = self.func.given_for_good.iter().filter(|(_, _, arg)| self.is_part_of_param(f, *arg));
        self.func.comes_back = parts.map(|&(block, at, _)| (block, at)).collect();
        // A call with a whole argument can become a jump, as with a small one, and a function that calls itself 50 million
        // times needs that. Then only the others come back.
        let makes_no_jump = !self.func.handed_on.is_empty() || (!gives_whole && !self.func.comes_back.is_empty());
        if makes_no_jump {
            self.func.comes_back.clear();
        }
        let all_calls = if makes_no_jump { "KR_NO_JUMPS " } else { "" };
        let outside = f.captured();

        let use_noalias_worker = !fn_hoists.is_empty();
        let radix_dispatch = if !use_noalias_worker {
            crate::radix_sort::dispatch_stmt(self.registry, f)
        } else {
            None
        };
        if radix_dispatch.is_some()
            && let Some((pid, _, _)) = f.params.first()
        {
            live_locals[*pid] = true;
        }

        if use_noalias_worker {
            let ret_ct = self.c_type(&Self::fn_ret_type(f));
            let mut params = Vec::new();
            let mut void_names = Vec::new();
            for (pid, _, pty) in &f.params {
                if let Some(h) = fn_hoist_map.get(pid) {
                    let (_, ptr_ty) = self.hoist_ptr_type(h);
                    let pn = format!("_d_v{pid}");
                    let ln = format!("_l_v{pid}");
                    params.push(format!("{ptr_ty} {pn}"));
                    params.push(format!("size_t {ln}"));
                    void_names.push(pn);
                    void_names.push(ln);
                } else {
                    params.push(self.param(f, *pid, pty));
                    void_names.push(format!("v{pid}"));
                }
            }
            let plist = if params.is_empty() {
                "void".to_string()
            } else {
                params.join(", ")
            };
            writeln!(
                self.out,
                "{all_calls}KR_UNUSED static inline {ret_ct} {cname}{NOALIAS}({plist}) {{"
            )
            .unwrap();
            for name in &void_names {
                writeln!(self.out, "    (void){name};").unwrap();
            }
        } else {
            writeln!(self.out, "{all_calls}{} {{", self.fn_sig_string(f)).unwrap();
            for (id, _, _) in &f.params {
                if !live_locals[*id] {
                    writeln!(self.out, "    (void)v{id};").unwrap();
                }
            }
            if f.closure.is_some() && !outside.iter().any(|id| live_locals[*id]) {
                self.out.push_str("    (void)closure;\n");
            }
        }
        let owns = f.closure.as_ref().is_some_and(|closure| closure.owns);
        for id in outside.iter().filter(|id| live_locals[**id]) {
            let ct = self.c_type(&f.locals[*id].ty);
            match owns {
                // The variables are in the closure itself. It only reads them, but a pointer to one has no `const` here.
                true => writeln!(self.out, "    {ct}* const c{id} = &((KrOutside_{cname}*)(uintptr_t)closure)->c{id};")
                    .unwrap(),
                false => {
                    writeln!(self.out, "    {ct}* const c{id} = ((KrOutside_{cname} const*)closure)->c{id};").unwrap()
                }
            }
        }
        let start = self.out.len();

        // Declare live non-folded locals, packing non-pointer locals of the same C type up to 12 per line.
        let mut by_type_order: Vec<String> = Vec::new();
        let mut by_type_ids: HashMap<String, Vec<LocalId>> = HashMap::new();
        for loc in &f.locals {
            if param_ids.contains(&loc.id)
                || !live_locals[loc.id]
                || fold_plan.folded_locals.contains(&loc.id)
                || dead_drop_flags.contains(&loc.id)
                || guards.in_struct.contains(&loc.id)
                || (use_noalias_worker && hoisted_alias_ids.contains(&loc.id))
                || self.func.declared_later.contains(&loc.id)
                || self.func.inside.contains_key(&loc.id)
            {
                continue;
            }
            if loc.ty == Type::Void || loc.ty == Type::Never {
                continue;
            }
            let ct = self.declared_type(f, loc.id);
            if ct.contains('*') {
                writeln!(self.out, "    KR_UNUSED {ct} v{} = {{0}};", loc.id).unwrap();
            } else {
                if !by_type_ids.contains_key(&ct) {
                    by_type_order.push(ct.clone());
                }
                by_type_ids.entry(ct).or_default().push(loc.id);
            }
        }
        for ct in by_type_order {
            let ids = &by_type_ids[&ct];
            for chunk in ids.chunks(12) {
                write!(self.out, "    KR_UNUSED {ct} ").unwrap();
                for (i, id) in chunk.iter().enumerate() {
                    if i > 0 {
                        self.out.push_str(", ");
                    }
                    let start = self.start_value(*id);
                    write!(self.out, "v{id}{start}").unwrap();
                }
                self.out.push_str(";\n");
            }
        }
        for promo in &fn_loop_promos {
            self.emit_promo_var_decls(promo);
        }
        // The ones in a loop with a helper of its own are declared there.
        let in_helper = |id: &LocalId| loop_outlines.iter().flatten().any(|outline| outline.local_vars.contains(id));
        self.declare_closures(f, |id| live_locals[*id] && !in_helper(id));
        self.out.push_str(&guards.inside);
        self.out.push_str(&kept);

        if let Some(dispatch) = radix_dispatch {
            self.out.push_str(&dispatch);
        }

        // Build linear block emission order to elide fallthrough `goto`s and unused labels cleanly.
        let mut emit_order: Vec<BlockId> = Vec::new();
        for bb in &f.blocks {
            if region_body_blocks.contains(&bb.id) {
                continue;
            }
            if bb.id != 0 && !targeted_bbs.contains(&bb.id) {
                continue;
            }
            emit_order.push(bb.id);
            if let Some(&ridx) = region_by_preheader.get(&bb.id)
                && loop_outlines[ridx].is_none()
            {
                for &body_id in &loop_hoists[ridx].region.body_blocks {
                    if targeted_bbs.contains(&body_id) {
                        emit_order.push(body_id);
                    }
                }
            }
        }

        let mut next_bb_map: HashMap<BlockId, Option<BlockId>> =
            HashMap::with_capacity(emit_order.len());
        let mut label_needed: HashSet<BlockId> = HashSet::new();
        for (idx, &bid) in emit_order.iter().enumerate() {
            let next_bb = emit_order.get(idx + 1).copied();
            next_bb_map.insert(bid, next_bb);
            if let Some(&ridx) = region_by_preheader.get(&bid)
                && let Some(outline) = &loop_outlines[ridx]
            {
                if Some(outline.exit_bb) != next_bb {
                    label_needed.insert(outline.exit_bb);
                }
                continue;
            }
            record_term_labels(&f.blocks[bid].term, next_bb, None, &mut label_needed);
        }

        for bb in &f.blocks {
            if region_body_blocks.contains(&bb.id) {
                continue;
            }
            if bb.id != 0 && !targeted_bbs.contains(&bb.id) {
                continue;
            }
            let next_bb = next_bb_map.get(&bb.id).copied().flatten();
            if let Some(&ridx) = region_by_preheader.get(&bb.id) {
                if label_needed.contains(&bb.id) {
                    writeln!(self.out, "bb{}:;", bb.id).unwrap();
                }
                let lh = &loop_hoists[ridx];
                if let Some(outline) = &loop_outlines[ridx] {
                    let mut args = Vec::new();
                    for fh in &outline.fn_hoists_used {
                        args.push(format!("_d_v{}", fh.root_local));
                        args.push(format!("_l_v{}", fh.root_local));
                    }
                    for h in &lh.entries {
                        let list = self.fields_of(h.root_local, h.is_ref);
                        let (data_field, _) = self.hoist_ptr_type(h);
                        args.push(format!("{list}{data_field}"));
                        args.push(format!("{list}len"));
                    }
                    for &id in &outline.live_ins {
                        args.push(format!("v{id}"));
                    }
                    for &id in &outline.live_outs {
                        args.push(format!("&v{id}"));
                    }
                    writeln!(
                        self.out,
                        "    {}({});",
                        outline.helper_name,
                        args.join(", ")
                    )
                    .unwrap();
                    if Some(outline.exit_bb) != next_bb {
                        writeln!(self.out, "    goto bb{};", outline.exit_bb).unwrap();
                    }
                } else {
                    writeln!(self.out, "    {{").unwrap();
                    let mut added_keys: Vec<LocalId> = Vec::new();
                    for h in &lh.entries {
                        let p_name = format!("_d{ridx}_v{}", h.root_local);
                        let l_name = format!("_l{ridx}_v{}", h.root_local);
                        self.emit_hoist_decl("        ", &p_name, &l_name, h);
                        let hb = HoistedBuf {
                            root_local: h.root_local,
                            ptr_name: p_name,
                            len_name: l_name,
                            elem_ty: h.elem_ty.clone(),
                            is_ref: h.is_ref,
                            is_mut: h.is_mut,
                            is_str: h.is_str,
                        };
                        self.func.hoisted_bufs.insert(h.root_local, hb.clone());
                        added_keys.push(h.root_local);
                        for &alias in &h.aliases {
                            self.func.hoisted_bufs.insert(alias, hb.clone());
                            added_keys.push(alias);
                        }
                    }
                    self.emit_block_body(f, bb, &fold_plan, next_bb);
                    for &body_id in &lh.region.body_blocks {
                        if !targeted_bbs.contains(&body_id) {
                            continue;
                        }
                        let body_next = next_bb_map.get(&body_id).copied().flatten();
                        if label_needed.contains(&body_id) {
                            writeln!(self.out, "bb{body_id}:;").unwrap();
                        }
                        let p = promo_by_bb.get(&body_id).map(|&i| &fn_loop_promos[i]);
                        self.emit_block_with_promo(f, &f.blocks[body_id], &fold_plan, p, body_next);
                    }
                    for key in added_keys {
                        self.func.hoisted_bufs.remove(&key);
                    }
                    writeln!(self.out, "    }}").unwrap();
                }
            } else {
                if label_needed.contains(&bb.id) {
                    writeln!(self.out, "bb{}:;", bb.id).unwrap();
                }
                let p = promo_by_bb.get(&bb.id).map(|&i| &fn_loop_promos[i]);
                self.emit_block_with_promo(f, bb, &fold_plan, p, next_bb);
            }
        }

        if !outside.is_empty() {
            let body = self.out.split_off(start);
            with_outside(&body, outside, &mut self.out);
        }
        writeln!(self.out, "{}}}\n", guards.after()).unwrap();
        self.func.has_struct = false;

        if use_noalias_worker {
            writeln!(self.out, "{} {{", self.fn_sig_string(f)).unwrap();
            if let Some(dispatch) = crate::radix_sort::dispatch_stmt(self.registry, f) {
                self.out.push_str(&dispatch);
            }
            let mut call_args = Vec::new();
            for (pid, _, ty) in &f.params {
                if let Some(h) = fn_hoist_map.get(pid) {
                    let list = self.fields_of(*pid, h.is_ref);
                    let (data_field, _) = self.hoist_ptr_type(h);
                    call_args.push(format!("{list}{data_field}"));
                    call_args.push(format!("{list}len"));
                } else {
                    call_args.push(if self.is_given_by_address(ty) { format!("p{pid}") } else { format!("v{pid}") });
                }
            }
            let ret_ty = Self::fn_ret_type(f);
            if matches!(ret_ty, Type::Void | Type::Never) {
                writeln!(self.out, "    {cname}{NOALIAS}({});", call_args.join(", ")).unwrap();
            } else {
                writeln!(
                    self.out,
                    "    return {cname}{NOALIAS}({});",
                    call_args.join(", ")
                )
                .unwrap();
            }
            writeln!(self.out, "}}\n").unwrap();
        }

        let name = calls::shown_name(&f.name, |test| self.module.tests.get(test).map(|test| &test.name[..]));
        let mut checks: Vec<(Span, Check)> = self.checks.take().into_iter().collect();
        self.callers.push(Caller { c_name: cname.clone(), name, calls: self.calls.take(), uses: HashSet::new() });
        if !checks.is_empty() {
            checks.sort_by_key(|(_, check)| check.number);
            self.all_checks.push((cname, checks));
        }
    }

    /// Gives the variables for the blocks that the function keeps. If the task can crash while one of them has a block, it
    /// has a guard that frees it. The function of that guard is written here.
    fn declare_kept(&mut self, cname: &str) -> String {
        let kept = std::mem::take(&mut self.func.kept);
        let mut out = String::new();
        for (slot, at_risk) in &kept.slots {
            let (name, ct) = (slot.name(), self.c_type(&kept.types[slot.ty]));
            let mut guard = String::new();
            if *at_risk {
                writeln!(
                    self.out,
                    "KR_UNUSED static inline __attribute__((always_inline)) void kr_guard_{cname}_{name}({ct}** at) {{\n\
                     \x20   if (KR_UNLIKELY(*at != NULL)) kr_free(*at, sizeof({ct}));\n\
                     }}"
                )
                .unwrap();
                guard = format!("__attribute__((cleanup(kr_guard_{cname}_{name}))) ");
            }
            writeln!(out, "    KR_UNUSED {guard}{ct}* {name} = NULL;").unwrap();
        }
        self.func.kept = kept;
        out
    }

    /// Frees the blocks that nothing needs from here on.
    fn free_kept(&mut self, place: (BlockId, usize)) {
        for slot in self.func.kept.freed.get(&place).into_iter().flatten() {
            let (name, ct) = (slot.name(), self.c_type(&self.func.kept.types[slot.ty]));
            writeln!(self.out, "    kr_free({name}, sizeof({ct}));{}", self.func.kept.forget(*slot)).unwrap();
        }
    }

    /// Moves `value` into a block, a kept one if there is one for this field, and puts the address into `dst`.
    fn put_in_block(&mut self, ty: &Type, field: usize, value: &str, dst: &str) {
        let ct = self.c_type(ty);
        match self.func.kept.used.get(&self.func.here).and_then(|slots| slots.get(&field)) {
            Some(slot) => {
                let name = slot.name();
                writeln!(self.out, "    *{name} = {value}; {dst} = {name};{}", self.func.kept.forget(*slot)).unwrap();
            }
            None => writeln!(
                self.out,
                "    {{ {ct}* _ob = ({ct}*)kr_xmalloc(sizeof({ct})); *_ob = {value}; {dst} = _ob; }}"
            )
            .unwrap(),
        }
    }

    /// Moves the value in the block at `block` into `dst`, and frees the block or keeps it.
    fn take_from_block(&mut self, ty: &Type, block: &str, dst: LocalId) {
        let ct = self.c_type(ty);
        match self.func.kept.taken.get(&self.func.here) {
            Some(slot) => {
                let name = slot.name();
                writeln!(self.out, "    {name} = {block}; v{dst} = *{name};").unwrap();
            }
            None => {
                writeln!(self.out, "    {{ {ct}* _ob = {block}; v{dst} = *_ob; kr_free(_ob, sizeof({ct})); }}").unwrap();
            }
        }
    }

    fn emit_hoist_decl(&mut self, indent: &str, ptr_name: &str, len_name: &str, h: &HoistEntry) {
        let list = self.fields_of(h.root_local, h.is_ref);
        let (data_field, ptr_ty) = self.hoist_ptr_type(h);
        writeln!(
            self.out,
            "{indent}KR_UNUSED {ptr_ty} {ptr_name} = {list}{data_field};"
        )
        .unwrap();
        writeln!(
            self.out,
            "{indent}KR_UNUSED size_t {len_name} = {list}len;"
        )
        .unwrap();
    }

    fn emit_block_body(
        &mut self,
        f: &IrFunction,
        bb: &IrBlock,
        fold_plan: &FnFoldPlan,
        next_bb: Option<BlockId>,
    ) {
        self.func.folded_exprs.clear();
        self.func.const_ints.clear();
        if self.func.kept_branches.contains(&bb.id) {
            writeln!(self.out, "    KR_KEEP_BRANCH;").unwrap();
        }
        let bb_foldable = fold_plan.foldable_insts.get(&bb.id);
        let failing = self.failing_return(bb, fold_plan);
        let mut block_end = None;

        for (idx, inst) in bb.insts.iter().enumerate() {
            self.free_kept((bb.id, idx));
            if failing.as_ref().is_some_and(|(at, _)| *at == idx) {
                continue;
            }
            match self.func.active_drop_actions.get(&(bb.id, idx)).copied() {
                Some(DropAction::Skip) => continue,
                Some(DropAction::DropUnconditional) => {
                    if let IrInst::Drop { local, .. } = inst {
                        let ty = &f.locals[*local].ty;
                        if let Some(dc) = self.emit_drop_call(ty, &format!("&v{local}")) {
                            writeln!(self.out, "    {dc};").unwrap();
                        }
                    }
                    continue;
                }
                None => {}
            }
            self.func.here = (bb.id, idx);
            if let Some(&end) = self.func.result_blocks.get(&self.func.here) {
                // What comes after the block needs the result of its last instruction.
                self.declare_now(f, &bb.insts[end]);
                self.out.push_str("    {\n");
                for copy in bb.insts[idx..end].iter().filter(|inst| self::copy(inst).is_some()) {
                    self.declare_now(f, copy);
                }
                block_end = Some(end);
            }
            // Update intra-block integer constant tracking before emitting/folding.
            let is_folded = bb_foldable.is_some_and(|s| s.contains(&idx));
            if is_folded {
                if let IrInst::Const { dst, .. } = inst
                    && self.func.fn_const_exprs.contains_key(dst)
                {
                    // Already folded function-wide via `self.func.fn_const_exprs`.
                } else if let Some((dst, expr)) = self.eval_foldable_inst(f, inst) {
                    self.func.folded_exprs.insert(dst, format!("({expr})"));
                } else {
                    self.emit_inst(f, inst);
                }
            } else {
                self.emit_inst(f, inst);
            }
            if let IrInst::Binary { dst: id, .. } = inst
                && f.in_registers.contains(id)
            {
                // This has no instruction. clang only can't have the value in a vector register here.
                let line = format!("__asm__(\"\" : \"+r\"(v{id}));");
                writeln!(self.out, "#if defined(__aarch64__)\n    {line}\n#endif").unwrap();
            }
            if self.func.comes_back.contains(&(bb.id, idx)) {
                self.out.push_str("    KR_COMES_BACK;\n");
            }
            update_const_ints_for_inst(inst, &self.func.addr_taken, &mut self.func.const_ints);
            if block_end == Some(idx) {
                self.out.push_str("    }\n");
            }
        }
        self.free_kept((bb.id, bb.insts.len()));
        match failing {
            Some((_, value)) => writeln!(self.out, "    return {value};").unwrap(),
            None if self.func.handed_on.iter().any(|(id, _)| *id == bb.id) => {}
            None => self.emit_term(f, bb, next_bb),
        }
        self.func.folded_exprs.clear();
        self.func.const_ints.clear();
    }

    /// The call at the end of a block, if the function gives back its result as it is, and nothing else happens after it.
    /// Then C can say `return f(..);`, and the result goes right to where the caller wants it. Only for results that can be
    /// an error: clang does the same with any other value by itself.
    fn handed_on_at(&self, bb: &IrBlock) -> Option<(BlockId, usize)> {
        let IrTerm::Return(Some(result)) = bb.term else { return None };
        let can_fail = matches!(self.local_type(result), Type::Fallible { .. });
        if !can_fail || self.func.has_struct || !self.func.declared_later.contains(&result) {
            return None;
        }
        let is_call = |inst: &IrInst| matches!(inst, IrInst::Call { dst: Some(dst), .. } if *dst == result);
        let at = bb.insts.iter().rposition(is_call)?;
        let is_plain = match &bb.insts[at] {
            IrInst::Call { callee: IrCallee::Function(name), .. } => !self.registry.c_functions.contains(name),
            IrInst::Call { callee: IrCallee::Closure { .. }, .. } => true,
            _ => false,
        };
        let is_nothing = |i: usize| self.func.active_drop_actions.get(&(bb.id, i)) == Some(&DropAction::Skip);
        let frees = |i: usize| self.func.kept.freed.get(&(bb.id, i)).is_some_and(|slots| !slots.is_empty());
        let is_last = (at + 1..bb.insts.len()).all(is_nothing) && !(at + 1..=bb.insts.len()).any(frees);
        (is_plain && is_last).then_some((bb.id, at))
    }

    /// Whether a value that the function gives on is a part of a large argument of its own, as in
    /// `let found = user else { .. }` and then `return show(found)`. The other function gets the address of a part of what
    /// this one has got, so clang could jump there, and this function would be missing in the message of a crash.
    fn is_part_of_param(&self, f: &IrFunction, arg: LocalId) -> bool {
        let whole = std::iter::successors(Some(arg), |part| self.func.inside.get(part).copied()).last();
        whole.is_some_and(|whole| whole != arg && is_param(f, whole))
    }

    /// If a block ends by failing: where the result is made, and the result in one piece. With a local for it, clang would
    /// check the stack at the end of the whole function, also when nothing fails.
    fn failing_return(&self, bb: &IrBlock, fold_plan: &FnFoldPlan) -> Option<(usize, String)> {
        let IrTerm::Return(Some(result)) = bb.term else { return None };
        if !self.func.declared_later.contains(&result) {
            return None;
        }
        let at = bb.insts.iter().position(|inst| matches!(inst, IrInst::MakeErr { dst, .. } if *dst == result))?;
        let IrInst::MakeErr { err, res_ty, .. } = &bb.insts[at] else { return None };
        if fold_plan.folded_locals.contains(err) {
            return None;
        }
        // Only closing other values can come between the two.
        let is_other = |(i, inst): (usize, &IrInst)| {
            self.func.active_drop_actions.get(&(bb.id, i)) == Some(&DropAction::Skip)
                || matches!(inst, IrInst::Drop { local, .. } if local != err)
        };
        if !bb.insts.iter().enumerate().skip(at + 1).all(is_other) {
            return None;
        }
        let part = match res_ty {
            Type::Fallible { ok, .. } if **ok == Type::Void => format!(".err = v{err}"),
            _ => format!(".u = {{ .err = v{err} }}"),
        };
        Some((at, format!("({}){{ .is_ok = false, {part} }}", self.c_type(res_ty))))
    }

    fn eval_foldable_inst(&self, f: &IrFunction, inst: &IrInst) -> Option<(LocalId, String)> {
        match inst {
            IrInst::Const { dst, value } => Some((*dst, self.emit_const(value))),
            IrInst::CopyLocal { dst, src } => Some((*dst, self.val_expr(*src))),
            IrInst::Unary { dst, op, val, .. } => {
                let ty = &f.locals[*dst].ty;
                let op_str = match op {
                    UnaryOp::Neg => "-",
                    UnaryOp::Not => "!",
                    UnaryOp::BitNot => "~",
                    _ => return None,
                };
                let ct = self.c_type(ty);
                let v = self.val_expr(*val);
                Some((*dst, format!("({ct})({op_str}({v}))")))
            }
            IrInst::Binary {
                dst,
                op,
                left,
                right,
                at,
            } => {
                let lty = &f.locals[*left].ty;
                Some((*dst, self.emit_binary_expr(*op, lty, *left, *right, *at)))
            }
            IrInst::Cast { dst, val, to } => {
                let ct = self.c_type(to);
                let v = self.val_expr(*val);
                Some((*dst, format!("({ct}){v}")))
            }
            _ => None,
        }
    }

    /// If `place` is in a union of C, clang has to forget what it knows about the memory of the union. It expects that
    /// pointers to two types never lead to the same place, but all fields of a union are in one place. This has no
    /// instruction. Reading and writing a number as a field of the union needs no such line.
    fn emit_union_seen(&mut self, place: &IrPlace) {
        let mut at = place;
        let mut whole = None;
        while let IrPlace::Field { base, .. } | IrPlace::Index { base, .. } = at {
            if let IrPlace::Field { struct_name, auto_deref_count, .. } = at
                && self.registry.is_c_union(struct_name)
            {
                whole = Some((base, struct_name, auto_deref_count));
            }
            at = base;
        }
        if let Some((base, name, derefs)) = whole {
            let (ty, stars) = (self.c_type(&Type::Struct(name.clone())), "*".repeat(*derefs));
            let place = self.emit_place(base, false);
            writeln!(self.out, "    __asm__(\"\" : \"+m\"(*({ty}*)&({stars}({place}))));").unwrap();
        }
    }

    fn emit_place(&self, place: &IrPlace, mutable: bool) -> String {
        match place {
            IrPlace::Local(id) => format!("v{id}"),
            IrPlace::Const(name) => c_const_name(name),
            IrPlace::Deref(id) => self.behind(self.local_type(*id), &format!("v{id}")),
            IrPlace::Field {
                base,
                field_name,
                auto_deref_count,
                ..
            } => {
                let b = self.emit_place(base, mutable);
                if *auto_deref_count == 0 {
                    format!("({b}).f_{field_name}")
                } else if *auto_deref_count == 1 {
                    format!("({b})->f_{field_name}")
                } else {
                    let stars = "*".repeat(*auto_deref_count - 1);
                    format!("({stars}({b}))->f_{field_name}")
                }
            }
            IrPlace::Index {
                base,
                index,
                elem_ty,
                container_ty,
                auto_deref_count,
                bounds_elided,
                at,
            } => {
                match container_ty {
                    Type::List(_) => {
                        if *bounds_elided && self.func.active_scalar_promo_idxs.contains(index) {
                            let promo_key = match base.as_ref() {
                                IrPlace::Local(lid) => self
                                    .func.hoisted_bufs
                                    .get(lid)
                                    .filter(|hb| {
                                        !hb.is_str
                                            && ((hb.is_ref && *auto_deref_count == 1)
                                                || (!hb.is_ref && *auto_deref_count == 0))
                                    })
                                    .and_then(|_| self.func.active_scalar_promos.get(lid)),
                                IrPlace::Deref(lid) => self
                                    .func.hoisted_bufs
                                    .get(lid)
                                    .filter(|hb| !hb.is_str && hb.is_ref && *auto_deref_count == 0)
                                    .and_then(|_| self.func.active_scalar_promos.get(lid)),
                                _ => None,
                            };
                            if let Some(svar) = promo_key {
                                return svar.clone();
                            }
                        }
                        let idx_expr = self.position(*index, *bounds_elided);
                        let hoisted = match base.as_ref() {
                            IrPlace::Local(lid) => self.func.hoisted_bufs.get(lid).filter(|hb| {
                                !hb.is_str
                                    && ((hb.is_ref && *auto_deref_count == 1)
                                        || (!hb.is_ref && *auto_deref_count == 0))
                            }),
                            IrPlace::Deref(lid) => self
                                .func.hoisted_bufs
                                .get(lid)
                                .filter(|hb| !hb.is_str && hb.is_ref && *auto_deref_count == 0),
                            _ => None,
                        };
                        if let Some(hb) = hoisted {
                            if *bounds_elided {
                                return format!("{}[{idx_expr}]", hb.ptr_name);
                            }
                            let m = self.mangle(elem_ty);
                            let fn_name = if mutable {
                                format!("kr_ptr_{m}_idx_mut")
                            } else {
                                format!("kr_ptr_{m}_idx_const")
                            };
                            return format!(
                                "(*{fn_name}({}, {}, {idx_expr}, {}))",
                                hb.ptr_name, hb.len_name, self.at_index(*at, &[*index])
                            );
                        }
                        if let Some(view) = self.view_of(base, *auto_deref_count, mutable) {
                            return match bounds_elided {
                                true => format!("{view}.data[{idx_expr}]"),
                                false => {
                                    let (m, at) = (self.mangle(elem_ty), self.at_index(*at, &[*index]));
                                    format!("(*kr_view_{m}_at({view}, {idx_expr}, {at}))")
                                }
                            };
                        }
                        let b = self.emit_place(base, mutable);
                        let container_expr = if *auto_deref_count == 0 {
                            b
                        } else {
                            let stars = "*".repeat(*auto_deref_count);
                            format!("({stars}({b}))")
                        };
                        if *bounds_elided {
                            format!("({container_expr}).data[{idx_expr}]")
                        } else {
                            let m = self.mangle(elem_ty);
                            let fn_name = if mutable {
                                format!("kr_list_{m}_idx_mut")
                            } else {
                                format!("kr_list_{m}_idx_const")
                            };
                            format!("(*{fn_name}(&({container_expr}), {idx_expr}, {}))", self.at_index(*at, &[*index]))
                        }
                    }
                    Type::Array(_, len) => {
                        let idx_expr = self.position(*index, *bounds_elided);
                        let b = self.emit_place(base, mutable);
                        let container_expr = if *auto_deref_count == 0 {
                            b
                        } else {
                            let stars = "*".repeat(*auto_deref_count);
                            format!("({stars}({b}))")
                        };
                        if *bounds_elided && *len > 0 {
                            format!("({container_expr}).data[{idx_expr}]")
                        } else {
                            let m = self.mangle(container_ty);
                            let fn_name = if mutable {
                                format!("kr_arr_{m}_idx_mut")
                            } else {
                                format!("kr_arr_{m}_idx_const")
                            };
                            format!("(*{fn_name}(&({container_expr}), {idx_expr}, {}))", self.at_index(*at, &[*index]))
                        }
                    }
                    Type::Map(k, v) => {
                        let idx_expr = self.lookup_key(*index, k);
                        let b = self.emit_place(base, mutable);
                        let container_expr = if *auto_deref_count == 0 {
                            b
                        } else {
                            let stars = "*".repeat(*auto_deref_count);
                            format!("({stars}({b}))")
                        };
                        let km = self.mangle(k);
                        let vm = self.mangle(v);
                        let fn_name = if mutable {
                            format!("kr_map_{km}__{vm}_idx_mut")
                        } else {
                            format!("kr_map_{km}__{vm}_idx_const")
                        };
                        format!("(*{fn_name}(&({container_expr}), {idx_expr}, {}))", self.at(*at))
                    }
                    _ => {
                        let b = self.emit_place(base, mutable);
                        let container_expr = if *auto_deref_count == 0 {
                            b
                        } else {
                            let stars = "*".repeat(*auto_deref_count);
                            format!("({stars}({b}))")
                        };
                        format!("({container_expr}).data[{}]", self.position(*index, false))
                    }
                }
            }
        }
    }

    /// The place `index` in a list, an array or a text, as a `size_t`. A number that is too large for it becomes the
    /// largest one, where nothing can be. With `is_inside`, a check before said that it is a place in there.
    fn position(&self, index: LocalId, is_inside: bool) -> String {
        match self.local_type(index) {
            ty if is_wide(ty) && !is_inside => emit_index_to_size_t(ty, index),
            _ => format!("(size_t){}", self.val_expr(index)),
        }
    }

    fn emit_place_container_ptr(&self, place: &IrPlace, auto_deref: bool) -> String {
        let p = self.emit_place(place, true);
        if auto_deref { p } else { format!("&({p})") }
    }

    /// A pointer to the bytes at `index` in `data`, after the check that all of them are there.
    fn bytes_at(
        &self,
        f: &IrFunction,
        op: NumberOp,
        (data, auto_deref, data_ty): (&IrPlace, bool, &Type),
        (index, bounds_elided): (LocalId, bool),
        at: Span,
    ) -> String {
        let hoisted = match data {
            IrPlace::Local(id) => self.func.hoisted_bufs.get(id).filter(|hb| !hb.is_str && hb.is_ref == auto_deref),
            IrPlace::Deref(id) => self.func.hoisted_bufs.get(id).filter(|hb| !hb.is_str && hb.is_ref && !auto_deref),
            _ => None,
        };
        let (of, start, len) = if let Some(hb) = hoisted {
            ("list", hb.ptr_name.clone(), hb.len_name.clone())
        } else if let Type::Array(_, len) = data_ty {
            let array = self.emit_place(data, op.writes);
            let start = match (*len, auto_deref) {
                (0, _) => "NULL".to_string(),
                (_, true) => format!("({array})->data"),
                (_, false) => format!("({array}).data"),
            };
            ("array", start, format!("{len}ULL"))
        } else if let Some(view) = self.view_of(data, auto_deref as usize, op.writes) {
            ("list", format!("{view}.data"), format!("{view}.len"))
        } else {
            let list = self.emit_place(data, op.writes);
            let part = if auto_deref { "->" } else { "." };
            ("list", format!("({list}){part}data"), format!("({list}){part}len"))
        };
        let ty = &f.locals[index].ty;
        let idx = emit_index_to_size_t(ty, index);
        if bounds_elided {
            return format!("{start} + {idx}");
        }
        let below = can_be_negative(ty);
        format!("kr_bytes_at({start}, {len}, {}, {idx}, {below}, \"{of}\", {})", op.bytes(), self.at(at))
    }

    /// Puts the parts that `next` gives into the list `dst` of `&[u8]`.
    fn list_of_bytes(&self, dst: LocalId, start: &str, next: &str) -> String {
        let (item, ct) = (self.mangle(&bytes_view()), self.c_type(&bytes_view()));
        let add = format!("kr_list_{item}_push(&v{dst}, ({ct}){{ part.ptr, part.len }});");
        format!("{{ v{dst} = kr_list_{item}_new(); {start}; KrStrView part = {{NULL, 0}}; while ({next}) {add} }}")
    }

    /// Calls a function of `runtime/text.h`. The ones that can fail give an optional here.
    fn emit_text_op(&mut self, dst: Option<LocalId>, op: TextOp, args: &[LocalId]) {
        let parts: Vec<String> = args.iter().map(|a| format!("v{a}")).collect();
        let args = parts.join(", ");
        let Some(dst) = dst else {
            let name = if op == TextOp::Push { "kr_text_add_char" } else { "kr_text_add" };
            writeln!(self.out, "    {name}({args});").unwrap();
            return;
        };
        if op == TextOp::AsText {
            writeln!(self.out, "    v{dst} = (KrStrView){{ {args}.data, {args}.len }};").unwrap();
            return;
        }
        let opt = op.sig().return_type;
        // What is left if the second text is at the start or the end of the first one.
        let stripped = |fits: &str, start: &str| {
            let part = format!("(KrStrView){{ {start}, {0}.len - {1}.len }}", parts[0], parts[1]);
            let (some, none) = (self.put_some(&opt, &format!("v{dst}"), &part), self.put_none(&opt, &format!("v{dst}")));
            format!("if ({fits}({}, {})) {{ {some} }} else {{ {none} }}", parts[0], parts[1])
        };
        let parsed = |number: &str, name: &str| {
            let value = self.number_or_none(&opt, "ok", "n");
            format!("{{ {number} n = 0; bool ok = {name}({args}, &n) == KR_PARSE_OK; v{dst} = {value}; }}")
        };
        let code = match op {
            TextOp::Contains => format!("v{dst} = kr_text_contains({args});"),
            TextOp::StartsWith => format!("v{dst} = kr_text_starts_with({args});"),
            TextOp::EndsWith => format!("v{dst} = kr_text_ends_with({args});"),
            // C has no pointer after a null one.
            TextOp::StripPrefix => stripped("kr_text_starts_with", &format!("{1}.len ? {0}.ptr + {1}.len : {0}.ptr", parts[0], parts[1])),
            TextOp::StripSuffix => stripped("kr_text_ends_with", &format!("{}.ptr", parts[0])),
            TextOp::Split if has_bytes(self.local_type(dst)) => {
                self.list_of_bytes(dst, &format!("KrSplit parts = kr_text_split({args})"), "kr_split_next(&parts, &part)")
            }
            TextOp::Split => format!("v{dst} = kr_strview_split({args});"),
            TextOp::TrimBytes => format!("v{dst} = kr_bytes_trim({args});"),
            TextOp::LinesOfBytes | TextOp::AsText => unreachable!("they are done elsewhere"),
            TextOp::Replace => format!("v{dst} = kr_text_replace({args});"),
            TextOp::ToLower => format!("v{dst} = kr_text_to_lower({args});"),
            TextOp::ToUpper => format!("v{dst} = kr_text_to_upper({args});"),
            TextOp::ParseInt => parsed("int64_t", "kr_parse_int"),
            TextOp::ParseFloat => parsed("double", "kr_parse_float"),
            TextOp::Find => format!(
                "{{ size_t at = kr_text_find({args}, 0); v{dst} = at != KR_NOT_FOUND ? {} : {}; }}",
                self.number_or_none(&opt, "true", "at"),
                self.number_or_none(&opt, "false", "0")
            ),
            // The code points from 0xD800 to 0xDFFF are not characters.
            TextOp::CharFrom => format!(
                "if ({args} <= 0x10FFFFu && ({args} < 0xD800u || {args} > 0xDFFFu)) {{ {} }} else {{ {} }}",
                self.put_some(&opt, &format!("v{dst}"), &args),
                self.put_none(&opt, &format!("v{dst}"))
            ),
            TextOp::Bytes => format!("v{dst} = ({}){{ {args}.ptr, {args}.len }};", self.c_type(&opt)),
            TextOp::OfBytes => format!(
                "{{ KrStrView text = {{ {args}.data, {args}.len }}; if (kr_utf8_valid(text)) {{ {} }} else {{ {} }} }}",
                self.put_some(&opt, &format!("v{dst}"), "text"),
                self.put_none(&opt, &format!("v{dst}"))
            ),
            TextOp::FromUtf8 => format!(
                "{{ KrStrView text = {{ {args}.data, {args}.len }}; if (kr_utf8_valid(text)) {{ {} }} else {{ {} }} }}",
                self.put_some(&opt, &format!("v{dst}"), "kr_str_from_view(text)"),
                self.put_none(&opt, &format!("v{dst}"))
            ),
            TextOp::TakeUtf8 => format!(
                "{{ KrStr text = {{ {args}.data, {args}.len, {args}.cap }}; v{dst}.is_ok = kr_utf8_valid(kr_str_as_view(&text)); \
                 if (v{dst}.is_ok) v{dst}.u.ok = kr_str_fit(text); else v{dst}.u.err = {args}; }}"
            ),
            TextOp::Push | TextOp::PushStr => unreachable!("they give nothing"),
        };
        writeln!(self.out, "    {code}").unwrap();
    }

    fn emit_inst(&mut self, f: &IrFunction, inst: &IrInst) {
        if taken(inst).is_some_and(|(dst, _)| self.func.inside.contains_key(&dst)) {
            return;
        }
        match inst {
            IrInst::Const { dst, value: IrConst::StrViewPlace(text) } => {
                let id = self.list_const_counter;
                self.list_const_counter += 1;
                let view = self.emit_static_const_elem(&IrConst::StrView(text.clone()));
                writeln!(self.out, "    {{\n        static const KrStrView _kr_quoted_{id} = {view};\n        v{dst} = &_kr_quoted_{id};\n    }}").unwrap();
            }
            IrInst::Const { dst, value } => {
                let is_loop = self.func.map_loops.contains(dst);
                let expr = if is_loop { "(KrMapLoop){ 0, 0 }".to_string() } else { self.emit_const(value) };
                writeln!(self.out, "    v{dst} = {expr};").unwrap();
            }
            IrInst::CopyLocal { dst, src } => {
                if self.func.skipped_alias_defs.contains(dst) {
                    return;
                }
                let s = self.val_expr(*src);
                // A `&mut [T]` that goes where a `&[T]` is wanted.
                let s = match self.local_type(*src) {
                    Type::Ref { inner, .. } if is_view(self.local_type(*dst)) => match &**inner {
                        Type::Array(item, len) => {
                            // An empty array has no `data`.
                            let data = if *len == 0 { "NULL".to_string() } else { format!("(*{s}).data") };
                            format!("(KrView_{}){{ {data}, {len} }}", self.mangle(item))
                        }
                        Type::List(_) if !is_view(self.local_type(*src)) => {
                            self.ref_to(inner, &format!("*{s}"))
                        }
                        _ => s,
                    },
                    _ => s,
                };
                if !self.copies_in_pieces(*dst, *src) {
                    writeln!(self.out, "    v{dst} = {s};").unwrap();
                }
            }
            IrInst::SetFlag { flag, active } => {
                let v = if *active { "true" } else { "false" };
                writeln!(self.out, "    v{flag} = {v};").unwrap();
            }
            IrInst::Unary { dst, op, val, at } => {
                let ty = &f.locals[*dst].ty;
                let v = self.val_expr(*val);
                if self.check_overflow
                    && *op == UnaryOp::Neg
                    && let Type::Int(it) = ty
                    && it.is_signed()
                {
                    let suf = it.as_str();
                    let at = self.at(*at);
                    writeln!(self.out, "    v{dst} = kr_neg_{suf}({v}, {at});").unwrap();
                } else {
                    let op_str = match op {
                        UnaryOp::Neg => "-",
                        UnaryOp::Not => "!",
                        UnaryOp::BitNot => "~",
                        _ => "",
                    };
                    let ct = self.c_type(ty);
                    writeln!(self.out, "    v{dst} = ({ct})({op_str}({v}));").unwrap();
                }
            }
            IrInst::SamePlace { dst, left, right } => {
                let ty = &f.locals[*left].ty;
                let same = match (is_view(ty), ty) {
                    (true, _) => format!("v{left}.data == v{right}.data && v{left}.len == v{right}.len"),
                    (_, Type::StrView) => format!("v{left}.ptr == v{right}.ptr && v{left}.len == v{right}.len"),
                    _ => format!("(void const*)v{left} == (void const*)v{right}"),
                };
                writeln!(self.out, "    v{dst} = {same};").unwrap();
            }
            IrInst::EqBehind {
                dst,
                negated,
                left,
                right,
                ty,
            } => {
                let not = if *negated { "!" } else { "" };
                let (left, right) = (self.list_pointer(*left, true), self.list_pointer(*right, true));
                writeln!(self.out, "    v{dst} = {not}kr_eq_{}({left}, {right});", self.mangle(ty)).unwrap();
            }
            IrInst::Binary {
                dst,
                op,
                left,
                right,
                at,
            } => {
                let lty = &f.locals[*left].ty;
                let expr = self.emit_binary_expr(*op, lty, *left, *right, *at);
                writeln!(self.out, "    v{dst} = {expr};").unwrap();
            }
            IrInst::Cast { dst, val, to } => {
                let src_ty = &f.locals[*val].ty;
                let v = self.val_expr(*val);
                if let Type::Float(from) = src_ty
                    && let Type::Int(it) = to
                {
                    let (name, ct) = (it.as_str(), self.c_type(to));
                    if it.bits() == 128 {
                        writeln!(self.out, "    v{dst} = kr_f64_to_{name}((double){v});").unwrap();
                    } else {
                        // Every `f32` is also an `f64`, and from that, clang 15 to 19 needs half of the time or less.
                        let v = if *from == FloatType::F32 && it.bits() == 64 { format!("(double){v}") } else { v };
                        writeln!(self.out, "    v{dst} = KR_FLOAT_TO({name}, {ct}, {v});").unwrap();
                    }
                } else {
                    let ct = self.c_type(to);
                    writeln!(self.out, "    v{dst} = ({ct}){v};").unwrap();
                }
            }
            IrInst::AddrOf {
                dst,
                place,
                mutable,
            } => {
                if let Some(sr) = &self.func.active_struct_promo
                    && sr.elem_ref == *dst
                {
                    writeln!(
                        self.out,
                        "    {} = {}[(size_t)v{}];",
                        sr.elem_var, sr.ptr_name, sr.idx_local
                    )
                    .unwrap();
                    writeln!(self.out, "    v{dst} = &{};", sr.elem_var).unwrap();
                    return;
                }
                self.emit_union_seen(place);
                let p = match (self.local_type(*dst), place) {
                    (view, IrPlace::Deref(id)) if is_view(view) && is_view(self.local_type(*id)) => format!("v{id}"),
                    (view, _) if is_view(view) => self.ref_to(behind_refs(view), &self.emit_place(place, *mutable)),
                    // A `&mut` parameter is `restrict` in C, and a pointer to it isn't.
                    (to, IrPlace::Local(id)) if matches!(self.local_type(*id), Type::Ref { mutable: true, .. }) => {
                        format!("({})&({})", self.c_type(to), self.emit_place(place, *mutable))
                    }
                    (_, IrPlace::Field { struct_name, field_name, .. }) if self.is_c_bool(struct_name, field_name) => {
                        let read = if *mutable { "" } else { "_read" };
                        format!("kr_c_bool{read}(&({}))", self.emit_place(place, *mutable))
                    }
                    _ => format!("&({})", self.emit_place(place, *mutable)),
                };
                writeln!(self.out, "    v{dst} = {p};").unwrap();
            }
            IrInst::LoadPlace { dst, place } => {
                if matches!(place, IrPlace::Local(_)) && self.func.skipped_alias_defs.contains(dst) {
                    return;
                }
                if matches!(self.local_type(*dst), Type::Array(..)) {
                    self.emit_union_seen(place);
                }
                let mut p = self.emit_place(place, false);
                if self.is_item_at_8(*dst, place) {
                    let ty = self.c_type(self.local_type(*dst));
                    p = format!("*({ty} const*)__builtin_assume_aligned(&{p}, 8)");
                }
                writeln!(self.out, "    v{dst} = {p};").unwrap();
            }
            IrInst::StorePlace { place, val } => {
                let p = self.emit_place(place, true);
                // All entries of a map share a value that has nothing in it, so two tasks can write to it at once.
                if self.has_nothing(self.local_type(*val)) {
                    writeln!(self.out, "    (void)&{p};").unwrap();
                    return;
                }
                if matches!(place, IrPlace::Local(dst) if self.copies_in_pieces(*dst, *val)) {
                    return;
                }
                let v = self.val_expr(*val);
                writeln!(self.out, "    {p} = {v};").unwrap();
            }
            IrInst::MakeStruct {
                dst,
                struct_name,
                fields,
                only: Some(only),
            } => {
                writeln!(self.out, "    __builtin_memset(&v{dst}, 0, sizeof(v{dst}));").unwrap();
                if let Some(&s) = self.structs_by_name.get(struct_name) {
                    for (&i, id) in only.iter().zip(fields) {
                        writeln!(self.out, "    v{dst}.f_{} = {};", s.fields[i].0, self.val_expr(*id)).unwrap();
                    }
                }
            }
            IrInst::MakeStruct {
                dst,
                struct_name,
                fields,
                only: None,
            } => {
                if let Some(&s) = self.structs_by_name.get(struct_name) {
                    if s.fields.is_empty() {
                        writeln!(self.out, "    v{dst}._dummy = 0;").unwrap();
                    } else {
                        for ((fname, _), fid) in s.fields.iter().zip(fields) {
                            let fe = self.val_expr(*fid);
                            writeln!(self.out, "    v{dst}.f_{fname} = {fe};").unwrap();
                        }
                    }
                }
            }
            IrInst::MakeEnum {
                dst,
                enum_name,
                variant_idx,
                fields,
            } => {
                let tag = self.put_tag(enum_name, &format!("v{dst}"), *variant_idx);
                let is_first = matches!(&*self.tag_of(enum_name), Tag::Field(_));
                if is_first {
                    writeln!(self.out, "    {tag}").unwrap();
                }
                for (fidx, fid) in fields.iter().enumerate() {
                    let fe = self.val_expr(*fid);
                    if let Some(fty) = self.boxed_field(enum_name, *variant_idx, fidx).cloned().as_ref() {
                        self.put_in_block(fty, fidx, &fe, &format!("v{dst}.u.c{variant_idx}.f{fidx}"));
                    } else {
                        writeln!(self.out, "    v{dst}.u.c{variant_idx}.f{fidx} = {fe};")
                            .unwrap();
                    }
                }
                if !is_first {
                    writeln!(self.out, "    {tag}").unwrap();
                }
            }
            IrInst::EnumTag {
                dst,
                scrutinee,
                enum_name,
                is_ref,
                ..
            } => {
                let value = if *is_ref { format!("(*v{scrutinee})") } else { format!("v{scrutinee}") };
                writeln!(self.out, "    v{dst} = {};", self.tag(enum_name, &value)).unwrap();
            }
            IrInst::EnumField { dst, enum_name, variant_idx, field_idx, borrow_field, .. } => {
                let mut field = self.taken_from(inst);
                if let Some(fty) = self.boxed_field(enum_name, *variant_idx, *field_idx).cloned().as_ref() {
                    if *borrow_field {
                        writeln!(self.out, "    v{dst} = {field};").unwrap();
                    } else {
                        self.take_from_block(fty, &field, *dst);
                    }
                } else {
                    if *borrow_field {
                        field = match self.local_type(*dst) {
                            view if is_view(view) => self.ref_to(behind_refs(view), &field),
                            _ => format!("&({field})"),
                        };
                    }
                    writeln!(self.out, "    v{dst} = {field};").unwrap();
                }
            }
            IrInst::MakeSome { dst, val, opt_ty } => {
                let ve = self.val_expr(*val);
                if is_nullable_pointer(opt_ty) {
                    writeln!(self.out, "    v{dst} = {ve};").unwrap();
                } else if self.is_opt_boxed(opt_ty) {
                    let Type::Optional(inner) = opt_ty else {
                        unreachable!()
                    };
                    self.put_in_block(inner, 0, &ve, &format!("v{dst}"));
                } else {
                    writeln!(self.out, "    {}", self.put_some(opt_ty, &format!("v{dst}"), &ve)).unwrap();
                }
            }
            IrInst::MakeNone { dst, opt_ty } => {
                if is_nullable_pointer(opt_ty) || self.is_opt_boxed(opt_ty) {
                    writeln!(self.out, "    v{dst} = NULL;").unwrap();
                } else {
                    writeln!(self.out, "    {}", self.put_none(opt_ty, &format!("v{dst}"))).unwrap();
                }
            }
            IrInst::IsSome { dst, opt, opt_ty } => {
                if is_nullable_pointer(opt_ty) || self.is_opt_boxed(opt_ty) {
                    writeln!(self.out, "    v{dst} = (v{opt} != NULL);").unwrap();
                } else {
                    writeln!(self.out, "    v{dst} = {};", self.holds(opt_ty, &format!("v{opt}"))).unwrap();
                }
            }
            IrInst::UnwrapSome { dst, opt, opt_ty } => {
                if is_nullable_pointer(opt_ty) {
                    writeln!(self.out, "    v{dst} = v{opt};").unwrap();
                } else if self.is_opt_boxed(opt_ty) {
                    let Type::Optional(inner) = opt_ty else {
                        unreachable!()
                    };
                    self.take_from_block(inner, &format!("v{opt}"), *dst);
                } else {
                    writeln!(self.out, "    v{dst} = {};", self.taken_from(inst)).unwrap();
                }
            }
            IrInst::UnwrapSomeRef {
                dst,
                place,
                opt_ty,
                mutable,
            } => {
                let p = self.emit_place(place, *mutable);
                if is_nullable_pointer(opt_ty) || self.is_opt_boxed(opt_ty) {
                    writeln!(self.out, "    v{dst} = {p};").unwrap();
                } else {
                    let value = format!("({p}).val");
                    let pointer = match self.local_type(*dst) {
                        view if is_view(view) => self.ref_to(behind_refs(view), &value),
                        _ => format!("&({value})"),
                    };
                    writeln!(self.out, "    v{dst} = {pointer};").unwrap();
                }
            }
            IrInst::TakeOptional { dst, place, opt_ty } => {
                let p = self.emit_place(place, true);
                if is_nullable_pointer(opt_ty) || self.is_opt_boxed(opt_ty) {
                    writeln!(self.out, "    v{dst} = {p}; {p} = NULL;").unwrap();
                } else {
                    writeln!(self.out, "    v{dst} = {p}; {}", self.put_none(opt_ty, &format!("({p})"))).unwrap();
                }
            }
            IrInst::MakeOk { dst, val, res_ty } => {
                let val = val.filter(|_| !matches!(res_ty, Type::Fallible { ok, .. } if **ok == Type::Void));
                self.declare_result(*dst, res_ty, val.is_some());
                writeln!(self.out, "    v{dst}.is_ok = true;").unwrap();
                if let Some(v) = val {
                    let ve = self.val_expr(v);
                    writeln!(self.out, "    v{dst}.u.ok = {ve};").unwrap();
                }
            }
            IrInst::MakeErr { dst, err, res_ty } => {
                let ee = self.val_expr(*err);
                self.declare_result(*dst, res_ty, true);
                writeln!(self.out, "    v{dst}.is_ok = false;").unwrap();
                if matches!(res_ty, Type::Fallible { ok, .. } if **ok == Type::Void) {
                    writeln!(self.out, "    v{dst}.err = {ee};").unwrap();
                } else {
                    writeln!(self.out, "    v{dst}.u.err = {ee};").unwrap();
                }
            }
            IrInst::IsOk { dst, res, .. } => {
                writeln!(self.out, "    v{dst} = v{res}.is_ok;").unwrap();
            }
            IrInst::UnwrapOk { dst, .. } | IrInst::UnwrapErr { dst, .. } => {
                writeln!(self.out, "    v{dst} = {};", self.taken_from(inst)).unwrap();
            }
            IrInst::ListNew { dst, elem_ty } => {
                let m = self.mangle(elem_ty);
                writeln!(self.out, "    v{dst} = kr_list_{m}_new();").unwrap();
            }
            IrInst::ListConst { dst, elem_ty, values, fixed: true } => {
                let name = format!("_kr_table_{}", self.func.tables);
                self.func.tables += 1;
                self.out.push_str("    {\n");
                let list = self.emit_table(&name, elem_ty, values);
                let m = self.mangle(elem_ty);
                writeln!(self.out, "        v{dst} = (KrList_{m}){list};\n    }}").unwrap();
            }
            IrInst::ListConst {
                dst,
                elem_ty,
                values,
                fixed: false,
            } => {
                if values.is_empty() {
                    let m = self.mangle(elem_ty);
                    writeln!(self.out, "    v{dst} = kr_list_{m}_new();").unwrap();
                } else {
                    let cid = self.list_const_counter;
                    self.list_const_counter += 1;
                    let ct = self.c_type(elem_ty);
                    let len = values.len();
                    write!(
                        self.out,
                        "    {{\n        static const {ct} _kr_lconst_{cid}[{len}] = {{\n        "
                    )
                    .unwrap();
                    self.emit_static_const_items(values);
                    writeln!(
                        self.out,
                        "\n        }};\n        v{dst}.data = ({ct}*)kr_xmalloc(sizeof(_kr_lconst_{cid}));\n        memcpy(v{dst}.data, _kr_lconst_{cid}, sizeof(_kr_lconst_{cid}));\n        v{dst}.len = {len}u;\n        v{dst}.cap = {len}u;\n    }}"
                    )
                    .unwrap();
                }
            }
            IrInst::ListInit {
                dst,
                elem_ty,
                elems,
            } => {
                if elems.is_empty() {
                    let m = self.mangle(elem_ty);
                    writeln!(self.out, "    v{dst} = kr_list_{m}_new();").unwrap();
                } else {
                    let ct = self.c_type(elem_ty);
                    let len = elems.len();
                    writeln!(
                        self.out,
                        "    v{dst}.data = ({ct}*)kr_xmalloc((size_t){len}u * sizeof({ct}));"
                    )
                    .unwrap();
                    for (i, e) in elems.iter().enumerate() {
                        writeln!(self.out, "    v{dst}.data[{i}] = v{e};").unwrap();
                    }
                    writeln!(self.out, "    v{dst}.len = {len}u; v{dst}.cap = {len}u;").unwrap();
                }
            }
            IrInst::ListPush {
                list,
                auto_deref,
                val,
                elem_ty,
            } => {
                let m = self.mangle(elem_ty);
                let lp = self.emit_place_container_ptr(list, *auto_deref);
                let ve = self.val_expr(*val);
                writeln!(self.out, "    kr_list_{m}_push({lp}, {ve});").unwrap();
            }
            IrInst::ListPop {
                dst,
                list,
                auto_deref,
                elem_ty,
            } => {
                let m = self.mangle(elem_ty);
                let lp = self.emit_place_container_ptr(list, *auto_deref);
                writeln!(self.out, "    v{dst} = kr_list_{m}_pop({lp});").unwrap();
            }
            IrInst::ListChange { op, dst, list, auto_deref, args, elem_ty, at } => {
                let m = self.mangle(elem_ty);
                let lp = self.emit_place_container_ptr(list, *auto_deref);
                let position = |i: usize| emit_index_to_size_t(&f.locals[args[i]].ty, args[i]);
                let call = match op {
                    ListOp::Insert => format!("insert({lp}, {}, v{}, {})", position(0), args[1], self.at_index(*at, &args[..1])),
                    ListOp::Remove => format!("remove({lp}, {})", position(0)),
                    ListOp::Append => format!("append({lp}, v{})", args[0]),
                    ListOp::Extend => format!("extend({lp}, v{})", args[0]),
                    ListOp::Truncate => format!("truncate({lp}, {})", position(0)),
                    ListOp::RemoveRange => format!("remove_range({lp}, {}, {}, {})", position(0), position(1), self.at_index(*at, args)),
                    ListOp::Clear => format!("truncate({lp}, 0)"),
                    ListOp::Reverse => format!("reverse({lp})"),
                };
                let dst = dst.map_or(String::new(), |dst| format!("v{dst} = "));
                writeln!(self.out, "    {dst}kr_list_{m}_{call};").unwrap();
            }
            IrInst::Reserve { object, auto_deref, ty, more, at } => {
                let object = self.emit_place_container_ptr(object, *auto_deref);
                let more = count_to_size_t(self.local_type(*more), *more);
                let at = self.at(*at);
                let call = match ty {
                    Type::List(item) => format!("kr_list_{}_reserve({object}, {more}, {at})", self.mangle(item)),
                    Type::Map(k, v) => {
                        format!("{}_reserve({object}, sizeof({}), {more}, {at})", self.map_keys(k), self.map_names(k, v).entry)
                    }
                    _ => format!("kr_str_reserve({object}, {more}, {at})"),
                };
                writeln!(self.out, "    {call};").unwrap();
            }
            IrInst::ListLen {
                dst, list, is_ref, ..
            } => {
                if let Some(hb) = self.func.hoisted_bufs.get(list).filter(|hb| !hb.is_str && hb.is_ref == *is_ref) {
                    writeln!(self.out, "    v{dst} = {};", hb.len_name).unwrap();
                } else {
                    let list = self.fields_of(*list, *is_ref);
                    writeln!(self.out, "    v{dst} = {list}len;").unwrap();
                }
            }
            IrInst::ListGet {
                dst,
                list,
                index,
                elem_ty,
                is_ref,
            } => {
                let m = self.mangle(elem_ty);
                let ie = self.position(*index, false);
                if let Some(hb) = self.func.hoisted_bufs.get(list).filter(|hb| !hb.is_str && hb.is_ref == *is_ref) {
                    writeln!(
                        self.out,
                        "    v{dst} = kr_ptr_{m}_get({}, {}, {ie});",
                        hb.ptr_name, hb.len_name
                    )
                    .unwrap();
                } else {
                    let lp = self.list_pointer(*list, *is_ref);
                    writeln!(
                        self.out,
                        "    v{dst} = kr_list_{m}_get({lp}, {ie});"
                    )
                    .unwrap();
                }
            }
            // Written at its place, and `clang` is told that the address of an item isn't NULL. Otherwise it compares the pointer
            // with NULL too, and a loop that reads both ends takes 20% longer. It isn't enough to tell it about the memory of
            // the list: with `-fwrapv`, it thinks that `&data[len - 1]` could still be NULL.
            // It is true for items without fields too: in C, every type has a byte (`_dummy`, `_empty`), and a struct of C with
            // nothing in it is an error. So a list with items never asks for 0 bytes, the only time `kr_xmalloc` gives NULL.
            IrInst::ListEnd { dst, list, last, elem_ty, is_ref } => {
                let (data, len) = match self.func.hoisted_bufs.get(list).filter(|hb| !hb.is_str && hb.is_ref == *is_ref) {
                    Some(hb) => (hb.ptr_name.clone(), hb.len_name.clone()),
                    None => {
                        let list = self.fields_of(*list, *is_ref);
                        (format!("{list}data"), format!("{list}len"))
                    }
                };
                let item = if *last { format!("{data}[{len} - 1]") } else { format!("{data}[0]") };
                let opt = self.local_type(*dst).clone();
                let (some, none) = if is_nullable_pointer(&opt) {
                    (format!("v{dst} = &{item}; KR_ALWAYS(v{dst} != NULL);"), format!("v{dst} = NULL;"))
                } else if *elem_ty == Type::Str {
                    let none = self.put_none(&opt, &format!("v{dst}"));
                    let some = self.put_some(&opt, &format!("v{dst}"), &format!("kr_str_as_view(&{item})"));
                    (some, format!("v{dst}.val.ptr = NULL; {none}"))
                } else {
                    let some = self.put_some(&opt, &format!("v{dst}"), &self.ref_to(elem_ty, &item));
                    (some, self.put_none(&opt, &format!("v{dst}")))
                };
                writeln!(self.out, "    if ({len} > 0) {{ {some} }} else {{ {none} }}").unwrap();
            }
            IrInst::ListTotal { dst, op, list, array, elem_ty, is_ref, at } => {
                let hoisted = self.func.hoisted_bufs.get(list).filter(|hb| array.is_none() && !hb.is_str && hb.is_ref == *is_ref);
                let (data, len) = match (array, hoisted) {
                    // In C, an array without items has no `data`.
                    (Some(0), _) => ("NULL".to_string(), "0".to_string()),
                    (Some(len), _) => (format!("v{list}->data"), len.to_string()),
                    (None, Some(hb)) => (hb.ptr_name.clone(), hb.len_name.clone()),
                    (None, None) => {
                        let list = self.fields_of(*list, *is_ref);
                        (format!("{list}data"), format!("{list}len"))
                    }
                };
                self.emit_total(*dst, *op, (&data, &len), elem_ty, *at);
            }
            IrInst::ListContains {
                dst,
                position,
                list,
                val,
                elem_ty,
                is_ref,
                val_is_ref,
            } => {
                let m = self.mangle(elem_ty);
                let lp = self.list_pointer(*list, *is_ref);
                let vp = self.looked_for(*val, elem_ty, *val_is_ref);
                self.emit_found(*dst, *position, &format!("kr_list_{m}_find({lp}, {vp})"));
            }
            IrInst::ListJoin {
                dst,
                list,
                sep,
                elem_ty,
                is_ref,
            } => {
                let m = self.mangle(elem_ty);
                let lp = self.list_pointer(*list, *is_ref);
                writeln!(self.out, "    v{dst} = kr_list_{m}_join({lp}, v{sep});").unwrap();
            }
            IrInst::ListSwap {
                list,
                auto_deref,
                i,
                j,
                elem_ty,
                at,
            } => {
                let at = format!("{}, {}", self.at_index(at[0], &[*i]), self.at_index(at[1], &[*j]));
                let m = self.mangle(elem_ty);
                let ie = emit_index_to_size_t(&f.locals[*i].ty, *i);
                let je = emit_index_to_size_t(&f.locals[*j].ty, *j);
                let hoisted = match list {
                    IrPlace::Local(lid) => self
                        .func.hoisted_bufs
                        .get(lid)
                        .filter(|hb| !hb.is_str && hb.is_ref == *auto_deref),
                    IrPlace::Deref(lid) => self
                        .func.hoisted_bufs
                        .get(lid)
                        .filter(|hb| !hb.is_str && hb.is_ref && !*auto_deref),
                    _ => None,
                };
                if let Some(hb) = hoisted {
                    writeln!(
                        self.out,
                        "    kr_ptr_{m}_swap({}, {}, {ie}, {je}, {at});",
                        hb.ptr_name, hb.len_name
                    )
                    .unwrap();
                } else {
                    let lp = self.emit_place_container_ptr(list, *auto_deref);
                    writeln!(self.out, "    kr_list_{m}_swap({lp}, {ie}, {je}, {at});").unwrap();
                }
            }
            IrInst::ReadNumber { dst, op, data, auto_deref, data_ty, index, bounds_elided, at } => {
                let from = self.bytes_at(f, *op, (data, *auto_deref, data_ty), (*index, *bounds_elided), *at);
                writeln!(self.out, "    v{dst} = kr_{}({from});", op.name()).unwrap();
            }
            IrInst::WriteNumber { op, data, auto_deref, data_ty, index, val, bounds_elided, at } => {
                let to = self.bytes_at(f, *op, (data, *auto_deref, data_ty), (*index, *bounds_elided), *at);
                let n = self.val_expr(*val);
                writeln!(self.out, "    kr_{}({to}, {n});", op.name()).unwrap();
            }
            IrInst::ArrayInit { dst, elems, .. } => {
                if elems.is_empty() {
                    writeln!(self.out, "    v{dst}._empty = 0;").unwrap();
                } else {
                    for (i, e) in elems.iter().enumerate() {
                        let ee = self.val_expr(*e);
                        writeln!(self.out, "    v{dst}.data[{i}] = {ee};").unwrap();
                    }
                }
            }
            IrInst::ArrayConst {
                dst,
                elem_ty,
                len,
                values,
            } => {
                if *len == 0 || values.is_empty() {
                    writeln!(self.out, "    v{dst}._empty = 0;").unwrap();
                } else {
                    let cid = self.array_const_counter;
                    self.array_const_counter += 1;
                    let m = self.mangle(&Type::Array(Box::new(elem_ty.clone()), *len));
                    write!(
                        self.out,
                        "    {{\n        static const KrArr_{m} _kr_aconst_{cid} = {{ {{\n        "
                    )
                    .unwrap();
                    self.emit_static_const_items(values);
                    writeln!(
                        self.out,
                        "\n        }} }};\n        v{dst} = _kr_aconst_{cid};\n    }}"
                    )
                    .unwrap();
                }
            }
            IrInst::ArrayRepeat { dst, val, len, .. } => {
                if *len == 0 {
                    writeln!(self.out, "    (void)v{val}; v{dst}._empty = 0;").unwrap();
                } else {
                    // Such an item can count its copies.
                    let item = match self.registry.needs_drop(self.local_type(*val)) {
                        true => self.emit_clone_expr(self.local_type(*val), &format!("v{val}")),
                        false => format!("v{val}"),
                    };
                    writeln!(self.out, "    for (size_t _ri = 0; _ri < {len}ULL; _ri++) v{dst}.data[_ri] = {item};")
                        .unwrap();
                }
            }
            IrInst::ArrayGet {
                dst,
                arr_ptr,
                index,
                elem_ty,
                len,
            } => {
                let m = self.mangle(&Type::Array(Box::new(elem_ty.clone()), *len));
                let ie = self.position(*index, false);
                writeln!(
                    self.out,
                    "    v{dst} = kr_arr_{m}_get(v{arr_ptr}, {ie});"
                )
                .unwrap();
            }
            IrInst::ArrayContains {
                dst,
                position,
                arr_ptr,
                val,
                elem_ty,
                len,
                val_is_ref,
            } => {
                let m = self.mangle(&Type::Array(Box::new(elem_ty.clone()), *len));
                let vp = self.looked_for(*val, elem_ty, *val_is_ref);
                self.emit_found(*dst, *position, &format!("kr_arr_{m}_find(v{arr_ptr}, {vp})"));
            }
            IrInst::ArraySwap {
                arr,
                auto_deref,
                i,
                j,
                elem_ty,
                len,
                at,
            } => {
                let at = format!("{}, {}", self.at_index(at[0], &[*i]), self.at_index(at[1], &[*j]));
                let m = self.mangle(&Type::Array(Box::new(elem_ty.clone()), *len));
                let ap = self.emit_place_container_ptr(arr, *auto_deref);
                let ie = emit_index_to_size_t(&f.locals[*i].ty, *i);
                let je = emit_index_to_size_t(&f.locals[*j].ty, *j);
                writeln!(self.out, "    kr_arr_{m}_swap({ap}, {ie}, {je}, {at});").unwrap();
            }
            IrInst::MapNew {
                dst,
                key_ty,
                val_ty,
                entries,
            } => {
                let map = self.map_names(key_ty, val_ty);
                writeln!(self.out, "    v{dst} = {}_new();", map.prefix).unwrap();
                if *entries > 1 {
                    writeln!(self.out, "    kr_map_with_room(&v{dst}, sizeof({}), {entries}u);", map.entry).unwrap();
                }
            }
            IrInst::MapSet {
                map,
                auto_deref,
                key,
                val,
                key_ty,
                val_ty,
            } => {
                let km = self.mangle(key_ty);
                let vm = self.mangle(val_ty);
                let mp = self.emit_place_container_ptr(map, *auto_deref);
                let ke = self.val_expr(*key);
                let ve = self.val_expr(*val);
                writeln!(self.out, "    kr_map_{km}__{vm}_set({mp}, {ke}, {ve});").unwrap();
            }
            IrInst::MapGetOrInsert { dst, map, auto_deref, key, val, key_ty, val_ty } => {
                let prefix = self.map_names(key_ty, val_ty).prefix;
                let map = self.emit_place_container_ptr(map, *auto_deref);
                let key = match (&f.locals[*key].ty, key_ty) {
                    (_, made) if made.is_made_of_keys() => format!("&v{key}, &v{key}"),
                    (Type::Str, _) => format!("kr_str_as_view(&v{key}), &v{key}"),
                    (_, Type::Str) => format!("{}, NULL", self.val_expr(*key)),
                    _ => self.val_expr(*key),
                };
                let val = self.val_expr(*val);
                writeln!(self.out, "    v{dst} = {prefix}_get_or_insert({map}, {key}, {val});").unwrap();
            }
            IrInst::MapGet {
                dst,
                map,
                key,
                key_ty,
                val_ty,
                is_ref,
            } => {
                let km = self.mangle(key_ty);
                let vm = self.mangle(val_ty);
                let mp = if *is_ref {
                    format!("v{map}")
                } else {
                    format!("&v{map}")
                };
                let ke = self.lookup_key(*key, key_ty);
                writeln!(self.out, "    v{dst} = kr_map_{km}__{vm}_get({mp}, {ke});").unwrap();
            }
            IrInst::MapContains {
                dst,
                map,
                key,
                key_ty,
                val_ty,
                is_ref,
            } => {
                let km = self.mangle(key_ty);
                let vm = self.mangle(val_ty);
                let mp = if *is_ref {
                    format!("v{map}")
                } else {
                    format!("&v{map}")
                };
                let ke = self.lookup_key(*key, key_ty);
                writeln!(
                    self.out,
                    "    v{dst} = kr_map_{km}__{vm}_contains({mp}, {ke});"
                )
                .unwrap();
            }
            IrInst::MapRemove {
                dst,
                map,
                auto_deref,
                key,
                key_ty,
                val_ty,
            } => {
                let km = self.mangle(key_ty);
                let vm = self.mangle(val_ty);
                let mp = self.emit_place_container_ptr(map, *auto_deref);
                let ke = self.lookup_key(*key, key_ty);
                writeln!(
                    self.out,
                    "    v{dst} = kr_map_{km}__{vm}_remove({mp}, {ke});"
                )
                .unwrap();
            }
            IrInst::MapLen {
                dst, map, is_ref, ..
            } => {
                let acc = if *is_ref { "->" } else { "." };
                writeln!(self.out, "    v{dst} = v{map}{acc}len;").unwrap();
            }
            IrInst::MapNext { found, pos, map } => {
                let go = if self.func.map_loops.contains(pos) { "kr_map_go" } else { "kr_map_go_key" };
                writeln!(
                    self.out,
                    "    v{found} = {go}(v{map}->entries, sizeof(*v{map}->entries), v{map}->cap, &v{pos});"
                )
                .unwrap();
            }
            IrInst::MapEntry {
                dst,
                map,
                pos,
                is_key,
            } => {
                let at = if self.func.map_loops.contains(pos) { "kr_map_at" } else { "kr_map_key_at" };
                let entry = format!("v{map}->entries[{at}(v{pos})]");
                let entry = match behind_refs(self.local_type(*map)) {
                    Type::Map(k, v) if !is_key => self.entry_val(k, v, &entry),
                    _ => format!("{entry}.key"),
                };
                let pointer = match self.local_type(*dst) {
                    view if is_view(view) => self.ref_to(behind_refs(view), &entry),
                    _ => format!("&{entry}"),
                };
                writeln!(self.out, "    v{dst} = {pointer};").unwrap();
            }
            IrInst::TextNext { found, ch, pos, text } => {
                writeln!(self.out, "    v{found} = kr_text_next(v{text}, &v{pos}, &v{ch});").unwrap();
            }
            IrInst::LinesNext { found, line, pos, text } => {
                writeln!(self.out, "    v{found} = kr_lines_next(v{text}, &v{pos}, &v{line});").unwrap();
            }
            IrInst::SplitNext { found, part, pos, text, separator } => {
                writeln!(self.out, "    v{found} = kr_split_part(v{text}, v{separator}, &v{pos}, &v{part});").unwrap();
            }
            IrInst::PartOf { dst, text, separator, index, at } => {
                let kind = if separator.is_some() { "split" } else { "lines" };
                let separator = separator.map_or(String::new(), |separator| format!(", v{separator}"));
                let call = match index {
                    Some(index) => {
                        let position = emit_index_to_size_t(self.local_type(*index), *index);
                        format!("kr_{kind}_at(v{text}{separator}, {position}, {})", self.at_index(*at, &[*index]))
                    }
                    None => format!("kr_{kind}_len(v{text}{separator})"),
                };
                writeln!(self.out, "    v{dst} = {call};").unwrap();
            }
            IrInst::StrFromView { dst, view } => {
                writeln!(self.out, "    v{dst} = kr_str_from_view(v{view});").unwrap();
            }
            IrInst::StrAsView {
                dst,
                str_val,
                is_ref,
            } => {
                let sp = if *is_ref {
                    format!("v{str_val}")
                } else {
                    format!("&v{str_val}")
                };
                writeln!(self.out, "    v{dst} = kr_str_as_view({sp});").unwrap();
            }
            IrInst::ViewAsStr { dst, view } => {
                writeln!(self.out, "    v{dst} = kr_view_as_str(v{view});").unwrap();
            }
            IrInst::StrLen {
                dst, s, is_ref, ..
            } => {
                if let Some(hb) = self.func.hoisted_bufs.get(s).filter(|hb| hb.is_str && hb.is_ref == *is_ref) {
                    writeln!(self.out, "    v{dst} = {};", hb.len_name).unwrap();
                } else {
                    let acc = if *is_ref { "->" } else { "." };
                    writeln!(self.out, "    v{dst} = v{s}{acc}len;").unwrap();
                }
            }
            IrInst::StrTrim {
                dst,
                s,
                is_owned,
                is_ref,
            } => {
                let vw = str_to_view_expr(*s, *is_owned, *is_ref);
                writeln!(self.out, "    v{dst} = kr_strview_trim({vw});").unwrap();
            }
            IrInst::StrLines {
                dst,
                s,
                is_owned,
                is_ref,
            } => {
                let vw = str_to_view_expr(*s, *is_owned, *is_ref);
                if has_bytes(self.local_type(*dst)) {
                    let list = self.list_of_bytes(*dst, "size_t pos = 0", &format!("kr_lines_next({vw}, &pos, &part)"));
                    writeln!(self.out, "    {list}").unwrap();
                } else {
                    writeln!(self.out, "    v{dst} = kr_strview_lines({vw});").unwrap();
                }
            }
            IrInst::StrByte {
                dst,
                s,
                is_owned,
                is_ref,
                index,
                bounds_elided,
            } => {
                let idx_expr = self.position(*index, *bounds_elided);
                if let Some(hb) = self.func.hoisted_bufs.get(s).filter(|hb| hb.is_str && hb.is_ref == *is_ref) {
                    if *bounds_elided {
                        writeln!(
                            self.out,
                            "    v{dst} = (KrOpt_u8){{true, {}[{idx_expr}]}};",
                            hb.ptr_name
                        )
                        .unwrap();
                    } else {
                        writeln!(
                            self.out,
                            "    {{ size_t i = {idx_expr}; v{dst} = i < {} ? (KrOpt_u8){{true, {}[i]}} : (KrOpt_u8){{false, 0}}; }}",
                            hb.len_name, hb.ptr_name
                        )
                        .unwrap();
                    }
                } else {
                    let text = str_to_view_expr(*s, *is_owned, *is_ref);
                    if *bounds_elided {
                        writeln!(
                            self.out,
                            "    {{ KrStrView s = {text}; v{dst} = (KrOpt_u8){{true, s.ptr[{idx_expr}]}}; }}"
                        )
                        .unwrap();
                    } else {
                        writeln!(
                            self.out,
                            "    {{ KrStrView s = {text}; size_t i = {idx_expr}; v{dst} = i < s.len ? (KrOpt_u8){{true, s.ptr[i]}} : (KrOpt_u8){{false, 0}}; }}"
                        )
                        .unwrap();
                    }
                }
            }
            IrInst::StrSlice {
                dst,
                s,
                is_owned,
                is_ref,
                start,
                end,
                last,
                checked_opt,
                at,
            } => {
                let vw = str_to_view_expr(*s, *is_owned, *is_ref);
                let fn_name = if *checked_opt {
                    "kr_strview_slice_opt"
                } else if last.is_some() {
                    "kr_strview_slice_last"
                } else {
                    "kr_strview_slice_checked"
                };
                let from = emit_index_to_size_t(&f.locals[*start].ty, *start);
                let to = emit_index_to_size_t(&f.locals[*end].ty, *end);
                let at = if *checked_opt { String::new() } else { format!(", {}", self.at_part(*at, &[*start, *end], *last)) };
                writeln!(self.out, "    v{dst} = {fn_name}({vw}, {from}, {to}{at});").unwrap();
            }
            IrInst::ListSlice { dst, list, start, end, last, checked_opt, at } => {
                let m = self.mangle(item_of(behind_refs(self.local_type(*list))));
                let from = emit_index_to_size_t(&f.locals[*start].ty, *start);
                let to = match end {
                    Some(end) => emit_index_to_size_t(&f.locals[*end].ty, *end),
                    None => format!("v{list}.len"),
                };
                let part = format!("(KrView_{m}){{ _from ? v{list}.data + _from : v{list}.data, _to - _from }}");
                let fits = format!("_from <= _to && _to <= v{list}.len");
                let make = if *checked_opt {
                    let (opt, place) = (self.local_type(*dst), format!("v{dst}"));
                    let (some, none) = (self.put_some(opt, &place, &part), self.put_none(opt, &place));
                    format!("if ({fits}) {{ {some} }} else {{ {none} }}")
                } else {
                    let numbers: Vec<LocalId> = [Some(*start), *end].into_iter().flatten().collect();
                    let at = self.at_part(*at, &numbers, *last);
                    format!("if (KR_UNLIKELY(!({fits}))) kr_panic_part(_from, _to, v{list}.len, {at}); v{dst} = {part};")
                };
                writeln!(self.out, "    {{ size_t _from = {from}; size_t _to = {to}; {make} }}").unwrap();
            }
            IrInst::ReadFile { dst, path } => {
                writeln!(self.out, "    v{dst} = kr_read_file(v{path});").unwrap();
            }
            IrInst::CloneVal {
                dst,
                src,
                src_ty,
                dst_ty,
            } => {
                let expr = if *src_ty == Type::StrView && *dst_ty == Type::Str {
                    format!("kr_str_from_view(v{src})")
                } else if let Type::Ref { .. } = src_ty {
                    self.emit_clone_expr(dst_ty, &self.behind(src_ty, &format!("v{src}")))
                } else {
                    self.emit_clone_expr(dst_ty, &format!("v{src}"))
                };
                writeln!(self.out, "    v{dst} = {expr};").unwrap();
            }
            IrInst::Is { dst, val, pred } => {
                let call = match pred {
                    Pred::Nan => format!("(isnan(v{val}) != 0)"),
                    Pred::Inf => format!("(isinf(v{val}) != 0)"),
                    Pred::Finite => format!("(isfinite(v{val}) != 0)"),
                    // `|` and one comparison each, so that clang can look at many of them at once.
                    Pred::Byte(LetterOp::Digit) => format!("(uint8_t)(v{val} - 48u) < 10u"),
                    Pred::Byte(LetterOp::Letter) => format!("(uint8_t)((v{val} | 32u) - 97u) < 26u"),
                    Pred::Byte(LetterOp::Space) => format!("(v{val} == 32u) | ((uint8_t)(v{val} - 9u) < 5u)"),
                    Pred::Char(LetterOp::Digit) => format!("v{val} - 48u < 10u"),
                    Pred::Char(LetterOp::Letter) => format!("kr_is_letter(v{val})"),
                    Pred::Char(LetterOp::Space) => format!("kr_is_space(v{val})"),
                };
                writeln!(self.out, "    v{dst} = {call};").unwrap();
            }
            IrInst::FloatMathUnary { dst, val, op, ty } => {
                let func = match (op, ty) {
                    (FloatMathUnary::Abs, FloatType::F32) => "fabsf",
                    (FloatMathUnary::Abs, FloatType::F64) => "fabs",
                    (FloatMathUnary::Sqrt, FloatType::F32) => "sqrtf",
                    (FloatMathUnary::Sqrt, FloatType::F64) => "sqrt",
                    (FloatMathUnary::Floor, FloatType::F32) => "floorf",
                    (FloatMathUnary::Floor, FloatType::F64) => "floor",
                    (FloatMathUnary::Ceil, FloatType::F32) => "ceilf",
                    (FloatMathUnary::Ceil, FloatType::F64) => "ceil",
                    (FloatMathUnary::Round, FloatType::F32) => "roundf",
                    (FloatMathUnary::Round, FloatType::F64) => "round",
                    (FloatMathUnary::Trunc, FloatType::F32) => "truncf",
                    (FloatMathUnary::Trunc, FloatType::F64) => "trunc",
                };
                writeln!(self.out, "    v{dst} = {func}(v{val});").unwrap();
            }
            IrInst::FloatMathBinary {
                dst,
                left,
                right,
                op,
                ty,
            } => {
                let func = match (op, ty) {
                    (FloatMathBinary::Min, FloatType::F32) => "kr_min_f32",
                    (FloatMathBinary::Min, FloatType::F64) => "kr_min_f64",
                    (FloatMathBinary::Max, FloatType::F32) => "kr_max_f32",
                    (FloatMathBinary::Max, FloatType::F64) => "kr_max_f64",
                };
                writeln!(self.out, "    v{dst} = {func}(v{left}, v{right});").unwrap();
            }
            // Written like this, a `nan` stays a `nan`, and one as `low` or `high` is refused.
            IrInst::Clamp { dst, val, low, high, at } => {
                let at = self.at(*at);
                writeln!(
                    self.out,
                    "    if (KR_UNLIKELY(!(v{low} <= v{high}))) kr_panic_at(\"`low` is above `high` in `.clamp(low, high)`\", {at});\n    \
                     v{dst} = v{val} < v{low} ? v{low} : v{val} > v{high} ? v{high} : v{val};"
                )
                .unwrap();
            }
            IrInst::IntUnary { dst, val, op, ty } => {
                let ct = self.c_type(&Type::Int(*ty));
                let (uct, act) = int_unsigned_types(*ty);
                let value = match op {
                    IntUnaryOp::Abs => format!("v{val} < 0 ? ({ct})({uct})(({act})0 - ({act})({uct})v{val}) : v{val}"),
                    _ => format!("({ct})({})", bit_count(*op, *ty, &format!("v{val}"))),
                };
                writeln!(self.out, "    v{dst} = {value};").unwrap();
            }
            IrInst::IntMath {
                dst,
                left,
                right,
                op,
                ty,
            } => {
                let ct = self.c_type(&Type::Int(*ty));
                match op {
                    IntMathOp::Min => {
                        writeln!(self.out, "    v{dst} = v{left} < v{right} ? v{left} : v{right};")
                            .unwrap();
                    }
                    IntMathOp::Max => {
                        writeln!(self.out, "    v{dst} = v{left} > v{right} ? v{left} : v{right};")
                            .unwrap();
                    }
                    IntMathOp::WrappingAdd | IntMathOp::WrappingSub | IntMathOp::WrappingMul => {
                        let (uct, act) = int_unsigned_types(*ty);
                        let sym = match op {
                            IntMathOp::WrappingAdd => "+",
                            IntMathOp::WrappingSub => "-",
                            _ => "*",
                        };
                        writeln!(
                            self.out,
                            "    v{dst} = ({ct})({uct})(({act})({uct})v{left} {sym} ({act})({uct})v{right});"
                        )
                        .unwrap();
                    }
                    IntMathOp::CheckedAdd | IntMathOp::CheckedSub | IntMathOp::CheckedMul => {
                        let opt = Type::Optional(Box::new(Type::Int(*ty)));
                        let (some, none) = (self.number_or_none(&opt, "true", "_r"), self.number_or_none(&opt, "false", "0"));
                        let ovf = int_overflow_call(*op, *ty, *left, *right);
                        writeln!(
                            self.out,
                            "    {{ {ct} _r = 0; bool _ovf = {ovf}; v{dst} = _ovf ? {none} : {some}; }}"
                        )
                        .unwrap();
                    }
                    IntMathOp::SaturatingAdd
                    | IntMathOp::SaturatingSub
                    | IntMathOp::SaturatingMul => {
                        let (min_c, max_c) = int_bounds(*ty);
                        let ovf = int_overflow_call(*op, *ty, *left, *right);
                        let clamp = match (op, ty.is_signed()) {
                            (IntMathOp::SaturatingAdd, true) => {
                                format!("(v{right} < 0 ? ({ct}){min_c} : ({ct}){max_c})")
                            }
                            (IntMathOp::SaturatingAdd, false) => format!("({ct}){max_c}"),
                            (IntMathOp::SaturatingSub, true) => {
                                format!("(v{right} < 0 ? ({ct}){max_c} : ({ct}){min_c})")
                            }
                            (IntMathOp::SaturatingSub, false) => format!("({ct}){min_c}"),
                            (IntMathOp::SaturatingMul, true) => {
                                format!(
                                    "(((v{left} < 0) != (v{right} < 0)) ? ({ct}){min_c} : ({ct}){max_c})"
                                )
                            }
                            (IntMathOp::SaturatingMul, false) => format!("({ct}){max_c}"),
                            _ => unreachable!(),
                        };
                        if *op == IntMathOp::SaturatingMul && matches!(ty, IntType::I128 | IntType::U128) {
                            // The empty `__asm__` keeps the jump, see `asks_for_overflow`.
                            writeln!(self.out, "    {{ {ct} _r = 0; if (KR_UNLIKELY({ovf})) {{ __asm__(\"\"); _r = {clamp}; }} v{dst} = _r; }}").unwrap();
                        } else {
                            writeln!(self.out, "    {{ {ct} _r = 0; v{dst} = {ovf} ? {clamp} : _r; }}").unwrap();
                        }
                    }
                }
            }
            IrInst::AssertFail { msg, at } => match (msg, self.at(*at)) {
                (Some(m), at) => writeln!(self.out, "    kr_panic_assert(v{m}, {at});").unwrap(),
                (None, place) => {
                    let condition = self.condition(*at).map_or(String::new(), |text| format!(": {}", escape_c_str(&text)));
                    writeln!(self.out, "    kr_panic_at(\"assertion failed{condition}\", {place});").unwrap();
                }
            },
            IrInst::MakeClosure { dst, function, captured } => {
                writeln!(self.out, "    k{dst}.head.code = {};", c_fn_name(function)).unwrap();
                let made = self.module.functions.iter().find(|f| f.name == *function).unwrap();
                for (inside, pointer) in made.captured().iter().zip(captured) {
                    writeln!(self.out, "    k{dst}.c{inside} = {};", self.val_expr(*pointer)).unwrap();
                }
                writeln!(self.out, "    v{dst} = &k{dst}.head;").unwrap();
            }
            IrInst::KeepClosure { dst, function, taken } => {
                let name = c_fn_name(function);
                let to = self.c_type(self.local_type(*dst));
                writeln!(self.out, "    {{ KrClosureBlock* kept = kr_closure_new(sizeof(KrClosureBlock) + sizeof(KrOutside_{name}), kr_close_{name});").unwrap();
                writeln!(self.out, "    KrOutside_{name}* closure = (KrOutside_{name}*)(kept + 1);").unwrap();
                writeln!(self.out, "    closure->head.code = {name};").unwrap();
                let made = self.module.functions.iter().find(|f| f.name == *function).unwrap();
                for (inside, value) in made.captured().iter().zip(taken) {
                    writeln!(self.out, "    closure->c{inside} = {};", self.val_expr(*value)).unwrap();
                }
                writeln!(self.out, "    v{dst} = ({to})((uintptr_t)kept | KR_CLOSURE_BIT); }}").unwrap();
            }
            IrInst::NullFail { function, at } => {
                let message = format!("the C function `{function}` gave null, but its type has no `?`");
                let at = self.at(*at);
                writeln!(self.out, "    kr_panic_at(\"{message}\", {at});").unwrap();
            }
            IrInst::Call { dst, callee: IrCallee::Text(op), args, .. } => self.emit_text_op(*dst, *op, args),
            IrInst::Call { callee: IrCallee::List { op, .. }, args, at, .. } => {
                let [list, closure] = args[..] else { unreachable!("a list and a closure") };
                let (name, items) = (self.items_fn(*op, closure), self.val_expr(list));
                let len = match self.local_type(list).behind_pointers() {
                    Type::Array(_, len) => format!("{len}u"),
                    _ if *op == ItemsOp::Retain => format!("&{items}->len"),
                    _ => format!("{items}->len"),
                };
                writeln!(self.out, "    {}{name}({items}->data, {len}, v{closure});", self.call_at(*at)).unwrap();
            }
            IrInst::Call { dst, callee, args, at } => {
                let in_c = callee.function().filter(|name| self.registry.c_functions.contains(*name));
                let in_c = in_c.and_then(|name| self.registry.functions.get(name));
                let is_c = in_c.is_some();
                let closure = match callee {
                    IrCallee::Value(value) => Some(*value).filter(|id| self.local_type(*id).as_closure().is_some()),
                    _ => None,
                };
                let kept = match callee {
                    IrCallee::Value(value) => Some(*value).filter(|id| self.is_counted(self.local_type(*id))),
                    _ => None,
                };
                let itself = in_c.is_some_and(|sig| self.registry.calls_itself(&sig.name));
                let (block, at_inst) = self.func.here;
                let is_given = |arg: &LocalId| self.func.given_away.contains(&(block, at_inst, *arg));
                let in_place = itself && args.iter().any(is_given);
                let mut copies = String::new();
                let value = |(k, a): (usize, &LocalId)| match is_c {
                    true if in_place && is_given(a) => format!("&v{a}"),
                    // All of them go by their address then, so the others need a copy.
                    true if in_place && self.goes_by_address(self.local_type(*a)) => {
                        let value = self.c_argument(*a, itself);
                        writeln!(
                            copies,
                            "    {} own{block}_{at_inst}_{k} = {value};",
                            self.c_type(self.local_type(*a))
                        )
                        .unwrap();
                        format!("&own{block}_{at_inst}_{k}")
                    }
                    true => self.c_argument(*a, itself),
                    false if self.is_given_by_address(self.local_type(*a)) => {
                        let (ty, value) = (self.c_type(self.local_type(*a)), self.val_expr(*a));
                        let is_itself = value == format!("v{a}") && self.func.given_for_good.contains(&(block, at_inst, *a));
                        if is_itself { format!("&{value}") } else { format!("({ty}[1]){{{value}}}") }
                    }
                    false => self.val_expr(*a),
                };
                let mut parts: Vec<String> = args.iter().enumerate().map(value).collect();
                self.out.push_str(&copies);
                let into = dst.filter(|dst| {
                    let gives = |name| RESULT_BY_ADDRESS && self.registry.gives_in_memory(name);
                    callee.function().is_some_and(gives) && !self.func.declared_later.contains(dst)
                });
                if let Some(dst) = into {
                    parts.insert(0, format!("&v{dst}"));
                }
                let callee = match callee {
                    IrCallee::Function(name) if in_place => c_fn_name(name) + IN_PLACE,
                    IrCallee::Function(name) if into.is_some() => c_fn_name(name) + INTO,
                    IrCallee::Function(name) => c_fn_name(name),
                    IrCallee::Closure { function, closure } => {
                        let ty = self.local_type(*closure);
                        let value = match ty.as_closure() {
                            Some(_) => format!("v{closure}"),
                            None => format!("({} const*)kr_closure_of((uintptr_t)v{closure})", self.closure_type(ty)),
                        };
                        parts.insert(0, value);
                        c_fn_name(function)
                    }
                    IrCallee::Value(f) => format!("v{f}"),
                    IrCallee::Text(_) | IrCallee::List { .. } => unreachable!("written out above"),
                };
                if (closure.is_some() || kept.is_some())
                    && let Some(d) = dst.filter(|d| self.func.declared_later.contains(d))
                {
                    writeln!(self.out, "    KR_UNUSED {} v{d};", self.declared_type(f, d)).unwrap();
                }
                // The code of the closure is read first, so that the C compiler can see where the call goes.
                if let Some(value) = closure {
                    let ty = self.c_type(self.local_type(value).behind_pointers());
                    let parts: String = parts.iter().map(|part| format!(", {part}")).collect();
                    let to = dst.map_or(String::new(), |d| format!("v{d} = "));
                    writeln!(self.out, "    {{ {ty}_code code = v{value}->code; {to}{}code(v{value}{parts}); }}", self.call_at(*at)).unwrap();
                    return;
                }
                if let Some(value) = kept {
                    let to = dst.map_or(String::new(), |d| format!("v{d} = ")) + &self.call_at(*at);
                    let call = self.call_of_value(self.local_type(value), &format!("v{value}"), &parts, &to);
                    writeln!(self.out, "    {call}").unwrap();
                    return;
                }
                let call = format!("{}{callee}({})", self.call_at(*at), parts.join(", "));
                let in_words =
                    in_c.filter(|sig| !itself && matches!(self.way_from_c(&sig.return_type), CWay::Words(_)));
                let call = match in_words {
                    Some(sig) => format!("kr_of_words_{}({call})", self.c_type(&sig.return_type)),
                    None => call,
                };
                let held = is_c && args.iter().any(|arg| self.waits_during_call(f, *arg));
                let number = self.calls.borrow().len();
                if held {
                    writeln!(self.out, "    KrHeld held{number} = kr_c_hold();").unwrap();
                }
                match dst {
                    // clang makes one call out of two that are alike, and then a crash can't say which one it was.
                    Some(_) if self.func.handed_on.contains(&self.func.here) => {
                        writeln!(self.out, "    KR_NOMERGE return {call};").unwrap();
                    }
                    Some(d) if self.func.declared_later.contains(d) => {
                        writeln!(self.out, "    KR_UNUSED {} v{d} = {call};", self.declared_type(f, *d)).unwrap();
                    }
                    Some(d) if into.is_none() => writeln!(self.out, "    v{d} = {call};").unwrap(),
                    _ => writeln!(self.out, "    {call};").unwrap(),
                }
                if held {
                    writeln!(self.out, "    kr_c_let_go(held{number});").unwrap();
                }
                if let Some(sig) = in_c {
                    let wanted = sig.params.iter().map(|(_, ty, _)| ty);
                    let repairs = args.iter().zip(wanted).filter_map(|(arg, wanted)| self.repair_bools(*arg, wanted));
                    let repairs: String = repairs.map(|repair| format!("    {repair}\n")).collect();
                    self.out.push_str(&repairs);
                }
            }
            IrInst::Print { args } => {
                if args.is_empty() {
                    writeln!(self.out, "    kr_print_text(NULL, 0, '\\n');").unwrap();
                }
                for (i, (id, ty)) in args.iter().enumerate() {
                    let after = if i + 1 < args.len() { " " } else { "\\n" };
                    self.emit_print_expr(&format!("v{id}"), ty, after);
                }
            }
            IrInst::Format { dst, parts } if parts.is_empty() && self.func.declared_later.contains(dst) => {
                writeln!(self.out, "    KR_UNUSED KrStr v{dst} = {{NULL, 0, 0}};").unwrap();
            }
            IrInst::Format { dst, parts } => {
                self.emit_format(&format!("&v{dst}"), None, parts, false);
            }
            IrInst::AddFormat { text, parts, printed } => {
                if parts.iter().any(IrFormatPart::has_steps) {
                    self.emit_show_parts(*text, parts, *printed);
                } else {
                    let groups = Self::groups(parts, *printed);
                    // Without optimizations, clang gives the array of each group a place of its own on the stack. A type with
                    // many fields that contains itself would need too much of it.
                    let shares = groups.len() > 1;
                    if shares {
                        writeln!(self.out, "    {{ KR_UNUSED uint8_t t[{MOST_IN_GROUP}];").unwrap();
                    }
                    for group in groups {
                        self.emit_format(&format!("v{text}"), Some(*printed), group, shares);
                    }
                    if shares {
                        writeln!(self.out, "    }}").unwrap();
                    }
                }
            }
            IrInst::Drop { local, flag } => {
                let ty = &f.locals[*local].ty;
                if let Some(dc) = self.emit_drop_call(ty, &format!("&v{local}")) {
                    match flag {
                        Some(fl) => {
                            writeln!(self.out, "    if (v{fl}) {{ {dc}; v{fl} = false; }}").unwrap();
                        }
                        None => {
                            writeln!(self.out, "    {dc};").unwrap();
                        }
                    }
                }
            }
            IrInst::DropPlace { place, ty } => {
                let p = self.emit_place(place, true);
                if let Some(dc) = self.emit_drop_call(ty, &format!("&({p})")) {
                    writeln!(self.out, "    {dc};").unwrap();
                }
            }
            IrInst::DropParts { flag, parts } => {
                if let Some(flag) = flag {
                    writeln!(self.out, "    if (v{flag}) {{").unwrap();
                }
                for part in parts {
                    let p = self.emit_place(&part.place, true);
                    let Some(dc) = self.emit_drop_call(&part.ty, &format!("&({p})")) else {
                        continue;
                    };
                    let there: Vec<String> = part.unless.iter().map(|flag| format!("!v{flag}")).collect();
                    match there.is_empty() {
                        true => writeln!(self.out, "    {dc};").unwrap(),
                        false => writeln!(self.out, "    if ({}) {{ {dc}; }}", there.join(" && ")).unwrap(),
                    }
                }
                if let Some(flag) = flag {
                    writeln!(self.out, "    v{flag} = false;\n    }}").unwrap();
                }
            }
        }
    }

    fn emit_static_const_elem(&self, c: &IrConst) -> String {
        match c {
            IrConst::StrView(s) => {
                let escaped = escape_c_str(s);
                format!("{{ (const uint8_t*)\"{escaped}\", {}u }}", s.len())
            }
            other => self.emit_const(other),
        }
    }

    /// Writes the items of a list that stays in the program, and gives the value of the list itself. The lists inside of it
    /// come first, each with a name of its own.
    fn emit_table(&mut self, name: &str, elem_ty: &Type, values: &[IrConst]) -> String {
        if values.is_empty() {
            return "{ 0 }".into();
        }
        let mut count = 0;
        let items: Vec<String> = values.iter().map(|value| self.table_value(name, &mut count, elem_ty, value)).collect();
        let ct = self.c_type(elem_ty);
        let len = items.len();
        write!(self.out, "        static const {ct} {name}[{len}] = {{\n        ").unwrap();
        for (i, line) in items.chunks(16).enumerate() {
            let comma = if i > 0 { ",\n        " } else { "" };
            write!(self.out, "{comma}{}", line.join(", ")).unwrap();
        }
        self.out.push_str("\n        };\n");
        // Nothing writes through this pointer, or the list would have memory of its own.
        format!("{{ ({ct}*){name}, {len}u, {len}u }}")
    }

    /// The start value of an item in the table `name`. `count` is the number of lists in the table so far.
    fn table_value(&mut self, name: &str, count: &mut usize, ty: &Type, value: &IrConst) -> String {
        match (value, ty) {
            (IrConst::List(values), Type::List(elem_ty)) => {
                *count += 1;
                self.emit_table(&format!("{name}_{count}"), elem_ty, values)
            }
            (IrConst::Array(values), Type::Array(elem_ty, _)) if !values.is_empty() => {
                let items: Vec<String> =
                    values.iter().map(|value| self.table_value(name, count, elem_ty, value)).collect();
                format!("{{ {{ {} }} }}", items.join(", "))
            }
            (IrConst::Struct(values), Type::Struct(struct_name)) if !values.is_empty() => {
                let fields = &self.structs_by_name[struct_name.as_str()].fields;
                let items = fields.iter().zip(values).map(|((field, ty), value)| {
                    format!(".f_{field} = {}", self.table_value(name, count, ty, value))
                });
                format!("{{ {} }}", items.collect::<Vec<_>>().join(", "))
            }
            (IrConst::Array(_) | IrConst::Struct(_), _) => "{ 0 }".into(),
            _ => self.emit_static_const_elem(value),
        }
    }

    fn emit_static_const_items(&mut self, values: &[IrConst]) {
        for (i, v) in values.iter().enumerate() {
            if i > 0 {
                if i % 16 == 0 {
                    self.out.push_str(",\n        ");
                } else {
                    self.out.push_str(", ");
                }
            }
            let expr = self.emit_static_const_elem(v);
            self.out.push_str(&expr);
        }
    }

    fn emit_const(&self, c: &IrConst) -> String {
        match c {
            IrConst::Int(mag, neg, it) => emit_int_const(*mag, *neg, *it),
            IrConst::Float(v, ft) => emit_float_const(*v, *ft),
            IrConst::Char(ch) => format!("((uint32_t){}u)", *ch as u32),
            IrConst::Bool(b) => {
                if *b {
                    "true".into()
                } else {
                    "false".into()
                }
            }
            IrConst::StrView(s) => {
                let escaped = escape_c_str(s);
                format!("kr_strview_lit(\"{escaped}\", {}u)", s.len())
            }
            // C gives the closure back as a `void *`, and here that has a type.
            IrConst::Function(name) if is_way_from_c(name) => format!("(void*){}", c_fn_name(name)),
            IrConst::Function(name) => c_fn_name(name),
            IrConst::StrViewPlace(_) => unreachable!("`emit_inst` writes the text first"),
            IrConst::List(_) | IrConst::Array(_) | IrConst::Struct(_) => unreachable!("`table_value` writes them"),
            IrConst::NumericMin(ty) => match ty {
                Type::Int(IntType::I8) => "INT8_MIN".into(),
                Type::Int(IntType::I16) => "INT16_MIN".into(),
                Type::Int(IntType::I32) => "INT32_MIN".into(),
                Type::Int(IntType::I64) => "INT64_MIN".into(),
                Type::Int(IntType::I128) => "KR_I128_MIN".into(),
                Type::Int(IntType::Isize) => "PTRDIFF_MIN".into(),
                Type::Int(IntType::U8) => "((uint8_t)0)".into(),
                Type::Int(IntType::U16) => "((uint16_t)0)".into(),
                Type::Int(IntType::U32) => "((uint32_t)0)".into(),
                Type::Int(IntType::U64) => "((uint64_t)0)".into(),
                Type::Int(IntType::U128) => "((kr_u128)0)".into(),
                Type::Int(IntType::Usize) => "((size_t)0)".into(),
                Type::Float(FloatType::F32) => "(-FLT_MAX)".into(),
                Type::Float(FloatType::F64) => "(-DBL_MAX)".into(),
                _ => "0".into(),
            },
            IrConst::NumericMax(ty) => match ty {
                Type::Int(IntType::I8) => "INT8_MAX".into(),
                Type::Int(IntType::I16) => "INT16_MAX".into(),
                Type::Int(IntType::I32) => "INT32_MAX".into(),
                Type::Int(IntType::I64) => "INT64_MAX".into(),
                Type::Int(IntType::I128) => "KR_I128_MAX".into(),
                Type::Int(IntType::Isize) => "PTRDIFF_MAX".into(),
                Type::Int(IntType::U8) => "UINT8_MAX".into(),
                Type::Int(IntType::U16) => "UINT16_MAX".into(),
                Type::Int(IntType::U32) => "UINT32_MAX".into(),
                Type::Int(IntType::U64) => "UINT64_MAX".into(),
                Type::Int(IntType::U128) => "KR_U128_MAX".into(),
                Type::Int(IntType::Usize) => "SIZE_MAX".into(),
                Type::Float(FloatType::F32) => "FLT_MAX".into(),
                Type::Float(FloatType::F64) => "DBL_MAX".into(),
                _ => "0".into(),
            },
            IrConst::FloatInf(FloatType::F32) => "((float)INFINITY)".into(),
            IrConst::FloatInf(FloatType::F64) => "((double)INFINITY)".into(),
            IrConst::FloatNan(FloatType::F32) => "((float)NAN)".into(),
            IrConst::FloatNan(FloatType::F64) => "((double)NAN)".into(),
        }
    }

    fn emit_binary_expr(&self, op: BinaryOp, lty: &Type, left: LocalId, right: LocalId, at: Span) -> String {
        let l = self.val_expr(left);
        let r = self.val_expr(right);
        match op {
            BinaryOp::Eq => self.emit_eq_expr(lty, &l, &r),
            BinaryOp::NotEq => format!("!({})", self.emit_eq_expr(lty, &l, &r)),
            BinaryOp::Lt | BinaryOp::LtEq | BinaryOp::Gt | BinaryOp::GtEq => {
                let cmp_op = op.as_str();
                match lty {
                    Type::Str => format!("(kr_str_cmp({l}, {r}) {cmp_op} 0)"),
                    Type::StrView => format!("(kr_strview_cmp({l}, {r}) {cmp_op} 0)"),
                    _ => format!("({l} {cmp_op} {r})"),
                }
            }
            BinaryOp::Div | BinaryOp::Rem => {
                if let Type::Int(it) = lty {
                    let ct = self.c_type(lty);
                    let is_div = op == BinaryOp::Div;
                    if let Some(&(mag, neg, _)) = self
                        .func.const_ints
                        .get(&right)
                        .or_else(|| self.func.fn_const_ints.get(&right))
                        && is_safe_const_divisor(*it, mag, neg)
                    {
                        // For 128 bits, clang would call a function. It needs none for a power of two.
                        if !matches!(it, IntType::I128 | IntType::U128) || mag.is_power_of_two() {
                            return format!("({ct})({l} {} {r})", op.as_str());
                        }
                        if let Ok(by) = u64::try_from(mag) {
                            return wide_by_known(*it, is_div, &l, by, neg);
                        }
                    }
                    match it {
                        IntType::I8 => {
                            let f = if is_div { "kr_div_i8" } else { "kr_rem_i8" };
                            format!("{f}({l}, {r}, {})", self.at(at))
                        }
                        IntType::I16 => {
                            let f = if is_div { "kr_div_i16" } else { "kr_rem_i16" };
                            format!("{f}({l}, {r}, {})", self.at(at))
                        }
                        IntType::I32 => {
                            let f = if is_div { "kr_div_i32" } else { "kr_rem_i32" };
                            format!("{f}({l}, {r}, {})", self.at(at))
                        }
                        IntType::I64 => {
                            let f = if is_div { "kr_div_i64" } else { "kr_rem_i64" };
                            format!("{f}({l}, {r}, {})", self.at(at))
                        }
                        IntType::Isize => {
                            let f = if is_div { "kr_div_isize" } else { "kr_rem_isize" };
                            format!("{f}({l}, {r}, {})", self.at(at))
                        }
                        IntType::I128 => {
                            let f = if is_div { "kr_div_i128" } else { "kr_rem_i128" };
                            format!("{f}({l}, {r}, {})", self.at(at))
                        }
                        IntType::U128 => {
                            let f = if is_div { "kr_div_u128" } else { "kr_rem_u128" };
                            format!("{f}({l}, {r}, {})", self.at(at))
                        }
                        _ => {
                            let f = if is_div { "kr_div_u64" } else { "kr_rem_u64" };
                            format!("({ct}){f}((uint64_t){l}, (uint64_t){r}, {})", self.at(at))
                        }
                    }
                } else if op == BinaryOp::Rem {
                    // The exact remainder, with the sign of the left side.
                    let name = if *lty == Type::Float(FloatType::F32) { "fmodf" } else { "fmod" };
                    format!("{name}({l}, {r})")
                } else {
                    format!("({l} {} {r})", op.as_str())
                }
            }
            BinaryOp::Shl | BinaryOp::Shr => {
                let ct = self.c_type(lty);
                let Type::Int(it) = lty else { unreachable!("the checker only allows integers") };
                let last = it.bits() - 1;
                let known = self.func.const_ints.get(&right).or_else(|| self.func.fn_const_ints.get(&right));
                let bits = if !self.check_overflow || known.is_some_and(|&amount| is_shift_in_range(*it, amount)) {
                    format!("((unsigned){r} & {last}u)")
                } else if last > 63 {
                    format!("kr_shift_wide((kr_u128){r}, {})", self.at(at))
                } else {
                    format!("kr_shift((uint64_t){r}, {last}u, {})", self.at(at))
                };
                if op == BinaryOp::Shl {
                    let uct = match lty {
                        Type::Int(IntType::I8 | IntType::U8) => "uint8_t",
                        Type::Int(IntType::I16 | IntType::U16) => "uint16_t",
                        Type::Int(IntType::I32 | IntType::U32) => "uint32_t",
                        Type::Int(IntType::I128 | IntType::U128) => "kr_u128",
                        _ => "uint64_t",
                    };
                    format!("({ct})(({uct}){l} << {bits})")
                } else {
                    format!("({ct})({l} >> {bits})")
                }
            }
            BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul => {
                // Without a place in the program, the compiler has made it, and the result is right or nobody uses it: a loop
                // over `250..=u8.max` counts on once more after its last round.
                if self.check_overflow
                    && at != Span::default()
                    && let Type::Int(it) = lty
                {
                    let suf = it.as_str();
                    let fn_name = match op {
                        BinaryOp::Add => "kr_add",
                        BinaryOp::Sub => "kr_sub",
                        BinaryOp::Mul => "kr_mul",
                        _ => unreachable!(),
                    };
                    format!("{fn_name}_{suf}({l}, {r}, {})", self.at(at))
                } else {
                    let ct = self.c_type(lty);
                    format!("({ct})({l} {} {r})", op.as_str())
                }
            }
            BinaryOp::BitAnd | BinaryOp::BitOr | BinaryOp::BitXor => {
                let ct = self.c_type(lty);
                format!("({ct})({l} {} {r})", op.as_str())
            }
            BinaryOp::And | BinaryOp::Or => format!("({l} {} {r})", op.as_str()),
        }
    }

    /// The start of the call that writes a value of formatted text, and how many bytes that takes at most, as in
    /// `runtime.rs`. None for a text, which can have any length.
    fn format_writer(value: &str, ty: &Type, spec: Option<FormatSpec>) -> Option<(String, usize)> {
        const MOST: usize = 64;
        const INT_MOST: usize = 24;
        const SPEC_MOST: usize = 360;
        if let Some(spec) = spec {
            let call = match (spec, ty) {
                (FormatSpec::FloatPrecision(prec), Type::Float(_)) => {
                    format!("kr_fmt_float_prec((double)({value}), {prec}, ")
                }
                (FormatSpec::ZeroPadDec(width), Type::Int(it)) if it.is_signed() => {
                    format!("kr_fmt_i128_zpad((kr_i128)({value}), {width}u, ")
                }
                (FormatSpec::ZeroPadDec(width), Type::Int(_)) => {
                    format!("kr_fmt_u128_zpad((kr_u128)({value}), {width}u, ")
                }
                (FormatSpec::Hex { upper, zero_width }, Type::Int(it)) if it.is_signed() => {
                    format!("kr_fmt_i128_hex((kr_i128)({value}), {upper}, {zero_width}u, ")
                }
                (FormatSpec::Hex { upper, zero_width }, Type::Int(_)) => {
                    format!("kr_fmt_u128_hex((kr_u128)({value}), {upper}, {zero_width}u, ")
                }
                _ => panic!("compiler bug: invalid format spec `{spec}` for `{ty}`"),
            };
            return Some((call, SPEC_MOST));
        }
        let (name, most) = match ty {
            Type::Str | Type::StrView => return None,
            Type::Int(IntType::I128) => ("i128", MOST),
            Type::Int(IntType::U128) => ("u128", MOST),
            Type::Int(it) if it.is_signed() => ("i64", INT_MOST),
            Type::Int(_) => ("u64", INT_MOST),
            Type::Float(FloatType::F32) => ("f32", MOST),
            Type::Float(FloatType::F64) => ("f64", MOST),
            // It always writes all 5 bytes of `false`.
            Type::Bool => ("bool", "false".len()),
            Type::Char => ("char", 4),
            other => panic!("compiler bug: `{other}` in formatted text"),
        };
        Some((format!("kr_fmt_{name}({value}, "), most))
    }

    /// The parts in groups that need at most `MOST_IN_GROUP` bytes each. All parts stay together if a text is among them,
    /// because that can have any length, or if they are printed.
    fn groups(parts: &[IrFormatPart], printed: Printed) -> Vec<&[IrFormatPart]> {
        if printed != Printed::No {
            return vec![parts];
        }
        let (mut groups, mut start, mut room) = (Vec::new(), 0, 0);
        for (i, part) in parts.iter().enumerate() {
            let name = part.value().and_then(|(_, ty)| shown_by_name(behind_refs(ty)));
            let most = match part {
                IrFormatPart::Text(text) => Some(text.len()),
                _ if name.is_some() => name.map(|name| name.len()),
                IrFormatPart::Value(_, ty, spec) => Self::format_writer("", behind_refs(ty), *spec).map(|(_, most)| most),
                IrFormatPart::Item(..) => None,
            };
            let Some(most) = most else { return vec![parts] };
            if room + most > MOST_IN_GROUP && i > start {
                groups.push(&parts[start..i]);
                (start, room) = (i, 0);
            }
            room += most;
        }
        groups.push(&parts[start..]);
        groups
    }

    /// Puts the parts at the end of the text behind the pointer `to`, or makes a new text of them there. With `shares`, the array
    /// `t` with `MOST_IN_GROUP` bytes is there already.
    fn emit_format(&mut self, to: &str, added: Option<Printed>, parts: &[IrFormatPart], shares: bool) {
        let is_new = added.is_none();
        if is_new && parts.is_empty() {
            writeln!(self.out, "    *{to} = (KrStr){{NULL, 0, 0}};").unwrap();
            return;
        }
        /// More than this doesn't go on the stack first.
        const MOST_ON_STACK: usize = 256;
        /// With more numbers, there is hardly ever room for 8 bytes for each one, but not for the most that they can need.
        const MOST_SHORT: usize = 3;
        // What the parts need at most: the bytes that are known here, and the lengths of the texts among them.
        let mut room = 0usize;
        let mut fixed = 0usize;
        let mut lengths = String::new();
        // The whole numbers, or nothing if there are other values.
        let mut numbers = Some(Vec::new());
        // The code that writes each part at `at`, where there is room for all of them, and the code that adds it.
        let mut writes = String::new();
        let mut adds = Vec::new();
        // The code for a new text with texts in it: the other values are made on the stack first.
        let mut on_stack = 0usize;
        let mut lengths_made = String::new();
        let mut made = String::new();
        let mut copies = String::new();
        for part in parts {
            let text = match part {
                IrFormatPart::Text(text) => Some(text.clone()),
                IrFormatPart::Value(_, ty, _) | IrFormatPart::Item(_, ty) => shown_by_name(behind_refs(ty)),
            };
            if let Some(text) = text {
                let (literal, len) = (escape_c_str(&text), text.len());
                fixed += len;
                room += len;
                write!(writes, "memcpy(at, \"{literal}\", {len}); at += {len}; ").unwrap();
                write!(copies, "memcpy(at, \"{literal}\", {len}); at += {len}; ").unwrap();
                adds.push(format!("kr_text_add({to}, kr_strview_lit(\"{literal}\", {len}u));"));
                continue;
            }
            let IrFormatPart::Value(id, ty, spec) = part else {
                unreachable!("an item is added by `emit_show_parts`");
            };
            let spec = *spec;
            let (value, ty) = (value_behind(*id, ty), behind_refs(ty));
            let Some((writer, most)) = Self::format_writer(&value, ty, spec) else {
                numbers = None;
                write!(lengths, " + {value}.len").unwrap();
                let view = if *ty == Type::Str { format!("kr_str_as_view(&{value})") } else { value };
                write!(writes, "at = kr_text_write(at, {view}); ").unwrap();
                write!(copies, "at = kr_text_write(at, {view}); ").unwrap();
                adds.push(format!("kr_text_add({to}, {view});"));
                continue;
            };
            room += most;
            match numbers.as_mut().filter(|_| spec.is_none() && matches!(ty, Type::Int(ty) if ty.bits() <= 64)) {
                Some(numbers) => numbers.push(format!("(uint64_t){value}")),
                None => numbers = None,
            }
            write!(writes, "at += {writer}at); ").unwrap();
            write!(made, "size_t n{on_stack} = {writer}t + {on_stack}); ").unwrap();
            write!(copies, "at = kr_text_write(at, (KrStrView){{t + {on_stack}, n{on_stack}}}); ").unwrap();
            write!(lengths_made, " + n{on_stack}").unwrap();
            on_stack += most;
            adds.push(if spec.is_some() {
                format!("{{ uint8_t t[{most}]; size_t n = {writer}t); kr_text_add({to}, (KrStrView){{t, n}}); }}")
            } else {
                let name = writer.trim_start_matches("kr_fmt_").split('(').next().unwrap_or_default();
                format!("kr_text_add_{name}({to}, {value});")
            });
        }
        let has_texts = !lengths.is_empty();
        if is_new && !has_texts && room <= MOST_ON_STACK {
            // Then it gets only as much memory as it has bytes.
            writeln!(
                self.out,
                "    {{ uint8_t t[{room}]; uint8_t* at = t; {writes}*{to} = kr_str_from_view((KrStrView){{t, (size_t)(at - t)}}); }}"
            )
            .unwrap();
            return;
        }
        if is_new && has_texts && on_stack <= MOST_ON_STACK {
            let memory = if fixed > 0 { "(uint8_t*)kr_xmalloc(n)" } else { "n > 0 ? (uint8_t*)kr_xmalloc(n) : NULL" };
            let stack = if on_stack > 0 { format!("uint8_t t[{on_stack}]; {made}") } else { String::new() };
            writeln!(
                self.out,
                "    {{ {stack}size_t n = {fixed}u{lengths}{lengths_made}; uint8_t* at = {memory}; *{to} = (KrStr){{at, n, n}}; {copies}}}"
            )
            .unwrap();
            return;
        }
        if is_new {
            writeln!(self.out, "    *{to} = (KrStr){{NULL, 0, 0}};").unwrap();
        }
        // One check for all parts. While nothing has to grow, a part can also be a piece of this same text.
        let at_once = !is_new && (has_texts || parts.len() > 1);
        if at_once {
            // A whole number below 2^26 has 8 digits at most, and writes no more than 8 bytes. So a few of those often fit
            // where there is no room for the longest ones, such as in `{"id":7}`.
            let short = match numbers.filter(|all| (1..=MOST_SHORT).contains(&all.len())) {
                Some(all) => format!(" || (({to})->cap - ({to})->len >= {}u && ({}) >> 26 == 0)", fixed + 8 * all.len(), all.join(" | ")),
                None => String::new(),
            };
            writeln!(
                self.out,
                "    if (KR_LIKELY(({to})->cap - ({to})->len >= {room}u{lengths}{short})) {{ uint8_t* at = ({to})->ptr + ({to})->len; {writes}({to})->len = (size_t)(at - ({to})->ptr); }} else {{"
            )
            .unwrap();
        }
        if let Some(printed @ (Printed::Yes | Printed::If(_))) = added {
            self.emit_show_parts(to.trim_start_matches('v').parse().expect("a variable"), parts, printed);
        } else if !is_new && has_texts {
            writeln!(self.out, "    KrStr made;").unwrap();
            self.emit_format("&made", None, parts, false);
            writeln!(self.out, "    kr_text_add({to}, kr_str_as_view(&made)); kr_str_drop(&made);").unwrap();
        } else if at_once && room <= MOST_IN_GROUP {
            // Most values need far less than the most that they can need, so they often still fit, and then the text doesn't
            // grow. One copy is also faster than a check for each value.
            let array = if shares { String::new() } else { format!("uint8_t t[{room}]; ") };
            writeln!(
                self.out,
                "    {array}uint8_t* at = t; {writes}kr_text_add({to}, (KrStrView){{t, (size_t)(at - t)}});"
            )
            .unwrap();
        } else {
            if fixed > 0 && adds.len() > 1 || has_texts {
                writeln!(self.out, "    kr_text_reserve({to}, {fixed}u{lengths});").unwrap();
            }
            for add in adds {
                writeln!(self.out, "    {add}").unwrap();
            }
        }
        if at_once {
            writeln!(self.out, "    }}").unwrap();
        }
    }

    /// Adds the parts to the text behind the pointer `text` one after the other. None of them is a piece of that text.
    fn emit_show_parts(&mut self, text: LocalId, parts: &[IrFormatPart], printed: Printed) {
        // A long line holds the output from its first part to its end. A function of the program that waits could then make
        // the others wait too, and one that prints would do it in the middle of the line. So with those, and with C code,
        // the whole line is made first.
        let is_made_first = printed == Printed::Yes && !self.only_shows(parts);
        let prints = match printed {
            Printed::Yes if !is_made_first => "true".to_string(),
            Printed::No | Printed::Yes => "false".to_string(),
            Printed::If(local) => format!("v{local}"),
        };
        writeln!(self.out, "    {{ KrStr* to = v{text}; const bool prints = {prints}; (void)prints;").unwrap();
        match printed {
            Printed::No => {}
            Printed::Yes => {
                writeln!(self.out, "    KrShown shown; kr_show_start(&shown, to);").unwrap();
            }
            Printed::If(_) => writeln!(self.out, "    kr_show_room(to, prints);").unwrap(),
        }
        for part in parts {
            match part {
                IrFormatPart::Text(text) => self.emit_show_text(text),
                IrFormatPart::Value(id, ty, None) => self.emit_show_expr(&format!("v{id}"), ty, false),
                IrFormatPart::Item(id, ty) => self.emit_show_expr(&format!("v{id}"), ty, true),
                IrFormatPart::Value(id, ty, spec) => {
                    let value = value_behind(*id, ty);
                    let Some((writer, most)) = Self::format_writer(&value, behind_refs(ty), *spec) else { continue };
                    writeln!(
                        self.out,
                        "    {{ uint8_t t[{most}]; size_t n = {writer}t); kr_text_add(to, (KrStrView){{t, n}}); }}"
                    )
                    .unwrap();
                }
            }
        }
        if printed == Printed::Yes {
            writeln!(self.out, "    kr_show_end(&shown);").unwrap();
        }
        writeln!(self.out, "    }}").unwrap();
    }

    /// Whether the functions of the program that show these parts do nothing else, see `crashes::only_shows`.
    fn only_shows(&self, parts: &[IrFormatPart]) -> bool {
        crashes::strings_called(self.registry, parts).into_iter().all(|name| {
            let mut known = self.only_show.borrow_mut();
            *known.entry(name).or_insert_with_key(|name| crashes::only_shows(self.module, self.registry, name))
        })
    }

    /// The types that need a function to show them: the ones that the program shows, and what is inside of these.
    fn find_shown_types(&self) -> Vec<Type> {
        let mut found: Vec<Type> = Vec::new();
        let mut waiting: Vec<&Type> = Vec::new();
        for inst in self.all_functions().flat_map(|f| &f.blocks).flat_map(|b| &b.insts) {
            if let IrInst::AddFormat { parts, .. } = inst {
                waiting.extend(parts.iter().filter_map(IrFormatPart::value).map(|(_, ty)| ty));
            }
        }
        let mut seen: HashSet<&Type> = HashSet::new();
        waiting.reverse();
        while let Some(ty) = waiting.pop() {
            if let Type::Ref { inner, .. } = ty {
                waiting.push(inner);
                continue;
            }
            if !is_shown_in_steps(ty) || !seen.insert(ty) {
                continue;
            }
            found.push(ty.clone());
            match ty {
                Type::List(inner) | Type::Array(inner, _) | Type::Optional(inner) => waiting.push(inner),
                Type::Map(k, v) => waiting.extend([&**v, &**k]),
                Type::Struct(name) | Type::Enum(name) if self.registry.own_string(name).is_some() => {}
                Type::Struct(name) => {
                    let fields = self.structs_by_name.get(name).into_iter().flat_map(|s| &s.fields);
                    waiting.extend(fields.map(|(_, ty)| ty));
                }
                Type::Enum(name) => {
                    let variants = self.enums_by_name.get(name).into_iter().flat_map(|e| &e.variants);
                    waiting.extend(variants.flat_map(|v| &v.fields).map(|(_, ty)| ty));
                }
                _ => {}
            }
        }
        found
    }

    fn show_helper_sig(&self, ty: &Type) -> String {
        format!("void kr_show_{}({} const* v, KrStr* to, bool prints)", self.mangle(ty), self.c_type(ty))
    }

    /// Adds a text that is known here to the text behind the pointer `to`.
    fn emit_show_text(&mut self, text: &str) {
        if !text.is_empty() {
            let (literal, len) = (escape_c_str(text), text.len());
            writeln!(self.out, "    kr_show_text(to, \"{literal}\", {len}u, prints);").unwrap();
        }
    }

    fn emit_show_helper(&mut self, ty: &Type) {
        let own = match ty {
            Type::Struct(name) | Type::Enum(name) => self.registry.own_string(name).map(|string| (name, string)),
            _ => None,
        };
        // In each place that shows such a value, the code of these would take a lot of room.
        let inline = if own.is_some() { "" } else { "KR_NOINLINE " };
        writeln!(self.out, "{inline}{}{} {{", self.linkage(), self.show_helper_sig(ty)).unwrap();
        if let Some((name, string)) = own {
            let key = format!("{name}.{string}");
            let is_there = |name: &str| self.module.functions.iter().any(|f| f.name == name);
            let second = format!("{key}{SHOW}");
            if is_there(&second) {
                writeln!(self.out, "    {}(v, to, prints);", c_fn_name(&second)).unwrap();
            } else if is_there(&key) {
                writeln!(self.out, "    kr_show_own(to, {}(v), prints);", c_fn_name(&key)).unwrap();
            } else {
                // The program never shows a value of this type, so the function was never written out.
                writeln!(self.out, "    (void)v; (void)to; (void)prints; kr_fatal(\"`{key}` is missing\");").unwrap();
            }
            writeln!(self.out, "}}").unwrap();
            return;
        }
        writeln!(self.out, "    (void)v;").unwrap();
        match ty {
            Type::List(elem) => {
                self.emit_show_text("[");
                writeln!(self.out, "    for (size_t i = 0; i < v->len; i++) {{").unwrap();
                self.emit_show_item("v->data[i]", elem);
                writeln!(self.out, "    }}").unwrap();
                self.emit_show_text("]");
            }
            Type::Array(elem, len) => {
                self.emit_show_text("[");
                if *len > 0 {
                    writeln!(self.out, "    for (size_t i = 0; i < {len}ULL; i++) {{").unwrap();
                    self.emit_show_item("v->data[i]", elem);
                    writeln!(self.out, "    }}").unwrap();
                }
                self.emit_show_text("]");
            }
            Type::Map(k, val_ty) => {
                self.emit_show_text("{");
                writeln!(
                    self.out,
                    "    bool first = true;\n\
                     \x20   KrMapLoop loop = {{ 0, 0 }};\n\
                     \x20   while (kr_map_go(v->entries, sizeof(*v->entries), v->cap, &loop)) {{\n\
                     \x20       size_t i = kr_map_at(loop);\n\
                     \x20       if (!first) kr_show_text(to, \", \", 2u, prints);\n\
                     \x20       first = false;"
                )
                .unwrap();
                self.emit_show_expr("v->entries[i].key", k, true);
                self.emit_show_text(": ");
                self.emit_show_expr(&self.entry_val(k, val_ty, "v->entries[i]"), val_ty, true);
                writeln!(self.out, "    }}").unwrap();
                self.emit_show_text("}");
            }
            Type::Optional(inner) => {
                let (is_there, value) = if is_nullable_pointer(ty) {
                    ("*v != NULL".to_string(), "(*v)")
                } else if self.is_opt_boxed(ty) {
                    ("*v != NULL".to_string(), "(**v)")
                } else {
                    (self.holds(ty, "(*v)"), "v->val")
                };
                writeln!(self.out, "    if (!({is_there})) {{").unwrap();
                self.emit_show_text("none");
                writeln!(self.out, "    return; }}").unwrap();
                self.emit_show_expr(value, inner, true);
            }
            Type::Struct(name) => {
                let shown = display_type_name(name);
                if self.registry.is_c_union(name) {
                    self.emit_show_text(&format!("{shown}(..)"));
                } else if let Some(&s) = self.structs_by_name.get(name) {
                    let fields = s.fields.clone();
                    let mut before = format!("{shown}(");
                    for (fname, fty) in &fields {
                        self.emit_show_text(&format!("{before}{fname}: "));
                        self.emit_show_expr(&format!("v->f_{fname}"), fty, true);
                        before = ", ".to_string();
                    }
                    let has_more = self.registry.has_unknown_parts(name);
                    self.emit_show_text(if fields.is_empty() || has_more { &before } else { "" });
                    self.emit_show_text(if has_more { "..)" } else { ")" });
                } else {
                    self.emit_show_text(&format!("<{shown}>"));
                }
            }
            Type::Enum(name) => self.emit_show_enum(name),
            _ => {}
        }
        writeln!(self.out, "}}").unwrap();
    }

    fn emit_show_enum(&mut self, name: &str) {
        let Some(&e) = self.enums_by_name.get(name) else {
            self.emit_show_text(&format!("<{}>", display_type_name(name)));
            return;
        };
        let variants = e.variants.clone();
        writeln!(self.out, "    switch ({}) {{", self.tag(name, "(*v)")).unwrap();
        for (vidx, var) in variants.iter().enumerate() {
            writeln!(self.out, "    case {vidx}:").unwrap();
            self.emit_show_text(&format!("{}{}", var.name, if var.fields.is_empty() { "" } else { "(" }));
            for (fidx, (_, fty)) in var.fields.iter().enumerate() {
                if fidx > 0 {
                    self.emit_show_text(", ");
                }
                let field = format!("v->u.c{vidx}.f{fidx}");
                let is_boxed = self.registry.is_boxed_enum_field(name, fty);
                self.emit_show_expr(&if is_boxed { format!("(*{field})") } else { field }, fty, true);
            }
            if !var.fields.is_empty() {
                self.emit_show_text(")");
            }
            writeln!(self.out, "    break;").unwrap();
        }
        writeln!(self.out, "    default: break;\n    }}").unwrap();
    }

    /// Shows the item `i` of a list. What comes before it in the list stands in front of it already.
    fn emit_show_item(&mut self, expr: &str, ty: &Type) {
        writeln!(self.out, "    if (i > 0) kr_show_text(to, \", \", 2u, prints);").unwrap();
        self.emit_show_expr(expr, ty, true);
    }

    /// Adds a value of type `ty` to the text behind the pointer `to`, in quotes if it is a text inside of something.
    fn emit_show_expr(&mut self, expr: &str, ty: &Type, is_inside: bool) {
        let call = match ty {
            Type::Int(IntType::I128) => format!("kr_text_add_i128(to, {expr})"),
            Type::Int(IntType::U128) => format!("kr_text_add_u128(to, {expr})"),
            Type::Int(it) if it.is_signed() => format!("kr_text_add_i64(to, {expr})"),
            Type::Int(_) => format!("kr_text_add_u64(to, {expr})"),
            Type::Float(FloatType::F32) => format!("kr_text_add_f32(to, {expr})"),
            Type::Float(FloatType::F64) => format!("kr_text_add_f64(to, {expr})"),
            Type::Bool => format!("kr_text_add_bool(to, {expr})"),
            Type::Char if is_inside => format!("kr_show_quoted_char(to, {expr})"),
            Type::Char => format!("kr_text_add_char(to, {expr})"),
            Type::Str | Type::StrView => {
                let view = if *ty == Type::Str { format!("kr_str_as_view(&({expr}))") } else { expr.to_string() };
                format!("kr_show_{}(to, {view}, prints)", if is_inside { "quoted" } else { "str" })
            }
            ty if is_shown_in_steps(ty) => format!("kr_show_{}(&({expr}), to, prints)", self.mangle(ty)),
            Type::Ref { inner, .. } => {
                return self.emit_show_expr(&self.behind(ty, &format!("({expr})")), inner, is_inside);
            }
            _ => return self.emit_show_text(&name_in_brackets(ty)),
        };
        writeln!(self.out, "    {call};").unwrap();
    }

    /// Prints a value, and then `after`, which is a space or the end of the line.
    fn emit_print_expr(&mut self, expr: &str, ty: &Type, after: &str) {
        match ty {
            Type::Int(IntType::I8 | IntType::I16 | IntType::I32 | IntType::I64 | IntType::Isize) => {
                writeln!(self.out, "    kr_print_i64({expr}, '{after}');").unwrap();
            }
            Type::Int(IntType::U8 | IntType::U16 | IntType::U32 | IntType::U64 | IntType::Usize) => {
                writeln!(self.out, "    kr_print_u64({expr}, '{after}');").unwrap();
            }
            Type::Int(IntType::I128) => {
                writeln!(self.out, "    kr_print_i128({expr}, '{after}');").unwrap();
            }
            Type::Int(IntType::U128) => {
                writeln!(self.out, "    kr_print_u128({expr}, '{after}');").unwrap();
            }
            Type::Float(FloatType::F32) => {
                writeln!(self.out, "    kr_print_f32({expr}, '{after}');").unwrap();
            }
            Type::Float(FloatType::F64) => {
                writeln!(self.out, "    kr_print_f64({expr}, '{after}');").unwrap();
            }
            Type::Char => {
                writeln!(self.out, "    kr_print_char({expr}, '{after}');").unwrap();
            }
            Type::Bool => {
                writeln!(self.out, "    kr_print_bool({expr}, '{after}');").unwrap();
            }
            Type::Str => {
                writeln!(self.out, "    kr_print_strview(kr_str_as_view(&({expr})), '{after}');").unwrap();
            }
            Type::StrView => {
                writeln!(self.out, "    kr_print_strview({expr}, '{after}');").unwrap();
            }
            Type::Ref { inner, .. } => {
                self.emit_print_expr(&self.behind(ty, &format!("({expr})")), inner, after);
            }
            _ => {
                let name = name_in_brackets(ty);
                let (literal, len) = (escape_c_str(&name), name.len());
                writeln!(self.out, "    kr_print_strview(kr_strview_lit(\"{literal}\", {len}u), '{after}');").unwrap();
            }
        }
    }

    fn target_label(&self, bb: BlockId) -> String {
        if self.func.active_exit_bb == Some(bb) {
            "_kr_loop_exit".to_string()
        } else {
            format!("bb{bb}")
        }
    }

    /// Whether the block ends with a `when` that has all cases of its enum. C code can't get an enum and nothing can be
    /// cast to one, so there is never another case. Clang leaves out a comparison when it knows that.
    fn has_all_cases(&self, bb: &IrBlock) -> bool {
        let IrTerm::SwitchTag { cases, .. } = &bb.term else { return false };
        let Some(IrInst::EnumTag { enum_name, .. }) = bb.insts.last() else { return false };
        let names: HashSet<i128> = cases.iter().map(|(case, _)| case.first).collect();
        self.enums_by_name.get(enum_name).is_some_and(|e| e.variants.len() == names.len())
    }

    /// Goes to the block of the first case that has `value`, if one has it. clang makes faster code of two comparisons than of `case 48 ... 57`: it can do them for
    /// many items of a list at once.
    fn emit_ranges(&mut self, value: &str, ty: &Type, cases: &[(Case, BlockId)]) {
        let (smallest, largest) = arm_numbers::all_of(ty).expect("only whole numbers and letters have ranges");
        let ends = [smallest, largest].map(|end| arm_numbers::as_number(end, ty));
        let is_large = matches!(ty, Type::Int(IntType::I128 | IntType::U128));
        writeln!(self.out, "    {{ const {} of = {value};", self.c_type(ty)).unwrap();
        for group in cases.chunk_by(|(a, _), (b, _)| !is_large && a.first == a.last && b.first == b.last) {
            if let [(case, bb)] = group {
                let (lbl, first, last) = (self.target_label(*bb), case_number(case.first, ty), case_number(case.last, ty));
                let is_in = match case {
                    case if case.first == case.last => format!("of == {first}"),
                    case if case.first == ends[0] => format!("of <= {last}"),
                    case if case.last == ends[1] => format!("of >= {first}"),
                    _ => format!("of >= {first} && of <= {last}"),
                };
                writeln!(self.out, "    if ({is_in}) goto {lbl};").unwrap();
                continue;
            }
            writeln!(self.out, "    switch (of) {{").unwrap();
            for (case, bb) in group {
                let lbl = self.target_label(*bb);
                writeln!(self.out, "        case {}: goto {lbl};", case_number(case.first, ty)).unwrap();
            }
            writeln!(self.out, "        default: break;\n    }}").unwrap();
        }
        writeln!(self.out, "    }}").unwrap();
    }

    fn emit_term(&mut self, f: &IrFunction, bb: &IrBlock, next_bb: Option<BlockId>) {
        let is_fallthrough = |bb: BlockId| self.func.active_exit_bb != Some(bb) && Some(bb) == next_bb;
        match &bb.term {
            IrTerm::Jump(bb) => {
                if !is_fallthrough(*bb) {
                    let lbl = self.target_label(*bb);
                    writeln!(self.out, "    goto {lbl};").unwrap();
                }
            }
            IrTerm::Branch {
                cond,
                then_bb,
                else_bb,
            } => {
                let mut c = self.val_expr(*cond);
                if asks_for_overflow(bb, *cond) {
                    c = format!("KR_LIKELY({c})");
                }
                let t = self.target_label(*then_bb);
                let e = self.target_label(*else_bb);
                if then_bb == else_bb {
                    if !is_fallthrough(*then_bb) {
                        writeln!(self.out, "    goto {t};").unwrap();
                    }
                } else if is_fallthrough(*else_bb) {
                    writeln!(self.out, "    if ((bool)({c})) goto {t};").unwrap();
                } else if is_fallthrough(*then_bb) {
                    writeln!(self.out, "    if (!((bool)({c}))) goto {e};").unwrap();
                } else {
                    writeln!(self.out, "    if ((bool)({c})) goto {t}; else goto {e};").unwrap();
                }
            }
            IrTerm::BranchLikely {
                cond,
                then_bb,
                else_bb,
            } => {
                let c = self.val_expr(*cond);
                let t = self.target_label(*then_bb);
                let e = self.target_label(*else_bb);
                if is_fallthrough(*else_bb) {
                    writeln!(self.out, "    if (KR_LIKELY({c})) goto {t};").unwrap();
                } else {
                    writeln!(
                        self.out,
                        "    if (KR_LIKELY({c})) goto {t}; else goto {e};"
                    )
                    .unwrap();
                }
            }
            IrTerm::SwitchTag {
                scrutinee,
                cases,
                default_bb,
            } => {
                let mut cases = cases.clone();
                if let Some(IrInst::EnumTag { dst, scrutinee: value, enum_name, is_ref }) = bb.insts.last()
                    && dst == scrutinee
                    && let Tag::Inside { large, cases: count @ 3.., place, .. } = &*self.tag_of(enum_name)
                {
                    // Only the largest case has no number of its own, so it is faster to ask for that one first.
                    let value = if *is_ref { format!("(*v{value})") } else { format!("v{value}") };
                    let found = cases.iter().position(|(case, _)| case.first == *large as i128);
                    let bb = found.map_or(*default_bb, |i| cases.remove(i).1);
                    let (number, lbl) = (place.number_of(&value), self.target_label(bb));
                    writeln!(self.out, "    if ({number} >= {count}u) goto {lbl};").unwrap();
                }
                let scr_ty = &f.locals[*scrutinee].ty;
                let def_fall = is_fallthrough(*default_bb);
                let def_lbl = self.target_label(*default_bb);
                if *scr_ty == Type::Bool {
                    for (val, bb) in &cases {
                        let lbl = self.target_label(*bb);
                        if val.first != 0 {
                            writeln!(self.out, "    if (v{scrutinee}) goto {lbl};").unwrap();
                        } else {
                            writeln!(self.out, "    if (!v{scrutinee}) goto {lbl};").unwrap();
                        }
                    }
                    if !def_fall {
                        writeln!(self.out, "    goto {def_lbl};").unwrap();
                    }
                } else if cases.iter().any(|(case, _)| case.first != case.last) {
                    let (value, ty) = (self.val_expr(*scrutinee), scr_ty.clone());
                    self.emit_ranges(&value, &ty, &cases);
                    if !def_fall {
                        writeln!(self.out, "    goto {def_lbl};").unwrap();
                    }
                } else if matches!(scr_ty, Type::Int(IntType::I128 | IntType::U128)) {
                    for (case, bb) in &cases {
                        let lbl = self.target_label(*bb);
                        writeln!(self.out, "    if (v{scrutinee} == {}) goto {lbl};", case_number(case.first, scr_ty)).unwrap();
                    }
                    if !def_fall {
                        writeln!(self.out, "    goto {def_lbl};").unwrap();
                    }
                } else {
                    let scr = self.val_expr(*scrutinee);
                    writeln!(self.out, "    switch ({scr}) {{").unwrap();
                    for (case, bb) in &cases {
                        let lbl = self.target_label(*bb);
                        writeln!(self.out, "        case {}: goto {lbl};", case_number(case.first, scr_ty)).unwrap();
                    }
                    if self.has_all_cases(bb) {
                        writeln!(self.out, "        default: KR_NEVER;").unwrap();
                    } else if def_fall {
                        writeln!(self.out, "        default: break;").unwrap();
                    } else {
                        writeln!(self.out, "        default: goto {def_lbl};").unwrap();
                    }
                    writeln!(self.out, "    }}").unwrap();
                }
            }
            IrTerm::Return(Some(v)) => {
                let e = self.val_expr(*v);
                if !self.func.has_struct {
                    writeln!(self.out, "    return {e};").unwrap();
                } else if e == format!("v{v}") {
                    writeln!(self.out, "    kr_own.done = true; return {e};").unwrap();
                } else {
                    // This can still crash.
                    let ct = self.c_type(&Self::fn_ret_type(f));
                    writeln!(self.out, "    {{ {ct} result = {e}; kr_own.done = true; return result; }}").unwrap();
                }
            }
            IrTerm::Return(None) => {
                let done = if self.func.has_struct { "kr_own.done = true; " } else { "" };
                writeln!(self.out, "    {done}return;").unwrap();
            }
            IrTerm::Unreachable => writeln!(self.out, "    kr_fatal(\"unreachable\");").unwrap(),
        }
    }

    /// Extracts the element type `T` of a monomorphized `std/sync::{Channel,Sender,Receiver,Mutex,Shared}[T]` method.
    fn sync_owner_elem_type(&self, f: &IrFunction, is_ctor: bool) -> Option<Type> {
        let owner_ty = if is_ctor {
            &f.return_type
        } else {
            &f.params.first()?.2
        };
        let struct_name = match owner_ty {
            Type::Struct(name) => name,
            Type::Ref { inner, .. } => match inner.as_ref() {
                Type::Struct(name) => name,
                _ => return None,
            },
            _ => return None,
        };
        self.registry
            .instances
            .get(struct_name)
            .and_then(|(_, args)| args.first().cloned())
    }

    /// Emits `park(self, timeout_ms, handler)` or `park_with(self, timeout_ms, state, handler)`, or one of the others that are
    /// like `park_with`. `way` is the end of the name of the function in C. Before it comes the function that starts the new
    /// task, which gives everything to the handler.
    fn emit_park(&mut self, f: &IrFunction, tls: bool, way: &str) {
        let cname = c_fn_name(&f.name);
        let (Some((stream, _, stream_ty)), Some((handler, _, handler_ty))) = (f.params.first(), f.params.last()) else {
            unreachable!("`park` has a stream and a handler");
        };
        let timeout = f.params[1].0;
        let state = (f.params.len() == 4).then(|| &f.params[2]);
        let Type::Fn(handler_fn) = handler_ty else {
            unreachable!("the handler of `park` is a function");
        };
        let reason_ct = self.c_type(handler_fn.params.last().expect("the handler of `park` gets a reason"));

        let (mut field, mut value) = (String::new(), String::new());
        let mut args = vec![self.given(stream_ty, "_a.stream")];
        if let Some((state, _, ty)) = state {
            field = format!("    {} state;\n", self.c_type(ty));
            args.push(self.given(ty, "_a.state"));
            value = format!(", v{state}");
        }
        args.push(self.given(handler_fn.params.last().expect("a reason"), "_reason"));
        let call = self.call_of_value(handler_ty, "_a.handler", &args, "");
        let (closed, start, keep) = if tls {
            // The handle in the arguments is still an owner, also when somebody has closed the connection.
            (format!("v{stream}.f_raw == 0"), format!("kr_tls_park{way}((KrTls*)(uintptr_t)v{stream}.f_raw"), "")
        } else {
            let keep = "    /* Its number can already belong to something else, so the stream must not close it again. */\n    \
                        if (_a.why == EBADF) _a.stream.f_fd = -1;\n";
            (format!("v{stream}.f_fd < 0"), format!("kr_net_park{way}((int)v{stream}.f_fd"), keep)
        };
        writeln!(
            self.out,
            "\
typedef struct _KrParkArgs_{cname} {{
    int why; /* `kr_net_park` wants this first */
    {handler_ct} handler;
    {stream_ct} stream;
{field}}} _KrParkArgs_{cname};
KR_UNUSED static void _kr_park_tramp_{cname}(void* _raw) {{
    _KrParkArgs_{cname} _a;
    memcpy(&_a, _raw, sizeof(_a));
    {reason_ct} _reason;
    _reason.tag = _a.why == 0 ? 0 : _a.why == ETIMEDOUT ? 1 : _a.why == KR_ERR_STOPPED ? 2 : 3;
{keep}{own}    {call}
}}
{sig} {{
    _KrParkArgs_{cname} _a = {{ 0, v{handler}, v{stream}{value} }};
    _a.why = {closed} ? EBADF : {start}, v{timeout}, _kr_park_tramp_{cname}, &_a, sizeof(_a));
    /* The system has no room for it, or the connection was closed before. The handler still has to run once. */
    if (_a.why != 0) kr_note_spawn(_kr_park_tramp_{cname}, &_a, sizeof(_a));
}}
",
            own = self.own_value(handler_ty, "_a.handler"),
            handler_ct = self.c_type(handler_ty),
            stream_ct = self.c_type(stream_ty),
            sig = self.fn_sig_string(f),
        )
        .unwrap();
    }

    /// The name that a function was written with: `std/json::parse` for each of its versions.
    fn template_of<'f>(&'f self, f: &'f IrFunction) -> &'f str {
        self.registry.written_from.get(&f.name).map_or(f.name.as_str(), String::as_str)
    }

    /// Whether nobody but the library uses this function. `std/http` goes on after a panic in the function of a visitor,
    /// but that is a mistake in the function all the same.
    fn is_only_for_library(&self, f: &IrFunction) -> bool {
        let users: Vec<_> = self.all_functions().filter(|user| names_in(user).any(|name| f.name == name)).collect();
        !users.is_empty() && users.iter().all(|user| module_of(outermost(&user.name)).starts_with("std/"))
    }

    /// Writes a function that does `call` and gives its result, or `none` if there was a panic in it. Without a result, it
    /// gives `false` for that. If the call fails, so does this function, with the same error. `fields` are the parameters
    /// that the call finds in `_c`. `own` closes what this function owns itself. `calls` has the call without a result, and
    /// the one that puts it into `_c->result`.
    fn emit_catch(&mut self, f: &IrFunction, fields: &[(String, LocalId)], own: &str, (call, put): (String, String)) {
        let (cname, sig, ret_ty) = (c_fn_name(&f.name), self.fn_sig_string(f), Self::fn_ret_type(f));
        let ret_ct = self.c_type(&ret_ty);
        let types: Vec<String> = fields.iter().map(|(name, id)| format!("{} {name};", self.c_type(&f.locals[*id].ty))).collect();
        let types = types.join(" ");
        // Without this, a test couldn't have a panic on purpose.
        let expected = match self.test_mode && !self.is_only_for_library(f) {
            true => "    kr_crash_is_expected();\n",
            false => "",
        };
        if let Type::Fallible { ok, err } = &ret_ty {
            // What the call gives has no `?` yet, and is nothing for a function without a result.
            let result = match &**ok {
                Type::Optional(result) => (**result).clone(),
                _ => Type::Void,
            };
            let called = self.c_type(&Type::Fallible { ok: Box::new(result.clone()), err: err.clone() });
            let (none, some) = match (&**ok, is_nullable_pointer(ok)) {
                (Type::Optional(_), true) => {
                    ("_res.u.ok = NULL;".to_string(), "_res.u.ok = _c.result.u.ok;".to_string())
                }
                (Type::Optional(_), false) if self.is_opt_boxed(ok) => {
                    let ct = self.c_type(&result);
                    let some = format!("_res.u.ok = ({ct}*)kr_xmalloc(sizeof({ct})); *_res.u.ok = _c.result.u.ok;");
                    ("_res.u.ok = NULL;".to_string(), some)
                }
                (Type::Optional(_), false) => {
                    (self.put_none(ok, "_res.u.ok"), self.put_some(ok, "_res.u.ok", "_c.result.u.ok"))
                }
                _ => ("_res.u.ok = false;".to_string(), "_res.u.ok = true;".to_string()),
            };
            let error = if result == Type::Void { "_c.result.err" } else { "_c.result.u.err" };
            let values: String = fields.iter().map(|(name, id)| format!("    _c.{name} = v{id};\n")).collect();
            writeln!(
                self.out,
                "typedef struct {{ {types} {called} result; }} _KrCatch_{cname};
KR_UNUSED static void _kr_catch_{cname}(void* _raw) {{
{expected}    _KrCatch_{cname}* _c = (_KrCatch_{cname}*)_raw;
    {put}
}}
{sig} {{
{own}    _KrCatch_{cname} _c;
{values}    {ret_ct} _res;
    memset(&_res, 0, sizeof(_res));
    _res.is_ok = true;
    if (kr_crash_catch(_kr_catch_{cname}, &_c)) {{ {none} return _res; }}
    if (_c.result.is_ok) {{ {some} return _res; }}
    _res.is_ok = false;
    _res.u.err = {error};
    return _res;
}}\n",
            )
            .unwrap();
            return;
        }
        let Type::Optional(result) = &ret_ty else {
            let values: Vec<String> = fields.iter().map(|(_, id)| format!("v{id}")).collect();
            writeln!(
                self.out,
                "typedef struct {{ {types} }} _KrCatch_{cname};
KR_UNUSED static void _kr_catch_{cname}(void* _raw) {{
{expected}    _KrCatch_{cname}* _c = (_KrCatch_{cname}*)_raw;
    {call}
}}
{sig} {{
{own}    _KrCatch_{cname} _c = {{ {} }};
    return !kr_crash_catch(_kr_catch_{cname}, &_c);
}}\n",
                values.join(", "),
            )
            .unwrap();
            return;
        };
        let result_ct = self.c_type(result);
        let none;
        let (none, some) = if is_nullable_pointer(&ret_ty) {
            ("return NULL;", "return _c.result;".to_string())
        } else if self.is_opt_boxed(&ret_ty) {
            let some = format!(
                "{result_ct}* _box = ({result_ct}*)kr_xmalloc(sizeof({result_ct}));
    *_box = _c.result;
    return _box;"
            );
            ("return NULL;", some)
        } else {
            none = format!("{{ {} return _res; }}", self.put_none(&ret_ty, "_res"));
            (none.as_str(), format!("{}\n    return _res;", self.put_some(&ret_ty, "_res", "_c.result")))
        };
        let result_here = match none.contains("_res") {
            true => format!("    {ret_ct} _res;\n    memset(&_res, 0, sizeof(_res));\n"),
            false => String::new(),
        };
        let values: String = fields.iter().map(|(name, id)| format!("    _c.{name} = v{id};\n")).collect();
        writeln!(
            self.out,
            "typedef struct {{ {types} {result_ct} result; }} _KrCatch_{cname};
KR_UNUSED static void _kr_catch_{cname}(void* _raw) {{
{expected}    _KrCatch_{cname}* _c = (_KrCatch_{cname}*)_raw;
    {put}
}}
{sig} {{
{own}    _KrCatch_{cname} _c;
{values}{result_here}    if (kr_crash_catch(_kr_catch_{cname}, &_c)) {none}
    {some}
}}\n",
        )
        .unwrap();
    }

    /// The call in a function with `starts`, in C. Its parameters are in `from` as `a0`, `a1` and so on.
    fn call_in_start(&self, f: &IrFunction, from: &str) -> String {
        let given = f.params.iter().enumerate().map(|(i, (_, _, ty))| self.given(ty, &format!("{from}a{i}")));
        let given: Vec<String> = given.collect();
        let mut insts = f.blocks.iter().flat_map(|block| &block.insts);
        let called = insts.find_map(|inst| match inst {
            IrInst::Call { callee: IrCallee::Function(name) | IrCallee::Closure { function: name, .. }, .. } => Some(c_fn_name(name)),
            IrInst::Call { callee: IrCallee::Value(_), .. } => Some(format!("{from}a0->code")),
            _ => None,
        });
        format!("{}({})", called.expect("a function with `starts` calls something"), given.join(", "))
    }

    /// Writes the function of `sync.catch_panic(|| ..)`. It gets the closure, and then what goes to it.
    fn emit_caught_closure(&mut self, f: &IrFunction) {
        let fields: Vec<(String, LocalId)> = f.params.iter().enumerate().map(|(i, (id, _, _))| (format!("a{i}"), *id)).collect();
        let call = self.call_in_start(f, "_c->");
        self.emit_catch(f, &fields, "", (format!("{call};"), format!("_c->result = {call};")));
    }

    /// If a task can't start because all others wait for each other, the start is a panic. Nobody else owns what was meant
    /// for the task then, so the function that starts it closes that: the `owned` parts of its struct `a`, which is of the C
    /// type `args`, and the block for the result. A thread always starts, or the program ends.
    fn unstarted(&self, cname: &str, args: &str, owned: &[(String, &Type)], has_join: bool, is_thread: bool) -> Unstarted {
        let mut drops: Vec<String> = Vec::new();
        for (part, ty) in owned {
            match self.is_counted(ty) {
                true => drops.push(format!("    kr_closure_drop((uintptr_t){part});\n")),
                false => drops.extend(self.emit_drop_call(ty, &format!("&{part}")).map(|drop| format!("    {drop};\n"))),
            }
        }
        if has_join {
            drops.push("    kr_free(a->join, sizeof(*a->join));\n".to_string());
        }
        if drops.is_empty() || is_thread {
            return Unstarted::default();
        }
        Unstarted {
            closes: format!(
                "KR_UNUSED static inline void _kr_unstarted_{cname}({args}** at) {{
    {args}* a = *at;
    if (KR_LIKELY(a == NULL)) return;
{}}}\n",
                drops.concat()
            ),
            before: format!("    __attribute__((cleanup(_kr_unstarted_{cname}))) {args}* unstarted = &a;\n"),
            after: "    unstarted = NULL;\n",
        }
    }

    /// Writes a function that starts a task with its parameters. They wait in a struct until the task runs. If it gives a
    /// task, the result goes into a block that the task and whoever waits for it share.
    fn emit_start(&mut self, f: &IrFunction, start: &IrStart) {
        let cname = c_fn_name(&f.name);
        let (kr_spawn, and_join) = match (start.way == IrWay::Thread, f.return_type == Type::Void) {
            (true, _) => ("kr_spawn_os", ""),
            (false, true) => ("kr_spawn", ""),
            (false, false) => ("kr_spawn_join", ", &a.join->join.state"),
        };
        let mut fields: Vec<String> =
            f.params.iter().enumerate().map(|(i, (_, _, ty))| format!("{} a{i};", self.c_type(ty))).collect();
        let call = self.call_in_start(f, "a.");
        let mut values: Vec<String> = f.params.iter().map(|(id, _, _)| format!("v{id}")).collect();
        let ty = &start.result;
        let mut runs = match self.emit_drop_call(ty, "&unused") {
            Some(drop) => format!("    {} unused = {call};\n    {drop};\n", self.c_type(ty)),
            None => format!("    {call};\n"),
        };
        let mut gives = String::new();
        if f.return_type != Type::Void {
            let block = format!("KrTaskOf_{}", self.mangle(ty));
            fields.insert(0, format!("{block}* join;"));
            values.insert(0, format!("({block}*)kr_join_new(sizeof({block}))"));
            let put = if *ty == Type::Void { "" } else { "a.join->result = " };
            let drop_result = self.emit_drop_call(ty, "&a.join->result").map(|d| format!("        {d};\n"));
            runs = format!(
                "    __attribute__((cleanup(kr_join_crash))) KrJoinTask here = {{ &a.join->join, sizeof(*a.join) }};
    {put}{call};
    here.join = NULL;
    if (kr_join_end(&a.join->join, KR_JOIN_DONE)) {{
{}        kr_free(a.join, sizeof(*a.join));
    }}
",
                drop_result.unwrap_or_default()
            );
            gives = format!("    return ({}){{ .f_raw = (size_t)(uintptr_t)a.join }};\n", self.c_type(&f.return_type));
        }
        let sig = self.fn_sig_string(f);
        let owned: Vec<(String, &Type)> =
            f.params.iter().enumerate().map(|(i, (_, _, ty))| (format!("a->a{i}"), ty)).collect();
        let has_join = f.return_type != Type::Void;
        let unstarted = self.unstarted(&cname, &format!("_KrStart_{cname}"), &owned, has_join, start.way == IrWay::Thread);
        if fields.is_empty() {
            let run = format!("KR_UNUSED static void _kr_run_{cname}(void* _raw) {{\n    (void)_raw;\n{runs}}}");
            writeln!(self.out, "{run}\n{sig} {{\n    {kr_spawn}(_kr_run_{cname}, NULL, 0);\n}}\n").unwrap();
            return;
        }
        writeln!(
            self.out,
            "typedef struct {{ {} }} _KrStart_{cname};
KR_UNUSED static void _kr_run_{cname}(void* _raw) {{
    _KrStart_{cname} a;
    memcpy(&a, _raw, sizeof(a));
{runs}}}
{}{sig} {{
    _KrStart_{cname} a = {{ {} }};
{}    {kr_spawn}(_kr_run_{cname}, &a, sizeof(a){and_join});
{}{gives}}}\n",
            fields.join(" "),
            unstarted.closes,
            values.join(", "),
            unstarted.before,
            unstarted.after,
        )
        .unwrap();
    }

    /// Whether `arg` is a function that C only calls during the call that gets it, and that can wait. Then the task keeps
    /// its thread from before the call, and not each time that C calls the function.
    fn waits_during_call(&self, f: &IrFunction, arg: LocalId) -> bool {
        if self.waits_in_c.is_empty() || self.local_type(arg).in_sum().as_fn().is_none() {
            return false;
        }
        let insts = || f.blocks.iter().flat_map(|block| &block.insts);
        // If C can also get a null, the address is in an optional value.
        let some = insts().find_map(|inst| match inst {
            IrInst::MakeSome { dst, val, .. } if *dst == arg => Some(*val),
            _ => None,
        });
        let arg = some.unwrap_or(arg);
        let name = insts().find_map(|inst| match inst {
            IrInst::Const { dst, value: IrConst::Function(name) } if *dst == arg => Some(&name[..]),
            _ => None,
        });
        name.is_some_and(|name| self.waits_in_c.get(name) == Some(&false))
    }

    /// Writes a function that C calls. It checks what C gives, because the types promise that no pointer is null, and that
    /// nothing else leads to what a `&mut` can change. A panic ends the program here, before it gets into C code.
    fn emit_way_from_c(&mut self, f: &IrFunction) {
        // C can give the same pointer twice, so nothing here may count on it.
        let sig = self.fn_sig_string(f).replace("* restrict v", "* v");
        let can_be_freed =
            self.freed_while_it_runs.contains(&f.name[..]) && f.params.iter().any(|(_, _, ty)| self.is_counted(ty));
        writeln!(self.out, "{sig} {{").unwrap();
        let (hold, let_go) = match f.is_kept_by_c() && self.waits_in_c.contains_key(&f.name[..]) {
            true => ("    KrHeld held = kr_c_hold();\n", "    kr_c_let_go(held);\n"),
            false => ("", ""),
        };
        // The list of a panic says `called by C code`. Only C knows the place.
        let calls = vec![Span::default()];
        self.callers.push(Caller {
            c_name: c_fn_name(&f.name),
            name: "C code".to_string(),
            calls,
            uses: HashSet::new(),
        });
        let (callee, args) = match f.blocks[0].insts.first() {
            Some(IrInst::Call { callee, args, .. }) => (callee, args),
            // C lets go of a closure. If something in it crashes while it closes, that ends the program anyway.
            _ => {
                let (id, _, ty) = &f.params[0];
                let drop = match self.is_counted(ty) {
                    true => format!("    {}kr_closure_drop((uintptr_t)v{id});\n", calls::mark(1)),
                    false => String::new(),
                };
                writeln!(self.out, "{hold}{drop}{let_go}}}\n").unwrap();
                return;
            }
        };
        // The function value that C has kept. One without variables of its own isn't needed for the call.
        let has_value = !matches!(callee, IrCallee::Function(_));
        let kept = f.params.iter().find(|(_, _, ty)| has_value && matches!(ty, Type::Fn(_)));
        let shown = match callee.function() {
            Some(name) => calls::shown_name(name, |test| self.module.tests.get(test).map(|test| &test.name[..])),
            None => "a closure".to_string(),
        };
        let shown = escape_c_str(&shown);
        let never_null: Vec<(LocalId, &str)> = f
            .params
            .iter()
            .filter(|(id, _, ty)| {
                matches!(ty, Type::Ref { .. } | Type::CPtr { .. }) || kept.is_some_and(|(kept, _, _)| kept == id)
            })
            .map(|(id, name, _)| (*id, &name[..]))
            .collect();
        if !never_null.is_empty() {
            // One way out for all of them. With more, clang makes a stack frame in each call.
            let tests: Vec<String> = never_null.iter().map(|(id, _)| format!("v{id} == NULL")).collect();
            let mut message = String::new();
            for (i, (id, name)) in never_null.iter().enumerate() {
                if i + 1 < never_null.len() {
                    write!(message, "v{id} == NULL ? ").unwrap();
                }
                write!(message, "\"C gave null for `{name}` in {shown}, but its type has no `?`\"").unwrap();
                message += if i + 1 < never_null.len() { " : " } else { "" };
            }
            writeln!(self.out, "    if (KR_UNLIKELY({})) kr_fatal({message});", tests.join(" || ")).unwrap();
        }
        let pointers: Vec<(LocalId, &str, bool)> = f
            .params
            .iter()
            .filter_map(|(id, name, ty)| match ty.in_sum() {
                Type::Ref { mutable, .. } if ty.as_closure().is_none() => Some((*id, &name[..], *mutable)),
                _ => None,
            })
            .collect();
        for (i, (a, first, changes)) in pointers.iter().enumerate() {
            for (b, second, _) in pointers[i + 1..].iter().filter(|(_, _, other)| *changes || *other) {
                let both = format!("`{first}` and `{second}` in {shown}");
                let message = format!("C gave the same memory for {both}, and one of them can change it");
                let part = |a, b| format!("(uintptr_t)v{a} < (uintptr_t)v{b} + sizeof(*v{b})");
                let test = format!("v{a} != NULL && {} && {}", part(a, b), part(b, a));
                writeln!(self.out, "    if (KR_UNLIKELY({test})) kr_fatal(\"{message}\");").unwrap();
            }
        }
        for (id, _, ty) in &f.params {
            match (ty.in_sum(), ty) {
                (Type::Ref { mutable: true, inner }, _) if **inner == Type::Bool => {
                    writeln!(self.out, "    if (v{id} != NULL) kr_c_bool_at(v{id});").unwrap();
                }
                // C may not want this one to change, so Kraken gets a copy.
                (Type::Ref { mutable: false, inner }, _) if **inner == Type::Bool => {
                    writeln!(self.out, "    bool given{id} = v{id} != NULL && *(uint8_t const*)v{id} != 0;").unwrap();
                    writeln!(self.out, "    if (v{id} != NULL) v{id} = &given{id};").unwrap();
                }
                _ => {}
            }
        }
        let has_edge = self.crashes.as_ref().is_some_and(|crashes| crashes.can_crash_in(f, &[0]));
        let closure = f.params.iter().find(|(_, _, ty)| ty.as_closure().is_some());
        let argument = |id: &LocalId| self.given(&f.locals[*id].ty, &format!("v{id}"));
        let given = closure.iter().map(|(id, _, _)| format!("v{id}")).chain(args.iter().map(argument));
        let given: Vec<String> = given.collect();
        let (code, name) = match callee.function() {
            Some(name) => (String::new(), c_fn_name(name)),
            None if kept.is_some() => Default::default(),
            None => {
                let (id, _, ty) = closure.expect("it calls the closure that it gets");
                (format!("    {}_code code = v{id}->code;\n", self.c_type(ty.behind_pointers())), "code".to_string())
            }
        };
        let call = format!("{}{name}({})", calls::mark(1), given.join(", "));
        // While it runs, the closure has no code. So C can't call it again, and nothing else can change what it changes.
        let (runs, ran) = match closure.filter(|_| self.called_again_by_c.contains(&f.name[..])) {
            Some((id, _, _)) => {
                let message = format!("C called {shown} again while it still runs");
                let test = format!("    if (KR_UNLIKELY(v{id}->code == NULL)) kr_fatal(\"{message}\");\n");
                let place =
                    format!("(({}*)(uintptr_t)v{id})->code", self.c_type(self.local_type(*id).behind_pointers()));
                let taken = format!("    __typeof__(v{id}->code) runs = v{id}->code;\n    {place} = NULL;\n");
                (test + &taken, format!("    {place} = runs;\n"))
            }
            None => Default::default(),
        };
        let (put, back) = match &f.return_type {
            Type::Void => (String::new(), ""),
            ty => (format!("{} result = ", self.c_type(ty)), "    return result;\n"),
        };
        let (edge, left) = match has_edge {
            true => ("    __attribute__((cleanup(kr_c_edge))) bool left = false;\n", "    left = true;\n"),
            // So that the call doesn't become a jump. Then this function would be missing in the list of a panic.
            false if self.crashes.is_none() => ("", "    __asm__ volatile(\"\");\n"),
            false => ("", ""),
        };
        let (call, own, end) = match kept {
            Some((id, _, ty)) => {
                let value = format!("(uintptr_t)v{id}");
                let args: Vec<String> = args.iter().map(argument).collect();
                let put = if put.is_empty() { String::new() } else { "result = ".to_string() };
                let call = match callee.function() {
                    Some(name) => {
                        let args: String = args.iter().map(|arg| format!(", {arg}")).collect();
                        format!("{put}{}{}(kr_closure_of({value}){args});", calls::mark(1), c_fn_name(name))
                    }
                    None => self.call_of_value(ty, &format!("v{id}"), &args, &format!("{put}{}", calls::mark(1))),
                };
                // C can free it while it runs. Then it closes after that. So it has one more owner, from the start: once the
                // others can see how far it is, they can be faster.
                let (own, end) = match can_be_freed {
                    true => (format!("    kr_closure_copy({value});\n"), format!("    kr_closure_drop({value});\n")),
                    false => Default::default(),
                };
                (call, own, end)
            }
            None => {
                let unused = f.params.iter().find(|(_, _, ty)| matches!(ty, Type::Fn(_)));
                let unused = unused.map_or(String::new(), |(id, _, _)| format!("    (void)v{id};\n"));
                (format!("{put}{call};"), unused, String::new())
            }
        };
        let result = match kept.is_some() && !put.is_empty() {
            true => format!("    {};\n", put.trim_end().trim_end_matches('=').trim_end()),
            false => String::new(),
        };
        writeln!(self.out, "{edge}{hold}{result}{code}{runs}{own}    {call}\n{end}{ran}{let_go}{left}{back}}}\n")
            .unwrap();
    }

    /// Whether each part of the program could have this function of the library.
    fn needs_no_system_header(&self, f: &IrFunction) -> bool {
        let of_library = ["std/collections::", "std/json::", RANDOM_STEP, RANDOM_INSIDE, HIDDEN[0], HIDDEN[1]];
        let template = self.template_of(f);
        in_text_h(template).is_some() || of_library.iter().any(|name| template.starts_with(name))
    }

    /// Emits direct C runtime bodies for bundled `std/os`, `std/clock`, `std/fs`, `std/exec`,
    /// `std/net`, `std/sqlite`, and `std/sync` functions. Returns `true` if `f` was handled.
    fn try_emit_std_runtime_fn(&mut self, f: &IrFunction) -> bool {
        let ret_ty = Self::fn_ret_type(f);
        let ret_ct = self.c_type(&ret_ty);
        let p = |idx: usize| f.params[idx].0;
        if let Some(start) = f.starts.as_ref().filter(|_| f.starts_task()) {
            match start.way {
                IrWay::FromC { .. } => unreachable!("written by `emit_way_from_c`"),
                IrWay::Caught => self.emit_caught_closure(f),
                IrWay::Task | IrWay::Thread => self.emit_start(f, start),
            }
            return true;
        }
        let template = self.template_of(f);

        // A program can add functions of its own to a type of the library. Those are in another module.
        let is_tls = crate::names::module_of(template) == "std/tls";
        if is_tls && (!self.has_tls || !self.asks_system && crashes::ASK_SYSTEM.contains(&template)) {
            // Nothing calls it, see `crashes::tls_that_runs`. If that is ever wrong, the program must not go on with a value
            // that means nothing.
            let unused: String = f.params.iter().map(|param| format!("(void)v{}; ", param.0)).collect();
            let body = "kr_fatal(\"std/tls was left out of this program, which is a mistake in Kraken\");";
            writeln!(self.out, "{} {{\n    {unused}{body}\n}}\n", self.fn_sig_string(f)).unwrap();
            return true;
        }
        if let Some(call) = in_text_h(template) {
            let values: Vec<String> = f.params.iter().map(|param| format!("v{}", param.0)).collect();
            writeln!(self.out, "{} {{ {call}({}); }}\n", self.fn_sig_string(f), values.join(", ")).unwrap();
            return true;
        }
        if template == "std/collections::is_text" {
            self.emit_is_text(f);
            return true;
        }
        if let Some(name) = template.strip_prefix("std/collections::") {
            let name = name.to_string();
            return self.emit_slot_fn(f, &name);
        }
        if template == "std/http::most_files" {
            writeln!(self.out, "{} {{ return kr_sys_most_files(); }}\n", self.fn_sig_string(f)).unwrap();
            return true;
        }
        if template == "std/http::the_pool" {
            // Kraken has no variables outside of functions, and this is the only thing that the library needs one for.
            let ty = &f.params[0].2;
            let make = self.own_value(ty, "v0") + "    " + &self.call_of_value(ty, "v0", &[], "pool = ");
            let make = make.replace("v0", &format!("v{}", p(0)));
            writeln!(
                self.out,
                "{} {{\n\
                 \x20   static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;\n\
                 \x20   static {ret_ct} pool;\n\
                 \x20   kr_sys_lock(&lock);\n\
                 \x20   if (pool.f_raw == 0) {{ {make} }}\n\
                 \x20   {ret_ct} out = pool;\n\
                 \x20   kr_shared_keep((void*)(uintptr_t)out.f_raw);\n\
                 \x20   kr_sys_unlock(&lock);\n\
                 \x20   return out;\n\
                 }}\n",
                self.fn_sig_string(f)
            )
            .unwrap();
            return true;
        }
        if template == "std/json::put" {
            // In whole parts, as in `taken`: what reads the value next would wait for pieces of another size.
            // On x86-64, the function gets the address of a value that is this large. See `param`.
            let value = if self.is_given_by_address(&f.params[1].2) { format!("*p{}", p(1)) } else { format!("v{}", p(1)) };
            writeln!(
                self.out,
                "{} {{\n\
                 \x20   uint64_t part[4];\n\
                 \x20   _Static_assert(sizeof({value}) == sizeof(part), \"four parts\");\n\
                 \x20   memcpy(part, &{value}, sizeof(part));\n\
                 \x20   __asm__(\"\" : \"+r\"(part[0]), \"+r\"(part[1]), \"+r\"(part[2]), \"+r\"(part[3]));\n\
                 \x20   memcpy(v{}, part, sizeof(part));\n\
                 }}\n",
                self.fn_sig_string(f),
                p(0)
            )
            .unwrap();
            return true;
        }
        if template == "std/json::nothing" {
            // In several lines, or the other parts of a program would get no copy of it, and every loop over a list would call it.
            writeln!(self.out, "{} {{\n    return ({ret_ct}){{ 0 }};\n}}\n", self.fn_sig_string(f)).unwrap();
            return true;
        }
        if template == "std/json::are_equal" {
            self.emit_json_equal(f);
            return true;
        }
        if template == "std/json::hash_of" {
            let text = p(0);
            // Names are short, and two multiplications with keys of this run take less time than `kr_hash_bytes`.
            writeln!(
                self.out,
                "{} {{\n\
                 \x20   size_t len = v{text}.len;\n\
                 \x20   if (len > 16u) return kr_hash_bytes(v{text}.ptr, len);\n\
                 \x20   uint64_t first = 0, last = 0;\n\
                 \x20   if (len >= 8u) {{\n\
                 \x20       memcpy(&first, v{text}.ptr, 8);\n\
                 \x20       memcpy(&last, v{text}.ptr + len - 8u, 8);\n\
                 \x20   }} else if (len >= 4u) {{\n\
                 \x20       memcpy(&first, v{text}.ptr, 4);\n\
                 \x20       memcpy(&last, v{text}.ptr + len - 4u, 4);\n\
                 \x20   }} else if (len > 0u) {{\n\
                 \x20       first = (uint64_t)v{text}.ptr[0] | (uint64_t)v{text}.ptr[len >> 1] << 8 | (uint64_t)v{text}.ptr[len - 1u] << 16;\n\
                 \x20   }}\n\
                 \x20   return kr_hash_u64(last, kr_hash_u64(first, (uint64_t)len));\n\
                 }}\n",
                self.fn_sig_string(f)
            )
            .unwrap();
            return true;
        }
        if template == "std/json::taken" {
            // Without the line of assembler, clang makes pieces of 16 bytes out of it.
            let from = if self.is_given_by_address(&f.params[0].2) { format!("p{}", p(0)) } else { format!("&v{}", p(0)) };
            writeln!(
                self.out,
                "{} {{\n\
                 \x20   {ret_ct} out;\n\
                 \x20   uint64_t part[4];\n\
                 \x20   _Static_assert(sizeof(out) == sizeof(part), \"four parts\");\n\
                 \x20   memcpy(part, {from}, sizeof(part));\n\
                 \x20   __asm__(\"\" : \"+r\"(part[0]), \"+r\"(part[1]), \"+r\"(part[2]), \"+r\"(part[3]));\n\
                 \x20   memcpy(&out, part, sizeof(part));\n\
                 \x20   return out;\n\
                 }}\n",
                self.fn_sig_string(f)
            )
            .unwrap();
            return true;
        }
        if template == "std/json::give_back" {
            let list = p(0);
            writeln!(
                self.out,
                "{} {{\n\
                 \x20   if (v{list}->len == 0 || v{list}->len >= v{list}->cap || v{list}->cap > 32u) return;\n\
                 \x20   v{list}->data = kr_xrealloc(v{list}->data, v{list}->cap * sizeof(*v{list}->data), v{list}->len * sizeof(*v{list}->data));\n\
                 \x20   v{list}->cap = v{list}->len;\n\
                 }}\n",
                self.fn_sig_string(f)
            )
            .unwrap();
            return true;
        }
        if template == "std/json::take_copy" {
            let body = format!("KrStr made = kr_str_from_view(kr_str_as_view(v{0})); v{0}->len = 0; return made;", p(0));
            writeln!(self.out, "{} {{ {body} }}\n", self.fn_sig_string(f)).unwrap();
            return true;
        }

        // Spawn helpers need a file-scope args struct and trampoline emitted right before the function.
        if matches!(
            template,
            "std/sync::spawn_only"
                | "std/sync::spawn1"
                | "std/sync::spawn2"
                | "std/sync::spawn3"
                | "std/sync::spawn_os_only"
                | "std/sync::spawn_os1"
                | "std/sync::spawn_os2"
                | "std/sync::spawn_os3"
        ) {
            let spawn_fn = if template.starts_with("std/sync::spawn_os") {
                "kr_spawn_os"
            } else {
                "kr_spawn"
            };
            let cname = c_fn_name(&f.name);
            let args_struct = format!("_KrSpawnArgs_{cname}");
            let tramp_fn = format!("_kr_spawn_tramp_{cname}");
            let fn_ct = self.c_type(&f.params[0].2);
            writeln!(self.out, "typedef struct {args_struct} {{").unwrap();
            writeln!(self.out, "    {fn_ct} fn;").unwrap();
            for (idx, (_, _, ty)) in f.params.iter().enumerate().skip(1) {
                writeln!(self.out, "    {} a{idx};", self.c_type(ty)).unwrap();
            }
            writeln!(self.out, "}} {args_struct};").unwrap();

            let given = |i: usize| self.given(&f.params[i].2, &format!("_a.a{i}"));
            let call_args: Vec<String> = (1..f.params.len()).map(given).collect();
            writeln!(
                self.out,
                "KR_UNUSED static void {tramp_fn}(void* _raw) {{\n\
                 \x20   {args_struct} _a;\n\
                 \x20   memcpy(&_a, _raw, sizeof(_a));\n\
                 {}\x20   {}\n\
                 }}",
                self.own_value(&f.params[0].2, "_a.fn"),
                self.call_of_value(&f.params[0].2, "_a.fn", &call_args, ""),
            )
            .unwrap();

            let part = |i: usize| if i == 0 { "a->fn".to_string() } else { format!("a->a{i}") };
            let owned: Vec<(String, &Type)> = f.params.iter().enumerate().map(|(i, (_, _, ty))| (part(i), ty)).collect();
            let unstarted = self.unstarted(&cname, &args_struct, &owned, false, spawn_fn == "kr_spawn_os");
            let init_vals: Vec<String> = (0..f.params.len()).map(|i| format!("v{}", p(i))).collect();
            writeln!(
                self.out,
                "{}{} {{\n\
                 \x20   {args_struct} a = {{ {} }};\n\
                 {}\x20   {spawn_fn}({tramp_fn}, &a, sizeof(a));\n\
                 {}}}\n",
                unstarted.closes,
                self.fn_sig_string(f),
                init_vals.join(", "),
                unstarted.before,
                unstarted.after
            )
            .unwrap();
            return true;
        }

        // The result goes into a block that the task and whoever waits for it share.
        if matches!(template, "std/sync::spawn" | "std/sync::spawn_os") {
            let elem_ty = self.sync_owner_elem_type(f, true).expect("the result of a task");
            let (cname, m) = (c_fn_name(&f.name), self.mangle(&elem_ty));
            let (kr_spawn, and_join) =
                if template == "std/sync::spawn" { ("kr_spawn_join", ", &a.join->join.state") } else { ("kr_spawn_os", "") };
            let fn_ct = self.c_type(&f.params[0].2);
            let result = if elem_ty == Type::Void { "" } else { "a.join->result = " };
            let call = self.call_of_value(&f.params[0].2, "a.fn", &[], result);
            let run = match self.own_value(&f.params[0].2, "a.fn") {
                // The closure is gone before anybody can have the result.
                own if !own.is_empty() => format!("{{\n{own}    {call}\n    }}"),
                _ => call,
            };
            let drop_result = self.emit_drop_call(&elem_ty, "&a.join->result").map(|d| format!("        {d};\n"));
            let owned = [("a->fn".to_string(), &f.params[0].2)];
            let unstarted =
                self.unstarted(&cname, &format!("_KrSpawnArgs_{cname}"), &owned, true, template == "std/sync::spawn_os");
            writeln!(
                self.out,
                "typedef struct _KrSpawnArgs_{cname} {{ KrTaskOf_{m}* join; {fn_ct} fn; }} _KrSpawnArgs_{cname};
KR_UNUSED static void _kr_spawn_tramp_{cname}(void* _raw) {{
    _KrSpawnArgs_{cname} a;
    memcpy(&a, _raw, sizeof(a));
    __attribute__((cleanup(kr_join_crash))) KrJoinTask here = {{ &a.join->join, sizeof(*a.join) }};
    {run}
    here.join = NULL;
    if (kr_join_end(&a.join->join, KR_JOIN_DONE)) {{
{}        kr_free(a.join, sizeof(*a.join));
    }}
}}
{}{} {{
    _KrSpawnArgs_{cname} a = {{ (KrTaskOf_{m}*)kr_join_new(sizeof(KrTaskOf_{m})), v{} }};
{}    {kr_spawn}(_kr_spawn_tramp_{cname}, &a, sizeof(a){and_join});
{}    return ({ret_ct}){{ .f_raw = (size_t)(uintptr_t)a.join }};
}}\n",
                drop_result.unwrap_or_default(),
                unstarted.closes,
                self.fn_sig_string(f),
                p(0),
                unstarted.before,
                unstarted.after,
            )
            .unwrap();
            return true;
        }

        if matches!(
            template,
            "std/net::TcpStream.park"
                | "std/net::TcpStream.park_with"
                | "std/net::park_to_try"
                | "std/net::TcpStream.park_writing_with"
                | "std/net::UnixStream.park"
                | "std/net::UnixStream.park_with"
                | "std/tls::TlsStream.park"
                | "std/tls::TlsStream.park_with"
                | "std/tls::TlsStream.park_writing_with"
        ) {
            let way = match template {
                "std/net::park_to_try" => "_to_try",
                _ if template.ends_with(".park_writing_with") => "_to_write",
                _ => "",
            };
            self.emit_park(f, template.starts_with("std/tls::"), way);
            return true;
        }

        // The function gets its value, and leaves its result, in a struct.
        if template == "std/sync::catch_panic_only" || template == "std/sync::catch_panic" {
            let fields = [("fn", p(0)), ("value", p(1))].map(|(name, id)| (name.to_string(), id));
            let (ty, function) = (&f.params[0].2, format!("v{}", p(0)));
            let value = self.given(&f.params[1].2, "_c->value");
            let call = |to: &str| self.call_of_value(ty, "_c->fn", std::slice::from_ref(&value), to);
            let calls = (call(""), call("_c->result = "));
            self.emit_catch(f, &fields, &self.own_value(ty, &function), calls);
            return true;
        }

        let body: String = match template {
            // ---- std/os ----
            "std/os::args" => "\
    KrStrs _s;
    int _err = kr_os_args(&_s);
    if (_err != 0) kr_fatal(\"program arguments are not valid UTF-8\");
    return (KrList_str){ _s.data, _s.len, _s.cap };"
                .to_string(),
            "std/os::env" => format!(
                "\
    {ret_ct} _res;
    bool _found = false;
    KrStr _val = {{ NULL, 0, 0 }};
    int _err = kr_env_get(v{}, &_found, &_val);
    if (_err != 0 || !_found) {{
        kr_str_drop(&_val);
        {}
        return _res;
    }}
    {}
    return _res;",
                p(0),
                self.put_none(&ret_ty, "_res"),
                self.put_some(&ret_ty, "_res", "_val")
            ),
            "std/os::env_all" => format!(
                "\
    {ret_ct} _res;
    KrStrs _names;
    KrStrs _values;
    int _err = kr_os_env_all(&_names, &_values);
    if (_err != 0) {{
        _res.is_ok = false;
        _res.u.err = kr_err_text(_err);
        return _res;
    }}
    size_t _len = _names.len;
    _res.is_ok = true;
    _res.u.ok.data = NULL;
    _res.u.ok.len = _len;
    _res.u.ok.cap = _len;
    if (_len > 0) {{
        _res.u.ok.data = kr_xmalloc(_len * sizeof(*_res.u.ok.data));
        for (size_t _i = 0; _i < _len; _i++) {{
            _res.u.ok.data[_i].f_name = _names.data[_i];
            _res.u.ok.data[_i].f_value = _values.data[_i];
        }}
        /* The list has the texts now. */
        kr_free(_names.data, _names.cap * sizeof(KrStr));
        kr_free(_values.data, _values.cap * sizeof(KrStr));
    }}
    return _res;"
            ),
            "std/os::cwd" => fallible_text(&ret_ct, "kr_os_cwd(&_out)"),
            "std/os::chdir" => fallible_unit(&ret_ct, &format!("kr_os_chdir(v{})", p(0))),
            "std/os::pid" => "    return kr_os_pid();".to_string(),
            "std/os::cpu_count" => "    return kr_os_cpu_count();".to_string(),
            "std/os::hostname" => fallible_text(&ret_ct, "kr_os_hostname(&_out)"),
            "std/os::read_stdin" => {
                fallible_text(&ret_ct, "kr_os_read_stdin_text((size_t)16u << 20, &_out)")
            }
            "std/os::read_stdin_max" => {
                fallible_text(&ret_ct, &format!("kr_os_read_stdin_text(v{}, &_out)", p(0)))
            }
            "std/os::read_stdin_bytes" => {
                fallible_bytes(&ret_ct, "kr_os_read_stdin((size_t)16u << 20, &_out)")
            }
            "std/os::read_stdin_bytes_max" => {
                fallible_bytes(&ret_ct, &format!("kr_os_read_stdin(v{}, &_out)", p(0)))
            }
            "std/os::read_line" => format!(
                "\
    {ret_ct} _res;
    bool _got = false;
    KrStr _line = {{ NULL, 0, 0 }};
    int _err = kr_os_read_line((size_t)16u << 20, &_got, &_line);
    if (_err != 0) {{
        kr_str_drop(&_line);
        _res.is_ok = false;
        _res.u.err = kr_err_text(_err);
        return _res;
    }}
    _res.is_ok = true;
    if (_got) {{ {} }} else {{ {} }}
    return _res;",
                self.put_some(&Type::Optional(Box::new(Type::Str)), "_res.u.ok", "_line"),
                self.put_none(&Type::Optional(Box::new(Type::Str)), "_res.u.ok")
            ),
            "std/os::read_line_max" => format!(
                "\
    {ret_ct} _res;
    bool _got = false;
    KrStr _line = {{ NULL, 0, 0 }};
    int _err = kr_os_read_line(v{}, &_got, &_line);
    if (_err != 0) {{
        kr_str_drop(&_line);
        _res.is_ok = false;
        _res.u.err = kr_err_text(_err);
        return _res;
    }}
    _res.is_ok = true;
    if (_got) {{ {} }} else {{ {} }}
    return _res;",
                p(0),
                self.put_some(&Type::Optional(Box::new(Type::Str)), "_res.u.ok", "_line"),
                self.put_none(&Type::Optional(Box::new(Type::Str)), "_res.u.ok")
            ),
            "std/os::eprint" => format!(
                "    kr_print_error(v{});",
                p(0)
            ),
            "std/os::flush" => "    kr_writers_here();\n    fflush(stdout);".to_string(),
            "std/os::random_bytes" => format!(
                "\
    KrStr _out = kr_sys_random_bytes(v{});
    return (KrList_u8){{ _out.ptr, _out.len, _out.cap }};",
                p(0)
            ),
            "std/os::exit" if self.uses_writers() => {
                format!("    int _code = v{0} < 0 || v{0} > 255 ? 255 : (int)v{0};\n    kr_os_exit(kr_writers_end(_code));", p(0))
            }
            "std/os::exit" => format!("    kr_os_exit(v{});", p(0)),
            "std/os::output" | "std/os::errors" => {
                let fd = if template.ends_with("output") { "STDOUT_FILENO" } else { "STDERR_FILENO" };
                format!("    return ({ret_ct}){{ .f_raw = (size_t)(uintptr_t)kr_writer_open({fd}) }};")
            }
            "std/os::Writer.write_str" => {
                format!("    kr_writer_add((KrWriter*)(uintptr_t)v{}->f_raw, v{});", p(0), p(1))
            }
            "std/os::Writer.write_all" => format!(
                "    kr_writer_add((KrWriter*)(uintptr_t)v{0}->f_raw, (KrStrView){{ v{1}.data, v{1}.len }});",
                p(0),
                p(1)
            ),
            "std/os::Writer.flush" => {
                fallible_unit(&ret_ct, &format!("kr_writer_flush((KrWriter*)(uintptr_t)v{}->f_raw)", p(0)))
            }
            "std/os::Writer.close" => format!("    kr_writer_close((KrWriter*)(uintptr_t)v{}.f_raw);", p(0)),

            // ---- std/c ----
            "std/c::read_text" => format!(
                "\
    KrStrView _text = {{ v{p}, strlen((const char*)v{p}) }};
    {ret_ct} _res;
    if (kr_utf8_valid(_text)) {{ {some} }} else {{ {none} }}
    return _res;",
                p = p(0),
                some = self.put_some(&ret_ty, "_res", "kr_str_from_view(_text)"),
                none = self.put_none(&ret_ty, "_res")
            ),
            "std/c::read_bytes" => format!(
                "\
    KrStr _out = kr_str_from_view((KrStrView){{ v{}, v{} }});
    return (KrList_u8){{ _out.ptr, _out.len, _out.cap }};",
                p(0),
                p(1)
            ),

            // C can have any number in a `bool`.
            "std/c::read" if ret_ty == Type::Bool => format!("    return *(const uint8_t*)v{} != 0;", p(0)),
            // With a `const T*`, clang would expect a place where a `T` can be. In a packed struct it can be anywhere.
            "std/c::read" => format!(
                "\
    const void* _from = v{};
    {ret_ct} _value;
    memcpy(&_value, _from, sizeof(_value));
    return _value;",
                p(0)
            ),
            RANDOM_STEP => "    return kr_random_step();".to_string(),
            // Nothing for the processor to do, but clang has to expect any other number after it.
            name if HIDDEN.contains(&name) => {
                format!("    __asm__(\"\" : \"+r\"(v{0}));\n    return v{0};", p(0))
            }
            // `below(.., i + 1)` is the upper half of some number of 64 bits times `i + 1`, so it is always below `i + 1`, and
            // never above the last item. clang can't know that. As a promise to clang, lists of 4 to 6 items took 30 %
            // longer than with a check. Without `-O`, `swap` checks it, with a message.
            RANDOM_INSIDE => format!(
                "#if defined(__OPTIMIZE__)
    if (KR_UNLIKELY(v{place} >= v{len})) __builtin_trap();
#else
    (void)v{len};
#endif
    return v{place};",
                place = p(0),
                len = p(1)
            ),

            CHACHA20_FIRST => format!("    kr_chacha20_first(v{}->data, v{}->data, v{});", p(0), p(1), p(2)),
            CHACHA20_MANY => format!(
                "    kr_chacha20_xor(v{}->data, v{}, v{buf}->data, v{buf}->len, v{}, v{});",
                p(0),
                p(1),
                p(3),
                p(4),
                buf = p(2)
            ),
            POLY1305_MANY => format!(
                "    return kr_poly1305_many(v{poly}->f_h.data, v{poly}->f_r.data, v{text}.data, v{text}.len, v{}, v{});",
                p(2),
                p(3),
                poly = p(0),
                text = p(1)
            ),
            PBKDF2_ROUNDS => format!(
                "    kr_pbkdf2_sha256(v{key}->f_inner.f_state.data, v{key}->f_outer.f_state.data, v{}->data, v{}->data, v{});",
                p(1),
                p(2),
                p(3),
                key = p(0)
            ),
            SHA512_FAST => format!(
                "    return kr_sha512_blocks(v{}->data, v{}->data, v{text}.data, v{text}.len, v{}, v{});",
                p(0),
                p(1),
                p(3),
                p(4),
                text = p(2)
            ),
            ARGON2_BLOCKS => format!(
                "    kr_argon2_mix_blocks(v{mem}->data[0].data, v{mem}->len, v{}, v{}, v{}, v{});",
                p(1),
                p(2),
                p(3),
                p(4),
                mem = p(0)
            ),

            "std/uuid::random_bits" => "    kr_u128 bits;
    kr_random_bytes((uint8_t*)&bits, sizeof(bits));
    return bits;"
                .to_string(),
            "std/uuid::next_time" => "    return kr_time_never_twice();".to_string(),

            // ---- std/clock ----
            "std/clock::now_ms" => "    return kr_time_now_ms();".to_string(),
            "std/clock::monotonic_ns" => "    return kr_time_timer_ns();".to_string(),
            "std/clock::sleep_ms" => format!("    kr_time_sleep_ms(v{});", p(0)),
            "std/clock::iso_text" => format!("    return kr_time_iso_text(v{});", p(0)),
            "std/clock::http_date" => format!("    return kr_time_http_text(v{});", p(0)),
            "std/clock::this_year" => "    return kr_time_to_date(kr_time_now_ms()).year;".to_string(),
            "std/clock::from_date" => format!(
                "\
    if (v{0} < 0 || v{0} > 9999 || v{1} < 1 || v{1} > 12 || v{2} < 1 || v{2} > 31) return {none};
    if (v{3} < 0 || v{3} > 23 || v{4} < 0 || v{4} > 59 || v{5} < 0 || v{5} > 59) return {none};
    const KrDate _date = {{ v{0}, (int)v{1}, (int)v{2}, (int)v{3}, (int)v{4}, (int)v{5}, 0, 0 }};
    int64_t _ms = 0;
    const bool _is_date = kr_time_from_date(&_date, &_ms);
    return {date};",
                p(0),
                p(1),
                p(2),
                p(3),
                p(4),
                p(5),
                none = self.number_or_none(&f.return_type, "false", "0"),
                date = self.number_or_none(&f.return_type, "_is_date", "_ms")
            ),

            // ---- std/math ----
            "std/math::sin" => format!("    return sin(v{});", p(0)),
            "std/math::cos" => format!("    return cos(v{});", p(0)),
            "std/math::tan" => format!("    return tan(v{});", p(0)),
            "std/math::asin" => format!("    return asin(v{});", p(0)),
            "std/math::acos" => format!("    return acos(v{});", p(0)),
            "std/math::atan" => format!("    return atan(v{});", p(0)),
            "std/math::atan2" => format!("    return atan2(v{}, v{});", p(0), p(1)),
            "std/math::sinh" => format!("    return sinh(v{});", p(0)),
            "std/math::cosh" => format!("    return cosh(v{});", p(0)),
            "std/math::tanh" => format!("    return tanh(v{});", p(0)),
            "std/math::exp" => format!("    return exp(v{});", p(0)),
            "std/math::exp2" => format!("    return exp2(v{});", p(0)),
            "std/math::ln" => format!("    return log(v{});", p(0)),
            "std/math::log2" => format!("    return log2(v{});", p(0)),
            "std/math::log10" => format!("    return log10(v{});", p(0)),
            "std/math::pow" => format!("    return pow(v{}, v{});", p(0), p(1)),
            "std/math::cbrt" => format!("    return cbrt(v{});", p(0)),
            "std/math::hypot" => format!("    return hypot(v{}, v{});", p(0), p(1)),
            "std/math::trunc" => format!("    return trunc(v{});", p(0)),
            "std/math::fmod" => format!("    return fmod(v{}, v{});", p(0), p(1)),
            "std/math::sin_f32" => format!("    return sinf(v{});", p(0)),
            "std/math::cos_f32" => format!("    return cosf(v{});", p(0)),
            "std/math::tan_f32" => format!("    return tanf(v{});", p(0)),
            "std/math::atan2_f32" => format!("    return atan2f(v{}, v{});", p(0), p(1)),
            "std/math::pow_f32" => format!("    return powf(v{}, v{});", p(0), p(1)),
            "std/math::exp_f32" => format!("    return expf(v{});", p(0)),
            "std/math::ln_f32" => format!("    return logf(v{});", p(0)),
            "std/math::hypot_f32" => format!("    return hypotf(v{}, v{});", p(0), p(1)),

            // ---- std/fs ----
            "std/fs::read_file" => format!(
                "\
    {ret_ct} _res;
    KrStr _out = {{ NULL, 0, 0 }};
    int _err = kr_fs_read_text(v{}, SIZE_MAX, &_out);
    if (_err != 0) {{
        kr_str_drop(&_out);
        _res.is_ok = false;
        _res.u.err = kr_err_text(_err);
        return _res;
    }}
    _res.is_ok = true;
    _res.u.ok = _out;
    return _res;",
                p(0)
            ),
            "std/fs::read_bytes" => format!(
                "\
    {ret_ct} _res;
    KrStr _out = {{ NULL, 0, 0 }};
    int _err = kr_fs_read(v{}, SIZE_MAX, &_out);
    if (_err != 0) {{
        kr_str_drop(&_out);
        _res.is_ok = false;
        _res.u.err = kr_err_text(_err);
        return _res;
    }}
    _res.is_ok = true;
    _res.u.ok = (KrList_u8){{ _out.ptr, _out.len, _out.cap }};
    return _res;",
                p(0)
            ),
            "std/fs::open" => fallible_file(&ret_ct, &format!("kr_fs_open_read(v{}, &_fd)", p(0))),
            "std/fs::File.read" => {
                let call = format!("kr_fs_read_next((int)v{}->f_fd, &_tmp, v{}, &_got)", p(0), p(2));
                read_piece(&ret_ct, p(0), p(1), "size_t", &call)
            }
            "std/fs::create" => fallible_file(&ret_ct, &format!("kr_fs_create(v{}, &_fd, &_can_signal)", p(0))),
            "std/fs::open_append" => fallible_file(&ret_ct, &format!("kr_fs_open_append(v{}, &_fd, &_can_signal)", p(0))),
            "std/fs::File.write_all" => {
                let data = format!("(KrStrView){{ v{0}.data, v{0}.len }}", p(1));
                fallible_unit(&ret_ct, &format!("kr_fs_write_more((int)v{0}->f_fd, v{0}->f_can_signal, {data})", p(0)))
            }
            "std/fs::File.write_str" => {
                fallible_unit(&ret_ct, &format!("kr_fs_write_more((int)v{0}->f_fd, v{0}->f_can_signal, v{1})", p(0), p(1)))
            }
            "std/fs::File.truncate" => {
                fallible_unit(&ret_ct, &format!("kr_fs_resize((int)v{}->f_fd, v{})", p(0), p(1)))
            }
            "std/fs::File.sync" => fallible_unit(&ret_ct, &format!("kr_fs_sync((int)v{}->f_fd)", p(0))),
            "std/fs::File.close" => format!("    int _fd = (int)v{}.f_fd;\n    kr_sys_close(&_fd);", p(0)),
            "std/fs::write_file" => format!(
                "\
    {ret_ct} _res;
    int _err = kr_fs_write(v{}, v{});
    if (_err != 0) {{
        _res.is_ok = false;
        _res.err = kr_err_text(_err);
        return _res;
    }}
    _res.is_ok = true;
    _res.err = (KrStr){{ NULL, 0, 0 }};
    return _res;",
                p(0),
                p(1)
            ),
            "std/fs::write_bytes" => format!(
                "\
    {ret_ct} _res;
    KrStrView _data = {{ v{1}.data, v{1}.len }};
    int _err = kr_fs_write(v{0}, _data);
    if (_err != 0) {{
        _res.is_ok = false;
        _res.err = kr_err_text(_err);
        return _res;
    }}
    _res.is_ok = true;
    _res.err = (KrStr){{ NULL, 0, 0 }};
    return _res;",
                p(0),
                p(1)
            ),
            "std/fs::append_file" => format!(
                "\
    {ret_ct} _res;
    int _err = kr_fs_append(v{}, v{});
    if (_err != 0) {{
        _res.is_ok = false;
        _res.err = kr_err_text(_err);
        return _res;
    }}
    _res.is_ok = true;
    _res.err = (KrStr){{ NULL, 0, 0 }};
    return _res;",
                p(0),
                p(1)
            ),
            "std/fs::append_bytes" => format!(
                "\
    {ret_ct} _res;
    KrStrView _data = {{ v{1}.data, v{1}.len }};
    int _err = kr_fs_append(v{0}, _data);
    if (_err != 0) {{
        _res.is_ok = false;
        _res.err = kr_err_text(_err);
        return _res;
    }}
    _res.is_ok = true;
    _res.err = (KrStr){{ NULL, 0, 0 }};
    return _res;",
                p(0),
                p(1)
            ),
            "std/fs::copy_file" => {
                fallible_unit(&ret_ct, &format!("kr_fs_copy_file(v{}, v{})", p(0), p(1)))
            }
            "std/fs::metadata" | "std/fs::symlink_metadata" => format!(
                "\
    {ret_ct} _res;
    KrFsInfo _info;
    int _err = kr_fs_info(v{}, {}, &_info);
    if (_err != 0) {{
        _res.is_ok = false;
        _res.u.err = kr_err_text(_err);
        return _res;
    }}
    /* `FileKind` has the same order as `KrFsKind`. */
    _Static_assert(KR_FS_FILE == 0 && KR_FS_FOLDER == 1 && KR_FS_LINK == 2 && KR_FS_OTHER == 3, \"FileKind\");
    _res.is_ok = true;
    _res.u.ok.f_kind.tag = (uint8_t)_info.kind;
    _res.u.ok.f_size = (int64_t)_info.size;
    _res.u.ok.f_modified_ms = _info.modified_ms;
    _res.u.ok.f_mode = _info.mode;
    _res.u.ok.f_is_symlink = _info.is_symlink;
    return _res;",
                p(0),
                f.name == "std/fs::metadata"
            ),
            "std/fs::chmod" => fallible_unit(&ret_ct, &format!("kr_fs_chmod(v{}, v{})", p(0), p(1))),
            "std/fs::make_private" => fallible_unit(&ret_ct, &format!("kr_fs_make_private(v{})", p(0))),
            "std/fs::mkdir" => fallible_unit(&ret_ct, &format!("kr_fs_make_folder(v{})", p(0))),
            "std/fs::symlink" => {
                fallible_unit(&ret_ct, &format!("kr_fs_symlink(v{}, v{})", p(0), p(1)))
            }
            "std/fs::read_link" => {
                fallible_text(&ret_ct, &format!("kr_fs_read_link(v{}, &_out)", p(0)))
            }
            "std/fs::remove_all" => fallible_unit(&ret_ct, &format!("kr_fs_remove_all(v{})", p(0))),
            "std/fs::exists" => format!(
                "\
    KrFsInfo _info;
    return kr_fs_info(v{}, true, &_info) == 0;",
                p(0)
            ),
            "std/fs::is_file" => format!(
                "\
    KrFsInfo _info;
    return kr_fs_info(v{}, true, &_info) == 0 && _info.kind == KR_FS_FILE;",
                p(0)
            ),
            "std/fs::is_dir" => format!(
                "\
    KrFsInfo _info;
    return kr_fs_info(v{}, true, &_info) == 0 && _info.kind == KR_FS_FOLDER;",
                p(0)
            ),
            "std/fs::list_dir" => format!(
                "\
    {ret_ct} _res;
    KrStrs _s;
    int _err = kr_fs_list(v{}, &_s);
    if (_err != 0) {{
        kr_strs_drop(&_s);
        _res.is_ok = false;
        _res.u.err = kr_err_text(_err);
        return _res;
    }}
    _res.is_ok = true;
    _res.u.ok = (KrList_str){{ _s.data, _s.len, _s.cap }};
    return _res;",
                p(0)
            ),
            "std/fs::mkdir_all" => format!(
                "\
    {ret_ct} _res;
    int _err = kr_fs_make_folders(v{});
    if (_err != 0) {{
        _res.is_ok = false;
        _res.err = kr_err_text(_err);
        return _res;
    }}
    _res.is_ok = true;
    _res.err = (KrStr){{ NULL, 0, 0 }};
    return _res;",
                p(0)
            ),
            "std/fs::make_temp_dir" => format!(
                "\
    {ret_ct} _res;
    KrStr _out = {{ NULL, 0, 0 }};
    int _err = kr_fs_make_temp_folder(&_out);
    if (_err != 0) {{
        kr_str_drop(&_out);
        _res.is_ok = false;
        _res.u.err = kr_err_text(_err);
        return _res;
    }}
    _res.is_ok = true;
    _res.u.ok = _out;
    return _res;"
            ),
            "std/fs::real_path" => format!(
                "\
    {ret_ct} _res;
    KrStr _out = {{ NULL, 0, 0 }};
    int _err = kr_fs_real_path(v{}, &_out);
    if (_err != 0) {{
        kr_str_drop(&_out);
        _res.is_ok = false;
        _res.u.err = kr_err_text(_err);
        return _res;
    }}
    _res.is_ok = true;
    _res.u.ok = _out;
    return _res;",
                p(0)
            ),
            "std/fs::remove" => format!(
                "\
    {ret_ct} _res;
    int _err = kr_fs_remove(v{});
    if (_err != 0) {{
        _res.is_ok = false;
        _res.err = kr_err_text(_err);
        return _res;
    }}
    _res.is_ok = true;
    _res.err = (KrStr){{ NULL, 0, 0 }};
    return _res;",
                p(0)
            ),
            "std/fs::rename" => format!(
                "\
    {ret_ct} _res;
    int _err = kr_fs_rename(v{}, v{});
    if (_err != 0) {{
        _res.is_ok = false;
        _res.err = kr_err_text(_err);
        return _res;
    }}
    _res.is_ok = true;
    _res.err = (KrStr){{ NULL, 0, 0 }};
    return _res;",
                p(0),
                p(1)
            ),

            // ---- std/exec ----
            "std/exec::run" | "std/exec::run_with_input" => {
                let with_input = f.name == "std/exec::run_with_input";
                let (input_expr, dir_expr, timeout_id) = if with_input {
                    (format!("v{}", p(2)), format!("v{}", p(3)), p(4))
                } else {
                    (
                        "(KrStrView){ NULL, 0 }".to_string(),
                        "(KrStrView){ NULL, 0 }".to_string(),
                        p(2),
                    )
                };
                format!(
                    "\
    {ret_ct} _res;
    size_t _argc = 1u + v{1}.len;
    if (_argc > SIZE_MAX / sizeof(KrStrView)) kr_fatal(\"out of memory\");
    KrStrView* _argv = (KrStrView*)kr_xmalloc(_argc * sizeof(KrStrView));
    _argv[0] = v{0};
    for (size_t _i = 0; _i < v{1}.len; _i++) {{
        _argv[1u + _i] = kr_str_as_view(&v{1}.data[_i]);
    }}
    KrExec _job;
    _job.args = _argv;
    _job.arg_count = _argc;
    _job.dir = {dir_expr};
    _job.input = {input_expr};
    _job.env = NULL;
    _job.env_count = 0;
    _job.keep_env = true;
    _job.timeout_ms = v{timeout_id};
    _job.max_output = (size_t)16u << 20;
    KrExecDone _done;
    int _err = kr_exec(&_job, &_done);
    kr_free(_argv, _argc * sizeof(KrStrView));
    if (_err != 0) {{
        kr_exec_done_drop(&_done);
        _res.is_ok = false;
        _res.u.err = kr_err_text(_err);
        return _res;
    }}
    if (!kr_utf8_valid(kr_str_as_view(&_done.out)) || !kr_utf8_valid(kr_str_as_view(&_done.err))) {{
        kr_exec_done_drop(&_done);
        _res.is_ok = false;
        _res.u.err = kr_err_text(KR_ERR_NOT_TEXT);
        return _res;
    }}
    _res.is_ok = true;
    _res.u.ok.f_code = (int64_t)_done.code;
    _res.u.ok.f_stdout = _done.out;
    _res.u.ok.f_stderr = _done.err;
    _res.u.ok.f_timed_out = _done.timed_out;
    _res.u.ok.f_cut = _done.too_much_output;
    return _res;",
                    p(0),
                    p(1)
                )
            }

            // ---- std/net ----
            "std/net::TcpListener.bind" => format!(
                "\
    {ret_ct} _res;
    int _fd = -1;
    int _err = kr_net_listen(v{}, v{}, &_fd);
    if (_err != 0) {{
        _res.is_ok = false;
        _res.u.err = kr_err_text(_err);
        return _res;
    }}
    _res.is_ok = true;
    _res.u.ok.f_fd = (int64_t)_fd;
    return _res;",
                p(0),
                p(1)
            ),
            "std/net::TcpListener.port" | "std/net::UdpSocket.port" => format!(
                "\
    if (v{0}->f_fd < 0) return 0u;
    KrNetAddress _addr;
    if (kr_net_own_address((int)v{0}->f_fd, &_addr) != 0) return 0u;
    return _addr.port;",
                p(0)
            ),
            "std/net::TcpListener.accept" => format!(
                "\
    {ret_ct} _res;
    if (v{0}->f_fd < 0) {{
        _res.is_ok = false;
        _res.u.err = kr_err_text(EBADF);
        return _res;
    }}
    int _fd = -1;
    KrNetAddress _from;
    int _err = kr_net_accept((int)v{0}->f_fd, v{1}, &_fd, &_from);
    if (_err != 0) {{
        _res.is_ok = false;
        _res.u.err = kr_err_text(_err);
        return _res;
    }}
    _res.is_ok = true;
    _res.u.ok.f_fd = (int64_t)_fd;
    _res.u.ok.f_peer_ip = kr_net_ip_text(_from);
    _res.u.ok.f_peer_port = _from.port;
    return _res;",
                p(0),
                p(1)
            ),
            "std/net::TcpListener.close_now"
            | "std/net::UnixListener.close_now"
            | "std/net::UdpSocket.close_now" => format!(
                "\
    if (v{0}->f_fd >= 0) {{
        int _fd = (int)v{0}->f_fd;
        kr_net_finish(&_fd, 0);
        v{0}->f_fd = -1;
    }}",
                p(0)
            ),
            "std/net::TcpListener.close"
            | "std/net::UnixListener.close"
            | "std/net::UnixStream.close"
            | "std/net::UdpSocket.close" => format!(
                "\
    if (v{0}.f_fd >= 0) {{
        int _fd = (int)v{0}.f_fd;
        kr_net_finish(&_fd, 0);
    }}",
                p(0)
            ),
            "std/net::TcpStream.connect" => format!(
                "\
    {ret_ct} _res;
    int _fd = -1;
    int _err = kr_net_connect(v{0}, v{1}, v{2}, &_fd);
    if (_err != 0) {{
        _res.is_ok = false;
        _res.u.err = kr_err_text(_err);
        return _res;
    }}
    KrNetAddress _peer;
    memset(&_peer, 0, sizeof(_peer));
    struct sockaddr_storage _ss;
    socklen_t _slen = sizeof(_ss);
    memset(&_ss, 0, sizeof(_ss));
    if (getpeername(_fd, (struct sockaddr*)&_ss, &_slen) == 0) {{
        _peer = kr_net_address(&_ss);
    }}
    _res.is_ok = true;
    _res.u.ok.f_fd = (int64_t)_fd;
    _res.u.ok.f_peer_ip = kr_net_ip_text(_peer);
    _res.u.ok.f_peer_port = _peer.port;
    return _res;",
                p(0),
                p(1),
                p(2)
            ),
            "std/net::TcpStream.wait" | "std/net::UnixStream.wait" | "std/net::UdpSocket.wait" => format!(
                "\
    {ret_ct} _res;
    if (v{0}->f_fd < 0) {{
        _res.is_ok = false;
        _res.err = kr_err_text(EBADF);
        return _res;
    }}
    int _err = kr_net_wait((int)v{0}->f_fd, v{1});
    if (_err != 0) {{
        _res.is_ok = false;
        _res.err = kr_err_text(_err);
        return _res;
    }}
    _res.is_ok = true;
    _res.err = (KrStr){{ NULL, 0, 0 }};
    return _res;",
                p(0),
                p(1)
            ),
            "std/net::TcpStream.read" | "std/net::UnixStream.read" => {
                let call = format!("kr_net_read((int)v{}->f_fd, &_tmp, v{}, v{}, &_got)", p(0), p(2), p(3));
                read_piece(&ret_ct, p(0), p(1), "size_t", &call)
            }
            "std/net::read_now" => {
                let call = format!("kr_net_read_now((int)v{}->f_fd, &_tmp, v{}, &_got)", p(0), p(2));
                read_piece(&ret_ct, p(0), p(1), "int64_t", &call)
            }
            "std/net::TcpStream.write_all" | "std/net::UnixStream.write_all" => format!(
                "\
    {ret_ct} _res;
    if (v{0}->f_fd < 0) {{
        _res.is_ok = false;
        _res.err = kr_err_text(EBADF);
        return _res;
    }}
    KrStrView _data = {{ v{1}.data, v{1}.len }};
    int _err = kr_net_write((int)v{0}->f_fd, _data, v{2});
    if (_err != 0) {{
        _res.is_ok = false;
        _res.err = kr_err_text(_err);
        return _res;
    }}
    _res.is_ok = true;
    _res.err = (KrStr){{ NULL, 0, 0 }};
    return _res;",
                p(0),
                p(1),
                p(2)
            ),
            "std/net::TcpStream.write_str" | "std/net::UnixStream.write_str" => format!(
                "\
    {ret_ct} _res;
    if (v{0}->f_fd < 0) {{
        _res.is_ok = false;
        _res.err = kr_err_text(EBADF);
        return _res;
    }}
    int _err = kr_net_write((int)v{0}->f_fd, v{1}, v{2});
    if (_err != 0) {{
        _res.is_ok = false;
        _res.err = kr_err_text(_err);
        return _res;
    }}
    _res.is_ok = true;
    _res.err = (KrStr){{ NULL, 0, 0 }};
    return _res;",
                p(0),
                p(1),
                p(2)
            ),
            "std/net::TcpStream.write_some" => {
                let call = format!("kr_net_write_some((int)v{}->f_fd, {}, &_sent)", p(0), two_texts(p(1), p(2)));
                sent_or_error(&ret_ct, &format!("v{}->f_fd < 0 ? EBADF : {call}", p(0)))
            }
            "std/net::TcpStream.write_parts" => {
                let call = format!("kr_net_write_parts((int)v{}->f_fd, {}, v{}, v{})", p(0), two_texts(p(1), p(2)), p(3), p(4));
                fallible_unit(&ret_ct, &format!("v{}->f_fd < 0 ? EBADF : {call}", p(0)))
            }
            "std/net::TcpStream.shutdown_write" | "std/net::UnixStream.shutdown_write" => format!(
                "\
    {ret_ct} _res;
    if (v{0}->f_fd < 0) {{
        _res.is_ok = false;
        _res.err = kr_err_text(EBADF);
        return _res;
    }}
    int _err = kr_net_end_writing((int)v{0}->f_fd);
    if (_err != 0) {{
        _res.is_ok = false;
        _res.err = kr_err_text(_err);
        return _res;
    }}
    _res.is_ok = true;
    _res.err = (KrStr){{ NULL, 0, 0 }};
    return _res;",
                p(0)
            ),
            "std/net::readers_of" => format!("    return kr_net_readers((int)v{}->f_fd);", p(0)),
            "std/net::number_of" => format!("    return kr_net_reads_no_more(kr_net_share((int)v{}->f_fd));", p(0)),
            "std/net::reads_no_more" => format!("    return kr_net_reads_no_more((int)v{}->f_fd);", p(0)),
            "std/net::reads_again" => format!("    kr_net_reads_again((int)v{});", p(0)),
            "std/net::TcpStream.share" => format!(
                "\
    {ret_ct} _out;
    _out.f_fd = kr_net_share((int)v{0}->f_fd);
    _out.f_peer_ip = kr_str_clone(v{0}->f_peer_ip);
    _out.f_peer_port = v{0}->f_peer_port;
    return _out;",
                p(0)
            ),
            "std/net::TcpStream.shutdown" => format!("    kr_net_end((int)v{}->f_fd);", p(0)),
            "std/net::TcpStream.close_now" | "std/net::UnixStream.close_now" => format!(
                "\
    if (v{0}->f_fd >= 0) {{
        int _fd = (int)v{0}->f_fd;
        kr_net_finish(&_fd, v{1});
        v{0}->f_fd = -1;
    }}",
                p(0),
                p(1)
            ),
            "std/net::TcpStream.close" => format!(
                "\
    if (v{0}.f_fd >= 0) {{
        int _fd = (int)v{0}.f_fd;
        kr_net_finish(&_fd, 0);
    }}
    kr_str_drop(&v{0}.f_peer_ip);",
                p(0)
            ),
            "std/net::UnixListener.bind" => fallible_fd(&ret_ct, &format!("kr_net_unix_listen(v{}, &_fd)", p(0))),
            "std/net::UnixListener.accept" => {
                let call = format!("kr_net_unix_accept((int)v{}->f_fd, v{}, &_fd)", p(0), p(1));
                fallible_fd(&ret_ct, &format!("v{}->f_fd < 0 ? EBADF : {call}", p(0)))
            }
            "std/net::UnixStream.connect" => {
                fallible_fd(&ret_ct, &format!("kr_net_unix_connect(v{}, v{}, &_fd)", p(0), p(1)))
            }
            "std/net::UdpSocket.bind" => {
                fallible_fd(&ret_ct, &format!("kr_net_udp_bind(v{}, v{}, &_fd)", p(0), p(1)))
            }
            "std/net::UdpSocket.send_to" | "std/net::UdpSocket.send_str_to" => {
                let data = if template.ends_with("send_to") {
                    format!("(KrStrView){{ v{0}.data, v{0}.len }}", p(1))
                } else {
                    format!("v{}", p(1))
                };
                let call = format!("kr_net_udp_send_to((int)v{0}->f_fd, {data}, v{1}, v{2}, v{3})", p(0), p(2), p(3), p(4));
                fallible_unit(&ret_ct, &format!("v{}->f_fd < 0 ? EBADF : {call}", p(0)))
            }
            "std/net::UdpSocket.reply" | "std/net::UdpSocket.reply_str" => {
                let data = if template.ends_with("reply") {
                    format!("(KrStrView){{ v{0}.data, v{0}.len }}", p(2))
                } else {
                    format!("v{}", p(2))
                };
                format!(
                    "\
    KrNetAddress _to;
    memset(&_to, 0, sizeof(_to));
    KrStr _ip;
    int _bad = kr_sys_name(kr_str_as_view(&v{1}->f_peer_ip), &_ip);
    if (_bad == 0) {{
        _to.v6 = inet_pton(AF_INET, (const char*)_ip.ptr, _to.ip) != 1;
        if (_to.v6 && inet_pton(AF_INET6, (const char*)_ip.ptr, _to.ip) != 1) _bad = KR_ERR_NO_ADDRESS;
        kr_str_drop(&_ip);
    }}
    _to.port = v{1}->f_peer_port;
    _to.scope = v{1}->f_scope;
    if (v{0}->f_fd < 0) _bad = EBADF;
{2}",
                    p(0),
                    p(1),
                    fallible_unit(
                        &ret_ct,
                        &format!("_bad != 0 ? _bad : kr_net_udp_send((int)v{}->f_fd, {data}, &_to, v{})", p(0), p(3))
                    )
                )
            }
            "std/net::UdpSocket.recv_from" | "std/net::UdpSocket.recv_from_or_stop" => format!(
                "\
    {ret_ct} _res;
    KrStr _data = {{ NULL, 0, 0 }};
    KrNetAddress _from;
    int _err = v{0}->f_fd < 0 ? EBADF : kr_net_udp_recv_from((int)v{0}->f_fd, v{1}, v{2}, {3}, &_data, &_from);
    if (_err != 0) {{
        _res.is_ok = false;
        _res.u.err = kr_err_text(_err);
        return _res;
    }}
    _res.is_ok = true;
    _res.u.ok.f_data = (KrList_u8){{ _data.ptr, _data.len, _data.cap }};
    _res.u.ok.f_peer_ip = kr_net_ip_text(_from);
    _res.u.ok.f_peer_port = _from.port;
    _res.u.ok.f_scope = _from.scope;
    return _res;",
                p(0),
                p(1),
                p(2),
                template.ends_with("or_stop")
            ),
            "std/net::stop_on_signals" => format!(
                "\
    {ret_ct} _res;
    int _err = kr_net_stop_on_signals();
    if (_err != 0) {{
        _res.is_ok = false;
        _res.err = kr_err_text(_err);
        return _res;
    }}
    _res.is_ok = true;
    _res.err = (KrStr){{ NULL, 0, 0 }};
    return _res;"
            ),
            "std/net::stop" => format!(
                "\
    {ret_ct} _res;
    int _err = kr_net_stop();
    if (_err != 0) {{
        _res.is_ok = false;
        _res.err = kr_err_text(_err);
        return _res;
    }}
    _res.is_ok = true;
    _res.err = (KrStr){{ NULL, 0, 0 }};
    return _res;"
            ),
            "std/net::stopping" => "    return kr_net_stopping();".to_string(),
            "std/net::stopping_ms" => {
                format!("    int64_t _ms = kr_net_stopping_ms();\n    return {};", self.number_or_none(&ret_ty, "_ms >= 0", "_ms"))
            }
            "std/net::unconfirmed_bytes" => format!("    return kr_net_unconfirmed((int)v{});", p(0)),

            // ---- std/tls ----
            name if is_tls => {
                let body = std_tls_body(&name["std/tls::".len()..], &ret_ct, &p);
                let Some(body) = body else {
                    return false;
                };
                // It has more errors than the other modules.
                body.replace("kr_err_text(", "kr_tls_err_text(")
            }

            // ---- std/compress ----
            name if name.starts_with("std/compress::") => {
                let body = std_compress_body(&name["std/compress::".len()..], &ret_ct, &p);
                let Some(body) = body else {
                    return false;
                };
                // It has more errors than the other modules.
                body.replace("kr_err_text(", "kr_pack_err_text(")
            }

            // ---- std/encoding and std/hash ----
            name if name.starts_with("std/encoding::") || name.starts_with("std/hash::") => {
                let bytes = "(KrList_u8){ _out.ptr, _out.len, _out.cap }";
                let bytes_or_none = match &ret_ty {
                    Type::Optional(_) => {
                        let (some, none) = (self.put_some(&ret_ty, "_res", bytes), self.put_none(&ret_ty, "_res"));
                        format!("    {ret_ct} _res;\n    if (_ok) {{ {some} }} else {{ {none} }}\n    return _res;")
                    }
                    _ => String::new(),
                };
                let Some(body) = std_bytes_body(name, &ret_ct, &bytes_or_none, &p) else {
                    return false;
                };
                body
            }

            // ---- std/sqlite ----
            "std/sqlite::Db.open" | "std/sqlite::Db.open_readonly" => {
                let open_fn = if f.name == "std/sqlite::Db.open" {
                    "kr_db_open"
                } else {
                    "kr_db_open_readonly"
                };
                format!(
                    "\
    {ret_ct} _res;
    KrDb _db = {{ NULL }};
    KrStr _why = {{ NULL, 0, 0 }};
    int _err = {open_fn}(v{0}, 5000, &_db, &_why);
    if (_err != 0) {{
        if (_why.len == 0) {{ kr_str_drop(&_why); _why = kr_db_err_text(_err); }}
        _res.is_ok = false;
        _res.u.err = _why;
        return _res;
    }}
    kr_str_drop(&_why);
    _res.is_ok = true;
    _res.u.ok.f_raw = (size_t)(uintptr_t)_db.open;
    return _res;",
                    p(0)
                )
            }
            "std/sqlite::Db.exec" => format!(
                "\
    {ret_ct} _res;
    KrDb _db = {{ (KrDbOpen*)(uintptr_t)v{0}->f_raw }};
    KrStr _why = {{ NULL, 0, 0 }};
    int _err = kr_db_exec(_db, v{1}, &_why);
    if (_err != 0) {{
        if (_why.len == 0) {{ kr_str_drop(&_why); _why = kr_db_err_text(_err); }}
        _res.is_ok = false;
        _res.err = _why;
        return _res;
    }}
    kr_str_drop(&_why);
    _res.is_ok = true;
    _res.err = (KrStr){{ NULL, 0, 0 }};
    return _res;",
                p(0),
                p(1)
            ),
            "std/sqlite::Db.prepare" => format!(
                "\
    {ret_ct} _res;
    KrDb _db = {{ (KrDbOpen*)(uintptr_t)v{0}->f_raw }};
    KrStmt _st = {{ NULL }};
    KrStr _why = {{ NULL, 0, 0 }};
    int _err = kr_db_prepare(_db, v{1}, &_st, &_why);
    if (_err != 0) {{
        if (_why.len == 0) {{ kr_str_drop(&_why); _why = kr_db_err_text(_err); }}
        _res.is_ok = false;
        _res.u.err = _why;
        return _res;
    }}
    kr_str_drop(&_why);
    _res.is_ok = true;
    _res.u.ok.f_raw = (size_t)(uintptr_t)_st.open;
    return _res;",
                p(0),
                p(1)
            ),
            "std/sqlite::Db.begin" | "std/sqlite::Db.begin_write" => {
                let is_write = if f.name == "std/sqlite::Db.begin_write" {
                    "true"
                } else {
                    "false"
                };
                format!(
                    "\
    {ret_ct} _res;
    KrDb _db = {{ (KrDbOpen*)(uintptr_t)v{0}->f_raw }};
    KrStr _why = {{ NULL, 0, 0 }};
    int _err = kr_db_begin(_db, {is_write}, &_why);
    if (_err != 0) {{
        if (_why.len == 0) {{ kr_str_drop(&_why); _why = kr_db_err_text(_err); }}
        _res.is_ok = false;
        _res.err = _why;
        return _res;
    }}
    kr_str_drop(&_why);
    _res.is_ok = true;
    _res.err = (KrStr){{ NULL, 0, 0 }};
    return _res;",
                    p(0)
                )
            }
            "std/sqlite::Db.commit" => format!(
                "\
    {ret_ct} _res;
    KrDb _db = {{ (KrDbOpen*)(uintptr_t)v{0}->f_raw }};
    KrStr _why = {{ NULL, 0, 0 }};
    int _err = kr_db_commit(_db, &_why);
    if (_err != 0) {{
        if (_why.len == 0) {{ kr_str_drop(&_why); _why = kr_db_err_text(_err); }}
        _res.is_ok = false;
        _res.err = _why;
        return _res;
    }}
    kr_str_drop(&_why);
    _res.is_ok = true;
    _res.err = (KrStr){{ NULL, 0, 0 }};
    return _res;",
                p(0)
            ),
            "std/sqlite::Db.rollback" => format!(
                "\
    {ret_ct} _res;
    KrDb _db = {{ (KrDbOpen*)(uintptr_t)v{0}->f_raw }};
    KrStr _why = {{ NULL, 0, 0 }};
    int _err = kr_db_rollback(_db, &_why);
    if (_err != 0) {{
        if (_why.len == 0) {{ kr_str_drop(&_why); _why = kr_db_err_text(_err); }}
        _res.is_ok = false;
        _res.err = _why;
        return _res;
    }}
    kr_str_drop(&_why);
    _res.is_ok = true;
    _res.err = (KrStr){{ NULL, 0, 0 }};
    return _res;",
                p(0)
            ),
            "std/sqlite::Db.in_transaction" => format!(
                "\
    KrDb _db = {{ (KrDbOpen*)(uintptr_t)v{0}->f_raw }};
    return kr_db_in_transaction(_db);",
                p(0)
            ),
            "std/sqlite::Db.changes" => format!(
                "\
    KrDb _db = {{ (KrDbOpen*)(uintptr_t)v{0}->f_raw }};
    return kr_db_changes(_db);",
                p(0)
            ),
            "std/sqlite::Db.last_id" => format!(
                "\
    KrDb _db = {{ (KrDbOpen*)(uintptr_t)v{0}->f_raw }};
    return kr_db_last_id(_db);",
                p(0)
            ),
            "std/sqlite::Db.close" => format!(
                "\
    KrDb _db = {{ (KrDbOpen*)(uintptr_t)v{0}.f_raw }};
    kr_db_drop(&_db);
    v{0}.f_raw = 0;",
                p(0)
            ),
            "std/sqlite::Stmt.bind_null" => format!(
                "\
    {ret_ct} _res;
    KrStmt _st = {{ (KrStmtOpen*)(uintptr_t)v{0}->f_raw }};
    int _err = kr_stmt_bind_null(_st, v{1});
    if (_err != 0) {{
        _res.is_ok = false;
        _res.err = kr_db_err_text(_err);
        return _res;
    }}
    _res.is_ok = true;
    _res.err = (KrStr){{ NULL, 0, 0 }};
    return _res;",
                p(0),
                p(1)
            ),
            "std/sqlite::Stmt.bind_int" => format!(
                "\
    {ret_ct} _res;
    KrStmt _st = {{ (KrStmtOpen*)(uintptr_t)v{0}->f_raw }};
    int _err = kr_stmt_bind_int(_st, v{1}, v{2});
    if (_err != 0) {{
        _res.is_ok = false;
        _res.err = kr_db_err_text(_err);
        return _res;
    }}
    _res.is_ok = true;
    _res.err = (KrStr){{ NULL, 0, 0 }};
    return _res;",
                p(0),
                p(1),
                p(2)
            ),
            "std/sqlite::Stmt.bind_float" => format!(
                "\
    {ret_ct} _res;
    KrStmt _st = {{ (KrStmtOpen*)(uintptr_t)v{0}->f_raw }};
    int _err = kr_stmt_bind_float(_st, v{1}, v{2});
    if (_err != 0) {{
        _res.is_ok = false;
        _res.err = kr_db_err_text(_err);
        return _res;
    }}
    _res.is_ok = true;
    _res.err = (KrStr){{ NULL, 0, 0 }};
    return _res;",
                p(0),
                p(1),
                p(2)
            ),
            "std/sqlite::Stmt.bind_text" => format!(
                "\
    {ret_ct} _res;
    KrStmt _st = {{ (KrStmtOpen*)(uintptr_t)v{0}->f_raw }};
    int _err = kr_stmt_bind_text(_st, v{1}, v{2});
    if (_err != 0) {{
        _res.is_ok = false;
        _res.err = kr_db_err_text(_err);
        return _res;
    }}
    _res.is_ok = true;
    _res.err = (KrStr){{ NULL, 0, 0 }};
    return _res;",
                p(0),
                p(1),
                p(2)
            ),
            "std/sqlite::Stmt.bind_bytes" => format!(
                "\
    {ret_ct} _res;
    KrStmt _st = {{ (KrStmtOpen*)(uintptr_t)v{0}->f_raw }};
    KrStrView _data = {{ v{2}.data, v{2}.len }};
    int _err = kr_stmt_bind_blob(_st, v{1}, _data);
    if (_err != 0) {{
        _res.is_ok = false;
        _res.err = kr_db_err_text(_err);
        return _res;
    }}
    _res.is_ok = true;
    _res.err = (KrStr){{ NULL, 0, 0 }};
    return _res;",
                p(0),
                p(1),
                p(2)
            ),
            "std/sqlite::Stmt.clear_bindings" => format!(
                "\
    KrStmt _st = {{ (KrStmtOpen*)(uintptr_t)v{0}->f_raw }};
    sqlite3_clear_bindings(_st.open->h);",
                p(0)
            ),
            "std/sqlite::Stmt.reset" => format!(
                "\
    KrStmt _st = {{ (KrStmtOpen*)(uintptr_t)v{0}->f_raw }};
    kr_stmt_reset(_st);",
                p(0)
            ),
            "std/sqlite::Stmt.step" => format!(
                "\
    {ret_ct} _res;
    KrStmt _st = {{ (KrStmtOpen*)(uintptr_t)v{0}->f_raw }};
    bool _row = false;
    KrStr _why = {{ NULL, 0, 0 }};
    int _err = kr_stmt_step(_st, &_row, &_why);
    if (_err != 0) {{
        if (_why.len == 0) {{ kr_str_drop(&_why); _why = kr_db_err_text(_err); }}
        _res.is_ok = false;
        _res.u.err = _why;
        return _res;
    }}
    kr_str_drop(&_why);
    _res.is_ok = true;
    _res.u.ok = _row;
    return _res;",
                p(0)
            ),
            "std/sqlite::Stmt.column_count" => format!(
                "\
    KrStmt _st = {{ (KrStmtOpen*)(uintptr_t)v{0}->f_raw }};
    return kr_stmt_columns(_st);",
                p(0)
            ),
            "std/sqlite::Stmt.column_is_null" => format!(
                "\
    KrStmt _st = {{ (KrStmtOpen*)(uintptr_t)v{0}->f_raw }};
    KrDbType _t = KR_DB_NULL;
    if (kr_stmt_type(_st, v{1}, &_t) != 0) return true;
    return _t == KR_DB_NULL;",
                p(0),
                p(1)
            ),
            "std/sqlite::Stmt.column_int" => format!(
                "\
    {ret_ct} _res;
    KrStmt _st = {{ (KrStmtOpen*)(uintptr_t)v{0}->f_raw }};
    int64_t _val = 0;
    int _err = kr_stmt_int(_st, v{1}, &_val);
    if (_err != 0) {{
        _res.is_ok = false;
        _res.u.err = kr_db_err_text(_err);
        return _res;
    }}
    _res.is_ok = true;
    _res.u.ok = _val;
    return _res;",
                p(0),
                p(1)
            ),
            "std/sqlite::Stmt.column_float" => format!(
                "\
    {ret_ct} _res;
    KrStmt _st = {{ (KrStmtOpen*)(uintptr_t)v{0}->f_raw }};
    double _val = 0.0;
    int _err = kr_stmt_float(_st, v{1}, &_val);
    if (_err != 0) {{
        _res.is_ok = false;
        _res.u.err = kr_db_err_text(_err);
        return _res;
    }}
    _res.is_ok = true;
    _res.u.ok = _val;
    return _res;",
                p(0),
                p(1)
            ),
            "std/sqlite::Stmt.column_text" => format!(
                "\
    {ret_ct} _res;
    KrStmt _st = {{ (KrStmtOpen*)(uintptr_t)v{0}->f_raw }};
    KrStrView _view = {{ NULL, 0 }};
    int _err = kr_stmt_text(_st, v{1}, &_view);
    if (_err != 0) {{
        _res.is_ok = false;
        _res.u.err = kr_db_err_text(_err);
        return _res;
    }}
    _res.is_ok = true;
    _res.u.ok = kr_str_from_view(_view);
    return _res;",
                p(0),
                p(1)
            ),
            "std/sqlite::Stmt.column_bytes" => format!(
                "\
    {ret_ct} _res;
    KrStmt _st = {{ (KrStmtOpen*)(uintptr_t)v{0}->f_raw }};
    KrStrView _view = {{ NULL, 0 }};
    int _err = kr_stmt_blob(_st, v{1}, &_view);
    if (_err != 0) {{
        _res.is_ok = false;
        _res.u.err = kr_db_err_text(_err);
        return _res;
    }}
    KrStr _copy = kr_str_from_view(_view);
    _res.is_ok = true;
    _res.u.ok = (KrList_u8){{ _copy.ptr, _copy.len, _copy.cap }};
    return _res;",
                p(0),
                p(1)
            ),
            "std/sqlite::Stmt.close" => format!(
                "\
    KrStmt _st = {{ (KrStmtOpen*)(uintptr_t)v{0}.f_raw }};
    kr_stmt_drop(&_st);
    v{0}.f_raw = 0;",
                p(0)
            ),
            "std/sqlite::fts5_quote" => format!("    return kr_db_search_words(v{});", p(0)),

            // ---- std/sync ----
            "std/sync::yield_now" => "    kr_task_yield();".to_string(),
            "std/sync::sleep_ms" => format!("    kr_task_sleep_ms(v{});", p(0)),
            "std/sync::wait_all" => format!("    return kr_tasks_wait(v{});", p(0)),
            "std/sync::wait_for_visitors" => format!("    return kr_tasks_wait_for(true, v{});", p(0)),
            "std/sync::serve_visitors" => "    kr_task_serves();".to_string(),
            "std/sync::set_task_limit" => format!("    kr_tasks_limit(v{});", p(0)),

            "std/sync::Channel.new" => {
                let elem_ty = self.sync_owner_elem_type(f, true).expect("Channel[T].new elem type");
                let elem_ct = self.c_type(&elem_ty);
                format!(
                    "\
    KrChannel* _ch = kr_channel_new(v{0}, sizeof({elem_ct}));
    {ret_ct} _out;
    memset(&_out, 0, sizeof(_out));
    _out.f_sender.f_raw = _out.f_receiver.f_raw = (size_t)(uintptr_t)_ch;
    return _out;",
                    p(0)
                )
            }
            "std/sync::Sender.send" => {
                let elem_ty = self.sync_owner_elem_type(f, false).expect("Sender[T].send elem type");
                let drop_v1 = self
                    .emit_drop_call(&elem_ty, &format!("&v{}", p(1)))
                    .map(|dc| format!("{dc}; "))
                    .unwrap_or_default();
                format!(
                    "\
    KrChannel* _ch = (KrChannel*)(uintptr_t)v{0}->f_raw;
    if (_ch != NULL && kr_channel_send(_ch, &v{1}, -1) == KR_CHANNEL_OK) {{
        return true;
    }}
    {drop_v1}return false;",
                    p(0),
                    p(1)
                )
            }
            "std/sync::Sender.offer" => {
                let elem_ty = self.sync_owner_elem_type(f, false).expect("Sender[T].offer elem type");
                let elem_ct = self.c_type(&elem_ty);
                let send = format!(
                    "\
    KrChannel* _ch = (KrChannel*)(uintptr_t)v{0}->f_raw;
    KrChannelResult _sent = _ch == NULL ? KR_CHANNEL_CLOSED : kr_channel_send(_ch, &v{1}, v{2});
    if (_sent != KR_CHANNEL_OK) *v{3} = _sent == KR_CHANNEL_CLOSED;
",
                    p(0),
                    p(1),
                    p(2),
                    p(3)
                );
                if self.registry.is_boxed_optional(&elem_ty) {
                    format!(
                        "\
{send}    if (_sent == KR_CHANNEL_OK) return NULL;
    {elem_ct}* _box = ({elem_ct}*)kr_xmalloc(sizeof({elem_ct}));
    *_box = v{0};
    return _box;",
                        p(1)
                    )
                } else {
                    format!(
                        "\
{send}    {ret_ct} _res;
    if (_sent != KR_CHANNEL_OK) {{ {} }} else {{ {} }}
    return _res;",
                        self.put_some(&ret_ty, "_res", &format!("v{}", p(1))),
                        self.put_none(&ret_ty, "_res")
                    )
                }
            }
            "std/sync::Receiver.recv" => {
                let elem_ty = self.sync_owner_elem_type(f, false).expect("Receiver[T].recv elem type");
                let elem_ct = self.c_type(&elem_ty);
                if self.registry.is_boxed_optional(&elem_ty) {
                    format!(
                        "\
    KrChannel* _ch = (KrChannel*)(uintptr_t)v{0}->f_raw;
    {elem_ct} _val;
    if (_ch != NULL && kr_channel_take(_ch, &_val, -1) == KR_CHANNEL_OK) {{
        {elem_ct}* _box = ({elem_ct}*)kr_xmalloc(sizeof({elem_ct}));
        *_box = _val;
        return _box;
    }}
    return NULL;",
                        p(0)
                    )
                } else {
                    format!(
                        "\
    {ret_ct} _res;
    KrChannel* _ch = (KrChannel*)(uintptr_t)v{0}->f_raw;
    if (_ch != NULL && kr_channel_take(_ch, &_res.val, -1) == KR_CHANNEL_OK) {{ {1} }} else {{ {2} }}
    return _res;",
                        p(0),
                        self.has_value(&ret_ty, "_res"),
                        self.put_none(&ret_ty, "_res")
                    )
                }
            }
            "std/sync::Receiver.try_recv" | "std/sync::Receiver.recv_timeout" => {
                let Type::Fallible { err, .. } = &ret_ty else { unreachable!("it fails with `NotReceived`") };
                let why = TypeRegistry::named(err).expect("`NotReceived` is an enum");
                // The cases of `NotReceived`: `Empty`, `TimedOut` and `NoSender`.
                let (timeout, too_late) = match template {
                    "std/sync::Receiver.try_recv" => ("0".to_string(), 0),
                    _ => (format!("v{}", p(1)), 1),
                };
                format!(
                    "\
    {ret_ct} _res;
    KrChannel* _ch = (KrChannel*)(uintptr_t)v{0}->f_raw;
    KrChannelResult _got = _ch == NULL ? KR_CHANNEL_CLOSED : kr_channel_take(_ch, &_res.u.ok, {timeout});
    if (_got == KR_CHANNEL_OK) {{
        _res.is_ok = true;
        return _res;
    }}
    _res.is_ok = false;
    if (_got == KR_CHANNEL_CLOSED) {{ {1} }} else {{ {2} }}
    return _res;",
                    p(0),
                    self.put_tag(why, "_res.u.err", 2),
                    self.put_tag(why, "_res.u.err", too_late)
                )
            }
            "std/sync::Receiver.has_ended" => format!(
                "\
    KrChannel* _ch = (KrChannel*)(uintptr_t)v{0}->f_raw;
    return _ch == NULL || kr_channel_has_ended(_ch);",
                p(0)
            ),
            "std/sync::Sender.share" | "std/sync::Receiver.share" => {
                let side = if template.starts_with("std/sync::Sender") { "sender" } else { "receiver" };
                format!(
                    "\
    KrChannel* _ch = (KrChannel*)(uintptr_t)v{0}->f_raw;
    if (_ch != NULL) kr_channel_keep_{side}(_ch);
    {ret_ct} _out;
    memset(&_out, 0, sizeof(_out));
    _out.f_raw = (size_t)(uintptr_t)_ch;
    return _out;",
                    p(0)
                )
            }
            "std/sync::Sender.close" => format!(
                "\
    KrChannel* _ch = (KrChannel*)(uintptr_t)v{0}.f_raw;
    v{0}.f_raw = 0;
    if (_ch != NULL && kr_channel_drop_sender(_ch)) kr_channel_free(_ch);",
                p(0)
            ),
            "std/sync::Receiver.close" => {
                let elem_ty = self.sync_owner_elem_type(f, false).expect("Receiver[T].close elem type");
                let elem_ct = self.c_type(&elem_ty);
                // What is left is closed without the lock, because it can have an end of this channel itself.
                let drain = match self.emit_drop_call(&elem_ty, "&_item") {
                    Some(drop_item) => format!(
                        "\
        {elem_ct} _item;
        while (kr_channel_take(_ch, &_item, 0) == KR_CHANNEL_OK) {{
            {drop_item};
        }}
"
                    ),
                    None => String::new(),
                };
                format!(
                    "\
    KrChannel* _ch = (KrChannel*)(uintptr_t)v{0}.f_raw;
    v{0}.f_raw = 0;
    if (_ch != NULL && kr_channel_leave_receiver(_ch)) {{
{drain}        if (kr_channel_receiver_done(_ch)) kr_channel_free(_ch);
    }}",
                    p(0)
                )
            }

            "std/sync::Mutex.new" => {
                let elem_ty = self.sync_owner_elem_type(f, true).expect("Mutex[T].new elem type");
                let m = self.mangle(&elem_ty);
                format!(
                    "\
    KrMBox_{m}* _b = (KrMBox_{m}*)kr_shared_new(sizeof(KrMBox_{m}));
    _b->lock = kr_mutex_new();
    _b->val = v{0};
    {ret_ct} _out;
    memset(&_out, 0, sizeof(_out));
    _out.f_raw = (size_t)(uintptr_t)_b;
    return _out;",
                    p(0)
                )
            }
            "std/sync::Mutex.enter" => {
                let elem_ty = self.sync_owner_elem_type(f, false).expect("Mutex[T].enter elem type");
                let m = self.mangle(&elem_ty);
                format!(
                    "\
    KrMBox_{m}* _b = (KrMBox_{m}*)(uintptr_t)v{0}->f_raw;
    if (_b == NULL) kr_fatal(\"used a closed mutex\");
    kr_mutex_lock(_b->lock);
    return &_b->val;",
                    p(0),
                )
            }
            "std/sync::Mutex.leave" => {
                let elem_ty = self.sync_owner_elem_type(f, false).expect("Mutex[T].leave elem type");
                let m = self.mangle(&elem_ty);
                format!("    kr_mutex_unlock(((KrMBox_{m}*)(uintptr_t)v{}->f_raw)->lock);", p(0))
            }
            "std/sync::Mutex.set" => {
                let elem_ty = self.sync_owner_elem_type(f, false).expect("Mutex[T].set elem type");
                let elem_ct = self.c_type(&elem_ty);
                let m = self.mangle(&elem_ty);
                let drop_old = self
                    .emit_drop_call(&elem_ty, "&_old")
                    .map(|dc| format!("\n    {dc};"))
                    .unwrap_or_else(|| "\n    (void)_old;".to_string());
                format!(
                    "\
    KrMBox_{m}* _b = (KrMBox_{m}*)(uintptr_t)v{0}->f_raw;
    if (_b == NULL) kr_fatal(\"used a closed mutex\");
    kr_mutex_lock(_b->lock);
    {elem_ct} _old = _b->val;
    _b->val = v{1};
    kr_mutex_unlock(_b->lock);{drop_old}",
                    p(0),
                    p(1)
                )
            }
            "std/sync::Mutex.swap" => {
                let elem_ty = self.sync_owner_elem_type(f, false).expect("Mutex[T].swap elem type");
                let elem_ct = self.c_type(&elem_ty);
                let m = self.mangle(&elem_ty);
                format!(
                    "\
    KrMBox_{m}* _b = (KrMBox_{m}*)(uintptr_t)v{0}->f_raw;
    if (_b == NULL) kr_fatal(\"used a closed mutex\");
    kr_mutex_lock(_b->lock);
    {elem_ct} _old = _b->val;
    _b->val = v{1};
    kr_mutex_unlock(_b->lock);
    return _old;",
                    p(0),
                    p(1)
                )
            }
            "std/sync::Mutex.share" => format!(
                "\
    void* _b = (void*)(uintptr_t)v{0}->f_raw;
    if (_b != NULL) kr_shared_keep(_b);
    {ret_ct} _out;
    memset(&_out, 0, sizeof(_out));
    _out.f_raw = (size_t)(uintptr_t)_b;
    return _out;",
                p(0)
            ),
            "std/sync::Mutex.close" => {
                let elem_ty = self.sync_owner_elem_type(f, false).expect("Mutex[T].close elem type");
                let m = self.mangle(&elem_ty);
                let drop_val = self
                    .emit_drop_call(&elem_ty, "&_b->val")
                    .map(|dc| format!("        {dc};\n"))
                    .unwrap_or_default();
                format!(
                    "\
    KrMBox_{m}* _b = (KrMBox_{m}*)(uintptr_t)v{0}.f_raw;
    v{0}.f_raw = 0;
    if (_b != NULL && kr_shared_release(_b)) {{
{drop_val}        kr_mutex_drop(&_b->lock);
        kr_shared_free(_b, sizeof(KrMBox_{m}));
    }}",
                    p(0)
                )
            }

            "std/sync::Task.wait" => {
                let elem_ty = self.sync_owner_elem_type(f, false).expect("Task[T].wait elem type");
                let m = self.mangle(&elem_ty);
                let (declare, take, give) = match &elem_ty {
                    Type::Void => (String::new(), "", ""),
                    ty => (format!("    {} _res;\n", self.c_type(ty)), "    if (_done) _res = _t->result;\n", "\n    return _res;"),
                };
                format!(
                    "\
    KrTaskOf_{m}* _t = (KrTaskOf_{m}*)(uintptr_t)v{}.f_raw;
{declare}    bool _done = kr_join_wait(&_t->join);
{take}    kr_free(_t, sizeof(*_t));
    if (!_done) kr_join_panic();{give}",
                    p(0)
                )
            }
            "std/sync::Task.close" => {
                let elem_ty = self.sync_owner_elem_type(f, false).expect("Task[T].close elem type");
                let m = self.mangle(&elem_ty);
                let drop_result = self
                    .emit_drop_call(&elem_ty, "&_t->result")
                    .map(|d| format!("    if (_before == KR_JOIN_DONE) {d};\n"))
                    .unwrap_or_default();
                format!(
                    "\
    KrTaskOf_{m}* _t = (KrTaskOf_{m}*)(uintptr_t)v{0}.f_raw;
    v{0}.f_raw = 0;
    if (_t == NULL) return;
    uintptr_t _before = kr_join_leave(&_t->join);
    if (_before == KR_JOIN_RUNS) return;
{drop_result}    kr_free(_t, sizeof(*_t));",
                    p(0)
                )
            }

            "std/sync::Shared.new" => {
                let elem_ty = self.sync_owner_elem_type(f, true).expect("Shared[T].new elem type");
                let elem_ct = self.c_type(&elem_ty);
                format!(
                    "\
    {elem_ct}* _p = ({elem_ct}*)kr_shared_new(sizeof({elem_ct}));
    *_p = v{0};
    {ret_ct} _out;
    memset(&_out, 0, sizeof(_out));
    _out.f_raw = (size_t)(uintptr_t)_p;
    return _out;",
                    p(0)
                )
            }
            "std/sync::Shared.share" => format!(
                "\
    void* _p = (void*)(uintptr_t)v{0}->f_raw;
    if (_p != NULL) kr_shared_keep(_p);
    {ret_ct} _out;
    memset(&_out, 0, sizeof(_out));
    _out.f_raw = (size_t)(uintptr_t)_p;
    return _out;",
                p(0)
            ),
            "std/sync::Shared.get" => {
                let elem_ty = self.sync_owner_elem_type(f, false).expect("Shared[T].get elem type");
                let elem_ct = self.c_type(&elem_ty);
                let item = match elem_ty {
                    Type::Str => "kr_str_as_view(_p)".to_string(),
                    _ => self.ref_to(&elem_ty, "*_p"),
                };
                format!(
                    "\
    {elem_ct} const* _p = ({elem_ct} const*)(uintptr_t)v{0}->f_raw;
    if (_p == NULL) kr_fatal(\"used a closed shared value\");
    return {item};",
                    p(0)
                )
            }
            "std/sync::Shared.close" => {
                let elem_ty = self.sync_owner_elem_type(f, false).expect("Shared[T].close elem type");
                let elem_ct = self.c_type(&elem_ty);
                let drop_val = self
                    .emit_drop_call(&elem_ty, "_p")
                    .map(|dc| format!("        {dc};\n"))
                    .unwrap_or_default();
                format!(
                    "\
    {elem_ct}* _p = ({elem_ct}*)(uintptr_t)v{0}.f_raw;
    v{0}.f_raw = 0;
    if (_p != NULL && kr_shared_release(_p)) {{
{drop_val}        kr_shared_free(_p, sizeof({elem_ct}));
    }}",
                    p(0)
                )
            }

            _ => return false,
        };
        writeln!(self.out, "{} {{\n{body}\n}}\n", self.fn_sig_string(f)).unwrap();
        true
    }

    /// What a program returns if it gets to its end.
    fn exit_code(&self) -> &'static str {
        match (self.crashes.is_some(), self.uses_writers()) {
            (true, true) => "kr_writers_end(kr_exit_code(0))",
            (false, true) => "kr_writers_end(0)",
            (true, false) => "kr_exit_code(0)",
            (false, false) => "0",
        }
    }

    fn emit_c_main_if_present(&mut self) {
        if self.test_mode {
            self.out.push_str("int main(int argc, char** argv) {\n    setvbuf(stdout, NULL, _IOLBF, 0);\n");
            if self.uses_std_os() {
                self.out.push_str("    kr_os_start(argc, argv);\n");
            }
            self.out.push_str(
                "    if (argc < 2) {\n        fprintf(stderr, \"kraken test harness: missing test index\\n\");\n        return 2;\n    }\n    char* end = NULL;\n    long idx = strtol(argv[1], &end, 10);\n    if (end == argv[1] || *end != '\\0') {\n        fprintf(stderr, \"kraken test harness: invalid test index\\n\");\n        return 2;\n    }\n    switch (idx) {\n",
            );
            for (i, t) in self.module.tests.iter().enumerate() {
                writeln!(self.out, "        case {i}: {}(); return {};", c_fn_name(&t.func.name), self.exit_code())
                    .unwrap();
            }
            self.out.push_str(
                "        default:\n            fprintf(stderr, \"kraken test harness: unknown test index %ld\\n\", idx);\n            return 2;\n    }\n}\n",
            );
            return;
        }
        // Only examples in comments are several programs in one.
        let mains: Vec<_> = self.module.functions.iter().filter_map(|f| Some((main_number(&f.name)?, f))).collect();
        let calls: Vec<String> = mains.iter().map(|(_, main)| self.call_of_main(main)).collect();
        let call = match &calls[..] {
            [] => return,
            [call] => call.clone(),
            _ => {
                let cases = mains.iter().zip(&calls).map(|((number, _), call)| format!("    case {number}: {{\n{call}    }}\n"));
                format!(
                    "    const char* which = getenv(\"{WHICH_EXAMPLE}\");\n    switch (which == NULL ? -1 : atoi(which)) {{\n{}    default:\n        return 2;\n    }}\n",
                    cases.collect::<String>()
                )
            }
        };
        let (params, start) = match self.uses_std_os() {
            true => ("int argc, char** argv", "    kr_os_start(argc, argv);\n"),
            false => ("void", ""),
        };
        let lines = "    setvbuf(stdout, NULL, _IOLBF, 0);\n";
        write!(self.out, "int main({params}) {{\n{lines}{start}{call}}}\n").unwrap();
    }

    /// Calls `fn main`, and returns from the program. Its error is printed.
    fn call_of_main(&self, main: &IrFunction) -> String {
        let name = c_fn_name(&main.name);
        let Some(err) = &main.error_type else { return format!("    {name}();\n    return {};\n", self.exit_code()) };
        let (view, free) = match err {
            Type::Str => ("kr_str_as_view(&end.err)", "kr_str_drop(&end.err);\n    "),
            _ => ("end.err", ""),
        };
        let result = self.c_type(&Self::fn_ret_type(main));
        format!(
            "    {result} end = {name}();\n    if (end.is_ok) return {};\n    \
             kr_writers_here();\n    fflush(stdout);\n    KrStrView text = {view};\n    \
             fprintf(stderr, \"error: \");\n    fwrite(text.ptr, 1, text.len, stderr);\n    fputc('\\n', stderr);\n    \
             {free}return {};\n",
            self.exit_code(),
            if self.uses_writers() { "kr_writers_end(1)" } else { "1" }
        )
    }
}

/// Writes a name such as `Stack[i64]` with only letters, digits and `_`. Different names always give
/// different results, because every `_` starts a pair that stands for one character.
fn escape(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        match c {
            c if c.is_ascii_alphanumeric() => out.push(c),
            '_' => out.push_str("__"),
            '[' => out.push_str("_L"),
            ']' => out.push_str("_R"),
            '(' => out.push_str("_P"),
            ')' => out.push_str("_Q"),
            ',' => out.push_str("_C"),
            ' ' => out.push_str("_S"),
            ':' => out.push_str("_K"),
            ';' => out.push_str("_N"),
            '&' => out.push_str("_B"),
            '?' => out.push_str("_O"),
            '.' => out.push_str("_M"),
            '/' => out.push_str("_F"),
            other => out.push_str(&format!("_x{:x}_", other as u32)),
        }
    }
    out
}

/// The function of the library that `kr_random_step` stands for.
const RANDOM_STEP: &str = "std/random::step";
/// The function of the library that checks the place for `shuffle`.
const RANDOM_INSIDE: &str = "std/random::inside";
/// The functions of the library that `runtime/crypto.h` has the code for.
const CHACHA20_FIRST: &str = "std/crypto::chacha20_first";
const CHACHA20_MANY: &str = "std/crypto::chacha20_xor_many";
const POLY1305_MANY: &str = "std/crypto::poly1305_many";
const ARGON2_BLOCKS: &str = "std/crypto::argon2_mix_blocks";
const PBKDF2_ROUNDS: &str = "std/crypto::pbkdf2_rounds";
const SHA512_FAST: &str = "std/crypto::sha512_fast";
/// The functions of the library that hide a number from clang, so that it makes no jump that depends on a secret.
const HIDDEN: [&str; 2] = ["std/crypto::hidden", "std/hash::hidden"];

/// So many bytes at most are written on the stack before they are added to a text. A type that contains itself can have
/// 5,000 levels in JSON, each with such a group, and the smallest stack is 8 MB.
const MOST_IN_GROUP: usize = 512;

/// The function of `runtime/text.h` that a function of the library stands for.
fn in_text_h(template: &str) -> Option<&'static str> {
    Some(match template {
        "std/json::nearest_float" => "return kr_float_of_digits",
        "std/json::same_digits" => "return kr_float_of_f32",
        "std/json::plain_end" => "return kr_text_plain_end",
        "std/json::with_room" => "return kr_text_with_room",
        "std/json::list_room" => "return kr_text_power",
        "std/json::fit_text" => "kr_text_fit",
        "std/json::fit_open" => "kr_text_fit_open",
        "std/json::add_text" => "return kr_json_add_text",
        "std/json::add_name" => "kr_json_add_name",
        "std/json::short_text" => "return kr_json_short",
        "std/json::next_after_spaces" => "return kr_json_spaces_end",
        "std/json::write_text" => "kr_text_add_quoted",
        "std/csv::next_of" | "std/markdown::next_of" => "return kr_text_next_of",
        "std/csv::add_doubled" => "kr_text_add_doubled",
        "std/markdown::add_escaped" => "kr_text_add_html",
        _ => return None,
    })
}

/// Whether the body of this function of the library is only a line or two of C, mostly a call of a function in a header.
pub(crate) fn is_a_line_of_c(name: &str) -> bool {
    let template = name.split('[').next().unwrap_or(name);
    in_text_h(template).is_some()
        || matches!(template, "std/json::put" | "std/json::taken" | "std/json::nothing" | "std/json::hash_of" | "std/json::give_back" | "std/json::take_copy")
}

/// True for the names that C can't have: a version of something generic, such as `Stack[i64]`, or an
/// item of another module, such as `net/http::Client`.
fn needs_escape(name: &str) -> bool {
    name.contains(['[', ':'])
}

/// The body of a function of `std/compress`. `p` gives the number of a parameter in C.
fn std_compress_body(name: &str, ret_ct: &str, p: &dyn Fn(usize) -> usize) -> Option<String> {
    let format = match name {
        "gzip" | "gzip_level" | "gunzip" => "KR_PACKED_GZIP",
        "zlib" | "zlib_level" | "unzlib" => "KR_PACKED_ZLIB",
        "deflate" | "deflate_level" | "inflate" => "KR_PACKED_DEFLATE",
        _ => return None,
    };
    let data = format!("(KrStrView){{ v{0}.data, v{0}.len }}", p(0));
    let pack = |level: &str| format!("kr_pack({format}, {level}, {data}, &_out)");
    // Packing needs room for the worst case, and unpacking begins with a guess. A program may keep the result, so the
    // rest goes back. For an empty result, that is everything, and `_out.ptr` is NULL.
    let fit = "    _out.ptr = kr_xrealloc(_out.ptr, _out.cap, _out.len);\n    _out.cap = _out.len;\n";
    let fitting = |call: &str| {
        let body = fallible_bytes(ret_ct, call);
        let done = "    _res.is_ok = true;\n";
        assert!(body.contains(done));
        body.replace(done, &format!("{fit}{done}"))
    };
    let body = match name {
        "gzip" | "zlib" | "deflate" => format!(
            "\
    KrStr _out = {{ NULL, 0, 0 }};
    (void){};
{fit}\
    return (KrList_u8){{ _out.ptr, _out.len, _out.cap }};",
            pack("6")
        ),
        "gunzip" | "unzlib" | "inflate" => {
            fitting(&format!("kr_unpack({format}, {data}, v{}, &_out)", p(1)))
        }
        _ => {
            let level = p(1);
            let packs = fitting(&pack(&format!("(int)v{level}")));
            let text = "Compression level must be from 1 to 12";
            format!(
                "\
    if (v{level} < 1 || v{level} > 12) {{
        {ret_ct} _bad;
        _bad.is_ok = false;
        _bad.u.err = kr_str_from_view(kr_strview_lit(\"{text}\", {}));
        return _bad;
    }}
{}",
                text.len(),
                packs
            )
        }
    };
    Some(body)
}

/// The body of a function of `std/tls`. `p` gives the number of a parameter in C.
fn std_tls_body(name: &str, ret_ct: &str, p: &dyn Fn(usize) -> usize) -> Option<String> {
    let handle = |call: &str| {
        format!(
            "\
    {ret_ct} _res;
    {call}
    _res.is_ok = _err == 0;
    if (_err == 0) _res.u.ok.f_raw = (size_t)(uintptr_t)_h;
    else _res.u.err = kr_err_text(_err);
    return _res;"
        )
    };
    if name == "Trust.system" {
        // The only one without parameters.
        return Some(handle("KrTlsTrust* _h = NULL;\n    int _err = kr_tls_trust_system(&_h);"));
    }
    // The handles are numbers in Kraken. 0 is one that `close_now` has closed.
    let own = |kind: &str| format!("({kind}*)(uintptr_t)v{}->f_raw", p(0));
    let closed = format!("v{}->f_raw == 0", p(0));
    // For the functions that return a connection. `call` writes it to `_t`.
    let connection = |before: &str, call: &str, peer: &str| {
        format!(
            "\
    {ret_ct} _res;
    KrTls* _t = NULL;
{before}    int _err = {call};
    if (_err != 0) {{
        _res.is_ok = false;
        _res.u.err = kr_err_text(_err);
{peer}
        return _res;
    }}
    _res.is_ok = true;
    _res.u.ok.f_raw = (size_t)(uintptr_t)_t;"
        )
    };
    let connect = |call: &str| {
        connection("", call, "")
            + "
    struct sockaddr_storage _ss;
    socklen_t _len = sizeof(_ss);
    memset(&_ss, 0, sizeof(_ss));
    if (getpeername(_t->fd, (struct sockaddr*)&_ss, &_len) != 0) memset(&_ss, 0, sizeof(_ss));
    KrNetAddress _peer = kr_net_address(&_ss);
    _res.u.ok.f_peer_ip = kr_net_ip_text(_peer);
    _res.u.ok.f_peer_port = _peer.port;
    return _res;"
    };
    // For the functions that take a `TcpStream`. Its socket now belongs to TLS, or is closed after an error.
    let over = |stream: usize, call: &str| {
        connection(
            &format!("    int _fd = (int)v{stream}.f_fd;\n"),
            &format!("_fd < 0 ? EBADF : {call}"),
            &format!("        if (_fd >= 0) kr_net_close(&_fd);\n        kr_str_drop(&v{stream}.f_peer_ip);"),
        ) + &format!(
            "
    _res.u.ok.f_peer_ip = v{stream}.f_peer_ip;
    _res.u.ok.f_peer_port = v{stream}.f_peer_port;
    return _res;"
        )
    };
    let with_certs = |certs: usize, rest: &str| {
        format!(
            "\
    size_t _count = v{certs}.len;
    KrTlsCert* _certs = (KrTlsCert*)kr_xmalloc((_count + 1u) * sizeof(KrTlsCert));
    for (size_t _i = 0; _i < _count; _i++) {{
        _certs[_i].chain = kr_str_as_view(&v{certs}.data[_i].f_chain);
        _certs[_i].key = kr_str_as_view(&v{certs}.data[_i].f_key);
    }}
{rest}"
        )
    };
    let free_certs = "    kr_free(_certs, (_count + 1u) * sizeof(KrTlsCert));\n";
    let another = |kind: &str, share: &str| {
        format!(
            "\
    {kind}* _h = {};
    {ret_ct} _out;
    memset(&_out, 0, sizeof(_out));
    if (_h != NULL) _out.f_raw = (size_t)(uintptr_t){share}(_h);
",
            own(kind)
        )
    };
    let write = |data: &str| {
        fallible_unit(ret_ct, &format!("{closed} ? EBADF : kr_tls_write({}, {data}, v{})", own("KrTls"), p(2)))
    };

    Some(match name {
        "Trust.from_pem" => handle(&format!("KrTlsTrust* _h = NULL;\n    int _err = kr_tls_trust(v{}, &_h);", p(0))),
        "Trust.share" => another("KrTlsTrust", "kr_tls_trust_share") + "    return _out;",
        "Trust.close" => format!(
            "    KrTlsTrust* _h = (KrTlsTrust*)(uintptr_t)v{}.f_raw;\n    if (_h != NULL) kr_tls_trust_drop(&_h);",
            p(0)
        ),
        "TlsServer.new" => with_certs(
            p(0),
            &handle(&format!(
                "KrTlsServer* _h = NULL;\n    int _err = kr_tls_server(_certs, _count, v{}, &_h);\n{free_certs}",
                p(1)
            )),
        ),
        "TlsServer.set_certs" => with_certs(
            p(1),
            &format!(
                "    int _changed = {closed} ? EBADF : kr_tls_server_change({}, _certs, _count);\n{free_certs}{}",
                own("KrTlsServer"),
                fallible_unit(ret_ct, "_changed")
            ),
        ),
        "TlsServer.accept" => over(
            p(1),
            &format!("{closed} ? EBADF : kr_tls_accept({}, &_fd, v{}, &_t)", own("KrTlsServer"), p(2)),
        ),
        "TlsServer.share" => another("KrTlsServer", "kr_tls_server_share") + "    return _out;",
        "TlsServer.close" => format!(
            "    KrTlsServer* _h = (KrTlsServer*)(uintptr_t)v{}.f_raw;\n    if (_h != NULL) kr_tls_server_drop(&_h);",
            p(0)
        ),
        "TlsStream.connect" => connect(&format!("kr_tls_connect_system(v{}, v{}, v{}, &_t)", p(0), p(1), p(2))),
        "TlsStream.connect_with" => connect(&format!(
            "kr_tls_connect(v{}, v{}, v{}, (KrTlsTrust*)(uintptr_t)v{}->f_raw, v{}, &_t)",
            p(0),
            p(1),
            p(2),
            p(3),
            p(4)
        )),
        "TlsStream.upgrade" => over(
            p(0),
            &format!(
                "kr_tls_client(&_fd, v{}, v{}, (KrTlsTrust*)(uintptr_t)v{}->f_raw, v{}, &_t)",
                p(1),
                p(2),
                p(3),
                p(4)
            ),
        ),
        "TlsStream.protocol" => {
            format!("    return {closed} ? (KrStr){{ NULL, 0, 0 }} : kr_tls_alpn({});", own("KrTls"))
        }
        "TlsStream.read" => format!(
            "\
    {ret_ct} _res;
    KrStr _tmp = {{ v{1}->data, v{1}->len, v{1}->cap }};
    size_t _got = 0;
    int _err = {closed} ? EBADF : kr_tls_read({0}, &_tmp, v{2}, v{3}, &_got);
    v{1}->data = _tmp.ptr;
    v{1}->len = _tmp.len;
    v{1}->cap = _tmp.cap;
    _res.is_ok = _err == 0;
    if (_err == 0) _res.u.ok = _got;
    else _res.u.err = kr_err_text(_err);
    return _res;",
            own("KrTls"),
            p(1),
            p(2),
            p(3)
        ),
        "TlsStream.write_all" => write(&format!("(KrStrView){{ v{0}.data, v{0}.len }}", p(1))),
        "TlsStream.write_str" => write(&format!("v{}", p(1))),
        "TlsStream.write_some" => {
            let call = format!("kr_tls_write_some({}, {}, &_sent)", own("KrTls"), two_texts(p(1), p(2)));
            sent_or_error(ret_ct, &format!("{closed} ? EBADF : {call}"))
        }
        "TlsStream.write_parts" => {
            let call = format!("kr_tls_write_parts({}, {}, v{}, v{})", own("KrTls"), two_texts(p(1), p(2)), p(3), p(4));
            fallible_unit(ret_ct, &format!("{closed} ? EBADF : {call}"))
        }
        "TlsStream.shutdown_write" => {
            fallible_unit(ret_ct, &format!("{closed} ? EBADF : kr_tls_end_writing({}, v{})", own("KrTls"), p(1)))
        }
        "TlsStream.wait" => {
            fallible_unit(ret_ct, &format!("{closed} ? EBADF : kr_tls_wait_to_read({}, v{})", own("KrTls"), p(1)))
        }
        "TlsStream.shutdown" => format!("    if (!({closed})) kr_tls_end_all({});", own("KrTls")),
        "TlsStream.share" => {
            another("KrTls", "kr_tls_share")
                + &format!(
                    "    _out.f_peer_ip = kr_str_clone(v{0}->f_peer_ip);\n    _out.f_peer_port = v{0}->f_peer_port;\n    return _out;",
                    p(0)
                )
        }
        "TlsStream.close_now" => format!(
            "    KrTls* _t = {};\n    v{}->f_raw = 0;\n    if (_t != NULL) kr_tls_finish(&_t, v{});",
            own("KrTls"),
            p(0),
            p(1)
        ),
        "TlsStream.close" => format!(
            "    KrTls* _t = (KrTls*)(uintptr_t)v{0}.f_raw;\n    if (_t != NULL) kr_tls_finish(&_t, 0);\n    kr_str_drop(&v{0}.f_peer_ip);",
            p(0)
        ),
        _ => return None,
    })
}

/// The body of a runtime function that `fails str` and returns nothing. `call` is a C function that returns an
/// error number, or 0.
fn fallible_unit(ret_ct: &str, call: &str) -> String {
    format!(
        "\
    {ret_ct} _res;
    int _err = {call};
    _res.is_ok = _err == 0;
    _res.err = _err == 0 ? (KrStr){{ NULL, 0, 0 }} : kr_err_text(_err);
    return _res;"
    )
}

/// The same for one that returns a `str`, which `call` writes to `_out`.
fn fallible_text(ret_ct: &str, call: &str) -> String {
    fallible_out(ret_ct, call, "_out")
}

/// The same for one that returns a `[u8]`.
fn fallible_bytes(ret_ct: &str, call: &str) -> String {
    fallible_out(ret_ct, call, "(KrList_u8){ _out.ptr, _out.len, _out.cap }")
}

/// The same for one that returns a struct with only the number of an open file, which `call` writes to `_fd`.
fn fallible_fd(ret_ct: &str, call: &str) -> String {
    format!(
        "\
    {ret_ct} _res;
    int _fd = -1;
    int _err = {call};
    _res.is_ok = _err == 0;
    if (_err == 0) _res.u.ok.f_fd = _fd;
    else _res.u.err = kr_err_text(_err);
    return _res;"
    )
}

/// The same for a file of `std/fs`. `call` can also set `_can_signal`.
fn fallible_file(ret_ct: &str, call: &str) -> String {
    format!(
        "\
    {ret_ct} _res;
    int _fd = -1;
    bool _can_signal = false;
    int _err = {call};
    _res.is_ok = _err == 0;
    if (_err == 0) {{
        _res.u.ok.f_fd = _fd;
        _res.u.ok.f_can_signal = _can_signal;
    }} else {{
        _res.u.err = kr_err_text(_err);
    }}
    return _res;"
    )
}

/// The same for `write_some`: `call` writes to `_sent` how many bytes it has sent.
fn sent_or_error(ret_ct: &str, call: &str) -> String {
    format!(
        "\
    size_t _sent = 0;
    int _err = {call};
    {ret_ct} _res;
    _res.is_ok = _err == 0;
    if (_err == 0) _res.u.ok = _sent;
    else _res.u.err = kr_err_text(_err);
    return _res;"
    )
}

/// The body of a function from `std/encoding` or `std/hash`. `None` if it is written in Kraken.
/// `bytes_or_none` is the end of one that gives a `[u8]?`, after `_out` and `_ok` are set.
fn std_bytes_body(name: &str, ret_ct: &str, bytes_or_none: &str, p: &dyn Fn(usize) -> usize) -> Option<String> {
    let view = |i: usize| format!("(KrStrView){{ v{0}.data, v{0}.len }}", p(i));
    // It returns false for a text that it doesn't accept.
    let decoded = |call: &str| format!("    KrStr _out;\n    const bool _ok = {call};\n{bytes_or_none}");
    Some(match name {
        "std/encoding::encode_hex" => format!("    return kr_hex_encode({});", view(0)),
        "std/encoding::encode_base64" => format!("    return kr_base64_encode({}, false);", view(0)),
        "std/encoding::encode_base64_url" => format!("    return kr_base64_encode({}, true);", view(0)),
        "std/encoding::decode_hex" => decoded(&format!("kr_hex_decode(v{}, &_out)", p(0))),
        "std/encoding::decode_base64" => decoded(&format!("kr_base64_decode(v{}, false, &_out)", p(0))),
        "std/encoding::decode_base64_url" => decoded(&format!("kr_base64_decode(v{}, true, &_out)", p(0))),
        "std/hash::sha256" => format!("    {ret_ct} _hash;\n    kr_sha256({}, _hash.data);\n    return _hash;", view(0)),
        "std/hash::hmac_sha256" => format!(
            "    {ret_ct} _hash;\n    kr_hmac_sha256({}, {}, _hash.data);\n    return _hash;",
            view(0),
            view(1)
        ),
        "std/hash::sha256_hex" => format!(
            "\
    uint8_t _hash[32];
    kr_sha256({}, _hash);
    return kr_hex_encode((KrStrView){{ _hash, sizeof(_hash) }});",
            view(0)
        ),
        "std/hash::Sha256.update" => {
            let hash = p(0);
            let data = view(1);
            format!("    kr_sha256_add(v{hash}->f_state.data, &v{hash}->f_size, v{hash}->f_block.data, {data});")
        }
        "std/hash::Sha256.finish" => format!(
            "\
    {ret_ct} _hash;
    kr_sha256_finish(v{0}->f_state.data, v{0}->f_size, v{0}->f_block.data, _hash.data);
    return _hash;",
            p(0)
        ),
        _ => return None,
    })
}

/// Two `&[u8]` as two arguments for the runtime.
fn two_texts(first: usize, rest: usize) -> String {
    format!("(KrStrView){{ v{first}.data, v{first}.len }}, (KrStrView){{ v{rest}.data, v{rest}.len }}")
}

/// Reads from the open file or connection `v{from}` to the end of the list `v{to}`: `call` adds the bytes to `_tmp` and
/// writes their number to `_got`.
fn read_piece(ret_ct: &str, from: usize, to: usize, size: &str, call: &str) -> String {
    format!(
        "\
    {ret_ct} _res;
    if (v{from}->f_fd < 0) {{
        _res.is_ok = false;
        _res.u.err = kr_err_text(EBADF);
        return _res;
    }}
    KrStr _tmp = {{ v{to}->data, v{to}->len, v{to}->cap }};
    {size} _got = 0;
    int _err = {call};
    v{to}->data = _tmp.ptr;
    v{to}->len = _tmp.len;
    v{to}->cap = _tmp.cap;
    if (_err != 0) {{
        _res.is_ok = false;
        _res.u.err = kr_err_text(_err);
        return _res;
    }}
    _res.is_ok = true;
    _res.u.ok = _got;
    return _res;"
    )
}

fn fallible_out(ret_ct: &str, call: &str, ok: &str) -> String {
    format!(
        "\
    {ret_ct} _res;
    KrStr _out = {{ NULL, 0, 0 }};
    int _err = {call};
    if (_err != 0) {{
        kr_str_drop(&_out);
        _res.is_ok = false;
        _res.u.err = kr_err_text(_err);
        return _res;
    }}
    _res.is_ok = true;
    _res.u.ok = {ok};
    return _res;"
    )
}

/// The C name of a struct or enum. The extra `G` keeps escaped names apart from ordinary ones:
/// `Stack[i64]` can't clash with a struct called `Stack_Li64_R`.
fn c_type_name(kind: &str, name: &str) -> String {
    if needs_escape(name) {
        format!("{kind}G_{}", escape(name))
    } else {
        format!("{kind}_{name}")
    }
}

/// How a struct or enum appears inside a longer C name, such as the one of a list of them.
fn mangled_type(kind: &str, name: &str) -> String {
    if needs_escape(name) {
        let name = escape(name);
        format!("{kind}{}_{name}", name.len())
    } else {
        format!("{kind}_{name}")
    }
}

/// Checked integer arithmetic helpers emitted when overflow checking is enabled.
const CHECKED_INT_HELPERS: &str = "
#define KR_DEFINE_INT_OVF_ADD_SUB(SUF, T) \\
KR_UNUSED static inline T kr_add_##SUF(T a, T b, const KrAt* at) { \\
    T out; \\
    if (KR_UNLIKELY(__builtin_add_overflow(a, b, &out))) kr_panic_at(\"integer overflow\", at); \\
    return out; \\
} \\
KR_UNUSED static inline T kr_sub_##SUF(T a, T b, const KrAt* at) { \\
    T out; \\
    if (KR_UNLIKELY(__builtin_sub_overflow(a, b, &out))) kr_panic_at(\"integer overflow\", at); \\
    return out; \\
}

#define KR_DEFINE_INT_OVF(SUF, T) \\
KR_DEFINE_INT_OVF_ADD_SUB(SUF, T) \\
KR_UNUSED static inline T kr_mul_##SUF(T a, T b, const KrAt* at) { \\
    T out; \\
    if (KR_UNLIKELY(__builtin_mul_overflow(a, b, &out))) kr_panic_at(\"integer overflow\", at); \\
    return out; \\
}

#define KR_DEFINE_SIGNED_NEG_OVF(SUF, T) \\
KR_UNUSED static inline T kr_neg_##SUF(T a, const KrAt* at) { \\
    T out; \\
    if (KR_UNLIKELY(__builtin_sub_overflow((T)0, a, &out))) kr_panic_at(\"integer overflow\", at); \\
    return out; \\
}

KR_DEFINE_INT_OVF(i8, int8_t)
KR_DEFINE_INT_OVF(i16, int16_t)
KR_DEFINE_INT_OVF(i32, int32_t)
KR_DEFINE_INT_OVF(i64, int64_t)
KR_DEFINE_INT_OVF(isize, ptrdiff_t)
KR_DEFINE_INT_OVF_ADD_SUB(i128, kr_i128)
KR_UNUSED static inline kr_i128 kr_mul_i128(kr_i128 a, kr_i128 b, const KrAt* at) {
    kr_i128 out;
    if (KR_UNLIKELY(kr_mul_ovf_i128(a, b, &out))) kr_panic_at(\"integer overflow\", at);
    return out;
}
KR_DEFINE_INT_OVF(u8, uint8_t)
KR_DEFINE_INT_OVF(u16, uint16_t)
KR_DEFINE_INT_OVF(u32, uint32_t)
KR_DEFINE_INT_OVF(u64, uint64_t)
KR_DEFINE_INT_OVF(usize, size_t)
KR_DEFINE_INT_OVF_ADD_SUB(u128, kr_u128)
KR_UNUSED static inline kr_u128 kr_mul_u128(kr_u128 a, kr_u128 b, const KrAt* at) {
    kr_u128 out;
    if (KR_UNLIKELY(kr_mul_ovf_u128(a, b, &out))) kr_panic_at(\"integer overflow\", at);
    return out;
}

KR_DEFINE_SIGNED_NEG_OVF(i8, int8_t)
KR_DEFINE_SIGNED_NEG_OVF(i16, int16_t)
KR_DEFINE_SIGNED_NEG_OVF(i32, int32_t)
KR_DEFINE_SIGNED_NEG_OVF(i64, int64_t)
KR_DEFINE_SIGNED_NEG_OVF(isize, ptrdiff_t)
KR_DEFINE_SIGNED_NEG_OVF(i128, kr_i128)

/* A negative number of bits becomes a very large one here. */
KR_UNUSED static inline unsigned kr_shift(uint64_t bits, unsigned last, const KrAt* at) {
    if (KR_UNLIKELY(bits > last)) kr_panic_at(\"shift by too many bits, or by a negative number\", at);
    return (unsigned)bits;
}
KR_UNUSED static inline unsigned kr_shift_wide(kr_u128 bits, const KrAt* at) {
    if (KR_UNLIKELY(bits > 127u)) kr_panic_at(\"shift by too many bits, or by a negative number\", at);
    return (unsigned)bits;
}

#undef KR_DEFINE_INT_OVF_ADD_SUB
#undef KR_DEFINE_INT_OVF
#undef KR_DEFINE_SIGNED_NEG_OVF
";

/// What the functions that show a value are made of. They add it to the text `to`. If that text is going to be
/// printed, they write it out and empty it whenever it is long, so that a large value never is in memory as a text.
pub(crate) static SHOW_HELPERS: &str = r#"
#define KR_SHOW_MOST 65536u

/* Writes this part of a line, and empties it. Nothing waits or prints until the end of the line, so the thread stays the
   same, and `kr_print_text` gives the output back. */
KR_UNUSED KR_NOINLINE static void kr_show_out(KrStr* to) {
    struct iovec part = {to->ptr, to->len};
    to->len = 0;
    int err = kr_line_out(&part, 1, false);
    if (err != 0) kr_out_failed(err);
}

KR_UNUSED static inline void kr_show_room(KrStr* to, bool prints) {
    if (prints && KR_UNLIKELY(to->len >= KR_SHOW_MOST)) kr_show_out(to);
}

/* A line that a task makes, and the one that it was making when it began this one: a function that shows a value can print. */
typedef struct KrShown {
    KrStr* text;
    struct KrShown* outer;
} KrShown;

/* The last one of this task, or NULL. */
#if defined(KR_CLEANS_UP)
KR_CRASH_LINK KrShown** kr_shown_here(void); /* in KRAKEN_SYNC_H */
#else
static _Thread_local KrShown* kr_shown;
static inline KrShown** kr_shown_here(void) { return &kr_shown; }
#endif

/* A line that is printed gets this much room at once. */
KR_UNUSED KR_NOINLINE static void kr_show_start(KrShown* shown, KrStr* to) {
    KrShown** here = kr_shown_here();
    *shown = (KrShown){to, *here};
    *here = shown;
    kr_text_reserve(to, 256u);
}

KR_UNUSED KR_NOINLINE static void kr_show_end(const KrShown* shown) { *kr_shown_here() = shown->outer; }

KR_UNUSED KR_COLD KR_NOINLINE static bool kr_show_is_open(void) { return *kr_shown_here() != NULL; }

/* The task crashes. The next line starts on a line of its own. */
KR_COLD KR_NOINLINE static void kr_show_cut(void) {
    KrShown** here = kr_shown_here();
    KrShown* shown = *here;
    *here = NULL;
    for (; shown != NULL; shown = shown->outer) {
        struct iovec parts[2] = {{shown->text->ptr, shown->text->len}, {(char[]){'\n'}, 1}};
        if (shown->text->len > 0 || kr_line.holds || kr_writers_in_line()) (void)kr_line_out(parts, 2, true);
    }
}

/* Adds a text that is known when the program is built. A program has many of these, so its code isn't in each place. */
KR_UNUSED KR_NOINLINE static void kr_show_text(KrStr* to, const char* text, size_t len, bool prints) {
    kr_show_room(to, prints);
    kr_text_add(to, (KrStrView){(const uint8_t*)text, len});
}

KR_UNUSED static void kr_show_str(KrStr* to, KrStrView s, bool prints) {
    if (prints && KR_UNLIKELY(to->len + s.len > KR_SHOW_MOST)) {
        struct iovec parts[2] = {{to->ptr, to->len}, {(uint8_t*)(uintptr_t)s.ptr, s.len}};
        to->len = 0;
        int err = kr_line_out(parts, 2, false);
        if (err != 0) kr_out_failed(err);
        return;
    }
    kr_text_add(to, s);
}

/* Shows the text that a value made of itself. `f"{value}"` is this text, so it takes it over, and only makes a copy if that
 * needs less memory. A copy has room for the text and for no more, but for at least 16 bytes. */
KR_UNUSED static inline void kr_show_own(KrStr* to, KrStr text, bool prints) {
    size_t copy = text.len < 16u ? 16u : text.len;
    if (!prints && to->ptr == NULL && text.len > 0 && text.cap <= copy) {
        *to = text;
        return;
    }
    kr_show_str(to, kr_str_as_view(&text), prints);
    kr_str_drop(&text);
}

/* What stands in the text for a character that can't be there as it is, or NULL. */
KR_UNUSED static inline const char* kr_show_escape(uint32_t c, char quote) {
    if (KR_LIKELY(c > '\\' || (c >= ' ' && c != '\\' && c != (uint8_t)quote))) return NULL;
    switch (c) {
        case '"': return "\\\"";
        case '\'': return "\\'";
        case '\\': return "\\\\";
        case '\n': return "\\n";
        case '\r': return "\\r";
        case '\t': return "\\t";
        case '\0': return "\\0";
        default: return NULL;
    }
}

/* Texts inside of other values have quotes. */
KR_UNUSED static void kr_show_quoted(KrStr* to, KrStrView s, bool prints) {
    kr_text_add_char(to, '"');
    size_t from = 0;
    for (size_t i = 0; i < s.len; i++) {
        const char* instead = kr_show_escape(s.ptr[i], '"');
        if (KR_LIKELY(instead == NULL)) continue;
        kr_show_str(to, (KrStrView){s.ptr + from, i - from}, prints);
        kr_text_add(to, (KrStrView){(const uint8_t*)instead, 2});
        kr_show_room(to, prints);
        from = i + 1;
    }
    if (from < s.len) kr_show_str(to, (KrStrView){s.ptr + from, s.len - from}, prints);
    kr_text_add_char(to, '"');
}

KR_UNUSED static void kr_show_quoted_char(KrStr* to, uint32_t c) {
    const char* instead = kr_show_escape(c, '\'');
    kr_text_add_char(to, '\'');
    if (instead != NULL) kr_text_add(to, (KrStrView){(const uint8_t*)instead, 2});
    else kr_text_add_char(to, c);
    kr_text_add_char(to, '\'');
}
"#;

/// Reads the character that starts at `*pos`, and moves `*pos` to the byte after it. Text is always
/// valid UTF-8. Even so, this never reads past the end of it.
const TEXT_NEXT: &str = "KR_UNUSED KR_INLINE bool kr_text_next(KrStrView s, size_t* pos, uint32_t* ch) {
    if (*pos >= s.len) return false;
    uint32_t c = s.ptr[(*pos)++];
    if (c >= 0x80u) {
        size_t more = c >= 0xF0u ? 3u : c >= 0xE0u ? 2u : 1u;
        c &= 0x3Fu >> more;
        for (; more > 0 && *pos < s.len; more--) c = (c << 6) | (s.ptr[(*pos)++] & 0x3Fu);
    }
    *ch = c;
    return true;
}
";

/// Reads the next line starting at `*pos` (stripping `\n` and optional preceding `\r`) without
/// allocating a `[&str]` list.
const LINES_NEXT: &str = "KR_UNUSED static inline bool kr_lines_next(KrStrView s, size_t* pos, KrStrView* line) {
    size_t start = *pos;
    if (start >= s.len) return false;
    const uint8_t* p = s.ptr + start;
    const uint8_t* nl = (const uint8_t*)memchr(p, '\\n', s.len - start);
    size_t end;
    if (nl != NULL) {
        end = (size_t)(nl - s.ptr);
        *pos = end + 1u;
    } else {
        end = s.len;
        *pos = s.len;
    }
    if (end > start && s.ptr[end - 1u] == '\\r') end--;
    line->ptr = p;
    line->len = end - start;
    return true;
}
";

/// Counts the lines of a text without looking for each one, which would take a call for every line. There is one line for each
/// `\n`, and one more if something comes after the last `\n`.
const LINES_LEN: &str = "/* The number of line breaks in eight bytes. */
KR_UNUSED static inline size_t kr_breaks_in_8(uint64_t bytes) {
    const uint64_t low = 0x7F7F7F7F7F7F7F7Fu, one = 0x0101010101010101u;
    bytes ^= one * '\\n';
    uint64_t others = ((bytes & low) + low) | bytes | low; /* all bits, but not the highest one of a line break */
    return (size_t)(((~others >> 7) * one) >> 56);
}
KR_UNUSED KR_NOINLINE static size_t kr_lines_len(KrStrView s) {
    typedef uint8_t Sixteen __attribute__((vector_size(16)));
    const uint8_t* p = s.ptr;
    size_t len = s.len;
    if (len == 0) return 0;
    size_t n = p[len - 1u] != '\\n';
    if (len < 4u) { /* up to 15 bytes go into one or two numbers, and it doesn't matter if a byte is put in twice */
        uint64_t bytes = p[0] | (uint64_t)p[len / 2u] << (len / 2u * 8u) | (uint64_t)p[len - 1u] << ((len - 1u) * 8u);
        return n + kr_breaks_in_8(bytes);
    }
    if (len < 8u) {
        uint32_t first, last;
        memcpy(&first, p, 4);
        memcpy(&last, p + len - 4u, 4);
        return n + kr_breaks_in_8(first | (uint64_t)last << ((len - 4u) * 8u));
    }
    if (len < 16u) {
        uint64_t first, last;
        memcpy(&first, p, 8);
        memcpy(&last, p + len - 8u, 8);
        return n + kr_breaks_in_8(first) + kr_breaks_in_8(last >> 8u >> ((15u - len) * 8u));
    }
    size_t left = len;
    while (left > 0) { /* a byte of `sum` can count to 255 */
        Sixteen sum = {0}, more = {0}, bytes, next;
        for (size_t rounds = 0; left >= 32u && rounds < 126u; rounds++, p += 32, left -= 32u) { /* two sums are twice as fast */
            memcpy(&bytes, p, 16);
            memcpy(&next, p + 16, 16);
            sum -= (Sixteen)(bytes == '\\n');
            more -= (Sixteen)(next == '\\n');
        }
        sum += more; /* at most 252 */
        for (size_t rounds = 0; left >= 16u && rounds < 2u; rounds++, p += 16, left -= 16u) {
            memcpy(&bytes, p, 16);
            sum -= (Sixteen)(bytes == '\\n');
        }
        if (left < 16u) { /* the last sixteen bytes again, but only what wasn't counted yet */
            const Sixteen number = {0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15};
            memcpy(&bytes, s.ptr + len - 16u, 16);
            sum -= (Sixteen)(bytes == '\\n') & (Sixteen)(number >= (uint8_t)(16u - left));
            left = 0;
        }
        uint64_t half[2];
        memcpy(half, &sum, 16);
        const uint64_t even = 0x00FF00FF00FF00FFu;
        uint64_t pairs = (half[0] & even) + (half[0] >> 8 & even) + (half[1] & even) + (half[1] >> 8 & even);
        n += (size_t)((pairs * 0x0001000100010001u) >> 48);
    }
    return n;
}
";

/// Counts the parts of a text or finds one of them, for `text.split(..).len()`, `text.lines()[0]` and so on.
/// `clang -O3` can work for more than 20 minutes on a function with a few calls of these for fixed texts, if it is allowed to
/// put their loops into it. So it isn't.
fn parts_helper(of_lines: bool, counts: bool) -> String {
    let (kind, separator, next) = match of_lines {
        true => ("lines", "", "kr_lines_next(s, &pos, &part)"),
        false => ("split", ", KrStrView separator", "kr_split_part(s, separator, &pos, &part)"),
    };
    if of_lines && counts {
        return LINES_LEN.to_string();
    }
    let start = "    size_t pos = 0, n = 0;\n    KrStrView part = {NULL, 0};\n";
    if counts {
        return format!(
            "KR_UNUSED KR_NOINLINE static size_t kr_{kind}_len(KrStrView s{separator}) {{\n{start}    while ({next}) n++;\n    return n;\n}}\n"
        );
    }
    format!(
        "KR_UNUSED KR_NOINLINE static KrStrView kr_{kind}_at(KrStrView s{separator}, size_t index, const KrAt* at) {{\n{start}\
         \x20   while ({next}) if (n++ == index) return part;\n    kr_panic_oob(index, n, at);\n}}\n"
    )
}

/// Whether this is a list of `&[u8]`, such as the parts of `bytes.split(",")`.
fn has_bytes(ty: &Type) -> bool {
    matches!(ty, Type::List(item) if **item == bytes_view())
}

/// The parts point into `s`, never into `separator`.
const TEXT_SPLIT: &str = "KR_UNUSED static KrList_strview kr_strview_split(KrStrView s, KrStrView separator) {
    KrList_strview out = kr_list_strview_new();
    KrSplit parts = kr_text_split(s, separator);
    KrStrView part;
    while (kr_split_next(&parts, &part)) kr_list_strview_push(&out, part);
    return out;
}
";

const TEXT_SPLIT_EXTERN: &str = "KrList_strview kr_strview_split(KrStrView s, KrStrView separator) {
    KrList_strview out = kr_list_strview_new();
    KrSplit parts = kr_text_split(s, separator);
    KrStrView part;
    while (kr_split_next(&parts, &part)) kr_list_strview_push(&out, part);
    return out;
}
";

/// The place of the first item, for C. Some functions there take no null, also if there are no items.
const C_ITEMS: &str = "KR_UNUSED static inline void* kr_c_items(const void* items) {
    static _Alignas(16) char none[16];
    return items ? (void*)items : none;
}
";

/// The name of a function in C, for the linker. On macOS, each has a `_` in front of it.
const C_NAMES: &str = "#define KR_C_TEXT(x) #x
#define KR_C_START(x) KR_C_TEXT(x)
#define KR_C_NAME(name) __asm__(KR_C_START(__USER_LABEL_PREFIX__) name)
";

/// What the name of a C function ends in if the address of a value goes to it, and not one of a copy.
const IN_PLACE: &str = "_in_place";

/// The local that an instruction writes, if that is all it does.
fn copy(inst: &IrInst) -> Option<LocalId> {
    match inst {
        IrInst::LoadPlace { dst, .. } | IrInst::CopyLocal { dst, .. } | IrInst::CloneVal { dst, .. } => Some(*dst),
        _ => None,
    }
}

/// What the name of a C function ends in if it gets the address for its result like a first argument.
const INTO: &str = "_into";

/// The end of the name of the version of a function that gets `restrict` pointers to the items of its parameters.
pub const NOALIAS: &str = "__noalias";

/// The largest struct that is better in registers, field by field, if the program changes a field.
const MOST_IN_FIELDS: usize = 128;

/// The largest struct that is copied in pieces.
const MOST_IN_PIECES: usize = if cfg!(target_os = "macos") { 1024 } else { 512 };

/// The largest struct that is copied as fast from and to any place in memory.
const MOST_ANYWHERE: usize = 256;

const C_PIECES: &str = "typedef uint64_t KrPiece2x8 __attribute__((vector_size(16), aligned(1), may_alias));
typedef uint32_t KrPiece4x4 __attribute__((vector_size(16), aligned(1), may_alias));
typedef uint32_t KrPiece2x4 __attribute__((vector_size(8), aligned(1), may_alias));
typedef uint64_t KrPiece8 __attribute__((aligned(1), may_alias));
typedef uint32_t KrPiece4 __attribute__((aligned(1), may_alias));
typedef uint8_t KrPiece1 __attribute__((may_alias));
#define KR_PIECE(type, at) *(type*)((char*)to + at) = *(type const*)((char const*)from + at);
";

/// C could have written any number into a `bool`. This makes it 0 or 1. In a list, there is nothing to do most of the time,
/// so it only reads.
const C_BOOLS: &str = "KR_UNUSED static inline void kr_c_bool_at(void* at) {
    uint8_t* byte = (uint8_t*)at;
    /* Several threads of C can use the same one, so it is only written if it is wrong. */
    if (KR_UNLIKELY(*byte > 1)) *byte = 1;
}
KR_UNUSED static inline void kr_c_bools(void* items, size_t len) {
    uint8_t* bytes = (uint8_t*)items;
    uint8_t all = 0;
    for (size_t i = 0; i < len; i++) all |= bytes[i];
    if (KR_UNLIKELY(all > 1)) {
        for (size_t i = 0; i < len; i++) if (bytes[i] > 1) bytes[i] = 1;
    }
}
";

/// In a program with tasks where C calls something: the task that keeps its thread until C is done, and its worker. See
/// callbacks.h.
const CALLED_BY_C: &str = "#define KR_CALLED_BY_C 1
typedef struct KrHeld { void* worker; void* task; } KrHeld;
";
const HOLDS: &str = "KR_CRASH_LINK KR_CALM KrHeld kr_c_hold(void);
KR_CRASH_LINK KR_CALM void kr_c_let_go(KrHeld held);
";

/// In a function that C calls. A panic goes up through the functions, and the ones of C aren't made for that: a lock would
/// stay locked, or a list half sorted. So the program ends as soon as it comes to `left`, which is still false then.
const C_EDGE: &str = "KR_UNUSED KR_NOINLINE KR_COLD KR_CALM static void kr_c_stop(void) {
    fputs(\"C called this function, so the whole program ends\\n\", stderr);
    kr_writers_crash(false);
    abort();
}
KR_UNUSED static inline void kr_c_edge(const bool* left) {
    if (!*left) kr_c_stop();
}
";

/// The C name of a Kraken function. `User.rename` becomes `kr_m4_User_rename`: the length of the
/// type's name keeps `A_b.c` and `A.b_c` apart.
pub(crate) fn c_fn_name(name: &str) -> String {
    if let Some(idx) = name.strip_prefix("test#") {
        return format!("kr_test_{idx}");
    }
    // `closure 1 in main` has spaces.
    if needs_escape(name) || name.contains(' ') {
        return format!("kr_g_{}", escape(name));
    }
    match name.split_once('.') {
        Some((owner, method)) => format!("kr_m{}_{owner}_{method}", owner.len()),
        None => format!("kr_fn_{name}"),
    }
}

fn c_const_name(name: &str) -> String {
    if needs_escape(name) {
        format!("kr_cg_{}", escape(name))
    } else {
        format!("kr_c_{name}")
    }
}

fn is_zero_const_val(val: &ConstVal) -> bool {
    match val {
        ConstVal::Int(0, false, _) => true,
        ConstVal::Float(v, _) => *v == 0.0 && !v.is_sign_negative(),
        ConstVal::Char('\0') => true,
        ConstVal::Bool(false) => true,
        ConstVal::Array { elems, .. } => elems.iter().all(is_zero_const_val),
        ConstVal::ArrayRepeat { elem, len, .. } => *len == 0 || is_zero_const_val(elem),
        _ => false,
    }
}

fn emit_zero_const_init(ty: &Type) -> String {
    match ty {
        Type::Bool => "false".into(),
        Type::Array(_, 0) => "{ 0 }".into(),
        Type::Array(inner, _) => format!("{{ {{ {} }} }}", emit_zero_const_init(inner)),
        _ => "0".into(),
    }
}

/// Numbers that may not fit into a `size_t`.
fn is_wide(ty: &Type) -> bool {
    matches!(ty, Type::Int(IntType::I128 | IntType::U128))
}

/// Numbers that can be negative, and that a `size_t` still shows then. Of a wider one, only the lower half is left.
fn can_be_negative(ty: &Type) -> bool {
    matches!(ty, Type::Int(int) if int.is_signed() && int.bits() <= 64)
}

fn emit_index_to_size_t(ty: &Type, id: LocalId) -> String {
    match is_wide(ty) {
        // A negative number also has something in its upper half. This one question is faster than two comparisons.
        true => format!("(KR_UNLIKELY((kr_u128)v{id} >> 64 != 0) ? SIZE_MAX : (size_t)v{id})"),
        false => format!("(size_t)v{id}"),
    }
}

/// How many items an integer stands for. A negative number is none, and one that is too large for `size_t` is the
/// largest one, which is never possible.
fn count_to_size_t(ty: &Type, id: LocalId) -> String {
    match ty {
        Type::Int(int) if int.is_signed() => format!("(v{id} < 0 ? (size_t)0 : {})", emit_index_to_size_t(ty, id)),
        _ => emit_index_to_size_t(ty, id),
    }
}

/// Returns `(same_width_unsigned, arith_unsigned)` C types for an integer type.
/// Narrow types (`i8`, `i16`, `u8`, `u16`) use `unsigned int` for arithmetic so C integer
/// promotion never promotes operands to signed `int` and risks signed-overflow UB.
fn int_unsigned_types(it: IntType) -> (&'static str, &'static str) {
    match it {
        IntType::I8 | IntType::U8 => ("uint8_t", "unsigned int"),
        IntType::I16 | IntType::U16 => ("uint16_t", "unsigned int"),
        IntType::I32 | IntType::U32 => ("uint32_t", "uint32_t"),
        IntType::I64 | IntType::U64 => ("uint64_t", "uint64_t"),
        IntType::Isize | IntType::Usize => ("size_t", "size_t"),
        IntType::I128 | IntType::U128 => ("kr_u128", "kr_u128"),
    }
}

/// How many bits of `v` are set, or how many zeros it begins or ends with, in C. The built-in functions for the zeros
/// have no result for 0, where all bits are zeros.
fn bit_count(op: IntUnaryOp, it: IntType, v: &str) -> String {
    let (unsigned, _) = int_unsigned_types(it);
    let bits = it.bits();
    if bits == 128 {
        let (high, low) = (format!("(uint64_t)((kr_u128){v} >> 64)"), format!("(uint64_t){v}"));
        return match op {
            IntUnaryOp::LeadingZeros => format!(
                "{high} != 0 ? __builtin_clzll({high}) : {low} != 0 ? 64 + __builtin_clzll({low}) : 128"
            ),
            IntUnaryOp::TrailingZeros => format!(
                "{low} != 0 ? __builtin_ctzll({low}) : 64 + ({high} != 0 ? __builtin_ctzll({high}) : 64)"
            ),
            _ => format!("KR_COUNT_ONES_128({v})"),
        };
    }
    let (wide, room, end) = if bits == 64 { ("uint64_t", 64, "ll") } else { ("uint32_t", 32, "") };
    let value = format!("({wide})({unsigned}){v}");
    match op {
        IntUnaryOp::LeadingZeros => format!("{v} == 0 ? {bits} : __builtin_clz{end}({value}) - {}", room - bits),
        IntUnaryOp::TrailingZeros => format!("{v} == 0 ? {bits} : __builtin_ctz{end}({value})"),
        _ => format!("__builtin_popcount{end}({value})"),
    }
}

fn int_bounds(it: IntType) -> (&'static str, &'static str) {
    match it {
        IntType::I8 => ("INT8_MIN", "INT8_MAX"),
        IntType::I16 => ("INT16_MIN", "INT16_MAX"),
        IntType::I32 => ("INT32_MIN", "INT32_MAX"),
        IntType::I64 => ("INT64_MIN", "INT64_MAX"),
        IntType::I128 => ("KR_I128_MIN", "KR_I128_MAX"),
        IntType::Isize => ("PTRDIFF_MIN", "PTRDIFF_MAX"),
        IntType::U8 => ("0", "UINT8_MAX"),
        IntType::U16 => ("0", "UINT16_MAX"),
        IntType::U32 => ("0", "UINT32_MAX"),
        IntType::U64 => ("0", "UINT64_MAX"),
        IntType::U128 => ("0", "KR_U128_MAX"),
        IntType::Usize => ("0", "SIZE_MAX"),
    }
}

/// Whether `cond`, at the end of `bb`, says that a `checked_add`, `checked_sub` or `checked_mul` right before had room for its
/// result. That is nearly always so. If clang knows it, it makes a jump, and the next step of a loop doesn't wait for the
/// check. Rust does the same.
fn asks_for_overflow(bb: &IrBlock, cond: LocalId) -> bool {
    let mut before = bb.insts.iter().rev();
    let Some(IrInst::IsSome { dst, opt, .. }) = before.next() else { return false };
    *dst == cond
        && before.any(|inst| {
            matches!(inst, IrInst::IntMath { dst, op: IntMathOp::CheckedAdd | IntMathOp::CheckedSub | IntMathOp::CheckedMul, .. } if dst == opt)
        })
}

fn int_overflow_call(op: IntMathOp, ty: IntType, left: LocalId, right: LocalId) -> String {
    match op {
        IntMathOp::CheckedAdd | IntMathOp::SaturatingAdd => {
            format!("__builtin_add_overflow(v{left}, v{right}, &_r)")
        }
        IntMathOp::CheckedSub | IntMathOp::SaturatingSub => {
            format!("__builtin_sub_overflow(v{left}, v{right}, &_r)")
        }
        IntMathOp::CheckedMul | IntMathOp::SaturatingMul => match ty {
            IntType::I128 => format!("kr_mul_ovf_i128(v{left}, v{right}, &_r)"),
            IntType::U128 => format!("kr_mul_ovf_u128(v{left}, v{right}, &_r)"),
            _ => format!("__builtin_mul_overflow(v{left}, v{right}, &_r)"),
        },
        _ => unreachable!(),
    }
}

/// What a call of a function gives, with the error it can fail with.
fn fn_result(f: &FnType) -> Type {
    match &f.error_type {
        Some(err) => Type::Fallible {
            ok: Box::new(f.return_type.clone()),
            err: Box::new(err.clone()),
        },
        None => f.return_type.clone(),
    }
}

/// The `T` of a `&&T`.
fn behind_refs(mut ty: &Type) -> &Type {
    while let Type::Ref { inner, .. } = ty {
        ty = inner;
    }
    ty
}

/// What stands for a value that has nothing to show, such as a function. None for all others. A new kind of type has to
/// be on one of the two sides, or the compiler ends with "compiler bug" where a text shows it.
fn shown_by_name(ty: &Type) -> Option<String> {
    use Type::*;
    match ty {
        Int(_) | Float(_) | Bool | Char | Str | StrView | Ref { .. } => None,
        Struct(_) | Enum(_) | List(_) | Array(..) | Map(..) | Optional(_) => None,
        Fn(_) | CPtr { .. } | Range(_) | Fallible { .. } | Void | Never | Unknown | Error => Some(name_in_brackets(ty)),
    }
}

fn name_in_brackets(ty: &Type) -> String {
    match ty {
        Type::Fn(_) => "<fn>".to_string(),
        _ => format!("<{}>", crate::names::without_modules(&ty.to_string())),
    }
}

/// The value of the variable `id`, or the one that it points at.
fn value_behind(id: LocalId, mut ty: &Type) -> String {
    let mut value = format!("v{id}");
    while let Type::Ref { inner, .. } = ty {
        value = format!("(*{value})");
        ty = inner;
    }
    value
}

/// The `T` of a `[T]`.
fn item_of(ty: &Type) -> &Type {
    match ty {
        Type::List(item) => item,
        other => panic!("compiler bug: `{other}` is no list"),
    }
}

fn is_scalar_copy(ty: &Type) -> bool {
    matches!(
        ty,
        Type::Int(_)
            | Type::Float(_)
            | Type::Char
            | Type::Bool
            | Type::Void
            | Type::Never
            | Type::Ref { .. }
            | Type::CPtr { .. }
            | Type::Fn(_)
    )
}

/// True if two values are equal exactly when all their bytes are. Not for a `float`: `-0.0 == 0.0`.
fn is_plain(ty: &Type) -> bool {
    matches!(ty, Type::Int(_) | Type::Bool | Type::Char)
}

/// The answer for this type, which `find` has to look for only once. A type can occur in many others, and each of them in
/// many more, so that asking each time takes three times as long for each level of enums with three cases.
fn once_for_each_type(known: &RefCell<HashMap<Type, bool>>, ty: &Type, find: impl FnOnce() -> bool) -> bool {
    if !matches!(ty, Type::Struct(_) | Type::Enum(_) | Type::Optional(_)) {
        return find();
    }
    let answer = known.borrow().get(ty).copied();
    answer.unwrap_or_else(|| {
        let answer = find();
        known.borrow_mut().insert(ty.clone(), answer);
        answer
    })
}

fn needs_eq_helper(ty: &Type) -> bool {
    matches!(
        ty,
        Type::Struct(_) | Type::Enum(_) | Type::List(_) | Type::Array(_, _) | Type::Map(_, _)
    ) || matches!(ty, Type::Optional(inner) if !matches!(**inner, Type::CPtr { .. }))
}

fn display_type_name(name: &str) -> String {
    let base = name.split('[').next().unwrap_or(name);
    crate::names::without_modules(base)
}

fn str_to_view_expr(id: LocalId, is_owned: bool, is_ref: bool) -> String {
    if is_owned {
        if is_ref {
            format!("kr_str_as_view(v{id})")
        } else {
            format!("kr_str_as_view(&v{id})")
        }
    } else if is_ref {
        format!("(*v{id})")
    } else {
        format!("v{id}")
    }
}

/// The number of a `Case` in C.
fn case_number(number: i128, ty: &Type) -> String {
    match ty {
        Type::Int(IntType::U128) => emit_int_const(number as u128, false, IntType::U128),
        Type::Int(IntType::I128) => emit_int_const(number.unsigned_abs(), number < 0, IntType::I128),
        Type::Int(int) if int.is_signed() && number == i64::MIN as i128 => "INT64_MIN".to_string(),
        Type::Int(int) if !int.is_signed() => format!("{number}ULL"),
        Type::Char => format!("{number}ULL"),
        _ => format!("{number}LL"),
    }
}

fn emit_int_const(mag: u128, neg: bool, it: IntType) -> String {
    match it {
        IntType::I8 => {
            if neg && mag == 128 {
                "INT8_MIN".into()
            } else if neg {
                format!("((int8_t)-{mag})")
            } else {
                format!("((int8_t){mag})")
            }
        }
        IntType::I16 => {
            if neg && mag == 32768 {
                "INT16_MIN".into()
            } else if neg {
                format!("((int16_t)-{mag})")
            } else {
                format!("((int16_t){mag})")
            }
        }
        IntType::I32 => {
            if neg && mag == 2147483648 {
                "INT32_MIN".into()
            } else if neg {
                format!("((int32_t)-{mag}LL)")
            } else {
                format!("((int32_t){mag}LL)")
            }
        }
        IntType::I64 => {
            if neg && mag == (i64::MAX as u128) + 1 {
                "INT64_MIN".into()
            } else if neg {
                format!("((int64_t)-{mag}LL)")
            } else {
                format!("((int64_t){mag}LL)")
            }
        }
        IntType::Isize => {
            if neg && mag == (i64::MAX as u128) + 1 {
                "PTRDIFF_MIN".into()
            } else if neg {
                format!("((ptrdiff_t)-{mag}LL)")
            } else {
                format!("((ptrdiff_t){mag}LL)")
            }
        }
        IntType::I128 => {
            if neg && mag == (i128::MAX as u128) + 1 {
                "KR_I128_MIN".into()
            } else {
                let uexpr = emit_u128_literal(mag);
                if neg {
                    format!("(-(kr_i128)({uexpr}))")
                } else {
                    format!("((kr_i128)({uexpr}))")
                }
            }
        }
        IntType::U8 => format!("((uint8_t){mag}u)"),
        IntType::U16 => format!("((uint16_t){mag}u)"),
        IntType::U32 => format!("((uint32_t){mag}u)"),
        IntType::U64 => format!("((uint64_t){mag}ULL)"),
        IntType::Usize => format!("((size_t){mag}ULL)"),
        IntType::U128 => emit_u128_literal(mag),
    }
}

fn emit_u128_literal(mag: u128) -> String {
    if mag <= u64::MAX as u128 {
        format!("((kr_u128){mag}ULL)")
    } else {
        let hi = (mag >> 64) as u64;
        let lo = mag as u64;
        format!("(((kr_u128){hi}ULL << 64) | (kr_u128){lo}ULL)")
    }
}

fn emit_float_const(v: f64, ft: FloatType) -> String {
    if v.is_nan() {
        return match ft {
            FloatType::F32 => "((float)NAN)".into(),
            FloatType::F64 => "((double)NAN)".into(),
        };
    }
    if v.is_infinite() {
        let sign = if v.is_sign_negative() { "-" } else { "" };
        return match ft {
            FloatType::F32 => format!("((float){sign}INFINITY)"),
            FloatType::F64 => format!("((double){sign}INFINITY)"),
        };
    }
    let mut s = format!("{v:?}");
    if !s.contains('.') && !s.contains('e') && !s.contains('E') {
        s.push_str(".0");
    }
    match ft {
        FloatType::F32 => format!("((float){s})"),
        FloatType::F64 => s,
    }
}

fn escape_c_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        match b {
            b'\\' => out.push_str("\\\\"),
            b'"' => out.push_str("\\\""),
            b'?' => out.push_str("\\?"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            0x20..=0x7E => out.push(b as char),
            other => {
                // 3-digit octal never greedily consumes following hex digits!
                write!(out, "\\{:03o}", other).unwrap();
            }
        }
    }
    out
}

#[derive(Debug, Clone)]
struct HoistEntry {
    root_local: LocalId,
    aliases: Vec<LocalId>,
    elem_ty: Type,
    is_ref: bool,
    is_mut: bool,
    is_str: bool,
    /// C can have a pointer to the items too.
    is_shared: bool,
}

struct LoopHoistRegion {
    region: IrLoopRegion,
    entries: Vec<HoistEntry>,
}

/// What `kept_blocks` asks about the function `f`.
struct BlocksIn<'w, 'a> {
    writer: &'w CGenerator<'a>,
    f: &'w IrFunction,
    /// The blocks of loops that are functions of their own in C.
    elsewhere: HashSet<BlockId>,
}

impl Blocks for BlocksIn<'_, '_> {
    fn taken_by(&self, inst: &IrInst) -> Option<Type> {
        match inst {
            IrInst::UnwrapSome { opt_ty: Type::Optional(inner), .. } => {
                self.writer.registry.is_boxed_optional(inner).then(|| (**inner).clone())
            }
            IrInst::EnumField { enum_name, variant_idx, field_idx, borrow_field: false, .. } => {
                self.writer.boxed_field(enum_name, *variant_idx, *field_idx).cloned()
            }
            _ => None,
        }
    }

    fn needed_by(&self, inst: &IrInst) -> Vec<(usize, Type)> {
        match inst {
            IrInst::MakeSome { opt_ty: Type::Optional(inner), .. } if self.writer.registry.is_boxed_optional(inner) => {
                vec![(0, (**inner).clone())]
            }
            IrInst::MakeEnum { enum_name, variant_idx, fields, .. } => {
                let boxed = |field| Some((field, self.writer.boxed_field(enum_name, *variant_idx, field)?.clone()));
                (0..fields.len()).filter_map(boxed).collect()
            }
            _ => Vec::new(),
        }
    }

    fn is_left_out(&self, place: (BlockId, usize)) -> bool {
        self.writer.func.active_drop_actions.get(&place) == Some(&DropAction::Skip)
    }

    fn is_elsewhere(&self, block: BlockId) -> bool {
        self.elsewhere.contains(&block)
    }

    fn can_crash(&self, inst: &IrInst) -> bool {
        self.writer.crashes.as_ref().is_some_and(|crashes| crashes.can_crash(self.f, inst))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DropAction {
    Skip,
    DropUnconditional,
}

struct FnFoldPlan {
    foldable_insts: HashMap<BlockId, HashSet<usize>>,
    folded_locals: HashSet<LocalId>,
    fn_const_locals: HashMap<LocalId, IrConst>,
    fn_const_ints: HashMap<LocalId, (u128, bool, IntType)>,
}

fn record_term_labels(
    term: &IrTerm,
    next_bb: Option<BlockId>,
    exit_bb: Option<BlockId>,
    labels: &mut HashSet<BlockId>,
) {
    let is_fallthrough = |bb: BlockId| exit_bb != Some(bb) && Some(bb) == next_bb;
    let mut need = |bb: BlockId| {
        if exit_bb != Some(bb) {
            labels.insert(bb);
        }
    };
    match term {
        IrTerm::Jump(bb) => {
            if !is_fallthrough(*bb) {
                need(*bb);
            }
        }
        IrTerm::Branch {
            then_bb, else_bb, ..
        } => {
            if then_bb == else_bb {
                if !is_fallthrough(*then_bb) {
                    need(*then_bb);
                }
            } else if is_fallthrough(*else_bb) {
                need(*then_bb);
            } else if is_fallthrough(*then_bb) {
                need(*else_bb);
            } else {
                need(*then_bb);
                need(*else_bb);
            }
        }
        IrTerm::BranchLikely {
            then_bb, else_bb, ..
        } => {
            if is_fallthrough(*else_bb) {
                need(*then_bb);
            } else {
                need(*then_bb);
                need(*else_bb);
            }
        }
        IrTerm::SwitchTag {
            cases, default_bb, ..
        } => {
            for (_, bb) in cases {
                need(*bb);
            }
            if !is_fallthrough(*default_bb) {
                need(*default_bb);
            }
        }
        IrTerm::Return(_) | IrTerm::Unreachable => {}
    }
}

fn analyze_pure_drop_flags(
    f: &IrFunction,
    targeted_bbs: &HashSet<BlockId>,
    param_ids: &HashSet<LocalId>,
    addr_taken: &HashSet<LocalId>,
    loop_outlines: &[Option<LoopOutlinePlan>],
    guarded: &HashSet<LocalId>,
) -> (HashMap<(BlockId, usize), DropAction>, HashSet<LocalId>) {
    let n = f.locals.len();
    let mut is_pure_flag = vec![false; n];
    for loc in &f.locals {
        if loc.ty == Type::Bool
            && !param_ids.contains(&loc.id)
            && !addr_taken.contains(&loc.id)
            && !guarded.contains(&loc.id)
        {
            is_pure_flag[loc.id] = true;
        }
    }
    for outline in loop_outlines.iter().flatten() {
        for &id in &outline.live_ins {
            is_pure_flag[id] = false;
        }
        for &id in &outline.live_outs {
            is_pure_flag[id] = false;
        }
        for &id in &outline.local_vars {
            is_pure_flag[id] = false;
        }
    }

    let mut flag_drop_blocks: Vec<HashSet<BlockId>> = vec![HashSet::new(); n];
    for bb in &f.blocks {
        if bb.id != 0 && !targeted_bbs.contains(&bb.id) {
            continue;
        }
        for inst in &bb.insts {
            match inst {
                IrInst::SetFlag { .. } => {}
                IrInst::Drop { local, flag } => {
                    is_pure_flag[*local] = false;
                    if let Some(fl) = flag {
                        flag_drop_blocks[*fl].insert(bb.id);
                    }
                }
                other => {
                    visit_inst_defs(other, &mut |id| is_pure_flag[id] = false);
                    visit_inst_reads(other, &mut |id| is_pure_flag[id] = false);
                }
            }
        }
        visit_term_reads(&bb.term, &mut |id| is_pure_flag[id] = false);
    }

    let mut actions: HashMap<(BlockId, usize), DropAction> = HashMap::new();
    for bb in &f.blocks {
        if bb.id != 0 && !targeted_bbs.contains(&bb.id) {
            continue;
        }
        let mut known: HashMap<LocalId, bool> = HashMap::new();
        let mut last_set_idx: HashMap<LocalId, usize> = HashMap::new();
        for (ii, inst) in bb.insts.iter().enumerate() {
            match inst {
                IrInst::SetFlag { flag, active } if is_pure_flag[*flag] => {
                    if let Some(prev) = last_set_idx.insert(*flag, ii) {
                        actions.insert((bb.id, prev), DropAction::Skip);
                    }
                    known.insert(*flag, *active);
                }
                IrInst::Drop {
                    flag: Some(fl), ..
                } if is_pure_flag[*fl] => match known.get(fl).copied() {
                    Some(false) => {
                        actions.insert((bb.id, ii), DropAction::Skip);
                    }
                    Some(true) if flag_drop_blocks[*fl].len() == 1 => {
                        actions.insert((bb.id, ii), DropAction::DropUnconditional);
                        known.insert(*fl, false);
                    }
                    _ => {
                        last_set_idx.remove(fl);
                        known.insert(*fl, false);
                    }
                },
                _ => {}
            }
        }
    }

    let mut surviving_cond_drops = vec![0usize; n];
    for bb in &f.blocks {
        if bb.id != 0 && !targeted_bbs.contains(&bb.id) {
            continue;
        }
        for (ii, inst) in bb.insts.iter().enumerate() {
            if !actions.contains_key(&(bb.id, ii))
                && let IrInst::Drop {
                    flag: Some(fl), ..
                } = inst
            {
                surviving_cond_drops[*fl] += 1;
            }
        }
    }

    let mut dead_flags: HashSet<LocalId> = HashSet::new();
    for id in 0..n {
        if is_pure_flag[id] && surviving_cond_drops[id] == 0 {
            dead_flags.insert(id);
        }
    }
    if !dead_flags.is_empty() {
        for bb in &f.blocks {
            if bb.id != 0 && !targeted_bbs.contains(&bb.id) {
                continue;
            }
            for (ii, inst) in bb.insts.iter().enumerate() {
                if let IrInst::SetFlag { flag, .. } = inst
                    && dead_flags.contains(flag)
                {
                    actions.insert((bb.id, ii), DropAction::Skip);
                }
            }
        }
    }

    (actions, dead_flags)
}

fn is_foldable_scalar(ty: &Type) -> bool {
    matches!(ty, Type::Int(_) | Type::Float(_) | Type::Char | Type::Bool)
}

/// `a / by` or `a % by` for a 128-bit `a`, see `runtime/wide.h`.
fn wide_by_known(it: IntType, is_div: bool, a: &str, by: u64, negative: bool) -> String {
    let turned = (u128::MAX / u128::from(by << by.leading_zeros())) as u64;
    match (it == IntType::I128, is_div) {
        (false, true) => format!("kr_div_u128_known({a}, {by}ULL, {turned}ULL)"),
        (false, false) => format!("kr_rem_u128_known({a}, {by}ULL, {turned}ULL)"),
        (true, true) => format!("kr_div_i128_known({a}, {by}ULL, {turned}ULL, {negative})"),
        (true, false) => format!("kr_rem_i128_known({a}, {by}ULL, {turned}ULL)"),
    }
}

fn is_safe_const_divisor(it: IntType, mag: u128, neg: bool) -> bool {
    if mag == 0 {
        return false;
    }
    if it.is_signed() && neg && mag == 1 {
        return false;
    }
    true
}

/// Whether an integer of this type can be shifted by this amount, which isn't true for 8 bits of a `u8`.
fn is_shift_in_range(it: IntType, (bits, is_negative, _): (u128, bool, IntType)) -> bool {
    !is_negative && bits < u128::from(it.bits())
}

fn hoist_shape_of_type(ty: &Type, allow_owned: bool) -> Option<(Type, bool, bool, bool)> {
    // Returns (elem_ty, is_ref, can_mut, is_str)
    match ty {
        Type::Ref { mutable, inner } => match inner.as_ref() {
            Type::List(el) => Some(((**el).clone(), true, *mutable, false)),
            Type::Str | Type::StrView => Some((Type::Int(IntType::U8), true, false, true)),
            _ => None,
        },
        Type::StrView => Some((Type::Int(IntType::U8), false, false, true)),
        Type::List(el) if allow_owned => Some(((**el).clone(), false, true, false)),
        Type::Str if allow_owned => Some((Type::Int(IntType::U8), false, false, true)),
        _ => None,
    }
}

#[derive(Default)]
struct HoistTracker {
    disqualified: HashSet<LocalId>,
    has_index: HashSet<LocalId>,
    is_written: HashSet<LocalId>,
}

impl HoistTracker {
    fn disqualify(&mut self, root: LocalId) {
        self.disqualified.insert(root);
    }

    fn mark_access(&mut self, root: LocalId, written: bool) {
        self.has_index.insert(root);
        if written {
            self.is_written.insert(root);
        }
    }
}

fn resolve_alias(id: LocalId, alias_to_root: &HashMap<LocalId, LocalId>) -> LocalId {
    alias_to_root.get(&id).copied().unwrap_or(id)
}

fn classify_place_for_hoist(
    place: &IrPlace,
    write_leaf: bool,
    shapes: &HashMap<LocalId, (Type, bool, bool, bool)>,
    alias_to_root: &HashMap<LocalId, LocalId>,
    tracker: &mut HoistTracker,
) {
    match place {
        IrPlace::Local(id) | IrPlace::Deref(id) => {
            tracker.disqualify(resolve_alias(*id, alias_to_root));
        }
        IrPlace::Const(_) => {}
        IrPlace::Field { base, .. } => {
            classify_place_for_hoist(base, write_leaf, shapes, alias_to_root, tracker);
        }
        IrPlace::Index {
            base,
            index,
            container_ty,
            auto_deref_count,
            ..
        } => {
            tracker.disqualify(resolve_alias(*index, alias_to_root));
            if matches!(container_ty, Type::List(_)) {
                match base.as_ref() {
                    IrPlace::Local(lid) => {
                        let root = resolve_alias(*lid, alias_to_root);
                        if let Some(&(_, is_ref, _, is_str)) = shapes.get(&root)
                            && !is_str
                            && ((is_ref && *auto_deref_count == 1)
                                || (!is_ref && *auto_deref_count == 0))
                        {
                            tracker.mark_access(root, write_leaf);
                            return;
                        }
                        tracker.disqualify(root);
                        return;
                    }
                    IrPlace::Deref(lid) => {
                        let root = resolve_alias(*lid, alias_to_root);
                        if let Some(&(_, is_ref, _, is_str)) = shapes.get(&root)
                            && !is_str
                            && is_ref
                            && *auto_deref_count == 0
                        {
                            tracker.mark_access(root, write_leaf);
                            return;
                        }
                        tracker.disqualify(root);
                        return;
                    }
                    _ => {}
                }
            }
            classify_place_for_hoist(base, write_leaf, shapes, alias_to_root, tracker);
        }
    }
}

fn classify_inst_for_hoist(
    inst: &IrInst,
    shapes: &HashMap<LocalId, (Type, bool, bool, bool)>,
    alias_to_root: &HashMap<LocalId, LocalId>,
    tracker: &mut HoistTracker,
) {
    macro_rules! disq {
        ($id:expr) => {
            tracker.disqualify(resolve_alias($id, alias_to_root))
        };
    }
    match inst {
        IrInst::Const { dst, .. }
        | IrInst::MakeNone { dst, .. }
        | IrInst::ListNew { dst, .. }
        | IrInst::ListConst { dst, .. }
        | IrInst::ArrayConst { dst, .. }
        | IrInst::MapNew { dst, .. } => disq!(*dst),
        IrInst::SetFlag { flag, .. } => disq!(*flag),
        IrInst::CopyLocal { dst, src } => {
            if alias_to_root.get(dst).copied() == Some(resolve_alias(*src, alias_to_root)) {
                return;
            }
            disq!(*dst);
            disq!(*src);
        }
        IrInst::LoadPlace { dst, place } => {
            if let IrPlace::Local(src) = place
                && alias_to_root.get(dst).copied() == Some(resolve_alias(*src, alias_to_root))
            {
                return;
            }
            disq!(*dst);
            classify_place_for_hoist(place, false, shapes, alias_to_root, tracker);
        }
        IrInst::StorePlace { place, val } => {
            classify_place_for_hoist(place, true, shapes, alias_to_root, tracker);
            disq!(*val);
        }
        IrInst::AddrOf {
            dst,
            place,
            mutable,
        }
        | IrInst::UnwrapSomeRef {
            dst,
            place,
            mutable,
            ..
        } => {
            disq!(*dst);
            classify_place_for_hoist(place, *mutable, shapes, alias_to_root, tracker);
        }
        IrInst::TakeOptional { dst, place, .. } => {
            disq!(*dst);
            classify_place_for_hoist(place, true, shapes, alias_to_root, tracker);
        }
        IrInst::DropPlace { place, .. } => {
            classify_place_for_hoist(place, true, shapes, alias_to_root, tracker);
        }
        IrInst::ListLen {
            dst, list, is_ref, ..
        } => {
            disq!(*dst);
            let root = resolve_alias(*list, alias_to_root);
            if !shapes
                .get(&root)
                .is_some_and(|&(_, s_ref, _, is_str)| !is_str && s_ref == *is_ref)
            {
                tracker.disqualify(root);
            }
        }
        IrInst::ListEnd { dst, list, is_ref, .. } => {
            disq!(*dst);
            let root = resolve_alias(*list, alias_to_root);
            if shapes
                .get(&root)
                .is_some_and(|&(_, s_ref, _, is_str)| !is_str && s_ref == *is_ref)
            {
                tracker.mark_access(root, false);
            } else {
                tracker.disqualify(root);
            }
        }
        IrInst::ListTotal { dst, list, array: None, is_ref, .. } => {
            disq!(*dst);
            let root = resolve_alias(*list, alias_to_root);
            if shapes
                .get(&root)
                .is_some_and(|&(_, s_ref, _, is_str)| !is_str && s_ref == *is_ref)
            {
                tracker.mark_access(root, false);
            } else {
                tracker.disqualify(root);
            }
        }
        IrInst::ListTotal { dst, list, array: Some(_), .. } => {
            disq!(*dst);
            disq!(*list);
        }
        IrInst::ListGet {
            dst,
            list,
            index,
            is_ref,
            ..
        } => {
            disq!(*dst);
            disq!(*index);
            let root = resolve_alias(*list, alias_to_root);
            if shapes
                .get(&root)
                .is_some_and(|&(_, s_ref, _, is_str)| !is_str && s_ref == *is_ref)
            {
                tracker.mark_access(root, false);
            } else {
                tracker.disqualify(root);
            }
        }
        IrInst::ListSwap {
            list,
            auto_deref,
            i,
            j,
            ..
        } => {
            disq!(*i);
            disq!(*j);
            match list {
                IrPlace::Local(lid) => {
                    let root = resolve_alias(*lid, alias_to_root);
                    if shapes
                        .get(&root)
                        .is_some_and(|&(_, s_ref, _, is_str)| !is_str && s_ref == *auto_deref)
                    {
                        tracker.mark_access(root, true);
                        return;
                    }
                    tracker.disqualify(root);
                }
                IrPlace::Deref(lid) => {
                    let root = resolve_alias(*lid, alias_to_root);
                    if shapes
                        .get(&root)
                        .is_some_and(|&(_, s_ref, _, is_str)| !is_str && s_ref && !*auto_deref)
                    {
                        tracker.mark_access(root, true);
                        return;
                    }
                    tracker.disqualify(root);
                }
                other => classify_place_for_hoist(other, true, shapes, alias_to_root, tracker),
            }
        }
        IrInst::StrLen { dst, s, is_ref, .. } => {
            disq!(*dst);
            let root = resolve_alias(*s, alias_to_root);
            if !shapes
                .get(&root)
                .is_some_and(|&(_, s_ref, _, is_str)| is_str && s_ref == *is_ref)
            {
                tracker.disqualify(root);
            }
        }
        IrInst::StrByte {
            dst,
            s,
            is_ref,
            index,
            ..
        } => {
            disq!(*dst);
            disq!(*index);
            let root = resolve_alias(*s, alias_to_root);
            if shapes
                .get(&root)
                .is_some_and(|&(_, s_ref, _, is_str)| is_str && s_ref == *is_ref)
            {
                tracker.mark_access(root, false);
            } else {
                tracker.disqualify(root);
            }
        }
        IrInst::ListPush { list, val, .. } => {
            classify_place_for_hoist(list, true, shapes, alias_to_root, tracker);
            disq!(*val);
        }
        IrInst::ListPop { dst, list, .. } => {
            disq!(*dst);
            classify_place_for_hoist(list, true, shapes, alias_to_root, tracker);
        }
        IrInst::ListChange {
            dst, list, args, ..
        } => {
            if let Some(d) = dst {
                disq!(*d);
            }
            classify_place_for_hoist(list, true, shapes, alias_to_root, tracker);
            for a in args {
                disq!(*a);
            }
        }
        IrInst::Reserve { object, more, .. } => {
            classify_place_for_hoist(object, true, shapes, alias_to_root, tracker);
            disq!(*more);
        }
        IrInst::ReadNumber { dst: value, op, data, auto_deref, index, .. }
        | IrInst::WriteNumber { val: value, op, data, auto_deref, index, .. } => {
            disq!(*value);
            disq!(*index);
            let id = match data {
                IrPlace::Local(id) | IrPlace::Deref(id) => resolve_alias(*id, alias_to_root),
                other => return classify_place_for_hoist(other, op.writes, shapes, alias_to_root, tracker),
            };
            let is_deref = matches!(data, IrPlace::Deref(_));
            let fits = |&(_, is_ref, _, is_str): &(Type, bool, bool, bool)| {
                !is_str && if is_deref { is_ref && !auto_deref } else { is_ref == *auto_deref }
            };
            if shapes.get(&id).is_some_and(fits) {
                tracker.mark_access(id, op.writes);
            } else {
                tracker.disqualify(id);
            }
        }
        IrInst::ArraySwap { arr, i, j, .. } => {
            classify_place_for_hoist(arr, true, shapes, alias_to_root, tracker);
            disq!(*i);
            disq!(*j);
        }
        IrInst::MapSet { map, key, val, .. } => {
            classify_place_for_hoist(map, true, shapes, alias_to_root, tracker);
            disq!(*key);
            disq!(*val);
        }
        IrInst::MapGetOrInsert { dst, map, key, val, .. } => {
            disq!(*dst);
            classify_place_for_hoist(map, true, shapes, alias_to_root, tracker);
            disq!(*key);
            disq!(*val);
        }
        IrInst::MapRemove { dst, map, key, .. } => {
            disq!(*dst);
            classify_place_for_hoist(map, true, shapes, alias_to_root, tracker);
            disq!(*key);
        }
        IrInst::Unary { dst, val, .. }
        | IrInst::Cast { dst, val, .. }
        | IrInst::MakeSome { dst, val, .. }
        | IrInst::ArrayRepeat { dst, val, .. }
        | IrInst::Is { dst, val, .. }
        | IrInst::FloatMathUnary { dst, val, .. }
        | IrInst::IntUnary { dst, val, .. } => {
            disq!(*dst);
            disq!(*val);
        }
        IrInst::Clamp { dst, val, low, high, .. } => {
            disq!(*dst);
            disq!(*val);
            disq!(*low);
            disq!(*high);
        }
        IrInst::Binary {
            dst, left, right, ..
        }
        | IrInst::EqBehind {
            dst, left, right, ..
        }
        | IrInst::SamePlace { dst, left, right }
        | IrInst::FloatMathBinary {
            dst, left, right, ..
        }
        | IrInst::IntMath {
            dst, left, right, ..
        } => {
            disq!(*dst);
            disq!(*left);
            disq!(*right);
        }
        IrInst::MakeStruct { dst, fields, .. }
        | IrInst::MakeEnum { dst, fields, .. }
        | IrInst::MakeClosure { dst, captured: fields, .. }
        | IrInst::KeepClosure { dst, taken: fields, .. } => {
            disq!(*dst);
            for f in fields {
                disq!(*f);
            }
        }
        IrInst::EnumTag { dst, scrutinee, .. } | IrInst::EnumField { dst, scrutinee, .. } => {
            disq!(*dst);
            disq!(*scrutinee);
        }
        IrInst::IsSome { dst, opt, .. } | IrInst::UnwrapSome { dst, opt, .. } => {
            disq!(*dst);
            disq!(*opt);
        }
        IrInst::MakeOk { dst, val, .. } => {
            disq!(*dst);
            if let Some(v) = val {
                disq!(*v);
            }
        }
        IrInst::MakeErr { dst, err, .. } => {
            disq!(*dst);
            disq!(*err);
        }
        IrInst::IsOk { dst, res, .. }
        | IrInst::UnwrapOk { dst, res, .. }
        | IrInst::UnwrapErr { dst, res, .. } => {
            disq!(*dst);
            disq!(*res);
        }
        IrInst::ListInit { dst, elems, .. } | IrInst::ArrayInit { dst, elems, .. } => {
            disq!(*dst);
            for e in elems {
                disq!(*e);
            }
        }
        IrInst::ArrayGet {
            dst,
            arr_ptr,
            index,
            ..
        } => {
            disq!(*dst);
            disq!(*arr_ptr);
            disq!(*index);
        }
        IrInst::MapGet { dst, map, key, .. } | IrInst::MapContains { dst, map, key, .. } => {
            disq!(*dst);
            disq!(*map);
            disq!(*key);
        }
        IrInst::MapLen { dst, map, .. } => {
            disq!(*dst);
            disq!(*map);
        }
        IrInst::MapNext { found, pos, map } => {
            disq!(*found);
            disq!(*pos);
            disq!(*map);
        }
        IrInst::MapEntry { dst, map, pos, .. } => {
            disq!(*dst);
            disq!(*map);
            disq!(*pos);
        }
        IrInst::TextNext {
            found,
            ch,
            pos,
            text,
        } => {
            disq!(*found);
            disq!(*ch);
            disq!(*pos);
            disq!(*text);
        }
        IrInst::LinesNext {
            found,
            line,
            pos,
            text,
        } => {
            disq!(*found);
            disq!(*line);
            disq!(*pos);
            disq!(*text);
        }
        IrInst::SplitNext { found, part, pos, text, separator } => {
            disq!(*found);
            disq!(*part);
            disq!(*pos);
            disq!(*text);
            disq!(*separator);
        }
        IrInst::PartOf { dst, text, separator, index, .. } => {
            disq!(*dst);
            disq!(*text);
            for id in separator.iter().chain(index) {
                disq!(*id);
            }
        }
        IrInst::StrFromView { dst, view } | IrInst::ViewAsStr { dst, view } => {
            disq!(*dst);
            disq!(*view);
        }
        IrInst::StrAsView { dst, str_val, .. } => {
            disq!(*dst);
            disq!(*str_val);
        }
        IrInst::StrTrim { dst, s, .. } | IrInst::StrLines { dst, s, .. } => {
            disq!(*dst);
            disq!(*s);
        }
        IrInst::ListSlice { dst, list, start, end, .. } => {
            disq!(*dst);
            disq!(*list);
            disq!(*start);
            end.iter().for_each(|end| disq!(*end));
        }
        IrInst::StrSlice {
            dst, s, start, end, ..
        } => {
            disq!(*dst);
            disq!(*s);
            disq!(*start);
            disq!(*end);
        }
        IrInst::ReadFile { dst, path } => {
            disq!(*dst);
            disq!(*path);
        }
        IrInst::CloneVal { dst, src, .. } => {
            disq!(*dst);
            disq!(*src);
        }
        IrInst::NullFail { .. } => {}
        IrInst::AssertFail { msg, .. } => {
            if let Some(m) = msg {
                disq!(*m);
            }
        }
        IrInst::Call { dst, callee, args, .. } => {
            if let Some(d) = dst {
                disq!(*d);
            }
            if let IrCallee::Value(v) | IrCallee::Closure { closure: v, .. } = callee {
                disq!(*v);
            }
            for a in args {
                disq!(*a);
            }
        }
        IrInst::Print { args } => {
            for (a, _) in args {
                disq!(*a);
            }
        }
        IrInst::ListContains { dst, list, val, .. } => {
            disq!(*dst);
            disq!(*list);
            disq!(*val);
        }
        IrInst::ListJoin { dst, list, sep, .. } => {
            disq!(*dst);
            disq!(*list);
            disq!(*sep);
        }
        IrInst::ArrayContains {
            dst, arr_ptr, val, ..
        } => {
            disq!(*dst);
            disq!(*arr_ptr);
            disq!(*val);
        }
        IrInst::Format { dst: text, parts } | IrInst::AddFormat { text, parts, .. } => {
            disq!(*text);
            for p in parts {
                if let Some((v, _)) = p.value() {
                    disq!(v);
                }
            }
        }
        IrInst::Drop { local, flag } => {
            disq!(*local);
            if let Some(fl) = flag {
                disq!(*fl);
            }
        }
        IrInst::DropParts { flag, parts } => {
            let roots = parts.iter().filter_map(|part| place_root_local_cg(&part.place));
            let unless = parts.iter().flat_map(|part| part.unless.iter().copied());
            for id in roots.chain(unless).chain(*flag) {
                disq!(id);
            }
        }
    }
}

fn classify_term_for_hoist(
    term: &IrTerm,
    alias_to_root: &HashMap<LocalId, LocalId>,
    tracker: &mut HoistTracker,
) {
    match term {
        IrTerm::Branch { cond, .. } | IrTerm::BranchLikely { cond, .. } => {
            tracker.disqualify(resolve_alias(*cond, alias_to_root));
        }
        IrTerm::SwitchTag { scrutinee, .. } => {
            tracker.disqualify(resolve_alias(*scrutinee, alias_to_root));
        }
        IrTerm::Return(Some(v)) => {
            tracker.disqualify(resolve_alias(*v, alias_to_root));
        }
        IrTerm::Jump(_) | IrTerm::Return(None) | IrTerm::Unreachable => {}
    }
}

fn count_fn_defs(f: &IrFunction) -> Vec<usize> {
    let mut defs = vec![0usize; f.locals.len()];
    for pid in f.given() {
        defs[pid] += 1;
    }
    for bb in &f.blocks {
        for inst in &bb.insts {
            visit_inst_defs(inst, &mut |id| defs[id] += 1);
        }
    }
    defs
}

/// Writes `body` to `out`, with `(*c5)` for each variable `v5` in `outside`. Such a variable of a closure lives in the
/// function around it, and `c5` points at it. A field can be called `v5`, too, and stays.
fn with_outside(body: &str, outside: &[LocalId], out: &mut String) {
    let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let bytes = body.as_bytes();
    let (mut i, mut done) = (0, 0);
    while i < bytes.len() {
        let start = i;
        i += 1;
        match bytes[start] {
            quote @ (b'"' | b'\'') => {
                while i < bytes.len() && bytes[i] != quote {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
            }
            b if is_word(b) => {
                while i < bytes.len() && is_word(bytes[i]) {
                    i += 1;
                }
                let id = body[start..i].strip_prefix('v').and_then(|id| id.parse::<LocalId>().ok());
                let is_field = matches!(bytes[..start], [.., b'.'] | [.., b'-', b'>']);
                if let Some(id) = id.filter(|id| !is_field && outside.contains(id)) {
                    out.push_str(&body[done..start]);
                    write!(out, "(*c{id})").unwrap();
                    done = i;
                }
            }
            _ => {}
        }
    }
    out.push_str(&body[done..]);
}

pub fn visit_inst_defs(inst: &IrInst, on_def: &mut impl FnMut(LocalId)) {
    match inst {
        IrInst::Const { dst, .. }
        | IrInst::CopyLocal { dst, .. }
        | IrInst::Unary { dst, .. }
        | IrInst::Binary { dst, .. }
        | IrInst::EqBehind { dst, .. }
        | IrInst::SamePlace { dst, .. }
        | IrInst::Cast { dst, .. }
        | IrInst::AddrOf { dst, .. }
        | IrInst::LoadPlace { dst, .. }
        | IrInst::MakeStruct { dst, .. }
        | IrInst::MakeClosure { dst, .. }
        | IrInst::KeepClosure { dst, .. }
        | IrInst::MakeEnum { dst, .. }
        | IrInst::EnumTag { dst, .. }
        | IrInst::EnumField { dst, .. }
        | IrInst::MakeSome { dst, .. }
        | IrInst::MakeNone { dst, .. }
        | IrInst::IsSome { dst, .. }
        | IrInst::UnwrapSome { dst, .. }
        | IrInst::UnwrapSomeRef { dst, .. }
        | IrInst::TakeOptional { dst, .. }
        | IrInst::MakeOk { dst, .. }
        | IrInst::MakeErr { dst, .. }
        | IrInst::IsOk { dst, .. }
        | IrInst::UnwrapOk { dst, .. }
        | IrInst::UnwrapErr { dst, .. }
        | IrInst::ListNew { dst, .. }
        | IrInst::ListConst { dst, .. }
        | IrInst::ListInit { dst, .. }
        | IrInst::ListPop { dst, .. }
        | IrInst::ListLen { dst, .. }
        | IrInst::ListGet { dst, .. }
        | IrInst::ListEnd { dst, .. }
        | IrInst::ListTotal { dst, .. }
        | IrInst::ListContains { dst, .. }
        | IrInst::ListJoin { dst, .. }
        | IrInst::ArrayInit { dst, .. }
        | IrInst::ArrayConst { dst, .. }
        | IrInst::ArrayRepeat { dst, .. }
        | IrInst::ArrayGet { dst, .. }
        | IrInst::ArrayContains { dst, .. }
        | IrInst::ReadNumber { dst, .. }
        | IrInst::MapNew { dst, .. }
        | IrInst::MapGetOrInsert { dst, .. }
        | IrInst::MapGet { dst, .. }
        | IrInst::MapContains { dst, .. }
        | IrInst::MapRemove { dst, .. }
        | IrInst::MapLen { dst, .. }
        | IrInst::MapEntry { dst, .. }
        | IrInst::StrFromView { dst, .. }
        | IrInst::StrAsView { dst, .. }
        | IrInst::ViewAsStr { dst, .. }
        | IrInst::StrLen { dst, .. }
        | IrInst::StrTrim { dst, .. }
        | IrInst::StrLines { dst, .. }
        | IrInst::PartOf { dst, .. }
        | IrInst::StrByte { dst, .. }
        | IrInst::StrSlice { dst, .. }
        | IrInst::ListSlice { dst, .. }
        | IrInst::ReadFile { dst, .. }
        | IrInst::CloneVal { dst, .. }
        | IrInst::Is { dst, .. }
        | IrInst::FloatMathUnary { dst, .. }
        | IrInst::FloatMathBinary { dst, .. }
        | IrInst::IntUnary { dst, .. }
        | IrInst::Clamp { dst, .. }
        | IrInst::IntMath { dst, .. }
        | IrInst::Format { dst, .. } => on_def(*dst),
        IrInst::SetFlag { flag, .. } => on_def(*flag),
        IrInst::StorePlace { place, .. } => {
            if let IrPlace::Local(id) = place {
                on_def(*id);
            }
        }
        IrInst::ListChange { dst, .. } | IrInst::Call { dst, .. } => {
            if let Some(d) = dst {
                on_def(*d);
            }
        }
        IrInst::MapNext { found, pos, .. } => {
            on_def(*found);
            on_def(*pos);
        }
        IrInst::TextNext { found, ch, pos, .. } => {
            on_def(*found);
            on_def(*ch);
            on_def(*pos);
        }
        IrInst::SplitNext { found, part, pos, .. } => {
            on_def(*found);
            on_def(*part);
            on_def(*pos);
        }
        IrInst::LinesNext {
            found, line, pos, ..
        } => {
            on_def(*found);
            on_def(*line);
            on_def(*pos);
        }
        IrInst::Drop { flag, .. } | IrInst::DropParts { flag, .. } => {
            if let Some(fl) = flag {
                on_def(*fl);
            }
        }
        IrInst::ListPush { .. }
        | IrInst::Reserve { .. }
        | IrInst::ListSwap { .. }
        | IrInst::ArraySwap { .. }
        | IrInst::WriteNumber { .. }
        | IrInst::MapSet { .. }
        | IrInst::AssertFail { .. }
        | IrInst::NullFail { .. }
        | IrInst::Print { .. }
        | IrInst::AddFormat { .. }
        | IrInst::DropPlace { .. } => {}
    }
}

/// Finds non-resized `&[T]`, `&mut [T]`, and `&str` function parameters whose `.data`/`.ptr`
/// buffers can be soundly hoisted into `restrict` local pointers at function entry.
fn analyze_fn_hoistable_params(f: &IrFunction) -> Vec<HoistEntry> {
    let mut shapes: HashMap<LocalId, (Type, bool, bool, bool)> = HashMap::new();
    let mut ordered_params: Vec<LocalId> = Vec::new();
    for (pid, _, pty) in &f.params {
        if let Some(sh) = hoist_shape_of_type(pty, false) {
            shapes.insert(*pid, sh);
            ordered_params.push(*pid);
        }
    }
    if ordered_params.is_empty() {
        return Vec::new();
    }

    let defs = count_fn_defs(f);
    // Track single-definition copy aliases of candidate parameters (e.g. `_iter_val = v0`).
    let mut alias_to_root: HashMap<LocalId, LocalId> = HashMap::new();
    for bb in &f.blocks {
        for inst in &bb.insts {
            let pair = match inst {
                IrInst::CopyLocal { dst, src } => Some((*dst, *src)),
                IrInst::LoadPlace {
                    dst,
                    place: IrPlace::Local(src),
                } => Some((*dst, *src)),
                _ => None,
            };
            if let Some((dst, src)) = pair
                && defs[dst] == 1
                && !shapes.contains_key(&dst)
            {
                let root = resolve_alias(src, &alias_to_root);
                if shapes.contains_key(&root) && f.locals[dst].ty == f.locals[root].ty {
                    alias_to_root.insert(dst, root);
                }
            }
        }
    }

    let mut tracker = HoistTracker::default();
    for bb in &f.blocks {
        for inst in &bb.insts {
            classify_inst_for_hoist(inst, &shapes, &alias_to_root, &mut tracker);
        }
        classify_term_for_hoist(&bb.term, &alias_to_root, &mut tracker);
    }

    let mut aliases_by_root: HashMap<LocalId, Vec<LocalId>> = HashMap::new();
    for (&alias, &root) in &alias_to_root {
        aliases_by_root.entry(root).or_default().push(alias);
    }

    let mut out = Vec::new();
    for pid in ordered_params {
        if tracker.disqualified.contains(&pid) || !tracker.has_index.contains(&pid) {
            continue;
        }
        let (elem_ty, is_ref, can_mut, is_str) = shapes[&pid].clone();
        let written = tracker.is_written.contains(&pid);
        if written && !can_mut {
            continue;
        }
        out.push(HoistEntry {
            root_local: pid,
            aliases: aliases_by_root.remove(&pid).unwrap_or_default(),
            elem_ty,
            is_ref,
            is_mut: written,
            is_str,
            is_shared: false,
        });
    }
    out
}

pub fn term_targets(term: &IrTerm, out: &mut Vec<BlockId>) {
    match term {
        IrTerm::Jump(t) => out.push(*t),
        IrTerm::Branch {
            then_bb, else_bb, ..
        }
        | IrTerm::BranchLikely {
            then_bb, else_bb, ..
        } => {
            out.push(*then_bb);
            out.push(*else_bb);
        }
        IrTerm::SwitchTag {
            cases, default_bb, ..
        } => {
            for (_, t) in cases {
                out.push(*t);
            }
            out.push(*default_bb);
        }
        IrTerm::Return(_) | IrTerm::Unreachable => {}
    }
}

/// Validates recorded innermost loop regions and finds local lists/strings whose `.data`/`.ptr`
/// buffers can be soundly hoisted into `restrict` pointers inside a loop-scoped lexical block.
fn plan_loop_region_hoists(
    f: &IrFunction,
    targeted_bbs: &HashSet<BlockId>,
    fn_hoisted: &HashMap<LocalId, HoistedBuf>,
    reaches_c: &ReachesC,
) -> Vec<LoopHoistRegion> {
    if f.loop_regions.is_empty() {
        return Vec::new();
    }
    let mut claimed: HashSet<BlockId> = HashSet::new();
    let mut result = Vec::new();

    for region in &f.loop_regions {
        if region.preheader >= f.blocks.len() || region.body_blocks.is_empty() {
            continue;
        }
        if region.preheader != 0 && !targeted_bbs.contains(&region.preheader) {
            continue;
        }
        let mut body_set: HashSet<BlockId> = HashSet::new();
        let mut valid = !claimed.contains(&region.preheader);
        for &bid in &region.body_blocks {
            if bid >= f.blocks.len()
                || bid == region.preheader
                || claimed.contains(&bid)
                || !body_set.insert(bid)
            {
                valid = false;
                break;
            }
        }
        if !valid {
            continue;
        }

        // Preheader must only jump into `body_set` and have no instructions that define hoisted locals.
        match &f.blocks[region.preheader].term {
            IrTerm::Jump(t) if body_set.contains(t) => {}
            _ => continue,
        }

        // Verify strict single-entry CFG isolation:
        // - No block outside `{preheader} U body_set` jumps into `body_set`.
        // - No block inside `body_set` jumps back to `preheader`.
        let mut isolated = true;
        let mut targets = Vec::new();
        for bb in &f.blocks {
            if bb.id != 0 && !targeted_bbs.contains(&bb.id) {
                continue;
            }
            targets.clear();
            term_targets(&bb.term, &mut targets);
            if bb.id == region.preheader {
                continue;
            }
            if body_set.contains(&bb.id) {
                if targets.contains(&region.preheader) {
                    isolated = false;
                    break;
                }
            } else if targets.iter().any(|t| body_set.contains(t)) {
                isolated = false;
                break;
            }
        }
        if !isolated {
            continue;
        }

        let mut entries = analyze_loop_region_hoistable(f, region, fn_hoisted);
        if entries.is_empty() {
            continue;
        }
        if reaches_c.in_blocks(f, &region.body_blocks) {
            entries.iter_mut().for_each(|entry| entry.is_shared = true);
        }
        claimed.insert(region.preheader);
        for &bid in &region.body_blocks {
            claimed.insert(bid);
        }
        result.push(LoopHoistRegion {
            region: region.clone(),
            entries,
        });
    }
    result
}

/// Whether some way through `f` from the start of `from` reads `var` before anything gives it a new value, so what is in it
/// there still counts.
fn is_read_before_set(f: &IrFunction, from: BlockId, var: LocalId) -> bool {
    let mut seen = HashSet::from([from]);
    let mut open = vec![from];
    'blocks: while let Some(at) = open.pop() {
        let bb = &f.blocks[at];
        for inst in &bb.insts {
            let mut is_read = false;
            visit_inst_reads(inst, &mut |id| is_read |= id == var);
            if is_read {
                return true;
            }
            // At the end of what they go through, these leave the variables of a round as they are.
            let may_leave = matches!(
                inst,
                IrInst::MapNext { .. } | IrInst::TextNext { .. } | IrInst::SplitNext { .. } | IrInst::LinesNext { .. }
            );
            let mut is_set = false;
            visit_inst_defs(inst, &mut |id| is_set |= id == var);
            if is_set && !may_leave {
                continue 'blocks;
            }
        }
        let mut is_read = false;
        visit_term_reads(&bb.term, &mut |id| is_read |= id == var);
        if is_read {
            return true;
        }
        let mut targets = Vec::new();
        term_targets(&bb.term, &mut targets);
        open.extend(targets.into_iter().filter(|target| seen.insert(*target)));
    }
    false
}

/// Checks whether a validated `LoopHoistRegion` can be soundly outlined into a `static inline`
/// helper taking hoisted buffers as `restrict` parameters (which Clang lowers to LLVM `noalias`).
#[allow(clippy::too_many_arguments)]
fn plan_loop_outline(
    f: &IrFunction,
    cname: &str,
    ridx: usize,
    lh: &LoopHoistRegion,
    fn_hoists: &[HoistEntry],
    fn_hoisted: &HashMap<LocalId, HoistedBuf>,
    fold_plan: &FnFoldPlan,
    targeted_bbs: &HashSet<BlockId>,
    addr_taken: &HashSet<LocalId>,
    check_overflow: bool,
    structs_by_name: &HashMap<String, &IrStruct>,
    registry: &TypeRegistry,
) -> Option<LoopOutlinePlan> {
    let region = &lh.region;
    if !f.blocks[region.preheader].insts.is_empty() {
        return None;
    }
    let IrTerm::Jump(entry_bb) = f.blocks[region.preheader].term else {
        return None;
    };
    let body_set: HashSet<BlockId> = region.body_blocks.iter().copied().collect();
    if !body_set.contains(&entry_bb) {
        return None;
    }

    // Verify single external exit and no `Return` inside `body_blocks`.
    let mut external_exits: HashSet<BlockId> = HashSet::new();
    let mut internal_targeted_bbs: HashSet<BlockId> = HashSet::new();
    let mut targets = Vec::new();
    for &bid in &region.body_blocks {
        let bb = &f.blocks[bid];
        if matches!(bb.term, IrTerm::Return(_)) {
            return None;
        }
        targets.clear();
        term_targets(&bb.term, &mut targets);
        for &t in targets.iter().filter(|t| targeted_bbs.contains(t)) {
            if body_set.contains(&t) {
                internal_targeted_bbs.insert(t);
            } else {
                external_exits.insert(t);
            }
        }
    }
    if external_exits.len() > 1 {
        return None;
    }
    let exit_bb = external_exits.iter().copied().next().unwrap_or(region.exit_bb);
    let exit_targeted = !external_exits.is_empty();

    // Build combined hoisted key set for this loop.
    let mut loop_hoisted_keys: HashSet<LocalId> = HashSet::new();
    for h in &lh.entries {
        loop_hoisted_keys.insert(h.root_local);
        for &a in &h.aliases {
            loop_hoisted_keys.insert(a);
        }
    }

    let mut reads_in: HashSet<LocalId> = HashSet::new();
    let mut defs_in: HashSet<LocalId> = HashSet::new();
    for &bid in &region.body_blocks {
        let bb = &f.blocks[bid];
        for inst in &bb.insts {
            visit_inst_reads(inst, &mut |id| {
                reads_in.insert(id);
            });
            visit_inst_defs(inst, &mut |id| {
                defs_in.insert(id);
            });
        }
        visit_term_reads(&bb.term, &mut |id| {
            reads_in.insert(id);
        });
    }

    let mut reads_out: HashSet<LocalId> = HashSet::new();
    let mut defs_out: HashSet<LocalId> = HashSet::new();
    for pid in f.given() {
        defs_out.insert(pid);
    }
    for bb in &f.blocks {
        if bb.id == region.preheader || body_set.contains(&bb.id) {
            continue;
        }
        if bb.id != 0 && !targeted_bbs.contains(&bb.id) {
            continue;
        }
        for inst in &bb.insts {
            visit_inst_reads(inst, &mut |id| {
                reads_out.insert(id);
            });
            visit_inst_defs(inst, &mut |id| {
                defs_out.insert(id);
            });
        }
        visit_term_reads(&bb.term, &mut |id| {
            reads_out.insert(id);
        });
    }

    let mut fn_hoist_roots_used: HashSet<LocalId> = HashSet::new();
    for &id in reads_in.iter().chain(defs_in.iter()) {
        if let Some(hb) = fn_hoisted.get(&id) {
            fn_hoist_roots_used.insert(hb.root_local);
        }
    }
    let fn_hoists_used: Vec<HoistEntry> = fn_hoists
        .iter()
        .filter(|h| fn_hoist_roots_used.contains(&h.root_local))
        .cloned()
        .collect();

    let mut live_ins: Vec<LocalId> = Vec::new();
    let mut live_outs: Vec<LocalId> = Vec::new();
    let mut local_vars: Vec<LocalId> = Vec::new();

    for loc in &f.locals {
        let id = loc.id;
        if fn_hoisted.contains_key(&id) || loop_hoisted_keys.contains(&id) {
            continue;
        }
        let used_in = reads_in.contains(&id) || defs_in.contains(&id);
        if !used_in || matches!(loc.ty, Type::Void | Type::Never) {
            continue;
        }
        if fold_plan.folded_locals.contains(&id) {
            continue;
        }
        let is_live_in = reads_in.contains(&id) && defs_out.contains(&id);
        // Read outside, or by the loop itself the next time it starts, in a later round of a loop around it. What a closure
        // writes to a variable of the function around it is read there.
        let is_live_out = defs_in.contains(&id)
            && (reads_out.contains(&id)
                || f.captured().contains(&id)
                || is_live_in && is_read_before_set(f, exit_bb, id));

        if is_live_in || is_live_out {
            if addr_taken.contains(&id)
                || registry.needs_drop(&loc.ty)
                || matches!(loc.ty, Type::Ref { .. })
                || !(is_scalar_copy(&loc.ty) || loc.ty == Type::StrView)
            {
                return None;
            }
            if is_live_out {
                live_outs.push(id);
            } else {
                live_ins.push(id);
            }
        } else {
            local_vars.push(id);
        }
    }

    // Build combined hoisted buffers map for element promotion inside the outlined helper.
    let mut combined_hoisted: HashMap<LocalId, HoistedBuf> = HashMap::new();
    for fh in &fn_hoists_used {
        let hb = HoistedBuf {
            root_local: fh.root_local,
            ptr_name: format!("_d_v{}", fh.root_local),
            len_name: format!("_l_v{}", fh.root_local),
            elem_ty: fh.elem_ty.clone(),
            is_ref: fh.is_ref,
            is_mut: fh.is_mut,
            is_str: fh.is_str,
        };
        combined_hoisted.insert(fh.root_local, hb.clone());
        for &a in &fh.aliases {
            combined_hoisted.insert(a, hb.clone());
        }
    }
    for h in &lh.entries {
        let hb = HoistedBuf {
            root_local: h.root_local,
            ptr_name: format!("_d{ridx}_v{}", h.root_local),
            len_name: format!("_l{ridx}_v{}", h.root_local),
            elem_ty: h.elem_ty.clone(),
            is_ref: h.is_ref,
            is_mut: h.is_mut,
            is_str: h.is_str,
        };
        combined_hoisted.insert(h.root_local, hb.clone());
        for &a in &h.aliases {
            combined_hoisted.insert(a, hb.clone());
        }
    }
    let promo = analyze_loop_elem_promo(
        f,
        region,
        ridx,
        targeted_bbs,
        &combined_hoisted,
        addr_taken,
        check_overflow,
        structs_by_name,
        registry,
    );

    Some(LoopOutlinePlan {
        helper_name: format!("kr_loop_{cname}_{ridx}"),
        exit_bb,
        entry_bb,
        fn_hoists_used,
        live_ins,
        live_outs,
        local_vars,
        internal_targeted_bbs,
        exit_targeted,
        promo,
    })
}

/// Analyzes an innermost loop region for sound element register promotion:
/// - Form A: `for elem in &mut list` over a small copyable struct (1..=4 scalar fields) with
///   conditional field writes -> copy element to local register struct at `body_entry`, write back
///   unconditionally at `step_bb`, unlocking branchless SIMD vectorization.
/// - Form B: `for i in start..end` writing a hoisted mutable scalar buffer at `buf[i]` both
///   unconditionally in `body_entry` and conditionally in another body block -> promote `buf[i]`
///   to a scalar register local across the iteration, unlocking branchless SIMD vectorization.
#[allow(clippy::too_many_arguments)]
fn analyze_loop_elem_promo(
    f: &IrFunction,
    region: &IrLoopRegion,
    ridx: usize,
    targeted_bbs: &HashSet<BlockId>,
    hoisted_bufs: &HashMap<LocalId, HoistedBuf>,
    addr_taken: &HashSet<LocalId>,
    check_overflow: bool,
    structs_by_name: &HashMap<String, &IrStruct>,
    registry: &TypeRegistry,
) -> Option<LoopPromoPlan> {
    if hoisted_bufs.is_empty()
        || region.preheader >= f.blocks.len()
        || region.body_entry >= f.blocks.len()
        || region.step_bb >= f.blocks.len()
        || region.body_entry == region.step_bb
    {
        return None;
    }
    let body_set: HashSet<BlockId> = region.body_blocks.iter().copied().collect();
    if !body_set.contains(&region.body_entry) || !body_set.contains(&region.step_bb) {
        return None;
    }

    // Verify `preheader` enters `body_entry` or a `cond_bb` that only branches to `body_entry`/`exit_bb`.
    let IrTerm::Jump(ph_target) = f.blocks[region.preheader].term else {
        return None;
    };
    let cond_bb = if ph_target == region.body_entry {
        None
    } else if body_set.contains(&ph_target) && ph_target != region.step_bb {
        match &f.blocks[ph_target].term {
            IrTerm::Branch {
                then_bb, else_bb, ..
            } if *then_bb == region.body_entry && *else_bb == region.exit_bb => Some(ph_target),
            _ => return None,
        }
    } else {
        return None;
    };

    // Every exit from `body_blocks` must come strictly from `cond_bb` or `step_bb` (no early
    // `break`/`return`), and no outside block may jump into `body_blocks`.
    let mut targets = Vec::new();
    for bb in &f.blocks {
        if bb.id != 0 && !targeted_bbs.contains(&bb.id) {
            continue;
        }
        targets.clear();
        term_targets(&bb.term, &mut targets);
        if bb.id == region.preheader {
            continue;
        }
        if body_set.contains(&bb.id) {
            if matches!(bb.term, IrTerm::Return(_) | IrTerm::Unreachable) {
                return None;
            }
            if Some(bb.id) != cond_bb
                && bb.id != region.step_bb
                && targets.iter().any(|t| !body_set.contains(t))
            {
                return None;
            }
            if targets.contains(&region.preheader) {
                return None;
            }
        } else if targets.iter().any(|t| body_set.contains(t)) {
            return None;
        }
    }

    // Induction variable must not be modified outside `step_bb`.
    let idx_local = region.idx_local;
    for &bid in &region.body_blocks {
        if bid == region.step_bb || Some(bid) == cond_bb {
            continue;
        }
        for inst in &f.blocks[bid].insts {
            let mut writes_idx = false;
            visit_inst_defs(inst, &mut |id| {
                if id == idx_local {
                    writes_idx = true;
                }
            });
            if writes_idx {
                return None;
            }
        }
    }

    // Track single-def local copy aliases of `idx_local` inside `body_blocks`.
    let mut def_counts_in_body: HashMap<LocalId, usize> = HashMap::new();
    for &bid in &region.body_blocks {
        for inst in &f.blocks[bid].insts {
            visit_inst_defs(inst, &mut |id| {
                *def_counts_in_body.entry(id).or_insert(0) += 1;
            });
        }
    }
    let mut idx_aliases: HashSet<LocalId> = HashSet::new();
    idx_aliases.insert(idx_local);
    let mut changed = true;
    while changed {
        changed = false;
        for &bid in &region.body_blocks {
            if bid == region.step_bb || Some(bid) == cond_bb {
                continue;
            }
            for inst in &f.blocks[bid].insts {
                let pair = match inst {
                    IrInst::CopyLocal { dst, src } => Some((*dst, *src)),
                    IrInst::LoadPlace {
                        dst,
                        place: IrPlace::Local(src),
                    } => Some((*dst, *src)),
                    _ => None,
                };
                if let Some((dst, src)) = pair
                    && def_counts_in_body.get(&dst).copied().unwrap_or(0) == 1
                    && idx_aliases.contains(&src)
                    && idx_aliases.insert(dst)
                {
                    changed = true;
                }
            }
        }
    }

    // Check candidate Form A (`AddrOf` first inst of `body_entry`).
    let cand_struct_ref = match f.blocks[region.body_entry].insts.first() {
        Some(IrInst::AddrOf {
            dst,
            place:
                IrPlace::Index {
                    base,
                    index,
                    elem_ty,
                    container_ty: Type::List(_),
                    auto_deref_count,
                    bounds_elided: true,
                    ..
                },
            mutable: true,
        }) if idx_aliases.contains(index) => {
            let hb_opt = match base.as_ref() {
                IrPlace::Local(lid) => hoisted_bufs.get(lid).filter(|hb| {
                    hb.is_mut
                        && !hb.is_str
                        && ((hb.is_ref && *auto_deref_count == 1)
                            || (!hb.is_ref && *auto_deref_count == 0))
                }),
                IrPlace::Deref(lid) => hoisted_bufs
                    .get(lid)
                    .filter(|hb| hb.is_mut && !hb.is_str && hb.is_ref && *auto_deref_count == 0),
                _ => None,
            };
            hb_opt.and_then(|hb| {
                let Type::Struct(sname) = elem_ty else {
                    return None;
                };
                if registry.needs_drop(elem_ty) {
                    return None;
                }
                let s = structs_by_name.get(sname)?;
                if s.fields.is_empty() || s.fields.len() > 4 {
                    return None;
                }
                if !s.fields.iter().all(|(_, fty)| is_scalar_copy(fty)) {
                    return None;
                }
                Some((*dst, hb.ptr_name.clone(), elem_ty.clone()))
            })
        }
        _ => None,
    };

    // Every instruction in the loop body (excluding `cond_bb` and `step_bb`) must be side-effect-free
    // and non-trapping so promoting element loads/stores to `body_entry`/`step_bb` cannot alter
    // observable behavior.
    let struct_ref_id = cand_struct_ref.as_ref().map(|(id, _, _)| *id);
    for &bid in &region.body_blocks {
        if bid == region.step_bb || Some(bid) == cond_bb {
            continue;
        }
        let mut const_ints: HashMap<LocalId, (u128, bool, IntType)> = HashMap::new();
        for (iidx, inst) in f.blocks[bid].insts.iter().enumerate() {
            let ok = match inst {
                IrInst::Const { .. } | IrInst::CopyLocal { .. } => true,
                IrInst::Unary { dst, op, .. } => {
                    !(check_overflow
                        && *op == UnaryOp::Neg
                        && matches!(f.locals[*dst].ty, Type::Int(it) if it.is_signed()))
                }
                IrInst::Binary {
                    op, left, right, ..
                } => match (&f.locals[*left].ty, op) {
                    (Type::Float(_), _) => true,
                    (Type::Bool | Type::Char, _) => true,
                    (Type::Int(it), BinaryOp::Div | BinaryOp::Rem) => const_ints
                        .get(right)
                        .is_some_and(|&(mag, neg, _)| is_safe_const_divisor(*it, mag, neg)),
                    (Type::Int(_), BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul) => {
                        !check_overflow
                    }
                    (Type::Int(it), BinaryOp::Shl | BinaryOp::Shr) => {
                        !check_overflow || const_ints.get(right).is_some_and(|&amount| is_shift_in_range(*it, amount))
                    }
                    (Type::Int(_), _) => true,
                    _ => false,
                },
                IrInst::Cast { val, to, .. } => {
                    !matches!(f.locals[*val].ty, Type::Float(_))
                        && is_scalar_copy(&f.locals[*val].ty)
                        && is_scalar_copy(to)
                }
                IrInst::AddrOf { dst, .. } => {
                    bid == region.body_entry && iidx == 0 && struct_ref_id == Some(*dst)
                }
                IrInst::LoadPlace { place, .. } | IrInst::StorePlace { place, .. } => {
                    is_pure_loop_place(place, struct_ref_id)
                }
                _ => false,
            };
            if !ok {
                return None;
            }
            update_const_ints_for_inst(inst, addr_taken, &mut const_ints);
        }
    }

    // Validate Form A: struct ref does not escape, underlying buffer is untouched elsewhere, and
    // at least one conditional write occurs in a block other than `body_entry`.
    let mut struct_ref_promo: Option<StructRefPromo> = None;
    if let Some((elem_ref, ptr_name, elem_ty)) = cand_struct_ref {
        let mut valid = true;
        let mut cond_write = false;
        // `elem_ref` must not be read outside `body_blocks`.
        for bb in &f.blocks {
            if body_set.contains(&bb.id) {
                continue;
            }
            for inst in &bb.insts {
                visit_inst_reads(inst, &mut |id| {
                    if id == elem_ref {
                        valid = false;
                    }
                });
            }
            visit_term_reads(&bb.term, &mut |id| {
                if id == elem_ref {
                    valid = false;
                }
            });
        }
        for &bid in &region.body_blocks {
            if bid == region.step_bb || Some(bid) == cond_bb {
                continue;
            }
            for (iidx, inst) in f.blocks[bid].insts.iter().enumerate() {
                if bid == region.body_entry && iidx == 0 {
                    continue;
                }
                // Check buffer isn't touched anywhere else in the loop body.
                visit_inst_reads(inst, &mut |id| {
                    if hoisted_bufs
                        .get(&id)
                        .is_some_and(|hb| hb.ptr_name == ptr_name)
                    {
                        valid = false;
                    }
                });
                // Check `elem_ref` is only used via field load/store.
                match inst {
                    IrInst::LoadPlace {
                        dst,
                        place:
                            IrPlace::Field {
                                base,
                                auto_deref_count: 1,
                                ..
                            },
                    } if matches!(base.as_ref(), IrPlace::Local(id) if *id == elem_ref) => {
                        if *dst == elem_ref {
                            valid = false;
                        }
                    }
                    IrInst::StorePlace {
                        place:
                            IrPlace::Field {
                                base,
                                auto_deref_count: 1,
                                ..
                            },
                        val,
                    } if matches!(base.as_ref(), IrPlace::Local(id) if *id == elem_ref) => {
                        if *val == elem_ref {
                            valid = false;
                        }
                        if bid != region.body_entry {
                            cond_write = true;
                        }
                    }
                    other => {
                        visit_inst_reads(other, &mut |id| {
                            if id == elem_ref {
                                valid = false;
                            }
                        });
                        visit_inst_defs(other, &mut |id| {
                            if id == elem_ref {
                                valid = false;
                            }
                        });
                    }
                }
            }
            visit_term_reads(&f.blocks[bid].term, &mut |id| {
                if id == elem_ref {
                    valid = false;
                }
            });
        }
        if valid && cond_write {
            struct_ref_promo = Some(StructRefPromo {
                elem_ref,
                elem_ty,
                elem_var: format!("_elem_v{elem_ref}"),
                ptr_name,
                idx_local,
            });
        }
    }

    // Validate Form B: hoisted mutable scalar buffers accessed strictly at `buf[idx_local]`
    // with an unconditional write in `body_entry` and a conditional write in another block.
    let mut bufs_by_ptr: HashMap<String, (LocalId, Type, Vec<LocalId>)> = HashMap::new();
    for (&lid, hb) in hoisted_bufs {
        if !hb.is_mut || hb.is_str || !is_scalar_copy(&hb.elem_ty) || registry.needs_drop(&hb.elem_ty) {
            continue;
        }
        if struct_ref_promo
            .as_ref()
            .is_some_and(|sr| sr.ptr_name == hb.ptr_name)
        {
            continue;
        }
        bufs_by_ptr
            .entry(hb.ptr_name.clone())
            .or_insert_with(|| (hb.root_local, hb.elem_ty.clone(), Vec::new()))
            .2
            .push(lid);
    }

    let mut scalar_bufs: Vec<ScalarBufPromo> = Vec::new();
    let mut ptr_order: Vec<String> = bufs_by_ptr.keys().cloned().collect();
    ptr_order.sort();
    for ptr_name in ptr_order {
        let (buf_root, elem_ty, mut buf_keys) = bufs_by_ptr.remove(&ptr_name).unwrap();
        buf_keys.sort_unstable();
        let key_set: HashSet<LocalId> = buf_keys.iter().copied().collect();
        let mut valid = true;
        let mut wrote_in_entry = false;
        let mut wrote_in_other = false;

        for &bid in &region.body_blocks {
            if bid == region.step_bb || Some(bid) == cond_bb {
                continue;
            }
            for inst in &f.blocks[bid].insts {
                match inst {
                    IrInst::LoadPlace { place, .. } => {
                        if let Some(matched) =
                            match_hoisted_idx_place(place, &key_set, hoisted_bufs, &idx_aliases)
                        {
                            if !matched {
                                valid = false;
                            }
                        } else {
                            visit_place_reads(place, &mut |id| {
                                if key_set.contains(&id) {
                                    valid = false;
                                }
                            });
                        }
                    }
                    IrInst::StorePlace { place, val } => {
                        if key_set.contains(val) {
                            valid = false;
                        }
                        if let Some(matched) =
                            match_hoisted_idx_place(place, &key_set, hoisted_bufs, &idx_aliases)
                        {
                            if matched {
                                if bid == region.body_entry {
                                    wrote_in_entry = true;
                                } else {
                                    wrote_in_other = true;
                                }
                            } else {
                                valid = false;
                            }
                        } else {
                            visit_place_reads(place, &mut |id| {
                                if key_set.contains(&id) {
                                    valid = false;
                                }
                            });
                        }
                    }
                    other => {
                        visit_inst_reads(other, &mut |id| {
                            if key_set.contains(&id) {
                                valid = false;
                            }
                        });
                        visit_inst_defs(other, &mut |id| {
                            if key_set.contains(&id) {
                                valid = false;
                            }
                        });
                    }
                }
            }
            visit_term_reads(&f.blocks[bid].term, &mut |id| {
                if key_set.contains(&id) {
                    valid = false;
                }
            });
        }

        if valid && wrote_in_entry && wrote_in_other {
            scalar_bufs.push(ScalarBufPromo {
                buf_keys,
                elem_ty,
                scalar_var: format!("_c_{ridx}_v{buf_root}"),
                ptr_name,
                idx_local,
            });
        }
    }

    if struct_ref_promo.is_none() && scalar_bufs.is_empty() {
        return None;
    }

    Some(LoopPromoPlan {
        body_blocks: region.body_blocks.clone(),
        body_entry: region.body_entry,
        step_bb: region.step_bb,
        idx_aliases,
        struct_ref: struct_ref_promo,
        scalar_bufs,
    })
}

fn is_pure_loop_place(place: &IrPlace, struct_ref_id: Option<LocalId>) -> bool {
    match place {
        IrPlace::Local(_) | IrPlace::Const(_) => true,
        IrPlace::Field {
            base,
            auto_deref_count: 1,
            ..
        } => matches!(base.as_ref(), IrPlace::Local(id) if struct_ref_id == Some(*id)),
        IrPlace::Index {
            base,
            container_ty: Type::List(_),
            bounds_elided: true,
            ..
        } => matches!(base.as_ref(), IrPlace::Local(_) | IrPlace::Deref(_)),
        _ => false,
    }
}

/// Checks an indexed place against `key_set`. Returns:
/// - `None` if `place` does not index into `key_set` directly;
/// - `Some(true)` if it is a `bounds_elided` list index on `key_set` using an `idx_aliases` index;
/// - `Some(false)` if it indexes `key_set` with a different index or unchecked bounds.
fn match_hoisted_idx_place(
    place: &IrPlace,
    key_set: &HashSet<LocalId>,
    hoisted_bufs: &HashMap<LocalId, HoistedBuf>,
    idx_aliases: &HashSet<LocalId>,
) -> Option<bool> {
    let IrPlace::Index {
        base,
        index,
        container_ty: Type::List(_),
        auto_deref_count,
        bounds_elided,
        ..
    } = place
    else {
        return None;
    };
    let lid = match base.as_ref() {
        IrPlace::Local(lid)
            if key_set.contains(lid)
                && hoisted_bufs.get(lid).is_some_and(|hb| {
                    !hb.is_str
                        && ((hb.is_ref && *auto_deref_count == 1)
                            || (!hb.is_ref && *auto_deref_count == 0))
                }) =>
        {
            *lid
        }
        IrPlace::Deref(lid)
            if key_set.contains(lid)
                && hoisted_bufs
                    .get(lid)
                    .is_some_and(|hb| !hb.is_str && hb.is_ref && *auto_deref_count == 0) =>
        {
            *lid
        }
        _ => return None,
    };
    let _ = lid;
    Some(*bounds_elided && idx_aliases.contains(index))
}

fn analyze_loop_region_hoistable(
    f: &IrFunction,
    region: &IrLoopRegion,
    fn_hoisted: &HashMap<LocalId, HoistedBuf>,
) -> Vec<HoistEntry> {
    let mut defs_in_region: HashSet<LocalId> = HashSet::new();
    for &bid in std::iter::once(&region.preheader).chain(region.body_blocks.iter()) {
        for inst in &f.blocks[bid].insts {
            visit_inst_defs(inst, &mut |id| {
                defs_in_region.insert(id);
            });
        }
    }

    let mut shapes: HashMap<LocalId, (Type, bool, bool, bool)> = HashMap::new();
    for loc in &f.locals {
        if fn_hoisted.contains_key(&loc.id) || defs_in_region.contains(&loc.id) {
            continue;
        }
        if let Some(sh) = hoist_shape_of_type(&loc.ty, true) {
            shapes.insert(loc.id, sh);
        }
    }
    if shapes.is_empty() {
        return Vec::new();
    }

    let empty_aliases: HashMap<LocalId, LocalId> = HashMap::new();
    let mut tracker = HoistTracker::default();
    for &bid in std::iter::once(&region.preheader).chain(region.body_blocks.iter()) {
        let bb = &f.blocks[bid];
        for inst in &bb.insts {
            classify_inst_for_hoist(inst, &shapes, &empty_aliases, &mut tracker);
        }
        classify_term_for_hoist(&bb.term, &empty_aliases, &mut tracker);
    }

    let mut candidates: Vec<LocalId> = tracker.has_index.iter().copied().collect();
    candidates.sort_unstable();

    let mut out = Vec::new();
    for lid in candidates {
        if tracker.disqualified.contains(&lid) {
            continue;
        }
        let Some((elem_ty, is_ref, can_mut, is_str)) = shapes.get(&lid).cloned() else {
            continue;
        };
        let written = tracker.is_written.contains(&lid);
        if written && !can_mut {
            continue;
        }
        out.push(HoistEntry {
            root_local: lid,
            aliases: Vec::new(),
            elem_ty,
            is_ref,
            is_mut: written,
            is_str,
            is_shared: false,
        });
    }
    out
}

fn place_root_local_cg(place: &IrPlace) -> Option<LocalId> {
    match place {
        IrPlace::Local(id) | IrPlace::Deref(id) => Some(*id),
        IrPlace::Field { base, .. } | IrPlace::Index { base, .. } => place_root_local_cg(base),
        IrPlace::Const(_) => None,
    }
}

fn collect_fn_addr_taken(f: &IrFunction, targeted_bbs: &HashSet<BlockId>) -> HashSet<LocalId> {
    let mut addr_taken = HashSet::new();
    for bb in &f.blocks {
        if bb.id != 0 && !targeted_bbs.contains(&bb.id) {
            continue;
        }
        for inst in &bb.insts {
            match inst {
                IrInst::AddrOf { place, .. }
                | IrInst::UnwrapSomeRef { place, .. }
                | IrInst::TakeOptional { place, .. }
                | IrInst::DropPlace { place, .. } => {
                    if let Some(root) = place_root_local_cg(place) {
                        addr_taken.insert(root);
                    }
                }
                IrInst::Drop { local, .. } => {
                    addr_taken.insert(*local);
                }
                IrInst::DropParts { flag, parts } => {
                    addr_taken.extend(parts.iter().filter_map(|part| place_root_local_cg(&part.place)));
                    addr_taken.extend(flag);
                }
                _ => {}
            }
        }
    }
    addr_taken
}

fn is_param(f: &IrFunction, id: LocalId) -> bool {
    f.params.iter().any(|(param, _, _)| *param == id)
}

fn update_const_ints_for_inst(
    inst: &IrInst,
    addr_taken: &HashSet<LocalId>,
    const_ints: &mut HashMap<LocalId, (u128, bool, IntType)>,
) {
    match inst {
        IrInst::Const {
            dst,
            value: IrConst::Int(mag, neg, it),
        } => {
            if addr_taken.contains(dst) {
                const_ints.remove(dst);
            } else {
                const_ints.insert(*dst, (*mag, *neg, *it));
            }
        }
        IrInst::CopyLocal { dst, src } => {
            if !addr_taken.contains(dst)
                && !addr_taken.contains(src)
                && let Some(&val) = const_ints.get(src)
            {
                const_ints.insert(*dst, val);
            } else {
                const_ints.remove(dst);
            }
        }
        IrInst::AddrOf { dst, place, .. }
        | IrInst::UnwrapSomeRef { dst, place, .. }
        | IrInst::TakeOptional { dst, place, .. } => {
            const_ints.remove(dst);
            if let Some(root) = place_root_local_cg(place) {
                const_ints.remove(&root);
            }
        }
        IrInst::DropPlace { place, .. } => {
            if let Some(root) = place_root_local_cg(place) {
                const_ints.remove(&root);
            }
        }
        other => {
            visit_inst_defs(other, &mut |id| {
                const_ints.remove(&id);
            });
        }
    }
}

pub fn visit_place_reads(place: &IrPlace, on_read: &mut impl FnMut(LocalId)) {
    match place {
        IrPlace::Local(id) | IrPlace::Deref(id) => on_read(*id),
        IrPlace::Const(_) => {}
        IrPlace::Field { base, .. } => visit_place_reads(base, on_read),
        IrPlace::Index { base, index, .. } => {
            visit_place_reads(base, on_read);
            on_read(*index);
        }
    }
}

pub fn visit_inst_reads(inst: &IrInst, on_read: &mut impl FnMut(LocalId)) {
    match inst {
        IrInst::Const { .. }
        | IrInst::SetFlag { .. }
        | IrInst::MakeNone { .. }
        | IrInst::ListNew { .. }
        | IrInst::ListConst { .. }
        | IrInst::ArrayConst { .. }
        | IrInst::MapNew { .. } => {}
        IrInst::CopyLocal { src, .. } | IrInst::CloneVal { src, .. } => on_read(*src),
        IrInst::Unary { val, .. }
        | IrInst::Cast { val, .. }
        | IrInst::MakeSome { val, .. }
        | IrInst::ArrayRepeat { val, .. }
        | IrInst::Is { val, .. }
        | IrInst::FloatMathUnary { val, .. }
        | IrInst::IntUnary { val, .. } => on_read(*val),
        IrInst::Clamp { val, low, high, .. } => [val, low, high].into_iter().for_each(|id| on_read(*id)),
        IrInst::Binary { left, right, .. }
        | IrInst::EqBehind { left, right, .. }
        | IrInst::SamePlace { left, right, .. }
        | IrInst::FloatMathBinary { left, right, .. }
        | IrInst::IntMath { left, right, .. } => {
            on_read(*left);
            on_read(*right);
        }
        IrInst::AddrOf { place, .. }
        | IrInst::LoadPlace { place, .. }
        | IrInst::UnwrapSomeRef { place, .. }
        | IrInst::TakeOptional { place, .. }
        | IrInst::DropPlace { place, .. } => visit_place_reads(place, on_read),
        IrInst::StorePlace { place, val } => {
            if !matches!(place, IrPlace::Local(_)) {
                visit_place_reads(place, on_read);
            }
            on_read(*val);
        }
        IrInst::MakeStruct { fields, .. }
        | IrInst::MakeEnum { fields, .. }
        | IrInst::MakeClosure { captured: fields, .. }
        | IrInst::KeepClosure { taken: fields, .. } => {
            for f in fields {
                on_read(*f);
            }
        }
        IrInst::EnumTag { scrutinee, .. } | IrInst::EnumField { scrutinee, .. } => {
            on_read(*scrutinee);
        }
        IrInst::IsSome { opt, .. } | IrInst::UnwrapSome { opt, .. } => on_read(*opt),
        IrInst::MakeOk { val, .. } => {
            if let Some(v) = val {
                on_read(*v);
            }
        }
        IrInst::MakeErr { err, .. } => on_read(*err),
        IrInst::IsOk { res, .. }
        | IrInst::UnwrapOk { res, .. }
        | IrInst::UnwrapErr { res, .. } => on_read(*res),
        IrInst::ListPush { list, val, .. } => {
            visit_place_reads(list, on_read);
            on_read(*val);
        }
        IrInst::ListPop { list, .. } => visit_place_reads(list, on_read),
        IrInst::ListChange { list, args, .. } => {
            visit_place_reads(list, on_read);
            for a in args {
                on_read(*a);
            }
        }
        IrInst::Reserve { object, more, .. } => {
            visit_place_reads(object, on_read);
            on_read(*more);
        }
        IrInst::ListLen { list, .. } | IrInst::ListEnd { list, .. } | IrInst::ListTotal { list, .. } => on_read(*list),
        IrInst::ListGet { list, index, .. } => {
            on_read(*list);
            on_read(*index);
        }
        IrInst::ListContains { list, val, .. } => {
            on_read(*list);
            on_read(*val);
        }
        IrInst::ListJoin { list, sep, .. } => {
            on_read(*list);
            on_read(*sep);
        }
        IrInst::ListSwap { list, i, j, .. } => {
            visit_place_reads(list, on_read);
            on_read(*i);
            on_read(*j);
        }
        IrInst::ListInit { elems, .. } | IrInst::ArrayInit { elems, .. } => {
            for e in elems {
                on_read(*e);
            }
        }
        IrInst::ArrayGet { arr_ptr, index, .. } => {
            on_read(*arr_ptr);
            on_read(*index);
        }
        IrInst::ArrayContains { arr_ptr, val, .. } => {
            on_read(*arr_ptr);
            on_read(*val);
        }
        IrInst::ArraySwap { arr, i, j, .. } => {
            visit_place_reads(arr, on_read);
            on_read(*i);
            on_read(*j);
        }
        IrInst::ReadNumber { data, index, .. } => {
            visit_place_reads(data, on_read);
            on_read(*index);
        }
        IrInst::WriteNumber { data, index, val, .. } => {
            visit_place_reads(data, on_read);
            on_read(*index);
            on_read(*val);
        }
        IrInst::MapSet { map, key, val, .. } | IrInst::MapGetOrInsert { map, key, val, .. } => {
            visit_place_reads(map, on_read);
            on_read(*key);
            on_read(*val);
        }
        IrInst::MapGet { map, key, .. } | IrInst::MapContains { map, key, .. } => {
            on_read(*map);
            on_read(*key);
        }
        IrInst::MapRemove { map, key, .. } => {
            visit_place_reads(map, on_read);
            on_read(*key);
        }
        IrInst::MapLen { map, .. } => on_read(*map),
        IrInst::MapNext { pos, map, .. } => {
            on_read(*pos);
            on_read(*map);
        }
        IrInst::MapEntry { map, pos, .. } => {
            on_read(*map);
            on_read(*pos);
        }
        IrInst::TextNext { pos, text, .. } | IrInst::LinesNext { pos, text, .. } => {
            on_read(*pos);
            on_read(*text);
        }
        IrInst::SplitNext { pos, text, separator, .. } => {
            on_read(*pos);
            on_read(*text);
            on_read(*separator);
        }
        IrInst::PartOf { text, separator, index, .. } => {
            [Some(text), separator.as_ref(), index.as_ref()].into_iter().flatten().for_each(|id| on_read(*id));
        }
        IrInst::StrFromView { view, .. } | IrInst::ViewAsStr { view, .. } => on_read(*view),
        IrInst::StrAsView { str_val, .. } => on_read(*str_val),
        IrInst::StrLen { s, .. } | IrInst::StrTrim { s, .. } | IrInst::StrLines { s, .. } => {
            on_read(*s);
        }
        IrInst::StrByte { s, index, .. } => {
            on_read(*s);
            on_read(*index);
        }
        IrInst::ListSlice { list, start, end, .. } => {
            on_read(*list);
            on_read(*start);
            end.iter().for_each(|end| on_read(*end));
        }
        IrInst::StrSlice { s, start, end, .. } => {
            on_read(*s);
            on_read(*start);
            on_read(*end);
        }
        IrInst::ReadFile { path, .. } => on_read(*path),
        IrInst::NullFail { .. } => {}
        IrInst::AssertFail { msg, .. } => {
            if let Some(m) = msg {
                on_read(*m);
            }
        }
        IrInst::Call { callee, args, .. } => {
            if let IrCallee::Value(v) | IrCallee::Closure { closure: v, .. } = callee {
                on_read(*v);
            }
            for a in args {
                on_read(*a);
            }
        }
        IrInst::Print { args } => {
            for (a, _) in args {
                on_read(*a);
            }
        }
        IrInst::Format { parts, .. } | IrInst::AddFormat { parts, .. } => {
            if let IrInst::AddFormat { text, printed, .. } = inst {
                on_read(*text);
                if let Printed::If(prints) = printed {
                    on_read(*prints);
                }
            }
            for p in parts {
                if let Some((v, _)) = p.value() {
                    on_read(v);
                }
            }
        }
        IrInst::Drop { local, flag } => {
            on_read(*local);
            if let Some(fl) = flag {
                on_read(*fl);
            }
        }
        IrInst::DropParts { flag, parts } => {
            for part in parts {
                visit_place_reads(&part.place, on_read);
                part.unless.iter().for_each(|flag| on_read(*flag));
            }
            if let Some(fl) = flag {
                on_read(*fl);
            }
        }
    }
}

pub fn visit_term_reads(term: &IrTerm, on_read: &mut impl FnMut(LocalId)) {
    match term {
        IrTerm::Branch { cond, .. } | IrTerm::BranchLikely { cond, .. } => on_read(*cond),
        IrTerm::SwitchTag { scrutinee, .. } => on_read(*scrutinee),
        IrTerm::Return(Some(v)) => on_read(*v),
        IrTerm::Jump(_) | IrTerm::Return(None) | IrTerm::Unreachable => {}
    }
}

/// True if `index` can be written as an expression where a place in a list is needed. The code for a wide number has it
/// more than once.
fn is_position(f: &IrFunction, index: LocalId) -> bool {
    !is_wide(&f.locals[index].ty)
}

fn place_uses_scalar_index_only(f: &IrFunction, place: &IrPlace, target: LocalId) -> bool {
    match place {
        IrPlace::Local(id) | IrPlace::Deref(id) => *id != target,
        IrPlace::Const(_) => true,
        IrPlace::Field { base, .. } => place_uses_scalar_index_only(f, base, target),
        IrPlace::Index {
            base,
            index,
            container_ty,
            ..
        } => {
            let idx_ok = *index != target
                || match container_ty {
                    Type::List(_) | Type::Array(..) => is_position(f, *index),
                    _ => matches!(container_ty, Type::Map(..)),
                };
            idx_ok && place_uses_scalar_index_only(f, base, target)
        }
    }
}

fn consumer_supports_fold(f: &IrFunction, bb: &IrBlock, use_idx: usize, target: LocalId) -> bool {
    if use_idx == bb.insts.len() {
        return match &bb.term {
            IrTerm::Branch { cond, .. }
            | IrTerm::BranchLikely { cond, .. }
            | IrTerm::Return(Some(cond)) => *cond == target,
            IrTerm::SwitchTag { scrutinee, .. } => {
                *scrutinee == target
                    && !matches!(
                        f.locals[*scrutinee].ty,
                        Type::Bool | Type::Int(IntType::I128 | IntType::U128)
                    )
            }
            _ => false,
        };
    }
    match &bb.insts[use_idx] {
        IrInst::CopyLocal { src, .. } => *src == target,
        IrInst::Unary { val, .. } => *val == target,
        IrInst::Binary { left, right, .. } => {
            is_foldable_scalar(&f.locals[*left].ty) && (*left == target || *right == target)
        }
        IrInst::Cast { val, .. } => *val == target,
        IrInst::LoadPlace { place, .. } | IrInst::AddrOf { place, .. } => {
            place_uses_scalar_index_only(f, place, target)
        }
        IrInst::StorePlace { place, val } => {
            (*val == target || place_uses_scalar_index_only(f, place, target))
                && place_uses_scalar_index_only(f, place, target)
        }
        IrInst::StrByte { s, index, .. } => {
            *s != target && *index == target && is_position(f, *index)
        }
        IrInst::MakeStruct { fields, .. } | IrInst::MakeEnum { fields, .. } => {
            fields.contains(&target)
        }
        IrInst::MakeSome { val, .. } => *val == target,
        IrInst::MakeOk { val, .. } => *val == Some(target),
        IrInst::MakeErr { err, .. } => *err == target,
        IrInst::ListPush { list, val, .. } => {
            *val == target && place_uses_scalar_index_only(f, list, target)
        }
        IrInst::ListGet { list, index, .. } => *list != target && *index == target && is_position(f, *index),
        IrInst::ArrayInit { elems, .. } => elems.contains(&target),
        IrInst::ArrayGet { arr_ptr, index, .. } => *arr_ptr != target && *index == target && is_position(f, *index),
        IrInst::MapSet { map, key, val, .. } | IrInst::MapGetOrInsert { map, key, val, .. } => {
            (*key == target || *val == target) && place_uses_scalar_index_only(f, map, target)
        }
        IrInst::MapGet { map, key, .. } | IrInst::MapContains { map, key, .. } => {
            *map != target && *key == target
        }
        IrInst::MapRemove { map, key, .. } => {
            *key == target && place_uses_scalar_index_only(f, map, target)
        }
        IrInst::Call { callee, args, .. } => {
            !matches!(callee, IrCallee::Text(_) | IrCallee::List { .. })
                && !matches!(callee, IrCallee::Value(fv) | IrCallee::Closure { closure: fv, .. } if *fv == target)
                && args.contains(&target)
        }
        _ => false,
    }
}

/// Identifies single-use pure scalar instructions within each basic block (plus immutable
/// function-wide scalar `Const` locals) that can be safely folded into their consumer C
/// expressions (much smaller C output, without reordering any observable side effects).
fn analyze_fn_folding(
    f: &IrFunction,
    targeted_bbs: &HashSet<BlockId>,
    check_overflow: bool,
    hoisted_bufs: &HashMap<LocalId, HoistedBuf>,
    addr_taken: &HashSet<LocalId>,
) -> FnFoldPlan {
    let n = f.locals.len();
    let mut def_count = vec![0usize; n];
    let mut use_count = vec![0usize; n];
    let mut all_uses_foldable = vec![true; n];
    let mut signed_neg_uses = vec![false; n];
    let mut signed_arith_partners: Vec<Vec<LocalId>> = vec![Vec::new(); n];

    for pid in f.given() {
        def_count[pid] += 1;
    }

    for bb in &f.blocks {
        if bb.id != 0 && !targeted_bbs.contains(&bb.id) {
            continue;
        }
        for (i, inst) in bb.insts.iter().enumerate() {
            match inst {
                IrInst::Unary {
                    op: UnaryOp::Neg,
                    val,
                    ..
                } if matches!(f.locals[*val].ty, Type::Int(it) if it.is_signed()) => {
                    signed_neg_uses[*val] = true;
                }
                IrInst::Binary {
                    op: BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul,
                    left,
                    right,
                    ..
                } if matches!(f.locals[*left].ty, Type::Int(it) if it.is_signed()) => {
                    signed_arith_partners[*left].push(*right);
                    signed_arith_partners[*right].push(*left);
                }
                _ => {}
            }
            visit_inst_defs(inst, &mut |id| def_count[id] += 1);
            visit_inst_reads(inst, &mut |id| {
                use_count[id] += 1;
                if all_uses_foldable[id] && !consumer_supports_fold(f, bb, i, id) {
                    all_uses_foldable[id] = false;
                }
            });
        }
        let term_idx = bb.insts.len();
        visit_term_reads(&bb.term, &mut |id| {
            use_count[id] += 1;
            if all_uses_foldable[id] && !consumer_supports_fold(f, bb, term_idx, id) {
                all_uses_foldable[id] = false;
            }
        });
    }

    let mut foldable_insts: HashMap<BlockId, HashSet<usize>> = HashMap::new();
    let mut folded_locals: HashSet<LocalId> = HashSet::new();
    let mut fn_const_locals: HashMap<LocalId, IrConst> = HashMap::new();
    let mut fn_const_ints: HashMap<LocalId, (u128, bool, IntType)> = HashMap::new();

    // Pass 1: Fold immutable single-def scalar `Const` locals function-wide when every use site
    // reads through `val_expr`, without creating C compile-time signed integer overflow pairs.
    for bb in &f.blocks {
        if bb.id != 0 && !targeted_bbs.contains(&bb.id) {
            continue;
        }
        for (i, inst) in bb.insts.iter().enumerate() {
            if let IrInst::Const { dst, value } = inst
                && matches!(
                    value,
                    IrConst::Int(..) | IrConst::Float(..) | IrConst::Char(_) | IrConst::Bool(_)
                )
                && is_foldable_scalar(&f.locals[*dst].ty)
                && def_count[*dst] == 1
                && all_uses_foldable[*dst]
                && !addr_taken.contains(dst)
                && !hoisted_bufs.contains_key(dst)
                && !signed_neg_uses[*dst]
                && !signed_arith_partners[*dst]
                    .iter()
                    .any(|&partner| partner == *dst || fn_const_locals.contains_key(&partner))
            {
                foldable_insts.entry(bb.id).or_default().insert(i);
                folded_locals.insert(*dst);
                fn_const_locals.insert(*dst, value.clone());
                if let IrConst::Int(mag, neg, it) = value {
                    fn_const_ints.insert(*dst, (*mag, *neg, *it));
                }
            }
        }
    }

    // Pass 2: Intra-block single-use pure scalar expression folding.
    for bb in &f.blocks {
        if bb.id != 0 && !targeted_bbs.contains(&bb.id) {
            continue;
        }
        let mut written_at: HashMap<LocalId, Vec<usize>> = HashMap::new();
        let mut uses_in_bb: HashMap<LocalId, Vec<usize>> = HashMap::new();
        for (i, inst) in bb.insts.iter().enumerate() {
            visit_inst_defs(inst, &mut |id| written_at.entry(id).or_default().push(i));
            visit_inst_reads(inst, &mut |id| uses_in_bb.entry(id).or_default().push(i));
        }
        let term_idx = bb.insts.len();
        visit_term_reads(&bb.term, &mut |id| {
            uses_in_bb.entry(id).or_default().push(term_idx);
        });

        let mut const_ints: HashMap<LocalId, (u128, bool, IntType)> = HashMap::new();
        let mut folded_deps: HashMap<LocalId, (HashSet<LocalId>, usize)> = HashMap::new();
        let mut bb_set: HashSet<usize> = foldable_insts.remove(&bb.id).unwrap_or_default();

        for (i, inst) in bb.insts.iter().enumerate() {
            if bb_set.contains(&i) {
                update_const_ints_for_inst(inst, addr_taken, &mut const_ints);
                continue;
            }
            let candidate: Option<(LocalId, Vec<LocalId>)> = match inst {
                // It has to stay in a variable of its own.
                IrInst::Binary { dst, .. } if f.in_registers.contains(dst) => None,
                IrInst::Const { dst, value }
                    if !matches!(value, IrConst::StrView(_) | IrConst::StrViewPlace(_))
                        && is_foldable_scalar(&f.locals[*dst].ty) =>
                {
                    Some((*dst, Vec::new()))
                }
                IrInst::CopyLocal { dst, src }
                    if is_foldable_scalar(&f.locals[*dst].ty)
                        && is_foldable_scalar(&f.locals[*src].ty)
                        && !addr_taken.contains(src)
                        && !hoisted_bufs.contains_key(src) =>
                {
                    Some((*dst, vec![*src]))
                }
                IrInst::Unary { dst, op, val, .. }
                    if is_foldable_scalar(&f.locals[*dst].ty)
                        && !(check_overflow
                            && *op == UnaryOp::Neg
                            && matches!(f.locals[*dst].ty, Type::Int(it) if it.is_signed())) =>
                {
                    Some((*dst, vec![*val]))
                }
                IrInst::Binary {
                    dst,
                    op,
                    left,
                    right,
                    ..
                } => {
                    let lty = &f.locals[*left].ty;
                    let safe = is_foldable_scalar(lty)
                        && is_foldable_scalar(&f.locals[*dst].ty)
                        && !(check_overflow
                            && matches!(op, BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul)
                            && matches!(lty, Type::Int(_)))
                        && match (op, lty) {
                            (BinaryOp::Div | BinaryOp::Rem, Type::Int(it)) => const_ints
                                .get(right)
                                .or_else(|| fn_const_ints.get(right))
                                .is_some_and(|&(m, neg, _)| is_safe_const_divisor(*it, m, neg)),
                            _ => true,
                        };
                    safe.then(|| (*dst, vec![*left, *right]))
                }
                IrInst::Cast { dst, val, to }
                    if is_foldable_scalar(&f.locals[*val].ty)
                        && is_foldable_scalar(to)
                        && !(matches!(f.locals[*val].ty, Type::Float(_))
                            && matches!(to, Type::Int(_))) =>
                {
                    Some((*dst, vec![*val]))
                }
                _ => None,
            };

            if let Some((dst, reads)) = candidate
                && def_count[dst] == 1
                && use_count[dst] == 1
                && !addr_taken.contains(&dst)
                && !hoisted_bufs.contains_key(&dst)
                && let Some(u_list) = uses_in_bb.get(&dst)
                && u_list.len() == 1
                && u_list[0] > i
                && consumer_supports_fold(f, bb, u_list[0], dst)
            {
                let u = u_list[0];
                let mut dep_set: HashSet<LocalId> = HashSet::new();
                let mut depth = 1usize;
                for r in reads {
                    if fn_const_locals.contains_key(&r) {
                        continue;
                    }
                    if let Some((r_deps, r_depth)) = folded_deps.get(&r) {
                        dep_set.extend(r_deps.iter().copied());
                        depth = depth.max(*r_depth + 1);
                    } else {
                        dep_set.insert(r);
                    }
                }
                let const_signed_overflow = dep_set.is_empty()
                    && u < bb.insts.len()
                    && match &bb.insts[u] {
                        IrInst::Unary {
                            op: UnaryOp::Neg,
                            val,
                            ..
                        } => {
                            *val == dst
                                && matches!(f.locals[*val].ty, Type::Int(it) if it.is_signed())
                        }
                        IrInst::Binary {
                            op: BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul,
                            left,
                            right,
                            ..
                        } if matches!(f.locals[*left].ty, Type::Int(it) if it.is_signed()) => {
                            let other = if *left == dst { right } else { left };
                            fn_const_locals.contains_key(other)
                                || folded_deps.get(other).is_some_and(|(d, _)| d.is_empty())
                        }
                        _ => false,
                    };
                let conflict = const_signed_overflow
                    || depth > 12
                    || dep_set.iter().any(|dep| {
                        addr_taken.contains(dep)
                            || written_at
                                .get(dep)
                                .is_some_and(|ws| ws.iter().any(|&w| w > i && w < u))
                    });
                if !conflict {
                    bb_set.insert(i);
                    folded_locals.insert(dst);
                    folded_deps.insert(dst, (dep_set, depth));
                }
            }

            update_const_ints_for_inst(inst, addr_taken, &mut const_ints);
        }

        if !bb_set.is_empty() {
            foldable_insts.insert(bb.id, bb_set);
        }
    }

    FnFoldPlan {
        foldable_insts,
        folded_locals,
        fn_const_locals,
        fn_const_ints,
    }
}

/// The name of a closure's type in C. What `from` says in it makes no difference there, and a closure can go where its
/// type has another one.
fn closure_key(f: &FnType) -> String {
    let nothing = vec![Vec::new(); f.params.len()];
    escape(&FnType { param_from: nothing, return_from: None, error_from: None, ..f.clone() }.to_string())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::ast::Program;
    use crate::limit::InTime;
    use crate::{checker, ir, lexer, parser};
    use std::process::Command;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static TEST_COUNTER: AtomicUsize = AtomicUsize::new(0);

    /// `clang -include` puts this before a program, and it reports memory that is never freed. It is the first to include
    /// a system header, so it has to ask for everything that the runtime needs. On Linux, a later `#define` does nothing.
    const LEAK_TRACKER: &str = r#"#define _GNU_SOURCE 1
#include <stdlib.h>
#include <stdio.h>
static long kr_live;
static void kr_rep(void){ if(kr_live) fprintf(stderr,"LEAKED %ld blocks\n",kr_live); }
__attribute__((constructor)) static void kr_ini(void){ atexit(kr_rep); }
static inline void* t_malloc(size_t n){ void*p=malloc(n); if(p)kr_live++; return p; }
static inline void* t_calloc(size_t a,size_t b){ void*p=calloc(a,b); if(p)kr_live++; return p; }
static inline void* t_realloc(void*q,size_t n){ void*p=realloc(q,n); if(!q&&p)kr_live++; return p; }
static inline void t_free(void*p){ if(p)kr_live--; free(p); }
#define malloc t_malloc
#define calloc t_calloc
#define realloc t_realloc
#define free t_free
"#;

    /// The C code for this program must be right. This doesn't make a program from it, so it is fast.
    pub(crate) fn must_compile(prog: &Program, reg: &TypeRegistry) {
        let mut module = ir::lower(prog, reg);
        crate::closures_here::keep_here(&mut module, reg);
        crate::closure_versions::write_out(&mut module);
        ir::verify(&module).unwrap_or_else(|e| panic!("ir verify failed: {e:?}"));
        let c_src = emit_c(&module, reg);
        let mut clang = Command::new("clang")
            .args(["-std=c11", "-fwrapv", "-fexceptions", "-Wall", "-Wextra", "-Werror", "-fsyntax-only", "-x", "c", "-"])
            .stdin(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("clang");
        std::io::Write::write_all(&mut clang.stdin.take().unwrap(), c_src.as_bytes()).unwrap();
        let out = clang.wait_with_output().unwrap();
        let errors = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "the checker accepts this, but its C code is wrong:\n{errors}");
    }

    fn build_and_run(src: &str, cwd: Option<&Path>) -> std::process::Output {
        let tokens = lexer::lex(src).unwrap_or_else(|e| panic!("lex failed: {e:?}"));
        let prog = parser::parse(&tokens).unwrap_or_else(|e| panic!("parse failed: {e:?}"));
        let reg = checker::check(&prog).unwrap_or_else(|e| panic!("check failed: {e:?}"));
        build_and_run_checked(&prog, &reg, cwd)
    }

    fn build_and_run_checked(prog: &Program, reg: &TypeRegistry, cwd: Option<&Path>) -> std::process::Output {
        let mut module = ir::lower(prog, reg);
        let out = build_and_run_module(&module, reg, cwd);
        // The same program, where each function has a version for the closures that it gets.
        if module.functions.iter().any(|f| f.closure.is_some()) {
            crate::closures_here::keep_here(&mut module, reg);
            crate::closure_versions::write_out(&mut module);
            let versions = build_and_run_module(&module, reg, cwd);
            let shown = |out: &std::process::Output| String::from_utf8_lossy(&out.stdout).into_owned();
            assert_eq!(shown(&out), shown(&versions), "the versions for closures do something else");
            assert_eq!(out.status, versions.status);
        }
        out
    }

    fn build_and_run_module(module: &IrModule, reg: &TypeRegistry, cwd: Option<&Path>) -> std::process::Output {
        ir::verify(module).unwrap_or_else(|e| panic!("ir verify failed: {e:?}"));
        let c_src = emit_c(module, reg);

        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let bin = std::env::temp_dir().join(format!(
            "kraken_test_bin_{}_{id}",
            std::process::id()
        ));
        compile_c(&c_src, &bin, true, true, &CParts::default(), &Cpu::default(), None)
            .unwrap_or_else(|e| panic!("clang -Wall -Wextra -Werror failed:\n{e}\n--- C ---\n{c_src}"));

        let mut cmd = Command::new(&bin);
        if let Some(dir) = cwd {
            cmd.current_dir(dir);
        }
        let out = cmd.output_in_time().expect("failed to execute native Kraken binary");
        let _ = fs::remove_file(&bin);
        out
    }

    fn run_stdout(src: &str) -> String {
        let out = build_and_run(src, None);
        assert!(
            out.status.success(),
            "binary exited with {:?}\nstderr: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).expect("utf-8 stdout")
    }

    #[test]
    fn methods_and_from_run() {
        run_programs(include_str!("../tests/programs/methods_run.txt"), 25);
    }

    #[test]
    fn generics_run() {
        run_programs(include_str!("../tests/programs/generics_run.txt"), 25);
    }

    /// `x as int` and all others cut off the decimals. NaN gives 0, and what doesn't fit gives the nearest limit.
    #[test]
    fn decimal_numbers_become_whole_ones_as_in_rust() {
        let mut doubles = vec![0.0, 0.5, 0.999_999_999_999_999_9, 1.0, 1.5, 300.7, 1e10, 1e30, 1e300, f64::MAX, 5e-324, f64::INFINITY];
        let mut singles = vec![0.0f32, 0.5, 0.99999994, 1.0, 1.5, 300.7, 1e10, 1e30, f32::MAX, 1e-45, f32::INFINITY];
        for bits in [7, 8, 15, 16, 31, 32, 63, 64, 127, 128] {
            let limit = 2f64.powi(bits);
            doubles.extend([limit, limit.next_down(), limit.next_up(), limit - 1.0, limit + 1.0, limit - 0.5, limit - 1.5]);
            // 2 to the power of 128 is too large for an `f32`, and becomes infinite.
            let limit = limit as f32;
            singles.extend([limit, limit.next_down(), limit.next_up(), limit - 1.0, limit + 1.0, limit - 0.5, limit - 1.5]);
        }
        doubles.extend(doubles.clone().iter().map(|x| -x));
        singles.extend(singles.clone().iter().map(|x| -x));
        doubles.push(f64::NAN);
        singles.push(f32::NAN);

        let types = ["i8", "i16", "i32", "int", "isize", "i128", "u8", "u16", "u32", "u64", "usize", "u128"];
        macro_rules! in_rust {
            ($all:expr, $($to:ty),*) => {{
                let mut out = String::new();
                $(out += &$all.iter().map(|x| (*x as $to).to_string() + "\n").collect::<String>();)*
                out
            }};
        }
        let of_doubles = in_rust!(doubles, i8, i16, i32, i64, isize, i128, u8, u16, u32, u64, usize, u128);
        let of_singles = in_rust!(singles, i8, i16, i32, i64, isize, i128, u8, u16, u32, u64, usize, u128);
        let literal = |x: String, float: &str| match x.as_str() {
            "NaN" => format!("{float}.nan"),
            "inf" => format!("{float}.inf"),
            "-inf" => format!("-{float}.inf"),
            _ => format!("{x}{float}"),
        };
        let doubles: Vec<String> = doubles.iter().map(|x| literal(format!("{x:?}"), "f64")).collect();
        let singles: Vec<String> = singles.iter().map(|x| literal(format!("{x:?}"), "f32")).collect();

        // Once as numbers that clang knows, once from a list, which it turns into several at a time.
        let mut known = String::new();
        let mut lists = String::new();
        for (float, all) in [("f64", &doubles), ("f32", &singles)] {
            lists += &format!("    let {float}s = [{}]\n", all.join(", "));
            for to in types {
                known.extend(all.iter().map(|x| format!("    print({x} as {to})\n")));
                lists += &format!("    let mut {float}_{to}: [{to}] = []\n    for _ in {float}s {{ {float}_{to}.push(1) }}\n");
                lists += &format!("    for i in 0..{float}s.len() {{ {float}_{to}[i] = {float}s[i] as {to} }}\n");
                lists += &format!("    for x in {float}_{to} {{ print(x) }}\n");
            }
        }
        let want = of_doubles + &of_singles;
        for code in [known, lists] {
            let got = run_stdout(&format!("fn main() {{\n{code}}}\n"));
            let wrong = got.lines().zip(want.lines()).position(|(a, b)| a != b);
            let all = doubles.iter().chain(&singles).count();
            assert_eq!(wrong.map(|at| (at, at % all, got.lines().nth(at), want.lines().nth(at))), None);
            assert_eq!(got.lines().count(), want.lines().count());
        }
    }

    #[test]
    fn values_run() {
        run_programs(include_str!("../tests/programs/values_run.txt"), 1);
    }

    #[test]
    fn functions_run() {
        run_programs(include_str!("../tests/programs/functions_run.txt"), 15);
    }

    #[test]
    fn list_functions_run() {
        run_programs(include_str!("../tests/programs/list_functions_run.txt"), 10);
    }

    #[test]
    fn errors_out_of_closures_run() {
        run_programs(include_str!("../tests/programs/closure_errors_run.txt"), 15);
    }

    #[test]
    fn closures_run() {
        run_programs(include_str!("../tests/programs/closures_run.txt"), 15);
    }

    /// With the hint, clang also takes a closure that is called at several places into its callers. A long one would be there
    /// once for each call, and only make the program larger.
    #[test]
    fn only_short_closures_have_a_hint_for_clang() {
        for (lines, has_hint) in [(1, true), (60, false)] {
            let body = "        sum = (sum ^ x) + x * 3\n".repeat(lines);
            let src = format!(
                "fn twice(n: int, f: &mut fn(int)) {{\n    f(n)\n    f(n + 1)\n}}\n\nfn main() {{\n    let mut sum = 0\n    \
                 twice(3, |x| {{\n{body}    }})\n    print(sum)\n}}\n"
            );
            let prog = parser::parse(&lexer::lex(&src).unwrap()).unwrap();
            let reg = checker::check(&prog).unwrap();
            let c = emit_c(&ir::lower(&prog, &reg), &reg);
            let head = c.lines().find(|line| line.contains("kr_g_closure_S1_Sin_Smain(") && line.ends_with(" {"));
            assert_eq!(head.expect("the closure").contains("static inline "), has_hint, "{lines} lines: {head:?}");
        }
    }

    #[test]
    fn closing_run() {
        run_programs(include_str!("../tests/programs/closing_run.txt"), 30);
    }

    #[test]
    fn values_moved_out_run() {
        run_programs(include_str!("../tests/programs/taken_run.txt"), 11);
        run_programs(include_str!("../tests/programs/moved_run.txt"), 12);
    }

    /// Pointers into separate parts of one value can be used together if nothing is stored in itself.
    #[test]
    fn pointers_to_parts_of_one_value_run() {
        run_programs(include_str!("../tests/programs/parts_run.txt"), 37);
    }

    #[test]
    fn text_methods_run() {
        run_programs(include_str!("../tests/programs/text_run.txt"), 10);
    }

    #[test]
    fn text_in_quotes_as_a_str_runs() {
        run_programs(include_str!("../tests/programs/quoted_run.txt"), 8);
    }

    /// `"a"` where a `str` is needed is the same program as `str("a")`, so it costs the same.
    #[test]
    fn text_in_quotes_is_the_same_as_with_str() {
        let src = r#"
struct User { name: str, nick: str?, tags: [str] }

enum Shape { Named(str) }

fn show(name: str) -> str fails str {
    if name == "x" { fail ~"x"~ }
    return ~"shown"~
}

fn maybe(n: int) -> str? { return n > 1 ? none : ~"yes"~ }

fn main() {
    let mut user = User(name: ~"Ada"~, nick: ~"A"~, tags: [~"b"~, ~"c"~])
    user.tags.push(~"d"~)
    user.name = ~"Bo"~
    user.nick = ~"e"~
    let shape = Shape.Named(~"f"~)
    let mut ages: [str: str] = [~"g"~: ~"h"~]
    ages[~"i"~] = ~"j"~
    let text: str = ~"k"~
    let shown = show(~"x"~) else ~"l"~
    let first = user.tags.len() > 5 ? ~"m"~ : text.copy()
    let last = if user.tags.len() > 5 { text.copy() } else { ~"n"~ }
    let one = when user.tags.len() {
        0 { ~"o"~ }
        1 { ~"p"~ }
        _ { text.copy() }
    }
    let items = [~"q"~, text.copy(), user.tags.len() > 5 ? ~"r"~ : ~"s"~]
    print(user, shape, ages, text, shown, first, last, one, items, maybe(1))
}
"#;
        let c_code = |start: &str, end: &str| {
            // The code has the places of the program, for messages, so both texts are as long.
            let src = src.replace("~\"", start).replace("\"~", end);
            let program = parser::parse(&lexer::lex(&src).expect("lexes")).expect("parses");
            let registry = checker::check(&program).unwrap_or_else(|e| panic!("{e:?}"));
            emit_c(&ir::lower(&program, &registry), &registry)
        };
        assert_eq!(c_code("str(\"", "\")"), c_code("    \"", "\" "));
    }

    #[test]
    fn pointers_to_optionals_run() {
        run_programs(include_str!("../tests/programs/optional_run.txt"), 12);
    }

    #[test]
    fn letters_where_a_u8_is_needed_run() {
        run_programs(include_str!("../tests/programs/letters_run.txt"), 5);
    }

    #[test]
    fn ranges_in_arms_and_loops_run() {
        run_programs(include_str!("../tests/programs/ranges_run.txt"), 6);
    }

    #[test]
    fn bytes_do_what_text_can_do() {
        run_programs(include_str!("../tests/programs/bytes_text_run.txt"), 4);
    }

    #[test]
    fn blocks_after_else_that_go_on_run() {
        run_programs(include_str!("../tests/programs/else_run.txt"), 37);
    }

    #[test]
    fn if_with_a_variable_runs() {
        run_programs(include_str!("../tests/programs/if_let_run.txt"), 20);
        // The `xs` in the block has another length.
        let src = "fn one() -> [int]? { return [7] }\nfn main() {\n    let xs = [1, 2, 3]\n    let k = xs.len()\n    \
                   if let xs = one() { for i in 0..k { print(xs[i]) } }\n}";
        let out = build_and_run(src, None);
        assert!(!out.status.success());
        assert_eq!(String::from_utf8_lossy(&out.stdout), "7\n");
    }

    /// The parts of a text need no list for their number, for one of them, or for a single loop.
    #[test]
    fn parts_of_a_text_without_a_list() {
        // With their loops in many places, `clang -O3` can take longer than anybody waits.
        for (of_lines, counts) in [(false, false), (false, true), (true, false), (true, true)] {
            assert!(parts_helper(of_lines, counts).contains(" KR_NOINLINE "));
        }
        let lists = |body: &str| {
            let src = format!("fn f(text: &str, by: &str, c: bool) {{\n{body}\n}}\nfn main() {{ f(\"a,b\", \",\", true) }}");
            let prog = parser::parse(&lexer::lex(&src).expect("lexes")).expect("parses");
            let reg = checker::check(&prog).unwrap_or_else(|e| panic!("{body}: {e:?}"));
            let c = emit_c(&ir::lower(&prog, &reg), &reg);
            c.matches("= kr_strview_split(").count() + c.matches("= kr_strview_lines(").count()
        };
        for call in ["text.split(by)", "text.split(\",\")", "text.lines()"] {
            let none = [
                "print(PARTS.len())",
                "print(PARTS[0], PARTS[1].len())",
                "for w in PARTS { print(w) }",
                "for w in &PARTS { print(w) }",
                "let ws = PARTS\nfor w in ws { print(w) }",
                "let ws = PARTS\nif c { return }\nfor w in &ws { print(w) }",
                "for _ in 0..2 {\nlet ws = PARTS\nfor w in ws { print(w) }\n}",
            ];
            let one = [
                "let ws = PARTS\nprint(ws[0], ws[1])",
                "let ws = PARTS\nfor w in &ws { print(w) }\nprint(ws.len())",
                "let ws = PARTS\nfor w in &ws { print(w, ws.len()) }",
                "let ws = PARTS\nfor _ in 0..2 { for w in &ws { print(w) } }",
                "let mut ws = PARTS\nws.push(\"c\")\nfor w in ws { print(w) }",
                "print(PARTS)",
            ];
            for (bodies, wanted) in [(&none[..], 0), (&one[..], 1)] {
                for body in bodies {
                    let body = body.replace("PARTS", call);
                    assert_eq!(lists(&body), wanted, "{body}");
                }
            }
        }
    }

    #[test]
    fn a_part_after_the_last_one() {
        for (part, wanted) in [
            ("\"a,b\".split(\",\")[i]", "index 5, len 2"),
            ("\"a\\nb\\nc\".lines()[i]", "index 5, len 3"),
            ("\"\".lines()[0]", "index 0, len 0"),
            // Without the file of the program there are no places, and only these say that a number was negative.
            ("\"a\".split(\",\")[i - 6]", "index 18446744073709551615, len 1"),
        ] {
            let out = build_and_run(&format!("fn main() {{\n    let i = 5\n    print(i)\n    print({part})\n}}"), None);
            let error = String::from_utf8_lossy(&out.stderr);
            assert!(!out.status.success(), "{part}");
            assert!(error.contains(&format!("list index out of bounds: {wanted}")), "{part}: {error}");
        }
    }

    /// `if let x = f(); x < 50 { .. }` costs nothing: it gives the same C code as the long form.
    #[test]
    fn if_with_a_variable_is_the_long_form() {
        let program = |body: &str| {
            let types = "struct Log {\n    name: str\n    auto fn close(self) { print(self.name) }\n}";
            let f = "fn f(n: int) -> int { return n * 10 }\nfn log(n: int) -> Log { return Log(name: f\"{n}\") }";
            let src = format!("{types}\n{f}\nfn main() {{\n    for i in 0..9 {{ {body} }}\n}}");
            let prog = parser::parse(&lexer::lex(&src).expect("lexes")).expect("parses");
            let reg = checker::check(&prog).expect("is right");
            emit_c(&ir::lower(&prog, &reg), &reg)
        };
        let pairs = [
            ("if let x = f(i); x < 50 { print(x) }", "{ let x = f(i); if x < 50 { print(x) } }"),
            (
                "if let x = log(i); i == 1 { continue } else if i == 2 { break } else if let mut y: u8 = 1; y > 3 { y = 2 } else { print(x.name, y) }",
                "{ let x = log(i); if i == 1 { continue } else if i == 2 { break } else { let mut y: u8 = 1; if y > 3 { y = 2 } else { print(x.name, y) } } }",
            ),
            (
                "print(if let x = log(i); i < 3 { x.name.copy() } else if let y = x; true { y.name.copy() } else { str(\"\") })",
                "print({ let x = log(i); if i < 3 { x.name.copy() } else { let y = x; if true { y.name.copy() } else { str(\"\") } } })",
            ),
        ];
        for (short, long) in pairs {
            assert_eq!(program(short), program(long), "{short}");
        }
    }

    #[test]
    fn arms_with_several_values_run() {
        run_programs(include_str!("../tests/programs/patterns_run.txt"), 18);
    }

    #[test]
    fn moved_fields_run() {
        run_programs(include_str!("../tests/programs/fields_run.txt"), 40);
    }

    #[test]
    fn pointers_in_other_fields_do_not_count() {
        run_programs(include_str!("../tests/programs/pointer_fields_run.txt"), 31);
    }

    #[test]
    fn the_way_to_a_pointer_can_still_be_read() {
        run_programs(include_str!("../tests/programs/view_locks_run.txt"), 25);
    }

    #[test]
    fn stored_views_of_data_behind_a_mut_run() {
        run_programs(include_str!("../tests/programs/stored_views_run.txt"), 41);
    }

    #[test]
    fn pointers_to_parts_run() {
        run_programs(include_str!("../tests/programs/pointers_to_parts_run.txt"), 31);
    }

    #[test]
    fn values_of_branches_run() {
        run_programs(include_str!("../tests/programs/branch_values_run.txt"), 7);
    }

    /// Ordinary programs in which a function gets several pointers in one struct.
    #[test]
    fn structs_with_pointers_run() {
        run_programs(include_str!("../tests/programs/structs_with_pointers_run.txt"), 13);
    }

    #[test]
    fn parts_that_run_sometimes_or_later_run() {
        run_programs(include_str!("../tests/programs/order_run.txt"), 31);
    }

    #[test]
    fn list_changes_run() {
        run_programs(include_str!("../tests/programs/lists_run.txt"), 18);
    }

    /// A position is checked, also in a loop over the positions of a list that gets shorter.
    #[test]
    fn list_changes_check_positions() {
        let change = |line: &str| {
            format!("fn main() {{\n    let mut xs = [1, 2]\n    let before = -1\n    for i in 0..xs.len() {{\n        {line}\n        print(xs[i])\n    }}\n}}")
        };
        let lines = [
            ("xs.insert(3, 5)", "index 3, len 2"),
            // Without the file of the program there are no places, and only these say that a number was negative.
            ("xs.insert(before, 5)", "index 18446744073709551615, len 2"),
            ("xs.remove(0)", "index 1, len 0"),
            ("xs.clear()", "index 0, len 0"),
            ("xs.truncate(1)", "index 1, len 1"),
            ("xs.remove_range(0, 1)", "index 1, len 0"),
            ("xs.remove_range(0, 3)", "list part out of bounds: 0..3, len 2"),
            ("xs.remove_range(2, 1)", "list part starts at 2, but ends at 1"),
            ("xs.remove_range(before, 1)", "list part out of bounds: 18446744073709551615..1, len 2"),
            ("xs.remove_range(1, before)", "list part out of bounds: 1..18446744073709551615, len 2"),
            ("xs.remove_range(3, 3)", "list part out of bounds: 3..3, len 2"),
            ("replace(&mut xs, [])", "index 0, len 0"),
        ];
        for (line, want) in lines {
            let out = build_and_run(&change(line), None);
            let err = String::from_utf8_lossy(&out.stderr);
            assert!(!out.status.success() && err.contains(want), "{line}: {err}");
        }
    }

    /// `return f(..);` in C writes the result right to where the caller wants it. With a variable, clang copies it.
    #[test]
    fn a_result_with_the_same_type_is_handed_on() {
        let start = "struct User { id: int, name: str, tags: [str] }\nstruct Error { text: str, line: int }\n\
                     fn read(n: int) -> User fails Error { return User(id: n, name: f\"{n}\", tags: []) }\n\
                     fn check(n: int) fails Error { if n > 2 { fail Error(text: str(\"large\"), line: n) } }\n\
                     fn make(n: int) -> User { return User(id: n, name: f\"{n}\", tags: []) }\n";
        let c_of = |f: &str| {
            let src = format!("{start}{f}\nfn main() {{}}\n");
            let program = parser::parse(&lexer::lex(&src).expect("lexes")).expect("parses");
            let registry = checker::check(&program).unwrap_or_else(|e| panic!("{f}: {e:?}"));
            let c = emit_c(&ir::lower(&program, &registry), &registry);
            let at = c.rfind(" kr_fn_f(").expect("the function");
            let start = c[..at].rfind('\n').map_or(0, |end| end + 1);
            c[start..].split("\n}\n").next().unwrap_or("").to_string()
        };
        let handed_on = [
            "fn f(n: int) -> User fails Error { return try read(n) }",
            "fn f(n: int) -> User fails Error { let user = try read(n); return user }",
            "fn f(n: int) -> User fails Error { let user = read(n) else err { fail err }; return user }",
            "fn f(n: int) fails Error { try check(n) }",
            "fn f(n: int) fails Error { if n > 1 { try check(n) } }",
        ];
        for f in handed_on {
            let c = c_of(f);
            let is_direct = c.starts_with("KR_NO_JUMPS ") && c.contains("    KR_NOMERGE return /*@1*/kr_fn_");
            assert!(is_direct && !c.contains(".u."), "{f}:\n{c}");
        }
        // The list has to be closed first. But the result stays in one piece.
        let c = c_of("fn f(n: int) -> User fails Error { let xs = [n]; return try read(xs[0]) }");
        assert!(c.contains(" = /*@1*/kr_fn_read(") && !c.contains(".u.") && !c.contains("KR_NO_JUMPS"), "{c}");
        // These need the value or the error itself, or can't fail at all.
        let others = [
            "fn f(n: int) -> User? fails Error { return try read(n) }",
            "fn f(n: int) -> int fails Error { let user = try read(n); return user.id }",
            "fn f(n: int) -> User fails Error { let mut user = try read(n); user.id += 1; return user }",
            "fn f(n: int) -> User fails Error { let user = read(n) else { return try read(n + 1) }; return user }",
        ];
        for f in others {
            let c = c_of(f);
            assert!(c.contains(".u.ok"), "{f}:\n{c}");
        }
        assert!(!c_of("fn f(n: int) -> User { return make(n) }").contains("KR_NO_JUMPS"));
    }

    /// Only a function that gives a part of its large argument on has to stay in the list of calls. The others can become a
    /// loop, as those with a small argument. If it does both, only the call with the part comes back.
    #[test]
    #[cfg(target_arch = "x86_64")]
    fn a_function_that_gives_a_part_of_its_argument_on_makes_no_jump() {
        let start = "struct User { id: int, name: str, tags: [str] }\n\
                     fn make(n: int) -> User { return User(id: n, name: f\"{n}\", tags: []) }\n\
                     fn age(user: User, n: int) -> int { return user.id + n }\n";
        let c_of = |f: &str| {
            let src = format!("{start}{f}\nfn main() {{}}\n");
            let program = parser::parse(&lexer::lex(&src).expect("lexes")).expect("parses");
            let registry = checker::check(&program).unwrap_or_else(|e| panic!("{f}: {e:?}"));
            let c = emit_c(&ir::lower(&program, &registry), &registry);
            let at = c.rfind(" kr_fn_f(").expect("the function");
            let start = c[..at].rfind('\n').map_or(0, |end| end + 1);
            c[start..].split("\n}\n").next().unwrap_or("").to_string()
        };
        let comes_back = |f: &str| c_of(f).matches("KR_COMES_BACK").count();
        let makes_none = |f: &str| {
            assert_eq!(comes_back(f), 0, "{f}");
            c_of(f).starts_with("KR_NO_JUMPS ")
        };
        assert!(makes_none("fn f(o: User?) -> int { let user = o else { return 0 }; return age(user, 1) }"));
        assert!(!makes_none("fn f(user: User) -> int { return age(user, 1) }"));
        assert!(!makes_none("fn f(user: User, n: int) -> int { return n == 0 ? age(user, 1) : f(user, n - 1) }"));
        assert!(!makes_none("fn f(n: int) -> int { let user = make(n); return age(user, 1) }"));
        // It gives all of it on as well.
        let both = "fn f(o: User?, n: int) -> int { if n > 0 { return f(o, n - 1) }; let user = o else { return 0 }; return age(user, 1) }";
        let c = c_of(both);
        let lines: Vec<&str> = c.lines().collect();
        let after = |call: &str| lines[lines.iter().position(|line| line.contains(call)).expect(call) + 1];
        assert!(!c.starts_with("KR_NO_JUMPS ") && comes_back(both) == 1, "{c}");
        assert!(after("*/kr_fn_age(").contains("KR_COMES_BACK") && !after("*/kr_fn_f(").contains("KR_COMES_BACK"), "{c}");
    }

    #[test]
    fn loops_run() {
        run_programs(include_str!("../tests/programs/loops_run.txt"), 20);
    }

    #[test]
    fn lengths_made_of_constants_run() {
        run_programs(include_str!("../tests/programs/lengths_run.txt"), 5);
    }

    #[test]
    fn traits_run() {
        run_programs(include_str!("../tests/programs/traits_run.txt"), 8);
    }

    #[test]
    fn self_run() {
        run_programs(include_str!("../tests/programs/self_run.txt"), 5);
    }

    #[test]
    fn limits_run() {
        run_programs(include_str!("../tests/programs/limits_run.txt"), 5);
    }

    #[test]
    fn slices_run() {
        run_programs(include_str!("../tests/programs/slices_run.txt"), 8);
    }

    #[test]
    fn bytes_run() {
        run_programs(include_str!("../tests/programs/bytes_run.txt"), 10);
    }

    #[test]
    fn equality_run() {
        run_programs(include_str!("../tests/programs/equality_run.txt"), 7);
    }

    /// The lines at the start of `main`, a value, and whether every way of showing it works. Without that, some ways are
    /// errors, such as an optional in a text.
    const KINDS: [(&str, &str, bool); 62] = [
        ("let x: i8 = 7", "x", true),
        ("let x: u8 = 7", "x", true),
        ("let x: i128 = 7", "x", true),
        ("let x: u128 = 7", "x", true),
        ("let x: usize = 7", "x", true),
        ("let x: f32 = 1.5", "x", true),
        ("", "1.5", true),
        ("", "'a'", true),
        ("", "true", true),
        ("let x = str(\"a\")", "x", true),
        ("", "\"a\"", true),
        ("let mut s = str(\"a\")\n let x = &mut s", "x", true),
        ("", "double", true),
        ("", "nothing", true),
        ("", "Own.string", true),
        ("", "generic[int]", true),
        ("let x = double", "x", true),
        ("let g = double\n let x = &g", "x", true),
        ("let g = double\n let p = &g\n let x = &p", "x", true),
        ("let mut g = double\n let x = &mut g", "x", true),
        ("let x = [double]", "x", true),
        ("let x = [double]", "x[0]", true),
        ("let x: [fn(int) -> int; 2] = [double, double]", "x", true),
        ("let x = [\"a\": double]", "x", true),
        ("let x = Pair(a: double, b: none)", "x", true),
        ("let x = Pair(a: double, b: none)", "x.a", true),
        ("let x = Pair(a: double, b: none)", "x.b", false),
        ("let x: (fn(int) -> int)? = double", "x", false),
        ("let g: (fn(int) -> int)? = double\n let x = &g", "x", false),
        ("let x: (fn(int) -> int)? = double", "(x else double)", true),
        ("let l: [u8] = [0u8]\n let x = getenv(&l) else { return }", "x", true),
        ("let l: [u8] = [0u8]\n let p = getenv(&l) else { return }\n let x = &p", "x", true),
        ("let l: [u8] = [0u8]\n let p = getenv(&l) else { return }\n let x = [p]", "x", true),
        ("let l: [u8] = [0u8]\n let x = getenv(&l)", "x", false),
        ("let x: int? = 1", "x", false),
        ("let x: int?? = 1", "x", false),
        ("", "none", false),
        ("", "fails_with()", false),
        ("", "nothing()", false),
        ("", "0..3", false),
        ("", "[]", false),
        ("", "[:]", false),
        ("", "return", false),
        ("", "Color.Mixed", false),
        ("", "Own", false),
        ("", "print", false),
        ("", "sync", false),
        ("let x = [1, 2]", "x", true),
        ("let l = [1, 2]\n let x = l[..]", "x", true),
        ("let x: [int; 0] = []", "x", true),
        ("let x: [int?] = [1, none]", "x", true),
        ("let x = [1: [\"a\": [1]]]", "x", true),
        ("let x = Own(n: 1)", "x", true),
        ("let o = Own(n: 1)\n let x = &o", "x", true),
        ("let x = Color.Mixed(1, str(\"a\"))", "x", true),
        ("let x = Color.Red", "x", true),
        ("let x = Empty()", "x", true),
        ("let x = sync.mutex(1)", "x", true),
        ("let x = sync.mutex(double)", "x", true),
        ("let x = sync.shared(double)", "x", true),
        ("let x = sync.channel[fn(int) -> int](1)", "x", true),
        ("let mut x: collections.Deque[fn(int) -> int] = collections.Deque.new()\n x.push_back(double)", "x", true),
    ];

    /// Every kind of type in every way to show it. Either it works, or it is an error in the program. The compiler itself
    /// never ends with a panic.
    #[test]
    fn every_type_can_be_shown_or_is_an_error() {
        const START: &str = "extern \"C\" from \"stdlib.h\" { fn getenv(name: *u8) -> *mut u8? }
struct Own { n: int }
impl Debug for Own { fn string(&self) -> str { return f\"own {self.n}\" } }
enum Color { Red, Mixed(r: int, name: str) }
struct Pair[T] { a: T, b: T? }
struct Empty {}
fn double(n: int) -> int { return n * 2 }
fn nothing() {}
fn fails_with() -> int fails str { fail str(\"no\") }
fn generic[T](x: T) { print(x, x.string(), f\"{x}\") }
";
        const LIBRARY: &str = "import \"std/sync\"\nimport \"std/collections\"\n";
        let good = [
            "print(X, X)",
            "print(f\"{X}\")",
            "print(1, f\"a{X}b{X}\", 2)",
            "print(f\"{X}\".len())",
            "print((X).string())",
            "let mut t = str(\"t\")\n t.push_str(f\"-{X}\")",
            "print(f\"{[1]}{X}\")",
        ];
        let others = ["print(f\"{X:.2}\")", "print(f\"{X:05}\")", "print(f\"{X:x}\")", "print([X])", "generic(X)"];
        // True if there is no error in it.
        let make = |before: &str, ways: &str| {
            // Only a few need the library, and reading it takes most of the time.
            let needs_library = ["sync", "collections"].iter().any(|name| before.contains(name) || ways.contains(name));
            let library = if needs_library { LIBRARY } else { "" };
            let src = format!("--- main.kr\n{library}{START}fn main() {{\n {before}\n {ways}\n}}\n");
            let made = std::panic::catch_unwind(|| {
                let (program, registry, errors) = crate::modules::tests::project_in(&src).check_all();
                if errors.is_empty() {
                    let module = ir::lower(&program, &registry);
                    ir::verify(&module).unwrap_or_else(|e| panic!("{e:?}"));
                    emit_c(&module, &registry);
                }
                errors.is_empty()
            });
            made.unwrap_or_else(|_| panic!("the compiler ends with a panic:\n{src}"))
        };
        let try_all = |&(before, value, works): &(&str, &str, bool)| {
            let with = |way: &str| way.replace('X', value);
            if works {
                assert!(make(before, &good.map(with).join("\n ")), "this has to work: {before} {value}");
            } else {
                good.iter().for_each(|way| _ = make(before, &with(way)));
            }
            others.iter().for_each(|way| _ = make(before, &with(way)));
        };
        std::thread::scope(|s| {
            for part in KINDS.chunks(KINDS.len().div_ceil(4)) {
                s.spawn(move || part.iter().for_each(try_all));
            }
        });
    }

    /// Only a program that asks how long ago the stop was has the code that writes it down. This is so in one C file, in
    /// several, and for `kraken test`.
    #[test]
    fn the_time_of_the_stop_is_only_there_if_needed() {
        let c_of = |body: &str, in_test: bool| {
            let start = if in_test { "test \"one\"" } else { "fn main()" };
            let src = format!("--- main.kr\nimport \"std/net\"\n{start} {{\n {body}\n}}\n");
            let (program, registry, errors) = crate::modules::tests::project_in(&src).check();
            assert!(errors.is_empty(), "{errors:?}");
            let mut module = if in_test { ir::lower_tests(&program, &registry) } else { ir::lower(&program, &registry) };
            // As in a real build. Before this, the module has all functions of `std/net`.
            assert!(crate::unused::remove_unused_std(&mut module, &registry));
            let parts = emit_c_sharded(&module, &registry, false, in_test, true, "", "");
            [emit_c(&module, &registry), parts.std_main_shard.expect("has std/net")]
        };
        for in_test in [false, true] {
            for c in c_of("print(net.stopping())", in_test) {
                assert!(!c.contains("#define KR_STOP_TIME 1"));
            }
            for c in c_of("print(net.stopping_ms())", in_test) {
                assert!(c.contains("#define KR_STOP_TIME 1"));
            }
        }
    }

    /// What clang puts inside of what when it reads JSON. `never_inline` and `fn_sig_string` know these functions of the library by
    /// their names, and without the marks reading took up to 10 % longer.
    #[test]
    fn the_reader_of_a_json_has_its_marks() {
        let src = "--- main.kr\nimport \"std/json\"\nfn main() {\n let x: json.Json = json.parse(\"[1.5]\") else _ { return }\n print(x)\n}\n";
        let (program, registry, errors) = crate::modules::tests::project_in(src).check();
        assert!(errors.is_empty(), "{errors:?}");
        let module = ir::lower(&program, &registry);
        let parts = emit_c_sharded(&module, &registry, false, false, true, "", "");
        let marks = |c: &str, name: &str| {
            let has_name = |line: &&str| line.ends_with('{') && line.contains(&format!(" {name}("));
            let line = c.lines().find(has_name).unwrap_or_else(|| panic!("no {name}"));
            (line.contains("KR_NOINLINE"), line.contains("always_inline"))
        };
        let entries = ["any__value", "open__value", "single__value"].map(|name| format!("kr_g_std_Fjson_K_K{name}"));
        let number = "kr_g_std_Fjson_K_KParser_Mrest__of__float";
        let one = emit_c(&module, &registry);
        let several = parts.std_main_shard.iter().chain(&parts.user_shards).cloned().collect::<String>();
        for entry in &entries {
            assert_eq!([marks(&one, entry), marks(&several, entry)], [(false, false), (true, false)], "{entry}");
        }
        assert_eq!([marks(&one, number), marks(&several, number)], [(false, true), (false, false)]);
    }

    /// A `Json` is written and copied in four parts of 8 bytes. When clang wrote the first one in smaller pieces, a program that read
    /// it at once waited for that, and reading only `{}` took up to 40 % longer.
    #[test]
    fn a_json_goes_from_place_to_place_in_whole_parts() {
        let src = "--- main.kr\nimport \"std/json\"\nfn main() {\n let x: json.Json = json.parse(\"[1.5]\") else _ { return }\n print(x)\n}\n";
        let (program, registry, errors) = crate::modules::tests::project_in(src).check();
        assert!(errors.is_empty(), "{errors:?}");
        let c = emit_c(&ir::lower(&program, &registry), &registry);
        for name in ["put", "taken"] {
            let start = c.lines().position(|line| line.ends_with('{') && line.contains(&format!(" kr_g_std_Fjson_K_K{name}(")));
            let body: Vec<&str> = c.lines().skip(start.expect(name)).take_while(|line| *line != "}").collect();
            assert!(body.iter().any(|line| line.contains("uint64_t part[4];")), "{body:?}");
            assert!(body.iter().any(|line| line.contains("__asm__(\"\" : \"+r\"(part[0])")), "{body:?}");
        }
    }

    /// Base64 and hex take 16 bytes at a time in every program, also in one that is compiled in parts. Without what they need
    /// for it, they would take one after the other, which gives the same results.
    #[test]
    fn a_large_program_has_the_fast_base64_too() {
        let src = "--- main.kr\nimport \"std/encoding\"\nfn main() {\n print(encoding.encode_base64(\"abc\".bytes()))\n}\n";
        let (program, registry, errors) = crate::modules::tests::project_in(src).check_all();
        assert!(errors.is_empty(), "{errors:?}");
        let module = ir::lower(&program, &registry);
        let parts = emit_c_sharded(&module, &registry, false, false, true, "", "");
        for c in [emit_c(&module, &registry), parts.std_main_shard.expect("has std/encoding")] {
            let fast = c.find("#define KR_UTF8_FAST 1").expect("the fast way");
            assert!(fast < c.find("#ifndef KR_STD_BYTES").expect("std/encoding"));
        }
    }

    /// See `asks_for_overflow`. Another function that gives a `T?` gets no hint.
    #[test]
    fn clang_knows_that_a_checked_result_is_nearly_always_there() {
        let has_hint = |body: &str| {
            let src = format!("--- main.kr\nfn some(a: int) -> int? {{ return if a > 3 {{ a }} else {{ none }} }}\nfn main() {{\n let mut a = 5\n for i in 0..9 {{ {body} }}\n print(a)\n}}\n");
            let (program, registry, errors) = crate::modules::tests::project_in(&src).check_all();
            assert!(errors.is_empty(), "{errors:?}");
            emit_c(&ir::lower(&program, &registry), &registry).contains("(bool)(KR_LIKELY(")
        };
        for op in ["add", "sub", "mul"] {
            assert!(has_hint(&format!("a = a.checked_{op}(i) else 7")), "{op}");
        }
        assert!(!has_hint("a = some(a + i) else 7"));
    }

    /// The state for random numbers is only in programs with `std/random`. With tasks, `kr_random_place` looks it up again
    /// after each wait: otherwise a task that goes on in another thread changes the state of the old thread.
    #[test]
    fn random_numbers_of_a_thread_are_looked_up_after_each_wait() {
        let c_of = |modules: &[&str], body: &str| {
            let imports: String = modules.iter().map(|module| format!("import \"std/{module}\"\n")).collect();
            let src = format!("--- main.kr\n{imports}fn main() {{\n {body}\n}}\n");
            let (program, registry, errors) = crate::modules::tests::project_in(&src).check_all();
            assert!(errors.is_empty(), "{errors:?}");
            emit_c(&ir::lower(&program, &registry), &registry)
        };
        assert!(!c_of(&[], "print(1)").contains("kr_random_step"));
        let alone = c_of(&["random"], "print(random.int(1, 6))");
        assert!(alone.contains("return kr_random_step();") && !alone.contains("#define KR_RANDOM_TASKS 1"));
        let with_tasks = c_of(&["random", "sync"], "print(random.int(1, 6))\n sync.yield_now()");
        assert!(with_tasks.contains("return kr_random_step();") && with_tasks.contains("#define KR_RANDOM_TASKS 1"));
        assert!(KRAKEN_RANDOM_H.contains("KrRandomState* state = kr_random_place(kr_random_moved);"));
        let shuffled = c_of(&["random"], "print(random.shuffled([1, 2, 3]))");
        assert!(shuffled.contains("#if defined(__OPTIMIZE__)\n    if (KR_UNLIKELY(v0 >= v1)) __builtin_trap();\n#else\n"));
    }

    /// An own `string` of a type gives back all memory that it takes, also after a crash. So does an error that a `try`
    /// turns into another one.
    #[test]
    fn own_strings_give_back_their_memory() {
        let mut all = checker::tests::programs(include_str!("../tests/programs/debug_run.txt"));
        all.extend(checker::tests::programs(include_str!("../tests/programs/try_run.txt")));
        let run = |(name, src, want): &(&str, String, String)| {
            let (program, registry, errors) = crate::modules::tests::project_in(src).check_all();
            assert!(errors.is_empty(), "{name}: {errors:?}");
            run_in_all_modes(&program, &registry, &format!("{want}\n"), true, name.contains("crashes"));
        };
        std::thread::scope(|s| {
            for part in all.chunks(all.len().div_ceil(4)) {
                s.spawn(move || part.iter().for_each(run));
            }
        });
    }

    /// The text of a large value is printed in pieces. None of them can be lost or come twice.
    #[test]
    fn large_values_are_printed_whole() {
        let src = r#"--- main.kr
struct Item { n: int, text: str }

impl Debug for Item {
    fn string(&self) -> str { return f"item {self.n} {self.text}" }
}

fn main() {
    let mut all: [Item] = []
    let mut text = str("")
    for n in 0..3000 {
        if n % 100 == 0 { text.push_str(f"é{n}\"") }
        all.push(Item(n: n, text: text.copy()))
    }
    let as_text = f"{all} {text} {[text.copy()]} {all[2999]}"
    print(all, text, [text.copy()], all[2999])
    print(as_text)
}
"#;
        let project = crate::modules::tests::project_in(src);
        let (program, registry, errors) = project.check_all();
        assert!(errors.is_empty(), "{errors:?}");
        let out = build_and_run_checked(&program, &registry, None);
        let out = String::from_utf8(out.stdout).expect("text");
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].len() > 200_000 && lines[0] == lines[1], "{} and {}", lines[0].len(), lines[1].len());
    }

    /// Runs every program in a file of `tests/programs`, and compares what it prints.
    #[test]
    fn modules_run() {
        let mut all = checker::tests::programs(include_str!("../tests/programs/modules_run.txt"));
        all.extend(checker::tests::programs(include_str!("../tests/programs/loops_modules_run.txt")));
        all.extend(checker::tests::programs(include_str!("../tests/programs/traits_modules_run.txt")));
        all.extend(checker::tests::programs(include_str!("../tests/programs/limits_modules_run.txt")));
        all.extend(checker::tests::programs(include_str!("../tests/programs/debug_run.txt")));
        all.extend(checker::tests::programs(include_str!("../tests/programs/try_run.txt")));
        assert!(all.len() > 23);
        let run = |(name, src, want): &(&str, String, String)| {
            let project = crate::modules::tests::project_in(src);
            let mistakes: Vec<_> = project.errors().collect();
            assert!(mistakes.is_empty(), "{name}: {mistakes:?}");
            let (program, registry, errors) = project.check_all();
            assert!(errors.is_empty(), "{name}: {errors:?}");
            let out = build_and_run_checked(&program, &registry, None);
            assert_eq!(String::from_utf8_lossy(&out.stdout).trim_end(), want, "{name}");
        };
        std::thread::scope(|s| {
            for part in all.chunks(all.len().div_ceil(4)) {
                s.spawn(move || part.iter().for_each(run));
            }
        });
    }

    /// The functions of the runtime that the C code has with `fn main()`, but not if the same lines are in a `test`.
    fn missing_in_a_test(src: &str) -> Vec<String> {
        let functions = |src: &str, in_test: bool, in_parts: bool| -> HashSet<String> {
            let prog = parser::parse(&lexer::lex(src).unwrap()).unwrap();
            let reg = checker::check(&prog).unwrap_or_else(|e| panic!("{e:?}\n{src}"));
            let mut module = if in_test { ir::lower_tests(&prog, &reg) } else { ir::lower(&prog, &reg) };
            crate::closures_here::keep_here(&mut module, &reg);
            crate::closure_versions::write_out(&mut module);
            let code = if in_parts {
                let c = emit_c_sharded(&module, &reg, false, in_test, true, "", "");
                [c.shared_header, c.helpers_shard, c.std_main_shard.unwrap_or_default()].concat()
            } else {
                emit_program(&module, &reg, false, in_test).0
            };
            let starts = code.lines().filter(|line| line.ends_with('{') && line.starts_with(|c: char| c.is_alphabetic()));
            let words = starts.flat_map(|line| line.split_inclusive('(').filter_map(|part| part.strip_suffix('(')));
            let names = words.filter_map(|part| part.rsplit(|c: char| !c.is_alphanumeric() && c != '_').next());
            // `kr_fn_main` and its loops, sorts and closures have another name in a test.
            names.filter(|name| name.starts_with("kr_") && !name.contains("main")).map(str::to_string).collect()
        };
        let test = src.replacen("fn main() {", "test \"main\" {", 1);
        if test == src {
            return Vec::new();
        }
        let missing = |in_parts: bool| {
            let there = functions(&test, true, in_parts);
            functions(src, false, in_parts).into_iter().filter(|name| !there.contains(name)).collect::<Vec<_>>()
        };
        [missing(false), missing(true)].concat()
    }

    fn run_programs(file: &str, at_least: usize) {
        let all = checker::tests::programs(file);
        assert!(all.len() > at_least);
        std::thread::scope(|s| {
            for part in all.chunks(all.len().div_ceil(4)) {
                s.spawn(move || {
                    for (name, src, want) in part {
                        assert_eq!(run_stdout(src).trim_end(), want, "{name}:\n{src}");
                        assert_eq!(missing_in_a_test(src), Vec::<String>::new(), "{name}");
                    }
                });
            }
        });
    }

    /// Clang calls a pure function once where a program asks the same thing twice. That is only right if it changes nothing.
    #[test]
    fn only_comparisons_that_just_read_are_pure() {
        let src = "struct Plain { all: [int; 9] }\n\
                   struct Texts { all: [int; 9], name: str, more: [Plain?], other: &Plain }\n\
                   struct Own { all: [int; 9], n: int\n    fn equals(&self, other: &Own) -> bool { print(self.n); return self.n == other.n }\n}\n\
                   struct Around { all: [int; 9], own: [Own] }\n\
                   struct Mapped { all: [int; 9], by: [str: int] }\n\
                   struct Tree { all: [int; 9], below: [Tree] }\n\
                   fn same[T](a: &T) -> bool { return *a == a.copy() }\n\
                   fn main() {\n    let all = [1; 9]\n    let plain = Plain(all: all)\n    let own = Own(all: all, n: 1)\n    \
                   print(same(&Texts(all: all, name: \"a\", more: [], other: &plain)), same(&Around(all: all, own: [own])))\n    \
                   print(same(&Mapped(all: all, by: [\"a\": 1])), same(&Tree(all: all, below: [])))\n}\n";
        let program = parser::parse(&lexer::lex(src).unwrap()).unwrap();
        let registry = checker::check(&program).unwrap_or_else(|found| panic!("{found:?}"));
        let parts = emit_c_sharded(&ir::lower(&program, &registry), &registry, false, false, true, "", "");
        let is_pure = |name: &str| {
            let start = format!("extern bool kr_eq_S_{name}(");
            let line = parts.shared_header.lines().find(|line| line.starts_with(&start)).unwrap_or_else(|| panic!("no {start}"));
            assert!(line.contains("const* a"), "{line}");
            line.contains("__pure__")
        };
        assert!(["Plain", "Texts"].iter().all(|name| is_pure(name)));
        assert!(!["Own", "Around", "Mapped", "Tree"].iter().any(|name| is_pure(name)));
    }

    /// A branch would keep clang from working on many items of a list at once.
    #[test]
    fn a_short_comparison_of_variables_needs_no_branch() {
        // The functions of the program from tests/programs whose right side can crash, or do something that can be seen.
        let waits = "optional field deep pointer item letter divides rest sum less times minus shifted smaller moved";
        let all = checker::tests::programs(include_str!("../tests/programs/values_run.txt"));
        let name = "the_right_side_of_and_and_or_waits_if_something_can_happen";
        let (_, src, _) = all.iter().find(|(this, ..)| *this == name).unwrap();
        let src = format!(
            "{src}
fn life(now: u8, near: u8) -> bool {{ return near == 3 || (near == 2 && now == 1) }}
fn within(x: f64) -> bool {{ return !(x < 1.0) && x < 2.0 }}
fn is_letter(c: u8) -> bool {{ return (c >= 97 && c <= 122) || (c >= 65 && c <= 90) || c == 95 }}
fn seldom(x: i32, y: i32, z: i32) -> bool {{ return x == 77 && (y == 5 || z == 7) }}
fn wide(x: int, y: int) -> bool {{ return x >= 500 && y < 500 }}
const NAME = \"one\"
const OTHER = \"two\"
const MOST = 50u8
fn texts(x: u8) -> bool {{ return x == 77 && NAME == OTHER }}
fn below(x: u8, y: u8) -> bool {{ return x == 77 && y < MOST }}
fn counts(x: u8, y: u8) -> int {{ let mut n = 1; if x >= 1 && y < 50 {{ n += 1 }}; return n }}
fn counts_u16(x: u16, y: u16) -> int {{ let mut n = 1; if x >= 1 && y < 50 {{ n += 1 }}; return n }}
fn counts_few(x: u8, y: u8) -> i32 {{ let mut n = 1i32; if x >= 1 && y < 50 {{ n += 1 }}; return n }}
fn calculates(x: u8, y: u8) -> int {{ let mut n = 1; if x >= 1 && y < 50 {{ n = n * 31 + 7 }}; return n }}
fn chooses(x: u8, y: u8) -> int {{ let mut n = 1; n += (x >= 1 && y < 50) ? 1 : 0; return n }}
fn converts(x: u8, y: u8) -> int {{ let mut n = 1; n += (x >= 1 && y < 50) as int; return n }}
fn named(x: u8, y: u8) -> int {{ let mut n = 1; let hit = x >= 1 && y < 50; if hit {{ n += 1 }}; return n }}
fn named_twice(x: u8, y: u8) -> int {{ let mut n = 1; let hit = x >= 1 && y < 50; if hit && n > 0 {{ n += 1 }}; return n }}
"
        );
        let prog = parser::parse(&lexer::lex(&src).unwrap()).unwrap();
        let reg = checker::check(&prog).unwrap();
        let code = emit_c(&ir::lower(&prog, &reg), &reg);
        // A function that reads a list can have its code in a second one.
        let branches = |name: &str| {
            let [this, second] = [format!("kr_fn_{name}("), format!("kr_fn_{name}__noalias(")];
            let (mut found, mut is_inside, mut count) = (false, false, 0);
            for line in code.lines() {
                if line.ends_with('{') && !line.starts_with(' ') {
                    is_inside = line.contains(&this) || line.contains(&second);
                    found |= is_inside;
                }
                count += usize::from(is_inside && line.contains("if ("));
            }
            assert!(found, "no function {name}");
            count
        };
        for name in ["life", "within", "is_letter"] {
            assert_eq!(branches(name), 0, "{name}");
        }
        for name in waits.split(' ') {
            assert!(branches(name) > 0, "{name}");
        }
        // This would read two more variables each time. Then its inner part gets a branch as well.
        assert_eq!(branches("seldom"), 2);
        // Two numbers of 64 bits.
        assert_eq!(branches("wide"), usize::from(cfg!(target_arch = "x86_64")));
        assert_eq!([branches("texts"), branches("below")], [1, 0]);
        // The `if` or `?` itself is a branch. Counting bytes in a number of 64 bits keeps the one of the condition too.
        let kept = usize::from(cfg!(target_arch = "x86_64"));
        assert_eq!(["counts", "chooses", "named"].map(branches), [1 + kept; 3]);
        assert_eq!(branches("converts"), kept);
        assert_eq!(["counts_u16", "counts_few", "calculates"].map(branches), [1; 3]);
        // `n > 0` compares 64 bits.
        assert_eq!(branches("named_twice"), 1 + kept);
    }

    #[test]
    fn native_primitives_ternary_if_when_and_128bit() {
        let out = run_stdout(
            r#"
enum Mode { Fast, Slow, Custom(n: int) }

fn classify(m: &Mode) -> int {
    return when m {
        Mode.Fast { 10 }
        Mode.Slow { 20 }
        Mode.Custom(n) { n * 2 }
    }
}

fn main() {
    let a: i8 = -128
    let b: u8 = 255
    let big: i128 = -170141183460469231731687303715884105728
    let ubig: u128 = u128.max
    let ch: char = '🦀'
    let label = b == 255 ? "max" : "other"
    let score = if a < 0 { 100 } else { 0 }
    let m1 = Mode.Fast
    let m2 = Mode.Custom(21)
    print(a, b, ch, label, score, classify(&m1), classify(&m2))
    print(big)
    print(ubig)
    // Borrowing unit enum variants and numeric constants directly (`&Mode.Fast`, `&i64.max`)
    print(classify(&Mode.Fast), classify(&Mode.Custom(3)), *(&i64.max) > 5)
    when &Mode.Fast {
        Fast { print("fast") }
        _ { print("other") }
    }
}
"#,
        );
        assert_eq!(
            out,
            "-128 255 🦀 max 100 10 42\n-170141183460469231731687303715884105728\n340282366920938463463374607431768211455\n10 6 true\nfast\n"
        );
    }

    #[test]
    fn native_linked_list_and_maps() {
        let out = run_stdout(
            r#"
struct Node {
    value: i32
    next: Node?
}

fn add_copy(names: &mut [str], name: &str) {
    names.push(name.copy())
}

fn main() {
    let mut heap_names: [str] = []
    let mut saved = str("")
    {
        add_copy(&mut heap_names, "Eve")
        let mut local_names: [str] = []
        add_copy(&mut local_names, "Aria")
        saved = local_names[0].copy()

        let n3 = Node(value: 30, next: none)
        let n2 = Node(value: 20, next: n3)
        let mut n1 = Node(value: 10, next: n2)
        let second = n1.next else { return }
        print(second.value)
        let m = &mut n1.next else { return }
        m.value = 25
        let detached = n1.next.take() else { return }
        print(n1.value, detached.value)
        print(n1.next.is_none())
    }
    print(&heap_names[0], &saved)

    let mut scores: [&str: int] = ["alice": 10, "bob": 20]
    scores["carol"] = 30
    scores["alice"] = 15
    let removed = scores.remove("bob") else -1
    let missing = scores.get("bob")
    let alice = scores.get("alice") else { return }
    print(*alice, removed, missing.is_none(), scores.contains("carol"), scores.len())
}
"#,
        );
        assert_eq!(
            out,
            "20\n10 25\ntrue\nEve Aria\n15 20 true true 2\n"
        );
    }

    #[test]
    fn native_fails_try_else_and_multiline_chain() {
        let out = run_stdout(
            r#"
fn div_checked(a: int, b: int) -> int fails &str {
    if b == 0 {
        fail "divide by zero"
    }
    return a / b
}

fn compute(a: int, b: int) -> int fails &str {
    let q = try div_checked(a, b)
    return q + 1
}

fn main() {
    let x = compute(20, 4) else err {
        print("err:", err)
        return
    }
    let y = compute(20, 0) else -99
    let cleaned = "   hello world   "
        .trim()
        .slice(0, 5) else "fallback"
    print(x, y, cleaned)
}
"#,
        );
        assert_eq!(out, "6 -99 hello\n");
    }

    #[test]
    fn native_showcase_runs_end_to_end_with_log_file() {
        let dir = std::env::temp_dir().join(format!("kraken_showcase_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        fs::write(dir.join("app.log"), "Alice 25\nBob   30\nCarol 40\n").unwrap();

        let src = include_str!("../examples/showcase.kr");
        let out = build_and_run(src, Some(&dir));
        let _ = fs::remove_dir_all(&dir);

        assert!(
            out.status.success(),
            "showcase binary failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert!(stdout.contains("adult 26+"));
        assert!(stdout.contains("Alice"));
        assert!(stdout.contains("Bob"));
        assert!(stdout.contains("Carol"));
        assert!(stdout.contains("Alice 3"));
    }

    #[test]
    fn native_bounds_check_panics_cleanly() {
        let out = build_and_run(
            r#"
fn main() {
    let xs = [1, 2, 3]
    let i: usize = 5
    print(xs[i])
}
"#,
            None,
        );
        assert!(!out.status.success(), "expected out-of-bounds panic");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("list index out of bounds"),
            "expected bounds panic message, got: {stderr}"
        );
    }

    #[test]
    fn clamp_panics_without_a_range() {
        for value in ["5.clamp(3, 1)", "1.0.clamp(2.0, 1.0)", "1.0.clamp(0.0, f64.nan)"] {
            let out = build_and_run(&format!("fn main() {{ print({value}) }}"), None);
            assert!(!out.status.success(), "{value}");
            let panic = "`low` is above `high` in `.clamp(low, high)`";
            assert!(String::from_utf8_lossy(&out.stderr).contains(panic), "{value}: {out:?}");
        }
    }

    #[test]
    fn native_mutated_loop_preserves_bounds_check() {
        let out = build_and_run(
            r#"
fn main() {
    let mut xs = [10, 20, 30]
    for i in 0..xs.len() {
        let _ = xs.pop()
        print(xs[i])
    }
}
"#,
            None,
        );
        assert!(!out.status.success(), "expected OOB panic when loop shrinks list");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("list index out of bounds"),
            "expected bounds panic message, got: {stderr}"
        );
    }

    #[test]
    fn native_torture_asan_ubsan_memory_safety() {
        let src = r#"
struct Profile {
    tags: [str]
    nick: str?
}

enum Msg {
    Text(body: str)
    Num(n: int)
    Empty
}

fn add_tag(p: &mut Profile, tag: &str) {
    p.tags.push(tag.copy())
}

fn check_ok(flag: bool) -> void fails &str {
    if !flag {
        fail "nope"
    }
}

fn run_void_try(flag: bool) -> int fails &str {
    try check_ok(flag)
    return 7
}

fn pick_str(flag: bool) -> str {
    let a = str("alpha")
    let b = str("beta")
    let chosen = flag ? a : b
    return chosen
}

fn unwrap_msg(m: Msg) -> str {
    return when m {
        Text(body) { body }
        Num(n) { n > 0 ? str("pos") : str("nonpos") }
        Empty { str("empty") }
    }
}

fn main() {
    let mut p = Profile(tags: [], nick: str("k"))
    add_tag(&mut p, "one")
    add_tag(&mut p, "two")
    let n = p.nick else { return }
    print(n, p.tags.len(), &p.tags[0], &p.tags[1])

    // Overwrite owned fields & list slots (must drop old values with zero leaks)
    p.tags[0] = str("ONE")
    p.tags = []
    add_tag(&mut p, "fresh")
    print(&p.tags[0])

    // Conditional move drop flags in ternary & owned enum match
    let s1 = pick_str(true)
    let s2 = pick_str(false)
    let m1 = unwrap_msg(Msg.Text(str("hello")))
    let m2 = unwrap_msg(Msg.Empty)
    print(&s1, &s2, &m1, &m2)

    // Unannotated `if` with `none`, `when` on optional, and `none == opt`
    let maybe = if true { 5 } else { none }
    let w = when maybe {
        none { 0 }
        5 { 55 }
        _ { 99 }
    }
    let eq_none = (none == maybe)
    print(w, eq_none)

    // `void fails &str` + `try`
    let v1 = run_void_try(true) else -1
    let v2 = run_void_try(false) else -1
    print(v1, v2)

    // `continue` and `break` inside nested block inside `for line in text.lines()`
    let text = "a\nb\nc\nd"
    let mut count = 0
    for line in text.lines() {
        {
            let tmp = line.copy()
            if line == "b" {
                continue
            }
            if line == "d" {
                break
            }
            print(&tmp)
            count += 1
        }
    }
    print(count)

    // Struct, list, and map equality
    let l1 = [1, 2, 3]
    let l2 = [1, 2, 3]
    let map1: [&str: int] = ["a": 1, "b": 2]
    let map2: [&str: int] = ["b": 2, "a": 1]
    print(l1 == l2, map1 == map2)
}
"#;
        // 1. Verify under `-O3 -Wall -Wextra -Werror`
        let out = run_stdout(src);
        let expected = "k 2 one two\nfresh\nalpha beta hello empty\n55 false\n7 -1\na\nc\n2\ntrue true\n";
        assert_eq!(out, expected);

        // 2. Also verify under AddressSanitizer + UndefinedBehaviorSanitizer!
        let tokens = lexer::lex(src).unwrap();
        let prog = parser::parse(&tokens).unwrap();
        let reg = checker::check(&prog).unwrap();
        let module = ir::lower(&prog, &reg);
        ir::verify(&module).unwrap();
        let c_src = emit_c(&module, &reg);

        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let c_path = std::env::temp_dir().join(format!("kraken_asan_{}_{id}.c", std::process::id()));
        let bin = std::env::temp_dir().join(format!("kraken_asan_bin_{}_{id}", std::process::id()));
        fs::write(&c_path, &c_src).unwrap();
        let cc = Command::new("clang")
            .args([
                "-std=c11",
                "-fwrapv",
                "-Wall",
                "-Wextra",
                "-Werror",
                "-O1",
                "-g",
                "-fsanitize=address,undefined",
                "-fno-omit-frame-pointer",
                "-o",
            ])
            .arg(&bin)
            .arg(&c_path)
            .arg("-lm")
            .output()
            .expect("clang asan failed to launch");
        let _ = fs::remove_file(&c_path);
        assert!(
            cc.status.success(),
            "ASan/UBSan clang compile failed:\n{}",
            String::from_utf8_lossy(&cc.stderr)
        );
        let run = Command::new(&bin).output().expect("asan binary failed");
        let _ = fs::remove_file(&bin);
        let _ = fs::remove_dir_all(format!("{}.dSYM", bin.display()));
        assert!(
            run.status.success(),
            "ASan/UBSan runtime failure:\n{}",
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(String::from_utf8(run.stdout).unwrap(), expected);
    }

    #[test]
    fn native_stage45_review_regressions_under_asan_ubsan_and_leak_check() {
        // Covers every regression group from the Stage 4/5 audit:
        // 1. Places never freed as temporaries (for-field/index/deref/map, stmt places, if/when stmt)
        // 2. Left-to-right evaluation order + move-then-reassign without double-free
        // 3. Nested blocks and high-volume list push/pop
        // 5. `else` value on borrowed optional places (str?, struct?, list?, enum?)
        // 6. Strict left-to-right scalar/view/index evaluation order
        // 7. Zero memory leaks for all temporary values, map keys, discarded/bound errors, failing `try`, `when`
        // 8. Saturating float-to-int casts + shortest round-trip float printing + `when bool`
        let full_src = r#"
struct U {
    name: str
    tags: [str]
    nick: str?
}
struct P { n: int }
struct N { v: int }
struct H { ns: [&N] }
struct Er { m: str }
struct Pair { a: str, b: int }
enum K { A(s: str), B(s: str), C }
struct Holders { p: P?, q: [int]?, k: K? }

fn two(a: str, n: int) { print(&a, n) }
fn show3(a: int, b: int, c: int) { print(a, b, c) }
fn showv(a: &str, n: int) { print(a, n) }
fn bump(n: &mut int) -> int { *n += 1; return *n }
fn bump0(n: &mut int) -> int { *n += 1; return 0 }
fn slen(s: &str) -> usize { return s.len() }
fn mk_list() -> [int] { return [1, 2, 3] }
fn mk_enum() -> K { return K.B(str("bb")) }
fn mk_u() -> U { return U(name: str("n"), tags: [str("t")], nick: str("a")) }
fn fail_sv(n: int) -> int fails &str { if n > 0 { fail "no" } return 1 }
fn fail_str() -> int fails str { fail str("bad") }
fn fail_er() -> int fails Er { fail Er(m: str("disk")) }
fn fwd_er() -> int fails Er { let x = fail_er() else e { fail e }; return x }
fn build_pair(n: int) -> Pair fails &str { return Pair(a: str("a"), b: try fail_sv(n)) }
fn take2(a: str, b: int) { print(&a, b) }
fn try_moved(n: int) -> int fails &str { let s = str("s"); take2(s, try fail_sv(n)); return 0 }
fn mk_made_str() -> str { return str("made") }

fn check_errs() {
    let _p = build_pair(1) else err { print(err); return }
}
fn check_err_bind() {
    let _b = fail_str() else e { print(&e); return }
}
fn check_err_discard() {
    let _b = fail_str() else { print("disc"); return }
}
fn check_err_fwd() {
    let _x = fwd_er() else e { print(&e.m); return }
}
fn mk_s() -> str { return str("aaaaaaaa ") }
fn mk_lines_s() -> str { return str("aaaaaaaa\nb") }
fn mk_str_list() -> [str] { return [str("aaaaaaaa")] }
fn view_s(s: &str) -> &str { return s }
fn first_s(l: &[str]) -> &str { return l.get(0) else "x" }
fn find_l(l: &[str]) -> &[str]? { return none }
fn show_sv(s: &str, n: int) { print(s, n) }
fn show_deref(xs: &[str]) { for x in *xs { print(x) } }
fn stmt_deref(s: &mut str) { let _ = s.len() }

fn main() {
    // Group 1. A line that is only a place, such as `u.name`, is refused now, but the value of a call can stay unused.
    let u = U(name: str("abc"), tags: [str("a"), str("b")], nick: str("bo"))
    for t in u.tags { print(t) }
    if true { u.name.len() } else { u.name.len() }
    when true { true { u.name.len() } false { } }
    print(&u.name, u.tags.len())
    let xs_s = [str("d")]
    show_deref(&xs_s)
    let mut ds = str("ok")
    stmt_deref(&mut ds)
    print(&ds)

    // Group 2 & 6
    let mut s = str("first___")
    two(s, if true { s = str("second__"); 1 } else { s = str("x"); 2 })
    print(&s)
    let mut n = 1
    show3(n, bump(&mut n), n)
    let mut arr = [10, 20]
    let mut idx = 0
    arr[idx] = bump0(&mut idx) + 7
    print(arr[0], arr[1])
    let mut v: &str = "one"
    showv(v, if true { v = "two"; 1 } else { 0 })
    print(v)

    // Group 3: nested blocks + high-volume list push/pop
    {
        let mut ns: [str] = []
        ns.push(mk_made_str())
        let junk = str("zzzzzzzzzzzzzzzz")
        print(&junk)
        print(&ns[0])
        let mut nums: [int] = []
        let mut s_sum = 0
        for i in 0..5000 {
            nums.push(i)
            nums.push(i)
            s_sum += i + (i + 1)
        }
        print(s_sum, nums.len())
    }
    let mut hs = str("q")
    hs = mk_made_str()
    print(&hs)

    // Group 5
    let nick = u.nick else "x"
    let opts: [str?] = [str("a"), none]
    let o0 = opts[0] else "z"
    let o1 = opts[1] else "z"
    let hd = Holders(p: P(n: 3), q: [1, 2], k: K.A(str("ea")))
    let dp = P(n: 9)
    let dq = [5]
    let dk = K.C
    let hp = hd.p else &dp
    let hq = hd.q else &dq
    let hk = hd.k else &dk
    print(nick, o0, o1, hp.n, hq.len())
    when hk { A(t) { print(t) } B(t) { print(t) } C { } }

    // Group 7
    let mut m: [str: int] = [:]
    m[str("a")] = 1
    m[str("a")] += 5
    print(m[str("a")], m.contains(str("a")))
    print(s.copy(), slen(&str("abcd")), mk_list().len(), mk_list()[1], s.copy() == s)
    print(mk_u().nick.is_some())
    let mut pop_l = [str("p")]
    when pop_l.pop() { none { print("n") } _ { print("some") } }
    when mk_enum() { A(t) { print(&t) } _ { print("other") } }
    check_errs()
    check_err_bind()
    check_err_discard()
    check_err_fwd()
    print(try_moved(1) else 9, fail_str() else 3)

    // Group 8: saturating float casts + shortest round-trip plain-digit float printing
    print(1e30 as int, f64.nan as int, -5.0 as u8, 300.7 as u8, -1.5 as u32)
    print(0.1 + 0.2, 3.0, 1e21, 0.1f32, 1.0 / 3.0, -0.0, 123456789012345680.0)
    print(10.0, 20.0, 100.0, 1500.0, 1000000.0, 250.0, 12000.5, 30.0f32, 16777216.0f32)

    // Stage 4/5b NEW 3: temporaries created inside ternary / else-value live until enclosing statement/for ends
    let c = 1 > 0
    print(c ? mk_s().trim() : "b")
    show_sv(c ? mk_s().trim() : "b", 1)
    print((c ? &mk_s() : "b").len())
    let o_sv: &str? = none
    print(o_sv else mk_s().trim())
    let u_none = U(name: str("x"), tags: [], nick: none)
    print(u_none.nick else mk_s().trim())
    let empty_sv: [&str] = []
    for ln in (c ? mk_lines_s().lines() : empty_sv) { print(ln) }
    print(view_s(c ? (c ? view_s(&mk_s()).trim() : "z") : "b"))
    print((c ? mk_s().trim() : "b") == "aaaaaaaa")
    let copied = (c ? mk_s().trim() : "b").copy()
    print(&copied)
    let empty_s: [str] = []
    print(first_s(c ? &mk_str_list() : &empty_s))
    let flen = (find_l(&empty_s) else &mk_str_list()).len()
    print(flen)
}
"#;
        let expected = "\
a\nb\nabc 2\nd\nok\n\
first___ 1\nsecond__\n1 2 2\n7 20\none 1\ntwo\n\
zzzzzzzzzzzzzzzz\nmade\n25000000 10000\nmade\n\
bo a z 3 2\nea\n\
6 true\nsecond__ 4 3 2 true\ntrue\nsome\nother\nno\nbad\ndisc\ndisk\n9 3\n\
9223372036854775807 0 0 255 0\n\
0.30000000000000004 3 1e+21 0.1 0.3333333333333333 -0 1.2345678901234568e+17\n\
10 20 100 1500 1000000 250 12000.5 30 16777216\n\
aaaaaaaa\naaaaaaaa 1\n9\naaaaaaaa\naaaaaaaa\naaaaaaaa\nb\naaaaaaaa\ntrue\naaaaaaaa\naaaaaaaa\n1\n";

        // 1. Verify at -O3 -Wall -Wextra -Werror
        let out_o3 = run_stdout(full_src);
        assert_eq!(out_o3, expected);

        // 2. Verify under ASan + UBSan + float-cast-overflow + custom malloc/free leak tracker!
        let tokens = lexer::lex(full_src).unwrap();
        let prog = parser::parse(&tokens).unwrap();
        let reg = checker::check(&prog).unwrap();
        let module = ir::lower(&prog, &reg);
        ir::verify(&module).unwrap();
        let c_src = emit_c(&module, &reg);

        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let c_path = std::env::temp_dir().join(format!("kraken_s45_{}_{id}.c", std::process::id()));
        let h_path = std::env::temp_dir().join(format!("kraken_s45_track_{}_{id}.h", std::process::id()));
        let bin = std::env::temp_dir().join(format!("kraken_s45_bin_{}_{id}", std::process::id()));
        fs::write(&c_path, &c_src).unwrap();
        fs::write(&h_path, LEAK_TRACKER).unwrap();
        let cc = Command::new("clang")
            .args([
                "-std=c11",
                "-include",
            ])
            .arg(&h_path)
            .args([
                "-fwrapv",
                "-Wall",
                "-Wextra",
                "-Werror",
                "-Wno-macro-redefined",
                "-O2",
                "-g",
                "-fsanitize=address,undefined,float-cast-overflow",
                "-fno-sanitize-recover=undefined,float-cast-overflow",
                "-o",
            ])
            .arg(&bin)
            .arg(&c_path)
            .arg("-lm")
            .output()
            .expect("clang failed");
        let _ = fs::remove_file(&c_path);
        let _ = fs::remove_file(&h_path);
        assert!(
            cc.status.success(),
            "Stage 4/5 ASan/UBSan/leak compile failed:\n{}",
            String::from_utf8_lossy(&cc.stderr)
        );
        let run = Command::new(&bin)
            .env("ASAN_OPTIONS", "detect_leaks=0")
            .output()
            .expect("binary failed");
        let _ = fs::remove_file(&bin);
        let _ = fs::remove_dir_all(format!("{}.dSYM", bin.display()));
        let stderr = String::from_utf8_lossy(&run.stderr);
        assert!(
            run.status.success() && !stderr.contains("LEAKED"),
            "Stage 4/5 runtime/leak failure:\nstderr: {stderr}"
        );
        assert_eq!(String::from_utf8(run.stdout).unwrap(), expected);

        // 3. Bounds-check elision must NOT fire for `(*xs).pop()` or `&mut *xs` reborrow,
        //    and narrow signed int `MIN / -1` must panic cleanly instead of wrapping.
        for (label, panic_src, needle) in [
            (
                "deref_pop",
                "fn f(xs: &mut [int]) { for i in 0..xs.len() { (*xs).pop(); print(xs[i]) } }\nfn main() { let mut a = [1, 2]; f(&mut a) }",
                "list index out of bounds",
            ),
            (
                "reborrow_pop",
                "fn f(xs: &mut [int]) { for i in 0..xs.len() { if true { let ys = &mut *xs; ys.pop() }; print(xs[i]) } }\nfn main() { let mut a = [1, 2]; f(&mut a) }",
                "list index out of bounds",
            ),
            (
                "i8_div_overflow",
                "fn main() { let a = i8.min; let b = -1i8; print(a / b) }",
                "integer overflow in division",
            ),
            (
                "i32_div_overflow",
                "fn main() { let a = i32.min; print(a / -1i32) }",
                "integer overflow in division",
            ),
        ] {
            let out = build_and_run(panic_src, None);
            let err = String::from_utf8_lossy(&out.stderr);
            assert!(
                !out.status.success() && err.contains(needle),
                "{label}: expected panic containing `{needle}`, got status={:?} stderr={err}",
                out.status
            );
        }
    }

    #[test]
    fn native_print_refs_str_map_strview_lookups_and_pointer_equality() {
        let out = run_stdout(
            r#"
struct MapBox { name: str }
fn eat_s(s: str) -> int { return s.len() as int }
fn copy_sv(s: &str) -> str { return s.copy() }
fn eat_l(l: [int]) -> int { return l.len() as int }
fn bump_n(n: &mut int) -> int { *n += 1; return *n }

fn main() {
    // 1a: `print` dereferences `&T` and `&mut T` and prints the value inside
    let mut n = 42
    let rn = &n
    let rrn = &rn
    let mut s = str("hello")
    let ms = &mut s
    print(rn, rrn, ms)

    // 1b + 2: `.get()` returns `&T?`, and `[str: V]` maps accept `&str` for lookups with zero allocation
    let mut m: [str: int] = [str("alice"): 10, str("bob"): 20]
    let got = m.get("alice") else { return }
    print(got)
    m["alice"] += 5
    let rem = m.remove("bob") else -1
    print(m.contains("alice"), m.contains("bob"), m["alice"], rem)

    let m2: [str: int] = [str("alice"): 15]
    print(m == m2)

    // 3: `==` compares values, also between two pointers
    let a = [1, 2]
    let b = [1, 2]
    let pa = &a
    let pb = &b
    let s1 = str("hi")
    let s2 = str("hi")
    print(pa == pb, pa == &a, *pa == *pb, a == b, s1 == s2, &s1 == &s2)
    let i = 1
    let j = 1
    print(&i == &j, &i == &i)

    // Map key pointing into the value being replaced must look up the slot once before dropping.
    let mut mu: [str: MapBox] = [str("a-long-key"): MapBox(name: str("a-long-key"))]
    mu[mu["a-long-key"].name].name = str("x")
    print(&mu["a-long-key"].name)

    let mut ml: [str: [str]] = [str("a-long-key"): [str("a-long-key")]]
    ml[ml["a-long-key"][0]][0] = str("y")
    print(&ml["a-long-key"][0])

    // Valid read-then-eat / copy-scalar comparisons still work
    let j = str("a-long")
    print(j.len(), eat_s(j))
    let k = str("b")
    print(k, k.len(), k == k, k)
    print(eat_s(k))
    let j2 = str("a-long")
    print(j2 == copy_sv(&j2), j2 == j2.trim().copy(), j2)
    let nums = [5, 6]
    print(nums[0] + eat_l(nums))
    let mut counter = 1
    print(counter, bump_n(&mut counter), counter)
    print(counter == bump_n(&mut counter))
}
"#,
        );
        assert_eq!(
            out,
            "42 42 hello\n10\ntrue false 15 20\ntrue\ntrue true true true true true\ntrue true\nx\ny\n6 6\nb 1 true b\n1\ntrue true a-long\n7\n1 2 2\nfalse\n"
        );
    }

    #[test]
    fn native_fixed_arrays_nested_zero_len_early_exit_and_panics() {
        let src = r#"
struct Boxed { name: str, nums: [int; 2] }
struct WithEmpty { tag: int, z: [int; 0] }
enum Packet {
    Fixed([str; 2]),
    Empty,
}

fn bump(n: &mut int) -> int {
    *n += 1
    return *n
}

fn mk_s(label: &str) -> str {
    return str(label)
}

fn maybe_fail(do_fail: bool) -> str fails &str {
    if do_fail {
        fail "boom"
    }
    return str("ok-value-long")
}

fn try_mid(do_fail: bool) -> [str; 3] fails &str {
    let a: [str; 3] = [mk_s("first-long-alloc"), try maybe_fail(do_fail), mk_s("third-long-alloc")]
    return a
}

fn early_return_mid(flag: bool) -> int {
    let o: str? = flag ? none : str("present-long")
    let a: [str; 2] = [mk_s("left-long-alloc"), o else { return 77 }]
    return a[0].len() as int + a[1].len() as int
}

fn early_break_mid() -> int {
    let mut hits = 0
    for i in 0..3 {
        let o: str? = i == 1 ? none : str("loop-long-alloc")
        let a: [str; 2] = [mk_s("iter-long-alloc"), o else { break }]
        hits += a[0].len() as int
    }
    return hits
}

fn sum3(a: &[int; 3]) -> int {
    let mut s = 0
    for x in a { s += x }
    return s
}

fn inc3(a: &mut [int; 3]) {
    for x in a { *x += 10 }
}

fn mk_arr() -> [str; 2] {
    return [str("tmp-one-long"), str("tmp-two-long")]
}

fn bump_ret_str(i: &mut usize) -> str {
    *i += 1
    return str("replaced-long-value")
}

fn main() {
    let mut c = 0
    let r5 = [bump(&mut c); 5]
    let r0 = [bump(&mut c); 0]
    print(c, r5, r0, r5.len(), r5.is_empty(), r0.len(), r0.is_empty())
    let empty0: [int; 0] = []
    print(r0 == empty0, empty0.get(0).is_none())

    let mut nums: [int; 3] = [1, 2, 3]
    print(sum3(&nums))
    inc3(&mut nums)
    print(nums, nums == [11, 12, 13], nums != [1, 2, 3])
    let nums_copy = nums
    nums[0] = 99
    print(nums, nums_copy)

    for i in 0..nums.len() { nums[i] += 1 }
    print(nums)

    let p = &nums
    let pp = &p
    let g1 = pp.get(1) else { return }
    print(g1, pp.get(9).is_none())
    print(mk_arr().get(1) else "none")
    for s in mk_arr() { print(s) }

    let mut words: [str; 2] = [str("alpha-long-str"), str("beta-long-str")]
    words[0] = words[0].copy()
    let mut idx: usize = 0
    words[idx] = bump_ret_str(&mut idx)
    print(idx, words)
    let wclone = words.copy()
    print(words == wclone)

    let mut out_arr: [str; 2] = [str("init-a"), str("init-b")]
    {
        let a_arr: [str; 2] = [str("arena-one-long"), str("arena-two-long")]
        out_arr = a_arr.copy()
    }
    print(out_arr)

    let mut grid: [[str; 2]; 2] = [
        [str("g00-long"), str("g01-long")],
        [str("g10-long"), str("g11-long")],
    ]
    grid[1][0] = str("g10-new-long")
    print(grid)

    let mut arr_of_lists: [[str]; 2] = [[str("l0-long")], [str("l1-long")]]
    arr_of_lists[0].push(str("l0b-long"))
    print(arr_of_lists[0].len(), arr_of_lists[0][1])

    let mut map_of_arrs: [str: [str; 2]] = [str("k1-long"): [str("m0-long"), str("m1-long")]]
    map_of_arrs["k1-long"][1] = str("m1-new-long")
    print(map_of_arrs["k1-long"])

    let mut list_of_arrs: [[int; 2]] = [[1, 2], [3, 4]]
    list_of_arrs.push([5, 6])
    print(list_of_arrs.len(), list_of_arrs[2])

    let bx = Boxed(name: str("box-long"), nums: [7, 8])
    let bx2 = bx.copy()
    print(bx == bx2, bx.nums)

    let we = WithEmpty(tag: 5, z: [])
    print(we.tag, we.z)

    let pkt = Packet.Fixed([str("p0-long"), str("p1-long")])
    when pkt {
        Fixed(arr) { print(arr) }
        Empty { print("empty") }
    }

    let opt_a: [int; 3]? = none
    let fb = opt_a else [4, 5, 6]
    print(fb)
    let opt_elems: [int?; 3] = if true { [none; 3] } else { [1, 2, 3] }
    print(opt_elems[0].is_none(), opt_elems.len())

    let x1 = 10
    let x2 = 20
    let refs: [&int; 2] = [&x1, &x2]
    print(refs[0], refs[1])
    let mut y1 = 1
    let mut y2 = 2
    let mut mrefs: [&mut int; 2] = [&mut y1, &mut y2]
    *mrefs[0] += 5
    *mrefs[1] += 7
    print(y1, y2)

    let r_fail = try_mid(true) else [str("fb0"), str("fb1"), str("fb2")]
    print(r_fail[0])
    let r_ok = try_mid(false) else { return }
    print(r_ok[1])
    print(early_return_mid(true), early_return_mid(false), early_break_mid())
}
"#;
        let expected = "\
2 [1, 1, 1, 1, 1] [] 5 false 0 true
true true
6
[11, 12, 13] true true
[99, 12, 13] [11, 12, 13]
[100, 13, 14]
13 true
tmp-two-long
tmp-one-long
tmp-two-long
1 [\"replaced-long-value\", \"beta-long-str\"]
true
[\"arena-one-long\", \"arena-two-long\"]
[[\"g00-long\", \"g01-long\"], [\"g10-new-long\", \"g11-long\"]]
2 l0b-long
[\"m0-long\", \"m1-new-long\"]
3 [5, 6]
true [7, 8]
5 []
[\"p0-long\", \"p1-long\"]
[4, 5, 6]
true 3
10 20
6 9
fb0
ok-value-long
77 27 15
";
        // Verify at -O3 with -Wall -Wextra -Werror
        let out_o3 = run_stdout(src);
        assert_eq!(out_o3, expected);

        // Also verify under AddressSanitizer + UndefinedBehaviorSanitizer
        let tokens = lexer::lex(src).unwrap();
        let prog = parser::parse(&tokens).unwrap();
        let reg = checker::check(&prog).unwrap();
        let module = ir::lower(&prog, &reg);
        ir::verify(&module).unwrap();
        let c_src = emit_c(&module, &reg);

        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let c_path = std::env::temp_dir().join(format!(
            "kraken_arr_asan_{}_{id}.c",
            std::process::id()
        ));
        let bin = std::env::temp_dir().join(format!(
            "kraken_arr_asan_bin_{}_{id}",
            std::process::id()
        ));
        fs::write(&c_path, &c_src).unwrap();
        let cc = Command::new("clang")
            .args([
                "-std=c11",
                "-O1",
                "-g",
                "-Wall",
                "-Wextra",
                "-Werror",
                "-fsanitize=address,undefined",
                "-fno-omit-frame-pointer",
            ])
            .arg(&c_path)
            .arg("-o")
            .arg(&bin)
            .arg("-lm")
            .output()
            .unwrap();
        let _ = fs::remove_file(&c_path);
        assert!(
            cc.status.success(),
            "ASan compile failed:\n{}",
            String::from_utf8_lossy(&cc.stderr)
        );
        let run = Command::new(&bin).output().unwrap();
        let _ = fs::remove_file(&bin);
        let _ = fs::remove_dir_all(bin.with_extension("dSYM"));
        assert!(
            run.status.success(),
            "ASan run failed:\n{}",
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(String::from_utf8(run.stdout).unwrap(), expected);

        // Runtime out-of-bounds panics (direct variable index, zero-length array, wrong loop bound)
        for (label, psrc) in [
            (
                "oob_runtime",
                "fn main() { let a: [int; 3] = [1, 2, 3]; let mut i: usize = 3; print(a[i]) }",
            ),
            (
                "oob_zero",
                "fn main() { let a: [int; 0] = []; let mut i: usize = 0; print(a[i]) }",
            ),
            (
                "oob_wrong_loop",
                "fn main() { let a: [int; 3] = [1, 2, 3]; let b: [int; 5] = [1, 2, 3, 4, 5]; for i in 0..b.len() { print(a[i]) } }",
            ),
        ] {
            let pout = build_and_run(psrc, None);
            assert!(!pout.status.success(), "{label}: expected OOB panic");
            let stderr = String::from_utf8_lossy(&pout.stderr);
            assert!(
                stderr.contains("array index out of bounds"),
                "{label}: expected array out of bounds message, got: {stderr}"
            );
        }
    }

    fn run_in_all_three_allocator_modes(src: &str, expected: &str, run_asan: bool) {
        let tokens = lexer::lex(src).unwrap_or_else(|e| panic!("lex failed: {e:?}"));
        let prog = parser::parse(&tokens).unwrap_or_else(|e| panic!("parse failed: {e:?}"));
        let reg = checker::check(&prog).unwrap_or_else(|e| panic!("check failed: {e:?}"));
        run_in_all_modes(&prog, &reg, expected, run_asan, false);
    }

    /// With `crashes`, the program catches a panic, so its exit code isn't 0.
    fn run_in_all_modes(prog: &Program, reg: &TypeRegistry, expected: &str, run_asan: bool, crashes: bool) {
        let module = ir::lower(prog, reg);
        ir::verify(&module).unwrap_or_else(|e| panic!("ir verify failed: {e:?}"));
        let c_src = emit_c(&module, reg);

        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let c_path = std::env::temp_dir().join(format!("kraken_rec_{}_{id}.c", std::process::id()));
        fs::write(&c_path, &c_src).unwrap();

        // Mode 1: Default fast headerless size-class allocator at -O3
        let bin_fast = std::env::temp_dir().join(format!("kraken_rec_fast_{}_{id}", std::process::id()));
        let cc1 = Command::new("clang")
            .args(["-std=c11", "-fexceptions", "-fwrapv", "-Wall", "-Wextra", "-Werror", "-O3", "-o"])
            .arg(&bin_fast)
            .arg(&c_path)
            .arg("-lm")
            .output()
            .expect("clang fast mode failed");
        assert!(
            cc1.status.success(),
            "fast mode compile failed:\n{}\n--- C ---\n{c_src}",
            String::from_utf8_lossy(&cc1.stderr)
        );
        let run1 = Command::new(&bin_fast).output().expect("fast binary failed");
        let _ = fs::remove_file(&bin_fast);
        assert!(
            run1.status.success() != crashes,
            "fast mode runtime failed:\n{}",
            String::from_utf8_lossy(&run1.stderr)
        );
        assert_eq!(String::from_utf8(run1.stdout).unwrap(), expected, "fast mode stdout mismatch");

        // Mode 2: -DKR_CHECK_ALLOC_SIZE (verifies exact sized-free & realloc sizes!)
        let bin_chk = std::env::temp_dir().join(format!("kraken_rec_chk_{}_{id}", std::process::id()));
        let cc2 = Command::new("clang")
            .args([
                "-std=c11",
                "-fexceptions",
                "-fwrapv",
                "-Wall",
                "-Wextra",
                "-Werror",
                "-O2",
                "-DKR_CHECK_ALLOC_SIZE",
                "-o",
            ])
            .arg(&bin_chk)
            .arg(&c_path)
            .arg("-lm")
            .output()
            .expect("clang check-size mode failed");
        assert!(
            cc2.status.success(),
            "KR_CHECK_ALLOC_SIZE compile failed:\n{}",
            String::from_utf8_lossy(&cc2.stderr)
        );
        let run2 = Command::new(&bin_chk).output().expect("check-size binary failed");
        let _ = fs::remove_file(&bin_chk);
        assert!(
            run2.status.success() != crashes,
            "KR_CHECK_ALLOC_SIZE runtime failed:\n{}",
            String::from_utf8_lossy(&run2.stderr)
        );
        assert_eq!(
            String::from_utf8(run2.stdout).unwrap(),
            expected,
            "KR_CHECK_ALLOC_SIZE stdout mismatch"
        );

        // Mode 3: -DKR_PLAIN_MALLOC + ASan + UBSan + malloc/free leak tracker (kr_live == 0)
        if run_asan {
            let h_path = std::env::temp_dir().join(format!("kraken_rec_track_{}_{id}.h", std::process::id()));
            let bin_plain = std::env::temp_dir().join(format!("kraken_rec_plain_{}_{id}", std::process::id()));
            fs::write(&h_path, LEAK_TRACKER).unwrap();
            let cc3 = Command::new("clang")
                .args(["-std=c11", "-fexceptions", "-include"])
                .arg(&h_path)
                .args([
                    "-DKR_PLAIN_MALLOC",
                    "-fwrapv",
                    "-Wall",
                    "-Wextra",
                    "-Werror",
                    "-Wno-macro-redefined",
                    "-O1",
                    "-g",
                    "-fsanitize=address,undefined,float-cast-overflow",
                    "-fno-sanitize-recover=undefined,float-cast-overflow",
                    "-o",
                ])
                .arg(&bin_plain)
                .arg(&c_path)
                .arg("-lm")
                .output()
                .expect("clang plain+asan failed");
            let _ = fs::remove_file(&h_path);
            assert!(
                cc3.status.success(),
                "KR_PLAIN_MALLOC+ASan compile failed:\n{}",
                String::from_utf8_lossy(&cc3.stderr)
            );
            let run3 = Command::new(&bin_plain)
                .env("ASAN_OPTIONS", "detect_leaks=0")
                .output()
                .expect("plain+asan binary failed");
            let _ = fs::remove_file(&bin_plain);
            let _ = fs::remove_dir_all(format!("{}.dSYM", bin_plain.display()));
            let stderr3 = String::from_utf8_lossy(&run3.stderr);
            assert!(
                run3.status.success() != crashes && !stderr3.contains("LEAKED") && !stderr3.contains("runtime error"),
                "KR_PLAIN_MALLOC+ASan/leak failure:\nstderr: {stderr3}"
            );
            assert_eq!(
                String::from_utf8(run3.stdout).unwrap(),
                expected,
                "KR_PLAIN_MALLOC stdout mismatch"
            );
        }

        let _ = fs::remove_file(&c_path);
    }

    #[test]
    fn native_recursive_types_all_routes_and_three_allocator_modes() {
        let src = r#"
struct Node { value: int, label: str, next: Node? }
struct BTree { value: int, left: BTree?, right: BTree? }
struct Tree { n: int, kids: [Tree] }
struct MNode { v: int, next: [int: MNode] }
struct MutA { name: str, b: MutB }
struct MutB { a: MutA? }
struct PairArr { tag: int, xs: [PairArr?; 2] }
struct Arg { val: MixExpr }
enum MixExpr {
    Lit(int),
    Opt(MixExpr?),
    Call([Arg]),
    Pair([MixExpr; 2]),
}
enum Expr {
    Num(int),
    Neg(Expr),
    Add(Expr, Expr),
    If(Expr, Expr, Expr),
}
struct FloatNode { x: f64, next: FloatNode? }

fn fail_node(do_fail: bool) -> Node? fails &str {
    if do_fail { fail "boom-node" }
    return none
}
fn fail_expr(do_fail: bool) -> Expr fails &str {
    if do_fail { fail "boom-expr" }
    return Expr.Num(9)
}
fn build_failing_node(do_fail: bool) -> Node fails &str {
    return Node(
        value: 1,
        label: str("outer-node-long"),
        next: Node(value: 2, label: str("inner-node-long"), next: try fail_node(do_fail)),
    )
}
fn build_failing_expr(do_fail: bool) -> Expr fails &str {
    return Expr.Add(Expr.Add(Expr.Num(1), Expr.Num(2)), try fail_expr(do_fail))
}

fn eval_ref(e: &Expr) -> int {
    return when e {
        Num(n) { n }
        Neg(a) { -eval_ref(a) }
        Add(a, b) { eval_ref(a) + eval_ref(b) }
        If(c, t, f) { eval_ref(c) != 0 ? eval_ref(t) : eval_ref(f) }
    }
}

fn bump_mut(e: &mut Expr) {
    when e {
        Num(n) { *n += 10 }
        Neg(a) { bump_mut(a) }
        Add(a, b) { bump_mut(a); bump_mut(b) }
        If(c, t, f) { bump_mut(c); bump_mut(t); bump_mut(f) }
    }
}

fn take_left_early(e: Expr, early: bool) -> int {
    when e {
        Add(a, b) {
            if early { return eval_ref(&a) }
            return eval_ref(&a) + eval_ref(&b)
        }
        If(c, _, f) { return eval_ref(&c) + eval_ref(&f) }
        _ { return 0 }
    }
}

fn take_in_loop_break() -> int {
    let mut sum = 0
    for i in 0..4 {
        let e = Expr.Add(Expr.Num(i), Expr.Add(Expr.Num(10), Expr.Num(20)))
        when e {
            Add(a, b) {
                sum += eval_ref(&a)
                if i == 2 { break }
                sum += eval_ref(&b)
            }
            _ {}
        }
    }
    return sum
}

fn take_with_try(do_fail: bool) -> int fails &str {
    let e = Expr.Add(Expr.Num(5), Expr.Add(Expr.Num(6), Expr.Num(7)))
    when e {
        Add(a, b) {
            let extra = try fail_expr(do_fail)
            return eval_ref(&a) + eval_ref(&b) + eval_ref(&extra)
        }
        _ { return 0 }
    }
}

fn main() {
    // 1. Linked list build in loop, traverse by value reassignment, copy, ==, list.pop, map.remove
    let mut head: Node? = none
    for i in 1..6 {
        head = Node(value: i, label: str("node-label-long"), next: head)
    }
    let head_copy = head.copy()
    print(head == head_copy)

    // Pop and remove returning boxed `Node?`
    let mut nlist: [Node] = [
        Node(value: 100, label: str("l1-long"), next: Node(value: 101, label: str("l2-long"), next: none)),
    ]
    let popped = nlist.pop() else { return }
    let mut nmap: [int: Node] = [1: popped]
    let removed = nmap.remove(1) else { return }
    print(removed.value, nlist.len(), nmap.len())

    // Step through `cur = cur.next.take() else { break }` freeing old node & its str without freeing rest
    let mut cur = head.take() else { return }
    let mut total = 0
    while true {
        total += cur.value
        cur = cur.next.take() else { break }
    }
    print(total)

    // 2. Binary tree (Tier 1 K=2 intrusive drop), copy & ==
    let bt = BTree(
        value: 1,
        left: BTree(value: 2, left: BTree(value: 4, left: none, right: none), right: BTree(value: 5, left: none, right: none)),
        right: BTree(value: 3, left: none, right: BTree(value: 6, left: none, right: none)),
    )
    let mut bt2 = bt.copy()
    print(bt == bt2)
    bt2.value = 99
    print(bt == bt2)

    // 3. Expr enum (Tier 1 K=3 intrusive drop), `&mut`, owned partial/wildcard/early-return/break/try
    let mut e = Expr.If(Expr.Num(1), Expr.Add(Expr.Num(2), Expr.Neg(Expr.Num(3))), Expr.Num(4))
    let e_copy = e.copy()
    print(eval_ref(&e), e == e_copy)
    bump_mut(&mut e)
    print(eval_ref(&e), e == e_copy)
    print(
        take_left_early(Expr.Add(Expr.Num(7), Expr.Num(8)), true),
        take_left_early(Expr.Add(Expr.Num(7), Expr.Num(8)), false),
        take_left_early(Expr.If(Expr.Num(1), Expr.Num(2), Expr.Num(3)), false),
        take_left_early(Expr.Num(9), false),
        take_in_loop_break(),
    )
    print(take_with_try(true) else -1, take_with_try(false) else -1)

    // 4. Failing constructors free already-built nested boxes/strings cleanly
    let fn_err = build_failing_node(true) else e { print(e); return }
    print(fn_err.value)
}
"#;
        let src_full = src.replace(
            "    let fn_err = build_failing_node(true) else e { print(e); return }\n    print(fn_err.value)\n}",
            r#"    let _n1 = build_failing_node(true) else Node(value: -1, label: str("fb"), next: none)
    let _n2 = build_failing_node(false) else Node(value: -2, label: str("fb"), next: none)
    let _e1 = build_failing_expr(true) else Expr.Num(-3)
    let _e2 = build_failing_expr(false) else Expr.Num(-4)
    print(_n1.value, _n2.value, eval_ref(&_e1), eval_ref(&_e2))

    // 5. Tree (List route), MNode (Map route), MutA/MutB, PairArr ([N?; 2]), MixExpr (mixed SCC)
    let mut t = Tree(n: 0, kids: [])
    for i in 1..10 {
        t = Tree(n: i, kids: [t, Tree(n: i * 10, kids: [])])
    }
    let t2 = t.copy()
    print(t == t2)

    let mut mn = MNode(v: 0, next: [:])
    for i in 1..6 {
        let mut mp: [int: MNode] = [:]
        mp[i] = mn
        mp[i + 100] = MNode(v: i * 2, next: [:])
        mn = MNode(v: i, next: mp)
    }
    let mn2 = mn.copy()
    print(mn == mn2)

    let ma = MutA(name: str("a1-long"), b: MutB(a: MutA(name: str("a2-long"), b: MutB(a: none))))
    let ma2 = ma.copy()
    print(ma == ma2)

    let pa = PairArr(tag: 1, xs: [PairArr(tag: 2, xs: [none, none]), PairArr(tag: 3, xs: [none, none])])
    let pa2 = pa.copy()
    print(pa == pa2)

    let mx = MixExpr.Call([
        Arg(val: MixExpr.Opt(MixExpr.Pair([MixExpr.Lit(1), MixExpr.Lit(2)]))),
        Arg(val: MixExpr.Opt(none)),
    ])
    let mx2 = mx.copy()
    print(mx == mx2)

    // 6. NaN safety in boxed optional equality
    let nan_n: FloatNode? = FloatNode(x: f64.nan, next: none)
    print(nan_n == nan_n)
}"#,
        );
        let expected = "\
true\n\
100 0 0\n\
15\n\
true\n\
false\n\
-1 true\n\
-1 false\n\
7 15 4 0 63\n\
-1 27\n\
-1 1 -3 12\n\
true\n\
true\n\
true\n\
true\n\
true\n\
false\n";
        run_in_all_three_allocator_modes(&src_full, expected, true);
    }

    #[test]
    fn native_deep_one_million_recursive_drop_copy_and_eq() {
        // Exercises 1,000,000-level deep drop, .copy(), and == (equal + early-stop mismatch)
        // across all recursive routes without overflowing the C stack.
        let src = r#"
struct Node { v: int, next: Node? }
struct BTree { v: int, left: BTree?, right: BTree? }
enum Expr { Num(int), Neg(Expr) }
struct Tree { n: int, kids: [Tree] }
struct MNode { v: int, next: [int: MNode] }
struct Arg { val: MixExpr }
enum MixExpr { Lit(int), Opt(MixExpr?), Call([Arg]) }

fn main() {
    // 1. 1,000,000-deep Node? (Tier 1, K=1)
    let mut head: Node? = none
    for i in 0..1000000 {
        head = Node(v: i, next: head)
    }
    let mut head2 = head.copy()
    let eq_node = (head == head2)
    let r = &mut head2 else { return }
    r.v = -1
    let ne_node = (head == head2)
    print(eq_node, ne_node)

    // 2. 1,000,000-deep BTree? (Tier 1, K=2 intrusive drop, with side leaves)
    let mut bt: BTree? = none
    for i in 0..1000000 {
        let leaf: BTree? = (i % 100 == 0) ? BTree(v: i, left: none, right: none) : none
        bt = BTree(v: i, left: bt, right: leaf)
    }
    let bt2 = bt.copy()
    print(bt == bt2)

    // 3. 1,000,000-deep Expr (boxed enum payload, Tier 1)
    let mut ex = Expr.Num(42)
    for i in 0..1000000 {
        ex = Expr.Neg(ex)
    }
    let ex2 = ex.copy()
    print(ex == ex2)

    // 4. 1,000,000-deep Tree { kids: [Tree] } (Tier 3 List route)
    let mut t = Tree(n: 0, kids: [])
    for i in 1..1000000 {
        t = Tree(n: i, kids: [t])
    }
    let mut t2 = t.copy()
    let eq_tree = (t == t2)
    t2.n = -1
    let ne_tree = (t == t2)
    print(eq_tree, ne_tree)

    // 5. 200,000-deep MNode { next: [int: MNode] } (Tier 3 Map route — well beyond 8 MB stack!)
    let mut mn = MNode(v: 0, next: [:])
    for i in 1..200000 {
        let mut mp: [int: MNode] = [:]
        mp[1] = mn
        mn = MNode(v: i, next: mp)
    }
    let mn2 = mn.copy()
    print(mn == mn2)

    // 6. 500,000-cycle (1,000,000-level) mixed SCC: MixExpr -> [Arg] -> MixExpr? -> MixExpr
    let mut mx = MixExpr.Lit(7)
    for i in 0..500000 {
        mx = MixExpr.Call([Arg(val: MixExpr.Opt(mx))])
    }
    let mx2 = mx.copy()
    print(mx == mx2)
}
"#;
        let expected = "true false\ntrue\ntrue\ntrue false\ntrue\ntrue\n";
        run_in_all_three_allocator_modes(src, expected, false);
    }

    #[test]
    fn fields_of_a_type_that_contains_itself_close_in_order() {
        // The parts are numbered in the order that docs/ref-closing.md promises: a field after the one before it, with all that is
        // inside, and items from first to last. That holds for the first 64 levels. Deeper ones close once each too.
        let src = r#"
struct Loud {
    id: int
    auto fn close(self) { print(self.id) }
}
struct Part { first: Loud, list: [Part], map: [int: Part], maybe: Part?, kind: Kind, last: Loud }
enum Kind { Leaf, Same(Part), Many([Kind]) }

struct Maker {
    next: int

    fn loud(&mut self) -> Loud {
        self.next += 1
        return Loud(id: self.next)
    }

    fn part(&mut self, left: int) -> Part {
        let first = self.loud()
        let mut list: [Part] = []
        let mut map: [int: Part] = [:]
        let mut maybe: Part? = none
        let mut kind = Kind.Leaf
        if left > 0 {
            if left % 4 == 0 { list = [self.part(left - 1), self.part(0)] }
            if left % 4 == 1 { map[left] = self.part(left - 1) }
            if left % 4 != 3 { maybe = self.part(left % 4 == 2 ? left - 1 : 0) }
            kind = left % 4 == 3 ? Kind.Many([Kind.Same(self.part(left - 1)), Kind.Leaf]) : Kind.Same(self.part(0))
        }
        return Part(first: first, list: list, map: map, maybe: maybe, kind: kind, last: self.loud())
    }
}

fn main() {
    let mut maker = Maker(next: 0)
    let near = maker.part(9)
    print("near", maker.next)
    let _ = near.first.id
}
"#;
        let count = 48;
        let mut expected = format!("near {count}\n");
        (1..=count).for_each(|id| writeln!(expected, "{id}").unwrap());
        run_in_all_three_allocator_modes(src, &expected, true);
        // The same with 200 levels. The loop for the deep ones has its own order.
        let deep = src.replace("maker.part(9)", "maker.part(200)").replace("print(self.id)", "print(\"closed\")");
        assert!(deep.contains("part(200)") && deep.contains("\"closed\""));
        let count = 1002;
        run_in_all_three_allocator_modes(&deep, &format!("near {count}\n{}", "closed\n".repeat(count)), true);
    }

    #[test]
    fn maps_in_a_type_that_contains_itself_close_each_part_once() {
        let src = r#"
struct Loud {
    id: int
    auto fn close(self) { print("closed") }
}
struct Folder { first: Loud, files: [str: Folder], texts: [int: [Folder]], last: Loud }

fn folder(left: int, wide: int) -> Folder {
    let mut files: [str: Folder] = [:]
    let mut texts: [int: [Folder]] = [:]
    if left > 0 {
        for i in 0..wide { files[f"a file with a long name, number {i}"] = folder(left - 1, wide) }
        texts[left] = [folder(0, 0)]
        texts[-left] = []
    }
    return Folder(first: Loud(id: left), files: files, texts: texts, last: Loud(id: -left))
}

fn main() {
    // 1 + 3 + 9 + 27 + 81 folders, and one more in each of the first 40
    let near = folder(4, 3)
    // 101 folders, and one more in 100 of them
    let deep = folder(100, 1)
    print("made", near.files.len(), deep.files.len())
}
"#;
        let made = "made 3 1\n";
        run_in_all_three_allocator_modes(src, &format!("{made}{}", "closed\n".repeat(724)), true);
    }

    #[test]
    fn native_step2_separate_fields_if_cond_and_swap() {
        let src = r#"
struct Counter { items: [int], total: int }
struct Node { v: int, next: Node? }
struct Pair { a: [str], b: [int; 4] }

fn both(a: &mut [str], b: &mut [int; 4]) {
    a.swap(0, 1)
    b.swap(0, 3)
}

fn bump(n: &mut usize) -> usize {
    *n += 1
    return *n
}

fn main() {
    // 1. Separate field borrows in `for` loops & mutating through `&mut`
    let mut c = Counter(items: [1, 2, 3, 4], total: 0)
    for x in &c.items {
        c.total += x
    }
    for x in &mut c.items {
        *x *= 2
        c.total += *x
    }
    print(c.total)

    // 2. `&mut` linked-list walk mutating every node in place
    let mut head: Node? = none
    for i in 0..5 {
        head = Node(v: i, next: head)
    }
    let mut sum = 0
    {
        let mut cur = &mut head else { return }
        while true {
            cur.v += 10
            sum += cur.v
            let next = &mut cur.next else { break }
            cur = next
        }
    }
    print(sum)

    // 3. Finished `if`, `else if`, ternary, and `when` conditions
    let mut xs = [1, 2]
    let f = &xs[0]
    if *f == 1 {
        xs.push(3)
    }
    let f2 = &xs[2]
    if *f2 == 9 {
        xs.push(99)
    } else if *f2 == 3 {
        xs.push(4)
    }
    let f3 = &xs[3]
    let tag = *f3 == 4 ? (if true { xs.push(5); 1 } else { 0 }) : *f3
    let f4 = &xs[4]
    when *f4 {
        5 { xs.push(6) }
        _ { print(*f4) }
    }
    print(xs.len(), tag)

    // 4. `.swap(i, j)` on lists, fixed arrays, strings, recursive nodes, maps, double refs, same index, eval order
    let mut p = Pair(
        a: [str("alpha-long-str"), str("beta-long-str"), str("gamma-long-str")],
        b: [10, 20, 30, 40],
    )
    let q = &mut p
    both(&mut q.a, &mut q.b)
    q.a.swap(1, 2)
    q.a.swap(0, 0)
    q.b.swap(1, 1)
    print(p.a[0], p.a[1], p.a[2])
    print(p.b[0], p.b[1], p.b[2], p.b[3])

    // Swap recursive nodes in a list
    let mut nodes: [Node] = [
        Node(v: 1, next: Node(v: 2, next: none)),
        Node(v: 3, next: Node(v: 4, next: none)),
    ]
    nodes.swap(0, 1)
    print(nodes[0].v, nodes[1].v)

    // Swap inside a map value and through a double `&mut` reference
    let mut mp: [str: [int]] = [str("k"): [7, 8, 9]]
    mp["k"].swap(0, 2)
    print(mp["k"][0], mp["k"][2])

    let mut nums = [100, 200, 300]
    let mut idx: usize = 0
    nums.swap(idx, bump(&mut idx))
    let mut r = &mut nums
    let pp = &mut r
    pp.swap(1, 2)
    print(nums[0], nums[1], nums[2])
}
"#;
        let expected = "\
30\n\
60\n\
6 1\n\
beta-long-str gamma-long-str alpha-long-str\n\
40 20 30 10\n\
3 1\n\
9 7\n\
200 300 100\n";
        run_in_all_three_allocator_modes(src, expected, true);

        // Runtime OOB panics on `.swap(i, j)` (both indices, negative, same-index OOB, 128-bit overflow, zero-len array)
        for (label, bad_prog, want_err) in [
            (
                "list_swap_j_oob",
                "fn main() { let mut xs = [1, 2]; xs.swap(0, 2) }",
                "list index out of bounds",
            ),
            (
                "list_swap_neg",
                "fn main() { let mut xs = [1, 2]; let neg: int = -1; xs.swap(neg, 0) }",
                "list index out of bounds",
            ),
            (
                "list_swap_same_oob",
                "fn main() { let mut xs = [1, 2]; xs.swap(5, 5) }",
                "list index out of bounds",
            ),
            (
                "arr_swap_oob",
                "fn main() { let mut a: [int; 2] = [1, 2]; let j = 2; a.swap(0, j) }",
                "array index out of bounds",
            ),
            (
                "arr_swap_u128_overflow",
                "fn main() { let mut a: [int; 2] = [1, 2]; let big: u128 = 18446744073709551616; a.swap(big, 0) }",
                "array index out of bounds",
            ),
            (
                "arr_swap_zero_len",
                "fn main() { let mut a: [int; 0] = []; let i = 0; a.swap(i, i) }",
                "array index out of bounds",
            ),
        ] {
            let out = build_and_run(bad_prog, None);
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(
                !out.status.success() && stderr.contains(want_err),
                "{label}: expected panic `{want_err}`, got status={:?}, stderr={stderr}",
                out.status
            );
        }
    }

    fn build_and_run_opts(src: &str, release: bool, check_overflow: bool) -> std::process::Output {
        let tokens = lexer::lex(src).unwrap_or_else(|e| panic!("lex failed: {e:?}"));
        let prog = parser::parse(&tokens).unwrap_or_else(|e| panic!("parse failed: {e:?}"));
        let reg = checker::check(&prog).unwrap_or_else(|e| panic!("check failed: {e:?}"));
        let module = ir::lower(&prog, &reg);
        ir::verify(&module).unwrap_or_else(|e| panic!("ir verify failed: {e:?}"));
        let c_src = emit_c_with_overflow(&module, &reg, check_overflow);

        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let bin = std::env::temp_dir().join(format!(
            "kraken_ovf_bin_{}_{id}",
            std::process::id()
        ));
        compile_c(&c_src, &bin, release, true, &CParts::default(), &Cpu::default(), None)
            .unwrap_or_else(|e| panic!("clang -Wall -Wextra -Werror failed:\n{e}\n--- C ---\n{c_src}"));

        let out = Command::new(&bin).output_in_time().expect("failed to execute native Kraken binary");
        let _ = fs::remove_file(&bin);
        let _ = fs::remove_dir_all(format!("{}.dSYM", bin.display()));
        out
    }

    #[test]
    fn native_readable_print_all_types() {
        let src = r#"
struct Empty {}
struct Point { x: int, y: int }
struct User { name: str, initial: char, tags: [str], nick: str? }
struct Node { value: int, next: Node? }
struct Box[T] { v: T }
struct RefHolder { r: &int, mr: &mut int, opt_r: &int?, f: fn(int) -> int }

enum Color { Red, Green, Blue }
enum Shape { Circle(int), Rect(int, int), Label(str) }
enum Expr { Num(int), Neg(Expr), Add(Expr, Expr) }

fn inc(n: int) -> int { return n + 1 }

fn main() {
    // Primitives stay unquoted at top level
    print(42, 3.14, true, false, 'a', '🦀', "hi", str("owned"))

    // Lists: empty, ints, nested, strings with escapes, owned strings, chars, bools
    let empty_ints: [int] = []
    let mut nums = [1, 2, 3]
    let nested = [[1, 2], [], [3]]
    let words = ["a", "b\"c\\d\ne\rf\tg", ""]
    let owned_words = [str("x"), str("y")]
    let chars = ['a', '\'', '\\', '\n', '\r', '\t', '🦀']
    print(empty_ints, nums, nested)
    print(words, owned_words)
    print(chars, [true, false])

    // Fixed arrays: empty, ints, strings, nested
    let z: [int; 0] = []
    let fa: [int; 3] = [10, 20, 30]
    let fs: [str; 2] = [str("hi"), str("a\"b")]
    let grid: [[int; 2]; 2] = [[1, 2], [3, 4]]
    print(z, fa, fs, grid)

    // Maps: empty, single-entry string/int keys, removed slots skipped
    let empty_m: [str: int] = [:]
    let mut m_str: [str: int] = [str("k"): 1]
    let m_int: [int: &str] = [7: "seven"]
    let mut m_esc: [&str: &str] = ["a": "b\nc", "rm": "gone"]
    let _ = m_esc.remove("rm")
    print(empty_m, m_str, m_int, m_esc)

    // Optionals: value, string, strview, NPO refs, boxed recursive, lists of optionals
    let mut opt_i: int? = 42
    let none_i: int? = none
    let opt_s: str? = str("hello")
    let none_s: str? = none
    let opt_sv: &str? = "view"
    let none_sv: &str? = none
    let n = 99
    let mut n2 = 88
    let opt_ref: &int? = &n
    let none_ref: &int? = none
    let opt_mref: &mut int? = &mut n2
    print(opt_i, none_i, opt_s, none_s, opt_sv, none_sv)
    print(opt_ref, none_ref, opt_mref)
    let opt_list: [int?] = [1, none, 3]
    let opt_slist: [str?] = [str("a"), none]
    print(opt_list, opt_slist)

    // Structs, generic structs, recursive structs, structs with refs & fns
    let empty = Empty()
    let mut pt = Point(x: 3, y: 4)
    let user = User(name: str("Ada"), initial: 'A', tags: [str("dev"), str("ops")], nick: none)
    let mut node = Node(value: 1, next: Node(value: 2, next: none))
    let opt_node: Node? = Node(value: 10, next: none)
    let none_node: Node? = none
    let bx = Box(v: 7)
    let a = 5
    let mut b = 6
    let rh = RefHolder(r: &a, mr: &mut b, opt_r: &a, f: inc)
    print(empty, pt)
    print(user)
    print(node, opt_node, none_node, bx)
    print(rh)

    // Enums: unit, payload, recursive
    let c = Color.Red
    let s1 = Shape.Circle(5)
    let s2 = Shape.Rect(3, 4)
    let s3 = Shape.Label(str("hi\n"))
    let mut expr = Expr.Add(Expr.Num(1), Expr.Neg(Expr.Num(2)))
    print(c, s1, s2, s3)
    print(expr)

    // Function values: top-level, in list, in struct, in optional
    let f = inc
    let opt_f: (fn(int) -> int)? = inc
    let none_f: (fn(int) -> int)? = none
    print(f, [inc, f], Box(v: inc), opt_f, none_f)

    // References (&T, &mut T, &&T)
    let p_nums = &nums
    let pp_nums = &p_nums
    print(p_nums, pp_nums)
    print(&mut nums)
    print(&pt, &node, &expr, &m_str, &opt_i)
    print(&mut pt, &mut node, &mut expr, &mut m_str, &mut opt_i)
    let mut top_s = str("hello")
    print(&top_s)
    print(&mut top_s)
}
"#;
        let expected = concat!(
            "42 3.14 true false a 🦀 hi owned\n",
            "[] [1, 2, 3] [[1, 2], [], [3]]\n",
            "[\"a\", \"b\\\"c\\\\d\\ne\\rf\\tg\", \"\"] [\"x\", \"y\"]\n",
            "['a', '\\'', '\\\\', '\\n', '\\r', '\\t', '🦀'] [true, false]\n",
            "[] [10, 20, 30] [\"hi\", \"a\\\"b\"] [[1, 2], [3, 4]]\n",
            "{} {\"k\": 1} {7: \"seven\"} {\"a\": \"b\\nc\"}\n",
            "42 none \"hello\" none \"view\" none\n",
            "99 none 88\n",
            "[1, none, 3] [\"a\", none]\n",
            "Empty() Point(x: 3, y: 4)\n",
            "User(name: \"Ada\", initial: 'A', tags: [\"dev\", \"ops\"], nick: none)\n",
            "Node(value: 1, next: Node(value: 2, next: none)) Node(value: 10, next: none) none Box(v: 7)\n",
            "RefHolder(r: 5, mr: 6, opt_r: 5, f: <fn>)\n",
            "Red Circle(5) Rect(3, 4) Label(\"hi\\n\")\n",
            "Add(Num(1), Neg(Num(2)))\n",
            "<fn> [<fn>, <fn>] Box(v: <fn>) <fn> none\n",
            "[1, 2, 3] [1, 2, 3]\n",
            "[1, 2, 3]\n",
            "Point(x: 3, y: 4) Node(value: 1, next: Node(value: 2, next: none)) Add(Num(1), Neg(Num(2))) {\"k\": 1} 42\n",
            "Point(x: 3, y: 4) Node(value: 1, next: Node(value: 2, next: none)) Add(Num(1), Neg(Num(2))) {\"k\": 1} 42\n",
            "hello\n",
            "hello\n",
        );
        run_in_all_three_allocator_modes(src, expected, true);

        // Multi-entry map prints both entries separated by ", " (hash order is randomized per run).
        let map_out = run_stdout(
            r#"
fn main() {
    let m: [&str: int] = ["a": 1, "b": 2]
    print(m)
}
"#,
        );
        assert!(
            map_out == "{\"a\": 1, \"b\": 2}\n" || map_out == "{\"b\": 2, \"a\": 1}\n",
            "unexpected multi-entry map output: {map_out:?}"
        );
    }

    #[test]
    fn native_integer_overflow_checked_and_wrapping() {
        // 1. Checked mode panics on overflow across signed/unsigned types, +, -, *, unary -, +=, -=, *=.
        let panic_cases: &[(&str, &str)] = &[
            ("i8_add", "fn main() { let a: i8 = i8.max; let b: i8 = 1; print(a + b) }"),
            ("i8_sub", "fn main() { let a: i8 = i8.min; let b: i8 = 1; print(a - b) }"),
            ("i8_mul", "fn main() { let a: i8 = 16; let b: i8 = 8; print(a * b) }"),
            ("i8_neg", "fn main() { let a: i8 = i8.min; print(-a) }"),
            ("i8_add_assign", "fn main() { let mut a: i8 = 127; a += 1; print(a) }"),
            ("i8_sub_assign", "fn main() { let mut a: i8 = -128; a -= 1; print(a) }"),
            ("i8_mul_assign", "fn main() { let mut a: i8 = 64; a *= 2; print(a) }"),
            ("i16_add", "fn main() { let a: i16 = i16.max; print(a + 1i16) }"),
            ("i16_neg", "fn main() { let a: i16 = i16.min; print(-a) }"),
            ("i32_mul", "fn main() { let a: i32 = 100000; print(a * a) }"),
            ("i32_neg", "fn main() { let a: i32 = i32.min; print(-a) }"),
            ("i64_add", "fn main() { let a = i64.max; print(a + 1) }"),
            ("i64_sub", "fn main() { let a = i64.min; print(a - 1) }"),
            ("i64_mul", "fn main() { let a = i64.max; print(a * 2) }"),
            ("i64_neg", "fn main() { let a = i64.min; print(-a) }"),
            ("i64_add_assign", "fn main() { let mut a = i64.max; a += 1; print(a) }"),
            ("isize_add", "fn main() { let a: isize = isize.max; print(a + 1isize) }"),
            ("isize_neg", "fn main() { let a: isize = isize.min; print(-a) }"),
            ("i128_add", "fn main() { let a: i128 = i128.max; print(a + 1i128) }"),
            ("i128_sub", "fn main() { let a: i128 = i128.min; print(a - 1i128) }"),
            ("i128_mul", "fn main() { let a: i128 = i128.max; print(a * 2i128) }"),
            ("i128_neg", "fn main() { let a: i128 = i128.min; print(-a) }"),
            ("u8_add", "fn main() { let a: u8 = u8.max; print(a + 1u8) }"),
            ("u8_sub", "fn main() { let a: u8 = 0; print(a - 1u8) }"),
            ("u8_mul", "fn main() { let a: u8 = 16; print(a * 16u8) }"),
            ("u8_sub_assign", "fn main() { let mut a: u8 = 0; a -= 1u8; print(a) }"),
            ("u16_add", "fn main() { let a: u16 = u16.max; print(a + 1u16) }"),
            ("u32_sub", "fn main() { let a: u32 = 0; print(a - 1u32) }"),
            ("u64_add", "fn main() { let a: u64 = u64.max; print(a + 1u64) }"),
            ("u64_sub", "fn main() { let a: u64 = 0; print(a - 1u64) }"),
            ("u64_mul", "fn main() { let a: u64 = u64.max; print(a * 2u64) }"),
            ("usize_add", "fn main() { let a: usize = usize.max; print(a + 1usize) }"),
            ("usize_sub", "fn main() { let a: usize = 0; print(a - 1usize) }"),
            ("usize_mul", "fn main() { let a: usize = usize.max; print(a * 2usize) }"),
            ("u128_add", "fn main() { let a: u128 = u128.max; print(a + 1u128) }"),
            ("u128_sub", "fn main() { let a: u128 = 0; print(a - 1u128) }"),
            ("u128_mul", "fn main() { let a: u128 = u128.max; print(a * 2u128) }"),
            ("u8_shift", "fn main() { let a: u8 = 200; let n: u8 = 8; print(a << n) }"),
            ("u8_shift_assign", "fn main() { let mut a: u8 = 200; a >>= 8; print(a) }"),
            ("i8_shift_negative", "fn main() { let a: i8 = 1; let n: i8 = -1; print(a << n) }"),
            ("i32_shift_assign", "fn f(n: i32) -> i32 { let mut a: i32 = 1; a <<= n; return a } fn main() { print(f(32)) }"),
            ("usize_shift", "fn f(n: usize) -> usize { return n >> n } fn main() { print(f(64)) }"),
            ("i64_shift_smallest", "fn f(n: int) -> int { return 1 >> n } fn main() { print(f(i64.min)) }"),
            ("u128_shift", "fn f(n: u128) -> u128 { return 1 << n } fn main() { print(f(128)) }"),
            ("u128_shift_wide", "fn f(n: u128) -> u128 { return 1 << n } fn main() { print(f(1u128 << 64)) }"),
            ("i128_shift_negative", "fn f(n: i128) -> i128 { return 1 >> n } fn main() { print(f(-1)) }"),
        ];
        std::thread::scope(|s| {
            for chunk in panic_cases.chunks(panic_cases.len().div_ceil(4)) {
                s.spawn(move || {
                    for (label, src) in chunk {
                        let out = build_and_run_opts(src, false, true);
                        let stderr = String::from_utf8_lossy(&out.stderr);
                        let want = if label.contains("shift") { "shift by too many bits" } else { "integer overflow" };
                        assert!(
                            !out.status.success() && stderr.contains(want),
                            "{label} (debug checked): expected `{want}`, got status={:?} stderr={stderr}",
                            out.status
                        );
                    }
                });
            }
        });

        // Release + check_overflow=true also panics cleanly.
        let rel_chk = build_and_run_opts(
            "fn main() { let a: i8 = i8.max; print(a + 1i8) }",
            true,
            true,
        );
        assert!(
            !rel_chk.status.success()
                && String::from_utf8_lossy(&rel_chk.stderr).contains("integer overflow"),
            "release checked should panic on overflow"
        );

        // 2. Non-overflowing boundary arithmetic & floats work in checked mode.
        let ok_src = r#"
fn main() {
    let a: i8 = -127
    let b = -a
    let c: i64 = i64.max - 1 + 1
    let d: u8 = u8.max - 255u8
    let e: i128 = i128.min + 1i128 - 1i128
    let f: u128 = u128.max - 1u128 + 1u128
    let g: f64 = -(-1.5)
    print(b, c == i64.max, d, e == i128.min, f == u128.max, g)
}
"#;
        let ok_out = build_and_run_opts(ok_src, false, true);
        assert!(
            ok_out.status.success(),
            "boundary checked ops failed: {}",
            String::from_utf8_lossy(&ok_out.stderr)
        );
        assert_eq!(
            String::from_utf8(ok_out.stdout).unwrap(),
            "127 true 0 true true 1.5\n"
        );

        // 3. Wrapping mode wraps cleanly in both release and debug builds.
        let wrap_src = r#"
fn main() {
    let a: i8 = i8.max
    let b: i8 = i8.min
    let mut c: i8 = 127
    c += 1
    let d: u8 = u8.max
    let e: u8 = 0
    let f: i64 = i64.max
    let g: i64 = i64.min
    let h: u64 = u64.max
    let u: usize = 0
    let bi: i128 = i128.max
    let bu: u128 = u128.max
    print(a + 1i8, b - 1i8, 16i8 * 8i8, -b, c)
    print(d + 1u8, e - 1u8, 16u8 * 16u8)
    print(f + 1 == g, g - 1 == f, -g == g)
    print(h + 1u64, u - 1usize == usize.max)
    print(bi + 1i128 == i128.min, bu + 1u128)
}
"#;
        let wrap_expected = "-128 127 -128 -128 -128\n0 255 0\ntrue true true\n0 true\ntrue 0\n";
        for release in [true, false] {
            let out = build_and_run_opts(wrap_src, release, false);
            assert!(
                out.status.success(),
                "wrap mode (release={release}) failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            assert_eq!(String::from_utf8(out.stdout).unwrap(), wrap_expected);
        }

        // 4. Division by zero and MIN / -1 / MIN % -1 still panic in BOTH modes.
        for check_overflow in [false, true] {
            for (label, src, needle) in [
                ("div_zero", "fn main() { let a = 10; let b = 0; print(a / b) }", "division by zero"),
                ("rem_zero", "fn main() { let a = 10; let b = 0; print(a % b) }", "remainder by zero"),
                ("div_min", "fn main() { let a = i64.min; let b = -1; print(a / b) }", "integer overflow in division"),
                ("rem_min", "fn main() { let a = i64.min; let b = -1; print(a % b) }", "integer overflow in remainder"),
            ] {
                let out = build_and_run_opts(src, !check_overflow, check_overflow);
                let stderr = String::from_utf8_lossy(&out.stderr);
                assert!(
                    !out.status.success() && stderr.contains(needle),
                    "{label} (check_overflow={check_overflow}): expected `{needle}`, got stderr={stderr}"
                );
            }
        }
    }

    #[test]
    fn when_mut_payload_bindings_run_cleanly() {
        let src = r#"
enum Shape {
    Circle(r: float)
    Rect(w: float, h: float)
    Tagged(ok: bool, tag: char, n: int, name: str)
    Point
}

enum Expr {
    Num(int)
    Add(Expr, Expr)
}

enum Boxed[T] {
    Full(T)
    Empty
}

fn scale(x: &mut float, k: float) { *x *= k }
fn swap_f(a: &mut float, b: &mut float) {
    let tmp = *a
    *a = *b
    *b = tmp
}

fn area(s: &Shape) -> float {
    return when s {
        Circle(r) { r * r }
        Rect(w, h) { w * h }
        Tagged(_ok, _tag, n, _name) { n as float }
        Point { 0.0 }
    }
}

fn double_nums(e: &mut Expr) {
    when e {
        Num(n) { *n *= 2 }
        Add(a, b) {
            double_nums(a)
            double_nums(b)
        }
    }
}

fn eval_expr(e: &Expr) -> int {
    return when e {
        Num(n) { n }
        Add(a, b) { eval_expr(a) + eval_expr(b) }
    }
}

fn replace_left(e: &mut Expr, v: int) {
    when e {
        Add(a, _b) { *a = Expr.Num(v) }
        Num(_) {}
    }
}

fn set_boxed[T](b: &mut Boxed[T] from v, v: T) {
    when b {
        Full(x) { *x = v }
        Empty {}
    }
}

fn main() {
    let mut c = Shape.Circle(2.0)
    when &mut c {
        Circle(r) {
            *r *= 2.0
            scale(r, 1.5)
        }
        _ {}
    }
    print(area(&c))

    let mut r = Shape.Rect(3.0, 5.0)
    let pr = &mut r
    when pr {
        Rect(w, h) {
            *w += 1.0
            *h *= 2.0
            swap_f(w, h)
        }
        _ {}
    }
    when &r {
        Rect(w, h) { print(w, h) }
        _ {}
    }

    let mut t = Shape.Tagged(ok: false, tag: 'a', n: 10, name: str("hello"))
    when &mut t {
        Tagged(ok, tag, n, name) {
            *ok = true
            *tag = 'Z'
            *n += 32
            name.push_str("-world")
        }
        _ {}
    }
    when &t {
        Tagged(ok, tag, n, name) { print(ok, tag, n, name) }
        _ {}
    }

    let mut e = Expr.Add(Expr.Num(3), Expr.Add(Expr.Num(4), Expr.Num(5)))
    double_nums(&mut e)
    print(eval_expr(&e))
    replace_left(&mut e, 100)
    print(eval_expr(&e))

    let mut bi = Boxed.Full(1)
    set_boxed(&mut bi, 99)
    when &bi {
        Full(x) { print(x) }
        Empty {}
    }
}
"#;
        let expected = "\
36\n\
10 4\n\
true Z 42 hello-world\n\
24\n\
118\n\
99\n";
        run_in_all_three_allocator_modes(src, expected, true);
    }

    #[test]
    fn assert_builtin_runs_short_circuits_panics_and_shadows() {
        // Passing assertions + short-circuit check + owned str auto-borrow (not moved)
        let ok_src = r#"
fn side_effect(counter: &mut int) -> &str {
    *counter += 1
    return "should not run"
}

fn main() {
    let mut c = 0
    assert(1 + 1 == 2)
    assert(2 < 3, "math works")
    let msg = str("owned-msg-that-lives-on-the-heap")
    assert(true, msg)
    assert(true, &msg)
    let mut m = str("mut-msg")
    let mr = &mut m
    assert(true, mr)
    mr.push_str("-ok")
    assert(true, f"val={c} msg={msg}")
    assert(true, side_effect(&mut c))
    print(c, msg, m)
}
"#;
        run_in_all_three_allocator_modes(
            ok_src,
            "0 owned-msg-that-lives-on-the-heap mut-msg-ok\n",
            true,
        );

        // User-defined `fn assert` shadows built-in `assert`
        let shadow_src = r#"
fn assert(x: int) -> int { return x + 1 }
fn main() { print(assert(41)) }
"#;
        run_in_all_three_allocator_modes(shadow_src, "42\n", true);

        // Failing assertions panic cleanly with expected messages
        for (label, bad_prog, want_err) in [
            (
                "assert_no_msg",
                "fn main() { assert(1 == 2) }",
                "assertion failed",
            ),
            (
                "assert_lit_msg",
                "fn main() { assert(false, \"bad value\") }",
                "assertion failed: bad value",
            ),
            (
                "assert_fmt_msg",
                "fn main() { let x = 42; assert(x < 0, f\"got {x}\") }",
                "assertion failed: got 42",
            ),
            (
                "assert_owned_str_msg",
                "fn main() { let s = str(\"owned failure message\"); assert(false, s) }",
                "assertion failed: owned failure message",
            ),
            (
                "assert_empty_msg",
                "fn main() { assert(false, \"\") }",
                "assertion failed",
            ),
        ] {
            let out = build_and_run(bad_prog, None);
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(
                !out.status.success() && stderr.contains(want_err),
                "{label}: expected panic `{want_err}`, got status={:?}, stderr={stderr}",
                out.status
            );
        }
    }

    #[test]
    fn numeric_math_and_overflow_methods_run_ubsan_clean() {
        let src = r#"
fn main() {
    // Float f64 math
    assert((-3.5).abs() == 3.5)
    assert((3.5).abs() == 3.5)
    assert((9.0).sqrt() == 3.0)
    assert((0.0).sqrt() == 0.0)
    assert((-1.0).sqrt().is_nan())
    assert((2.7).floor() == 2.0)
    assert((-2.7).floor() == -3.0)
    assert((2.1).ceil() == 3.0)
    assert((-2.7).ceil() == -2.0)
    assert((2.4).round() == 2.0)
    assert((2.5).round() == 3.0)
    assert((-2.5).round() == -3.0)
    assert((3.0).min(5.0) == 3.0)
    assert((3.0).max(5.0) == 5.0)
    assert((3.0).min(f64.nan) == 3.0)
    assert((3.0).max(f64.nan) == 3.0)

    // Float f32 math + auto-deref through ref
    let f32a: f32 = -4.0
    let rf32 = &f32a
    assert(rf32.abs() == 4.0)
    assert((16.0f32).sqrt() == 4.0)
    assert((2.7f32).floor() == 2.0)
    assert((-2.1f32).ceil() == -2.0)
    assert((2.5f32).round() == 3.0)
    assert((2.0f32).min(5.0) == 2.0)
    assert((2.0f32).max(5.0) == 5.0)

    // Signed integer abs (including MIN without UB) + min/max across all signed widths
    assert((-5i8).abs() == 5 && i8.min.abs() == i8.min && (-3i8).min(2) == -3 && (-3i8).max(2) == 2)
    assert((-5i16).abs() == 5 && i16.min.abs() == i16.min && (-3i16).min(2) == -3 && (-3i16).max(2) == 2)
    assert((-5i32).abs() == 5 && i32.min.abs() == i32.min && (-3i32).min(2) == -3 && (-3i32).max(2) == 2)
    assert((-5).abs() == 5 && int.min.abs() == int.min && (-3).min(2) == -3 && (-3).max(2) == 2)
    assert((-5isize).abs() == 5 && isize.min.abs() == isize.min && (-3isize).min(2) == -3 && (-3isize).max(2) == 2)
    assert((-5i128).abs() == 5 && i128.min.abs() == i128.min && (-3i128).min(2) == -3 && (-3i128).max(2) == 2)

    // Bits of all widths. A negative number has its highest bits set, and 0 has only zeros.
    assert((-1i8).count_ones() == 8 && (-1i8).leading_zeros() == 0 && i8.min.trailing_zeros() == 7 && (40i8).leading_zeros() == 2 && (40i8).trailing_zeros() == 3)
    assert((0i8).count_ones() == 0 && (0i8).leading_zeros() == 8 && (0i8).trailing_zeros() == 8)
    assert((-1i16).count_ones() == 16 && (-1i16).leading_zeros() == 0 && i16.min.trailing_zeros() == 15 && (40i16).leading_zeros() == 10 && (40i16).trailing_zeros() == 3)
    assert((0i16).count_ones() == 0 && (0i16).leading_zeros() == 16 && (0i16).trailing_zeros() == 16)
    assert((-1i32).count_ones() == 32 && (-1i32).leading_zeros() == 0 && i32.min.trailing_zeros() == 31 && (40i32).leading_zeros() == 26 && (40i32).trailing_zeros() == 3)
    assert((0i32).count_ones() == 0 && (0i32).leading_zeros() == 32 && (0i32).trailing_zeros() == 32)
    assert((-1).count_ones() == 64 && (-1).leading_zeros() == 0 && int.min.trailing_zeros() == 63 && (40).leading_zeros() == 58 && (40).trailing_zeros() == 3)
    assert((0).count_ones() == 0 && (0).leading_zeros() == 64 && (0).trailing_zeros() == 64)
    assert((-1isize).count_ones() == 64 && (-1isize).leading_zeros() == 0 && isize.min.trailing_zeros() == 63 && (40isize).leading_zeros() == 58 && (40isize).trailing_zeros() == 3)
    assert((0isize).count_ones() == 0 && (0isize).leading_zeros() == 64 && (0isize).trailing_zeros() == 64)
    assert((-1i128).count_ones() == 128 && (-1i128).leading_zeros() == 0 && i128.min.trailing_zeros() == 127 && (40i128).leading_zeros() == 122 && (40i128).trailing_zeros() == 3)
    assert((0i128).count_ones() == 0 && (0i128).leading_zeros() == 128 && (0i128).trailing_zeros() == 128)
    assert(u8.max.count_ones() == 8 && u8.max.leading_zeros() == 0 && (1u8 << 7).trailing_zeros() == 7 && (40u8).leading_zeros() == 2 && (40u8).trailing_zeros() == 3)
    assert((0u8).count_ones() == 0 && (0u8).leading_zeros() == 8 && (0u8).trailing_zeros() == 8)
    assert(u16.max.count_ones() == 16 && u16.max.leading_zeros() == 0 && (1u16 << 15).trailing_zeros() == 15 && (40u16).leading_zeros() == 10 && (40u16).trailing_zeros() == 3)
    assert((0u16).count_ones() == 0 && (0u16).leading_zeros() == 16 && (0u16).trailing_zeros() == 16)
    assert(u32.max.count_ones() == 32 && u32.max.leading_zeros() == 0 && (1u32 << 31).trailing_zeros() == 31 && (40u32).leading_zeros() == 26 && (40u32).trailing_zeros() == 3)
    assert((0u32).count_ones() == 0 && (0u32).leading_zeros() == 32 && (0u32).trailing_zeros() == 32)
    assert(u64.max.count_ones() == 64 && u64.max.leading_zeros() == 0 && (1u64 << 63).trailing_zeros() == 63 && (40u64).leading_zeros() == 58 && (40u64).trailing_zeros() == 3)
    assert((0u64).count_ones() == 0 && (0u64).leading_zeros() == 64 && (0u64).trailing_zeros() == 64)
    assert(usize.max.count_ones() == 64 && usize.max.leading_zeros() == 0 && (1usize << 63).trailing_zeros() == 63 && (40usize).leading_zeros() == 58 && (40usize).trailing_zeros() == 3)
    assert((0usize).count_ones() == 0 && (0usize).leading_zeros() == 64 && (0usize).trailing_zeros() == 64)
    assert(u128.max.count_ones() == 128 && u128.max.leading_zeros() == 0 && (1u128 << 127).trailing_zeros() == 127 && (40u128).leading_zeros() == 122 && (40u128).trailing_zeros() == 3)
    assert((0u128).count_ones() == 0 && (0u128).leading_zeros() == 128 && (0u128).trailing_zeros() == 128)
    let number = 40u64
    let behind = &number
    assert(behind.count_ones() == 2 && number >> behind.trailing_zeros() == 5)

    // Unsigned integer min/max across all unsigned widths
    assert((3u8).min(7) == 3 && (3u8).max(7) == 7)
    assert((3u16).min(7) == 3 && (3u16).max(7) == 7)
    assert((3u32).min(7) == 3 && (3u32).max(7) == 7)
    assert((3u64).min(7) == 3 && (3u64).max(7) == 7)
    assert((3usize).min(7) == 3 && (3usize).max(7) == 7)
    assert((3u128).min(7) == 3 && (3u128).max(7) == 7)

    // i8 overflow methods
    assert(i8.max.wrapping_add(1) == i8.min)
    assert(i8.min.wrapping_sub(1) == i8.max)
    assert(i8.min.wrapping_mul(-1) == i8.min)
    assert((100i8).wrapping_mul(2) == -56)
    assert(i8.max.checked_add(1) == none)
    assert(((100i8).checked_add(27) else 0) == 127)
    assert(i8.min.checked_sub(1) == none)
    assert((0i8).checked_sub(i8.min) == none)
    assert(i8.min.checked_mul(-1) == none)
    assert((-1i8).checked_mul(i8.min) == none)
    assert(((10i8).checked_mul(12) else 0) == 120)
    assert(i8.max.saturating_add(10) == i8.max)
    assert(i8.min.saturating_add(-10) == i8.min)
    assert(i8.min.saturating_sub(10) == i8.min)
    assert((0i8).saturating_sub(i8.min) == i8.max)
    assert(i8.min.saturating_mul(-1) == i8.max)
    assert(i8.min.saturating_mul(2) == i8.min)
    assert(i8.max.saturating_mul(2) == i8.max)
    assert(i8.max.saturating_mul(-2) == i8.min)

    // u8 overflow methods
    assert(u8.max.wrapping_add(1) == 0)
    assert((0u8).wrapping_sub(1) == u8.max)
    assert((200u8).wrapping_mul(2) == 144)
    assert(u8.max.checked_add(1) == none)
    assert(((200u8).checked_add(55) else 0) == 255)
    assert((0u8).checked_sub(1) == none)
    assert(((10u8).checked_sub(3) else 0) == 7)
    assert((200u8).checked_mul(2) == none)
    assert(((15u8).checked_mul(17) else 0) == 255)
    assert(u8.max.saturating_add(10) == u8.max)
    assert((5u8).saturating_sub(10) == 0)
    assert((200u8).saturating_mul(2) == u8.max)

    // i16 & u16 (especially u16.max * u16.max C signed-int promotion trap!)
    assert(i16.max.wrapping_add(1) == i16.min)
    assert(i16.min.wrapping_sub(1) == i16.max)
    assert(i16.min.wrapping_mul(-1) == i16.min)
    assert(i16.max.checked_add(1) == none && i16.min.checked_sub(1) == none && i16.min.checked_mul(-1) == none)
    assert(i16.max.saturating_add(1) == i16.max && i16.min.saturating_sub(1) == i16.min && i16.min.saturating_mul(-1) == i16.max)
    assert(u16.max.wrapping_mul(u16.max) == 1)
    assert(u16.max.checked_mul(u16.max) == none)
    assert(u16.max.saturating_mul(u16.max) == u16.max)
    assert(u16.max.wrapping_add(1) == 0 && (0u16).wrapping_sub(1) == u16.max)
    assert(u16.max.checked_add(1) == none && (0u16).checked_sub(1) == none)
    assert(u16.max.saturating_add(1) == u16.max && (0u16).saturating_sub(1) == 0)

    // i32 & u32
    assert(i32.max.wrapping_add(1) == i32.min && i32.min.wrapping_sub(1) == i32.max && i32.min.wrapping_mul(-1) == i32.min)
    assert(i32.max.checked_add(1) == none && i32.min.checked_sub(1) == none && i32.min.checked_mul(-1) == none)
    assert(i32.max.saturating_add(1) == i32.max && i32.min.saturating_sub(1) == i32.min && i32.min.saturating_mul(-1) == i32.max)
    assert(u32.max.wrapping_add(1) == 0 && (0u32).wrapping_sub(1) == u32.max && u32.max.wrapping_mul(2) == u32.max - 1)
    assert(u32.max.checked_add(1) == none && (0u32).checked_sub(1) == none && u32.max.checked_mul(2) == none)
    assert(u32.max.saturating_add(1) == u32.max && (0u32).saturating_sub(1) == 0 && u32.max.saturating_mul(2) == u32.max)

    // i64/int, u64, isize, usize
    assert(int.max.wrapping_add(1) == int.min && int.min.wrapping_sub(1) == int.max && int.min.wrapping_mul(-1) == int.min)
    assert(int.max.checked_add(1) == none && int.min.checked_sub(1) == none && int.min.checked_mul(-1) == none)
    assert(((100).checked_add(23) else 0) == 123 && ((100).checked_sub(23) else 0) == 77 && ((100).checked_mul(23) else 0) == 2300)
    assert(int.max.saturating_add(1) == int.max && int.min.saturating_sub(1) == int.min && int.min.saturating_mul(-1) == int.max)
    assert(u64.max.wrapping_add(1) == 0 && (0u64).wrapping_sub(1) == u64.max && u64.max.wrapping_mul(2) == u64.max - 1)
    assert(u64.max.checked_add(1) == none && (0u64).checked_sub(1) == none && u64.max.checked_mul(2) == none)
    assert(u64.max.saturating_add(1) == u64.max && (0u64).saturating_sub(1) == 0 && u64.max.saturating_mul(2) == u64.max)
    assert(isize.max.wrapping_add(1) == isize.min && isize.min.wrapping_sub(1) == isize.max && isize.min.wrapping_mul(-1) == isize.min)
    assert(isize.max.checked_add(1) == none && isize.min.checked_sub(1) == none && isize.min.checked_mul(-1) == none)
    assert(isize.max.saturating_add(1) == isize.max && isize.min.saturating_sub(1) == isize.min && isize.min.saturating_mul(-1) == isize.max)
    assert(usize.max.wrapping_add(1) == 0 && (0usize).wrapping_sub(1) == usize.max && usize.max.wrapping_mul(2) == usize.max - 1)
    assert(usize.max.checked_add(1) == none && (0usize).checked_sub(1) == none && usize.max.checked_mul(2) == none)
    assert(usize.max.saturating_add(1) == usize.max && (0usize).saturating_sub(1) == 0 && usize.max.saturating_mul(2) == usize.max)

    // i128 boundary cases (including 2^64 * 2^63, MIN * -1, MIN * MIN)
    assert(i128.max.wrapping_add(1) == i128.min)
    assert(i128.min.wrapping_sub(1) == i128.max)
    assert(i128.min.wrapping_mul(-1) == i128.min)
    assert(i128.max.checked_add(1) == none)
    assert(i128.min.checked_sub(1) == none)
    assert(i128.min.checked_mul(-1) == none)
    assert((-1i128).checked_mul(i128.min) == none)
    assert((i128.min.checked_mul(1) else 0) == i128.min)
    assert((i128.max.checked_mul(-1) else 0) == -i128.max)
    assert((i128.min.checked_mul(0) else 1) == 0)
    assert(i128.min.checked_mul(i128.min) == none)
    let p64: i128 = 1i128 << 64
    let p63: i128 = 1i128 << 63
    assert(p64.checked_mul(p63) == none)
    assert(((-p64).checked_mul(p63) else 0) == i128.min)
    assert(i128.max.saturating_add(1) == i128.max)
    assert(i128.min.saturating_add(-1) == i128.min)
    assert(i128.min.saturating_sub(1) == i128.min)
    assert((0i128).saturating_sub(i128.min) == i128.max)
    assert(i128.min.saturating_mul(-1) == i128.max)
    assert(i128.min.saturating_mul(2) == i128.min)
    assert(i128.min.saturating_mul(i128.min) == i128.max)

    // u128 boundary cases
    assert(u128.max.wrapping_add(1) == 0)
    assert((0u128).wrapping_sub(1) == u128.max)
    assert(u128.max.wrapping_mul(2) == u128.max - 1)
    assert(u128.max.checked_add(1) == none)
    assert((0u128).checked_sub(1) == none)
    assert(u128.max.checked_mul(2) == none)
    assert((u128.max.checked_mul(1) else 0) == u128.max)
    assert((u128.max.checked_mul(0) else 1) == 0)
    let u64b: u128 = 1u128 << 64
    assert(u64b.checked_mul(u64b) == none)
    assert(u64b.checked_mul(u64b - 1) != none)
    assert(u128.max.saturating_add(1) == u128.max)
    assert((0u128).saturating_sub(1) == 0)
    assert(u128.max.saturating_mul(2) == u128.max)

    print("all-ok")
}
"#;
        run_in_all_three_allocator_modes(src, "all-ok\n", true);

        // Also compile and run WITHOUT `-fwrapv` under strict UBSan to prove zero signed-overflow UB!
        let tokens = lexer::lex(src).unwrap();
        let prog = parser::parse(&tokens).unwrap();
        let reg = checker::check(&prog).unwrap();
        let module = ir::lower(&prog, &reg);
        ir::verify(&module).unwrap();
        let c_src = emit_c(&module, &reg);

        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let c_path =
            std::env::temp_dir().join(format!("kraken_math_ubsan_{}_{id}.c", std::process::id()));
        let bin =
            std::env::temp_dir().join(format!("kraken_math_ubsan_{}_{id}", std::process::id()));
        fs::write(&c_path, &c_src).unwrap();
        let cc = Command::new("clang")
            .args([
                "-std=c11",
                "-Wall",
                "-Wextra",
                "-Werror",
                "-O1",
                "-g",
                "-fsanitize=undefined",
                "-fno-sanitize-recover=all",
                "-o",
            ])
            .arg(&bin)
            .arg(&c_path)
            .arg("-lm")
            .output()
            .expect("clang strict ubsan failed");
        let _ = fs::remove_file(&c_path);
        assert!(
            cc.status.success(),
            "strict UBSan compile failed:\n{}\n--- C ---\n{c_src}",
            String::from_utf8_lossy(&cc.stderr)
        );
        let run = Command::new(&bin).output().expect("strict ubsan run failed");
        let _ = fs::remove_file(&bin);
        let _ = fs::remove_dir_all(format!("{}.dSYM", bin.display()));
        assert!(
            run.status.success(),
            "strict UBSan run failed:\n{}",
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(String::from_utf8(run.stdout).unwrap(), "all-ok\n");
    }

    #[test]
    fn streaming_lines_and_fast_parse_int_match_all_edge_cases() {
        let src = r#"
struct Book {
    nums: [int]
    fn lines(&self) -> [int] { return self.nums.copy() }
}

fn check_lines_same(s: &str) {
    let mut streamed: [str] = []
    for line in s.lines() {
        streamed.push(line.copy())
    }
    let mut ref_streamed: [str] = []
    for line in &s.lines() {
        ref_streamed.push(line.copy())
    }
    let materialized = s.lines()
    assert(streamed.len() == materialized.len())
    assert(ref_streamed.len() == materialized.len())
    for i in 0..materialized.len() {
        assert(streamed[i] == materialized[i])
        assert(ref_streamed[i] == materialized[i])
    }
}

fn main() {
    // Streaming `.lines()` matches materialized `.lines()` on every boundary case
    check_lines_same("")
    check_lines_same("\n")
    check_lines_same("\n\n")
    check_lines_same("a")
    check_lines_same("a\n")
    check_lines_same("a\nb")
    check_lines_same("a\r\nb\r\n")
    check_lines_same("\r\n")
    check_lines_same("a\r")
    check_lines_same("a\r\nb\rc\n\nd")

    // Owned `str` and temporary expression `.lines()` streaming
    let owned = str("10\n-20\r\n30")
    let mut sum = 0
    for line in owned.lines() {
        sum += line.parse_int() else 0
    }
    assert(sum == 20)

    let mut sum2 = 0
    for line in f"  1\n2\n3  ".trim().lines() {
        sum2 += line.parse_int() else 0
    }
    assert(sum2 == 6)

    // User struct with custom `.lines()` still works cleanly
    let book = Book(nums: [4, 5, 6])
    let mut bsum = 0
    for n in book.lines() { bsum += n }
    assert(bsum == 15)

    // Fast `parse_int` edge cases (<=18 digits fast path AND 19+ digits slow path)
    assert("".parse_int() == none)
    assert("-".parse_int() == none)
    assert("+".parse_int() == none)
    assert(("0".parse_int() else -1) == 0)
    assert(("-0".parse_int() else -1) == 0)
    assert(("+0".parse_int() else -1) == 0)
    assert(("42".parse_int() else 0) == 42)
    assert(("+42".parse_int() else 0) == 42)
    assert(("-42".parse_int() else 0) == -42)
    assert(("999999999999999999".parse_int() else 0) == 999999999999999999)
    assert(("-999999999999999999".parse_int() else 0) == -999999999999999999)
    assert(("9223372036854775807".parse_int() else 0) == int.max)
    assert(("-9223372036854775808".parse_int() else 0) == int.min)
    assert("9223372036854775808".parse_int() == none)
    assert("-9223372036854775809".parse_int() == none)
    assert(("000000000000000000042".parse_int() else 0) == 42)
    assert(("-000000000000000000042".parse_int() else 0) == -42)
    assert(" 1".parse_int() == none)
    assert("1 ".parse_int() == none)
    assert("1_000".parse_int() == none)
    assert("12a".parse_int() == none)
    assert("99999999999999999999x".parse_int() == none)

    // `let n = xs.len()` bounds-check elision works cleanly with `.swap()`
    let mut xs = [3, 1, 2]
    let n = xs.len()
    for i in 0..n {
        xs.swap(i, 0)
        assert(xs[i] >= 1)
    }

    print("ok")
}
"#;
        run_in_all_three_allocator_modes(src, "ok\n", true);

        // Soundness: invalidated `let n = xs.len()` MUST still panic on out-of-bounds access!
        let bad_oob = r#"
fn main() {
    let mut xs = [1, 2, 3]
    let n = xs.len()
    let _ = xs.pop()
    for i in 0..n {
        print(xs[i])
    }
}
"#;
        let out = build_and_run(bad_oob, None);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success() && stderr.contains("list index out of bounds"),
            "expected list OOB panic after invalidated len alias, got status={:?}, stderr={stderr}",
            out.status
        );
    }

    #[test]
    fn native_runtime_std_modules_zero_leaks_under_sanitizers() {
        let project = crate::modules::tests::project_in(
            r#"--- main.kr
import "std/os"
import "std/clock"
import "std/fs"
import "std/exec"

fn main() {
    let argv = os.args()
    let missing_env = os.env("KRAKEN_NONEXISTENT_SANITIZER_VAR")
    let iso = clock.iso_text(0)
    let http = clock.http_date(0)
    let dir = fs.make_temp_dir() else err { print(err); return }
    let p = f"{dir}/data.txt"
    let b = f"{dir}/raw.bin"
    fs.write_file(&p, "one") else err { print(err); return }
    fs.append_file(&p, "-two") else err { print(err); return }
    let txt = fs.read_file(&p) else err { print(err); return }
    fs.write_bytes(&b, &[0u8, 255u8, 1u8]) else err { print(err); return }
    let raw = fs.read_bytes(&b) else err { print(err); return }
    let items = fs.list_dir(&dir) else err { print(err); return }
    let r = exec.run("/bin/echo", &[str("ok")], 5000) else err { print(err); return }
    fs.remove(&p) else err { print(err); return }
    fs.remove(&b) else err { print(err); return }
    fs.remove(&dir) else err { print(err); return }
    print(argv.len() >= 1, missing_env.is_none(), iso, http, txt, raw, items, r.code, r.stdout.trim())
}
"#,
        );
        let errs: Vec<_> = project.errors().collect();
        assert!(errs.is_empty(), "project errors: {errs:?}");
        let (prog, reg, check_errs) = project.check_all();
        assert!(check_errs.is_empty(), "check errors: {check_errs:?}");
        let module = ir::lower(&prog, &reg);
        ir::verify(&module).expect("ir verify failed");
        let c_src = emit_c(&module, &reg);

        let expected = "true true 1970-01-01T00:00:00.000Z Thu, 01 Jan 1970 00:00:00 GMT one-two [0, 255, 1] [\"data.txt\", \"raw.bin\"] 0 ok\n";

        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let c_path = std::env::temp_dir().join(format!("kraken_std_all_{}_{id}.c", std::process::id()));
        fs::write(&c_path, &c_src).unwrap();

        // Mode 1: -O3 -Wall -Wextra -Werror + fast allocator
        // Mode 2: -O2 -Wall -Wextra -Werror + -DKR_CHECK_ALLOC_SIZE (exact sized-free verification)
        // Mode 3: -O1 -g -DKR_PLAIN_MALLOC + ASan + UBSan
        let modes: &[(&str, &[&str])] = &[
            ("fast", &["-std=c11", "-fwrapv", "-Wall", "-Wextra", "-Werror", "-O3"]),
            ("chk", &["-std=c11", "-fwrapv", "-Wall", "-Wextra", "-Werror", "-O2", "-DKR_CHECK_ALLOC_SIZE"]),
            (
                "asan",
                &[
                    "-std=c11",
                    "-fwrapv",
                    "-Wall",
                    "-Wextra",
                    "-Werror",
                    "-O1",
                    "-g",
                    "-DKR_PLAIN_MALLOC",
                    "-fsanitize=address,undefined",
                    "-fno-sanitize-recover=undefined",
                ],
            ),
        ];
        for (label, flags) in modes {
            let bin = std::env::temp_dir().join(format!("kraken_std_all_{label}_{}_{id}", std::process::id()));
            let cc = Command::new("clang")
                .args(*flags)
                .arg("-o")
                .arg(&bin)
                .arg(&c_path)
                .arg("-lm")
                .output()
                .expect("clang failed");
            assert!(
                cc.status.success(),
                "{label} clang failed:\n{}",
                String::from_utf8_lossy(&cc.stderr)
            );
            let run = Command::new(&bin).output().expect("binary failed");
            let _ = fs::remove_file(&bin);
            let _ = fs::remove_dir_all(format!("{}.dSYM", bin.display()));
            assert!(
                run.status.success(),
                "{label} runtime failed:\n{}",
                String::from_utf8_lossy(&run.stderr)
            );
            assert_eq!(String::from_utf8(run.stdout).unwrap(), expected, "{label} stdout mismatch");
        }
        let _ = fs::remove_file(&c_path);
    }

    #[test]
    fn native_sqlite_and_net_zero_leaks_under_sanitizers() {
        let project = crate::modules::tests::project_in(
            r#"--- main.kr
import "std/sqlite"
import "std/net"

fn touch_net(s: &mut net.TcpStream) -> usize fails str {
    try s.write_str("hi", 100)
    try s.write_all(&[1u8, 2u8], 100)
    try s.shutdown_write()
    let mut buf: [u8] = []
    let n = try s.read(&mut buf, 64, 100)
    s.close_now(10)
    return n
}

fn main() {
    net.stop_on_signals() else err { print(err); return }
    let s0 = net.stopping()
    net.stop() else err { print(err); return }
    let s1 = net.stopping()
    if false {
        let mut l = net.TcpListener.bind("127.0.0.1", 0u16) else { return }
        let _p = l.port()
        let mut st = l.accept(10) else { return }
        let _ = touch_net(&mut st) else { return }
        let mut c = net.TcpStream.connect("127.0.0.1", 1u16, 10) else { return }
        let _ = touch_net(&mut c) else { return }
        l.close_now()
    }

    let db = sqlite.Db.open(":memory:") else err { print(err); return }
    db.exec("CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT, score REAL, raw BLOB); CREATE VIRTUAL TABLE ft USING fts5(body);") else err {
        print(err)
        return
    }
    db.begin_write() else err { print(err); return }
    let mut ins = db.prepare("INSERT INTO t (name, score, raw) VALUES (?1, ?2, ?3)") else err {
        print(err)
        return
    }
    ins.bind_text(1, "ada") else err { print(err); return }
    ins.bind_float(2, 3.5) else err { print(err); return }
    ins.bind_bytes(3, &[0u8, 7u8, 255u8]) else err { print(err); return }
    let _ = ins.step() else err { print(err); return }
    ins.clear_bindings()
    ins.reset()
    db.commit() else err { print(err); return }

    db.exec("INSERT INTO ft (body) VALUES ('hello kraken world')") else err { print(err); return }
    let qstr = sqlite.fts5_quote("kraken")
    let mut q = db.prepare("SELECT id, name, score, raw FROM t") else err { print(err); return }
    let has = q.step() else err { print(err); return }
    let id = q.column_int(0) else err { print(err); return }
    let name = q.column_text(1) else err { print(err); return }
    let score = q.column_float(2) else err { print(err); return }
    let raw = q.column_bytes(3) else err { print(err); return }
    let mut fq = db.prepare("SELECT body FROM ft WHERE ft MATCH ?1") else err { print(err); return }
    fq.bind_text(1, &qstr) else err { print(err); return }
    let fhas = fq.step() else err { print(err); return }
    let body = fq.column_text(0) else err { print(err); return }
    print(s0, s1, has, id, name, score, raw, fhas, body)
}
"#,
        );
        let errs: Vec<_> = project.errors().collect();
        assert!(errs.is_empty(), "project errors: {errs:?}");
        let (prog, reg, check_errs) = project.check_all();
        assert!(check_errs.is_empty(), "check errors: {check_errs:?}");
        let module = ir::lower(&prog, &reg);
        ir::verify(&module).expect("ir verify failed");
        let c_src = emit_c(&module, &reg);

        let expected = "false true true 1 ada 3.5 [0, 7, 255] true hello kraken world\n";
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let c_path = std::env::temp_dir().join(format!("kraken_netsql_{}_{id}.c", std::process::id()));
        fs::write(&c_path, &c_src).unwrap();

        let fast_obj = cached_sqlite_object(true, &[], &Needed::default()).expect("cached sqlite fast obj");
        let asan_flags = &[
            "-O1",
            "-g",
            "-fsanitize=address,undefined",
            "-fno-sanitize-recover=undefined",
        ];
        let asan_obj = cached_sqlite_object(false, asan_flags, &Needed::default()).expect("cached sqlite asan obj");

        let modes: &[(&str, &[&str], &Path)] = &[
            (
                "fast",
                &["-std=c11", "-fwrapv", "-Wall", "-Wextra", "-Werror", "-O3"],
                &fast_obj,
            ),
            (
                "chk",
                &[
                    "-std=c11",
                    "-fwrapv",
                    "-Wall",
                    "-Wextra",
                    "-Werror",
                    "-O2",
                    "-DKR_CHECK_ALLOC_SIZE",
                ],
                &fast_obj,
            ),
            (
                "asan",
                &[
                    "-std=c11",
                    "-fwrapv",
                    "-Wall",
                    "-Wextra",
                    "-Werror",
                    "-O1",
                    "-g",
                    "-DKR_PLAIN_MALLOC",
                    "-fsanitize=address,undefined",
                    "-fno-sanitize-recover=undefined",
                ],
                &asan_obj,
            ),
        ];
        for (label, flags, obj) in modes {
            let bin = std::env::temp_dir().join(format!(
                "kraken_netsql_{label}_{}_{id}",
                std::process::id()
            ));
            let cc = Command::new("clang")
                .args(*flags)
                .arg("-o")
                .arg(&bin)
                .arg(&c_path)
                .arg(obj)
                .arg("-lm")
                .output()
                .expect("clang failed");
            assert!(
                cc.status.success(),
                "{label} clang failed:\n{}",
                String::from_utf8_lossy(&cc.stderr)
            );
            let run = Command::new(&bin).output().expect("binary failed");
            let _ = fs::remove_file(&bin);
            let _ = fs::remove_dir_all(format!("{}.dSYM", bin.display()));
            assert!(
                run.status.success(),
                "{label} runtime failed:\n{}",
                String::from_utf8_lossy(&run.stderr)
            );
            assert_eq!(
                String::from_utf8(run.stdout).unwrap(),
                expected,
                "{label} stdout mismatch"
            );
        }
        let _ = fs::remove_file(&c_path);
    }

    #[test]
    fn native_sync_zero_leaks_and_races_under_sanitizers() {
        let project = crate::modules::tests::project_in(
            r#"--- main.kr
import "std/sync"
import { Channel, Mutex, Sender, Shared } from "std/sync"

struct Config {
    tag: str
    factor: int
}

struct Node {
    val: int
    next: Node?
}

fn inc(x: &mut int) {
    *x += 1
}

fn push_msg(xs: &mut [str], msg: str) {
    xs.push(msg)
}

fn read_int(x: &mut int) -> int {
    return *x
}

fn list_len(xs: &mut [str]) -> usize {
    return xs.len()
}

fn fiber_worker(id: int, ch: Sender[str], m: Mutex[int]) {
    if id % 2 == 0 {
        sync.yield_now()
    }
    m.update(inc)
    let _ = ch.send(f"fiber-{id}-heap-payload-0123456789")
}

fn os_worker(ch: Sender[str], logs: Mutex[[str]], cfg: Shared[Config]) {
    let c = cfg.get()
    logs.update_with(f"os:{c.tag}:{c.factor}", push_msg)
    let _ = ch.send(f"os-done-{c.tag}-heap-payload")
}

fn shared_reader(cfg: Shared[Config], text: Shared[str], out: Sender[int]) {
    let c = cfg.get()
    let t = text.get()
    let _ = out.send(c.factor + (t.len() as int))
}

/// How long the text is that comes back, or 0 if it was sent.
fn len_of_returned(out: &Sender[str], text: str) -> usize {
    out.try_send(text) else back { return back.value().len() }
    return 0
}

fn main() {
    let cfg = sync.shared(Config(tag: str("kraken-prod"), factor: 7))
    let text = sync.shared(str("shared-heap-string-0123456789"))
    let ch = Channel[str].new(8)
    let nums = sync.channel[int](8)
    let counter = sync.mutex(0)
    let logs = Mutex[[str]].new([])

    for i in 0..32 {
        sync.spawn3(fiber_worker, i, ch.sender.share(), counter.share())
    }
    sync.spawn_os3(os_worker, ch.sender, logs.share(), cfg.share())
    for _ in 0..8 {
        sync.spawn3(shared_reader, cfg.share(), text.share(), nums.sender.share())
    }

    let mut received = 0
    while received < 33 {
        let msg = ch.receiver.recv() else { break }
        if msg.len() > 0 {
            received += 1
        }
    }

    let mut sum = 0
    for _ in 0..8 {
        let v = nums.receiver.recv() else { break }
        sum += v
    }

    let all_done = sync.wait_all(10000)

    // A text that is dropped because nobody receives any more, one that comes back, two that are still inside, and
    // a type that contains itself.
    let drop_ch = Channel[str].new(4)
    drop_ch.sender.try_send(str("unread-heap-string-one-0123456789")) else { return }
    drop_ch.sender.try_send(str("unread-heap-string-two-0123456789")) else { return }
    drop_ch.receiver.close()
    let failed_send = drop_ch.sender.send(str("rejected-on-closed-0123456789"))
    let returned = len_of_returned(&drop_ch.sender, str("returned-on-closed-0123456789"))

    let node_ch = Channel[Node].new(2)
    node_ch.sender.try_send(Node(val: 10, next: Node(val: 20, next: none))) else { return }
    let popped = node_ch.receiver.try_recv() else { return }
    let inner_val = popped.next else { return }

    let prev = counter.swap(100)
    counter.set(prev)
    let final_count = counter.with_lock(read_int)
    let final_logs = logs.with_lock(list_len)
    print(all_done, received, sum, final_count, final_logs, failed_send, returned, popped.val, inner_val.val)
}
"#,
        );
        let errs: Vec<_> = project.errors().collect();
        assert!(errs.is_empty(), "project errors: {errs:?}");
        let (prog, reg, check_errs) = project.check_all();
        assert!(check_errs.is_empty(), "check errors: {check_errs:?}");
        let module = ir::lower(&prog, &reg);
        ir::verify(&module).expect("ir verify failed");
        let c_src = emit_c(&module, &reg);

        let expected = "true 33 288 32 1 false 29 10 20\n";
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let c_path = std::env::temp_dir().join(format!("kraken_sync_{}_{id}.c", std::process::id()));
        fs::write(&c_path, &c_src).unwrap();

        let modes: &[(&str, &[&str])] = &[
            (
                "fast",
                &["-std=c11", "-fwrapv", "-Wall", "-Wextra", "-Werror", "-O3"],
            ),
            (
                "chk",
                &[
                    "-std=c11",
                    "-fwrapv",
                    "-Wall",
                    "-Wextra",
                    "-Werror",
                    "-O2",
                    "-DKR_CHECK_ALLOC_SIZE",
                ],
            ),
            (
                "asan",
                &[
                    "-std=c11",
                    "-fwrapv",
                    "-Wall",
                    "-Wextra",
                    "-Werror",
                    "-O1",
                    "-g",
                    "-DKR_PLAIN_MALLOC",
                    "-fsanitize=address,undefined",
                    "-fno-sanitize-recover=undefined",
                ],
            ),
            (
                "tsan",
                &[
                    "-std=c11",
                    "-fwrapv",
                    "-Wall",
                    "-Wextra",
                    "-Werror",
                    "-O1",
                    "-g",
                    "-DKR_PLAIN_MALLOC",
                    "-fsanitize=thread",
                ],
            ),
        ];

        for (label, flags) in modes {
            // ThreadSanitizer can't start in an emulator, see `is_emulated` in src/runtime.rs.
            if *label == "tsan" && std::env::var_os("KRAKEN_EMULATED").is_some_and(|value| !value.is_empty()) {
                continue;
            }
            let bin = std::env::temp_dir().join(format!(
                "kraken_sync_{label}_{}_{id}",
                std::process::id()
            ));
            let mut cmd = Command::new("clang");
            cmd.args(*flags).arg("-fexceptions").arg("-o").arg(&bin).arg(&c_path).arg("-lm");
            #[cfg(target_os = "linux")]
            cmd.arg("-lpthread");
            let cc = cmd.output().expect("clang failed");
            assert!(
                cc.status.success(),
                "{label} clang failed:\n{}",
                String::from_utf8_lossy(&cc.stderr)
            );
            let run = Command::new(&bin).output().expect("binary failed");
            let _ = fs::remove_file(&bin);
            let _ = fs::remove_dir_all(format!("{}.dSYM", bin.display()));
            assert!(
                run.status.success(),
                "{label} runtime failed:\n{}",
                String::from_utf8_lossy(&run.stderr)
            );
            assert_eq!(
                String::from_utf8(run.stdout).unwrap(),
                expected,
                "{label} stdout mismatch"
            );
        }
        let _ = fs::remove_file(&c_path);
    }
}
