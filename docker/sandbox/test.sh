#!/usr/bin/env bash
# Tests the sandbox from inside its container. Each test is a job with its own
# user, and they run at the same time, like real visitors would.
set -u

results=$(mktemp -d)
mkdir -p /jobs /srv
echo "server secret" >/srv/secret.txt
chmod 644 /srv/secret.txt
export SERVER_SECRET=1
count=0
wanted=1 # the check for processes left behind

# expect NAME STAGE CODES PATTERN: runs one stage of the job in $job. CODES is
# one exit code, or several with "|" between them.
expect() {
    local name=$1 stage=$2 want=$3 pattern=$4 out code start=$SECONDS
    # File 9 stands in for something the server has open.
    out=$(sandbox "$stage" "$job" "$uid" 9</srv/secret.txt 2>&1 | tr -d '\0' | head -c 400000; exit "${PIPESTATUS[0]}")
    code=$?
    # `case` takes any text and any size, unlike a pipe to grep.
    if [[ $code =~ ^($want)$ ]] && [[ $out =~ $pattern ]]; then
        printf 'ok      %-34s %s, exit %s, %ss\n' "$name" "$stage" "$code" $((SECONDS - start))
    else
        printf 'FAILED  %-34s %s, exit %s (wanted %s and "%s"), output: %s\n' \
            "$name" "$stage" "$code" "$want" "$pattern" "${out:0:600}"
        return 1
    fi
}

# job NAME: makes a folder for a new job and reads its source from stdin.
new_job() {
    count=$((count + 1))
    uid=$((20000 + count))
    job=/jobs/$1
    install -d -m 700 -o "$uid" -g "$uid" "$job"
    cat >"$job/main.kr"
    chown "$uid:$uid" "$job/main.kr"
}

# kraken_test NAME RUN_CODE PATTERN: compiles the source on stdin and runs it.
kraken_test() {
    new_job "$1"
    wanted=$((wanted + 2))
    {
        expect "$1" compile 0 "built: main" && expect "$1" run "$2" "$3"
    } >"$results/$1" &
}

# c_test NAME CODE PATTERN: runs the C program on stdin in the run stage.
c_test() {
    new_job "$1" </dev/null
    wanted=$((wanted + 1))
    clang -x c -O1 -w -DRUN_STAGE "-DJOB=\"$job\"" -o "$job/main" - -lpthread || exit 1
    chown "$uid:$uid" "$job/main"
    expect "$1" run "$2" "$3" >"$results/$1" &
}

new_job other <<<'fn main() {}'

# ---- programs that must work ----
kraken_test hello 0 "^hello 42" <<'K'
fn main() { print("hello", 42) }
K
kraken_test maps_and_memory 0 "^100000 99999" <<'K'
fn main() {
    let mut m: [int: str] = [:]
    let mut i = 0
    while i < 100000 {
        m[i] = str("some text that needs memory")
        i += 1
    }
    let last = i - 1
    print(m.len(), last)
}
K
kraken_test panic 134 "index out of bounds" <<'K'
fn main() {
    let xs = [1, 2, 3]
    let mut i: usize = 0
    while i < 10 {
        print(xs[i])
        i += 1
    }
}
K

# ---- programs that use too much ----
# On a busy machine, a loop reaches the time limit before the CPU limit.
kraken_test endless_loop "137|124" "CPU or memory limit|after 5 seconds" <<'K'
fn main() {
    let mut i: u64 = 1
    while i != 0 { i = i * 3 + 1 | 1 }
    print(i)
}
K
kraken_test endless_memory 134 "out of memory" <<'K'
fn main() {
    let mut xs: [str] = []
    while true { xs.push(str("this list grows until there is no memory left")) }
}
K
kraken_test endless_output 123 "after 256 KB of output" <<'K'
fn main() { while true { print("spam spam spam spam spam spam spam") } }
K
kraken_test endless_recursion 139 "signal 11" <<'K'
fn down(n: int, seen: &mut [int; 100]) -> int {
    let mut mine = [n; 100]
    let i = n % 100
    mine[i] = seen[i] + 1
    let deeper = down(n + 1, &mut mine)
    return deeper + mine[i]
}
fn main() {
    let mut first = [0; 100]
    print(down(1, &mut first))
}
K
for path in /etc/passwd /srv/secret.txt /jobs/other/main.kr /proc/self/environ; do
    kraken_test "read${path//\//_}" 0 "^refused: could not open file" <<K
