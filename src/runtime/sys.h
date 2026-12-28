/* ============================================================================
 * What std/fs, std/os, std/os.exec and std/net share: errors, reading, writing and
 * lists
 *
 * Needs KRAKEN_RUNTIME_H and text.h before it.
 * ============================================================================ */
#ifndef KR_STD_SYS
#define KR_STD_SYS

#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <pthread.h>
#include <signal.h>
#include <stdatomic.h>
#include <sys/resource.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <unistd.h>
#if defined(__APPLE__)
#include <sys/sysctl.h>
#endif

/* ---- Errors ----
 *
 * A function that can fail returns an `int`: 0 for success, the system's own
 * number (`errno`) above 0, or one of these below 0. */

#define KR_ERR_ZERO_BYTE (-1) /* text for the system has a zero byte in it */
#define KR_ERR_NOT_TEXT (-2)  /* what the system gave is not valid UTF-8 */
#define KR_ERR_TOO_LARGE (-3) /* more than the caller allows */
#define KR_ERR_STOPPED (-4)   /* somebody asked this program to stop */
#define KR_ERR_NO_ADDRESS (-5) /* no address was found for the name of a computer */
#define KR_ERR_SAME_FILE (-6)  /* a file cannot be copied onto itself */
#define KR_ERR_WRITING (-7)    /* another handle for this connection is writing */
#define KR_ERR_ONLY_READS (-8)  /* the file was opened only for reading */
#define KR_ERR_ONLY_WRITES (-9) /* the file was opened only for writing */

/* The kinds of error a program may want to tell apart. */
typedef enum KrErrKind {
    KR_KIND_OTHER = 0,
    KR_KIND_NOT_FOUND,
    KR_KIND_DENIED,
    KR_KIND_EXISTS,
    KR_KIND_NOT_A_FOLDER,
    KR_KIND_IS_A_FOLDER,
    KR_KIND_NOT_EMPTY,
    KR_KIND_NO_SPACE,
    KR_KIND_BAD_NAME,
    KR_KIND_NOT_TEXT,
    KR_KIND_TOO_LARGE,
    KR_KIND_TIMED_OUT,
    KR_KIND_STOPPED,
    KR_KIND_CLOSED,     /* the other side ended the connection */
    KR_KIND_REFUSED,    /* nothing listens there */
    KR_KIND_IN_USE,     /* another program listens there */
    KR_KIND_NO_ADDRESS,
} KrErrKind;

KR_UNUSED static KrErrKind kr_err_kind(int err) {
    switch (err) {
    case ENOENT: return KR_KIND_NOT_FOUND;
    case EACCES:
    case EPERM:
    case EROFS: return KR_KIND_DENIED;
    case EEXIST: return KR_KIND_EXISTS;
    case ENOTDIR: return KR_KIND_NOT_A_FOLDER;
    case EISDIR: return KR_KIND_IS_A_FOLDER;
    case ENOTEMPTY: return KR_KIND_NOT_EMPTY;
    case ENOSPC:
    case EDQUOT: return KR_KIND_NO_SPACE;
    case ENAMETOOLONG:
    case KR_ERR_ZERO_BYTE: return KR_KIND_BAD_NAME;
    case KR_ERR_NOT_TEXT: return KR_KIND_NOT_TEXT;
    case EMSGSIZE:
    case KR_ERR_TOO_LARGE: return KR_KIND_TOO_LARGE;
    case ETIMEDOUT: return KR_KIND_TIMED_OUT;
    case KR_ERR_STOPPED: return KR_KIND_STOPPED;
    case EPIPE:
    case ENOTCONN:
    case ECONNABORTED:
    case ECONNRESET: return KR_KIND_CLOSED;
    case ECONNREFUSED: return KR_KIND_REFUSED;
    case EADDRINUSE: return KR_KIND_IN_USE;
    case KR_ERR_NO_ADDRESS: return KR_KIND_NO_ADDRESS;
    default: return KR_KIND_OTHER;
    }
}

/* The error as text, such as "No such file or directory". Safe with threads,
 * unlike `strerror`. */
