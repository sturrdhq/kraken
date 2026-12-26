/* ============================================================================
 * std/os.exec: run another program and wait for it
 *
 * Needs KRAKEN_RUNTIME_H, text.h, sys.h and clock.h before it.
 *
 * - There is no shell. The program gets each argument exactly as it was given, so
 *   text from a visitor cannot turn into a command.
 * - The program gets its own process group. When it ends, or has to be stopped,
 *   everything in that group is stopped, so nothing it started in the background
 *   keeps running. Only a program that leaves its group on purpose (`setsid`) can
 *   get away. That needs a real sandbox, such as docker/sandbox.
 * - It gets no open files of this program, normal signal settings, and the limit of open
 *   files that this program started with.
 * ============================================================================ */
#ifndef KR_STD_EXEC
#define KR_STD_EXEC

#include <limits.h>
#include <poll.h>
#include <pthread.h>
#include <signal.h>
#include <spawn.h>
#include <sys/resource.h>
#include <sys/wait.h>
#if defined(__linux__)
#include <sys/syscall.h>
#endif

typedef struct KrExec {
    const KrStrView* args; /* the program, then its arguments */
    size_t arg_count;
    KrStrView dir;         /* the folder to run in; empty for the current one */
    KrStrView input;       /* what it can read from its standard input */
    const KrStrView* env;  /* each one is NAME=value */
    size_t env_count;
    bool keep_env;         /* also give it this program's own environment */
    int64_t timeout_ms;    /* below 0 for no limit */
    size_t max_output;     /* for output and errors together; SIZE_MAX for no limit */
} KrExec;

typedef struct KrExecDone {
    KrStr out; /* these are bytes, and may not be valid UTF-8 */
    KrStr err;
    int code;             /* the exit code, or -1 if a signal ended it */
    int signal;           /* that signal, or 0 */
    bool timed_out;       /* it was stopped because it took too long */
    bool too_much_output; /* it was stopped because it wrote too much */
} KrExecDone;

KR_UNUSED static void kr_exec_done_drop(KrExecDone* d) {
    kr_str_drop(&d->out);
    kr_str_drop(&d->err);
}

/* ---- Arguments and environment ---- */

/* Texts for the system, one after the other, each with a zero byte at the end. */
typedef struct KrExecList {
    KrStr bytes;
    size_t count;
    char** items;
} KrExecList;

KR_UNUSED static int kr_exec_list_add(KrExecList* l, KrStrView s) {
    if (s.len > 0 && memchr(s.ptr, 0, s.len) != NULL) return KR_ERR_ZERO_BYTE;
    kr_text_reserve(&l->bytes, s.len + 1u);
    kr_text_add(&l->bytes, s);
    l->bytes.ptr[l->bytes.len++] = 0;
    l->count++;
    return 0;
}

/* Only after the last text, because adding one can move the others. */
KR_UNUSED static char** kr_exec_list_items(KrExecList* l) {
    l->items = (char**)kr_xmalloc((l->count + 1u) * sizeof(char*));
    char* at = (char*)l->bytes.ptr;
    for (size_t i = 0; i < l->count; i++) {
        l->items[i] = at;
        at += strlen(at) + 1u;
    }
    l->items[l->count] = NULL;
    return l->items;
}

KR_UNUSED static void kr_exec_list_drop(KrExecList* l) {
    if (l->items != NULL) kr_free(l->items, (l->count + 1u) * sizeof(char*));
    kr_str_drop(&l->bytes);
}

/* The length of the name in NAME=value, or 0 if there is no name. */
KR_UNUSED static size_t kr_exec_name_len(KrStrView s) {
    const uint8_t* end = s.len == 0 ? NULL : (const uint8_t*)memchr(s.ptr, '=', s.len);
    return end == NULL ? 0 : (size_t)(end - s.ptr);
}

KR_UNUSED static int kr_exec_env(const KrExec* job, KrExecList* l) {
    extern char** environ;
    for (size_t i = 0; i < job->env_count; i++) {
        if (kr_exec_name_len(job->env[i]) == 0) return EINVAL;
        int err = kr_exec_list_add(l, job->env[i]);
        if (err != 0) return err;
    }
    for (char** e = environ; job->keep_env && e != NULL && *e != NULL; e++) {
        KrStrView own = kr_strview_lit(*e, strlen(*e));
        size_t name = kr_exec_name_len(own);
        bool replaced = false;
        for (size_t i = 0; i < job->env_count && !replaced; i++) {
            replaced = kr_exec_name_len(job->env[i]) == name && memcmp(job->env[i].ptr, *e, name) == 0;
        }
        if (!replaced) kr_exec_list_add(l, own);
    }
    return 0;
}

