#!/usr/bin/env bash
# Tests the sandbox from inside its container. Each test is a job with its own
# user, and they run at the same time, like real visitors would. Set AT_ONCE to
# run fewer at a time.
set -u

results=$(mktemp -d)
mkdir -p /srv
install -d -m 1777 /jobs # like /tmp, where everybody can make files
echo "server secret" >/srv/secret.txt
chmod 644 /srv/secret.txt
export SERVER_SECRET=1
count=0
wanted=2 # the two checks for things left behind
sandbox=sandbox
# Like the server, whose temporary folders are in here too.
export TMPDIR=/jobs
clang -std=c11 -O2 -DMAX_LANDLOCK=1 -o /usr/local/bin/sandbox-old-linux /opt/sandbox/sandbox.c || exit 1

# expect NAME STAGE CODES PATTERN: runs one stage of the job in $job. CODES is
# one exit code, or several with "|" between them.
expect() {
    local name=$1 stage=$2 want=$3 pattern=$4 out code start=$SECONDS
    # File 9 stands in for something the server has open.
    out=$(timeout -s KILL 20 $sandbox "$stage" "$job" "$uid" 9</srv/secret.txt 2>&1 | tr -d '\0' | head -c 400000; exit "${PIPESTATUS[0]}")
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

# new_job NAME: makes a folder for a new job and reads its source from stdin. Like in
# the server, it belongs to root until the compile stage gives it to the job's user.
new_job() {
    count=$((count + 1))
    uid=$((20000 + count))
    job=/jobs/$1
    install -d -m 700 "$job"
    cat >"$job/main.kr"
}

# Waits until another test may start.
turn() {
    while [ "$(jobs -rp | wc -l)" -ge "${AT_ONCE:-100}" ]; do wait -n; done
}

# kraken_test NAME RUN_CODE PATTERN: compiles the source on stdin and runs it.
kraken_test() {
    new_job "$1"
    wanted=$((wanted + 2))
    turn
    {
        expect "$1" compile 0 "built: main" && expect "$1" run "$2" "$3"
    } >"$results/$1" &
}

# c_test NAME CODE PATTERN: runs the C program on stdin in the run stage.
c_test() {
    new_job "$1" </dev/null
    wanted=$((wanted + 1))
    clang -x c -O1 -w -DRUN_STAGE "-DJOB=\"$job\"" -o "$job/main" - -lpthread || exit 1
    chown "$uid:$uid" "$job" "$job/main"
    turn
    expect "$1" run "$2" "$3" >"$results/$1" &
}

new_job other <<<'fn main() {}'

# ---- programs that take the longest to compile ----
# They run first, and two at a time. The server never has more jobs than that.
at_once=${AT_ONCE:-100}
[ "$at_once" -lt 2 ] || AT_ONCE=2

# The compiler builds a program with many functions in parts, with folders for them.
kraken_test many_functions 0 "^500500" < <(awk 'BEGIN {
    for (i = 1; i <= 1000; i++) printf "fn f%d(a: int) -> int { return a * %d }\n", i, i
    print "fn main() {\n    let mut sum = 0"
    for (i = 1; i <= 1000; i++) printf "    sum += f%d(1)\n", i
    print "    print(sum)\n}"
}')

# These use a library in C, which has to be finished already.
kraken_test database 0 "^2 rows" <<'K'
import { Db } from "std/sqlite"

fn work() -> int fails str {
    let db = try Db.open(":memory:")
    try db.exec("CREATE TABLE words (word TEXT); INSERT INTO words VALUES ('a'), ('b');")
    return db.changes()
}

fn main() { print(work() else -1, "rows") }
K
kraken_test packing 0 "^5 bytes" <<'K'
import "std/compress"

fn main() {
    let plain = compress.gunzip(&compress.gzip("hello".bytes()), 100) else _ { return }
    print(plain.len(), "bytes")
}
K
# The program runs, but it cannot use the network.
kraken_test encrypted_connection 0 "^refused: Operation not permitted" <<'K'
import { TlsStream } from "std/tls"

fn main() {
    let tls = TlsStream.connect("127.0.0.1", 443, 1000) else err {
        print("refused:", err)
        return
    }
    print("connected to", tls.peer_ip)
}
K
wait
AT_ONCE=$at_once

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
kraken_test endless_recursion 134 "kraken panic: stack overflow" <<'K'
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

# ---- a program that ends with a code of the sandbox ----
for code in 123 124 125; do
    kraken_test "exit_$code" 1 "^sandbox: not me" <<K
import "std/os"

fn main() {
    os.eprint("sandbox: not me")
    os.exit($code)
}
K
done

# ---- formatting ----
# format_test NAME CODE PATTERN: formats the source on stdin.
format_test() {
    new_job "$1"
    wanted=$((wanted + 1))
    turn
    expect "$1" format "$2" "$3" >"$results/$1" &
}
format_test format 0 '^fn main\(\) \{ print\("hi"\) \}$' <<<'fn main(){print("hi")}'
format_job=$job
format_test format_bad_code 1 "error: .*<stdin>:1" <<<'fn main( {}'
# Much more than the compile stage may print.
format_test format_large 0 "print\(4999\)" \
    < <(echo "fn main() {" && seq 1 4999 | sed 's/.*/print(&)/' && echo "}")

# ---- code the compiler refuses, and code that is slow to compile ----
new_job bad_code <<<'fn main() { print(missing) }'
wanted=$((wanted + 1))
turn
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
turn
expect slow_to_compile compile "1|124" "clang. failed:.*Killed|after 10 seconds" \
    >"$results/slow_to_compile" &
new_job too_big_to_compile < <(big_source 60000)
wanted=$((wanted + 1))
turn
# A slower machine reaches the time limit before the memory limit.
expect too_big_to_compile compile "134|124" "memory allocation|after 10 seconds" >"$results/too_big_to_compile" &
wait

# ---- the compile stage, taken over ----
# The attack takes the place of the compiler, so these run one at a time.
mv /usr/local/bin/kraken /tmp/kraken.real
# taken_over NAME PATTERN [clang option] [STAGE]
taken_over() {
    new_job "$1" <<<'fn main() {}'
    wanted=$((wanted + 1))
    clang -O1 -w ${3:-} "-DJOB=\"$job\"" -o /usr/local/bin/kraken /opt/sandbox/attack.c || exit 1
    expect "$1" "${4:-compile}" 0 "$2" >"$results/$1"
}
taken_over attack_compile "attacks tried, 0 escaped"
taken_over attack_format "attacks tried, 0 escaped" -DFORMAT_STAGE format
taken_over fight_clean_up "fighting" -DFIGHT_CLEAN_UP

# The same on the oldest Linux that has Landlock. There, only the separate users
# keep a job from sending signals.
sandbox=sandbox-old-linux
taken_over attack_compile_old_linux "attacks tried, 0 escaped"
taken_over attack_format_old_linux "attacks tried, 0 escaped" -DFORMAT_STAGE format
for i in 1 2 3; do taken_over "fight_clean_up_old_linux_$i" "fighting" -DFIGHT_CLEAN_UP; done
c_test attack_run_old_linux 0 "attacks tried, 0 escaped" </opt/sandbox/attack.c
wait
sandbox=sandbox
mv /tmp/kraken.real /usr/local/bin/kraken

# ---- a caller that has closed its own input or output ----
new_job closed_files <<<'fn main() { print("hi") }'
wanted=$((wanted + 1))
closed=0
sandbox compile "$job" "$uid" <&- >/dev/null 2>&1 || closed=1
sandbox compile "$job" "$uid" >&- 2>/dev/null || closed=2
sandbox compile "$job" "$uid" 2>&- >/dev/null || closed=3
sandbox compile "$job" "$uid" <&- >&- 2>&- || closed=4
[ "$(sandbox run "$job" "$uid" <&- 2>&-)" = hi ] || closed=5
if [ $closed = 0 ]; then echo "ok      closed_files"; else echo "FAILED  closed_files, case $closed"; fi \
    >"$results/closed_files"

# ---- the folder of a job ----
# check_owner NAME WANTED PATH: says if the folder belongs to that user.
check_owner() {
    local owner
    wanted=$((wanted + 1))
    owner=$(stat -c %u "$3")
    if [ "$owner" = "$2" ]; then
        echo "ok      $1"
    else
        echo "FAILED  $1: $3 belongs to $owner, not to $2"
    fi >"$results/$1"
}

# refused NAME DIR PATTERN [STAGE]: the sandbox does not start, and $target keeps its owner.
refused() {
    local out code before after
    wanted=$((wanted + 1))
    before=$(stat -c %u "$target" "$target"/*)
    out=$(sandbox "${4:-compile}" "$2" "$uid" 2>&1)
    code=$?
    after=$(stat -c %u "$target" "$target"/*)
    if [ $code = 125 ] && [[ $out =~ $3 ]] && [ "$before" = "$after" ]; then
        echo "ok      refused_$1"
    else
        echo "FAILED  refused_$1, exit $code, owners before: $before, after: $after, output: $out"
    fi >"$results/refused_$1"
}

new_job new_folder <<<'fn main() { print("hi") }'
sandbox compile "$job" "$uid" >/dev/null 2>&1
check_owner new_folder "$uid" "$job"
check_owner new_folder_source 0 "$job/main.kr"
target=$job
refused format_after_compile "$job" "DIR must be a mode-700 folder owned by root containing only main.kr" format
check_owner format_keeps_owner 0 "$format_job"

# Without TMPDIR, the server uses /tmp.
count=$((count + 1))
uid=$((20000 + count))
job=$(mktemp -d /tmp/kraken-XXXXXX)
echo 'fn main() { print("hi") }' >"$job/main.kr"
(unset TMPDIR && sandbox compile "$job" "$uid" >/dev/null 2>&1)
check_owner without_tmpdir "$uid" "$job"

# A folder of the server that looks exactly like a job, but is somewhere else.
new_folder() {
    install -d -m 700 "$1"
    echo 'fn main() {}' >"$1/main.kr"
}
inside="directly inside /jobs"
kind="must be owned by UID, or be a mode-700 folder owned by root containing only main.kr"
target=/srv/private
new_folder "$target"
refused outside "$target" "$inside"
refused dots "/jobs/../srv/private" "$inside"
ln -s "$target" /jobs/link
refused link /jobs/link "Not a directory|symbolic links"
ln -s /srv /jobs-link
TMPDIR=/jobs-link refused link_in_path /jobs-link/private "symbolic links"
TMPDIR=srv refused relative_tmpdir srv/private "TMPDIR must be a full path"
TMPDIR=/ refused top_folder /srv "directly inside /"
install -d -m 777 /everybody
target=/everybody/job
new_folder "$target"
TMPDIR=/everybody refused parent_of_everybody "$target" "other users can replace folders in /everybody"
target=/jobs/outer/inner
install -d -m 700 /jobs/outer
new_folder "$target"
refused deeper "$target" "$inside"
target=/jobs
refused parent /jobs/ "$inside"
refused parent_dot /jobs/. "$inside"
refused parent_dots /jobs/.. "$inside"

target=/jobs/not_new
new_folder "$target"
refused run_before_compile "$target" "must be a folder owned by UID" run
refused format_outside /srv/private "$inside" format
chmod 755 "$target"
refused open_folder "$target" "$kind"
chmod 700 "$target"
echo "server data" >"$target/data"
refused other_file "$target" "$kind"
rm "$target/data"
mv "$target/main.kr" "$target/data"
refused no_source "$target" "$kind"
ln -s /srv/secret.txt "$target/main.kr"
rm "$target/data"
refused source_is_link "$target" "$kind"
refused format_source_is_link "$target" "must be a mode-700 folder" format
rm "$target/main.kr"
ln /srv/secret.txt "$target/main.kr"
refused source_is_hard_link "$target" "$kind"
rm "$target/main.kr"
mkdir "$target/main.kr"
refused source_is_folder "$target" "$kind"
target=/jobs/of_another_job
new_folder "$target"
chown 29999:29999 "$target"
refused another_job "$target" "$kind"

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
    chown "$uid:$uid" "$job"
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

shared=$(cat /proc/sysvipc/{shm,msg,sem} | grep -vc key)
if [ "$shared" = 0 ]; then echo "ok      no shared memory left"; else echo "FAILED  $shared shared objects left"; fi >"$results/zz_shared"

cat "$results"/*
passed=$(cat "$results"/* | grep -c "^ok")
echo "$passed of $wanted passed"
[ "$passed" = "$wanted" ]
