#!/usr/bin/env bash
# Builds the archives that scripts/install.sh downloads, and puts them in target/downloads:
#
#   kraken-<macos|linux>-<arm64|x64>.tar.gz
#   kraken-<macos|linux>-<arm64|x64>.tar.gz.sha256
#
# usage: scripts/build-downloads.sh [PLATFORM...]
#
# It runs on a Mac with an Apple processor, and needs once:
#
#   rustup target add x86_64-apple-darwin aarch64-unknown-linux-musl x86_64-unknown-linux-musl
set -eu
cd "$(dirname "$0")/.."

[ $# -gt 0 ] || set -- macos-arm64 macos-x64 linux-x64 linux-arm64
out=target/downloads
mkdir -p "$out"

# Programs for musl have everything in them, so they run on any Linux.
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld
# Messages of the compiler about itself would name the folders of this computer.
export RUSTFLAGS="--remap-path-prefix=$PWD=/kraken --remap-path-prefix=$HOME=/build"

for platform in "$@"; do
    case $platform in
        macos-arm64) target=aarch64-apple-darwin ;;
        macos-x64) target=x86_64-apple-darwin ;;
        linux-x64) target=x86_64-unknown-linux-musl ;;
        linux-arm64) target=aarch64-unknown-linux-musl ;;
        *)
            echo "error: unknown platform \`$platform\`" >&2
            exit 2
            ;;
    esac
    cargo build --release --locked --jobs "${JOBS:-3}" --target "$target"
    program=target/$target/release/kraken
    if grep -aqF "$HOME" "$program"; then
        echo "error: $program has a path of this computer in it" >&2
        exit 1
    fi
    archive=kraken-$platform.tar.gz
    # Without COPYFILE_DISABLE and --no-xattrs, tar on macOS can add what only macOS uses, and tar on Linux warns about it.
    COPYFILE_DISABLE=1 tar -czf "$out/$archive" --no-xattrs --uid 0 --gid 0 --uname "" --gname "" \
        -C "target/$target/release" kraken
    (cd "$out" && shasum -a 256 "$archive" >"$archive.sha256" && cat "$archive.sha256")
done
