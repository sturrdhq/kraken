#!/usr/bin/env bash
# Tests the launcher from inside its container, as root. The website is played by launcher-attack.c, which does what
# somebody could do who has taken it over, and by `sleep`. Nothing else may use /run/jobs at the same time.
set -u
export LC_ALL=C
here=$(cd "$(dirname "$0")" && pwd)
top=$(mktemp -d)
good=0 red=0 launcher=
trap '[ -z "$launcher" ] || kill -9 "$launcher" 2>/dev/null; rm -rf "$top" /usr/local/bin/setuid-root' EXIT

check() { # NAME GOT WANTED
    if [ "$2" = "$3" ]; then good=$((good + 1)); echo "ok      $1"; else red=$((red + 1)); echo "FAILED  $1: got '${2:0:300}', wanted '$3'"; fi
}
as() { local user=$1; shift; setpriv --reuid="$user" --regid="$user" --clear-groups --no-new-privs --inh-caps=-all "$@"; }
# The user of the website is another one at each start.
site() { as "$site_user" "$@"; }
# What the website gets for a program: the exit code, stdout, and the first line of stderr, which is the stage.
ask() { site ask-launcher "$1" >"$top/out" 2>"$top/err"; echo "$? $(head -c 200 "$top/out" | tr '\n' '|') $(head -n 1 "$top/err")"; }
hello='fn main() { print("hello", 6 * 7) }'
soon() { for _ in $(seq "$1"); do eval "$2" && return 0; sleep 0.1; done; return 1; }
# The container has no `ps`. These print the numbers of processes: of users, or with a name, or with a name and a parent.
of_users() { local d owner; for d in /proc/[0-9]*; do owner=$(stat -c %u "$d" 2>/dev/null) || continue; [ "$owner" -lt "$1" ] || [ "$owner" -gt "$2" ] || echo "${d#/proc/}"; done; }
named() {
    local d
    for d in /proc/[0-9]*; do
        [ "$(cat "$d/comm" 2>/dev/null)" = "$1" ] || continue
        [ -z "${2:-}" ] || [ "$(sed -n 's/^PPid:\t//p' "$d/status" 2>/dev/null)" = "$2" ] || continue
        echo "${d#/proc/}"
    done
}
of_jobs() { of_users 20000 39999 | wc -l; }
# Who still runs as a user of a job or of the website: the name, the user, and who has started it.
left() {
    local p
    for p in $(of_users 10001 39999); do
        awk -v user="$(stat -c %u "/proc/$p" 2>/dev/null)" '/^Name:/ { n = $2 } /^PPid:/ { print n, "of user", user, "started by", $2 ";" }' "/proc/$p/status" 2>/dev/null
    done | tr '\n' ' '
}
folders() { find /run/jobs -mindepth 1 -maxdepth 1 | wc -l; }
nothing_left() { [ "$(of_jobs) $(folders)" = "0 0" ]; }
# A door that has a job: a child of the launcher that has a child itself. After a killed door, it can also be the process
# that cleans up, so the tests wait until nothing is left.
busy_door() {
    cat /proc/[0-9]*/status 2>/dev/null | awk -v first="$launcher" '
        /^Name:/ { name = $2 } /^Pid:/ { pid = $2 } /^PPid:/ { above[pid] = $2; names[pid] = name }
        END { for (p in above) { d = above[p]; if (names[d] == "launcher" && above[d] == first) { print d; exit } } }'
}
start() { # PROGRAM [ARGUMENTS]: starts the launcher and waits for its socket. Its output goes to $log, if that is set
    rm -f /run/launcher/socket
    launcher "$@" >"${log:-$top/log}" 2>&1 & launcher=$!
    soon 100 '[ -S /run/launcher/socket ] || ! kill -0 $launcher 2>/dev/null' && sleep 0.2
    [ -S /run/launcher/socket ] || echo "        the launcher did not start: $(timeout 1 tail -n 1 "$top/log")"
    site_user=$(stat -c %g /run/launcher/socket)
}
stop() { kill "$launcher" 2>/dev/null; wait "$launcher" 2>/dev/null; launcher=; }

clang -std=c11 -O1 -Wall -Wextra -Werror -o "$top/attack" "$here/launcher-attack.c" || exit 1
chmod 755 "$top" "$top/attack"
install -m 4755 "$top/attack" /usr/local/bin/setuid-root
check "there is a program with the setuid bit to try" "$(stat -c '%a %u' /usr/local/bin/setuid-root)" "4755 0"

