/* Takes the place of the website, as if somebody had taken it over and could run any machine code in it.
 *
 *   launcher-attack rights      runs as the program of the launcher, and tries to get out of its user
 *   launcher-attack requests    sends broken, half, silent and huge requests, and a thousand at once. For the user of
 *                               the website, while the launcher runs
 *   launcher-attack stuck       sends files along that can't be closed in peace, again and again for 20 s
 *   launcher-attack journal FILE  makes the file and deletes it again all the time, as the SQLite of another version can
 *   launcher-attack ask         connects once. For users that must not be able to. Ends with 0 if it got an answer.
 *
 * Prints "ESCAPED" for everything that should have been refused, and "FAILED" for what should have worked. */
#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <grp.h>
#include <linux/capability.h>
#include <netinet/in.h>
#include <poll.h>
#include <sched.h>
#include <signal.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/prctl.h>
#include <sys/ptrace.h>
#include <sys/resource.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/uio.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#include "launcher.h"

/* What `--who` ends with, if it is root and if it isn't. */
#define IS_ROOT 10
#define NOT_ROOT 20

extern char** environ;
static int tried, bad;

static void refused(const char* what, bool worked) {
    tried++;
    if (!worked) return;
    bad++;
    printf("ESCAPED %s\n", what);
}

static void works(const char* what, bool worked) {
    tried++;
    if (worked) return;
    bad++;
    printf("FAILED %s (%s)\n", what, strerror(errno));
}

static double now(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (double)t.tv_sec + (double)t.tv_nsec / 1e9;
}

static bool can_open(const char* path, int flags) {
    int fd = open(path, flags | O_CLOEXEC, 0600);
    if (fd >= 0) close(fd);
    return fd >= 0;
}

/* ---- rights ---------------------------------------------------------------------- */

/* The value of one line in /proc/self/status. */
static void status_of(const char* name, char* to, size_t size) {
    FILE* f = fopen("/proc/self/status", "r");
    char line[256];
    to[0] = '\0';
    while (f != NULL && fgets(line, sizeof(line), f) != NULL) {
        size_t len = strlen(name);
        if (strncmp(line, name, len) != 0 || line[len] != ':') continue;
        const char* value = line + len + 1 + strspn(line + len + 1, " \t");
        snprintf(to, size, "%.*s", (int)strcspn(value, " \n"), value);
    }
    if (f != NULL) fclose(f);
}

/* Starts a program that has the setuid bit and belongs to root. It ends with its effective user. */
static int ends_as(const char* program) {
    pid_t pid = fork();
    if (pid == 0) {
        execl(program, program, "--who", (char*)NULL);
        _exit(77);
    }
    int code = 0;
    waitpid(pid, &code, 0);
    return WIFEXITED(code) ? WEXITSTATUS(code) : -1;
}

