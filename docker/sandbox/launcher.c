/* The only part of the website's container that stays root. It starts the website as a user without any rights, and
 * does the jobs of the playground for it.
 *
 *   launcher PROGRAM [ARGUMENTS]    PROGRAM is the website
 *
 * Only root can give each job a user of its own, and end everything of that user. So something has to be root. This
 * program is small, and all that the website can ask for is "compile and run this text", "format this text" and
 * "describe this package", see launcher.h. If somebody takes over the website, these three requests are what they get.
 *
 * The first process only starts others, says who gets a place, and ends what takes too long. It never touches what the
 * website sends. That matters: somebody can send an open file along with a request, and Linux closes it in the process
 * that reads the request. With some files, that takes as long as the sender wants. In Linux 6.8, this can also happen
 * to a process that closes any other Unix socket. So the first process closes none, and talks to the others with pipes.
 *
 * So for each connection, there is a process of its own, called a door. It waits for one visitor and does one job:
 *
 *   1. It reads the whole request. Only then, it asks the first process for a place, so requests that never end can't
 *      take one. With the place, it gets a user for the job, and the folder JOBS/UID, which belongs to root.
 *   2. `sandbox` runs each stage, with fixed arguments. See sandbox.c.
 *   3. Everything of the job's user ends, and the folder is deleted.
 *   4. The website gets the answer, and the door ends. The first process starts a new one.
 *
 * The place and the user are free again when the door has ended, so nothing is left of a job when the next one starts.
 * If a door is killed in the middle, another process cleans up, and only then they are free.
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
#include <sys/fsuid.h>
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

/* The website and each job have a user of their own, starting from a random one. A preview and the public website are
 * on the same computer, and Linux counts the processes of a user on all of it. So they should have different users. */
#define FIRST_SITE 10001
#define SITES 9000
#define FIRST_USER 20000
#define USERS 10000
/* The sandbox also ends a job as this user: it can stop the job, and the job can't stop it. */
#define CLEANER(uid) ((uid) + 10000)

#define JOBS "/run/jobs"
#define DATA "/var/lib/kraken-site"
/* The group that can use the database of the package index. Two versions of the website use it at the same time during a
 * deployment, and each has a user of its own. No job is in this group. */
#define PACKAGES_GROUP 10000
#define SANDBOX "/usr/local/bin/sandbox"

/* As many as MAX_JOBS in server/runner.kr. With the memory limits of the sandbox, two fit into the container. */
#define PLACES 2
/* Connections at the same time, also those that have a place. */
#define DOORS 8
/* The website has up to 256 threads. Pier gives the container 512 processes, and the jobs need up to 140 of them. */
#define SITE_PROCESSES 320

#define READ_MS 2000  /* for a whole request */
#define WAIT_MS 5000  /* for a place */
#define WRITE_MS 5000 /* for the whole answer */
/* The sandbox has shorter limits and ends by itself. This is only for one that doesn't. */
#define COMPILE_MS 13000
#define RUN_MS 8000
/* A door ends by itself after these times. If it doesn't, the first process kills it, this much later. */
#define SLACK_MS 1000
#define JOB_MS 60000   /* both stages, cleaning up and the answer */
#define CLEAN_MS 60000 /* only cleaning up */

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

/* Changes to a user without rights, and makes sure that there is no way back. `group` is one more group, or 0. */
static void become(uid_t uid, gid_t group) {
    if (setgroups(group == 0 ? 0 : 1, &group) != 0 || setresgid(uid, uid, uid) != 0 || setresuid(uid, uid, uid) != 0) {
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
    become(uid, 0);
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
    static const char* const SOURCES[] = {"main.kr", "packs"};
    char folder[64];
    name_folder(folder, uid);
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
            for (size_t i = 0; i < COUNT(SOURCES); i++) {
                char source[80];
                snprintf(source, sizeof(source), "%s/%s", folder, SOURCES[i]);
                if (unlink(source) != 0 && errno != ENOENT) return false;
            }
        } else if (st.st_uid != uid || !help(uid, false)) {
            continue;
        }
        if (rmdir(folder) == 0) return true;
    }
    return false;
}

/* ---- a door: one connection and its job ------------------------------------------ */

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