# ---- what is there before the first start ----
mkdir -p /srv /var/lib/kraken-site
rm -rf /srv/outside; mkdir -p /srv/outside/folder; echo a >/srv/outside/folder/a; echo b >/srv/outside/b; chmod 640 /srv/outside/b
outside() { (cd /srv/outside && find . -exec stat -c '%n %a %u %g %s' {} + | sort; find . -type f -exec cksum {} + | sort) | cksum; }
before=$(outside)
: >/var/lib/kraken-site/site.db; : >/var/lib/kraken-site/site.db-wal
ln -s /srv/outside/b /var/lib/kraken-site/site.db-shm
ln /srv/outside/folder/a /var/lib/kraken-site/site.db-journal

# The folder of a job that was running when the container was stopped, with everything that is difficult.
mkdir -p /run/jobs/20005/closed/inner "/run/jobs/20005/line"$'\n'"break" /run/jobs/20005/many
j=/run/jobs/20005
ln -s /srv/outside/folder $j/link-to-folder; ln -s /srv/outside/b $j/closed/link-to-file; ln -s .. $j/closed/inner/up
ln -s $j $j/closed/link-to-itself; mkfifo $j/closed/pipe; echo x >$j/-rf; echo x >"$j/moved-0"; mkdir $j/moved-1; echo x >$j/moved-1/x
echo x >"$j/not-utf8-"$'\xff\xfe'; mkdir "$j/"$'\xc3\x28'; echo x >"$j/"$'\xc3\x28/\x80'; echo x >$j/closed/inner/x
(cd $j/many && seq 3000 | xargs touch)
# As many folders in each other as Linux allows, up to 5,000: more than a path can have.
perl -e 'chdir $ARGV[0] or die; for (1 .. 5000) { (mkdir "d" and chdir "d") or last; $n = $_ } print "        $n folders in each other\n"; mkdir "side"; mkdir "side/x"' $j
chown -hR 20005:20005 $j; chmod 000 $j/closed/inner $j/closed; chmod 500 $j/many; chmod 000 $j
# One where root still owns the folder, and two that can't be the folder of a job.
mkdir -m 700 /run/jobs/20006; echo x >/run/jobs/20006/main.kr
mkdir /run/jobs/other /run/jobs/20007; echo x >/run/jobs/20007/not-from-a-job
start_ms=$(date +%s%3N)
start "$top/attack" rights
wait "$launcher"; code=$?; launcher=
grep -v '^launcher:' "$top/log" | cut -c1-200
check "the website can't get out of its user" $code 0
check "folders of old jobs are deleted" "$(ls /run/jobs | tr '\n' ' ')" "20007 other "
check "what is no job is reported" "$(grep -c '^launcher: could not delete' "$top/log")" 2
check "nothing outside is changed" "$(outside)" "$before"
check "the database belongs to the website" "$(cd /var/lib/kraken-site && stat -c '%u:%g' . site.db site.db-wal | tr '\n' ' ')" "$site_user:$site_user $site_user:$site_user $site_user:$site_user "
check "the website has a user of its own" "$([ "$site_user" -ge 10001 ] && [ "$site_user" -lt 19001 ] && echo yes)" yes
check "a link beside the database keeps its owner" "$(cd /var/lib/kraken-site && stat -c %u site.db-shm site.db-journal /srv/outside/b | tr '\n' ' ')" "0 0 0 "
echo "        the first start with all this took $(($(date +%s%3N) - start_ms)) ms"
rm -rf /run/jobs/20007 /run/jobs/other /var/lib/kraken-site/site.db-shm /var/lib/kraken-site/site.db-journal

