//! SQLite itself, for programs that use a database. `KRAKEN_SQLITE_H` is the layer
//! on top that programs call.
//!
//! It takes about 15 seconds of processor time to compile, so do not put it into the
//! C code of a program. Compile it once to an object file with these settings, keep
//! that, and link it.

/// The file `sqlite3.c`, unchanged. See `sqlite/README.md`.
#[allow(dead_code)] // The compiler does not have the module yet.
pub static SOURCE: &[u8] = include_bytes!("sqlite/sqlite3.c");

/// What to give to clang for it, with `-c`.
#[allow(dead_code)] // The compiler does not have the module yet.
pub const FLAGS: &[&str] = &[
    "-std=c11",
    "-fwrapv",
    // So a search ranks its results with the same numbers on every processor. See `c_flags`.
    "-ffp-contract=off",
    "-O2",
    // Several tasks can share a connection.
    "-DSQLITE_THREADSAFE=1",
    // Search in text.
    "-DSQLITE_ENABLE_FTS5",
    // "name" is always the name of something, so a typo is an error and not a text.
    "-DSQLITE_DQS=0",
    "-DSQLITE_DEFAULT_FOREIGN_KEYS=1",
    // A database file cannot call functions that do more than calculate.
    "-DSQLITE_TRUSTED_SCHEMA=0",
    "-DSQLITE_OMIT_LOAD_EXTENSION",
    // Old parts that nothing here uses, and counting memory, which costs a lock.
    "-DSQLITE_OMIT_DEPRECATED",
    "-DSQLITE_OMIT_SHARED_CACHE",
    "-DSQLITE_DEFAULT_MEMSTATUS=0",
    "-DSQLITE_LIKE_DOESNT_MATCH_BLOBS",
    // Without this, waiting for a lock goes in steps of a whole second.
    "-DHAVE_USLEEP=1",
];
