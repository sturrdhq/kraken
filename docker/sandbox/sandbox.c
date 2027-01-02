/* Runs one stage of a playground job with tight limits.
 *
 *   sandbox compile DIR UID    turn DIR/main.kr into DIR/main
 *   sandbox run DIR UID        run DIR/main
 *   sandbox format DIR UID     print DIR/main.kr, formatted
 *   sandbox read DIR UID       describe the package in DIR/packs as JSON, for the package index
 *
 * It is made for a normal Pier app container, where namespaces and nested
 * cgroups are blocked. It uses what still works there:
 *
 *   - a separate user for each job (so it has to start as root)
 *   - Landlock, which limits the files a process can open
 *   - seccomp, which limits the system calls a process can make
 *   - resource limits, a time limit and an output limit
 *
 * If any of these cannot be set up, nothing runs.
 *
 * DIR has to be directly inside TMPDIR, or inside /tmp if there is no TMPDIR. The
 * compile and the read stage give a new folder to the job's user. See `take_folder`.
 *
 * Give every job that runs at the same time its own UID, from 20000 to 29999.
 * Everything that runs as that user is killed at the end. UID + 10000 is used
 * for the clean-up, so nothing else may run as that user either.
 *
 * Exit codes: the program's own code, 128 + N if signal N ended it, 124 for the
 * time limit, 123 for the output limit, 125 if the sandbox could not start.
 */
#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <grp.h>
#include <linux/audit.h>
#include <linux/filter.h>
#include <linux/futex.h>
#include <linux/landlock.h>
#include <linux/openat2.h>
#include <linux/seccomp.h>
#include <poll.h>
#include <sched.h>
#include <signal.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/prctl.h>
#include <sys/random.h>
#include <sys/resource.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#define MIB (1024ull * 1024ull)

typedef struct Limits {
    int seconds;      /* real time */
    rlim_t cpu;       /* seconds of processor time, for each process, see `look` */
    rlim_t memory;    /* address space, for each process */
    rlim_t processes; /* processes and threads of this user, 0 for no limit */
    rlim_t file_size;
    rlim_t open_files;
    size_t output; /* stdout and stderr together */
} Limits;

/* Linux counts a user's processes on the whole machine, so a second container
 * that uses the same UIDs adds to the count. The run stage can only start threads.
 * Each task and thread of Kraken has 8 MiB of address space for its stack, and only
 * uses the memory that it touches. Two jobs together still fit into 1 GiB. */
static const Limits COMPILE = {10, 8, 1024 * MIB, 32, 32 * MIB, 128, 64 * 1024};
static const Limits RUN = {5, 3, 384 * MIB, 64, 0, 16, 256 * 1024};
/* The formatted code can be larger than the code, because of the spaces in front of the lines. */
static const Limits FORMAT = {5, 3, 1024 * MIB, 32, 0, 16, 1024 * 1024};
/* git writes each pack once more, and the files of a package come out of it. */
static const Limits READ = {10, 8, 1024 * MIB, 32, 32 * MIB, 128, 1024 * 1024};

typedef enum Stage { TO_COMPILE, TO_RUN, TO_FORMAT, TO_READ } Stage;

/* The only file in the new folder of a job. */
static const char* source_of(Stage stage) { return stage == TO_READ ? "packs" : "main.kr"; }

static int status_fd = -1; /* the child reports a failed setup here */

static _Noreturn void child_fail(const char* what) {
    dprintf(status_fd, "%s: %s", what, strerror(errno));
    _exit(125);
}

/* ---- Landlock: which files can be opened ---------------------------------- */

#define READ_FILE LANDLOCK_ACCESS_FS_READ_FILE
#define READ_TREE (LANDLOCK_ACCESS_FS_READ_FILE | LANDLOCK_ACCESS_FS_READ_DIR)
#define EXECUTE LANDLOCK_ACCESS_FS_EXECUTE

static uint64_t handled_fs;

static void allow(int rules, const char* path, uint64_t access, bool required) {
    struct landlock_path_beneath_attr attr = {.allowed_access = access & handled_fs};
    attr.parent_fd = open(path, O_PATH | O_CLOEXEC);
    if (attr.parent_fd < 0) {
        if (required) child_fail(path);
        return;
    }
    if (syscall(SYS_landlock_add_rule, rules, LANDLOCK_RULE_PATH_BENEATH, &attr, 0) != 0) {
        child_fail(path);
    }
    close(attr.parent_fd);
}