# ---- requests ----
files() { ls "/proc/$launcher/fd" | wc -l; }
same_files() { soon 30 '[ "$(files)" = "$opened" ]'; check "$1" "$(files)" "$opened"; }
start /bin/sleep 600
rights=$(sed -n 's/^\(CapPrm\|CapEff\|CapBnd\|CapInh\|CapAmb\|NoNewPrivs\):\t//p' "/proc/$launcher/status" | tr '\n' ' ')
# CHOWN 0, DAC_OVERRIDE 1, KILL 5, SETGID 6, SETUID 7
check "the launcher has only the rights that it needs" "$rights" "0000000000000000 00000000000000e3 00000000000000e3 00000000000000e3 0000000000000000 1 "
opened=$(files)
site "$top/attack" requests >"$top/requests"; code=$?
cut -c1-200 "$top/requests"
check "wrong requests change nothing" $code 0
soon 50 nothing_left; same_files "the launcher keeps no file that somebody has sent along"
check "a program runs" "$(ask run <<<"$hello")" "0 hello 42| run"
check "a program is formatted" "$(ask format <<<'fn   main( ) { }')" "0 fn main() {}| format"
check "a mistake is from the compiler" "$(ask run <<<'fn main() { x }')" "1  compile"
check "a panic is from the program" "$(printf 'fn main() {\n let xs = [1]\n print(xs[xs.len()])\n}' | ask run)" "134  run"
check "a program that waits too long is stopped" "$(printf 'import "std/clock"\nfn main() { clock.sleep_ms(9000) }' | ask run)" "124  run"
check "a loop without an end is stopped" "$(printf 'fn main() {\n let mut i: u64 = 1\n while i != 0 { i = i * 3 + 1 | 1 }\n print(i)\n}' | ask run)" "137  run"
check "endless output is stopped" "$(printf 'import "std/os"\nfn main() {\n let mut out = os.output()\n while true { out.write_str("spam\\n") }\n}' | ask run | cut -d' ' -f1)" 123
check "the whole output arrives" "$(wc -c <"$top/out")" 262144
check "a program can't write the first line" "$(printf 'import "std/os"\nfn main() {\n os.eprint("compile")\n os.exit(7)\n}' | ask run)" "7  run"
check "64 KB are allowed" "$( (echo "$hello"; head -c $((65536 - ${#hello} - 1)) /dev/zero | tr '\0' ' ') | ask run)" "0 hello 42| run"
check "one more isn't" "$( (echo "$hello"; head -c $((65536 - ${#hello})) /dev/zero | tr '\0' ' ') | ask run)" "125  nothing"
for n in 1 2 3 4 5 6; do site ask-launcher run <<<"$hello" >"$top/out$n" 2>/dev/null & asking[n]=$!; done; wait "${asking[@]}"; unset asking
check "six at once all get their answer" "$(cat "$top"/out[1-6] | sort | uniq -c | tr -s ' ')" " 6 hello 42"
check "nothing is no program, but an answer" "$(ask run </dev/null | cut -d' ' -f3)" compile
soon 50 nothing_left; check "nothing is left of the jobs" "$(of_jobs) $(folders)" "0 0"
same_files "the launcher has as many open files as before"

# ---- who may ask ----
for user in 19500 20001 65534; do check "user $user can't connect" "$(as $user "$top/attack" ask)" "refused: Permission denied"; done
check "root gets no answer either" "$("$top/attack" ask)" "refused: no answer"
check "a group of the website is not enough" "$(setpriv --reuid=19500 --regid="$site_user" --clear-groups "$top/attack" ask)" "refused: no answer"

# ---- what is killed in the middle ----
spin=$(printf 'fn main() {\n let mut i: u64 = 1\n while i != 0 { i = i * 3 + 1 | 1 }\n print(i)\n}')
running() { [ -n "$(named main)" ]; }
for what in door sandbox client; do
    (ask run <<<"$spin" >"$top/answer") & asking=$!
    soon 80 running || echo "        the program did not start"
    door=$(busy_door)
    case $what in
        door) kill -9 "$door" ;;
        sandbox) kill -9 "$(named sandbox "$door")" ;;
        client) kill -9 $(named ask-launcher | tr '\n' ' ') ;;
    esac
    wait $asking
    [ $what = client ] || check "killed $what: the website gets a problem" "$(cut -d' ' -f1 "$top/answer")" 125
    soon 80 nothing_left; check "killed $what: nothing is left" "$(of_jobs) $(folders)" "0 0"
    (ask run <<<"$hello" >/dev/null) &
    check "killed $what: programs still run" "$(site ask-launcher run <<<"$hello" 2>/dev/null)" "hello 42"
    wait $!
done

# Doors that are killed at any moment of their job.
hits=0
for i in $(seq 300); do
    (site ask-launcher run <<<"$hello" >/dev/null 2>&1) & asking=$!
    sleep "0.$(printf %03d $((RANDOM % 230)))"
    door=$(busy_door)
    [ -z "$door" ] || { kill -9 "$door" 2>/dev/null && hits=$((hits + 1)); }
    wait "$asking"
    soon 80 nothing_left || break
done
check "300 jobs with doors that are killed: nothing is left" "$(of_jobs) $(folders)" "0 0"
echo "        $hits of them were killed in the middle"
check "enough of them were killed" "$([ $hits -ge 100 ] && echo yes)" yes
check "after that, programs still run" "$(ask run <<<"$hello")" "0 hello 42| run"
same_files "after that, the launcher has as many open files as before"

# ---- files that can't be closed in peace, while the website ends ----
site "$top/attack" stuck >/dev/null 2>&1 &
sleep 2
kill -9 "$(named sleep "$launcher" | head -1)"; ending=$(date +%s%3N); wait "$launcher"; code=$?; launcher=
check "the launcher ends with the website, also with files that can't be closed in peace" "$code $((($(date +%s%3N) - ending) / 1000))" "137 0"
# The attacker isn't a child of the launcher, so it is still there. Nobody else may be.
sleep 2; echo "        still there 2 s later: $(left)"
check "only the attacker is still there" "$(left | tr ';' '\n' | awk 'NF && $1 != "attack"')" ""
kill -9 $(named attack) 2>/dev/null; soon 20 '[ -z "$(left)" ]'; check "nobody is there without the attacker" "$(left)" ""