KR_UNUSED static KrStr kr_err_text(int err) {
    char buf[256];
    const char* text = buf;
    if (err == KR_ERR_ZERO_BYTE) {
        text = "The name contains a zero byte";
    } else if (err == KR_ERR_NOT_TEXT) {
        text = "Not valid UTF-8 text";
    } else if (err == KR_ERR_TOO_LARGE) {
        text = "Larger than allowed";
    } else if (err == KR_ERR_STOPPED) {
        text = "The program was asked to stop";
    } else if (err == KR_ERR_NO_ADDRESS) {
        text = "No address found for this name";
    } else if (err == KR_ERR_SAME_FILE) {
        text = "Both names are the same file";
    } else if (err == KR_ERR_WRITING) {
        text = "Another handle is writing";
    } else if (err == KR_ERR_ONLY_READS) {
        text = "The file is only open for reading";
    } else if (err == KR_ERR_ONLY_WRITES) {
        text = "The file is only open for writing";
    } else {
#if defined(__GLIBC__) && defined(__USE_GNU)
        text = strerror_r(err, buf, sizeof(buf));
#else
        if (strerror_r(err, buf, sizeof(buf)) != 0) snprintf(buf, sizeof(buf), "Error %d", err);
#endif
    }
    return kr_str_from_view(kr_strview_lit(text, strlen(text)));
}

/* ---- Text for the system ---- */

/* A copy that ends in a zero byte, as the system wants. It is not a Kraken `str`,
 * but `kr_str_drop` frees it. */
KR_UNUSED static int kr_sys_name(KrStrView s, KrStr* out) {
    *out = (KrStr){NULL, 0, 0};
    if (s.len > 0 && memchr(s.ptr, 0, s.len) != NULL) return KR_ERR_ZERO_BYTE;
    kr_text_reserve(out, s.len + 1u);
    kr_text_add(out, s);
    out->ptr[out->len] = 0;
    return 0;
}

/* Text from the system, such as a path or an argument. */
KR_UNUSED static int kr_sys_text(const char* s, KrStr* out) {
    KrStrView v = kr_strview_lit(s, strlen(s));
    *out = (KrStr){NULL, 0, 0};
    if (!kr_utf8_name_is_valid(v.ptr, v.len)) return KR_ERR_NOT_TEXT;
    *out = kr_str_from_view(v);
    return 0;
}

/* ---- A list of texts, with the same three fields as a Kraken `[str]` ---- */

typedef struct KrStrs {
    KrStr* data;
    size_t len;
    size_t cap;
} KrStrs;

KR_UNUSED static void kr_strs_add(KrStrs* l, KrStr s) {
    if (l->len == l->cap) {
        size_t cap = l->cap == 0 ? 8u : l->cap * 2u;
        if (cap > SIZE_MAX / sizeof(KrStr)) kr_fatal("out of memory");
        l->data = (KrStr*)kr_xrealloc(l->data, l->cap * sizeof(KrStr), cap * sizeof(KrStr));
        l->cap = cap;
    }
    l->data[l->len++] = s;
}

KR_UNUSED static void kr_strs_drop(KrStrs* l) {
    for (size_t i = 0; i < l->len; i++) kr_str_drop(&l->data[i]);
    if (l->data != NULL) kr_free(l->data, l->cap * sizeof(KrStr));
    *l = (KrStrs){NULL, 0, 0};
}

/* For ThreadSanitizer, two tasks on one thread are two threads that change the same
 * `errno`. That is no mistake, so it should not look here. */
KR_UNUSED __attribute__((no_sanitize("thread"))) static void kr_errno_set(int v) { errno = v; }

/* ---- Many open files ----
 *
 * On macOS a program starts with a limit of 256 open files, and often 1,024 on Linux.
 * That is too few for a server or for many databases. This raises it as far as the system
 * allows. Programs that this one starts get the earlier limit, see exec.h, because some of
 * them close every number up to the limit first. */
#define KR_SYS_FILES_MOST 1048576 /* the most on Linux, if nobody has changed it */

/* The limit from before, or 0 if this program has not raised it. */
static _Atomic(rlim_t) kr_sys_files_before;