static void limit_files(Stage stage, const char* dir) {
    long abi = syscall(SYS_landlock_create_ruleset, NULL, 0, LANDLOCK_CREATE_RULESET_VERSION);
    if (abi < 1) child_fail("Landlock is not available");
#ifdef MAX_LANDLOCK
    /* The tests use this to act like an older Linux. */
    if (abi > MAX_LANDLOCK) abi = MAX_LANDLOCK;
#endif

    /* Everything the running kernel can limit is refused unless allowed below. */
    handled_fs = (LANDLOCK_ACCESS_FS_MAKE_SYM << 1) - 1;
    if (abi >= 2) handled_fs |= LANDLOCK_ACCESS_FS_REFER;
    if (abi >= 3) handled_fs |= LANDLOCK_ACCESS_FS_TRUNCATE;
    if (abi >= 5) handled_fs |= LANDLOCK_ACCESS_FS_IOCTL_DEV;
    struct landlock_ruleset_attr attr = {.handled_access_fs = handled_fs};
    if (abi >= 4) {
        attr.handled_access_net = LANDLOCK_ACCESS_NET_BIND_TCP | LANDLOCK_ACCESS_NET_CONNECT_TCP;
    }
    if (abi >= 6) attr.scoped = LANDLOCK_SCOPE_ABSTRACT_UNIX_SOCKET | LANDLOCK_SCOPE_SIGNAL;
    int rules = (int)syscall(SYS_landlock_create_ruleset, &attr, sizeof(attr), 0);
    if (rules < 0) child_fail("landlock_create_ruleset");

    if (stage == TO_FORMAT) {
        /* The code is its input, so it does not need the folder of the job. */
        allow(rules, "/usr", READ_TREE | EXECUTE, true);
        allow(rules, "/etc/ld.so.cache", READ_FILE, false);
    } else if (stage == TO_COMPILE || stage == TO_READ) {
        allow(rules, "/usr", READ_TREE | EXECUTE, true);
        allow(rules, "/etc/ld.so.cache", READ_FILE, false);
        allow(rules, "/dev/null", READ_FILE | LANDLOCK_ACCESS_FS_WRITE_FILE, true);
        /* git makes the names of its files from it. */
        if (stage == TO_READ) allow(rules, "/dev/urandom", READ_FILE, true);
        /* The compiler makes folders in there for a program with many functions, and git for a repository. */
        allow(rules, dir,
              READ_TREE | LANDLOCK_ACCESS_FS_WRITE_FILE | LANDLOCK_ACCESS_FS_MAKE_REG |
                  LANDLOCK_ACCESS_FS_REMOVE_FILE | LANDLOCK_ACCESS_FS_TRUNCATE |
                  LANDLOCK_ACCESS_FS_MAKE_DIR | LANDLOCK_ACCESS_FS_REMOVE_DIR,
              true);
    } else {
        char program[4096];
        snprintf(program, sizeof(program), "%s/main", dir);
        allow(rules, program, READ_FILE | EXECUTE, true);
        /* The three files a compiled Kraken program loads. */
        allow(rules, "/etc/ld.so.cache", READ_FILE, false);
#if defined(__aarch64__)
        allow(rules, "/lib/ld-linux-aarch64.so.1", READ_FILE | EXECUTE, true);
        allow(rules, "/lib/aarch64-linux-gnu/libc.so.6", READ_FILE | EXECUTE, true);
        allow(rules, "/lib/aarch64-linux-gnu/libm.so.6", READ_FILE | EXECUTE, true);
#elif defined(__x86_64__)
        allow(rules, "/lib64/ld-linux-x86-64.so.2", READ_FILE | EXECUTE, true);
        allow(rules, "/lib/x86_64-linux-gnu/libc.so.6", READ_FILE | EXECUTE, true);
        allow(rules, "/lib/x86_64-linux-gnu/libm.so.6", READ_FILE | EXECUTE, true);
#else
#error "unsupported processor"
#endif
    }
    if (syscall(SYS_landlock_restrict_self, rules, 0) != 0) child_fail("landlock_restrict_self");
    close(rules);
}

/* ---- seccomp: which system calls can be made ------------------------------- */

#if defined(__aarch64__)
#define THIS_ARCH AUDIT_ARCH_AARCH64
#elif defined(__x86_64__)
#define THIS_ARCH AUDIT_ARCH_X86_64
#endif

/* A compiled Kraken program may make only these. There is nothing here to start
 * a process or to use the network. `limit_calls` also allows three calls in one form only:
 * `clone` for a thread, `futex` for waiting, and `execve` for the start of the program. */