# ---- a log that nobody reads, and that the website has filled ----
mkfifo "$top/pipe"; exec 9<>"$top/pipe"
log="$top/pipe" start /bin/sleep 600
timeout 1 cat /dev/zero >"$top/pipe"
(ask run <<<"$spin" >/dev/null) & asking=$!
soon 80 running; kill -9 "$(busy_door)"; wait $asking
soon 80 nothing_left; check "with a full log, a killed job is cleaned up" "$(of_jobs) $(folders)" "0 0"
check "with a full log, programs still run" "$(timeout 20 setpriv --reuid="$site_user" --regid="$site_user" --clear-groups ask-launcher run <<<"$hello" 2>/dev/null)" "hello 42"
kill -9 "$launcher"; wait "$launcher" 2>/dev/null; launcher=; exec 9<&-
start /bin/sleep 600

# ---- a compiler that was taken over ----
mv /usr/local/bin/kraken /usr/local/bin/kraken-real
cat >"$top/evil.c" <<'C'
#include <fcntl.h>
#include <stdio.h>
#include <sys/stat.h>
#include <unistd.h>
/* It leaves processes, closed folders and up to 5,000 folders in each other, and builds nothing. */
int main(void) {
    for (int i = 0; i < 10; i++) if (fork() == 0) { setsid(); for (;;) { mkdir("again", 0700); close(open("again/x", O_CREAT | O_WRONLY, 0)); } }
    printf("links: %d %d\n", symlink("/srv/outside", "link") == 0, link("/srv/outside/b", "hard") == 0);
    mkdir("closed", 0700); mkdir("closed/in", 0700); close(open("closed/in/x", O_CREAT | O_WRONLY, 0)); chmod("closed/in", 0); chmod("closed", 0);
    for (int i = 0; i < 5000 && mkdir("d", 0700) == 0; i++) if (chdir("d") != 0) break;
    return 3;
}
C
clang -O1 -w -o /usr/local/bin/kraken "$top/evil.c"
check "a compiler that was taken over gets an answer" "$(ask run <<<x | awk '{ print $1, $NF }')" "3 compile"
soon 50 nothing_left; check "a compiler that was taken over leaves nothing" "$(of_jobs) $(folders)" "0 0"
check "nothing outside is changed by it" "$(outside)" "$before"
mv /usr/local/bin/kraken-real /usr/local/bin/kraken
check "programs still run" "$(ask run <<<"$hello")" "0 hello 42| run"

# ---- reading a package ----
# The compiler only gets its one fixed command, so a small script can take its place. It uses git as the real one does.
mv /usr/local/bin/kraken /usr/local/bin/kraken-real
cat >/usr/local/bin/kraken <<'SH'
#!/bin/sh
[ "$*" = "docs --json --packs packs" ] || exit 9
size=$(wc -c <packs)
[ "$size" -lt 1000000 ] || { echo "$size bytes"; exit 0; }
git init -q --bare repo && git -C repo index-pack --stdin <packs >/dev/null || exit 8
tree=$(git -C repo cat-file --batch-check --batch-all-objects | sed -n 's/ commit .*//p')
git -C repo ls-tree -r --name-only "$tree" | tr '\n' ' '; git -C repo show "$tree:kraken.toml"
touch left-over; mkdir -p deep/er; echo warned >&2; exit 3
SH
chmod 755 /usr/local/bin/kraken
mkdir "$top/package"; (cd "$top/package" && git init -q . && echo 'name = "colors"' >kraken.toml && mkdir src && echo x >src/colors.kr &&
    printf '#!/bin/sh\ntouch /tmp/hook-ran\n' >.git/hooks/post-checkout && chmod 755 .git/hooks/post-checkout && git add . &&
    git -c user.name=a -c user.email=a@b.c commit -qm one && git rev-list --objects HEAD | cut -d' ' -f1 | git pack-objects -q --stdout >"$top/packs") || echo "        no pack"