/* ---- Starting ---- */

/* Whether a file can be run. `posix_spawn` says so too, but under some emulators
 * it reports success for a file that is not there. */
KR_UNUSED static int kr_exec_check(KrStrView dir, const char* file) {
    KrStr path = {NULL, 0, 0};
    if (dir.len > 0 && file[0] != '/') {
        kr_text_add(&path, dir);
        kr_text_add(&path, kr_strview_lit("/", 1));
    }
    kr_text_add(&path, kr_strview_lit(file, strlen(file) + 1u));
    struct stat st;
    int err = access((const char*)path.ptr, X_OK) == 0 ? 0 : errno;
    if (err == 0 && stat((const char*)path.ptr, &st) == 0 && !S_ISREG(st.st_mode)) err = EACCES;
    kr_str_drop(&path);
    return err;
}

#if defined(__linux__)
/* Closes all files with these numbers. */
KR_UNUSED static void kr_exec_close(unsigned from, unsigned to) {
    if (from > to) return;
#if defined(SYS_close_range)
    if (syscall(SYS_close_range, from, to, 0) == 0) return;
#endif
    /* Before Linux 5.9. All files of this program close by themselves, so this is only for
     * those that whoever started it has left open. */
    for (unsigned fd = from; fd <= to && fd < 65536; fd++) close((int)fd);
}
#endif

/* What a new process needs to become the other program. */
typedef struct KrExecChild {
    const char* file;
    const char* dir; /* empty for the current one */
    const int* fds;
    char** argv;
    char** envp;
    rlim_t files; /* its limit of open files */
    const posix_spawn_file_actions_t* actions;
    const posix_spawnattr_t* attr;
} KrExecChild;

/* The new process becomes the other program, or this returns why it could not. Other threads
 * can have held any lock when the process was made, so there may only be system calls here. */
KR_UNUSED KR_NOINLINE static int kr_exec_become(const KrExecChild* c, int keep) {
    struct rlimit files;
    for (int i = 0; i < 3; i++) {
        if (dup2(c->fds[i], i) < 0) return errno;
    }
#if defined(__APPLE__)
    (void)keep;
    if (getrlimit(RLIMIT_NOFILE, &files) != 0) return errno;
    files.rlim_cur = c->files;
    if (setrlimit(RLIMIT_NOFILE, &files) != 0) return errno;
    /* With POSIX_SPAWN_SETEXEC this makes no new process, it changes this one. */
    return posix_spawn(NULL, c->file, c->actions, c->attr, c->argv, c->envp);
#else
    /* The same as `posix_spawn` does. */
    if (setpgid(0, 0) != 0) return errno;
    if (c->dir[0] != 0 && chdir(c->dir) != 0) return errno;
    /* `keep` closes by itself. */
    kr_exec_close(3, (unsigned)keep - 1u);
    kr_exec_close((unsigned)keep + 1u, UINT_MAX);
    if (getrlimit(RLIMIT_NOFILE, &files) != 0) return errno;
    files.rlim_cur = c->files;
    if (setrlimit(RLIMIT_NOFILE, &files) != 0) return errno;
    /* Until here all signals were blocked, so no handler of this program has run. `sigaction`
     * takes a lock for SIGABRT, which another thread may have held. So this asks Linux itself.
     * All zero is the normal setting, and Linux knows 64 signals. Some cannot be changed. */
    static const uint64_t normal[8];
    for (int i = 1; i <= 64; i++) syscall(SYS_rt_sigaction, i, normal, NULL, (size_t)8);
    sigset_t none;
    sigemptyset(&none);
    if (sigprocmask(SIG_SETMASK, &none, NULL) != 0) return errno;
    execve(c->file, c->argv, c->envp);
    return errno;
#endif
}

/* Like `posix_spawn`, which cannot give the other program another limit of open files. This
 * program cannot lower its own for a moment either: then other tasks could open nothing. */
