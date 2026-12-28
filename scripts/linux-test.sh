#!/usr/bin/env bash
# Runs every check on Linux in Docker: the tests, clippy, a short fuzz run, and
# a memory leak check. Needs Docker to be running.
#
#   scripts/linux-test.sh                 arm64 and amd64, one after the other
#   scripts/linux-test.sh arm64           one of them
#   scripts/linux-test.sh arm64 CMD...    run another command in the container
#
# The source is mounted read-only. Builds are kept in the Docker volumes
# kraken-target-arm64 and kraken-target-amd64.
set -eu
cd "$(dirname "$0")/.."

usage() {
    sed -n '2,/^set /s/^# \{0,1\}//p' "$0"
}

archs="arm64 amd64"
case ${1:-} in
    "") ;;
    arm64 | amd64)
        archs=$1
        shift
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

if ! docker info >/dev/null 2>&1; then
    echo "Docker is not running. Start it and try again." >&2
    exit 1
fi

own_arch=$(docker version --format '{{.Server.Arch}}')

for arch in $archs; do
    echo "== linux/$arch"
    emulated=
    [ "$arch" = "$own_arch" ] || emulated=1
    if [ $# -gt 0 ]; then
        cmd=("$@")
    elif [ "$arch" = "$own_arch" ]; then
        cmd=(scripts/check.sh --leaks)
    else
        # Python sometimes freezes here when it starts programs from threads, as
        # the fuzzers do. ThreadSanitizer cannot start at all, so with
        # KRAKEN_EMULATED the tests leave it out.
        echo "emulated: skipping the fuzz run and ThreadSanitizer"
        cmd=(scripts/check.sh --leaks --no-fuzz)
    fi
    docker build --quiet --platform "linux/$arch" -t "kraken-linux-test:$arch" \
        -f docker/linux-test.Dockerfile docker >/dev/null
    docker run --rm --init --platform "linux/$arch" \
        -e "KRAKEN_EMULATED=$emulated" -v "$PWD:/src:ro" -v "kraken-target-$arch:/target" \
        "kraken-linux-test:$arch" "${cmd[@]}"
done
