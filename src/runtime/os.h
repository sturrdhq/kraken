/* ============================================================================
 * std/os, std/env and std/io: arguments, environment, the current folder, input, errors
 * and exit
 *
 * Needs KRAKEN_RUNTIME_H, text.h and sys.h before it.
 * ============================================================================ */
#ifndef KR_STD_OS
#define KR_STD_OS

#include <fcntl.h>
#include <limits.h>
#include <sched.h>

extern char** environ;

static int kr_os_argc;
static char** kr_os_argv;

/* `main` has to call this first: int main(int argc, char** argv). */
KR_UNUSED static void kr_os_start(int argc, char** argv) {
    kr_os_argc = argc;
    kr_os_argv = argv;
}

/* The arguments, starting with the program's own name. */
KR_UNUSED static int kr_os_args(KrStrs* out) {
    *out = (KrStrs){NULL, 0, 0};
    for (int i = 0; i < kr_os_argc; i++) {
        KrStr text;
        int err = kr_sys_text(kr_os_argv[i], &text);
        if (err != 0) {
            kr_strs_drop(out);
            return err;
        }
        kr_strs_add(out, text);
    }
    return 0;
}

/* ---- Environment ----
 *
 * There is no way to change it. In C that is not safe while another thread reads
 * it. `kr_exec` can give another program different values. */

/* `found` is false if there is no such variable. */
KR_UNUSED static int kr_env_get(KrStrView name, bool* found, KrStr* out) {
    *out = (KrStr){NULL, 0, 0};
    *found = false;
    if (name.len == 0 || memchr(name.ptr, '=', name.len) != NULL) return 0;
    KrStr c_name;
    if (kr_sys_name(name, &c_name) != 0) return 0;
    const char* value = getenv((const char*)c_name.ptr);
    kr_str_drop(&c_name);
    if (value == NULL) return 0;
    *found = true;
    return kr_sys_text(value, out);
}

typedef struct KrEnvEntry {
    const char* text; /* NAME=value */
    size_t name;      /* how long the name is */
    size_t at;
} KrEnvEntry;

/* By name, and the same name in the order of the system. */
KR_UNUSED static int kr_env_by_name(const void* a, const void* b) {
    const KrEnvEntry* x = (const KrEnvEntry*)a;
    const KrEnvEntry* y = (const KrEnvEntry*)b;
    int order = memcmp(x->text, y->text, x->name < y->name ? x->name : y->name);
    if (order != 0) return order;
    if (x->name != y->name) return x->name < y->name ? -1 : 1;
    return x->at < y->at ? -1 : x->at > y->at;
}

/* All variables, sorted by name. `values` has the value of each one in `names`. This gives
 * the same as `kr_env_get`: if a name is there twice, only the first one counts. */
KR_UNUSED static int kr_os_env_all(KrStrs* names, KrStrs* values) {
    *names = (KrStrs){NULL, 0, 0};
    *values = (KrStrs){NULL, 0, 0};
    size_t most = 0;
    while (environ != NULL && environ[most] != NULL) most++;
    if (most == 0) return 0;
    KrEnvEntry* all = (KrEnvEntry*)kr_xmalloc(most * sizeof(KrEnvEntry));
    size_t len = 0;
    for (size_t i = 0; i < most; i++) {
        const char* equals = strchr(environ[i], '=');
        if (equals == NULL || equals == environ[i]) continue; /* it has no name */
        all[len++] = (KrEnvEntry){environ[i], (size_t)(equals - environ[i]), i};
    }
    if (len > 1) qsort(all, len, sizeof(KrEnvEntry), kr_env_by_name);
    int err = 0;
    for (size_t i = 0; i < len && err == 0; i++) {
        KrStrView name = kr_strview_lit(all[i].text, all[i].name);
        if (names->len > 0 && kr_strview_eq(kr_str_as_view(&names->data[names->len - 1u]), name)) continue;
        KrStr value;
        err = kr_utf8_valid(name) ? kr_sys_text(all[i].text + all[i].name + 1, &value) : KR_ERR_NOT_TEXT;
        if (err != 0) break;
        kr_strs_add(names, kr_str_from_view(name));
        kr_strs_add(values, value);
    }
    kr_free(all, most * sizeof(KrEnvEntry));
    if (err != 0) {
        kr_strs_drop(names);
        kr_strs_drop(values);
    }
    return err;
}

/* ---- The current folder ---- */

/* If somebody has removed the folder, the error is ENOENT. */
KR_UNUSED static int kr_os_cwd(KrStr* out) {
    KrStr path = {NULL, 0, 0};
    int err = 0;
    *out = path;
    kr_text_reserve(&path, 256);
    while (err == 0 && getcwd((char*)path.ptr, path.cap) == NULL) {
        if (errno == ERANGE) kr_text_reserve(&path, path.cap * 2u);
        else err = errno;
    }
    /* What Linux gives for a folder that this program cannot reach. */
    if (err == 0 && path.ptr[0] != '/') err = ENOENT;
    if (err == 0) err = kr_sys_text((const char*)path.ptr, out);
    kr_str_drop(&path);
    return err;
}

