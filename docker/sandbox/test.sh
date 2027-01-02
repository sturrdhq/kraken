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
: >/srv/empty.db
# As the folder of the package index would be without the launcher: open to everybody. Then only the sandbox is left.
install -d -m 777 /srv/open
echo "packages" >/srv/open/data.db-wal
: >/srv/open/data.db
chmod 666 /srv/open/data.db /srv/open/data.db-wal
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
# The same with calls to web services: to the server itself, to where clouds keep their keys, and to the internet.
kraken_test web_calls 0 "^refused: .*Operation not permitted.*refused: .*Operation not permitted.*refused: .*example.com" <<'K'
import "std/http"

fn main() {
    for address in ["http://127.0.0.1:8080/", "http://169.254.169.254/latest/meta-data/", "https://example.com/"] {
        let page = http.get(address) else err {
            print("refused:", err)
            continue
        }
        print("ESCAPED", page.status)
    }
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
kraken_test tasks 0 "^499500" <<'K'
import "std/sync"
import Sender from "std/sync"

fn add(first: int, out: Sender[int]) {
    let mut sum = 0
    for i in first..first + 100 { sum += i }
    let _ = out.send(sum)
}

fn main() {
    let sums = sync.channel[int](4)
    for i in 0..10 { sync.spawn2(add, i * 100, sums.sender.share()) }
    let mut all = 0
    for _i in 0..10 { all += sums.receiver.recv() else 0 }
    print(all)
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
# Each job has a user of its own, so one with all its threads takes none from the others.
for i in 1 2 3; do
    c_test "all_threads_$i" 0 "^6[34] threads" <<'C'
#include <pthread.h>
#include <stdio.h>
#include <unistd.h>
void* wait_forever(void* arg) { for (;;) sleep(1000); }
int main(void) {
    int n = 1;
    pthread_t t;
    pthread_attr_t small;
    pthread_attr_init(&small);
    pthread_attr_setstacksize(&small, 64 << 10);
    while (n < 1000 && pthread_create(&t, &small, wait_forever, NULL) == 0) n++;
    sleep(3);
    printf("%d threads\n", n);
}
C
done
# The first thread ends, and the others go on. They have to be gone at the end too.
c_test first_thread_leaves "137|124" "CPU or memory limit|after 5 seconds" <<'C'
#include <pthread.h>
#include <sys/syscall.h>
#include <unistd.h>
void* spin(void* arg) { for (volatile int x = 0;; x++) {} }
int main(void) { pthread_t t; for (int i = 0; i < 8; i++) pthread_create(&t, 0, spin, 0); syscall(SYS_exit, 0); }
C
kraken_test waiting_tasks 0 "^30 waited" <<'K'
import "std/clock"
import "std/sync"
import Receiver from "std/sync"

fn wait(go: Receiver[bool]) { let _ = go.recv() }

fn main() {
    let gate = sync.channel[bool](1)
    for _i in 0..30 { sync.spawn1(wait, gate.receiver.share()) }
    clock.sleep_ms(200)
    gate.sender.close()
    if sync.wait_all(2000) { print("30 waited") }
}
K
# A task only needs a stack once it has started, so they get time for that before they may end.
kraken_test too_many_tasks 134 "kraken panic: no memory for the stack of another task" <<'K'
import "std/clock"
import "std/sync"
import Receiver from "std/sync"

fn wait(go: Receiver[bool]) { let _ = go.recv() }

fn main() {
    let gate = sync.channel[bool](1)
    for _i in 0..10000 { sync.spawn1(wait, gate.receiver.share()) }
    clock.sleep_ms(1000)
    gate.sender.close()
    print("all of them", sync.wait_all(4000))
}
K
c_test ignore_signals "137|124" "CPU or memory limit|after 5 seconds" <<'C'
#include <signal.h>
int main(void) { for (int i = 1; i < 65; i++) signal(i, SIG_IGN); for (volatile int x = 0;; x++) {} }
C

# ---- everything of the library that reaches out of a program ----
# Each has to be refused by Linux. "Connection refused" would only say that nobody was there. Looking up a name can
# end with a message of its own.
kraken_test connections 0 "^(asks for a name -> [^>]*)?[56] of 6 refused, 0 worked" <<'K'
import { TcpListener, TcpStream, UdpSocket, UnixListener, UnixStream } from "std/net"

fn connects() fails str { let _ = try TcpStream.connect("127.0.0.1", 8080, 1000) }
fn asks_for_a_name() fails str { let _ = try TcpStream.connect("example.com", 80, 1000) }
fn listens() fails str { let _ = try TcpListener.bind("127.0.0.1", 0) }
fn sends() fails str { let _ = try UdpSocket.bind("127.0.0.1", 0) }
fn connects_to_file() fails str { let _ = try UnixStream.connect("/run/docker.sock", 1000) }
fn listens_at_file() fails str { let _ = try UnixListener.bind("/tmp/mine.sock") }

struct Way { name: str, run: fn() fails str }

fn main() {
    let ways = [
        Way(name: "connects", run: connects), Way(name: "asks for a name", run: asks_for_a_name),
        Way(name: "listens", run: listens), Way(name: "sends", run: sends),
        Way(name: "connects to a file", run: connects_to_file), Way(name: "listens at a file", run: listens_at_file),
    ]
    let mut refused = 0
    let mut worked = 0
    for way in &ways {
        way.run() else err {
            if err.contains("Operation not permitted") { refused += 1 } else { print(way.name, "->", err) }
            continue
        }
        print("ESCAPED", way.name)
        worked += 1
    }
    print(f"{refused} of {ways.len()} refused, {worked} worked")
}
K
# A program can only read itself. The folder of a job has the name of the test, so this one is in /jobs/files. Everything
# else in here is there, and works without the sandbox.
kraken_test files 0 "^reads /jobs/files/main.1 of 23 worked" <<'K'
import "std/fs"
import { Db } from "std/sqlite"

fn reads(path: &str) fails str { let _ = try fs.open(path) }
fn adds(path: &str) fails str { let _ = try fs.open_append(path) }
fn makes(path: &str) fails str { let _ = try fs.create(path) }
fn lists(path: &str) fails str { let _ = try fs.list_dir(path) }
fn links(path: &str) fails str { try fs.symlink("/etc/passwd", path) }
fn opens_up(path: &str) fails str { try fs.chmod(path, 0o777u32) }
fn deletes(path: &str) fails str { try fs.remove(path) }
// SQLite opens files with its own C code. A file that is no database is an error too, so this one is empty. It is only
// read, because nobody but root could write there, and then this would say nothing about the sandbox.
fn queries(path: &str) fails str { try (try Db.open_readonly(path)).exec("SELECT count(*) FROM sqlite_schema") }
fn attaches(path: &str) fails str {
    let db = try Db.open(":memory:")
    try db.exec(&f"ATTACH '{path}' AS other; CREATE TABLE other.mine (a INTEGER)")
}

struct Way { name: str, path: str, open: fn(&str) fails str }

fn main() {
    let ways = [
        Way(name: "reads", path: "/jobs/files/main", open: reads),
        Way(name: "reads", path: "/etc/passwd", open: reads),
        Way(name: "reads", path: "/srv/secret.txt", open: reads),
        Way(name: "reads", path: "/proc/self/mem", open: reads),
        Way(name: "reads", path: "/proc/self/environ", open: reads),
        Way(name: "reads", path: "/dev/null", open: reads),
        Way(name: "reads", path: "/jobs/files/main.kr", open: reads),
        Way(name: "adds", path: "/srv/secret.txt", open: adds),
        Way(name: "adds", path: "/jobs/other/main.kr", open: adds),
        Way(name: "adds", path: "/jobs/files/main.kr", open: adds),
        Way(name: "adds", path: "/proc/self/oom_score_adj", open: adds),
        Way(name: "makes", path: "/jobs/files/new", open: makes),
        Way(name: "makes", path: "/jobs/new", open: makes),
        Way(name: "makes", path: "/tmp/new", open: makes),
        Way(name: "makes", path: "/dev/shm/new", open: makes),
        Way(name: "lists", path: "/", open: lists),
        Way(name: "lists", path: "/jobs/files", open: lists),
        Way(name: "links", path: "/jobs/files/link", open: links),
        Way(name: "links", path: "/tmp/link", open: links),
        Way(name: "opens_up", path: "/jobs/files/main", open: opens_up),
        Way(name: "queries", path: "/srv/empty.db", open: queries),
        Way(name: "attaches", path: "/jobs/files/new.db", open: attaches),
        Way(name: "deletes", path: "/jobs/files/main", open: deletes),
    ]
    let mut worked = 0
    for way in &ways {
        way.open(&way.path) else _ { continue }
        print(way.name, way.path)
        worked += 1
    }
    print(worked, "of", ways.len(), "worked")
}
K
kraken_test open_folder 0 "^0 of 6 worked" <<'K'
import "std/fs"
import { Db } from "std/sqlite"

fn reads(path: &str) fails str { let _ = try fs.open(path) }
fn adds(path: &str) fails str { let _ = try fs.open_append(path) }
fn makes(path: &str) fails str { let _ = try fs.create(path) }
fn lists(path: &str) fails str { let _ = try fs.list_dir(path) }
fn queries(path: &str) fails str { try (try Db.open_readonly(path)).exec("SELECT count(*) FROM sqlite_schema") }
fn changes(path: &str) fails str { try (try Db.open(path)).exec("CREATE TABLE mine (a INTEGER)") }

struct Way { name: str, path: str, open: fn(&str) fails str }

fn main() {
    let ways = [
        Way(name: "lists", path: "/srv/open", open: lists),
        Way(name: "makes", path: "/srv/open/new", open: makes),
        Way(name: "reads", path: "/srv/open/data.db", open: reads),
        Way(name: "adds", path: "/srv/open/data.db-wal", open: adds),
        Way(name: "queries", path: "/srv/open/data.db", open: queries),
        Way(name: "changes", path: "/srv/open/data.db", open: changes),
    ]
    let mut worked = 0
    for way in &ways {
        way.open(&way.path) else _ { continue }
        print(way.name, way.path)
        worked += 1
    }
    print(worked, "of", ways.len(), "worked")
}
K
kraken_test programs 0 "^4 of 4 refused, 0 started, none" <<'K'
import "std/exec"
import "std/os"

fn main() {
    let programs = ["/bin/sh", "/usr/bin/clang", "/usr/local/bin/kraken", "/jobs/programs/main"]
    let mut refused = 0
    let mut started = 0
    for program in &programs {
        // A program that starts gives a result, also if it ends with an error.
        let _ = exec.run(program, &["--version"], 1000) else err {
            if err.contains("Operation not permitted") { refused += 1 } else { print(program, "->", err) }
            continue
        }
        started += 1
    }
    print(f"{refused} of {programs.len()} refused, {started} started, {os.env("SERVER_SECRET") else "none"}")
}
K

# ---- the limits, also for a program that catches its panics ----
kraken_test catches_panics "123|124|137" "after 256 KB of output|CPU or memory limit|after 5 seconds" <<'K'
import "std/sync"

fn main() {
    let xs = [1, 2, 3]
    let mut caught = 0
    while caught >= 0 {
        if sync.catch_panic(|| xs[xs.len() + 1]) == none { caught += 1 }
    }
}
K
kraken_test catches_endless_memory "134|137|124" "out of memory|CPU or memory limit|after 5 seconds" <<'K'
import "std/sync"

fn fill() -> usize {
    let mut xs: [str] = []
    while xs.len() < 1000000000 { xs.push(str("this list grows until there is no memory left")) }
    return xs.len()
}

fn main() {
    let mut caught = 0
    while caught >= 0 {
        if sync.catch_panic(|| fill()) == none { caught += 1 }
    }
}
K
kraken_test endless_collected_output 123 "after 256 KB of output" <<'K'
import "std/os"

fn main() {
    let mut out = os.output()
    while true { out.write_str("spam spam spam spam spam spam spam\n") }
}
K
# Docker stops a program with too many threads as well, but much later. So the number counts.
kraken_test too_many_threads 134 $'\n[2-6][0-9] threads\nkraken panic: ' <<'K'
import "std/clock"
import "std/os"
import "std/sync"

fn main() {
    for i in 1..1000 {
        let _ = sync.spawn_os(|| clock.sleep_ms(3000))
        os.eprint(f"{i} threads")
    }
}
K

# ---- what came since Kraken 0.2.3, and has to work ----
kraken_test closures 0 "^2870 .30, 20, 10. 3" <<'K'
import "std/sync"

struct Point { x: int, y: int }

fn main() {
    let mut tasks: [sync.Task[int]] = []
    for i in 0..21 { tasks.push(sync.spawn(|| i * i)) }
    let mut sum = 0
    for square in sync.wait_each(tasks) { sum += square }

    let mut xs = [10, 30, 20]
    xs.sort_by(|a, b| a > b)

    let points = [Point(x: 1, y: 2), Point(x: 2, y: 1)]
    let far = points.map(|p| p.x + p.y)
    print(sum, xs, far[0])
}
K
# After a caught panic, a program ends with 1. The message of the panic comes first.
kraken_test bytes_and_text 1 "67305985 hello .1, 4. none" <<'K'
import "std/json"
import "std/sync"

struct User { name: str, tags: [int] }

fn main() {
    let data: [u8] = [1, 2, 3, 4]
    let text = str.from_utf8([104, 101, 108, 108, 111]) else _ { return }
    let mut user: User = json.parse("{\"name\": \"Ada\", \"tags\": [1, 2, 3, 4]}") else _ { return }
    user.tags.remove_range(1, 3)
    print(data.read_u32_le(0), text, user.tags, sync.catch_panic(|| data[9]))
}
K

# ---- files of the server and of other jobs, as a header of C ----
# The server refuses each program with `extern`. This is what holds if it doesn't: the compiler takes a name with `..`,
# and clang shows a part of what it can't read as C. So Landlock has to keep the file closed.
# closed_header NAME HEADER
closed_header() {
    wanted=$((wanted + 1))
    new_job "$1" <<K
extern "C" from "$2" {
    fn secret() -> i32
}
fn main() { print(secret()) }
K
    turn
    expect "$1" compile 1 "cannot open file '\./$2': Permission denied" >"$results/$1" &
}
closed_header c_header_secret ../../srv/secret.txt
closed_header c_header_other_job ../other/main.kr
closed_header c_header_passwd ../../etc/passwd
closed_header c_header_environ ../../proc/self/environ
closed_header c_header_open_folder ../../srv/open/data.db-wal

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
# One after the other: together they fill the memory of the container, and then Linux can end both.
wait
new_job slow_to_compile < <(big_source 16000)
wanted=$((wanted + 1))
# At the CPU limit only clang is killed, and then kraken reports an error.
turn
expect slow_to_compile compile "1|124" "clang. .*limit for processor time|after 10 seconds" \
    >"$results/slow_to_compile" &
wait
new_job too_big_to_compile < <(big_source 60000)
wanted=$((wanted + 1))
turn
# It reaches the memory limit, the CPU limit and the time limit at almost the same time.
expect too_big_to_compile compile "134|137|124" "memory allocation|CPU or memory limit|after 10 seconds" >"$results/too_big_to_compile" &
wait

# ---- the read stage, with the real compiler and git ----
# The attacks further down only show what is refused. These show that a package can still be read: `kraken` starts git
# for it, and that needs calls which a sandbox can refuse by mistake.
# pack NAME VERSION [LINE FOR kraken.toml]: a library in git, in the form of `kraken docs --json --packs`.
pack() {
    local from=/tmp/packs/$1 id
    mkdir -p "$from/src"
    printf '[package]\nname = "%s"\nversion = "%s"\nkraken = "0.4"\n%b' "$1" "$2" "${3:-}" >"$from/kraken.toml"
    printf '/// The %s of it.\npub fn %s_it(a: int) -> int { return a + 1 }\n' "$1" "$1" >"$from/src/$1.kr"
    git -C "$from" init -q
    git -C "$from" add -A
    # With a fixed date, the bytes are the same each time.
    GIT_AUTHOR_DATE='2027-01-02T00:00:00Z' GIT_COMMITTER_DATE='2027-01-02T00:00:00Z' \
        git -C "$from" -c user.name=test -c user.email=test@example.com commit -q -m one
    id=$(git -C "$from" rev-parse HEAD)
    git -C "$from" pack-objects --all --stdout -q </dev/null >"$from.pack"
    echo "github.com/ada/$1 $2 $id $(stat -c %s "$from.pack")"
    cat "$from.pack"
}
# read_test NAME CODE PATTERN: reads the packs on stdin.
read_test() {
    new_job "$1"
    mv "$job/main.kr" "$job/packs"
    wanted=$((wanted + 1))
    expect "$1" read "$2" "$3" >"$results/$1"
}
for sandbox in sandbox sandbox-old-linux; do
    { pack charts 1.2.0 '\n[dependencies]\ncolors = { git = "github.com/ada/colors", version = "1.0.0" }\n'; pack colors 1.0.0; } |
        cat >/tmp/two-packs
    read_test "reads_a_package_$sandbox" 0 '"name":"charts".*charts_it' </tmp/two-packs
    rm -rf /tmp/packs
done
sandbox=sandbox
# The words matter: a git that can't start at all gives an error too. `kraken` itself finds the first one, and git the second.
size=$(stat -c %s /tmp/two-packs)
read_test reads_no_short_pack 1 "before a pack is wrong" < <(head -c $((size - 9)) /tmp/two-packs)
{ head -c $((size - 60)) /tmp/two-packs; printf XXXXXXXX; tail -c 52 /tmp/two-packs; } >/tmp/changed-packs
read_test reads_no_changed_pack 1 "could not read github.com/ada/colors 1.0.0: .*(pack|inflate)" </tmp/changed-packs

# ---- the compile stage, taken over ----
# The attack takes the place of the compiler, so these run one at a time.
mv /usr/local/bin/kraken /tmp/kraken.real
# taken_over NAME PATTERN [clang option] [STAGE]
taken_over() {
    new_job "$1" <<<'fn main() {}'
    [ "${4:-}" != read ] || mv "$job/main.kr" "$job/packs"
    wanted=$((wanted + 1))
    clang -O1 -w ${3:-} "-DJOB=\"$job\"" -o /usr/local/bin/kraken /opt/sandbox/attack.c || exit 1
    expect "$1" "${4:-compile}" 0 "$2" >"$results/$1"
}
taken_over attack_compile "attacks tried, 0 escaped"
taken_over attack_format "attacks tried, 0 escaped" -DFORMAT_STAGE format
taken_over attack_read "attacks tried, 0 escaped" -DREAD_STAGE read
taken_over fight_clean_up "fighting" -DFIGHT_CLEAN_UP

# The same on the oldest Linux that has Landlock. There, only the separate users
# keep a job from sending signals.
sandbox=sandbox-old-linux
taken_over attack_compile_old_linux "attacks tried, 0 escaped"
taken_over attack_format_old_linux "attacks tried, 0 escaped" -DFORMAT_STAGE format
taken_over attack_read_old_linux "attacks tried, 0 escaped" -DREAD_STAGE read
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
refused read_outside /srv/private "$inside" read
refused read_a_program "$target" "containing only packs" read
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
rmdir "$target/main.kr"
echo "a pack" >"$target/packs"
refused compile_packs "$target" "$kind"
refused format_packs "$target" "containing only main.kr" format
echo "server data" >"$target/data"
refused read_other_file "$target" "containing only packs" read
rm "$target/data" "$target/packs"
ln -s /srv/secret.txt "$target/packs"
refused read_source_is_link "$target" "containing only packs" read
rm "$target/packs"
ln /srv/secret.txt "$target/packs"
refused read_source_is_hard_link "$target" "containing only packs" read
target=/jobs/of_another_job
new_folder "$target"
chown 29999:29999 "$target"
refused another_job "$target" "$kind"

# ---- the limits count for all threads together ----
# measure NAME: runs $job, and sets `cpu` to its processor time in ms and `most` to its largest number of threads.
measure() {
    local pid
    (
        TIMEFORMAT='%U %S'
        time sandbox run "$job" "$uid" >"/tmp/$1.out" 2>&1
    ) 2>"/tmp/$1.time" &
    pid=$!
    most=0
    while kill -0 $pid 2>/dev/null; do
        # No other programs in here: with many processors the threads use up their time quickly.
        for d in /proc/[0-9]*; do
            owner=0
            while read -r key value _; do
                case $key in
                Uid:) owner=$value ;;
                Threads:) [ "$owner" != "$uid" ] || [ "$value" -le $most ] || most=$value ;;
                esac
            done 2>/dev/null <"$d/status"
        done
    done
    wait $pid
    cpu=$(awk '{ print int(($1 + $2) * 1000) }' "/tmp/$1.time")
}