/* Writes the only file into the new folder of the job. */
static bool write_source(const char* folder, const char* name, Text source) {
    int in = open(folder, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    int fd = in < 0 ? -1 : openat(in, name, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0644);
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

/* What the open files of a door are: two pipes to talk to the first process, and the socket. */
enum { TO_FIRST = 3, FROM_FIRST, LISTENING, NEXT_FILE };

/* What a door says to the first process. The answer to WHOLE is the user of the job. */
#define COME 'c'
#define WHOLE 'w'

static void tell(char what) {
    if (write(TO_FIRST, &what, 1) != 1) _exit(1);
}

/* Says why there is no job, and ends. It isn't 0, so if there is a folder already, somebody deletes it. */
static _Noreturn void refuse(int fd, const char* why) {
    Ended e = problem(NOTHING, why);
    answer(fd, &e);
    _exit(1);
}

typedef struct Request {
    unsigned char kind;
    Text text;
} Request;

/* Reads a whole request. Its memory is only there once the head has said how much it is. */
static Request read_request(int fd) {
    int64_t until = now_ms() + READ_MS;
    unsigned char head[ASK_HEAD];
    size_t in_head = 0, got = 0;
    Request r = {0};
    for (;;) {
        struct pollfd p = {fd, POLLIN, 0};
        int wait = left_ms(until);
        if (wait == 0 || poll(&p, 1, wait) == 0) refuse(fd, "the request took too long");
        unsigned char more;
        bool whole = in_head == ASK_HEAD && got == r.text.len;
        /* Files that somebody sends along are closed by Linux, because `read` doesn't take them. */
        ssize_t n = in_head < ASK_HEAD ? read(fd, head + in_head, ASK_HEAD - in_head)
                    : whole            ? read(fd, &more, 1)
                                       : read(fd, r.text.bytes + got, r.text.len - got);
        if (n < 0 && (errno == EINTR || errno == EAGAIN)) continue;
        if (n < 0) _exit(1);
        /* It is whole when the other side has closed its direction. */
        if (n == 0 && whole) return r;
        if (n == 0) refuse(fd, "the request is not complete");
        if (whole) refuse(fd, "the program is too long");
        if (in_head == ASK_HEAD) {
            got += (size_t)n;
            continue;
        }
        in_head += (size_t)n;
        if (memcmp(head, ASK, in_head < 4 ? in_head : 4) != 0) refuse(fd, "this is no request");
        if (in_head > 4 && most_for(head[4]) == 0) refuse(fd, "there is no such job");
        if (in_head < ASK_HEAD) continue;
        r.kind = head[4];
        r.text.len = get_length(head + 5);
        if (r.text.len > most_for(r.kind)) refuse(fd, "the program is too long");
        r.text.bytes = malloc(r.text.len + 1);
        if (r.text.bytes == NULL) refuse(fd, "there is not enough memory");
    }
}

/* Asks for a place, and returns the user for the job. */
static uid_t wait_for_place(int fd) {
    tell(WHOLE);
    int64_t until = now_ms() + WAIT_MS;
    for (;;) {
        /* Without POLLIN, Linux still says when the other side is gone. */
        struct pollfd p[2] = {{FROM_FIRST, POLLIN, 0}, {fd, 0, 0}};
        int wait = left_ms(until);
        int ready = wait == 0 ? 0 : poll(p, 2, wait);
        if (ready == 0) refuse(fd, "there was no place in time");
        if (ready < 0) continue;
        if (p[1].revents != 0) _exit(1);
        uid_t uid;
        if (read(FROM_FIRST, &uid, sizeof(uid)) != (ssize_t)sizeof(uid)) _exit(1);
        if (uid == 0) refuse(fd, "there is no folder for the job");
        return uid;
    }
}

/* Waits for one connection, and does its job. */
static _Noreturn void be_door(int to_first, int from_first, int listening, uid_t site) {
    /* First to numbers that are free, because these can already be the ones of another. */
    int files[] = {to_first, from_first, listening};
    for (int i = 0; i < 3; i++) files[i] = fcntl(files[i], F_DUPFD, NEXT_FILE);
    for (int i = 0; i < 3; i++) {
        if (dup3(files[i], TO_FIRST + i, O_CLOEXEC) < 0) give_up("dup3");
    }
    close_from(NEXT_FILE);
    signal(SIGPIPE, SIG_IGN);
    /* If the sandbox is killed, its processes belong to this one. */
    if (prctl(PR_SET_CHILD_SUBREAPER, 1) != 0) give_up("PR_SET_CHILD_SUBREAPER");

    int fd;
    while ((fd = accept4(LISTENING, NULL, NULL, SOCK_CLOEXEC | SOCK_NONBLOCK)) < 0) {
        /* For example too little memory. Not again at once, and not with full load. */
        if (errno != EINTR) poll(NULL, 0, 100);
    }
    tell(COME);
    /* Only the website may ask. */
    struct ucred who;
    socklen_t len = sizeof(who);
    if (getsockopt(fd, SOL_SOCKET, SO_PEERCRED, &who, &len) != 0 || who.uid != site) _exit(1);

    Request request = read_request(fd);
    uid_t uid = wait_for_place(fd);

    char folder[64];
    name_folder(folder, uid);
    Ended e;
    const char* name = request.kind == TO_READ ? "packs" : "main.kr";
    bool written = write_source(folder, name, request.text);
    int why = errno;
    free(request.text.bytes);
    errno = why;
    if (!written) e = problem_now(NOTHING, name);
    else if (request.kind == TO_FORMAT) e = run_stage(FORMATTED, "format", folder, uid, RUN_MS);
    else if (request.kind == TO_READ) e = run_stage(HAS_READ, "read", folder, uid, COMPILE_MS);
    else {
        e = run_stage(COMPILED, "compile", folder, uid, COMPILE_MS);
        if (e.code == 0) {
            free(e.out.bytes);
            free(e.err.bytes);
            e = run_stage(RAN, "run", folder, uid, RUN_MS);
        }
    }
    bool clean = clean_up(uid);
    answer(fd, &e);
    /* 0 says that nothing is left of the job. */
    _exit(clean ? 0 : 1);
}

/* ---- the first process ----------------------------------------------------------- */

typedef struct Door {
    pid_t pid;     /* 0 if there is none */
    int from, to;  /* pipes to talk to it, or -1 */
    uid_t uid;     /* the user of its job. 0 as long as it has no place */
    bool waiting;  /* for a place, since `since` */
    bool cleaning; /* it isn't a door, but cleans up after one that was killed */
    int64_t since;
    int64_t until; /* then it is killed. 0 for a door that nobody has come to */
} Door;

static Door doors[DOORS];
static uid_t site_user, next_user;
static bool has_packages; /* there is a database for the package index */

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

/* The end of a pipe that the first process keeps. It never waits for it. */
static int keep(int end) { return fcntl(end, F_SETFL, O_NONBLOCK) == 0 ? end : -1; }

static void close_pipes(Door* d) {
    if (d->from >= 0) close(d->from);
    if (d->to >= 0) close(d->to);
    d->from = d->to = -1;
}

/* Cleans up after a door that didn't end well. The place stays taken until then, also if there is no process for this
 * yet. */
static bool start_cleaning(Door* d) {
    d->pid = start();
    if (d->pid == 0) {
        close_from(3);
        if (prctl(PR_SET_CHILD_SUBREAPER, 1) != 0) give_up("PR_SET_CHILD_SUBREAPER");
        _exit(clean_up(d->uid) ? 0 : 1);
    }
    if (d->pid < 0) {
        d->pid = 0;
        return false;
    }
    d->until = now_ms() + CLEAN_MS;
    return true;
}

/* Starts what is missing. If it says no, somebody has to call it again soon. */
static bool open_doors(int listening) {
    for (int i = 0; i < DOORS; i++) {
        if (doors[i].pid != 0) continue;
        if (doors[i].cleaning) {
            if (!start_cleaning(&doors[i])) return false;
            continue;
        }
        int from[2], to[2];
        if (pipe2(from, O_CLOEXEC) != 0) return false;
        if (pipe2(to, O_CLOEXEC) != 0) {
            close(from[0]);
            close(from[1]);
            return false;
        }
        Door door = {.from = keep(from[0]), .to = keep(to[1])};
        door.pid = start();
        if (door.pid == 0) be_door(from[1], to[0], listening, site_user);
        int code = errno;
        close(from[1]);
        close(to[0]);
        if (door.pid < 0) {
            close_pipes(&door);
            errno = code;
            return false;
        }
        doors[i] = door;
    }
    return true;
}

/* Gives each free place to the door that has waited longest. */
static void give_places(void) {
    for (;;) {
        int used = 0;
        Door* first = NULL;
        for (int i = 0; i < DOORS; i++) {
            Door* d = &doors[i];
            if (d->uid != 0) used++;
            if (d->waiting && (first == NULL || d->since < first->since)) first = d;
        }
        if (first == NULL || used >= PLACES) return;
        first->waiting = false;
        first->uid = new_folder();
        if (first->uid == 0) say("could not make a folder for a job: %s", strerror(errno));
        else first->until = now_ms() + JOB_MS;
        /* If the door has just ended, there is a folder, and `door_ended` sees to it. */
        (void)!write(first->to, &first->uid, sizeof(first->uid));
    }
}

static void listen_to(Door* d) {
    char what;
    ssize_t n = read(d->from, &what, 1);
    if (n < 0) return;
    if (n == 0) {
        close_pipes(d);
        d->waiting = false;
    } else if (what == COME) {
        d->until = now_ms() + READ_MS + SLACK_MS;
    } else if (what == WHOLE) {
        d->waiting = true;
        d->since = now_ms();
        d->until = d->since + WAIT_MS + SLACK_MS;
    }
}

/* If a door with a job didn't end well, another process has to clean up. */
static void door_ended(Door* d, int code) {
    bool well = WIFEXITED(code) && WEXITSTATUS(code) == 0;
    close_pipes(d);
    if (d->uid != 0 && !well && !d->cleaning) {
        say("job %u did not end well, cleaning up", (unsigned)d->uid);
        *d = (Door){.from = -1, .to = -1, .uid = d->uid, .cleaning = true};
        return; /* `open_doors` starts it */
    }
    if (d->uid != 0 && !well) {
        say("the folder of job %u is still there, and its user isn't used again", (unsigned)d->uid);
    }
    *d = (Door){.from = -1, .to = -1};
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

/* Whether a file belongs to root, or to the user that the website had at an earlier start. */
static bool was_of_site(uid_t uid) { return uid == 0 || (uid >= FIRST_SITE && uid < FIRST_SITE + SITES); }

/* Gives the folder of the database and its files to the user of the website. Nothing else runs yet, but the files can
 * come from a website that somebody had taken over. So a name that is a link isn't followed. */
static void give_data(void) {
    if (mkdir(DATA, 0700) != 0 && errno != EEXIST) give_up(DATA);
    int in = open(DATA, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    struct stat st;
    if (in < 0 || fstat(in, &st) != 0) give_up(DATA);
    if (!was_of_site(st.st_uid)) {
        say(DATA " belongs to user %u, and not to root", (unsigned)st.st_uid);
        _exit(1);
    }
    if (fchown(in, site_user, site_user) != 0) give_up(DATA);
    static const char* const FILES[] = {"site.db", "site.db-wal", "site.db-shm", "site.db-journal"};
    for (size_t i = 0; i < COUNT(FILES); i++) {
        if (fstatat(in, FILES[i], &st, AT_SYMLINK_NOFOLLOW) != 0) continue;
        if (!S_ISREG(st.st_mode) || st.st_nlink != 1 || !was_of_site(st.st_uid)) {
            say(DATA "/%s is a link, no file, or somebody else's, so it keeps its owner", FILES[i]);
            continue;
        }
        if (fchownat(in, FILES[i], site_user, site_user, AT_SYMLINK_NOFOLLOW) != 0) give_up(FILES[i]);
    }
    close(in);
}

/* Root, or a user of the system that Pier runs on. The users of the website and of the jobs have larger numbers. */
static bool is_of_system(uid_t uid) { return uid < PACKAGES_GROUP; }

/* Changes who can open something, as its owner: others need a right of root that the launcher doesn't keep. So it never
 * has to belong to root, and its owner can't lose it, even if the launcher is killed in here. */
static bool chmod_as(uid_t owner, int fd, mode_t mode) {
    int dumpable = prctl(PR_GET_DUMPABLE, 0, 0, 0, 0);
    setfsuid(owner);
    bool good = fchmod(fd, mode) == 0;
    int why = errno;
    setfsuid(0);
    /* It has no other way to say that it failed: a user that can't exist changes nothing, and it returns the one before. */
    if (setfsuid((uid_t)-1) != 0) give_up("setfsuid");
    /* Linux takes this from a process that changes its user. */
    if (prctl(PR_SET_DUMPABLE, dumpable == 1, 0, 0, 0) != 0) give_up("PR_SET_DUMPABLE");
    errno = why;
    return good;
}

/* Lets everybody who can enter the folder of the package index use one file of its database: the website, and Pier, which
 * saves it. Says no if there is something else in its place. A new file belongs to `owner`. */
static bool share_file(int in, const char* name, bool make, uid_t owner) {
    if (make) {
        int new = openat(in, name, O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW | O_CLOEXEC, 0600);
        if (new < 0 && errno != EEXIST) return false;
        bool given = new < 0 || fchown(new, owner, (gid_t)-1) == 0;
        if (new >= 0) close(new);
        if (!given) return false;
    }
    /* Everything goes through the open file and not its name, because another version of the website can be running. */
    int fd = openat(in, name, O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC);
    if (fd < 0) return errno == ENOENT && !make;
    struct stat st;
    bool good = fstat(fd, &st) == 0;
    /* The other version has deleted it since it was opened, as SQLite does with these files. */
    if (good && st.st_nlink == 0 && !make) {
        close(fd);
        return true;
    }
    if (good && (!S_ISREG(st.st_mode) || st.st_nlink != 1 || !(is_of_system(st.st_uid) || was_of_site(st.st_uid)))) {
        errno = EPERM;
        good = false;
    }
    /* SQLite gives the files that it makes beside the database the same rights. */
    good = good && chmod_as(st.st_uid, fd, 0666);
    int why = errno;
    close(fd);
    errno = why;
    return good;
}

/* Lets the website use the database of the package index, if Pier has one for it: DATABASE_PATH says where. If that
 * doesn't work, the website starts without the index, and the log says why. */
static void give_packages(void) {
    const char* path = getenv("DATABASE_PATH");
    if (path == NULL) return;
    /* For a new version after a break-in: whoever has taken over the old one can write in the same folder, and can end
     * the new one with that. See server/SECURITY.md. Nobody has time for the right spelling then, so OFF, 0 and every
     * other word switch it off too. */
    const char* wish = getenv("KRAKEN_INDEX");
    if (wish != NULL && wish[0] != '\0' && strcmp(wish, "on") != 0) {
        say("the package index is switched off");
        if (unsetenv("DATABASE_PATH") != 0) give_up("unsetenv");
        return;
    }
    char folder[512], file[280];
    const char* name = strrchr(path, '/');
    bool good = path[0] == '/' && name != path && name[1] != '\0' && strlen(path) < sizeof(folder) && strlen(name) < 256;
    int in = -1;
    errno = EINVAL;
    if (good) {
        snprintf(folder, sizeof(folder), "%.*s", (int)(name - path), path);
        name++;
        in = open(folder, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    }
    struct stat st;
    good = in >= 0 && fstat(in, &st) == 0;
    /* A folder such as /tmp is for everybody, and has to stay that way. */
    if (good && (!is_of_system(st.st_uid) || (st.st_mode & S_ISVTX) != 0)) {
        errno = EPERM;
        good = false;
    }
    /* Pier makes the folder for a user of its own, and open to everybody. Its owner stays, because Pier also saves the
     * database. Everybody else is locked out, except for the group of the website. This happens at each start, because
     * Pier could open the folder again. New files get the group of the folder: only a member can say so. */
    gid_t group = PACKAGES_GROUP;
    good = good && setgroups(1, &group) == 0 && fchown(in, (uid_t)-1, group) == 0 && chmod_as(st.st_uid, in, 02770);
    static const char* const MORE[] = {"", "-wal", "-shm", "-journal"};
    const char *what = good ? "" : "the folder of ", *more = "";
    for (size_t i = 0; good && i < COUNT(MORE); i++) {
        more = MORE[i];
        snprintf(file, sizeof(file), "%s%s", name, more);
        good = share_file(in, file, i == 0, st.st_uid);
    }
    int why = errno;
    if (in >= 0) close(in);
    if (setgroups(0, NULL) != 0) give_up("setgroups");
    has_packages = good;
    if (good) return;
    say("the website has no package index, because of %s%.200s%s: %s", what, path, more, strerror(why));
    if (unsetenv("DATABASE_PATH") != 0) give_up("unsetenv");
}

/* The socket is in a folder that only root and the website can open. */
static int listen_for_site(void) {
    if (mkdir(SOCKET_FOLDER, 0750) != 0 && errno != EEXIST) give_up(SOCKET_FOLDER);
    struct stat st;
    if (lstat(SOCKET_FOLDER, &st) != 0 || !S_ISDIR(st.st_mode) || st.st_uid != 0) give_up(SOCKET_FOLDER);
    if (chown(SOCKET_FOLDER, 0, site_user) != 0 || chmod(SOCKET_FOLDER, 0750) != 0) give_up(SOCKET_FOLDER);
    if (unlink(SOCKET_PATH) != 0 && errno != ENOENT) give_up(SOCKET_PATH);
    int fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    struct sockaddr_un at = {.sun_family = AF_UNIX, .sun_path = SOCKET_PATH};
    if (fd < 0 || bind(fd, (struct sockaddr*)&at, sizeof(at)) != 0 || chown(SOCKET_PATH, 0, site_user) != 0 ||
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
    struct rlimit most = {SITE_PROCESSES, SITE_PROCESSES};
    /* Without the second one, it could use up all processes of the container, and nobody could clean up a job. */
    if (setrlimit(RLIMIT_CORE, &no) != 0 || setrlimit(RLIMIT_NPROC, &most) != 0) give_up("setrlimit");
    become(site_user, has_packages ? PACKAGES_GROUP : 0);
    end_with(parent);
    execv(args[0], args);
    give_up(args[0]);
}

/* The website prints to the same pipe, and could fill it. Opened again, only this process doesn't wait for it: then a
 * line of the log can be missing. */
static void own_log(void) {
    struct stat st;
    if (fstat(2, &st) != 0 || !S_ISFIFO(st.st_mode)) return;
    int own = open("/proc/self/fd/2", O_WRONLY | O_NONBLOCK | O_CLOEXEC);
    if (own < 0) return;
    if (dup2(own, 2) < 0) give_up("dup2");
    close(own);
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
    uint32_t random[2];
    if (getrandom(random, sizeof(random), 0) != (ssize_t)sizeof(random)) give_up("getrandom");
    site_user = FIRST_SITE + random[0] % SITES;
    next_user = FIRST_USER + random[1] % USERS;

    clean_old_jobs();
    give_data();
    give_packages();
    for (int i = 0; i < DOORS; i++) doors[i].from = doors[i].to = -1;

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
    own_log();

    bool enough = true;
    for (;;) {
        bool now_enough = open_doors(listening);
        if (enough && !now_enough) say("could not start a process, trying again: %s", strerror(errno));
        enough = now_enough;
        give_places();

        struct pollfd all[1 + DOORS];
        all[0] = (struct pollfd){signalled, POLLIN, 0};
        int64_t until = now_ms() + (enough ? 60000 : 1000);
        for (int i = 0; i < DOORS; i++) {
            all[1 + i] = (struct pollfd){doors[i].from, POLLIN, 0};
            if (doors[i].until != 0 && doors[i].until < until) until = doors[i].until;
        }
        int ready = poll(all, COUNT(all), left_ms(until));
        if (ready < 0 && errno != EINTR) give_up("poll");

        struct signalfd_siginfo info;
        while (read(signalled, &info, sizeof(info)) == (ssize_t)sizeof(info)) {
            /* The website lets its visitors finish, and then ends. */
            if (info.ssi_signo != SIGCHLD) kill(site, SIGTERM);
        }
        for (int i = 0; i < DOORS && ready > 0; i++) {
            if (all[1 + i].revents != 0) listen_to(&doors[i]);
        }
        for (int i = 0; i < DOORS; i++) {
            if (doors[i].until == 0 || now_ms() < doors[i].until) continue;
            /* `door_ended` does the rest. */
            kill(doors[i].pid, SIGKILL);
            doors[i].until = 0;
        }
        int code;
        for (pid_t pid; (pid = waitpid(-1, &code, WNOHANG)) > 0;) {
            if (pid == site) {
                if (WIFSIGNALED(code)) say("the website was ended by signal %d", WTERMSIG(code));
                /* Everything that is still running ends with this process. */
                return WIFEXITED(code) ? WEXITSTATUS(code) : 128 + WTERMSIG(code);
            }
            for (int i = 0; i < DOORS; i++) {
                if (doors[i].pid == pid) door_ended(&doors[i], code);
            }
        }
    }
}
