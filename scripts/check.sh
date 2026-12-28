#!/usr/bin/env bash
# Runs these checks before a commit: all tests of `cargo test`, clippy and a short fuzz run. The tests of the library
# (stdlib/run_tests.py) and of the docs (scripts/check-docs.py) are apart, see .github/workflows/ci.yml.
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

# The first program has the tests in src/. Each file in tests/ is one more, and Cargo runs those below.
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
# Without --no-fail-fast, Cargo leaves out the other files after a failure in one of them.
start tests-files cargo test --no-fail-fast --test '*'
start clippy cargo clippy --all-targets -- -D warnings
[ "$fuzz" = 1 ] && start fuzz run_fuzz
[ "$leaks" = 1 ] && start leaks run_leaks

# The last line that says how it went. After several test programs, it is the sum of all.
summary() {
    awk '/^test result/ { programs++; passed += $4; ignored += $8 }
        /All .* passed|Finished|no leaks/ { last = $0 }
        END {
            if (programs) printf "%d tests passed in %d programs, %d left out with #[ignore]", passed, programs, ignored
            else print last
        }' "$1"
}

failed=0
for i in "${!pids[@]}"; do
    name=${names[$i]}
    if wait "${pids[$i]}"; then
        echo "ok      $name: $(summary "$logs/$name")"
    else
        failed=1
        echo "FAILED  $name"
        cat "$logs/$name"
    fi
done
exit "$failed"