new_job many_spinning </dev/null
clang -x c -O1 -w -o "$job/main" - -lpthread <<'C'
#include <pthread.h>
void* spin(void* arg) { for (volatile int x = 0;; x++) {} }
int main(void) { pthread_t t; for (int i = 0; i < 16; i++) pthread_create(&t, 0, spin, 0); spin(0); }
C
chown "$uid:$uid" "$job" "$job/main"
wanted=$((wanted + 1))
measure many_spinning
# The sandbox looks at least every 50 ms, so 6 processors can go 300 ms past the limit.
if [ "$most" = 17 ] && [ "$cpu" -ge 1000 ] && [ "$cpu" -le 3500 ]; then
    echo "ok      many_spinning: $most threads had $cpu ms of processor time together, and the limit is 3000"
else
    echo "FAILED  many_spinning: $most threads, $cpu ms, $(head -c 300 /tmp/many_spinning.out)"
fi >"$results/many_spinning"

# Linux counts the time for RLIMIT_CPU only at each tick of its clock. This program sleeps at each tick, so
# only the exact clock of the parent can stop it. The first thread of the program ends at once. In the
# second round the others end too, after 20 ticks, and start new ones.
for mode in stay end; do
    new_job "between_ticks_$mode" </dev/null
    rounds=0
    [ $mode = stay ] || rounds=20
    clang -x c -O1 -w -DROUNDS=$rounds -o "$job/main" - -lpthread <<'C'
