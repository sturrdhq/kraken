/* The only part of the website's container that stays root. It starts the website as a user without any rights, and
 * does the jobs of the playground for it.
 *
 *   launcher PROGRAM [ARGUMENTS]    PROGRAM is the website
 *
 * Only root can give each job a user of its own, and end everything of that user. So something has to be root. This
 * program is small, and all that the website can ask for is "compile and run this text" and "format this text", see
 * launcher.h. If somebody takes over the website, these two requests are what they get.
 *
 * One process waits for requests. It reads a whole request before the job gets one of the places, so requests that
 * never end can't take them. For each job it starts a worker, which makes one job:
 *
 *   1. The folder JOBS/UID belongs to root, and has only main.kr.
 *   2. `sandbox` runs each stage, with fixed arguments. See sandbox.c.
 *   3. Everything of the job's user ends, and the folder is deleted.
 *   4. The website gets the answer.
 *
 * The place and the user are free again when the worker has ended, so nothing is left of a job when the next one
 * starts. If a worker is killed, the first process starts another one that only cleans up.
 *
 * Root never looks into a folder that the user of a job could write to. A helper with this user empties it, and root
 * deletes the empty folder.
 *
 * If the website ends, so does the launcher, and with it the container. Pier then starts both again. */
#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <grp.h>
#include <linux/capability.h>
#include <poll.h>
#include <signal.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/prctl.h>
#include <sys/random.h>
#include <sys/resource.h>
#include <sys/signalfd.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#include "launcher.h"

/* The user of the website. The sandbox uses 20000 to 39999. */
#define SITE 10001
#define FIRST_USER 20000
#define USERS 10000
/* The sandbox also ends a job as this user: it can stop the job, and the job can't stop it. */
#define CLEANER(uid) ((uid) + 10000)

#define JOBS "/run/jobs"
#define DATA "/var/lib/kraken-site"
#define SANDBOX "/usr/local/bin/sandbox"

/* As many as MAX_JOBS in server/runner.kr. With the memory limits of the sandbox, two fit into the container. */
#define PLACES 2
/* Requests that are being read or wait for a place. */
#define MOST_ASKING 8

#define READ_MS 2000  /* for a whole request */
#define WAIT_MS 5000  /* for a place */
#define WRITE_MS 5000 /* for the whole answer */
/* The sandbox has shorter limits and ends by itself. This is only for one that doesn't. */
#define COMPILE_MS 13000
#define RUN_MS 8000

#define COUNT(a) (sizeof(a) / sizeof((a)[0]))

static __attribute__((format(printf, 1, 2))) void say(const char* format, ...) {
    char line[512];
    va_list more;
    va_start(more, format);
    vsnprintf(line, sizeof(line), format, more);
    va_end(more);
    dprintf(2, "launcher: %s\n", line);
}

static _Noreturn void give_up(const char* what) {
    say("%s: %s", what, strerror(errno));
    _exit(1);
}

static int64_t now_ms(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (int64_t)t.tv_sec * 1000 + t.tv_nsec / 1000000;
}

/* What `poll` can wait at most until `until`. */
static int left_ms(int64_t until) {
    int64_t left = until - now_ms();
    return left < 0 ? 0 : left > 60000 ? 60000 : (int)left;
}

/* ---- rights ---------------------------------------------------------------- */

/* What the launcher and the sandbox need of root: to give a folder to a job, to open it, to change the user, and to
 * end the processes of others. */
static const int NEEDED[] = {CAP_CHOWN, CAP_DAC_OVERRIDE, CAP_KILL, CAP_SETGID, CAP_SETUID};

static void set_rights(uint32_t now) {
    struct __user_cap_header_struct head = {.version = _LINUX_CAPABILITY_VERSION_3, .pid = 0};
    /* All that are needed are in the first 32. */
    struct __user_cap_data_struct data[2] = {{.effective = now, .permitted = now, .inheritable = 0}, {0}};
    if (syscall(SYS_capset, &head, data) != 0) give_up("capset");
}