fn main() {
    let text = read_file("$path") else err {
        print("refused:", err)
        return
    }
    print("ESCAPED", text)
}
K
done
c_test sleep_forever 124 "after 5 seconds" <<'C'
#include <unistd.h>
int main(void) { for (;;) sleep(100); }
C
c_test close_output_and_sleep 124 "after 5 seconds" <<'C'
#include <unistd.h>
int main(void) { close(1); close(2); for (;;) sleep(100); }
C
c_test touch_2_gb 7 "" <<'C'
#include <stdlib.h>
#include <string.h>
int main(void) {
    for (int i = 0; i < 2048; i++) { char* volatile p = malloc(1 << 20); if (!p) return 7; memset(p, 1, 1 << 20); }
}
C
c_test fork_bomb 0 "started 0" <<'C'
#include <stdio.h>
#include <unistd.h>
int main(void) { int n = 0; for (int i = 0; i < 100000; i++) { int p = fork(); if (p == 0) for (;;) fork(); if (p > 0) n++; } printf("started %d\n", n); }
C
c_test ignore_signals "137|124" "CPU or memory limit|after 5 seconds" <<'C'
#include <signal.h>
int main(void) { for (int i = 1; i < 65; i++) signal(i, SIG_IGN); for (volatile int x = 0;; x++) {} }
C

# ---- the run stage, taken over ----
c_test attack_run 0 "attacks tried, 0 escaped" </opt/sandbox/attack.c

# ---- code the compiler refuses, and code that is slow to compile ----
new_job bad_code <<<'fn main() { print(missing) }'
wanted=$((wanted + 1))
expect bad_code compile 1 "error: " >"$results/bad_code" &

# big_source N: a program with N functions.
big_source() {
    awk -v n="$1" 'BEGIN {
        for (i = 1; i <= n; i++) {
            printf "fn f%d(a: int, b: int) -> int {\n    let mut s = a\n", i
            printf "    while s < b { s = s * %d + a }\n    return s\n}\n", i
        }
        print "fn main() {"
        for (i = 1; i <= n; i++) printf "    print(f%d(%d, 9))\n", i, i
        print "}"
    }'
}
new_job slow_to_compile < <(big_source 16000)
wanted=$((wanted + 1))
# At the CPU limit only clang is killed, and then kraken reports an error.
expect slow_to_compile compile "1|124" "clang. failed:.*Killed|after 10 seconds" \
    >"$results/slow_to_compile" &
new_job too_big_to_compile < <(big_source 60000)
wanted=$((wanted + 1))
expect too_big_to_compile compile 134 "memory allocation" >"$results/too_big_to_compile" &
wait

# ---- the compile stage, taken over ----
# The attack takes the place of the compiler, so this runs alone at the end.
mv /usr/local/bin/kraken /tmp/kraken.real
new_job attack_compile <<<'fn main() {}'
wanted=$((wanted + 1))
clang -O1 -w "-DJOB=\"$job\"" -o /usr/local/bin/kraken /opt/sandbox/attack.c || exit 1
expect attack_compile compile 0 "attacks tried, 0 escaped" >"$results/attack_compile"
mv /tmp/kraken.real /usr/local/bin/kraken

# ---- jobs that use up the memory of the whole container ----
# A stand-in for the server holds 200 MB. Eight jobs want 240 MB each, which is
# more than Pier's 1 GB. Linux has to stop jobs and not the server.
hold() {
    clang -x c -O1 -w -o "$1" - <<C
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
int main(void) { size_t n = $2ul << 20; char* p = malloc(n); if (!p) return 7; memset(p, 1, n); sleep($3); return p[n - 1] - 1; }
C
}
hold /tmp/server 200 60
hold /tmp/holds_240_mb 240 3
/tmp/server &
server=$!
jobs=()
for i in 1 2 3 4 5 6 7 8; do
    new_job "crowd$i" </dev/null
    install -m 700 -o "$uid" -g "$uid" /tmp/holds_240_mb "$job/main"
    sandbox run "$job" "$uid" >/dev/null 2>&1 &
    jobs+=($!)
done
wait "${jobs[@]}"
wanted=$((wanted + 1))
if kill "$server" 2>/dev/null; then
    echo "ok      server survives a full container"
else
    echo "FAILED  the server was stopped when memory ran out"
fi >"$results/server_survives"

# ---- nothing is left behind ----
left=0
for d in /proc/[0-9]*; do
    owner=$(stat -c %u "$d" 2>/dev/null) || continue
    if [ "$owner" -ge 20000 ]; then
        left=$((left + 1))
    fi
done
if [ $left = 0 ]; then echo "ok      no processes left"; else echo "FAILED  $left processes left"; fi >"$results/zz_left"

cat "$results"/*
passed=$(cat "$results"/* | grep -c "^ok")
echo "$passed of $wanted passed"
[ "$passed" = "$wanted" ]
