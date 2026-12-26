# libdeflate 1.27

`libdeflate.c` is libdeflate in one file. `LICENSE` is its own, the MIT license.

- From <https://github.com/ebiggers/libdeflate/archive/refs/tags/v1.27.tar.gz>
- SHA-256 of that file: `ba2050017be82bac2b18b0bb0e27f1991fc2365cbe5ad5582e05371c617ab1cb`

The text of the files is unchanged. Each one is where another one includes it, and after each part
its macros are removed. Only the files for RISC-V are left out.

`../libdeflate.rs` has the settings to compile it with. `../compress.h` is what Kraken programs use.
Only programs that pack or unpack something need it.

## Checking and updating

`scripts/runtime/libdeflate.py` makes `libdeflate.c` and `LICENSE`.

    python3 scripts/runtime/libdeflate.py check

downloads the release and compares them with it. For a newer version:

1. Change `VERSION` and `SHA256` in the script, and run it with `update` in place of `check`.
2. Change this file.
3. Run `cargo test runtime` on macOS and `scripts/linux-test.sh`. A test compares the version and
   the checksum here with the ones in the script and in the source.