KR_UNUSED static void kr_sys_more_files_now(void) {
    rlim_t want[] = {KR_SYS_FILES_MOST, 65536, 10240};
#if defined(__APPLE__)
    int most;
    size_t size = sizeof(most);
    if (sysctlbyname("kern.maxfilesperproc", &most, &size, NULL, 0) == 0 && most > 0 &&
        (rlim_t)most < want[0]) {
        want[0] = (rlim_t)most;
    }
#endif
    struct rlimit r;
    if (getrlimit(RLIMIT_NOFILE, &r) != 0) return;
    rlim_t before = r.rlim_cur;
    /* The system can refuse a number, and still allow a smaller one. */
    for (size_t i = 0; i < sizeof(want) / sizeof(want[0]); i++) {
        r.rlim_cur = r.rlim_max < want[i] ? r.rlim_max : want[i];
        if (r.rlim_cur <= before) return;
        /* First note it, because another thread could start a program right after this. */
        atomic_store(&kr_sys_files_before, before);
        if (setrlimit(RLIMIT_NOFILE, &r) == 0) return;
        atomic_store(&kr_sys_files_before, 0);
    }
}

/* Only the first call does something. */
KR_UNUSED static void kr_sys_more_files(void) {
    static pthread_once_t once = PTHREAD_ONCE_INIT;
    pthread_once(&once, kr_sys_more_files_now);
}

/* How many files and connections this program can have open at once. */
KR_UNUSED static uint64_t kr_sys_most_files(void) {
    kr_sys_more_files();
    struct rlimit r;
    return getrlimit(RLIMIT_NOFILE, &r) == 0 ? (uint64_t)r.rlim_cur : 256;
}

/* ---- Random bytes ---- */

/* From the system's generator for secrets, so nobody can guess them from earlier ones or
 * from the time. For an ID or a token that must stay secret, use at least 16. The result
 * has the same three fields as a Kraken `[u8]`. */
KR_UNUSED static KrStr kr_sys_random_bytes(size_t len) {
    KrStr out = {NULL, 0, 0};
    if (len == 0) return out;
    kr_text_reserve(&out, len);
    kr_random_bytes(out.ptr, len);
    out.len = len;
    return out;
}

/* ---- Reading and writing ----
 *
 * A signal can interrupt any of these calls, which is not an error, so they try
 * again. macOS refuses more than 2 GB at once. */

#ifndef KR_SYS_MOST /* a test makes this small */
#define KR_SYS_MOST ((size_t)1 << 30)
#endif

/* Returns how many bytes it read, 0 at the end, or -1 with `errno`. */
KR_UNUSED static ssize_t kr_sys_read(int fd, void* to, size_t len) {
    ssize_t n;
    do n = read(fd, to, len < KR_SYS_MOST ? len : KR_SYS_MOST);
    while (n < 0 && errno == EINTR);
    return n;
}

KR_UNUSED static ssize_t kr_sys_write(int fd, const void* from, size_t len) {
    ssize_t n;
    do n = write(fd, from, len < KR_SYS_MOST ? len : KR_SYS_MOST);
    while (n < 0 && errno == EINTR);
    return n;
}

KR_UNUSED static int kr_sys_write_all(int fd, KrStrView data) {
    size_t done = 0;
    while (done < data.len) {
        ssize_t n = kr_sys_write(fd, data.ptr + done, data.len - done);
        if (n < 0) return errno;
        done += (size_t)n;
    }
    return 0;
}

KR_UNUSED static void kr_sys_close(int* fd) {
    if (*fd >= 0) close(*fd);
    *fd = -1;
}

/* ---- A pipe that nobody reads any more ----
 *
 * Writing to it is an error, and it also sends SIGPIPE, which ends the program. Between
 * `kr_sys_hold_sigpipe` and `kr_sys_let_sigpipe`, it is only an error.
 *
 * On Linux, the signal goes to the thread that writes. So the first call gives the program a
 * function for this signal. It does nothing if its thread is between the two, and otherwise ends
 * the program, as without it. To block the signal for each write would take three calls to the
 * system. On macOS, any thread can get the signal, but a pipe can leave it out. That is not for
 * ever, because a pipe such as /dev/stdout is also that of `print`. */
#if defined(__linux__)
static _Thread_local volatile sig_atomic_t kr_sys_holds_sigpipe;

KR_UNUSED static void kr_sys_on_sigpipe(int sig) {
    if (kr_sys_holds_sigpipe) return;
    signal(sig, SIG_DFL);
    raise(sig); /* it comes when this function ends */
}