/* This is for the whole program. A task that opens a file by a relative path at the same
 * time gets it from the old folder or the new one. So use it at the start, or only use
 * full paths. `kr_exec` can start another program in a different folder. */
KR_UNUSED static int kr_os_chdir(KrStrView path) {
    KrStr name;
    int err = kr_sys_name(path, &name);
    if (err != 0) return err;
    while (chdir((const char*)name.ptr) != 0 && err == 0) {
        if (errno != EINTR) err = errno;
    }
    kr_str_drop(&name);
    return err;
}

/* ---- The program and the computer ---- */

KR_UNUSED static int64_t kr_os_pid(void) { return (int64_t)getpid(); }

#ifndef KR_PROCESSORS /* also in tasks.h, which does not need this file */
#define KR_PROCESSORS
KR_UNUSED static size_t kr_processors(void) {
#if defined(__linux__) && defined(__USE_GNU)
    /* Also right if this program may only use some of them. */
    cpu_set_t set;
    if (sched_getaffinity(0, sizeof(set), &set) == 0 && CPU_COUNT(&set) > 0) {
        return (size_t)CPU_COUNT(&set);
    }
#endif
    long n = sysconf(_SC_NPROCESSORS_ONLN);
    return n > 0 ? (size_t)n : 1u;
}
#endif

#if defined(__linux__)
/* Reads a small file of the system as text. Returns false if there is none. */
KR_UNUSED static bool kr_os_small_file(const char* name, char* out, size_t room) {
    int fd;
    do fd = open(name, O_RDONLY | O_CLOEXEC);
    while (fd < 0 && errno == EINTR);
    if (fd < 0) return false;
    size_t len = 0;
    ssize_t n;
    do {
        n = read(fd, out + len, room - 1u - len);
        if (n > 0) len += (size_t)n;
    } while (n > 0 || (n < 0 && errno == EINTR));
    close(fd);
    out[len] = 0;
    return n == 0;
}

/* The limit of this one group in whole processors, rounded down, or INT64_MAX. In `old`
 * systems (cgroup v1) it is in two files. */
KR_UNUSED static int64_t kr_os_cpu_limit_of(const char* group, bool old) {
    char name[PATH_MAX + 32];
    char text[64];
    char* end;
    snprintf(name, sizeof(name), "%s/%s", group, old ? "cpu.cfs_quota_us" : "cpu.max");
    if (!kr_os_small_file(name, text, sizeof(text))) return INT64_MAX;
    long long time = strtoll(text, &end, 10); /* "max" or -1 if there is no limit */
    if (end == text || time <= 0) return INT64_MAX;
    if (old) {
        snprintf(name, sizeof(name), "%s/cpu.cfs_period_us", group);
        if (!kr_os_small_file(name, text, sizeof(text))) return INT64_MAX;
        end = text;
    }
    long long period = strtoll(end, NULL, 10);
    return period > 0 ? time / period : INT64_MAX;
}

/* A container or a service can have less processor time than the computer has. Each group is
 * a folder in `root`, and all groups around ours count too. `mine` is a file that says which
 * one is ours, with lines like "4:cpu,cpuacct:/a/b" (v1) and "0::/a/b" (v2).
 *
 * The rules are those of `available_parallelism` in Rust, but this only looks in the usual
 * place for the groups. */
KR_UNUSED static int64_t kr_os_cpu_limit(const char* root, const char* mine) {
    char text[8192];
    char group[PATH_MAX];
    const char* path = NULL;
    bool old = false;
    if (!kr_os_small_file(mine, text, sizeof(text))) return INT64_MAX;
    for (char *next, *line = text; line != NULL; line = next) {
        next = strchr(line, '\n');
        if (next != NULL) *next++ = 0;
        char* names = strchr(line, ':');
        char* folder = names == NULL ? NULL : strchr(names + 1, ':');
        if (folder == NULL) continue;
        *names = ','; /* so that every name starts with one */
        *folder = 0;
        bool cpu = false;
        for (char* name = names; name != NULL; name = strchr(name + 1, ',')) {
            if (strcmp(name, ",cpu") == 0 || strncmp(name, ",cpu,", 5) == 0) cpu = true;
        }
        /* If there are both, v1 has the processors. */
        if (cpu || (names[1] == 0 && !old)) {
            path = folder + 1;
            old = cpu;
        }
    }
    if (path == NULL) return INT64_MAX;
    int top = snprintf(group, sizeof(group), "%s%s", root, old ? "/cpu" : "");
    if (old && access(group, F_OK) != 0) {
        top = snprintf(group, sizeof(group), "%s/cpu,cpuacct", root);
    }
    int len = top + snprintf(group + top, sizeof(group) - (size_t)top, "%s", path);
    if (len >= (int)sizeof(group)) return INT64_MAX;
    int64_t least = INT64_MAX;
    for (;;) {
        int64_t limit = kr_os_cpu_limit_of(group, old);
        if (limit < least) least = limit;
        if (len <= top) return least;
        /* The group around it. In a container, some of these folders are not there. */
        do len--;
        while (len > top && group[len] != '/');
        group[len] = 0;
    }
}
#endif

