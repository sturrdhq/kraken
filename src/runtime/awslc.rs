//! AWS-LC, the library that does TLS for programs that use it. `KRAKEN_TLS_H` is the layer on
//! top that programs call.
//!
//! It is about 410 files in C, C++ and assembly, so compile it once with [`build`], keep the
//! result, and link it with [`LINK`]. `awslc/README.md` says where it comes from.
//!
//! Only clang and `ar` are needed. The C++ files use no part of the C++ library that would have
//! to be linked, so the finished programs only need the system's own library.

use std::path::Path;
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// The files of the release that are needed, unchanged.
pub static SOURCE: &[u8] = include_bytes!("awslc/source.tar.gz");

/// What to compile for which platform.
pub static FILES: &str = include_str!("awslc/files.txt");

/// For the command that links the program, on this system. On Linux the library has to come after
/// the program's own file, because the linker only takes what is missing at that moment.
pub const LINK: &[&str] = if cfg!(target_os = "macos") {
    &["-Wl,-dead_strip"]
} else {
    &["-Wl,--gc-sections", "-lpthread"]
};

/// For a program that can ask whom this computer trusts, too. macOS decides itself about that, and loading
/// these takes longer than the rest of a small program.
pub const LINK_SYSTEM: &[&str] = if cfg!(target_os = "macos") {
    &["-framework", "Security", "-framework", "CoreFoundation"]
} else {
    &[]
};

/// In front of `KRAKEN_TLS_H` for such a program.
pub const ASKS_SYSTEM: &str = "#define KR_TLS_SYSTEM\n";

/// For all files. The names are relative, so the result does not depend on the folder.
const FLAGS: &[&str] = &[
    "-O3",
    "-w",
    "-fPIC",
    "-fvisibility=hidden",
    "-Iinclude",
    "-Ithird_party/s2n-bignum/s2n-bignum-imported/include",
    "-DBORINGSSL_IMPLEMENTATION",
    "-DS2N_BN_HIDE_SYMBOLS",
    "-DNDEBUG",
    // Random numbers come from the system, as in Rust and Go.
    "-DDISABLE_CPU_JITTER_ENTROPY",
];

/// For C and C++.
const CODE_FLAGS: &[&str] = &[
    "-fno-common",
    // So that the linker can leave out what a program does not use.
    "-ffunction-sections",
    "-fdata-sections",
    "-DAWS_LC_STDALIGN_AVAILABLE",
    "-DAWS_LC_BUILTIN_SWAP_SUPPORTED",
];

/// The names of the platforms are `macos` or `linux`, `-`, and `aarch64` or `x86_64`.
pub fn this_platform() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

/// What to give to clang for a file, without its name.
fn flags(platform: &str, file: &str) -> Vec<&'static str> {
    let mut all = FLAGS.to_vec();
    let linux = platform.starts_with("linux-");
    if file.ends_with(".S") {
        all.push("-Wa,--noexecstack");
        return all;
    }
    all.extend(CODE_FLAGS);
    if linux {
        all.push("-DHAVE_LINUX_RANDOM_H");
    }
    if platform.ends_with("-aarch64") {
        // It is only used if the processor has it.
        all.push("-DMY_ASSEMBLER_SUPPORTS_NEON_SHA3_EXTENSION");
    }
    if file.ends_with(".cc") {
        all.extend(["-std=gnu++11", "-fno-exceptions", "-fno-rtti"]);
    } else {
        all.push("-std=gnu11");
        if linux {
            all.push("-D_XOPEN_SOURCE=700");
        }
    }
    all
}

/// The files to compile, each with the options that only this one needs. Empty if AWS-LC does
/// not support the platform.
fn compiled(platform: &str) -> Vec<(&'static str, Vec<&'static str>)> {
    let mut all = Vec::new();
    let (mut wanted, mut known) = (false, false);
    for line in FILES.lines() {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            wanted = name == "all" || name == platform;
            known |= name != "all" && name == platform;
        } else if wanted && !line.starts_with('#') {
            let mut parts = line.split(' ');
            all.extend(parts.next().map(|file| (file, parts.collect())));
        }
    }
    if known { all } else { Vec::new() }
}

/// Everything that decides what [`build`] makes, apart from clang and `extra`. For the name of a
/// file in a cache.
pub fn key(platform: &str) -> String {
    let mut key = String::from(platform);
    for (file, own) in compiled(platform) {
        key += &format!(
            "\n{file} {} {}",
            flags(platform, file).join(" "),
            own.join(" ")
        );
    }
    key
}