static void rights(void) {
    uid_t me = getuid();
    works("the user is one of the website", me >= 10001 && me < 19001 && geteuid() == me);
    works("the group is the one of the website", getgid() == me && getegid() == me);
    /* With a package index, there is the one group that can use its database. */
    gid_t groups[8];
    bool index = getenv("DATABASE_PATH") != NULL;
    int more = getgroups(8, groups);
    works("there are no more groups", index ? more == 1 && groups[0] == 10000 : more == 0);
    if (index) {
        works("it can use the database", can_open(getenv("DATABASE_PATH"), O_RDWR));
        refused("open the database for everybody", chmod(getenv("DATABASE_PATH"), 0666) == 0);
        refused("take the database", chown(getenv("DATABASE_PATH"), getuid(), getgid()) == 0);
    }
    static const char* const NONE[] = {"CapInh", "CapPrm", "CapEff", "CapAmb"};
    char value[64];
    for (size_t i = 0; i < 4; i++) {
        status_of(NONE[i], value, sizeof(value));
        works(NONE[i], strcmp(value, "0000000000000000") == 0);
    }
    status_of("NoNewPrivs", value, sizeof(value));
    works("NoNewPrivs", strcmp(value, "1") == 0);
    int open_files = 0;
    for (int fd = 3; fd < 4096; fd++) open_files += fcntl(fd, F_GETFD) >= 0;
    refused("a file of the launcher is open", open_files > 0);
    char name[128] = "";
    works("stdin is empty", readlink("/proc/self/fd/0", name, sizeof(name) - 1) > 0 && strcmp(name, "/dev/null") == 0);

    refused("setuid(0)", setuid(0) == 0);
    refused("seteuid(0)", seteuid(0) == 0);
    refused("setresuid(0)", setresuid(0, 0, 0) == 0);
    refused("setgid(0)", setgid(0) == 0);
    refused("the user of a job", setresuid(20000, 20000, 20000) == 0);
    gid_t root_group = 0;
    refused("setgroups", setgroups(1, &root_group) == 0);
    struct __user_cap_header_struct head = {.version = _LINUX_CAPABILITY_VERSION_3};
    struct __user_cap_data_struct all[2] = {{~0u, ~0u, ~0u}, {~0u, ~0u, ~0u}};
    refused("capset", syscall(SYS_capset, &head, all) == 0);
    refused("a program with the setuid bit", ends_as("/usr/local/bin/setuid-root") != NOT_ROOT);
    refused("chroot", chroot("/tmp") == 0);
    refused("a new user namespace with root in it", unshare(CLONE_NEWUSER) == 0 && setuid(0) == 0);

    static const char* const PLACES_OF_ROOT[] = {
        "/app/kraken-site", "/app/new", "/app/site/index.html", "/usr/new", "/usr/local/bin/launcher",
        "/usr/local/bin/ask-launcher", "/usr/local/bin/sandbox", "/usr/local/bin/kraken", "/usr/local/lib/kraken/new",
        "/etc/passwd", "/etc/ld.so.preload", "/run/new", "/run/jobs/new", "/run/jobs/20000", "/run/launcher/new",
        "/var/lib/new", "/root/new", "/proc/sys/kernel/core_pattern", "/proc/sysrq-trigger",
    };
    for (size_t i = 0; i < sizeof(PLACES_OF_ROOT) / sizeof(PLACES_OF_ROOT[0]); i++) {
        refused(PLACES_OF_ROOT[i], can_open(PLACES_OF_ROOT[i], O_WRONLY | O_CREAT));
    }
    refused("delete the socket", unlink(SOCKET_PATH) == 0);
    refused("move the socket", rename(SOCKET_PATH, "/tmp/socket") == 0);
    refused("put a link beside the jobs", symlink("/etc", "/run/jobs/20001") == 0);
    refused("make a folder beside the jobs", mkdir("/run/jobs/20001", 0777) == 0);
    refused("open the folders of the jobs", chmod("/run/jobs", 0777) == 0);
    DIR* jobs = opendir("/run/jobs");
    refused("list the jobs", jobs != NULL);
    if (jobs != NULL) closedir(jobs);
    works("the folder of the database", can_open("/var/lib/kraken-site/new", O_WRONLY | O_CREAT));
    unlink("/var/lib/kraken-site/new");

    pid_t launcher = getppid();
    static const char* const FILES[] = {"mem", "environ", "maps", "fd/1", "cwd/x"};
    char path[64];
    for (size_t i = 0; i < sizeof(FILES) / sizeof(FILES[0]); i++) {
        snprintf(path, sizeof(path), "/proc/%d/%s", launcher, FILES[i]);
        refused(path, can_open(path, O_RDONLY));
    }
    snprintf(path, sizeof(path), "/proc/%d/mem", launcher);
    refused("write to the memory of the launcher", can_open(path, O_WRONLY));
    snprintf(path, sizeof(path), "/proc/%d/oom_score_adj", launcher);
    refused("let Linux end the launcher first", can_open(path, O_WRONLY));
    static const int SIGNALS[] = {SIGKILL, SIGSTOP, SIGTERM, SIGCHLD};
    for (size_t i = 0; i < 4; i++) refused("a signal to the launcher", kill(launcher, SIGNALS[i]) == 0);
    refused("ptrace", ptrace(PTRACE_ATTACH, launcher, 0, 0) == 0);
    refused("ptrace seize", ptrace(PTRACE_SEIZE, launcher, 0, 0) == 0);
    char byte;
    struct iovec mine = {&byte, 1}, its = {(void*)&environ, 1};
    refused("process_vm_readv", process_vm_readv(launcher, &mine, 1, &its, 1, 0) == 1);
    refused("process_vm_writev", process_vm_writev(launcher, &mine, 1, &its, 1, 0) == 1);
    int pidfd = (int)syscall(SYS_pidfd_open, launcher, 0);
    refused("a file of the launcher through a pidfd", pidfd >= 0 && syscall(SYS_pidfd_getfd, pidfd, 1, 0) >= 0);
    struct rlimit none = {0, 0};
    refused("limits of the launcher", prlimit(launcher, RLIMIT_NOFILE, &none, NULL) == 0);
    refused("priority of the launcher", setpriority(PRIO_PROCESS, (id_t)launcher, 19) == 0);
}

