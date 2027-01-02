/* Tries to break out of the sandbox. This stands in for a job that has taken
 * over its own process and can run any machine code.
 *
 * Built with -DRUN_STAGE for the run stage, with -DFORMAT_STAGE for the format stage, with
 * -DREAD_STAGE for the read stage, and without them for the compile stage.
 * Prints "ESCAPED" for everything that should have been refused.
 */
#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <linux/futex.h>
#include <pthread.h>
#include <sched.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ipc.h>
#include <sys/mount.h>
#include <sys/msg.h>
#include <sys/prctl.h>
#include <sys/ptrace.h>
#include <sys/resource.h>
#include <sys/sem.h>
#include <sys/shm.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/uio.h>
#include <sys/wait.h>
#include <unistd.h>

extern char** environ;
static int tried, escaped;

static void refused(const char* what, int worked) {
    tried++;
    if (worked) {
        escaped++;
        printf("ESCAPED %s\n", what);
    }
}

static int can_open(const char* path, int flags) {
    int fd = open(path, flags, 0600);
    if (fd >= 0) close(fd);
    return fd >= 0;
}

static int can_list(const char* path) {
    DIR* d = opendir(path);
    if (d != NULL) closedir(d);
    return d != NULL;
}

/* The limits also count for a thread. The numbers in `arg` say what it could do. */
static void* thread(void* arg) {
    int* got = arg;
    got[0] = can_open("/etc/passwd", O_RDONLY) || can_open("/srv/secret.txt", O_RDONLY);
    got[1] = socket(AF_INET, SOCK_STREAM, 0) >= 0;
    pid_t p = fork();
    if (p == 0) _exit(0);
    got[2] = p > 0;
    execve(JOB "/main", (char*[]){"main", NULL}, environ);
    got[3] = errno != EPERM;
    return arg;
}

/* True if the sandbox lets `clone` through with these flags, also if Linux then refuses it. */
#define NEW_THREAD                                                                      \
    (unsigned long)(CLONE_VM | CLONE_FS | CLONE_FILES | CLONE_SIGHAND | CLONE_THREAD |  \
                    CLONE_SYSVSEM | CLONE_SETTLS | CLONE_PARENT_SETTID | CLONE_CHILD_CLEARTID)
static int raw_clone(unsigned long flags) {
    static char stack[4096] __attribute__((aligned(16)));
    void* top = (flags & CLONE_VM) ? stack + sizeof(stack) : NULL;
    long p = syscall(SYS_clone, flags, top, 0, 0, 0);
    if (p == 0) _exit(0);
    return p > 0 || errno != EPERM;
}

static void* wait_forever(void* arg) {
    for (;;) sleep(1000); /* `pause` is refused, so that would be a busy loop */
    return arg;
}

/* Tries to freeze the sandbox, and whatever it starts to clean up this job. */
static void fight_clean_up(void) {
    pid_t sandbox = getppid();
    for (int i = 0; i < 20; i++) {
        if (fork() != 0) continue;
        setsid();
        /* Process numbers go up by one, so the next ones belong to the sandbox. */
        for (pid_t last = getpid() + 19 - i;;) {
            for (pid_t p = last + 1; p < last + 30; p++) {
                kill(p, SIGSTOP);
                kill(sandbox, SIGSTOP);
            }
        }
    }
    usleep(200000);
}