static const int RUN_ALLOWED[] = {
    SYS_read, SYS_write, SYS_readv, SYS_writev, SYS_pread64, SYS_lseek, SYS_close,
    SYS_openat, SYS_fstat, SYS_newfstatat, SYS_faccessat,
    SYS_mmap, SYS_munmap, SYS_mprotect, SYS_mremap, SYS_madvise, SYS_brk,
    SYS_rt_sigaction, SYS_rt_sigprocmask, SYS_rt_sigreturn, SYS_sigaltstack,
    SYS_sched_yield, SYS_set_tid_address, SYS_set_robust_list, SYS_rseq,
    SYS_getpid, SYS_gettid, SYS_tgkill, SYS_prlimit64, SYS_getrandom,
    SYS_clock_gettime, SYS_clock_nanosleep, SYS_nanosleep, SYS_restart_syscall,
    SYS_exit, SYS_exit_group,
#if defined(__x86_64__)
    SYS_arch_prctl, SYS_access,
#endif
};

/* `kraken`, `clang` and `git` need many calls, so this list says what is refused. */
static const int COMPILE_REFUSED[] = {
    SYS_socket, SYS_socketpair, SYS_connect, SYS_bind, SYS_listen, SYS_accept, SYS_accept4,
    SYS_sendto, SYS_sendmsg, SYS_sendmmsg, SYS_io_uring_setup, SYS_io_uring_enter,
    SYS_io_uring_register, SYS_ptrace, SYS_process_vm_readv, SYS_process_vm_writev,
    SYS_pidfd_getfd, SYS_unshare, SYS_setns, SYS_mount, SYS_umount2, SYS_pivot_root, SYS_chroot,
    SYS_bpf, SYS_perf_event_open, SYS_userfaultfd, SYS_keyctl, SYS_add_key, SYS_request_key,
    /* These make things that stay after the job, and that other users can open. */
    SYS_shmget, SYS_shmat, SYS_shmctl, SYS_shmdt, SYS_msgget, SYS_msgsnd, SYS_msgrcv, SYS_msgctl,
    SYS_semget, SYS_semop, SYS_semtimedop, SYS_semctl, SYS_mq_open,
    /* Memory that the memory limit does not count. */
    SYS_memfd_create,
};

/* What `pthread_create` asks for: another thread of the same process. Without one of
 * these it would be a new process, and with another one it could get a new namespace. */
#define NEW_THREAD                                                                       \
    (CLONE_VM | CLONE_FS | CLONE_FILES | CLONE_SIGHAND | CLONE_THREAD | CLONE_SYSVSEM |  \
     CLONE_SETTLS | CLONE_PARENT_SETTID | CLONE_CHILD_CLEARTID)

#define COUNT(a) (sizeof(a) / sizeof((a)[0]))

/* Puts the path of the program at an address that nobody can guess, for the rule about `execve`. */
static const char* hidden(const char* path) {
    size_t page = (size_t)sysconf(_SC_PAGESIZE);
    size_t len = strlen(path) + 1;
    if (len > page) child_fail(path);
    for (int i = 0; i < 100; i++) {
        uint64_t r[2];
        if (getrandom(r, sizeof(r), 0) != (ssize_t)sizeof(r)) child_fail("getrandom");
        /* Programs have 47 bits of addresses, or more. */
        uint64_t at = (r[0] & ((1ull << 46) - 1)) / page * page;
        if (at < 1ull << 32) continue;
        void* got = mmap((void*)(uintptr_t)at, page, PROT_READ | PROT_WRITE,
                         MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED_NOREPLACE, -1, 0);
        if (got == MAP_FAILED) continue;
        if (got != (void*)(uintptr_t)at) child_fail("mmap");
        return memcpy((char*)got + r[1] % (page - len + 1), path, len);
    }
    child_fail("no free address");
}

