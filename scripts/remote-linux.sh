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

# Keeps a record of every run, with a page to look through them: ~/Library/Logs/kraken-runs/index.html
if [ -z "${KRAKEN_REMOTE_RUN:-}" ] && command -v python3 >/dev/null; then
    shown=$*
    [ "$1 ${2:-}" = "bash -c" ] && shown=${3:-}
    exec python3 scripts/remote_runs.py "$arch" "$shown" -- "scripts/$(basename "$0")" "$arch" "$@"
fi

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

# Cargo goes by the time of a file, and each sync can give the files the times they have here. The machine has already
# built main by then, so an older file would count as built, and main would be tested instead. So target/kept has a copy
# of the files, where a file only gets a new time when its content changes. It begins with main, and before each command
# the files get their times from there. Only run one command at a time on a machine.
renew='kept=target/kept && { [ -d $kept ] || { rm -rf $kept.new && mkdir -p $kept.new &&
git archive HEAD | tar -x -C $kept.new && mv $kept.new $kept; }; } &&
rsync -rlpc --delete --exclude=/target --exclude=/.git ./ $kept/ && rsync -rlptc $kept/ ./'
renew="mkdir -p target && flock target/kept.lock bash -c $(printf '%q' "$renew")"

# If main moves on GitHub after a machine has started, the tool can leave out files that the machine only has in an old
# version, without a word. So the machine gets a list of all files here, and nothing runs if one of them is different or
# missing there, or if it still has one that is gone here. Files that a command made there don't matter.
check='sent=target/sent; mkdir -p target; export LC_ALL=C
printf %s "$1" | base64 -d | gzip -d > $sent.new || exit 3
cut -c19- $sent.new | sort > $sent.names
tr "\n" "\0" < $sent.names | xargs -0 shasum -a 256 2>/dev/null | cut -c1-16,65- | sort -u > $sent.there
{ comm -23 $sent.new $sent.there | cut -c19-
{ git -c core.quotepath=off ls-files; cut -c19- $sent 2>/dev/null; } | sort -u | comm -23 - $sent.names |
while IFS= read -r name; do [ ! -e "$name" ] || printf "%s (gone here)\n" "$name"; done; } > $sent.wrong
[ -s $sent.wrong ] || { mv $sent.new $sent; exit 0; }
{ echo "remote-linux.sh: nothing ran, because the machine does not have the same files as this folder. Different: $(wc -l < $sent.wrong | tr -d " ")"
head -5 $sent.wrong | sed "s/^/  /"
echo "Either they changed here just now, or a command changed them there, or main moved after the machine started."
echo "Run scripts/remote-linux.sh stop and try again."; } >&2; exit 3'
# Starting takes a while, and the files should be read when they are sent.
blacksmith testbox status --id "$(cat "$file")" --wait --wait-timeout 15m >/dev/null 2>&1 || true
here=$(git ls-files -co --exclude-standard -z | xargs -0 shasum -a 256 2>/dev/null | cut -c1-16,65- | LC_ALL=C sort -u |
    gzip -9 | base64 | tr -d '\n')
exec blacksmith testbox run --id "$(cat "$file")" \
    "bash -c $(printf '%q' "$check") check $here && $renew && $(printf '%q ' "$@")"