/* How many processors this program may use, at least 1. The limit of a container counts,
 * rounded down. Tasks do not use this: with more threads than that they get the same work
 * done, and others wait for a shorter time. */
KR_UNUSED static int64_t kr_os_cpu_count(void) {
    int64_t n = (int64_t)kr_processors();
#if defined(__linux__)
    int64_t limit = kr_os_cpu_limit("/sys/fs/cgroup", "/proc/self/cgroup");
    if (limit < n) n = limit;
#endif
    return n < 1 ? 1 : n;
}

/* The name of this computer. In a container that is often the number of the container. */
KR_UNUSED static int kr_os_hostname(KrStr* out) {
    char name[257] = ""; /* no system allows more than 255 bytes */
    *out = (KrStr){NULL, 0, 0};
    if (gethostname(name, sizeof(name) - 1u) != 0) return errno;
    return kr_sys_text(name, out);
}

/* ---- Input and errors ---- */

/* Reads one line, without its line break. `got` is false at the end of the input.
 * A line of more than `max` bytes is an error, and the rest of it is not read. The
 * line break can be \n or \r\n, and does not count. */
KR_UNUSED static int kr_os_read_line(size_t max, bool* got, KrStr* out) {
    KrStr line = {NULL, 0, 0};
    int err = 0;
    int c;
    *out = line;
    *got = false;
    fflush(stdout); /* so a question without a line break is on the screen */
    flockfile(stdin);
    for (;;) {
        kr_errno_set(0);
        c = getc_unlocked(stdin);
        if (c == EOF) {
            if (!ferror(stdin)) break;
            err = errno;
            clearerr(stdin);
            if (err != EINTR) break;
            err = 0;
            continue;
        }
        *got = true;
        if (c == '\n') break;
        if (line.len > max || (line.len == max && c != '\r')) {
            err = KR_ERR_TOO_LARGE;
            break;
        }
        kr_text_reserve(&line, 1);
        line.ptr[line.len++] = (uint8_t)c;
    }
    funlockfile(stdin);
    if (c == '\n' && line.len > 0 && line.ptr[line.len - 1u] == '\r') line.len--;
    if (err == 0 && line.len > max) err = KR_ERR_TOO_LARGE;
    if (err == 0 && !kr_utf8_valid(kr_str_as_view(&line))) err = KR_ERR_NOT_TEXT;
    if (err != 0) kr_str_drop(&line);
    *out = line;
    return err;
}

/* Reads all input that is left, as bytes. More than `max` bytes is an error, and part of
 * the input is lost then. This also works after `kr_os_read_line`. */
KR_UNUSED static int kr_os_read_stdin(size_t max, KrStr* out) {
    KrStr got = {NULL, 0, 0};
    int err = 0;
    *out = got;
    fflush(stdout);
    flockfile(stdin);
    while (err == 0) {
        kr_text_reserve(&got, got.len < 4096u ? 4096u : 1u);
        size_t room = got.cap - got.len;
        size_t left = max - got.len;
        if (room > left) room = left + 1u; /* the one byte more finds out if there is more */
        kr_errno_set(0);
        size_t n = fread(got.ptr + got.len, 1, room, stdin);
        int failed = errno;
        got.len += n;
        if (got.len > max) {
            err = KR_ERR_TOO_LARGE;
        } else if (n < room) {
            if (!ferror(stdin)) break;
            clearerr(stdin);
            if (failed != EINTR) err = failed;
        }
    }
    funlockfile(stdin);
    if (err != 0 || got.len == 0) kr_str_drop(&got);
    *out = got;
    return err;
}

/* The same for input that must be valid UTF-8, for a Kraken `str`. */
KR_UNUSED static int kr_os_read_stdin_text(size_t max, KrStr* out) {
    int err = kr_os_read_stdin(max, out);
    if (err == 0 && !kr_utf8_valid(kr_str_as_view(out))) {
        kr_str_drop(out);
        err = KR_ERR_NOT_TEXT;
    }
    return err;
}

/* Writes to the error output in one piece, so lines from different threads do not
 * mix. There is nothing useful to do if it fails. */
KR_UNUSED static void kr_os_write_error(KrStrView text) {
    (void)kr_sys_write_all(STDERR_FILENO, text);
}

/* Writes out printed text and ends the program. The system only keeps the last 8
 * bits of a code, so 256 would look like success. Codes that do not fit are 255. */
KR_UNUSED static _Noreturn void kr_os_exit(int64_t code) {
    exit(code < 0 || code > 255 ? 255 : (int)code);
}

#endif
