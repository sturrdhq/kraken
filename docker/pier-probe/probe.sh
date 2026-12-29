#!/usr/bin/env bash
# Runs inside the probe container on Pier. It prints what the server offers, how
# fast it compiles, and the results of the sandbox tests, all to the app's log.
#
# Other apps live on the same server, so the tests run once, at the lowest
# priority and a few at a time. Pier restarts a container that ends, so this one
# stays idle after the tests and does not run them again after a restart.
set -u

# Pier only keeps an app that answers on its port. This says "ok" and nothing else.
perl -MIO::Socket::INET -e '
    $SIG{PIPE} = "IGNORE";
    my $s = IO::Socket::INET->new(LocalPort => $ENV{PORT} || 8080, Listen => 5, ReuseAddr => 1) or die "listen: $!";
    while (1) {
        my $c = $s->accept or next;
        print $c "HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nok\n";
        close $c;
    }' &

facts() {
    echo "== the server"
    for file in sandbox.c launcher.c launcher.h ask-launcher.c; do echo "$file: $(sha256sum /opt/sandbox/$file | cut -d' ' -f1)"; done
    echo "processor: $(uname -m), $(nproc) cores,$(sed -n 's/^model name[^:]*://p' /proc/cpuinfo | head -n 1)"
    echo "linux: $(uname -r)"
    awk '/^(MemTotal|MemAvailable):/ { printf "%s %d MB\n", $1, $2 / 1024 }' /proc/meminfo
    echo "load: $(cat /proc/loadavg)"
    echo "container: memory $(cat /sys/fs/cgroup/memory.max), processes $(cat /sys/fs/cgroup/pids.max), cpu $(cat /sys/fs/cgroup/cpu.max)"
    grep -E "^(CapEff|NoNewPrivs|Seccomp):" /proc/self/status
    clang -x c -o /tmp/landlock - <<'C'
#include <errno.h>
#include <stdio.h>
#include <string.h>
#include <sys/syscall.h>
#include <unistd.h>
int main(void) {
    long v = syscall(SYS_landlock_create_ruleset, NULL, 0, 1);
    if (v > 0) printf("landlock: version %ld\n", v);
    else printf("landlock: not available (%s)\n", strerror(errno));
}
C
    /tmp/landlock
}

ms() { echo $((($(date +%s%N) - $1) / 1000000)); }

# functions N: a program with N functions.
functions() {
    awk -v n="$1" 'BEGIN {
        for (i = 1; i <= n; i++) printf "fn f%d(a: int, b: int) -> int {\n    let mut s = a\n    while s < b { s = s * %d + a }\n    return s\n}\n", i, i
        print "fn main() {"
        for (i = 1; i <= n; i++) printf "    print(f%d(%d, 9))\n", i, i
        print "}"
    }'
}

speed() {
    echo "== speed"
    local uid=29000 dir n start built code ran
    for n in 1 1 1 1 1 200 1000; do
        # As in the server: a new folder of root in /tmp for each job, with only main.kr in it.
        uid=$((uid + 1))
        dir=$(mktemp -d)
        functions $n >"$dir/main.kr"
        chmod 644 "$dir/main.kr"
        start=$(date +%s%N)
        sandbox compile "$dir" $uid >/tmp/out 2>&1 || { echo "compile failed: $(head -c 300 /tmp/out)"; return; }
        built=$(ms "$start")
        start=$(date +%s%N)
        sandbox run "$dir" $uid >/dev/null 2>&1
        code=$?
        ran=$(ms "$start")
        echo "$n functions, $(wc -c <"$dir/main.kr") bytes: compile $built ms, run $ran ms, exit $code"
        rm -r "$dir"
    done
}

# The priority of a job. The tests below run with the lowest one, so they can't show it.
priority() {
    local dir s
    dir=$(mktemp -d)
    printf '#include <unistd.h>\nint main(void) { for (;;) sleep(9); }' | clang -x c -w -o "$dir/main" -
    chown -R 29000:29000 "$dir"
    sandbox run "$dir" 29000 >/dev/null 2>&1 &
    s=$!
    sleep 1
    echo "nice value: $(ps -o ni= -p $$ 2>/dev/null || cut -d' ' -f19 /proc/$$/stat) here, $(for p in $(find /proc -maxdepth 1 -user 29000 2>/dev/null); do cut -d' ' -f19 "$p/stat"; done) in a job"
    kill $s
    wait $s 2>/dev/null
    rm -r "$dir"
    dir=$(mktemp -d)
    functions 1000 >"$dir/main.kr"
    chmod 644 "$dir/main.kr"
    sandbox compile "$dir" 29001 >/dev/null 2>&1 &
    s=$!
    sleep 1
    echo "nice value while compiling: $(for p in $(find /proc -maxdepth 1 -user 29001 2>/dev/null); do cut -d' ' -f19 "$p/stat"; done 2>/dev/null | sort | uniq -c | tr '\n' ' ')(processes, value)"
    wait $s
    rm -r "$dir"
}

suite() {
    echo "== sandbox tests"
    local free
    free=$(awk '/^MemAvailable:/ { print int($2 / 1024) }' /proc/meminfo)
    if [ "$free" -lt 2500 ]; then
        echo "skipped: they use up to 1 GB, and the server only has $free MB free"
        return
    fi
    local start
    start=$(date +%s%N)
    AT_ONCE=4 timeout -k 5 240 /opt/sandbox/test.sh 2>&1 | cut -c1-400
    echo "took $(ms "$start") ms, exit ${PIPESTATUS[0]}"
    echo "== launcher tests"
    start=$(date +%s%N)
    timeout -k 5 400 /opt/sandbox/launcher-test.sh 2>&1 | cut -c1-400
    echo "took $(ms "$start") ms, exit ${PIPESTATUS[0]}"
}

if mkdir /var/probe-started 2>/dev/null; then
    priority
    renice -n 19 $$ >/dev/null
    facts
    speed
    suite
    echo "== done, now idle"
else
    echo "== started again, tests not repeated"
fi
wait