/* What the program has set itself for this signal stays. */
KR_UNUSED static void kr_sys_catch_sigpipe(void) {
    struct sigaction act;
    if (sigaction(SIGPIPE, NULL, &act) != 0 || (act.sa_flags & SA_SIGINFO) != 0 || act.sa_handler != SIG_DFL) return;
    memset(&act, 0, sizeof(act));
    act.sa_handler = kr_sys_on_sigpipe;
    act.sa_flags = SA_RESTART | SA_ONSTACK;
    sigemptyset(&act.sa_mask);
    sigaction(SIGPIPE, &act, NULL);
}
#endif

/* Whether a write to this file can send the signal at all. On Linux, asking would take longer than
 * holding it back. */
KR_UNUSED static bool kr_sys_can_signal(int fd) {
#if defined(__linux__)
    (void)fd;
    return true;
#else
    struct stat st;
    return fstat(fd, &st) == 0 && (S_ISFIFO(st.st_mode) || S_ISSOCK(st.st_mode));
#endif
}

/* Returns whether `kr_sys_let_sigpipe` has something to do. */
KR_UNUSED static bool kr_sys_hold_sigpipe(int fd, bool can_signal) {
    if (!can_signal) return false;
#if defined(__linux__)
    static pthread_once_t once = PTHREAD_ONCE_INIT;
    (void)fd;
    pthread_once(&once, kr_sys_catch_sigpipe);
    kr_sys_holds_sigpipe = 1;
    return true;
#else
    return fcntl(fd, F_GETNOSIGPIPE) == 0 && fcntl(fd, F_SETNOSIGPIPE, 1) == 0;
#endif
}

KR_UNUSED static void kr_sys_let_sigpipe(int fd, bool held) {
    if (!held) return;
#if defined(__linux__)
    (void)fd;
    kr_sys_holds_sigpipe = 0;
#else
    (void)fcntl(fd, F_SETNOSIGPIPE, 0);
#endif
}

/* From now on, reading and writing return EAGAIN instead of waiting. */
KR_UNUSED static int kr_sys_no_wait(int fd) {
    int flags = fcntl(fd, F_GETFL);
    return flags < 0 || fcntl(fd, F_SETFL, flags | O_NONBLOCK) != 0 ? errno : 0;
}

/* A pipe: what is written to `ends[1]` can be read from `ends[0]`. Programs that
 * this one starts do not get it. The numbers are never 0, 1 or 2, which can be free
 * if this program closed them, because a new program needs those. */
KR_UNUSED static int kr_sys_pipe(int ends[2]) {
    int made[2];
#if defined(__linux__)
    if (pipe2(made, O_CLOEXEC) != 0) return errno;
#else
    if (pipe(made) != 0) return errno;
#endif
    int err = 0;
    for (size_t i = 0; i < 2; i++) {
        ends[i] = fcntl(made[i], F_DUPFD_CLOEXEC, 3);
        if (ends[i] < 0) err = errno;
        close(made[i]);
    }
    return err;
}

/* Reads until the end. `size` is what the system says the size is. That is only
 * a guess: a file can grow, and files in /proc say 0. */
KR_UNUSED static int kr_sys_read_all(int fd, size_t size, size_t max, KrStr* out) {
    KrStr got = {NULL, 0, 0};
    int err = 0;
    size_t guess = size < max ? size : max;
    /* The one byte more finds the end without making the block larger. */
    kr_text_reserve(&got, guess + 1u);
    for (;;) {
        kr_text_reserve(&got, 1);
        ssize_t n = kr_sys_read(fd, got.ptr + got.len, got.cap - got.len);
        if (n == 0) break;
        if (n < 0) {
            err = errno;
            break;
        }
        got.len += (size_t)n;
        if (got.len > max) {
            err = KR_ERR_TOO_LARGE;
            break;
        }
    }
    if (err != 0 || got.len == 0) kr_str_drop(&got);
    *out = got;
    return err;
}

/* ---- What this program may use ---- */

#if defined(__linux__)
/* Reads a small file of the system as text. Returns false if there is none, or if it is too
 * large. */