KR_UNUSED static int kr_exec_fork(pid_t* pid, const KrExecChild* c) {
    int ends[2] = {-1, -1};
    int err = kr_sys_pipe(ends); /* it closes when the other program starts */
    sigset_t all;
    sigset_t before;
    sigfillset(&all);
    if (err == 0) {
        pthread_sigmask(SIG_SETMASK, &all, &before);
#if defined(__linux__)
        *pid = vfork(); /* fast, also if this program uses a lot of memory */
#else
        *pid = fork();
#endif
        if (*pid == 0) {
            int why = kr_exec_become(c, ends[1]);
            ssize_t n = write(ends[1], &why, sizeof(why));
            (void)n;
            _exit(127);
        }
        if (*pid < 0) err = errno;
        pthread_sigmask(SIG_SETMASK, &before, NULL);
    }
    kr_sys_close(&ends[1]);
    if (err == 0) {
        int why;
        ssize_t n;
        do n = read(ends[0], &why, sizeof(why));
        while (n < 0 && errno == EINTR);
        if (n == (ssize_t)sizeof(why)) {
            err = why;
            while (waitpid(*pid, NULL, 0) < 0 && errno == EINTR) {}
        }
    }
    kr_sys_close(&ends[0]);
    return err;
}

/* Tries one file. */
KR_UNUSED static int kr_exec_try(pid_t* pid, const char* file, KrStrView dir, const int fds[3],
                                 char** argv, char** envp) {
    int err = kr_exec_check(dir, file);
    if (err != 0) return err;
    KrStr dir_name;
    err = kr_sys_name(dir, &dir_name);
    if (err != 0) return err;
    posix_spawn_file_actions_t files;
    posix_spawnattr_t attr;
    err = posix_spawn_file_actions_init(&files);
    if (err != 0) goto no_files;
    err = posix_spawnattr_init(&attr);
    if (err != 0) goto no_attr;

    rlim_t limit = atomic_load(&kr_sys_files_before);
    for (int i = 0; i < 3 && err == 0; i++) {
        /* `kr_exec_become` has already moved them, so then this only keeps them open. */
        err = posix_spawn_file_actions_adddup2(&files, limit == 0 ? fds[i] : i, i);
    }
    if (err == 0 && dir.len > 0) {
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations" /* macOS 26 has a new name */
        err = posix_spawn_file_actions_addchdir_np(&files, (const char*)dir_name.ptr);
#pragma clang diagnostic pop
    }
    /* Close every other file, also those that whoever started us left open. */
    short flags = POSIX_SPAWN_SETPGROUP | POSIX_SPAWN_SETSIGDEF | POSIX_SPAWN_SETSIGMASK;
#if defined(__APPLE__)
    flags |= POSIX_SPAWN_CLOEXEC_DEFAULT;
#elif defined(__GLIBC__)
#if __GLIBC_PREREQ(2, 34)
    if (err == 0) err = posix_spawn_file_actions_addclosefrom_np(&files, 3);
#endif
#endif
    sigset_t all;
    sigset_t none;
    sigfillset(&all);
    sigdelset(&all, SIGKILL);
    sigdelset(&all, SIGSTOP);
    sigemptyset(&none);
    if (err == 0) err = posix_spawnattr_setflags(&attr, flags);
    if (err == 0) err = posix_spawnattr_setpgroup(&attr, 0);
    if (err == 0) err = posix_spawnattr_setsigdefault(&attr, &all);
    if (err == 0) err = posix_spawnattr_setsigmask(&attr, &none);
    if (err == 0 && limit == 0) {
        err = posix_spawn(pid, file, &files, &attr, argv, envp);
    } else if (err == 0) {
#if defined(__APPLE__)
        err = posix_spawnattr_setflags(&attr, (short)(flags | POSIX_SPAWN_SETEXEC));
#endif
        KrExecChild child = {file, (const char*)dir_name.ptr, fds, argv, envp, limit, &files, &attr};
        if (err == 0) err = kr_exec_fork(pid, &child);
    }

    posix_spawnattr_destroy(&attr);
no_attr:
    posix_spawn_file_actions_destroy(&files);
no_files:
    kr_str_drop(&dir_name);
    return err;
}

/* A name without a / is looked up in the folders of PATH. `posix_spawnp` can do
 * that too, but on macOS it gives a file it cannot run to a shell. Folders that do
 * not start with / are skipped, so a file in the current folder cannot take the
 * place of a normal program. */