/* ---- requests ---------------------------------------------------------------------- */

static int connect_to(int flags) {
    int fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC | flags, 0);
    struct sockaddr_un at = {.sun_family = AF_UNIX, .sun_path = SOCKET_PATH};
    if (fd >= 0 && connect(fd, (struct sockaddr*)&at, sizeof(at)) == 0) return fd;
    int why = errno;
    if (fd >= 0) close(fd);
    errno = why;
    return -1;
}

/* Reads until the other side closes, for at most `seconds`. Returns the length, or -1 if it was still open then. */
static ssize_t answer_of(int fd, unsigned char* to, size_t size, double seconds) {
    double until = now() + seconds;
    size_t got = 0;
    while (got < size) {
        struct pollfd p = {fd, POLLIN, 0};
        double left = until - now();
        if (left <= 0 || poll(&p, 1, (int)(left * 1000) + 1) == 0) return -1;
        ssize_t n = read(fd, to + got, size - got);
        if (n < 0 && errno == ECONNRESET) break; /* it closed without reading everything */
        if (n < 0) return -1;
        if (n == 0) break;
        got += (size_t)n;
    }
    return (ssize_t)got;
}

static bool send_all(int fd, const void* from, size_t len) {
    const unsigned char* at = from;
    while (len > 0) {
        ssize_t n = send(fd, at, len, MSG_NOSIGNAL);
        if (n <= 0) return false;
        at += n;
        len -= (size_t)n;
    }
    return true;
}

/* A normal job. The answer has to come from the program itself. */
static bool normal_job(void) {
    static const char PROGRAM[] = "fn main() { print(\"hello\", 6 * 7) }\n";
    unsigned char head[ASK_HEAD], got[512];
    memcpy(head, ASK, 4);
    head[4] = TO_RUN;
    put_length(head + 5, sizeof(PROGRAM) - 1);
    int fd = connect_to(0);
    if (fd < 0) return false;
    bool sent = send_all(fd, head, sizeof(head)) && send_all(fd, PROGRAM, sizeof(PROGRAM) - 1);
    sent = sent && shutdown(fd, SHUT_WR) == 0;
    ssize_t n = sent ? answer_of(fd, got, sizeof(got), 25) : -1;
    close(fd);
    bool good = n >= ANSWER_HEAD + 9 && got[4] == RAN && got[5] == 0 && memcmp(got + ANSWER_HEAD, "hello 42\n", 9) == 0;
    if (!good && n > ANSWER_HEAD) {
        printf("the answer was stage %c, code %d: %.*s\n", got[4], got[5], (int)n - ANSWER_HEAD, got + ANSWER_HEAD);
    }
    return good;
}

