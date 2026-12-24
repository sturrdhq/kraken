#!/usr/bin/env bash
# Runs every check before a commit: all tests, clippy and a short fuzz run.
# It builds once, then runs the parts at the same time.
#
#   scripts/check.sh            everything
#   scripts/check.sh --no-fuzz  tests and clippy only
set -u
cd "$(dirname "$0")/.."

fuzz=1
[ "${1:-}" = "--no-fuzz" ] && fuzz=0

if [ "$fuzz" = 1 ]; then
    cargo build --release --quiet || exit 1
fi
tests=$(cargo test --no-run 2>&1 | sed -n 's/.*(\(target[^)]*\)).*/\1/p' | head -1)
if [ -z "$tests" ]; then
    cargo test --no-run
    exit 1
fi

logs=$(mktemp -d)
trap 'rm -rf "$logs"' EXIT
names=()
pids=()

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
[ "$fuzz" = 1 ] && start fuzz python3 tests/fuzz/run_all.py --quick

failed=0
for i in "${!pids[@]}"; do
    name=${names[$i]}
    if wait "${pids[$i]}"; then
        echo "ok      $name: $(grep -E 'test result|All .* passed|Finished' "$logs/$name" | tail -1)"
    else
        failed=1
        echo "FAILED  $name"
        cat "$logs/$name"
    fi
done
exit "$failed"
