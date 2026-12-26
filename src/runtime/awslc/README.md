# AWS-LC 5.19.0

`source.tar.gz` has the files of AWS-LC that Kraken needs, unchanged. `LICENSE` is AWS-LC's own.

- From <https://github.com/aws/aws-lc/archive/refs/tags/v5.19.0.tar.gz>
- SHA-256 of that file: `c11806b5b53c781916d31e1e966ba68ee76d5c3ec30e0b11fab25702736a2929`

`files.txt` lists what to compile on each platform. AWS-LC's own build files gave this list.
`../awslc.rs` has the settings and does the work: it unpacks the files and compiles them with all
processors. That takes about four times as much work as SQLite, so do it once and keep the
result. Only programs that use TLS need it.

It needs clang, `ar`, and the headers of the C++ library and of Linux. The finished programs do
not need the C++ library.

## Checking and updating

`scripts/runtime/awslc.py` makes all files in this folder except this one. It needs CMake.

    python3 scripts/runtime/awslc.py check

downloads the release and compares them with it. For a newer version:

1. Change `VERSION` and `SHA256` in the script, and run it with `update` in place of `check`.
2. Change this file.
3. Run `cargo test runtime` on macOS and `scripts/linux-test.sh`. A test compares the version
   and the checksum here with the ones in the script and in the source.
