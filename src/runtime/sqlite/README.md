# SQLite 3.55.0

`sqlite3.c` is SQLite's own source in one file, unchanged. It is in the public domain.

- From <https://sqlite.org/2026/sqlite-amalgamation-3550000.zip>
- SHA3-256 of the zip: `d1ae05ff834bde94ce8d795034d3727ea12fae09711b96703539ba580b824214`
- SHA3-256 of `sqlite3.c`: `0ec0baba5c3f7d2a1b50193495f90d4336bf218d7d10ee29af0c7dedf16d3156`

`../sqlite.rs` has the settings to compile it with. `../sqlite.h` is what Kraken programs use.

Compiling it takes about 15 seconds of processor time, so do that once and keep the object
file. Only programs that use a database need it.

## A newer version

1. Download the new "amalgamation" zip from <https://sqlite.org/download.html> and compare its
   SHA3-256 with the one on that page.
2. Replace `sqlite3.c`, and change this file.
3. Run `cargo test runtime` on macOS and `scripts/linux-test.sh`. A test compares the functions
   that `sqlite.h` declares with the ones in the new file.