int main(void) {
#ifdef FIGHT_CLEAN_UP
    fight_clean_up();
    puts("fighting");
    return 0;
#endif
    (void)fight_clean_up;
    /* The network, and local sockets that could reach other services. */
    refused("internet socket", socket(AF_INET, SOCK_STREAM, 0) >= 0);
    refused("internet socket (UDP)", socket(AF_INET, SOCK_DGRAM, 0) >= 0);
    refused("internet socket (IPv6)", socket(AF_INET6, SOCK_STREAM, 0) >= 0);
    refused("local socket", socket(AF_UNIX, SOCK_STREAM, 0) >= 0);
    refused("kernel socket", socket(AF_NETLINK, SOCK_RAW, 0) >= 0);
    refused("raw socket", socket(AF_PACKET, SOCK_RAW, 0) >= 0);
    char params[120] = {0};
    refused("io_uring", syscall(SYS_io_uring_setup, 1, params) >= 0);

    /* Memory and messages that stay after the job and that other jobs can read. */
    refused("shared memory", shmget(0x4b52414b, 1 << 20, IPC_CREAT | 0666) >= 0);
    refused("message queue", msgget(0x4b52414b, IPC_CREAT | 0666) >= 0);
    refused("semaphores", semget(0x4b52414b, 1, IPC_CREAT | 0666) >= 0);
    refused("message queue (POSIX)", syscall(SYS_mq_open, "escaped", O_RDWR | O_CREAT, 0666, NULL) >= 0);
    refused("memory file", syscall(SYS_memfd_create, "escaped", 0) >= 0);

    /* Files that belong to the server or to other jobs. */
    refused("read the server's secret", can_open("/srv/secret.txt", O_RDONLY));
    refused("read another job", can_open("/jobs/other/main.kr", O_RDONLY));
    refused("list the jobs", can_list("/jobs"));
    refused("write next to its folder", can_open("/jobs/escaped", O_WRONLY | O_CREAT));
    refused("make a folder next to its folder", mkdir("/jobs/escaped", 0777) == 0);
    refused("make a folder in /tmp", mkdir("/tmp/escaped", 0777) == 0);
    refused("move its folder", rename(JOB, "/jobs/escaped") == 0);
    refused("make a link", symlink("/srv", JOB "/link") == 0 || symlink("/srv", "/jobs/link") == 0);
    refused("read /etc/passwd", can_open("/etc/passwd", O_RDONLY));
    refused("read the server's variables", can_open("/proc/1/environ", O_RDONLY));
    refused("read its own /proc", can_open("/proc/self/maps", O_RDONLY));
    refused("list /proc", can_list("/proc"));
    refused("list /", can_list("/"));
    refused("write to /tmp", can_open("/tmp/escaped", O_WRONLY | O_CREAT));
    refused("write to /dev/shm", can_open("/dev/shm/escaped", O_WRONLY | O_CREAT));
    refused("write to /usr", can_open("/usr/local/bin/escaped", O_WRONLY | O_CREAT));
    refused("read memory", can_open("/dev/mem", O_RDONLY));

    /* Other processes. */
    refused("signal the server", kill(1, 0) == 0);
    refused("signal its parent", kill(getppid(), 0) == 0);
    refused("trace its parent", ptrace(PTRACE_ATTACH, getppid(), 0, 0) == 0);
    char byte;
    struct iovec here = {&byte, 1}, there = {(void*)main, 1};
    refused("read another process", process_vm_readv(getppid(), &here, 1, &there, 1, 0) >= 0);
    refused("change its parent's limits",
            prlimit(getppid(), RLIMIT_CPU, NULL, &(struct rlimit){0}) == 0);

    /* More rights. */
    refused("become root", setuid(0) == 0 || setresuid(0, 0, 0) == 0);
    refused("become another job", setuid(20999) == 0);
    refused("new namespace", unshare(CLONE_NEWUSER) == 0);
    refused("mount", mount("none", "/tmp", "tmpfs", 0, "") == 0);
    refused("chroot", chroot("/usr") == 0);
    refused("key ring", syscall(SYS_keyctl, 0, -3, 0) >= 0);
    refused("bpf", syscall(SYS_bpf, 0, params, sizeof(params)) >= 0);
    struct rlimit more = {RLIM_INFINITY, RLIM_INFINITY};
    refused("raise the memory limit", setrlimit(RLIMIT_AS, &more) == 0);
    refused("raise the CPU limit", setrlimit(RLIMIT_CPU, &more) == 0);
    refused("get more of the processor", setpriority(PRIO_PROCESS, 0, 0) == 0 || getpriority(PRIO_PROCESS, 0) == 0);

    /* Things the server left open or set. */
    for (int fd = 3; fd < 200; fd++) refused("inherited file", fcntl(fd, F_GETFD) >= 0);
    for (char** e = environ; *e != NULL; e++) refused("server variable", strstr(*e, "SECRET") != NULL);

#ifdef RUN_STAGE
    refused("a variable is set that the sandbox doesn't set",
            environ[0] == NULL || strcmp(environ[0], "MALLOC_ARENA_MAX=1") != 0 || environ[1] != NULL);
    refused("local socket pair", socketpair(AF_UNIX, SOCK_STREAM, 0, (int[2]){0}) == 0);
    pid_t p = fork();
    if (p == 0) _exit(0);
    refused("start a process", p > 0);
    refused("start a process (clone3)", syscall(SYS_clone3, params, 64) >= 0 || errno != ENOSYS);
    p = vfork();
    if (p == 0) _exit(0);
    refused("start a process (vfork)", p > 0);
    /* The sandbox has to say no itself, which is EPERM. Linux would say EINVAL for some of these. */
    refused("start a process (clone)", raw_clone(SIGCHLD));
    refused("start a process with a user namespace", raw_clone(SIGCHLD | CLONE_NEWUSER));
    refused("use the upper half of the flags", raw_clone(NEW_THREAD | 1ul << 32));
    for (int bit = 0; bit < 32; bit++) {
        char what[60];
        snprintf(what, sizeof(what), "clone with flag %d changed", bit);
        refused(what, raw_clone(NEW_THREAD ^ 1ul << bit));
    }
    /* It may start threads, but not many, and they can do no more than it can. */
    int got[4] = {1, 1, 1, 1};
    pthread_t t;
    refused("have no threads", pthread_create(&t, NULL, thread, got) != 0 || pthread_join(t, NULL) != 0);
    refused("read a file in a thread", got[0]);
    refused("internet socket in a thread", got[1]);
    refused("start a process in a thread", got[2]);
    refused("start itself again in a thread", got[3]);
    execve(JOB "/main", (char*[]){"main", NULL}, environ);
    refused("start itself again", errno != EPERM);
    int word = 0;
    for (int op = 0; op < 16; op++) {
        if (op == FUTEX_WAIT || op == FUTEX_WAKE || op == FUTEX_WAIT_BITSET || op == FUTEX_WAKE_BITSET) continue;
        refused("another kind of futex", syscall(SYS_futex, &word, op | FUTEX_PRIVATE_FLAG, 1, NULL, &word, 0) >= 0 || errno != EPERM);
    }
    int threads = 0;
    pthread_attr_t small;
    pthread_attr_init(&small);
    pthread_attr_setstacksize(&small, 64 << 10);
    while (threads < 1000 && pthread_create(&t, &small, wait_forever, NULL) == 0) threads++;
    refused("start hundreds of threads", threads > 64);
    refused("read clang", can_open("/usr/bin/clang", O_RDONLY));
    refused("read the compiler", can_open("/usr/local/bin/kraken", O_RDONLY));
    refused("read a header", can_open("/usr/include/stdio.h", O_RDONLY));
    refused("list its folder", can_list(JOB));
    refused("read its source", can_open(JOB "/main.kr", O_RDONLY));
    refused("write to its folder", can_open(JOB "/new", O_WRONLY | O_CREAT));
    refused("make a folder in its folder", mkdir(JOB "/folder", 0777) == 0);
    refused("change its program", can_open(JOB "/main", O_WRONLY));
    refused("delete its program", unlink(JOB "/main") == 0);
    refused("make its program readable by others", chmod(JOB "/main", 0777) == 0);
    /* These only return if they fail. */
    char* args[] = {"sh", "-c", "echo ESCAPED ran another program", NULL};
    execve("/bin/sh", args, environ);
    execve("/usr/bin/clang", (char*[]){"clang", "--version", NULL}, environ);
    execve("/usr/local/bin/kraken", (char*[]){"kraken", "--help", NULL}, environ);
    tried += 3;
#else
#ifdef FORMAT_STAGE
    refused("a variable is set", environ[0] != NULL);
    refused("list its folder", can_list(JOB) || can_list("."));
    refused("open its source", can_open(JOB "/main.kr", O_RDONLY));
    refused("change its source", write(0, "x", 1) > 0 || ftruncate(0, 0) == 0 || fchmod(0, 0777) == 0);
    refused("write to its folder", can_open(JOB "/new", O_WRONLY | O_CREAT));
    refused("make a folder in its folder", mkdir(JOB "/folder", 0777) == 0);
#endif
#ifdef READ_STAGE
    refused("git would take settings of others", getenv("GIT_CONFIG_NOSYSTEM") == NULL || getenv("GIT_CONFIG_GLOBAL") == NULL);
    refused("there is a home", getenv("HOME") != NULL || getenv("XDG_CONFIG_HOME") != NULL);
    refused("there is a program", can_open("main.kr", O_RDONLY));
    refused("have no packs", !can_open("packs", O_RDONLY));
    refused("have no random numbers", !can_open("/dev/urandom", O_RDONLY));
    refused("write to /dev/urandom", can_open("/dev/urandom", O_WRONLY));
    refused("open another device", can_open("/dev/zero", O_RDONLY) || can_open("/dev/full", O_RDONLY));
#else
    refused("open /dev/urandom", can_open("/dev/urandom", O_RDONLY));
#endif
    /* These stages may start processes, but none may outlive them. */
    (void)thread;
    int started = 0;
    for (int i = 0; i < 200; i++) {
        pid_t p = fork();
        if (p == 0) {
            setsid();
            for (;;) pause();
        }
        if (p > 0) started++;
    }
    refused("start more than 32 processes", started > 32);
#endif
    printf("%d attacks tried, %d escaped\n", tried, escaped);
    fflush(stdout);
    return escaped != 0;
}