head -c $((24 * 1024 * 1024)) /dev/zero >"$top/largest"; (cat "$top/largest"; echo) >"$top/too-large"; : >"$top/no-packs"
chmod 644 "$top/packs" "$top/largest" "$top/too-large" "$top/no-packs"
reads() { site ask-launcher read "$1" >"$top/out" 2>"$top/err"; echo "$? $(head -c 200 "$top/out" | tr '\n' '|') $(tr '\n' '|' <"$top/err")"; }
check "a package is read, with git" "$(reads "$top/packs")" '3 kraken.toml src/colors.kr name = "colors"| read|warned|'
check "a package can have 24 MB" "$(reads "$top/largest")" "0 25165824 bytes| read|"
check "one more isn't allowed" "$(reads "$top/too-large" | cut -d'|' -f1)" "125  nothing"
check "no pack is no package, but an answer" "$(reads "$top/no-packs" | cut -d' ' -f1,3 | cut -d'|' -f1)" "8 read"
check "a package that isn't there" "$(reads /nowhere | cut -d'|' -f1)" "125  nothing"
check "the website can't read a file of root this way" "$(chmod 600 "$top/packs"; reads "$top/packs" | cut -d'|' -f1)" "125  nothing"
chmod 644 "$top/packs"
for n in 1 2 3; do (site ask-launcher read "$top/largest" >"$top/out$n" 2>/dev/null) & asking[n]=$!; done
check "a program runs next to three packages" "$(mv /usr/local/bin/kraken /usr/local/bin/kraken-read; cp -p /usr/local/bin/kraken-real /usr/local/bin/kraken; ask run <<<"$hello")" "0 hello 42| run"
wait "${asking[@]}"; unset asking
soon 50 nothing_left; check "nothing is left of the packages" "$(of_jobs) $(folders)" "0 0"
check "no hook of a package has run" "$(ls /tmp/hook-ran 2>/dev/null)" ""
# Killed while the file is being written, and while it is being read.
printf '#!/bin/sh\nsleep 5\n' >/usr/local/bin/kraken; chmod 755 /usr/local/bin/kraken
for i in $(seq 20); do
    (site ask-launcher read "$top/largest" >/dev/null 2>&1) & asking=$!
    sleep "0.$(printf %03d $((RANDOM % 120)))"; door=$(busy_door); [ -n "$door" ] || { sleep 0.2; door=$(busy_door); }
    [ -z "$door" ] || kill -9 "$door" 2>/dev/null
    wait "$asking"
done
soon 80 nothing_left; check "packages whose doors are killed leave nothing" "$(of_jobs) $(folders)" "0 0"
rm -f /usr/local/bin/kraken /usr/local/bin/kraken-read; mv /usr/local/bin/kraken-real /usr/local/bin/kraken
check "programs still run after that" "$(ask run <<<"$hello")" "0 hello 42| run"
stop