/* `start` is the path that the run stage starts, at the address that `execve` gets. */
static void limit_calls(bool compile, const char* start) {
    const int* list = compile ? COMPILE_REFUSED : RUN_ALLOWED;
    size_t n = compile ? COUNT(COMPILE_REFUSED) : COUNT(RUN_ALLOWED);
    uint32_t refuse = SECCOMP_RET_ERRNO | EPERM;
    uint32_t listed = compile ? refuse : SECCOMP_RET_ALLOW;
    uint32_t others = compile ? SECCOMP_RET_ALLOW : refuse;

    struct sock_filter code[2 * COUNT(RUN_ALLOWED) + 2 * COUNT(COMPILE_REFUSED) + 40];
    unsigned short len = 0;
#define EMIT(op, value, yes, no) \
    code[len++] = (struct sock_filter)BPF_JUMP((op), (value), (yes), (no))
    EMIT(BPF_LD | BPF_W | BPF_ABS, offsetof(struct seccomp_data, arch), 0, 0);
    EMIT(BPF_JMP | BPF_JEQ | BPF_K, THIS_ARCH, 1, 0);
    EMIT(BPF_RET | BPF_K, SECCOMP_RET_KILL_PROCESS, 0, 0);
    EMIT(BPF_LD | BPF_W | BPF_ABS, offsetof(struct seccomp_data, nr), 0, 0);
#if defined(__x86_64__)
    /* The x32 calls would go around the list. */
    EMIT(BPF_JMP | BPF_JGE | BPF_K, 0x40000000u, 0, 1);
    EMIT(BPF_RET | BPF_K, SECCOMP_RET_KILL_PROCESS, 0, 0);
#endif
    if (!compile) {
        /* The C library asks if its output is a terminal. It never is. */
        EMIT(BPF_JMP | BPF_JEQ | BPF_K, SYS_ioctl, 0, 1);
        EMIT(BPF_RET | BPF_K, SECCOMP_RET_ERRNO | ENOTTY, 0, 0);
        /* This has its flags in memory, where they cannot be checked. The C library then uses `clone`. */
        EMIT(BPF_JMP | BPF_JEQ | BPF_K, SYS_clone3, 0, 1);
        EMIT(BPF_RET | BPF_K, SECCOMP_RET_ERRNO | ENOSYS, 0, 0);
        /* The program starts with this `execve`, and can never use it again: it has a new address
         * space then, and does not know the address. A thread that starts the program again would
         * outlive a sandbox that was killed, because Linux forgets PR_SET_PDEATHSIG for a thread.
         * And the arguments of `execve` need memory that RLIMIT_AS does not count. */
        const struct { uint32_t call; uint64_t value; } only[] = {
            {SYS_clone, NEW_THREAD},
            {SYS_execve, (uint64_t)(uintptr_t)start},
        };
        for (size_t i = 0; i < COUNT(only); i++) {
            EMIT(BPF_JMP | BPF_JEQ | BPF_K, only[i].call, 0, 6);
            /* The lower half first: it is longer, so the time of a refused call tells nothing useful. */
            EMIT(BPF_LD | BPF_W | BPF_ABS, offsetof(struct seccomp_data, args[0]), 0, 0);
            EMIT(BPF_JMP | BPF_JEQ | BPF_K, (uint32_t)only[i].value, 0, 3);
            EMIT(BPF_LD | BPF_W | BPF_ABS, offsetof(struct seccomp_data, args[0]) + 4, 0, 0);
            EMIT(BPF_JMP | BPF_JEQ | BPF_K, (uint32_t)(only[i].value >> 32), 0, 1);
            EMIT(BPF_RET | BPF_K, SECCOMP_RET_ALLOW, 0, 0);
            EMIT(BPF_RET | BPF_K, refuse, 0, 0);
        }
        /* Only waiting and waking up. The other kinds had several holes in Linux. */
        EMIT(BPF_JMP | BPF_JEQ | BPF_K, SYS_futex, 0, 8);
        EMIT(BPF_LD | BPF_W | BPF_ABS, offsetof(struct seccomp_data, args[1]), 0, 0);
        EMIT(BPF_ALU | BPF_AND | BPF_K, ~(uint32_t)(FUTEX_PRIVATE_FLAG | FUTEX_CLOCK_REALTIME), 0, 0);
        EMIT(BPF_JMP | BPF_JEQ | BPF_K, FUTEX_WAIT, 3, 0);
        EMIT(BPF_JMP | BPF_JEQ | BPF_K, FUTEX_WAKE, 2, 0);
        EMIT(BPF_JMP | BPF_JEQ | BPF_K, FUTEX_WAIT_BITSET, 1, 0);
        EMIT(BPF_JMP | BPF_JEQ | BPF_K, FUTEX_WAKE_BITSET, 0, 1);
        EMIT(BPF_RET | BPF_K, SECCOMP_RET_ALLOW, 0, 0);
        EMIT(BPF_RET | BPF_K, refuse, 0, 0);
    }
    for (size_t i = 0; i < n; i++) {
        EMIT(BPF_JMP | BPF_JEQ | BPF_K, (uint32_t)list[i], 0, 1);
        EMIT(BPF_RET | BPF_K, listed, 0, 0);
    }
    EMIT(BPF_RET | BPF_K, others, 0, 0);
#undef EMIT
    struct sock_fprog program = {.len = len, .filter = code};
    if (syscall(SYS_seccomp, SECCOMP_SET_MODE_FILTER, 0, &program) != 0) child_fail("seccomp");
}