KR_UNUSED static int kr_exec_start(pid_t* pid, KrStrView dir, const int fds[3], char** argv,
                                   char** envp) {
    if (dir.len > 0) {
        KrStr name;
        struct stat st;
        int err = kr_sys_name(dir, &name);
        if (err != 0) return err;
        if (stat((const char*)name.ptr, &st) != 0) err = errno;
        else if (!S_ISDIR(st.st_mode)) err = ENOTDIR;
        kr_str_drop(&name);
        if (err != 0) return err;
    }
    if (strchr(argv[0], '/') != NULL) return kr_exec_try(pid, argv[0], dir, fds, argv, envp);
    const char* path = getenv("PATH");
    if (path == NULL) path = "/usr/bin:/bin";
    int result = ENOENT;
    KrSplit folders = kr_text_split(kr_strview_lit(path, strlen(path)), kr_strview_lit(":", 1));
    KrStrView folder;
    while (argv[0][0] != 0 && kr_split_next(&folders, &folder)) {
        if (folder.len == 0 || folder.ptr[0] != '/') continue;
        KrStr file = {NULL, 0, 0};
        kr_text_add(&file, folder);
        kr_text_add(&file, kr_strview_lit("/", 1));
        kr_text_add(&file, kr_strview_lit(argv[0], strlen(argv[0]) + 1u));
        int err = kr_exec_try(pid, (const char*)file.ptr, dir, fds, argv, envp);
        kr_str_drop(&file);
        if (err == EACCES) result = err; /* keep looking, but this says more than "not found" */
        if (err != ENOENT && err != ENOTDIR && err != EACCES) return err;
    }
    return result;
}

/* ---- Waiting ---- */

/* Whether the program has ended. This leaves it as a zombie, so its number cannot
 * go to a new process before we have stopped its group. */
KR_UNUSED static bool kr_exec_ended(pid_t pid, bool wait) {
    siginfo_t info;
    int r;
    do {
        memset(&info, 0, sizeof(info));
        r = waitid(P_PID, (id_t)pid, &info, WEXITED | WNOWAIT | (wait ? 0 : WNOHANG));
    } while (r != 0 && errno == EINTR);
    return r != 0 || info.si_pid != 0;
}

/* Writes what fits. A program may close its input early. That is not an error, and
 * must not end this program with SIGPIPE. */
KR_UNUSED static void kr_exec_feed(int* fd, KrStrView input, size_t* sent) {
    int err = 0;
#if defined(__linux__)
    sigset_t only_pipe;
    sigset_t before;
    sigset_t waiting;
    sigemptyset(&only_pipe);
    sigaddset(&only_pipe, SIGPIPE);
    pthread_sigmask(SIG_BLOCK, &only_pipe, &before);
    sigpending(&waiting);
    bool was_waiting = sigismember(&waiting, SIGPIPE) == 1;
#endif
    while (*sent < input.len && err == 0) {
        ssize_t n = kr_sys_write(*fd, input.ptr + *sent, input.len - *sent);
        if (n < 0) err = errno;
        else *sent += (size_t)n;
    }
#if defined(__linux__)
    if (err == EPIPE && !was_waiting) {
        /* Take the signal away again. */
        const struct timespec now = {0, 0};
        while (sigtimedwait(&only_pipe, NULL, &now) < 0 && errno == EINTR) {}
    }
    pthread_sigmask(SIG_SETMASK, &before, NULL);
#endif
    if (err != EAGAIN) kr_sys_close(fd);
}

/* Reads once. Returns how many bytes that gave. At the end it closes `fd`. */
KR_UNUSED static size_t kr_exec_take(int* fd, KrStr* to, size_t max, KrExecDone* done) {
    if (*fd < 0) return 0;
    uint8_t part[16384];
    size_t room = max - (done->out.len + done->err.len);
    size_t want = room < sizeof(part) ? room + 1u : sizeof(part);
    ssize_t n = kr_sys_read(*fd, part, want);
    if (n < 0 && errno == EAGAIN) return 0;
    if (n <= 0) {
        kr_sys_close(fd);
        return 0;
    }
    size_t got = (size_t)n;
    if (got > room) {
        done->too_much_output = true;
        got = room;
    }
    kr_text_add(to, (KrStrView){part, got});
    return (size_t)n;
}

/* A pipe holds at most this much. */
#define KR_EXEC_PIPE_MOST ((size_t)1 << 20)

