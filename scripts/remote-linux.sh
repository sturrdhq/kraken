#!/usr/bin/env bash
# Runs a command on a Linux machine at Blacksmith, with the files of this folder as they are now, also those that are
# not committed. Needs the Blacksmith tool, signed in: https://docs.blacksmith.sh/blacksmith-cli/overview
#
#   scripts/remote-linux.sh x64 cargo test --no-fail-fast    x86-64, 8 processors
#   scripts/remote-linux.sh arm64 scripts/check.sh           arm64, 8 processors
#   scripts/remote-linux.sh stop                             stops the machines of this folder
#
# The first command starts a machine, and the ones after it use the same. Every minute until it stops costs money, so
# stop it when you are done. It also stops by itself after 5 minutes without a command.
set -eu
cd "$(dirname "$0")/.."

ids="${XDG_CACHE_HOME:-$HOME/.cache}/kraken-remote/$(pwd | tr -c 'A-Za-z0-9\n' _)"
usage() {
    sed -n '2,/^set /s/^# \{0,1\}//p' "$0"
}

case ${1:-} in
    x64 | arm64) arch=$1 ;;
    stop)
        for file in "$ids"/*; do
            [ -f "$file" ] || continue
            blacksmith testbox stop --id "$(cat "$file")" || true
            rm "$file"
        done
        exit 0
        ;;
    -h | --help)
        usage
        exit 0
        ;;
    *)
        usage >&2
        exit 2
        ;;
esac
shift
[ $# -gt 0 ] || { usage >&2; exit 2; }

mkdir -p "$ids"
file="$ids/$arch"
if [ -f "$file" ]; then
    # A machine that has stopped by itself is of no more use.
    blacksmith testbox status --id "$(cat "$file")" 2>/dev/null | grep -qiE 'ready|hydrating|queued' || rm "$file"
fi
if [ ! -f "$file" ]; then
    started=$(blacksmith testbox warmup "testbox-$arch.yml" --idle-timeout 5)
    id=$(printf '%s\n' "$started" | grep -o 'tbx_[0-9a-z]*' | head -1)
    [ -n "$id" ] || { printf 'No machine: %s\n' "$started" >&2; exit 1; }
    printf '%s\n' "$id" > "$file"
fi

# Cargo goes by the time of a file, and the files arrive with the times they have here. The machine has already built main
# by then, so an older file would count as built, and main would be tested instead. So every file that has changed since
# the last command, or since main for the first one, gets a new time.
renew='mkdir -p target && sums=$(mktemp target/sums.XXXXXX) &&
{ git ls-files -co --exclude-standard -z | xargs -0 sha256sum 2>/dev/null | sort > "$sums"; } &&
if [ -f target/sums ]; then comm -13 target/sums "$sums" | cut -c67- | tr "\n" "\0"; else git ls-files -mo --exclude-standard -z; fi |
xargs -0 -r touch -c && mv "$sums" target/sums'
exec blacksmith testbox run --id "$(cat "$file")" "$renew && $(printf '%q ' "$@")"