/// Compiles the library for `platform` and writes it to `out`, for example `libawslc.a`.
///
/// `dir` is a new, empty folder for the files in between, which the caller deletes afterwards.
/// `out` should be on the same disk, under a name that nobody else uses yet. Then the caller can
/// rename it, and nobody sees half of it. `extra` goes to clang for every file.
///
/// It uses all processors, for a few seconds.
pub fn build(platform: &str, dir: &Path, extra: &[&str], out: &Path) -> Result<(), String> {
    let mut todo = compiled(platform);
    if todo.is_empty() {
        return Err(format!("TLS is not available for {platform}"));
    }
    // This one includes about 200 others, so it takes the longest and has to start first.
    todo.sort_by_key(|(file, _)| !file.ends_with("/bcm.c"));
    for (name, bytes) in unpack(SOURCE)? {
        let path = dir.join(name);
        let folder = path.parent().unwrap_or(dir);
        std::fs::create_dir_all(folder)
            .and_then(|()| std::fs::write(&path, bytes))
            .map_err(|e| format!("cannot write `{}`: {e}", path.display()))?;
    }

    let next = AtomicUsize::new(0);
    let failed = AtomicBool::new(false);
    let error = Mutex::new(String::new());
    let fail = |message: String| {
        if !failed.swap(true, Ordering::Relaxed) {
            *error.lock().unwrap() = message;
        }
    };
    let work = || {
        while !failed.load(Ordering::Relaxed) {
            let number = next.fetch_add(1, Ordering::Relaxed);
            let Some((file, own)) = todo.get(number) else {
                return;
            };
            let mut clang = Command::new("clang");
            clang.current_dir(dir).args(flags(platform, file)).args(own);
            clang
                .args(extra)
                .args(["-c", file, "-o", &format!("{number}.o")]);
            if let Err(e) = run(&mut clang) {
                fail(format!("cannot compile AWS-LC, `{file}`: {e}"));
            }
        }
    };
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    std::thread::scope(|s| {
        for _ in 0..threads.min(todo.len()) {
            s.spawn(work);
        }
    });
    let error = error.into_inner().unwrap();
    if !error.is_empty() {
        return Err(error);
    }

    let made = dir.join("lib.a");
    let mut ar = Command::new("ar");
    ar.current_dir(dir).args(["rcs", "lib.a"]);
    ar.args((0..todo.len()).map(|number| format!("{number}.o")));
    run(&mut ar).map_err(|e| format!("cannot pack AWS-LC: {e}"))?;
    std::fs::rename(&made, out)
        .or_else(|_| std::fs::copy(&made, out).map(|_| ()))
        .map_err(|e| format!("cannot write `{}`: {e}", out.display()))
}

fn run(command: &mut Command) -> Result<(), String> {
    let name = command.get_program().to_string_lossy().into_owned();
    let out = command
        .output()
        .map_err(|e| format!("cannot start `{name}`: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    Err(format!(
        "`{name}` failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    ))
}

// ---- Unpacking ----

/// The files in a `.tar.gz`, with their names. It only knows what `scripts/runtime/awslc.py`
/// writes: normal files with short names.
pub fn unpack(packed: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    let tar = gunzip(packed).ok_or("the source of AWS-LC is damaged")?;
    let mut files = Vec::new();
    let mut at = 0;
    while let Some(head) = tar.get(at..at + 512) {
        if head[0] == 0 {
            return Ok(files);
        }
        let text = |from: usize, len: usize| {
            let part = &head[from..from + len];
            let end = part.iter().position(|&b| b == 0).unwrap_or(len);
            String::from_utf8_lossy(&part[..end]).into_owned()
        };
        let (name, folder) = (text(0, 100), text(345, 155));
        let name = if folder.is_empty() {
            name
        } else {
            format!("{folder}/{name}")
        };
        let len = usize::from_str_radix(text(124, 12).trim(), 8).unwrap_or(usize::MAX);
        at += 512;
        let bytes = at.checked_add(len).and_then(|end| tar.get(at..end));
        let safe = !name.starts_with('/') && name.split('/').all(|part| part != "..");
        match bytes {
            Some(bytes) if head[156] == b'0' && safe => files.push((name, bytes.to_vec())),
            _ => break,
        }
        at += len.next_multiple_of(512);
    }
    Err("the source of AWS-LC is damaged".to_string())
}

/// `None` if it is damaged. There is no flag in the head, because Python writes none.
pub(super) fn gunzip(packed: &[u8]) -> Option<Vec<u8>> {
    let body = packed.strip_prefix(&[0x1f, 0x8b, 8, 0])?.get(6..)?;
    let (body, end) = body.split_at_checked(body.len().checked_sub(8)?)?;
    let len = u32::from_le_bytes(end[4..].try_into().ok()?) as usize;
    let out = inflate(body, len)?;
    (out.len() == len && crc32(&out) == u32::from_le_bytes(end[..4].try_into().ok()?))
        .then_some(out)
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for (i, entry) in table.iter_mut().enumerate() {
        *entry = (0..8).fold(i as u32, |c, _| {
            (c >> 1) ^ (0xedb8_8320 & (c & 1).wrapping_neg())
        });
    }
    !bytes.iter().fold(!0, |c, &b| {
        (c >> 8) ^ table[((c ^ u32::from(b)) & 0xff) as usize]
    })
}

/// The bits of the packed data, the lowest one of each byte first.
struct Bits<'a> {
    from: std::slice::Iter<'a, u8>,
    kept: u32,
    count: u32,
}

impl Bits<'_> {
    /// At most 16.
    fn take(&mut self, count: u32) -> Option<usize> {
        while self.count < count {
            self.kept |= u32::from(*self.from.next()?) << self.count;
            self.count += 8;
        }
        let value = self.kept & ((1 << count) - 1);
        self.kept >>= count;
        self.count -= count;
        Some(value as usize)
    }
}