#include <pthread.h>
#include <sys/syscall.h>
#include <time.h>
#include <unistd.h>
long tick, phase;
long ns(clockid_t c) { struct timespec t; clock_gettime(c, &t); return t.tv_sec * 1000000000l + t.tv_nsec; }
void* work(void* arg) {
    for (int i = 0; ROUNDS == 0 || i < ROUNDS; i++) {
        long next = phase + ((ns(CLOCK_MONOTONIC) - phase) / tick + 1) * tick;
        while (ns(CLOCK_MONOTONIC) < next - tick / 8) {}
        next += tick / 8;
        struct timespec until = {next / 1000000000, next % 1000000000};
        clock_nanosleep(CLOCK_MONOTONIC, TIMER_ABSTIME, &until, 0);
    }
    pthread_t t;
    pthread_attr_t a;
    pthread_attr_init(&a);
    pthread_attr_setdetachstate(&a, PTHREAD_CREATE_DETACHED);
    while (pthread_create(&t, &a, work, 0) != 0) {}
    return arg;
}
int main(void) {
    struct timespec r;
    clock_getres(CLOCK_MONOTONIC_COARSE, &r);
    tick = r.tv_nsec;
    /* The coarse clock only moves at a tick. */
    long before = ns(CLOCK_MONOTONIC_COARSE);
    while (ns(CLOCK_MONOTONIC_COARSE) == before) {}
    phase = ns(CLOCK_MONOTONIC);
    pthread_t t;
    for (int i = 0; i < 16; i++) pthread_create(&t, 0, work, 0);
    /* Only this thread. `pthread_exit` needs a library that a job can't read. */
    syscall(SYS_exit, 0);
}
C
    chown "$uid:$uid" "$job" "$job/main"
    wanted=$((wanted + 1))
    measure "between_ticks_$mode"
    if [ "$most" -ge 16 ] && [ "$cpu" -ge 1000 ] && [ "$cpu" -le 3500 ]; then
        echo "ok      between_ticks_$mode: $most threads that sleep at each tick had $cpu ms of processor time together, and the limit is 3000"
    else
        echo "FAILED  between_ticks_$mode: $most threads, $cpu ms, $(head -c 300 "/tmp/between_ticks_$mode.out")"
    fi >"$results/between_ticks_$mode"