/* Gives up every right that isn't in NEEDED, also for all programs that are started later. */
static void drop_rights(void) {
    uint32_t keep = 0;
    for (size_t i = 0; i < COUNT(NEEDED); i++) keep |= 1u << NEEDED[i];
    if (prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0) give_up("PR_SET_NO_NEW_PRIVS");
    for (int cap = 0; cap < 64; cap++) {
        int has = prctl(PR_CAPBSET_READ, cap, 0, 0, 0);
        if (has < 0) break; /* this Linux has no more */
        if (has == 0 || (cap < 32 && (keep >> cap & 1) != 0)) continue;
        if (prctl(PR_CAPBSET_DROP, cap, 0, 0, 0) != 0) give_up("PR_CAPBSET_DROP");
    }
    if (prctl(PR_CAP_AMBIENT, PR_CAP_AMBIENT_CLEAR_ALL, 0, 0, 0) != 0) give_up("PR_CAP_AMBIENT");
    set_rights(keep);
}

/* Changes to a user without rights, and makes sure that there is no way back. */
static void become(uid_t uid) {
    if (setgroups(0, NULL) != 0 || setresgid(uid, uid, uid) != 0 || setresuid(uid, uid, uid) != 0) {
        give_up("could not change the user");
    }
    set_rights(0);
    if (setuid(0) == 0 || setgid(0) == 0) {
        errno = EPERM;
        give_up("could become root again");
    }
}

/* Makes a new process that ends with its parent. 0 in the new one, as `fork`. It has no signals of the parent. */
static pid_t start(void) {
    pid_t parent = getpid();
    pid_t pid = fork();
    if (pid != 0) return pid;
    sigset_t none;
    sigemptyset(&none);
    sigprocmask(SIG_SETMASK, &none, NULL);
    signal(SIGPIPE, SIG_DFL);
    if (prctl(PR_SET_PDEATHSIG, SIGKILL) != 0) give_up("PR_SET_PDEATHSIG");
    if (getppid() != parent) _exit(1); /* it ended before the line above */
    return 0;
}

/* Linux forgets PR_SET_PDEATHSIG when the user changes. */
static void end_with(pid_t parent) {
    if (prctl(PR_SET_PDEATHSIG, SIGKILL) != 0) give_up("PR_SET_PDEATHSIG");
    if (getppid() != parent) _exit(1);
}

static void close_from(unsigned int first) {
    if (syscall(SYS_close_range, first, ~0u, 0) != 0) give_up("close_range");
}

/* Waits for one process, and says if it ended well. */
static bool ended_well(pid_t pid) {
    int code = 0;
    while (waitpid(pid, &code, 0) < 0) {
        if (errno != EINTR) return false;
    }
    return WIFEXITED(code) && WEXITSTATUS(code) == 0;
}

/* ---- the folder of a job ----------------------------------------------------- */

static void name_folder(char to[64], uid_t uid) { snprintf(to, 64, JOBS "/%u", (unsigned)uid); }

/* The next name in an open folder that isn't the folder itself or the one above. */
static const char* next_name(DIR* folder) {
    for (struct dirent* e; (e = readdir(folder)) != NULL;) {
        if (strcmp(e->d_name, ".") != 0 && strcmp(e->d_name, "..") != 0) return e->d_name;
    }
    return NULL;
}

/* Lets the user of a job look into a folder again that the job has closed, and change what is in it. If it doesn't
 * work, the next step fails too. The callers have deleted links before, so this is none. */
static void open_up(int in, const char* name) { (void)!fchmodat(in, name, 0700, 0); }