/// A Huffman code: how many symbols there are of each length, and the symbols in order.
struct Code {
    counts: [usize; 16],
    symbols: Vec<usize>,
}

impl Code {
    fn new(lengths: &[usize]) -> Code {
        let mut counts = [0; 16];
        for &len in lengths {
            counts[len] += 1;
        }
        counts[0] = 0;
        let mut symbols: Vec<usize> = (0..lengths.len()).filter(|&s| lengths[s] != 0).collect();
        symbols.sort_by_key(|&s| lengths[s]);
        Code { counts, symbols }
    }

    /// Codes of the same length follow each other, so one number for each length is enough.
    fn read(&self, bits: &mut Bits) -> Option<usize> {
        let (mut code, mut first, mut index) = (0, 0, 0);
        for count in &self.counts[1..] {
            code |= bits.take(1)?;
            if code < first + count {
                return self.symbols.get(index + (code - first)).copied();
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        None
    }
}

/// RFC 1951. `len` is how long the result should be.
fn inflate(packed: &[u8], len: usize) -> Option<Vec<u8>> {
    const LENGTHS: [usize; 29] = [
        3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115,
        131, 163, 195, 227, 258,
    ];
    const DISTANCES: [usize; 30] = [
        1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
        2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
    ];
    const ORDER: [usize; 19] = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];
    let mut out = Vec::with_capacity(len);
    let mut bits = Bits {
        from: packed.iter(),
        kept: 0,
        count: 0,
    };
    loop {
        let last = bits.take(1)? == 1;
        let (symbols, distances) = match bits.take(2)? {
            0 => {
                // Not packed. It starts at a whole byte.
                bits.take(bits.count % 8)?;
                let count = bits.take(16)?;
                if bits.take(16)? != count ^ 0xffff {
                    return None;
                }
                for _ in 0..count {
                    out.push(bits.take(8)? as u8);
                }
                if last {
                    return Some(out);
                }
                continue;
            }
            1 => {
                let mut lengths = [8; 288];
                lengths[144..256].fill(9);
                lengths[256..280].fill(7);
                (Code::new(&lengths), Code::new(&[5; 30]))
            }
            2 => {
                let (symbols, distances) = (bits.take(5)? + 257, bits.take(5)? + 1);
                let mut own = [0; 19];
                for &place in &ORDER[..bits.take(4)? + 4] {
                    own[place] = bits.take(3)?;
                }
                let own = Code::new(&own);
                let mut lengths = Vec::new();
                while lengths.len() < symbols + distances {
                    let (value, times) = match own.read(&mut bits)? {
                        16 => (*lengths.last()?, 3 + bits.take(2)?),
                        17 => (0, 3 + bits.take(3)?),
                        18 => (0, 11 + bits.take(7)?),
                        value => (value, 1),
                    };
                    lengths.extend(std::iter::repeat_n(value, times));
                }
                let (symbols, rest) = lengths.split_at(symbols);
                (Code::new(symbols), Code::new(rest.get(..distances)?))
            }
            _ => return None,
        };
        loop {
            match symbols.read(&mut bits)? {
                byte @ 0..256 => out.push(byte as u8),
                256 => break,
                symbol => {
                    let i = symbol - 257;
                    let extra = if (8..28).contains(&i) {
                        i as u32 / 4 - 1
                    } else {
                        0
                    };
                    let count = LENGTHS.get(i)? + bits.take(extra)?;
                    let i = distances.read(&mut bits)?;
                    let extra = (i as u32 / 2).saturating_sub(1);
                    let from = out
                        .len()
                        .checked_sub(DISTANCES.get(i)? + bits.take(extra)?)?;
                    for k in from..from + count {
                        out.push(out[k]);
                    }
                }
            }
        }
        if last {
            return Some(out);
        }
    }
}