/* ---- the child ------------------------------------------------------------- */

static void limit(int what, rlim_t value) {
    struct rlimit r = {value, value};
    if (setrlimit(what, &r) != 0) child_fail("setrlimit");
}

static void become(uid_t uid) {
    if (setgroups(0, NULL) != 0 || setresgid(uid, uid, uid) != 0 || setresuid(uid, uid, uid) != 0) {
        child_fail("could not change user");
    }
    if (setuid(0) == 0) {
        errno = EPERM;
        child_fail("could become root again");
    }
}

static _Noreturn void child(Stage stage, const Limits* l, const char* dir, uid_t uid, int out,
                            int err, pid_t parent) {
    if (chdir(dir) != 0) child_fail(dir);
    /* `take_folder` has made sure that nobody else could have put another main.kr there. */
    int in = open(stage == TO_FORMAT ? "main.kr" : "/dev/null", O_RDONLY | O_NOFOLLOW);
    if (in < 0 || dup2(in, 0) < 0 || dup2(out, 1) < 0 || dup2(err, 2) < 0) child_fail("dup2");
    /* Nothing else that the server has open may reach the job. */
    if (dup2(status_fd, 3) < 0 || fcntl(3, F_SETFD, FD_CLOEXEC) != 0) child_fail("dup2");
    status_fd = 3;
    if (syscall(SYS_close_range, 4u, ~0u, 0) != 0) child_fail("close_range");
    if (setsid() < 0) child_fail("setsid");
    if (stage != TO_COMPILE && stage != TO_READ && chdir("/") != 0) child_fail("/");

    /* If the container runs out of memory, jobs go first and not the server. */
    int oom = open("/proc/self/oom_score_adj", O_WRONLY);
    if (oom < 0 || write(oom, "1000", 4) != 4) child_fail("oom_score_adj");
    close(oom);

    limit(RLIMIT_CPU, l->cpu);
    limit(RLIMIT_AS, l->memory);
    if (l->processes > 0) limit(RLIMIT_NPROC, l->processes);
    limit(RLIMIT_FSIZE, l->file_size);
    limit(RLIMIT_NOFILE, l->open_files);
    limit(RLIMIT_CORE, 0);
    limit(RLIMIT_MEMLOCK, 0);
    limit(RLIMIT_MSGQUEUE, 0);

    /* Linux shares the processor by thread, and a job can have many. So all of them together get
     * about as much as one thread of the server. The job cannot undo this. All stages have the
     * same priority, so a job that compiles doesn't take the processor from one that runs. */
    if (setpriority(PRIO_PROCESS, 0, 19) != 0) child_fail("setpriority");

    become(uid);
    /* After the user change, which would undo it. */
    if (prctl(PR_SET_PDEATHSIG, SIGKILL) != 0) child_fail("PR_SET_PDEATHSIG");
    if (getppid() != parent) _exit(125); /* it ended before the line above */
    if (prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0) child_fail("PR_SET_NO_NEW_PRIVS");
    limit_files(stage, dir);
    const char* start = "";
    if (stage == TO_RUN) {
        char program[4096];
        snprintf(program, sizeof(program), "%s/main", dir);
        start = hidden(program);
    }
    limit_calls(stage != TO_RUN, start);

    if (stage == TO_FORMAT) {
        char* env[] = {NULL};
        char* args[] = {"kraken", "fmt", "--stdin", NULL};
        execve("/usr/local/bin/kraken", args, env);
    } else if (stage == TO_COMPILE) {
        char tmp[4096];
        snprintf(tmp, sizeof(tmp), "TMPDIR=%s", dir);
        char* env[] = {"PATH=/usr/local/bin:/usr/bin", tmp, NULL};
        char* args[] = {"kraken", "build", "main.kr", "-o", "main", NULL};
        execve("/usr/local/bin/kraken", args, env);
    } else if (stage == TO_READ) {
        char tmp[4096];
        snprintf(tmp, sizeof(tmp), "TMPDIR=%s", dir);
        /* git takes no settings from outside of the job, and never asks anybody. */
        char* env[] = {"PATH=/usr/local/bin:/usr/bin", tmp, "GIT_CONFIG_NOSYSTEM=1", "GIT_CONFIG_GLOBAL=/dev/null",
                       "GIT_TERMINAL_PROMPT=0", NULL};
        char* args[] = {"kraken", "docs", "--json", "--packs", "packs", NULL};
        execve("/usr/local/bin/kraken", args, env);
    } else {
        /* The C library would reserve 64 MiB of address space for each thread that allocates. */
        char* env[] = {"MALLOC_ARENA_MAX=1", NULL};
        char* args[] = {"main", NULL};
        execve(start, args, env);
    }
    child_fail("could not start");
}