KR_UNUSED static bool kr_sys_small_file(const char* name, char* out, size_t room) {
    int fd;
    do fd = open(name, O_RDONLY | O_CLOEXEC);
    while (fd < 0 && errno == EINTR);
    if (fd < 0) return false;
    size_t len = 0;
    ssize_t n;
    do {
        n = kr_sys_read(fd, out + len, room - len);
        if (n > 0) len += (size_t)n;
    } while (n > 0 && len < room);
    close(fd);
    if (len == room) len = 0;
    out[len] = 0;
    return n == 0;
}

/* What one group allows, or INT64_MAX. `old` is for cgroup v1. */
typedef int64_t (*KrSysGroupLimit)(const char* group, bool old);

/* A container or a service can have less than the computer has. Each group is a folder in
 * `root`, and all groups around ours count too. `mine` is a file that says which one is ours,
 * with lines like "4:cpu,cpuacct:/a/b" (v1) and "0::/a/b" (v2). `kind` is "cpu" or "memory".
 * This only looks in the usual place for the groups. */
KR_UNUSED static int64_t kr_sys_group_limit(const char* root, const char* mine, const char* kind,
                                            KrSysGroupLimit limit_of) {
    char text[8192];
    char group[PATH_MAX];
    const char* path = NULL;
    bool old = false;
    size_t size = strlen(kind);
    if (!kr_sys_small_file(mine, text, sizeof(text))) return INT64_MAX;
    for (char *next, *line = text; line != NULL; line = next) {
        next = strchr(line, '\n');
        if (next != NULL) *next++ = 0;
        char* names = strchr(line, ':');
        char* folder = names == NULL ? NULL : strchr(names + 1, ':');
        if (folder == NULL || folder[1] == 0) continue;
        *names = ','; /* so that every name starts with one */
        *folder = 0;
        bool found = false;
        for (char* name = names; name != NULL; name = strchr(name + 1, ',')) {
            if (strncmp(name + 1, kind, size) == 0 && (name[size + 1] == 0 || name[size + 1] == ',')) {
                found = true;
            }
        }
        /* If there are both, v1 has it. */
        if (found || (names[1] == 0 && !old)) {
            path = folder + 1;
            old = found;
        }
    }
    if (path == NULL) return INT64_MAX;
    int top = snprintf(group, sizeof(group), "%s%s%s", root, old ? "/" : "", old ? kind : "");
    if (old && access(group, F_OK) != 0) { /* the folder can have the names of two */
        top = snprintf(group, sizeof(group), "%s/%s,%sacct", root, kind, kind);
    }
    int len = top + snprintf(group + top, sizeof(group) - (size_t)top, "%s", path);
    if (len >= (int)sizeof(group)) return INT64_MAX;
    int64_t least = INT64_MAX;
    for (;;) {
        int64_t limit = limit_of(group, old);
        if (limit < least) least = limit;
        if (len <= top) return least;
        /* The group around it. In a container, some of these folders are not there. */
        do len--;
        while (len > top && group[len] != '/');
        group[len] = 0;
    }
}

KR_UNUSED static int64_t kr_sys_memory_limit_of(const char* group, bool old) {
    char name[PATH_MAX + 32];
    char text[64];
    char* end;
    snprintf(name, sizeof(name), "%s/%s", group, old ? "memory.limit_in_bytes" : "memory.max");
    if (!kr_sys_small_file(name, text, sizeof(text))) return INT64_MAX;
    long long most = strtoll(text, &end, 10); /* "max" if there is no limit */
    return end == text || most <= 0 ? INT64_MAX : most;
}

KR_UNUSED static int64_t kr_sys_memory_limit(const char* root, const char* mine) {
    return kr_sys_group_limit(root, mine, "memory", kr_sys_memory_limit_of);
}
#endif

/* How many bytes of memory this program could use at most: what the computer has, or the
 * limit of the container. To find out takes a moment. */
KR_UNUSED static size_t kr_sys_memory(void) {
    long pages = sysconf(_SC_PHYS_PAGES);
    long size = sysconf(_SC_PAGESIZE);
    size_t most = pages > 0 && size > 0 ? (size_t)pages * (size_t)size : SIZE_MAX / 4u;
#if defined(__linux__)
    int64_t limit = kr_sys_memory_limit("/sys/fs/cgroup", "/proc/self/cgroup");
    if (limit < (int64_t)most) most = (size_t)limit;
#endif
    return most;
}

#endif