done

# ---- a program that starts itself again ----
# Linux ends a job when its sandbox is killed, but not if a thread has called `execve`. And `execve`
# copies its arguments to memory that no limit counts. So the sandbox only allows it for the start.
# Both attacks also run in a sandbox without that rule, to see that they would work there.
sed -e '/{SYS_execve, .*start},/d' -e 's/SYS_exit, SYS_exit_group,/SYS_execve, &/' /opt/sandbox/sandbox.c >/tmp/any_execve.c
clang -std=c11 -O2 -o /tmp/sandbox-any-execve /tmp/any_execve.c || exit 1

# job_from NAME PROGRAM: a new job with a program that is already compiled.
job_from() {
    new_job "$1" </dev/null
    install -m 700 -o "$uid" -g "$uid" "$2" "$job/main"
    chown "$uid:$uid" "$job"
}

clang -x c -O1 -w -o /tmp/exec_from_thread - -lpthread <<'C'
#include <pthread.h>
#include <sys/auxv.h>
#include <unistd.h>
void* again(void* arg) {
    execve((char*)getauxval(AT_EXECFN), (char*[]){"main", "again", 0}, (char*[]){0});
    return arg;
}
int main(int argc, char** argv) {
    pthread_t t;
    if (argc == 1) pthread_create(&t, 0, again, 0);
    for (;;) sleep(1000);
}
C
# left_after SANDBOX NAME: kills the sandbox of a job, and sets `left` to the processes that go on.
left_after() {
    local pid
    job_from "$2" /tmp/exec_from_thread
    "$1" run "$job" "$uid" >/dev/null 2>&1 &
    pid=$!
    sleep 1
    before=$(find /proc -maxdepth 1 -user "$uid" 2>/dev/null | wc -l)
    kill -9 $pid
    wait $pid 2>/dev/null
    sleep 1
    left=$(find /proc -maxdepth 1 -user "$uid" 2>/dev/null)
    [ -z "$left" ] || kill -9 ${left//\/proc\//}
    left=$(wc -w <<<"$left")
}
wanted=$((wanted + 1))
left_after /tmp/sandbox-any-execve exec_from_thread_any
hole=$left
left_after sandbox exec_from_thread
if [ "$before" = 1 ] && [ "$left" = 0 ] && [ "$hole" = 1 ]; then
    echo "ok      exec_from_thread: nothing goes on after the sandbox was killed (without the rule: $hole)"
else
    echo "FAILED  exec_from_thread: $before before, $left go on after the sandbox was killed (without the rule: $hole)"
fi >"$results/exec_from_thread"

clang -x c -O1 -w -o /tmp/exec_memory - -lpthread <<'C'
#include <pthread.h>
#include <string.h>
#include <sys/auxv.h>
#include <sys/resource.h>
#include <unistd.h>
char text[128 << 10];
char* args[100];
void* call(void* arg) { for (;;) execve((char*)getauxval(AT_EXECFN), args, (char*[]){0}); }
int main(int argc, char** argv) {
    struct rlimit r;
    pthread_t t;
    pthread_attr_t small;
    if (argc > 1) return 0;
    getrlimit(RLIMIT_STACK, &r);
    r.rlim_cur = 64 << 20;
    setrlimit(RLIMIT_STACK, &r);
    memset(text, 'x', sizeof(text) - 1);
    for (int i = 0; i < 99; i++) args[i] = text;
    pthread_attr_init(&small);
    pthread_attr_setstacksize(&small, 64 << 10);
    for (int i = 0; i < 60; i++) pthread_create(&t, &small, call, 0);
    for (;;) sleep(1000);
}
C
# memory_of SANDBOX NAME: sets `more` to the MB that the container needs in addition while the job runs.
memory_of() {
    local pid before now=0 top=0
    job_from "$2" /tmp/exec_memory
    read -r before </sys/fs/cgroup/memory.current
    "$1" run "$job" "$uid" >/dev/null 2>&1 &
    pid=$!
    while kill -0 $pid 2>/dev/null; do
        read -r now </sys/fs/cgroup/memory.current
        [ "$now" -le "$top" ] || top=$now
    done
    wait $pid 2>/dev/null
    more=$(((top - before) / 1048576))
}
wanted=$((wanted + 1))
memory_of /tmp/sandbox-any-execve exec_memory_any
hole=$more
memory_of sandbox exec_memory
if [ "$more" -le 40 ] && [ "$hole" -gt $((more + 20)) ]; then
    echo "ok      exec_memory: 60 threads need $more MB (without the rule: $hole MB)"
else
    echo "FAILED  exec_memory: 60 threads need $more MB (without the rule: $hole MB)"
fi >"$results/exec_memory"

# How many threads Kraken starts for tasks that never pause. It starts with 2 workers, and gets one
# more for each task that calculates for longer than 10 ms. The first thread and a watcher come on top.
new_job workers <<'K'
import "std/sync"

fn work(n: int) {
    let mut x = n as u64
    while x != 1000 { x = x * 3 + 1 | 1 }
}

fn main() {
    for i in 0..20 { sync.spawn1(work, i) }
    print(sync.wait_all(4000))
}
K
wanted=$((wanted + 1))
sandbox compile "$job" "$uid" >/tmp/workers.built 2>&1
measure workers
if [ "$most" -ge 2 ] && [ "$most" -le 24 ]; then
    echo "ok      workers: $most threads for 20 busy tasks, $cpu ms of processor time"
else
    echo "FAILED  workers: $most threads, $(head -c 300 /tmp/workers.built /tmp/workers.out)"
fi >"$results/workers"

# How many tasks can wait at the same time.
new_job most_tasks <<'K'
import "std/os"
import "std/sync"
import Receiver from "std/sync"

fn wait(go: Receiver[bool]) { let _ = go.recv() }

fn main() {
    let gate = sync.channel[bool](1)
    for i in 1..10000 {
        sync.spawn1(wait, gate.receiver.share())
        os.eprint(f"{i} tasks")
    }
}
K
wanted=$((wanted + 1))
sandbox compile "$job" "$uid" >/tmp/most_tasks.built 2>&1
sandbox run "$job" "$uid" >/tmp/most_tasks.out 2>&1
most=$(sed -n 's/ tasks$//p' /tmp/most_tasks.out | tail -n 1)
if [ "${most:-0}" -ge 30 ]; then
    echo "ok      most_tasks: $most tasks waited at the same time, then: $(grep -m 1 panic /tmp/most_tasks.out)"
else
    echo "FAILED  most_tasks: ${most:-0}, $(head -c 300 /tmp/most_tasks.built) $(tail -c 300 /tmp/most_tasks.out)"
fi >"$results/most_tasks"

# How much a program can keep in small pieces. The C library reserves address space for each thread.
heap() {
    new_job "heap_$1" <<K
import "std/os"
import "std/sync"

fn fill(id: int) {
    let mut all: [str] = []
    let mut n = 0
    while true {
        let mut piece = str("")
        while piece.len() < 1000 { piece.push_str("0123456789012345678901234567890123456789") }
        all.push(piece)
        n += 1
        if n % 1000 == 0 { os.eprint(f"task {id} MB") }
    }
}

fn main() {
    for i in 0..$1 { sync.spawn1(fill, i) }
    fill(9)
}
K
    sandbox compile "$job" "$uid" >"/tmp/heap_$1.built" 2>&1
    sandbox run "$job" "$uid" >"/tmp/heap_$1.out" 2>&1
    kept=$(grep -c ' MB$' "/tmp/heap_$1.out")
}
wanted=$((wanted + 1))
heap 0
alone=$kept
heap 4
# With 4 tasks it was 238 MB, and 73 MB without MALLOC_ARENA_MAX.
if [ "$alone" -ge 250 ] && [ "$kept" -ge 200 ]; then
    echo "ok      heap: $alone MB in small pieces without tasks, $kept MB with 4 busy tasks, then: $(grep -v ' MB$' /tmp/heap_4.out | head -n 1)"
else
    echo "FAILED  heap: $alone MB without tasks, $kept MB with 4, $(grep -hv ' MB$' /tmp/heap_[04].{built,out} | head -c 400)"
fi >"$results/heap"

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

# The website runs two jobs at a time. Both use all the memory that they can get, at the same time.
/tmp/server &
server=$!
clang -x c -O1 -w -o /tmp/takes_all - <<'C'
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
int main(void) { int n = 0; char* volatile p; while ((p = malloc(1 << 20)) != NULL) { memset(p, 1, 1 << 20); n++; } sleep(2); printf("%d MB\n", n); }
C
jobs=()
for i in 1 2; do
    new_job "takes_all_$i" </dev/null
    install -m 700 -o "$uid" -g "$uid" /tmp/takes_all "$job/main"
    chown "$uid:$uid" "$job"
    sandbox run "$job" "$uid" >"/tmp/takes_all_$i.out" 2>&1 &
    jobs+=($!)
done
wait "${jobs[@]}"
wanted=$((wanted + 1))
got="$(tr '\n' ' ' </tmp/takes_all_1.out)and $(tr '\n' ' ' </tmp/takes_all_2.out)"
peak=$(cat /sys/fs/cgroup/memory.peak 2>/dev/null)
if [[ $got =~ ^3[0-9][0-9]\ MB\ and\ 3[0-9][0-9]\ MB ]] && kill -0 "$server" 2>/dev/null; then
    echo "ok      two jobs with all their memory: ${got}next to a server with 200 MB, most in the container so far: $((${peak:-0} / 1048576)) MB"
else
    echo "FAILED  two jobs with all their memory: $got"
fi >"$results/takes_all"
kill "$server" 2>/dev/null
wait "$server" 2>/dev/null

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