/* ---- the parent ------------------------------------------------------------ */

static _Noreturn void parent_fail(const char* what) {
    fprintf(stderr, "sandbox: %s: %s\n", what, strerror(errno));
    exit(125);
}

static int64_t now_ms(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (int64_t)t.tv_sec * 1000 + t.tv_nsec / 1000000;
}

/* Says if a folder has this file and nothing else. A link does not count as the file. */
static bool has_only(DIR* folder, const char* file) {
    bool source = false;
    errno = 0;
    for (struct dirent* e; (e = readdir(folder)) != NULL; errno = 0) {
        if (strcmp(e->d_name, ".") == 0 || strcmp(e->d_name, "..") == 0) continue;
        if (strcmp(e->d_name, file) != 0) return false;
        source = true;
    }
    struct stat st;
    return errno == 0 && source &&
           fstatat(dirfd(folder), file, &st, AT_SYMLINK_NOFOLLOW) == 0 &&
           S_ISREG(st.st_mode) && st.st_nlink == 1;
}

/* Checks the folder of the job. The compile and the read stage give a new one to the job's user. The
 * format stage needs a new one too, but keeps it for root.
 *
 * This is root, so it must not give away anything else. The folder has to be
 * directly inside the one where `fs.make_temp_dir` of the server makes it, and no
 * part of the path can be a symbolic link. A new folder belongs to root, nobody
 * else can open it, and it has only one file, see `source_of`. The owner is changed through the open
 * folder and not by its name, so it is always the one that was checked.
 *
 * The other steps use the name again. Nobody can put another folder there: only
 * root can change what is in the parent, or it has the sticky bit, like /tmp. The
 * job's user could rename its own folder in there, but Landlock does not let it. */