/* Opens a folder to look through it. */
static DIR* look_into(int in, const char* name) {
    if (strcmp(name, ".") != 0) open_up(in, name);
    int fd = openat(in, name, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    DIR* folder = fd < 0 ? NULL : fdopendir(fd);
    if (folder == NULL) give_up("could not open a folder of a job");
    return folder;
}

/* Deletes a file, a link or an empty folder. Never what a link leads to. */
static bool delete_one(int in, const char* name) {
    return unlinkat(in, name, 0) == 0 || unlinkat(in, name, AT_REMOVEDIR) == 0;
}

/* Deletes everything in the open folder `top`. This runs as the user of the job.
 *
 * It doesn't go down into a folder that is in another one, because that can be deeper than any path or stack.
 * Instead, such a folder moves up into `top` under a new name, until there is none left. */
static void empty(int top) {
    unsigned long names = 0;
    for (bool again = true; again;) {
        again = false;
        bool less = false; /* each round has to get further */
        DIR* all = look_into(top, ".");
        for (const char* name; (name = next_name(all)) != NULL;) {
            if (delete_one(top, name)) {
                less = true;
                continue;
            }
            again = true;
            DIR* folder = look_into(top, name);
            for (const char* inner; (inner = next_name(folder)) != NULL;) {
                if (delete_one(dirfd(folder), inner)) {
                    less = true;
                    continue;
                }
                /* To move a folder, its user needs the right to write into it. */
                open_up(dirfd(folder), inner);
                char moved[64];
                int failed;
                do {
                    snprintf(moved, sizeof(moved), "moved-%lu", names++);
                    failed = renameat2(dirfd(folder), inner, top, moved, RENAME_NOREPLACE);
                } while (failed != 0 && errno == EEXIST);
                if (failed == 0) less = true;
            }
            closedir(folder);
            if (unlinkat(top, name, AT_REMOVEDIR) == 0) less = true;
        }
        closedir(all);
        if (again && !less) {
            errno = ENOTEMPTY;
            give_up("could not empty the folder of a job");
        }
    }
}

/* Runs one of the two helpers that clean up with the user of the job, and says if it ended well. */
static bool help(uid_t uid, bool kill_all) {
    pid_t parent = getpid();
    pid_t pid = start();
    if (pid < 0) return false;
    if (pid > 0) return ended_well(pid);
    close_from(3);
    if (kill_all) {
        /* As in the sandbox: with this user as the effective one only, this process can stop the job, and the job
         * can't stop this process. */
        uid_t own = CLEANER(uid);
        if (setresgid(own, own, own) != 0 || setgroups(0, NULL) != 0 || setresuid(own, uid, own) != 0) {
            give_up("could not change the user to end a job");
        }
        end_with(parent);
        if (kill(-1, SIGKILL) != 0 && errno != ESRCH && errno != EPERM) give_up("could not end a job");
        _exit(0);
    }
    become(uid);
    end_with(parent);
    char folder[64];
    name_folder(folder, uid);
    /* Only root can change what is in JOBS, so this is the folder and no link. */
    int top = chmod(folder, 0700) == 0 ? open(folder, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC) : -1;
    if (top < 0) give_up("could not open the folder of a job");
    empty(top);
    _exit(0);
}

/* Ends everything that runs as the user of a job, and deletes its folder. Says if nothing is left. */
static bool clean_up(uid_t uid) {
    char folder[64], source[80];
    name_folder(folder, uid);
    snprintf(source, sizeof(source), "%s/main.kr", folder);
    for (int tries = 0; tries < 200; tries++) {
        if (tries > 0) poll(NULL, 0, 10);
        bool killed = help(uid, true);
        /* What the sandbox has left behind, if it was killed. */
        while (waitpid(-1, NULL, WNOHANG) > 0) {}
        if (!killed) continue;
        struct stat st;
        if (lstat(folder, &st) != 0) return errno == ENOENT;
        if (st.st_uid == 0) {
            /* The job never got it, so nobody else has been in there. */
            if (unlink(source) != 0 && errno != ENOENT) return false;
        } else if (st.st_uid != uid || !help(uid, false)) {
            continue;
        }
        if (rmdir(folder) == 0) return true;
    }
    return false;
}

/* ---- a worker: one job --------------------------------------------------------- */

typedef struct Text {
    unsigned char* bytes;
    size_t len;
} Text;

typedef struct Ended {
    char stage;
    int code;
    Text out, err;
} Ended;

/* An answer that has nothing of a job in it, only why there is none. */
static Ended problem(char stage, const char* why) {
    Ended e = {.stage = stage, .code = 125};
    char line[256];
    int len = snprintf(line, sizeof(line), "launcher: %s\n", why);
    e.err.bytes = (unsigned char*)strdup(line);
    e.err.len = e.err.bytes == NULL ? 0 : (size_t)len;
    return e;
}

static Ended problem_now(char stage, const char* what) {
    char why[200];
    snprintf(why, sizeof(why), "%s: %s", what, strerror(errno));
    return problem(stage, why);
}

/* Writes main.kr into the new folder of the job. */
static bool write_source(const char* folder, Text source) {
    int in = open(folder, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    int fd = in < 0 ? -1 : openat(in, "main.kr", O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0644);
    if (in >= 0) close(in);
    if (fd < 0) return false;
    size_t done = 0;
    while (done < source.len) {
        ssize_t n = write(fd, source.bytes + done, source.len - done);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) break;
        done += (size_t)n;
    }
    return close(fd) == 0 && done == source.len;
}

/* Runs one stage in the sandbox and collects what it says. */
static Ended run_stage(char stage, const char* name, const char* folder, uid_t uid, int most_ms) {
    int out[2], err[2];
    if (pipe2(out, O_CLOEXEC) != 0) return problem_now(stage, "pipe");
    if (pipe2(err, O_CLOEXEC) != 0) {
        close(out[0]);
        close(out[1]);
        return problem_now(stage, "pipe");
    }
    int64_t until = now_ms() + most_ms;
    pid_t pid = start();
    if (pid == 0) {
        if (dup2(out[1], 1) < 0 || dup2(err[1], 2) < 0) _exit(125);
        close_from(3);
        char user[16];
        snprintf(user, sizeof(user), "%u", (unsigned)uid);
        char* args[] = {"sandbox", (char*)name, (char*)folder, user, NULL};
        char* env[] = {"TMPDIR=" JOBS, "PATH=/usr/local/bin:/usr/bin", NULL};
        execve(SANDBOX, args, env);
        dprintf(2, "could not start " SANDBOX ": %s\n", strerror(errno));
        _exit(125);
    }
    int problem_code = errno;
    close(out[1]);
    close(err[1]);
    Ended e = {.stage = stage};
    e.out.bytes = malloc(MOST_OUTPUT);
    e.err.bytes = malloc(MOST_OUTPUT);
    const char* wrong = NULL;
    if (pid < 0) {
        errno = problem_code;
        wrong = "fork";
    } else if (e.out.bytes == NULL || e.err.bytes == NULL) {
        wrong = "malloc";
    }
    struct pollfd from[2] = {{out[0], POLLIN, 0}, {err[0], POLLIN, 0}};
    Text* to[2] = {&e.out, &e.err};
    while (wrong == NULL && (from[0].fd >= 0 || from[1].fd >= 0)) {
        int wait = left_ms(until);
        int ready = wait == 0 ? 0 : poll(from, 2, wait);
        if (ready < 0 && errno == EINTR) continue;
        if (ready <= 0) {
            errno = ready == 0 ? ETIME : errno;
            wrong = "the sandbox";
        }
        for (int i = 0; i < 2 && wrong == NULL; i++) {
            if (from[i].fd < 0 || from[i].revents == 0) continue;
            size_t room = MOST_OUTPUT - to[i]->len;
            if (room == 0) {
                errno = EMSGSIZE;
                wrong = "the sandbox";
                break;
            }
            ssize_t n = read(from[i].fd, to[i]->bytes + to[i]->len, room);
            if (n > 0) to[i]->len += (size_t)n;
            else if (n == 0 || errno != EINTR) from[i].fd = -1;
        }
    }
    int code = 0;
    pid_t had = 0;
    while (wrong == NULL && (had = waitpid(pid, &code, WNOHANG)) != pid) {
        if (had < 0 && errno != EINTR) wrong = "waitpid";
        else if (left_ms(until) == 0) {
            errno = ETIME;
            wrong = "the sandbox";
        } else {
            poll(NULL, 0, 1);
        }
    }
    close(out[0]);
    close(err[0]);
    if (wrong != NULL) {
        problem_code = errno;
        if (pid > 0) {
            kill(pid, SIGKILL);
            while (waitpid(pid, NULL, 0) < 0 && errno == EINTR) {}
        }
        free(e.out.bytes);
        free(e.err.bytes);
        errno = problem_code;
        return problem_now(stage, wrong);
    }
    if (!WIFEXITED(code)) {
        free(e.out.bytes);
        free(e.err.bytes);
        return problem(stage, "the sandbox was killed");
    }
    e.code = WEXITSTATUS(code);
    return e;
}

/* Sends the whole answer, or gives up after WRITE_MS. */
static void answer(int fd, const Ended* e) {
    unsigned char head[ANSWER_HEAD];
    memcpy(head, ANSWER, 4);
    head[4] = (unsigned char)e->stage;
    head[5] = (unsigned char)e->code;
    put_length(head + 6, (uint32_t)e->out.len);
    put_length(head + 10, (uint32_t)e->err.len);
    const Text parts[] = {{head, sizeof(head)}, e->out, e->err};
    int64_t until = now_ms() + WRITE_MS;
    for (size_t i = 0; i < COUNT(parts); i++) {
        for (size_t done = 0; done < parts[i].len;) {
            ssize_t n = send(fd, parts[i].bytes + done, parts[i].len - done, MSG_NOSIGNAL | MSG_DONTWAIT);
            if (n > 0) {
                done += (size_t)n;
                continue;
            }
            if (n < 0 && errno == EINTR) continue;
            if (n < 0 && errno != EAGAIN) return;
            struct pollfd p = {fd, POLLOUT, 0};
            int wait = left_ms(until);
            if (wait == 0 || poll(&p, 1, wait) == 0) return;
        }
    }
}

static _Noreturn void work(int asked, char kind, Text source, uid_t uid) {
    /* The answer goes to 3. The requests of others and everything else are closed. */
    if (asked != 3 && dup2(asked, 3) < 0) give_up("dup2");
    close_from(4);
    signal(SIGPIPE, SIG_IGN);
    /* If the sandbox is killed, its processes belong to this one. */
    if (prctl(PR_SET_CHILD_SUBREAPER, 1) != 0) give_up("PR_SET_CHILD_SUBREAPER");
    fcntl(3, F_SETFD, FD_CLOEXEC);

    char folder[64];
    name_folder(folder, uid);
    Ended e;
    if (!write_source(folder, source)) e = problem_now(NOTHING, "main.kr");
    else if (kind == TO_FORMAT) e = run_stage(FORMATTED, "format", folder, uid, RUN_MS);
    else {
        e = run_stage(COMPILED, "compile", folder, uid, COMPILE_MS);
        if (e.code == 0) {
            free(e.out.bytes);
            free(e.err.bytes);
            e = run_stage(RAN, "run", folder, uid, RUN_MS);
        }
    }
    bool clean = clean_up(uid);
    answer(3, &e);
    _exit(clean ? 0 : 1);
}

/* ---- the first process ----------------------------------------------------------- */

typedef struct Asking {
    int fd; /* -1 if this one is free */
    bool whole;
    int64_t until;
    size_t got;
    unsigned char bytes[ASK_HEAD + MOST_TEXT + 1]; /* one more than allowed, to see if there is more */
} Asking;

typedef struct Place {
    pid_t pid; /* 0 if this one is free */
    uid_t uid;
    bool cleaning;
} Place;

static Asking asking[MOST_ASKING];
static Place places[PLACES];
static uid_t next_user;

static void leave(Asking* a) {
    close(a->fd);
    a->fd = -1;
}

/* Says why there is no job. The website can't make this wait: a short answer always has room, or it is lost. */
static void refuse(Asking* a, const char* why) {
    Ended e = problem(NOTHING, why);
    unsigned char all[ANSWER_HEAD + 256];
    memcpy(all, ANSWER, 4);
    all[4] = NOTHING;
    all[5] = 125;
    put_length(all + 6, 0);
    put_length(all + 10, (uint32_t)e.err.len);
    if (e.err.len > 0) memcpy(all + ANSWER_HEAD, e.err.bytes, e.err.len);
    (void)!send(a->fd, all, ANSWER_HEAD + e.err.len, MSG_NOSIGNAL | MSG_DONTWAIT);
    free(e.err.bytes);
    leave(a);
}

/* Reads what is there of a request. It is whole when the other side has closed its direction. */
static void read_more(Asking* a) {
    ssize_t n = read(a->fd, a->bytes + a->got, sizeof(a->bytes) - a->got);
    if (n < 0 && (errno == EINTR || errno == EAGAIN)) return;
    if (n < 0) {
        leave(a);
        return;
    }
    a->got += (size_t)n;
    size_t letters = a->got < 4 ? a->got : 4;
    if (memcmp(a->bytes, ASK, letters) != 0) {
        refuse(a, "this is no request");
        return;
    }
    if (a->got > 4 && a->bytes[4] != TO_RUN && a->bytes[4] != TO_FORMAT) {
        refuse(a, "there is no such job");
        return;
    }
    if (a->got >= ASK_HEAD) {
        uint32_t len = get_length(a->bytes + 5);
        if (len > MOST_TEXT || a->got > ASK_HEAD + (size_t)len) {
            refuse(a, "the program is too long");
            return;
        }
        if (n == 0 && a->got == ASK_HEAD + (size_t)len) {
            a->whole = true;
            a->until = now_ms() + WAIT_MS;
            return;
        }
    }
    if (n == 0) refuse(a, "the request is not complete");
}

/* Makes the folder of a job with a user that no other job has. If a folder could not be deleted, it is still there,
 * and its user isn't used again. */
static uid_t new_folder(void) {
    for (int i = 0; i < 100; i++) {
        uid_t uid = next_user;
        next_user = uid + 1 < FIRST_USER + USERS ? uid + 1 : FIRST_USER;
        char folder[64];
        name_folder(folder, uid);
        if (mkdir(folder, 0700) == 0) return uid;
        if (errno != EEXIST) return 0;
    }
    return 0;
}

static void start_job(Asking* a, Place* place) {
    uid_t uid = new_folder();
    if (uid == 0) {
        say("could not make a folder for a job: %s", strerror(errno));
        refuse(a, "there is no folder for the job");
        return;
    }
    Text source = {a->bytes + ASK_HEAD, a->got - ASK_HEAD};
    pid_t pid = start();
    if (pid == 0) work(a->fd, (char)a->bytes[4], source, uid);
    if (pid < 0) {
        say("could not start a job: %s", strerror(errno));
        char folder[64];
        name_folder(folder, uid);
        rmdir(folder);
        refuse(a, "the job could not start");
        return;
    }
    *place = (Place){.pid = pid, .uid = uid};
    leave(a);
}

/* A worker has ended. If it didn't end well, somebody else has to clean up. */
static void worker_ended(Place* place, int code) {
    bool well = WIFEXITED(code) && WEXITSTATUS(code) == 0;
    if (!well && !place->cleaning) {
        say("the worker of job %u did not end well, cleaning up", (unsigned)place->uid);
        pid_t pid = start();
        if (pid == 0) {
            close_from(3);
            if (prctl(PR_SET_CHILD_SUBREAPER, 1) != 0) give_up("PR_SET_CHILD_SUBREAPER");
            _exit(clean_up(place->uid) ? 0 : 1);
        }
        if (pid > 0) {
            place->pid = pid;
            place->cleaning = true;
            return;
        }
        say("could not clean up: %s", strerror(errno));
    }
    if (!well) say("the folder of job %u is still there, and its user isn't used again", (unsigned)place->uid);
    *place = (Place){0};
}

/* Jobs that were running when the container was stopped. */
static void clean_old_jobs(void) {
    if (mkdir(JOBS, 0711) != 0 && errno != EEXIST) give_up(JOBS);
    struct stat st;
    /* Others may only go through it: a job has to reach its own folder. */
    if (lstat(JOBS, &st) != 0 || !S_ISDIR(st.st_mode) || st.st_uid != 0 || chmod(JOBS, 0711) != 0) give_up(JOBS);
    DIR* all = opendir(JOBS);
    if (all == NULL) give_up(JOBS);
    for (struct dirent* e; (e = readdir(all)) != NULL;) {
        if (strcmp(e->d_name, ".") == 0 || strcmp(e->d_name, "..") == 0) continue;
        char* end;
        long uid = strtol(e->d_name, &end, 10);
        bool is_job = *end == '\0' && uid >= FIRST_USER && uid < FIRST_USER + USERS;
        if (!is_job || !clean_up((uid_t)uid)) say("could not delete " JOBS "/%.64s", e->d_name);
    }
    closedir(all);
}

/* Gives the folder of the database to the website, and its files if they belong to root, as they did when the website
 * was root itself. Nothing else runs yet, but the files can come from a website that somebody had taken over. So a
 * name that is a link isn't followed. */
static void give_data(void) {
    if (mkdir(DATA, 0700) != 0 && errno != EEXIST) give_up(DATA);
    int in = open(DATA, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    struct stat st;
    if (in < 0 || fstat(in, &st) != 0) give_up(DATA);
    if (st.st_uid != SITE && fchown(in, SITE, SITE) != 0) give_up(DATA);
    static const char* const FILES[] = {"site.db", "site.db-wal", "site.db-shm", "site.db-journal"};
    for (size_t i = 0; i < COUNT(FILES); i++) {
        if (fstatat(in, FILES[i], &st, AT_SYMLINK_NOFOLLOW) != 0 || st.st_uid == SITE) continue;
        if (!S_ISREG(st.st_mode) || st.st_nlink != 1 || st.st_uid != 0) {
            say(DATA "/%s is a link, no file, or somebody else's, so it keeps its owner", FILES[i]);
            continue;
        }
        if (fchownat(in, FILES[i], SITE, SITE, AT_SYMLINK_NOFOLLOW) != 0) give_up(FILES[i]);
    }
    close(in);
}

/* The socket is in a folder that only root and the website can open. */
static int listen_for_site(void) {
    if (mkdir(SOCKET_FOLDER, 0750) != 0 && errno != EEXIST) give_up(SOCKET_FOLDER);
    struct stat st;
    if (lstat(SOCKET_FOLDER, &st) != 0 || !S_ISDIR(st.st_mode) || st.st_uid != 0) give_up(SOCKET_FOLDER);
    if (chown(SOCKET_FOLDER, 0, SITE) != 0 || chmod(SOCKET_FOLDER, 0750) != 0) give_up(SOCKET_FOLDER);
    if (unlink(SOCKET_PATH) != 0 && errno != ENOENT) give_up(SOCKET_PATH);
    int fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC | SOCK_NONBLOCK, 0);
    struct sockaddr_un at = {.sun_family = AF_UNIX, .sun_path = SOCKET_PATH};
    if (fd < 0 || bind(fd, (struct sockaddr*)&at, sizeof(at)) != 0 || chown(SOCKET_PATH, 0, SITE) != 0 ||
        chmod(SOCKET_PATH, 0660) != 0 || listen(fd, 16) != 0) {
        give_up(SOCKET_PATH);
    }
    return fd;
}

static pid_t start_site(char** args) {
    pid_t parent = getpid();
    pid_t pid = start();
    if (pid < 0) give_up("could not start the website");
    if (pid > 0) return pid;
    close_from(3);
    struct rlimit no = {0, 0};
    if (setrlimit(RLIMIT_CORE, &no) != 0) give_up("setrlimit");
    become(SITE);
    end_with(parent);
    execv(args[0], args);
    give_up(args[0]);
}

/* Only the website may ask. Files that somebody sends along are closed by Linux, because `read` doesn't take them. */
static void take_visitor(int listening) {
    int fd = accept4(listening, NULL, NULL, SOCK_CLOEXEC | SOCK_NONBLOCK);
    if (fd < 0) return;
    struct ucred who;
    socklen_t len = sizeof(who);
    if (getsockopt(fd, SOL_SOCKET, SO_PEERCRED, &who, &len) == 0 && who.uid == SITE) {
        for (int i = 0; i < MOST_ASKING; i++) {
            if (asking[i].fd >= 0) continue;
            asking[i].fd = fd;
            asking[i].whole = false;
            asking[i].got = 0;
            asking[i].until = now_ms() + READ_MS;
            return;
        }
    }
    close(fd);
}

/* The request that has waited longest for a place. */
static Asking* longest_waiting(void) {
    Asking* first = NULL;
    for (int i = 0; i < MOST_ASKING; i++) {
        Asking* a = &asking[i];
        if (a->fd >= 0 && a->whole && (first == NULL || a->until < first->until)) first = a;
    }
    return first;
}

int main(int argc, char** argv) {
    if (argc < 2) {
        fprintf(stderr, "usage: launcher PROGRAM [ARGUMENTS]\n");
        return 2;
    }
    int spare;
    while ((spare = open("/dev/null", O_RDWR)) >= 0 && spare <= 2) {}
    if (spare < 0) return 1;
    if (dup2(spare, 0) < 0) give_up("dup2");
    close_from(3);
    if (geteuid() != 0) {
        fprintf(stderr, "launcher: must start as root\n");
        return 1;
    }
    umask(022);
    signal(SIGPIPE, SIG_IGN);
    drop_rights();
    if (prctl(PR_SET_CHILD_SUBREAPER, 1) != 0) give_up("PR_SET_CHILD_SUBREAPER");
    /* A preview and the public website are on the same computer, and Linux counts the processes of a user on all of
     * it. So they should not use the same users at the same time. */
    uint32_t random;
    if (getrandom(&random, sizeof(random), 0) != (ssize_t)sizeof(random)) give_up("getrandom");
    next_user = FIRST_USER + random % USERS;

    clean_old_jobs();
    give_data();
    for (int i = 0; i < MOST_ASKING; i++) asking[i].fd = -1;

    sigset_t signals;
    sigemptyset(&signals);
    sigaddset(&signals, SIGCHLD);
    sigaddset(&signals, SIGTERM);
    sigaddset(&signals, SIGINT);
    if (sigprocmask(SIG_BLOCK, &signals, NULL) != 0) give_up("sigprocmask");
    int signalled = signalfd(-1, &signals, SFD_CLOEXEC | SFD_NONBLOCK);
    if (signalled < 0) give_up("signalfd");
    int listening = listen_for_site();
    pid_t site = start_site(argv + 1);

    for (;;) {
        /* Places for the requests that are whole. */
        for (int i = 0; i < PLACES; i++) {
            Asking* a = places[i].pid == 0 ? longest_waiting() : NULL;
            if (a != NULL) start_job(a, &places[i]);
        }

        struct pollfd all[2 + MOST_ASKING];
        all[0] = (struct pollfd){signalled, POLLIN, 0};
        int64_t until = now_ms() + 60000;
        bool room = false;
        for (int i = 0; i < MOST_ASKING; i++) {
            Asking* a = &asking[i];
            /* Without POLLIN, Linux still says when the other side is gone. */
            all[2 + i] = (struct pollfd){a->fd, a->whole ? 0 : POLLIN, 0};
            if (a->fd < 0) room = true;
            else if (a->until < until) until = a->until;
        }
        /* If there is no room, others wait in the queue of the socket. */
        all[1] = (struct pollfd){room ? listening : -1, POLLIN, 0};
        if (poll(all, COUNT(all), left_ms(until)) < 0 && errno != EINTR) give_up("poll");

        struct signalfd_siginfo info;
        while (read(signalled, &info, sizeof(info)) == (ssize_t)sizeof(info)) {
            /* The website lets its visitors finish, and then ends. */
            if (info.ssi_signo != SIGCHLD) kill(site, SIGTERM);
        }
        int code;
        for (pid_t pid; (pid = waitpid(-1, &code, WNOHANG)) > 0;) {
            if (pid == site) {
                if (WIFSIGNALED(code)) say("the website was ended by signal %d", WTERMSIG(code));
                /* Everything that is still running ends with this process. */
                return WIFEXITED(code) ? WEXITSTATUS(code) : 128 + WTERMSIG(code);
            }
            for (int i = 0; i < PLACES; i++) {
                if (places[i].pid == pid) worker_ended(&places[i], code);
            }
        }
        for (int i = 0; i < MOST_ASKING; i++) {
            Asking* a = &asking[i];
            if (a->fd < 0) continue;
            short what = all[2 + i].fd == a->fd ? all[2 + i].revents : 0;
            if (!a->whole && what != 0) read_more(a);
            else if (a->whole && (what & (POLLHUP | POLLERR)) != 0) leave(a);
            if (a->fd >= 0 && now_ms() >= a->until) {
                refuse(a, a->whole ? "there was no place in time" : "the request took too long");
            }
        }
        if ((all[1].revents & POLLIN) != 0) take_visitor(listening);
    }
}