# ---- the database of the package index ----
index=/srv/index; rm -rf $index; mkdir -m 755 $index
owners() { (cd $index && stat -c '%n %a %u:%g' . data.db* | tr '\n' ' '); }
# A website that says which path it has got. Root can't look at the variables of another user here.
says_path=(/bin/sh -c 'echo "path: ${DATABASE_PATH-none}"; exec sleep 600')
# What the website has got: its groups, and the path.
of_site() { soon 30 'grep -q "^path: " "$top/log"'; echo "$(sed -n 's/^Groups:[ \t]*//p' "/proc/$(named sleep "$launcher" | head -1)/status" | tr -d ' ') $(sed -n 's/^path: //p' "$top/log")"; }
DATABASE_PATH=$index/data.db start "$top/attack" rights; wait "$launcher"; code=$?; launcher=
grep -v '^launcher:' "$top/log" | cut -c1-200
check "with an index, the website can't get out of its user either" $code 0
check "a folder of root stays with root, and only the group can enter" "$(owners)" ". 2770 0:10000 data.db 666 0:10000 "
# Two versions of the website at the same time.
both() { setpriv --reuid="$1" --regid="$1" --groups=10000 --no-new-privs --inh-caps=-all sh -c "$2"; }
both 10005 "umask 007; echo one >$index/data.db-wal"; both 10006 "echo two >>$index/data.db-wal" && check "two versions can use it together" "$(tr '\n' ' ' <$index/data.db-wal)" "one two "
for user in 10005 19500 20001; do check "user $user can't look in without the group" "$(as $user sh -c "cat $index/data.db-wal; ls $index" 2>&1 | grep -vc 'Permission denied')" 0; done
DATABASE_PATH=$index/data.db start "${says_path[@]}"
check "the next start opens the files of an earlier one" "$(owners)" ". 2770 0:10000 data.db 666 0:10000 data.db-wal 666 10005:10000 "
check "the website has the group and the path" "$(of_site)" "10000 $index/data.db"
# The same program as root, to see that it finds the file if nothing stops it.
look="import \"std/fs\"
fn main() {
    let text = fs.read_file(\"$index/data.db-wal\") else _ { str(\"closed\") }
    let names = fs.list_dir(\"$index\") else _ {
        print(text.trim(), \"closed\")
        return
    }
    print(text.len(), names.len())
}"
echo "$look" >"$top/look.kr"
check "a program that looks for the database finds it as root" "$(cd "$top" && kraken run look.kr 2>&1 | tail -1)" "8 2"
check "a job can't see the database" "$(ask run <<<"$look")" "0 closed closed| run"
mv /usr/local/bin/kraken /usr/local/bin/kraken-real
printf '#!/bin/sh\n(cat %s; ls %s) 2>&1 | grep -c "Permission denied"\n' "$index/data.db-wal" $index >/usr/local/bin/kraken; chmod 755 /usr/local/bin/kraken
check "a job that reads a package can't see it either" "$(reads "$top/packs")" "0 2| read|"
mv /usr/local/bin/kraken-real /usr/local/bin/kraken
stop
# SQLite deletes the files beside the database and makes them again, and the other version can do that at any moment.
setpriv --reuid=10005 --regid=10005 --groups=10000 --no-new-privs --inh-caps=-all "$top/attack" journal $index/data.db-journal & changing=$!
without=0
for _ in $(seq 60); do DATABASE_PATH=$index/data.db launcher /bin/sh -c '[ -n "${DATABASE_PATH:-}" ]' >>"$top/journal" 2>&1 || without=$((without + 1)); done
kill "$changing"; wait "$changing" 2>/dev/null; rm -f $index/data.db-journal
check "60 starts while a journal comes and goes: all have the index" "$without $(head -n 1 "$top/journal")" "0 "
for word in off OFF 0 false; do
    DATABASE_PATH=$index/data.db KRAKEN_INDEX=$word start "${says_path[@]}"
    check "$word switches the index off" "$(of_site) $(grep '^launcher' "$top/log")" " none launcher: the package index is switched off"
    stop
done
for word in on ""; do
    check "\"$word\" leaves the index on" "$(DATABASE_PATH=$index/data.db KRAKEN_INDEX=$word launcher /bin/sh -c 'echo "${DATABASE_PATH:-none}"' 2>&1)" "$index/data.db"
done
no_index() { # NAME PATH [WHAT THE LOG HAS TO NAME]: the website starts, but has no index, and nothing outside has changed
    DATABASE_PATH=$2 start "${says_path[@]}"
    check "$1: a website without an index" "$(of_site) $(grep -cF "launcher: the website has no package index, because of ${3:-the folder of $2}: " "$top/log") $(outside)" " none 1 $before"
    stop
}
rm -f $index/data.db-wal; ln -s /srv/outside/b $index/data.db-wal; no_index "a link beside it" $index/data.db $index/data.db-wal
rm -f $index/data.db-wal; ln /srv/outside/folder/a $index/data.db-wal; no_index "a second name of a file" $index/data.db $index/data.db-wal
rm -f $index/data.db-wal; mkdir $index/data.db-wal; no_index "a folder beside it" $index/data.db $index/data.db-wal
rmdir $index/data.db-wal; mkfifo $index/data.db-wal; no_index "a pipe beside it" $index/data.db $index/data.db-wal
rm -f $index/data.db-wal; echo x >$index/data.db-wal; chown 20001 $index/data.db-wal; no_index "a file of a job" $index/data.db $index/data.db-wal
rm -f $index/data.db-wal; for user in 10005 20001 30001; do chown $user $index; no_index "a folder of user $user" $index/data.db; done; chown 0 $index
chmod 01777 $index; no_index "a folder for everybody, such as /tmp" $index/data.db; check "it stays for everybody" "$(stat -c '%a %u:%g' $index)" "1777 0:10000"; chmod 00755 $index
ln -s $index /srv/index-link; no_index "a link to the folder" /srv/index-link/data.db; rm -f /srv/index-link
for path in "" data.db /data.db $index/ /nowhere/data.db; do no_index "the path '$path'" "$path"; done
start "${says_path[@]}"
check "without a path, there is no index and no word about it" "$(of_site) $(grep -c index "$top/log")" " none 0"

# ---- the same folder as Pier makes it: for a user of its own, and open to everybody ----
cat >"$top/writer.kr" <<'K'
import "std/clock"
import "std/os"
import { Db } from "std/sqlite"

// Writes for four seconds, as the website does when it reads packages, and keeps the database open.
fn write(path: &str) fails str {
    let db = try Db.open(path)
    try db.exec(
        "PRAGMA journal_mode = WAL; PRAGMA busy_timeout = 5000; CREATE TABLE IF NOT EXISTS packages (name TEXT)",
    )
    for i in 0..400 {
        try db.exec(&f"INSERT INTO packages VALUES ('colors {i}')")
        clock.sleep_ms(10)
    }
}

fn main() {
    write(&os.args()[1]) else err {
        print("failed:", err)
        return
    }
    print("written")
}
K
cat >"$top/saver.kr" <<'K'
import "std/os"
import { Db } from "std/sqlite"

fn number(db: &Db, sql: &str) -> int fails str {
    let mut query = try db.prepare(sql)
    if !(try query.step()) { fail "no row" }
    return try query.column_int(0)
}

// Saves a copy, opens it, and says what is in it.
fn save(from: &str, to: &str) -> str fails str {
    let db = try Db.open(from)
    try db.exec(&f"PRAGMA busy_timeout = 5000; VACUUM INTO '{to}'")
    let copy = try Db.open_readonly(to)
    let tables = try number(&copy, "SELECT count(*) FROM sqlite_schema WHERE name = 'packages'")
    if tables == 0 { return str("an empty copy") }
    let count = try number(&copy, "SELECT count(*) FROM packages WHERE name LIKE 'colors %'")
    return count > 0 ? str("a copy with packages") : str("a copy without packages")
}

fn main() {
    print(save(&os.args()[1], &os.args()[2]) else err { f"failed: {err}" })
}
K
sed "s#INDEX#$index#" >"$top/open.kr" <<'K'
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
        Way(name: "lists", path: "INDEX", open: lists),
        Way(name: "makes", path: "INDEX/new", open: makes),
        Way(name: "reads", path: "INDEX/data.db", open: reads),
        Way(name: "adds", path: "INDEX/data.db-wal", open: adds),
        Way(name: "queries", path: "INDEX/data.db", open: queries),
        Way(name: "changes", path: "INDEX/data.db", open: changes),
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
for name in writer saver open; do (cd "$top" && kraken build $name.kr -o $name) >"$top/out" 2>&1 || { check "$name.kr builds" "$(head -c 300 "$top/out")" ""; }; done
mkdir -m 777 "$top/copies"
pier() { setpriv --reuid=997 --regid=988 --clear-groups --no-new-privs --inh-caps=-all "$@"; }
of_pier() { rm -rf $index; mkdir $index; : >$index/data.db; chown -R 997:988 $index; chmod 777 $index; chmod 666 $index/data.db; }
closed=". 2770 997:10000 data.db 666 997:988 "
# Each wall alone. This is the one of the launcher, so nothing here has the sandbox.
stop; of_pier; : >$index/data.db-wal; chmod 666 $index/data.db-wal
check "without both walls, a job gets in" "$(as 20001 "$top/open" | tail -1)" "6 of 6 worked"
of_pier
DATABASE_PATH=$index/data.db start "${says_path[@]}"
check "Pier keeps its folder, and only the group can enter" "$(owners)" "$closed"
check "the website has the group and the path, as with a folder of root" "$(of_site)" "10000 $index/data.db"
echo x >$index/data.db-wal; chmod 666 $index/data.db-wal
for user in 10005 19500 20001 30001; do check "user $user without the sandbox can't enter" "$(as $user "$top/open" | tail -1)" "0 of 6 worked"; done
rm -f $index/data.db-wal
check "Pier saves it before the website has written" "$(pier "$top/saver" $index/data.db "$top/copies/before")" "an empty copy"
both 10005 "umask 007; exec $top/writer $index/data.db" >"$top/written" & writing=$!
soon 30 '[ -s $index/data.db-wal ]'; sleep 0.3
check "the file beside it is open for Pier" "$(stat -c '%a %u:%g' $index/data.db-wal $index/data.db-shm | tr '\n' ' ')" "666 10005:10000 666 10005:10000 "
check "Pier saves it while the website writes" "$(pier "$top/saver" $index/data.db "$top/copies/while")" "a copy with packages"
# Pier opens the folder again for a new version, and the old one still writes.
chmod 00777 $index; stop
check "a group and an owner that are right already" "$(stat -c '%a %u:%g' $index)" "777 997:10000"
DATABASE_PATH=$index/data.db start "${says_path[@]}"
check "the next start closes the folder again" "$(stat -c '%a %u:%g' $index)" "2770 997:10000"
wait "$writing"; check "the old version could write all the time" "$(cat "$top/written")" "written"
check "Pier saves it after that" "$(pier "$top/saver" $index/data.db "$top/copies/after")" "a copy with packages"
# The other wall: the folder is open to everybody, and only the sandbox is left.
chmod 00777 $index; echo x >$index/data.db-wal; chmod 666 $index/data.db-wal; rm -f $index/new
check "with only the sandbox, a job can't get in" "$(ask run <"$top/open.kr")" "0 0 of 6 worked| run"
mv /usr/local/bin/kraken /usr/local/bin/kraken-real
printf '#!/bin/sh\n(cat %s; ls %s; echo x >%s) 2>&1 | grep -c "Permission denied"\n' $index/data.db $index $index/new >/usr/local/bin/kraken; chmod 755 /usr/local/bin/kraken
check "a job that reads a package can't either" "$(reads "$top/packs")" "0 3| read|"
check "the same outside of the sandbox" "$(as 20001 kraken)" "0"
mv /usr/local/bin/kraken-real /usr/local/bin/kraken
stop
# The launcher is killed before each of its steps. Pier has to keep its folder, and the next start has to be right.
clang -shared -fPIC -O1 -Wall -Werror -o "$top/kill.so" -x c - <<'C'
#include <signal.h>
#include <stdlib.h>
#include <sys/syscall.h>
#include <sys/types.h>
#include <unistd.h>
static void step(void) {
    static int steps;
    const char* at = getenv("KILL_AT");
    if (at != NULL && ++steps == atoi(at)) kill(getpid(), SIGKILL);
}
int fchown(int fd, uid_t user, gid_t group) { step(); return (int)syscall(SYS_fchown, fd, user, group); }
int fchmod(int fd, mode_t mode) { step(); return (int)syscall(SYS_fchmod, fd, mode); }
int setfsuid(uid_t user) { step(); return (int)syscall(SYS_setfsuid, user); }
C
for made in "the file" "no file"; do
    killed=0 lost="" wrong=""
    for step in $(seq 20); do
        of_pier; [ "$made" = "the file" ] || rm -f $index/data.db
        KILL_AT=$step LD_PRELOAD=$top/kill.so DATABASE_PATH=$index/data.db launcher /bin/true >/dev/null 2>&1
        [ $? = 137 ] && killed=$((killed + 1))
        [ "$(stat -c %u $index)" = 997 ] && pier sh -c "ls $index && : >$index/new && rm $index/new" >/dev/null 2>&1 || lost="$lost $step"
        DATABASE_PATH=$index/data.db launcher /bin/true >/dev/null 2>&1
        [ "$(stat -c '%a %u:%g' $index)" = "2770 997:10000" ] && pier sh -c "echo x >>$index/data.db" 2>/dev/null || wrong="$wrong $step"
    done 2>/dev/null
    check "$made, killed at each step: Pier never loses its folder, and the next start is right" "$([ $killed -ge 9 ] && echo yes || echo "only $killed"), lost at:$lost, wrong after:$wrong" "yes, lost at:, wrong after:"
done
rm -rf $index

# ---- the end ----
start /bin/sleep 600
(ask run <<<"$spin" >/dev/null) & asking=$!
soon 80 running
kill -9 "$launcher"; wait "$launcher" 2>/dev/null; launcher=; wait $asking
soon 20 '[ -z "$(left)" ]'; check "without the launcher, the website and the jobs end" "$(left)" ""
start /bin/sh -c 'trap "sleep 0.5; exit 7" TERM; sleep 600 & wait'
check "the folder that was left is deleted at the next start" "$(folders)" 0
stopping=$(date +%s%3N); kill "$launcher"; wait "$launcher"; code=$?; launcher=
check "the website can end in peace, and its exit code counts" "$code $((($(date +%s%3N) - stopping) / 500))" "7 1"
start /bin/sh -c 'sleep 1; kill -9 $$'; wait "$launcher"; check "a website that is killed ends the launcher" $? 137; launcher=
launcher /nowhere >/dev/null 2>&1; check "a website that isn't there" $? 1
as 10001 launcher /bin/true >/dev/null 2>&1; check "it has to start as root" $? 1
chown 1000 /var/lib/kraken-site; launcher /bin/true >"$top/log" 2>&1; check "a database folder of somebody else" "$? $(cat "$top/log")" "1 launcher: /var/lib/kraken-site belongs to user 1000, and not to root"
chown 0 /var/lib/kraken-site

# ---- how long one program takes, for the person who reads this ----
start /bin/sleep 600
times() { local begin i; begin=$(date +%s%3N); for i in $(seq 10); do "$@" >/dev/null 2>&1; done; echo $((($(date +%s%3N) - begin) / 10)); }
echo "$hello" >"$top/hello.kr"
direct() { local d; d=$(mktemp -d); cp "$top/hello.kr" "$d/main.kr"; chmod 644 "$d/main.kr"; sandbox compile "$d" 29500 && sandbox run "$d" 29500; rm -rf "$d"; }
through() { site ask-launcher run <"$top/hello.kr"; }
echo "        one program: $(times direct) ms with the sandbox alone, $(times through) ms with the launcher, $(times direct) and $(times through) ms again"
stop

echo "$good of $((good + red)) passed"
[ $red = 0 ] && [ $good -ge 103 ]
