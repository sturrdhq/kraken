//! libdeflate, the library that packs and unpacks for programs that use gzip.
//! `KRAKEN_COMPRESS_H` is the layer on top that programs call.
//!
//! It takes about 1 second of processor time to compile. So compile it once to an object file with
//! these settings, keep that, and link it.

/// All of libdeflate in one file. See `libdeflate/README.md`.
pub static SOURCE: &[u8] = include_bytes!("libdeflate/libdeflate.c");

/// What to give to clang for it, with `-c`. It decides itself what the processor can do.
pub const FLAGS: &[&str] = &["-std=gnu11", "-O2", "-w", "-DNDEBUG"];