/* Feeds and reads the program until it ends or has to be stopped. */
KR_UNUSED static void kr_exec_follow(pid_t pid, const KrExec* job, int fds[3], KrExecDone* done) {
    int64_t start = kr_time_timer_ns();
    size_t sent = 0;
    int nap = 1;
    if (job->input.len == 0) kr_sys_close(&fds[0]);
    while (!kr_exec_ended(pid, false)) {
        int64_t left = INT_MAX;
        if (job->timeout_ms >= 0) {
            left = job->timeout_ms - (kr_time_timer_ns() - start) / 1000000;
            if (left <= 0) {
                done->timed_out = true;
                break;
            }
        }
        /* The program can end while something it started still has the pipes open,
         * or close them and go on. So also look at the program itself, every 20 ms
         * at most. A closed pipe has number -1, which `poll` skips. */
        struct pollfd p[3] = {{fds[0], POLLOUT, 0}, {fds[1], POLLIN, 0}, {fds[2], POLLIN, 0}};
        int ready = poll(p, 3, left < nap ? (int)left : nap);
        nap = ready > 0 ? 1 : nap < 10 ? nap * 2 : 20;
        if (ready <= 0) continue;
        if (p[0].revents != 0) kr_exec_feed(&fds[0], job->input, &sent);
        if (p[1].revents != 0) kr_exec_take(&fds[1], &done->out, job->max_output, done);
        if (p[2].revents != 0) kr_exec_take(&fds[2], &done->err, job->max_output, done);
        if (done->too_much_output) break;
    }
    /* First everything in its group, and only then the program itself is removed. */
    kill(-pid, SIGKILL);
    kill(pid, SIGKILL);
    kr_exec_ended(pid, true);
    /* Read what is left in the pipes, but not more than fits in them, in case a
     * program that got away keeps writing. */
    for (int i = 1; i < 3; i++) {
        size_t taken = 0;
        while (taken < KR_EXEC_PIPE_MOST && !done->too_much_output) {
            size_t n = kr_exec_take(&fds[i], i == 1 ? &done->out : &done->err, job->max_output, done);
            if (n == 0) break;
            taken += n;
        }
    }
}

/* Runs the program. An error means that it did not start. If it did start, the
 * result is 0, and `done` says how it ended. Always drop `done`. */
KR_UNUSED static int kr_exec(const KrExec* job, KrExecDone* done) {
    memset(done, 0, sizeof(*done));
    if (job->arg_count == 0) return EINVAL;
    KrExecList args = {{NULL, 0, 0}, 0, NULL};
    KrExecList env = {{NULL, 0, 0}, 0, NULL};
    int in[2] = {-1, -1};
    int out[2] = {-1, -1};
    int errors[2] = {-1, -1};
    pid_t pid = 0;
    int err = 0;
    for (size_t i = 0; i < job->arg_count && err == 0; i++) err = kr_exec_list_add(&args, job->args[i]);
    if (err == 0) err = kr_exec_env(job, &env);
    if (err == 0) err = kr_sys_pipe(in);
    if (err == 0) err = kr_sys_pipe(out);
    if (err == 0) err = kr_sys_pipe(errors);
    if (err == 0) err = kr_sys_no_wait(in[1]);
    if (err == 0) err = kr_sys_no_wait(out[0]);
    if (err == 0) err = kr_sys_no_wait(errors[0]);
#if defined(__APPLE__)
    if (err == 0 && fcntl(in[1], F_SETNOSIGPIPE, 1) != 0) err = errno;
#endif
    if (err == 0) {
        /* If whoever started us ignores SIGCHLD, the system throws exit codes away. */
        struct sigaction child;
        if (sigaction(SIGCHLD, NULL, &child) == 0 && child.sa_handler == SIG_IGN) {
            signal(SIGCHLD, SIG_DFL);
        }
        const int fds[3] = {in[0], out[1], errors[1]};
        err = kr_exec_start(&pid, job->dir, fds, kr_exec_list_items(&args), kr_exec_list_items(&env));
    }
    kr_sys_close(&in[0]);
    kr_sys_close(&out[1]);
    kr_sys_close(&errors[1]);
    if (err == 0) {
        int fds[3] = {in[1], out[0], errors[0]};
        kr_exec_follow(pid, job, fds, done);
        in[1] = fds[0];
        out[0] = fds[1];
        errors[0] = fds[2];
        int status = 0;
        pid_t got;
        do got = waitpid(pid, &status, 0);
        while (got < 0 && errno == EINTR);
        done->signal = got == pid && WIFSIGNALED(status) ? WTERMSIG(status) : 0;
        done->code = got == pid && WIFEXITED(status) ? WEXITSTATUS(status) : -1;
    }
    kr_sys_close(&in[1]);
    kr_sys_close(&out[0]);
    kr_sys_close(&errors[0]);
    kr_exec_list_drop(&args);
    kr_exec_list_drop(&env);
    return err;
}

#endif