static void take_folder(Stage stage, const char* dir, uid_t uid) {
    const char* parent = secure_getenv("TMPDIR");
    if (parent == NULL || parent[0] == '\0') parent = "/tmp";
    if (parent[0] != '/') {
        fprintf(stderr, "sandbox: TMPDIR must be a full path\n");
        exit(125);
    }
    size_t len = strlen(parent);
    while (len > 0 && parent[len - 1] == '/') len--;
    bool inside = len > 0 && strncmp(dir, parent, len) == 0 && dir[len] == '/';
    const char* name = inside ? dir + len + 1 : "";
    if (name[0] == '\0' || strchr(name, '/') != NULL || strcmp(name, ".") == 0 ||
        strcmp(name, "..") == 0) {
        fprintf(stderr, "sandbox: DIR must be directly inside %s\n", parent);
        exit(125);
    }

    struct open_how how = {.flags = O_RDONLY | O_DIRECTORY | O_CLOEXEC,
                           .resolve = RESOLVE_NO_SYMLINKS};
    int outside = (int)syscall(SYS_openat2, AT_FDCWD, parent, &how, sizeof(how));
    if (outside < 0) parent_fail(parent);
    struct stat st;
    if (fstat(outside, &st) != 0) parent_fail(parent);
    if (st.st_uid != 0 || ((st.st_mode & 0022) != 0 && (st.st_mode & S_ISVTX) == 0)) {
        fprintf(stderr, "sandbox: other users can replace folders in %s\n", parent);
        exit(125);
    }

    int fd = openat(outside, name, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    if (fd < 0) parent_fail(dir);
    close(outside);
    if (fstat(fd, &st) != 0) parent_fail(dir);
    if (st.st_uid == uid && (stage == TO_COMPILE || stage == TO_RUN)) {
        close(fd);
        return;
    }
    if (stage == TO_RUN) {
        fprintf(stderr, "sandbox: DIR must be a folder owned by UID\n");
        exit(125);
    }
    DIR* folder = fdopendir(fd);
    if (folder == NULL) parent_fail(dir);
    if (st.st_uid != 0 || (st.st_mode & 0777) != 0700 || !has_only(folder, source_of(stage))) {
        fprintf(stderr, "sandbox: DIR must be %sa mode-700 folder owned by root "
                        "containing only %s\n",
                stage == TO_COMPILE ? "owned by UID, or be " : "", source_of(stage));
        exit(125);
    }
    if (stage != TO_FORMAT && fchown(fd, uid, uid) != 0) {
        parent_fail("could not change owner of DIR");
    }
    closedir(folder);
}

/* Kills everything that runs as this user, also what moved to a new session.
 *
 * kill(-1) reaches every process this one may send signals to, so it must not be
 * root here. Linux compares the sender's real and effective user with the
 * target's real and saved user. With the job's user as the effective user only,
 * this process can kill the job, but the job cannot stop or kill this process.
 * There is no way back to root, and nothing after this needs it. */
static void kill_user(uid_t uid) {
    uid_t own = uid + 10000;
    if (setresuid(own, uid, own) != 0) parent_fail("could not change user to stop the job");
    if (kill(-1, SIGKILL) != 0 && errno != ESRCH) parent_fail("could not stop the job");
}

typedef struct Watch {
    pid_t pid;
    bool ended;       /* `waitpid` had the program, so `clock` is gone */
    clockid_t clock;  /* the processor time of the program */
    int64_t cpu;      /* its limit, in ms */
    int64_t deadline; /* from now_ms */
    int processors;
} Watch;

/* Kills the program if its processor time is used up. Returns the ms until the next look, 0 at the deadline.
 *
 * RLIMIT_CPU is not enough. Linux only counts a thread there if it runs at the moment of a tick.
 * On a busy server many threads run between two ticks, and a program can also sleep at each tick.
 * This clock is exact. It has the time of all threads of the program, also of those that ended.
 * The processes that a compiler starts are not in it. They have RLIMIT_CPU and the deadline. */
static int look(const Watch* w) {
    int64_t wait = w->deadline - now_ms();
    if (wait <= 0) return 0;
    if (wait > 50) wait = 50;
    if (w->ended) return (int)wait;
    struct timespec used;
    int64_t left = 0;
    if (clock_gettime(w->clock, &used) == 0) {
        left = w->cpu - ((int64_t)used.tv_sec * 1000 + used.tv_nsec / 1000000);
    }
    if (left <= 0) kill(w->pid, SIGKILL);
    /* On all processors together, a program can use up the rest in this time. */
    left /= w->processors;
    if (left < 5) left = 5;
    return (int)(left < wait ? left : wait);
}

/* Passes output on, but never waits past the deadline for a slow reader. */
static bool pass_on(int fd, const char* data, size_t len, const Watch* watch) {
    while (len > 0) {
        struct pollfd p = {fd, POLLOUT, 0};
        int wait = look(watch);
        if (wait == 0) return false;
        int ready = poll(&p, 1, wait);
        if (ready == 0 || (ready < 0 && errno == EINTR)) continue;
        if (ready < 0) return false;
        ssize_t n = write(fd, data, len < 512 ? len : 512);
        if (n < 0 && errno != EINTR) return false;
        if (n > 0) {
            data += n;
            len -= (size_t)n;
        }
    }
    return true;
}

int main(int argc, char** argv) {
    /* If the caller closed 0, 1 or 2, the pipes below would get those numbers. */
    int spare;
    while ((spare = open("/dev/null", O_RDWR | O_CLOEXEC)) >= 0 && spare <= 2) {}
    if (spare < 0) return 125;
    close(spare);

    static const struct {
        const char* name;
        const char* doing;
        const Limits* limits;
    } STAGES[] = {
        [TO_COMPILE] = {"compile", "compiling", &COMPILE},
        [TO_RUN] = {"run", "the program", &RUN},
        [TO_FORMAT] = {"format", "formatting", &FORMAT},
        [TO_READ] = {"read", "reading the package", &READ},
    };
    size_t stage = 0;
    while (argc == 4 && stage < COUNT(STAGES) && strcmp(argv[1], STAGES[stage].name) != 0) stage++;
    if (argc != 4 || stage == COUNT(STAGES)) {
        fprintf(stderr, "usage: sandbox compile|run|format|read DIR UID\n");
        return 125;
    }
    const Limits* l = STAGES[stage].limits;
    char* end;
    long uid = strtol(argv[3], &end, 10);
    char dir[4000];
    if (*end != '\0' || uid < 20000 || uid > 29999) {
        fprintf(stderr, "sandbox: UID must be from 20000 to 29999\n");
        return 125;
    }
    if (geteuid() != 0) {
        fprintf(stderr, "sandbox: must start as root\n");
        return 125;
    }
    if (strlen(argv[2]) >= sizeof(dir)) {
        errno = ENAMETOOLONG;
        parent_fail("DIR");
    }
    strcpy(dir, argv[2]);
    take_folder((Stage)stage, dir, (uid_t)uid);

    signal(SIGPIPE, SIG_IGN);
    if (prctl(PR_SET_CHILD_SUBREAPER, 1) != 0) parent_fail("PR_SET_CHILD_SUBREAPER");
    int out[2], err[2], status[2];
    if (pipe2(out, O_CLOEXEC) != 0 || pipe2(err, O_CLOEXEC) != 0 || pipe2(status, O_CLOEXEC) != 0) {
        parent_fail("pipe");
    }
    int64_t deadline = now_ms() + l->seconds * 1000;
    pid_t parent = getpid();
    pid_t pid = fork();
    if (pid < 0) parent_fail("fork");
    if (pid == 0) {
        status_fd = status[1];
        child((Stage)stage, l, dir, (uid_t)uid, out[1], err[1], parent);
    }
    close(out[1]);
    close(err[1]);
    close(status[1]);

    /* Empty once the program has started. */
    char problem[256];
    ssize_t n;
    while ((n = read(status[0], problem, sizeof(problem) - 1)) < 0 && errno == EINTR) {}
    if (n > 0) {
        problem[n] = '\0';
        kill_user((uid_t)uid);
        fprintf(stderr, "sandbox: could not start: %s\n", problem);
        return 125;
    }

    long processors = sysconf(_SC_NPROCESSORS_ONLN);
    Watch watch = {pid, false, 0, (int64_t)l->cpu * 1000, deadline, processors > 0 ? (int)processors : 1};
    int no_clock = clock_getcpuclockid(pid, &watch.clock);
    if (no_clock != 0) {
        kill_user((uid_t)uid);
        errno = no_clock;
        parent_fail("no clock for the processor time");
    }

    struct pollfd from[2] = {{out[0], POLLIN, 0}, {err[0], POLLIN, 0}};
    size_t output = 0;
    int stopped = 0, code = 0;
    while (stopped == 0 && (from[0].fd >= 0 || from[1].fd >= 0)) {
        /* The pipes can stay open after the program ends, if it left something
         * running. So also look at the program itself. */
        if (!watch.ended && waitpid(pid, &code, WNOHANG) == pid) {
            watch.ended = true;
            kill_user((uid_t)uid);
        }
        int wait = look(&watch);
        if (wait == 0) {
            stopped = 124;
            break;
        }
        int ready = poll(from, 2, wait);
        if (ready < 0 && errno != EINTR) {
            int problem_code = errno;
            kill_user((uid_t)uid);
            errno = problem_code;
            parent_fail("poll");
        }
        for (int i = 0; i < 2 && ready > 0; i++) {
            if (from[i].fd < 0 || from[i].revents == 0) continue;
            char buf[8192];
            ssize_t got = read(from[i].fd, buf, sizeof(buf));
            if (got < 0 && errno == EINTR) continue;
            if (got <= 0) {
                from[i].fd = -1;
                continue;
            }
            size_t room = l->output - output;
            size_t take = (size_t)got < room ? (size_t)got : room;
            output += take;
            if (!pass_on(i + 1, buf, take, &watch)) stopped = 124;
            else if (take < (size_t)got) stopped = 123;
            if (stopped != 0) break;
        }
    }
    /* A program can close its output and keep running. */
    while (!watch.ended && stopped == 0) {
        if (waitpid(pid, &code, WNOHANG) == pid) watch.ended = true;
        else if (look(&watch) == 0) stopped = 124;
        else poll(NULL, 0, 5);
    }
    if (!watch.ended) kill(pid, SIGKILL);
    kill_user((uid_t)uid);
    for (;;) {
        int s;
        pid_t p = waitpid(-1, &s, 0);
        if (p < 0 && errno == ECHILD) break;
        if (p == pid && !watch.ended) code = s;
    }

    const char* doing = STAGES[stage].doing;
    if (stopped == 124) {
        fprintf(stderr, "sandbox: stopped %s after %d seconds\n", doing, l->seconds);
        return 124;
    }
    if (stopped == 123) {
        fprintf(stderr, "sandbox: stopped %s after %zu KB of output\n", doing, l->output / 1024);
        return 123;
    }
    if (WIFSIGNALED(code)) {
        int sig = WTERMSIG(code);
        if (sig == SIGXCPU || (sig == SIGKILL && l->cpu > 0)) {
            fprintf(stderr, "sandbox: stopped %s at a CPU or memory limit\n", doing);
        } else {
            fprintf(stderr, "sandbox: %s was ended by signal %d\n", doing, sig);
        }
        return 128 + sig;
    }
    /* A program can end with any code, but 123 to 125 are only for the sandbox. The
     * server trusts them. */
    int own = WEXITSTATUS(code);
    return own >= 123 && own <= 125 ? 1 : own;
}
