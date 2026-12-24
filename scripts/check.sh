#!/usr/bin/env bash
# Runs every check before a commit: all tests, clippy and a short fuzz run.
# The parts run at the same time.
#
#   scripts/check.sh            the tests, clippy and fuzz run
#   scripts/check.sh --no-fuzz  without the fuzz run
#   scripts/check.sh --leaks    also look for memory leaks (Linux only)
set -u
cd "$(dirname "$0")/.."

fuzz=1
leaks=0
for arg in "$@"; do
    case $arg in
        --no-fuzz) fuzz=0 ;;
        --leaks) leaks=1 ;;
        *)
            echo "unknown option: $arg" >&2
            exit 2
            ;;
    esac
done
kraken="${CARGO_TARGET_DIR:-target}/release/kraken"

# The last line names the program, such as "Executable unittests ... (path)".
tests=$(cargo test --no-run 2>&1 | sed -n 's/.*Executable.*(\(.*\))$/\1/p' | head -1)
if [ -z "$tests" ]; then
    cargo test --no-run
    exit 1
fi

logs=$(mktemp -d)
trap 'rm -rf "$logs"' EXIT
names=()
pids=()

# Both need the release build. Cargo makes the second one wait for the first.
run_fuzz() {
    cargo build --release --quiet && python3 tests/fuzz/run_all.py --quick --kraken "$kraken"
}
run_leaks() {
    cargo build --release --quiet && python3 scripts/leak_check.py "$kraken"
}

start() {
    local name=$1
    shift
    "$@" >"$logs/$name" 2>&1 &
    names+=("$name")
    pids+=($!)
}

start tests-native "$tests" codegen_c::
start tests-other "$tests" --skip codegen_c::
start clippy cargo clippy --all-targets -- -D warnings
[ "$fuzz" = 1 ] && start fuzz run_fuzz
[ "$leaks" = 1 ] && start leaks run_leaks

failed=0
for i in "${!pids[@]}"; do
    name=${names[$i]}
    if wait "${pids[$i]}"; then
        echo "ok      $name: $(grep -E 'test result|All .* passed|Finished|no leaks' "$logs/$name" | tail -1)"
    else
        failed=1
        echo "FAILED  $name"
        cat "$logs/$name"
    fi
done
exit "$failed"