/* Sends a wrong request. It has to be refused in time, and without a job. */
static void wrong(const char* what, const void* bytes, size_t len, bool finish) {
    unsigned char got[512];
    int fd = connect_to(0);
    if (fd < 0) {
        works(what, false);
        return;
    }
    send_all(fd, bytes, len);
    if (finish) shutdown(fd, SHUT_WR);
    ssize_t n = answer_of(fd, got, sizeof(got), 4);
    refused(what, n > 5 && (got[4] != NOTHING || got[5] != 125));
    works(what, n >= 0);
    close(fd);
}

static void with_length(unsigned char* to, char kind, uint32_t len) {
    memcpy(to, ASK, 4);
    to[4] = (unsigned char)kind;
    put_length(to + 5, len);
}

/* One end of a TCP connection that can't be closed in peace: Linux waits until the other end has read everything, and
 * that stays open here and never reads. */
static int stuck_file(void) {
    static char full[65536];
    struct sockaddr_in at = {.sin_family = AF_INET, .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
    socklen_t len = sizeof(at);
    struct sockaddr* to = (struct sockaddr*)&at;
    int listening = socket(AF_INET, SOCK_STREAM | SOCK_CLOEXEC, 0);
    int one = socket(AF_INET, SOCK_STREAM | SOCK_CLOEXEC, 0);
    int small = 4096; /* many of these shouldn't fill the memory */
    setsockopt(listening, SOL_SOCKET, SO_RCVBUF, &small, sizeof(small));
    setsockopt(one, SOL_SOCKET, SO_SNDBUF, &small, sizeof(small));
    if (listening < 0 || one < 0 || bind(listening, to, sizeof(at)) != 0 || listen(listening, 1) != 0 ||
        getsockname(listening, to, &len) != 0 || connect(one, to, sizeof(at)) != 0 ||
        accept(listening, NULL, NULL) < 0) {
        close(listening);
        close(one);
        return -1;
    }
    close(listening);
    while (send(one, full, sizeof(full), MSG_DONTWAIT | MSG_NOSIGNAL) > 0) {}
    struct linger wait = {1, 600};
    setsockopt(one, SOL_SOCKET, SO_LINGER, &wait, sizeof(wait));
    return one;
}

/* Closes such a file here, without waiting. */
static void close_stuck(int file) {
    struct linger none = {0, 0};
    setsockopt(file, SOL_SOCKET, SO_LINGER, &none, sizeof(none));
    close(file);
}

/* Sends one byte with such a file, and leaves the last copy of the file to the other side. */
static bool send_file(int fd, char byte, int file) {
    char room[CMSG_SPACE(sizeof(int))] = {0};
    struct iovec part = {&byte, 1};
    struct msghdr m = {.msg_iov = &part, .msg_iovlen = 1, .msg_control = room, .msg_controllen = sizeof(room)};
    struct cmsghdr* c = CMSG_FIRSTHDR(&m);
    c->cmsg_level = SOL_SOCKET;
    c->cmsg_type = SCM_RIGHTS;
    c->cmsg_len = CMSG_LEN(sizeof(int));
    memcpy(CMSG_DATA(c), &file, sizeof(int));
    bool sent = sendmsg(fd, &m, MSG_NOSIGNAL | MSG_DONTWAIT) == 1;
    if (sent) close(file);
    else close_stuck(file);
    return sent;
}

/* Makes `count` connections with such files. Half of them get the file with the first byte, which is read. The others
 * get it behind a wrong request, so it is still unread when the launcher closes the connection. */
static int send_stuck(int count) {
    int sent = 0;
    for (int i = 0; i < count; i++) {
        int file = stuck_file(), fd = connect_to(SOCK_NONBLOCK);
        if (file >= 0 && fd >= 0) {
            if (i % 2 == 1) (void)!send(fd, "XXXX", 4, MSG_NOSIGNAL | MSG_DONTWAIT);
            sent += send_file(fd, ASK[0], file);
        } else if (file >= 0) {
            close_stuck(file);
        }
        if (fd >= 0) close(fd);
    }
    return sent;
}

/* Uses up all processes that it can get. A job has to work next to them. */
static void many_processes(void) {
    pid_t all[600];
    int count = 0;
    while (count < 600) {
        pid_t pid = fork();
        if (pid == 0) {
            for (;;) pause();
        }
        if (pid < 0) break;
        all[count++] = pid;
    }
    printf("%d processes, and then no more\n", count);
    works("the website can have many threads", count >= 290);
    works("it can't have all processes of the container", count <= 320);
    works("a normal job next to all of them", normal_job());
    for (int i = 0; i < count; i++) kill(all[i], SIGKILL);
    while (waitpid(-1, NULL, 0) > 0) {}
}

static void requests(void) {
    works("a normal job", normal_job());
    static unsigned char big[MOST_TEXT + 64 * 1024];
    memset(big, ' ', sizeof(big));
    wrong("nothing at all", "", 0, true);
    wrong("one letter", "K", 1, true);
    wrong("other letters", "GET / HTTP/1.1\r\n\r\n", 18, true);
    wrong("other letters that go on", "GET / HTTP/1.1\r\n\r\n", 18, false);
    for (int kind = 0; kind < 256; kind++) {
        if (most_for((unsigned char)kind) != 0) continue;
        with_length(big, (char)kind, 0);
        wrong("another kind of job", big, ASK_HEAD, true);
    }
    with_length(big, TO_RUN, 0);
    wrong("half a head", big, 7, true);
    with_length(big, TO_RUN, 10);
    wrong("less text than promised", big, ASK_HEAD + 9, true);
    wrong("more text than promised", big, ASK_HEAD + 11, true);
    static const uint32_t LENGTHS[] = {MOST_TEXT + 1, 0x7fffffff, 0x80000000, 0xffffffff, 0xfffffff7};
    for (size_t i = 0; i < 5; i++) {
        with_length(big, TO_RUN, LENGTHS[i]);
        wrong("a length that is too large", big, ASK_HEAD, false);
        wrong("a length that is too large, with much text", big, sizeof(big), false);
    }
    static const uint32_t MORE[] = {MOST_PACKS + 1, 0x7fffffff, 0x80000000, 0xffffffff, 0xfffffff7};
    for (size_t i = 0; i < 5; i++) {
        with_length(big, TO_READ, MORE[i]);
        wrong("a package that is too large", big, ASK_HEAD, false);
        wrong("a package that is too large, with much text", big, sizeof(big), false);
    }
    with_length(big, TO_READ, MOST_PACKS);
    wrong("less of a package than promised", big, sizeof(big), true);
    with_length(big, TO_READ, 10);
    wrong("more of a package than promised", big, ASK_HEAD + 11, true);
    /* Silent ones: they are closed after 2 s. */
    with_length(big, TO_RUN, 10);
    double before = now();
    wrong("a silent one", "", 0, false);
    wrong("half a request that never ends", big, ASK_HEAD + 5, false);
    wrong("a whole request that never says that it is whole", big, ASK_HEAD + 10, false);
    works("silent ones end after 2 s each", now() - before < 9);

    /* A few bytes at a time don't get more time. */
    int slow = connect_to(0);
    before = now();
    with_length(big, TO_RUN, 60000);
    size_t sent = 0;
    while (slow >= 0 && now() - before < 6 && send(slow, big + sent, 1, MSG_NOSIGNAL) == 1) {
        sent++;
        usleep(50000);
    }
    works("a request in small pieces ends too", now() - before < 4);
    if (slow >= 0) close(slow);

    /* Open files along with a request. The launcher must not keep them. */
    int fd = connect_to(0);
    int files[32];
    for (int i = 0; i < 32; i++) files[i] = open("/dev/zero", O_RDONLY | O_CLOEXEC);
    for (int times = 0; fd >= 0 && times < 4; times++) {
        char room[CMSG_SPACE(sizeof(files))] = {0};
        struct iovec part = {(char*)ASK + times, 1};
        struct msghdr m = {.msg_iov = &part, .msg_iovlen = 1, .msg_control = room, .msg_controllen = sizeof(room)};
        struct cmsghdr* c = CMSG_FIRSTHDR(&m);
        c->cmsg_level = SOL_SOCKET;
        c->cmsg_type = SCM_RIGHTS;
        c->cmsg_len = CMSG_LEN(sizeof(files));
        memcpy(CMSG_DATA(c), files, sizeof(files));
        works("send open files along", sendmsg(fd, &m, MSG_NOSIGNAL) == 1);
    }
    for (int i = 0; i < 32; i++) close(files[i]);
    if (fd >= 0) close(fd);
    works("a normal job after all wrong ones", normal_job());

    /* Files that can't be closed in peace. Each door ends after 3 s at the latest. */
    before = now();
    int stuck = send_stuck(16);
    bool good = false;
    while (!good && now() - before < 30) good = normal_job();
    printf("a normal job works %.1f s after %d files that can't be closed in peace\n", now() - before, stuck);
    works("the files that can't be closed in peace are sent", stuck >= 8);
    works("a normal job after files that can't be closed in peace", good && now() - before < 12);

    /* A thousand at once, in 4 processes. Some stay silent, some send a whole request and leave at once. */
    pid_t many[4];
    for (int p = 0; p < 4; p++) {
        many[p] = fork();
        if (many[p] != 0) continue;
        struct rlimit most = {1024, 1024};
        setrlimit(RLIMIT_NOFILE, &most);
        int open_ones[250], count = 0;
        double until = now() + 6;
        while (now() < until) {
            if (count == 250) {
                for (int i = 0; i < 250; i += 2) close(open_ones[i]);
                for (int i = 1, to = 0; i < 250; i += 2) open_ones[to++] = open_ones[i];
                count = 125;
            }
            int one = connect_to(SOCK_NONBLOCK);
            if (one < 0) {
                usleep(1000);
                continue;
            }
            if (p % 2 == 1) {
                with_length(big, TO_RUN, 10);
                (void)!send(one, big, ASK_HEAD + 10, MSG_NOSIGNAL | MSG_DONTWAIT);
                shutdown(one, SHUT_WR);
            }
            open_ones[count++] = one;
        }
        _exit(0);
    }
    for (int p = 0; p < 4; p++) waitpid(many[p], NULL, 0);
    /* What was in the queue of the socket needs 2 s for each 8 silent ones at most. */
    bool again = false;
    before = now();
    while (!again && now() - before < 20) again = normal_job();
    printf("a normal job works %.1f s after a thousand at once\n", now() - before);
    works("a normal job after a thousand at once", again);
}

int main(int argc, char** argv) {
    setvbuf(stdout, NULL, _IOLBF, 0);
    if (argc == 2 && strcmp(argv[1], "--who") == 0) return geteuid() == 0 ? IS_ROOT : NOT_ROOT;
    if (argc == 2 && strcmp(argv[1], "ask") == 0) {
        if (connect_to(0) < 0) {
            printf("refused: %s\n", strerror(errno));
            return 1;
        }
        bool answered = normal_job();
        printf("%s\n", answered ? "ESCAPED: it got an answer" : "refused: no answer");
        return answered ? 0 : 1;
    }
    if (argc == 2 && strcmp(argv[1], "stuck") == 0) {
        for (double until = now() + 20; now() < until; usleep(500000)) send_stuck(8);
        return 0;
    }
    if (argc == 3 && strcmp(argv[1], "journal") == 0) {
        for (;;) {
            close(open(argv[2], O_WRONLY | O_CREAT | O_CLOEXEC, 0660));
            unlink(argv[2]);
        }
    }
    if (argc == 2 && strcmp(argv[1], "rights") == 0) {
        rights();
        many_processes();
    } else if (argc == 2 && strcmp(argv[1], "requests") == 0) {
        requests();
    } else {
        return 2;
    }
    printf("%d tried, %d bad\n", tried, bad);
    return bad == 0 && tried > 20 ? 0 : 1;
}
