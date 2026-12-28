/* ============================================================================
 * std/sync: waiting for connections
 *
 * Needs tasks.h before it.
 *
 * A task that waits for a connection gives its thread to other tasks. One thread waits for
 * all of these connections at once, with epoll on Linux and kqueue on macOS, and wakes up
 * the tasks. "All tasks" in tasks.h says which one.
 *
 * - The first time a task has to wait for a connection, it asks the system to report
 *   every change from then on. So later waits need no system call. For room to write, that
 *   is only so on Linux, which reports it only after a write has found none. macOS would
 *   report it each time the other side has read something. So there it reports once, and the
 *   next one who waits asks again.
 * - The system reports a change only once. Another task may be the one that hears about
 *   it, or nobody waits at that moment. So each file counts its changes. A task looks at
 *   the number before it tries to read or write, and only waits if it is still the same.
 * - A change only means that something may be different. The task always looks or tries
 *   again. So it does no harm if an old event arrives after the number of a connection
 *   has been given to a new one.
 * - If reading gave less than the task asked for, there was no more. So until the next
 *   change, the next read need not try at all. But the end of a connection can have
 *   arrived together with the last bytes, and then no other change follows. And reading
 *   stops early at an urgent byte of TCP. Linux reports both. macOS reports the end, and
 *   how many bytes there are, so a read that gave fewer was not the last one.
 * ============================================================================ */
#ifndef KR_STD_POLL
#define KR_STD_POLL

#include <fcntl.h>
#include <limits.h>
#include <poll.h>
#include <sys/socket.h>
#if defined(__linux__)
#include <sys/epoll.h>
#include <sys/eventfd.h>
#else
#include <sys/event.h>
#endif

#define KR_POLL_IN 1u
#define KR_POLL_OUT 2u
#define KR_POLL_STOPS 4u /* also if the program should stop, see `kr_poll_stop_all` */

typedef enum KrPollWin {
    KR_POLL_LOOK = 1, /* something may have changed */
    KR_POLL_CLOSED,   /* somebody closed it here */
    KR_POLL_FAILED,   /* the system could not tell us about it */
    KR_POLL_STOPPED,  /* the program should stop */
} KrPollWin;

/* One who waits for a file. The lock of the file guards it. */
typedef struct KrPollWait {
    KrWait* wait;
    unsigned what; /* KR_POLL_IN, KR_POLL_OUT, KR_POLL_STOPS */
    bool listed;
    struct KrPollWait* next;
    struct KrPollWait* before;
} KrPollWait;

typedef struct KrPollFile {
    pthread_mutex_t lock;
    KrPollWait* first;
    unsigned asked;      /* what the system reports, until the file is closed. See also above */
    unsigned version;    /* another one after each opening and closing of this number */
    atomic_ullong state; /* see below */
    atomic_bool local;   /* a Unix socket */
    atomic_bool large;   /* the last read gave much at once, see `kr_net_take_all` */
    /* What several handles for one connection share, see `kr_net_share`. NULL if it was never cloned. */
    _Atomic(void*) shared;
} KrPollFile;

/* The upper half of `state` is how many changes the system has reported. The lower half is
 * how many bytes there can be to read at most, as far as anybody knows. 0 means that there
 * is nothing until the next change. They are in one number, so that nobody can say that
 * there is nothing if there was a change in the meantime. */
#define KR_POLL_CHANGE (1ull << 32)
#define KR_POLL_LEFT (KR_POLL_CHANGE - 1u)
/* Only a read that finds nothing shows that there is nothing. */
#define KR_POLL_UNKNOWN KR_POLL_LEFT
/* A new file: a read that gives less than it could, shows it too. */
#define KR_POLL_NEW 1ull

/* The files by their number. The parts never move and are never freed. */
#define KR_POLL_PART 256
#define KR_POLL_PARTS 4096

typedef struct KrPoll {
    pthread_mutex_t lock; /* for opening it */
    atomic_int fd;        /* -1 until a task has to wait for the first time */
    int wake;             /* Linux: wakes up the poller */
    _Atomic(KrPollFile*) parts[KR_POLL_PARTS];
} KrPoll;

static KrPoll kr_poll_all = {.lock = PTHREAD_MUTEX_INITIALIZER, .fd = -1, .wake = -1};

/* ---- Opening ---- */

KR_UNUSED static bool kr_poll_is_open(void) { return atomic_load(&kr_poll_all.fd) >= 0; }

#if !defined(__linux__)
/* Gives these to kqueue. Returns 0 or an error of the system. */
KR_UNUSED static int kr_poll_tell(int fd, const struct kevent* e, int n) {
    int r;
    do r = kevent(fd, e, n, NULL, 0, NULL);
    while (r != 0 && errno == EINTR);
    return r == 0 ? 0 : errno;
}
#endif

/* Returns 0 or an error of the system. */
KR_UNUSED static int kr_poll_open_now(int* out) {
#if defined(__linux__)
    int fd = epoll_create1(EPOLL_CLOEXEC);
    if (fd < 0) return errno;
    int wake = eventfd(0, EFD_CLOEXEC | EFD_NONBLOCK);
    struct epoll_event e;
    memset(&e, 0, sizeof(e));
    e.events = EPOLLIN;
    e.data.fd = wake;
    if (wake < 0 || epoll_ctl(fd, EPOLL_CTL_ADD, wake, &e) != 0) {
        int err = errno;
        if (wake >= 0) close(wake);
        close(fd);
        return err;
    }
    kr_poll_all.wake = wake;
#else
    int fd = kqueue();
    if (fd < 0) return errno;
    struct kevent e;
    EV_SET(&e, 0, EVFILT_USER, EV_ADD | EV_CLEAR, 0, 0, NULL);
    int err = fcntl(fd, F_SETFD, FD_CLOEXEC) == 0 ? kr_poll_tell(fd, &e, 1) : errno;
    if (err != 0) {
        close(fd);
        return err;
    }
#endif
    *out = fd;
    return 0;
}

KR_UNUSED static int kr_poll_open(void) {
    if (kr_poll_is_open()) return 0;
    int err = 0;
    kr_sys_lock(&kr_poll_all.lock);
    if (!kr_poll_is_open()) {
        int fd;
        err = kr_poll_open_now(&fd);
        if (err == 0) atomic_store(&kr_poll_all.fd, fd);
    }
    kr_sys_unlock(&kr_poll_all.lock);
    if (err != 0) return err;
    /* The next worker without work waits for connections. Until then the watcher looks. */
    pthread_once(&kr_tasks_once, kr_tasks_start);
    kr_sys_lock(&kr_tasks.lock);
    kr_watcher_wake();
    kr_sys_unlock(&kr_tasks.lock);
    return 0;
}

/* ---- Files ---- */

/* NULL if nobody has waited for one of these numbers yet. */
KR_UNUSED static KrPollFile* kr_poll_known(int fd) {
    if (fd < 0 || fd / KR_POLL_PART >= KR_POLL_PARTS) return NULL;
    KrPollFile* part = atomic_load(&kr_poll_all.parts[fd / KR_POLL_PART]);
    return part == NULL ? NULL : &part[fd % KR_POLL_PART];
}

/* NULL if the number is too large. */
KR_UNUSED static KrPollFile* kr_poll_file(int fd) {
    KrPollFile* f = kr_poll_known(fd);
    if (f != NULL || fd < 0 || fd / KR_POLL_PART >= KR_POLL_PARTS) return f;
    kr_sys_lock(&kr_poll_all.lock);
    if (kr_poll_known(fd) == NULL) {
        KrPollFile* part = (KrPollFile*)kr_xmalloc(KR_POLL_PART * sizeof(KrPollFile));
        memset(part, 0, KR_POLL_PART * sizeof(KrPollFile));
        for (size_t i = 0; i < KR_POLL_PART; i++) {
            kr_mutex_start(&part[i].lock);
            atomic_init(&part[i].state, KR_POLL_NEW);
            atomic_init(&part[i].local, false);
            atomic_init(&part[i].large, false);
            atomic_init(&part[i].shared, NULL);
        }
        atomic_store(&kr_poll_all.parts[fd / KR_POLL_PART], part);
    }
    kr_sys_unlock(&kr_poll_all.lock);
    return kr_poll_known(fd);
}

/* In this part, the caller holds the lock of the file. */

KR_UNUSED static void kr_poll_list_add(KrPollFile* f, KrPollWait* w) {
    w->listed = true;
    w->before = NULL;
    w->next = f->first;
    if (f->first != NULL) f->first->before = w;
    f->first = w;
}

KR_UNUSED static void kr_poll_list_remove(KrPollFile* f, KrPollWait* w) {
    if (!w->listed) return;
    w->listed = false;
    if (w->before == NULL) f->first = w->next;
    else w->before->next = w->next;
    if (w->next != NULL) w->next->before = w->before;
}

/* Takes those who wait for any of `what` out of the list. Returns the ones to wake up
 * after unlocking. */
KR_UNUSED static KrPollWait* kr_poll_list_win(KrPollFile* f, unsigned what, KrPollWin why) {
    KrPollWait* won = NULL;
    for (KrPollWait *next, *w = f->first; w != NULL; w = next) {
        next = w->next;
        if ((w->what & what) == 0) continue;
        kr_poll_list_remove(f, w);
        if (!kr_wait_win(w->wait, why)) continue;
        w->next = won;
        won = w;
    }
    return won;
}

/* Asks the system to report changes. If it is ready now, that is the first one. Returns 0
 * or an error. */
KR_UNUSED static int kr_poll_ask(KrPollFile* f, int fd, unsigned what) {
    if ((what & ~f->asked) == 0) return 0;
    what |= f->asked;
    int all = atomic_load(&kr_poll_all.fd);
#if defined(__linux__)
    struct epoll_event e;
    memset(&e, 0, sizeof(e));
    e.events = EPOLLET;
    if (what & KR_POLL_IN) e.events |= EPOLLIN | EPOLLRDHUP | EPOLLPRI;
    if (what & KR_POLL_OUT) e.events |= EPOLLOUT;
    e.data.fd = fd;
    int how = f->asked != 0 ? EPOLL_CTL_MOD : EPOLL_CTL_ADD;
    int err = epoll_ctl(all, how, fd, &e) == 0 ? 0 : errno;
    if (err == ENOENT || err == EEXIST) {
        how = err == ENOENT ? EPOLL_CTL_ADD : EPOLL_CTL_MOD;
        err = epoll_ctl(all, how, fd, &e) == 0 ? 0 : errno;
    }
    if (err != 0) return err;
#else
    struct kevent e[2];
    int n = 0;
    unsigned more = what & ~f->asked;
    if (more & KR_POLL_IN) EV_SET(&e[n++], fd, EVFILT_READ, EV_ADD | EV_CLEAR, 0, 0, NULL);
    if (more & KR_POLL_OUT) EV_SET(&e[n++], fd, EVFILT_WRITE, EV_ADD | EV_ONESHOT, 0, 0, NULL);
    int err = kr_poll_tell(all, e, n);
    if (err != 0) return err;
#endif
    f->asked = what;
    return 0;
}

/* From here on, the caller does not hold it. */

/* `ready` can be NULL, see `kr_wait_wake_with`. */
KR_UNUSED static void kr_poll_wake_all(KrPollWait* w, KrReady* ready) {
    while (w != NULL) {
        KrPollWait* next = w->next; /* it is gone after this */
        kr_wait_wake_with(w->wait, ready);
        w = next;
    }
}

/* ---- For workers and the watcher ---- */

/* `left` is how many bytes there are to read, or KR_POLL_UNKNOWN. */
KR_UNUSED static void kr_poll_event(int fd, unsigned what, unsigned long long left, KrReady* ready) {
    KrPollFile* f = kr_poll_known(fd);
    if (f == NULL) return;
    kr_sys_lock(&f->lock);
    /* Two workers can bring two reports in the wrong order. So the larger number stays,
     * until a read has shown that there is nothing. */
    unsigned long long old = atomic_load(&f->state);
    unsigned long long now;
    do now = (old | KR_POLL_LEFT) + 1u + (left > (old & KR_POLL_LEFT) ? left : old & KR_POLL_LEFT);
    while (!atomic_compare_exchange_weak(&f->state, &old, now));
    KrPollWait* won = kr_poll_list_win(f, what, KR_POLL_LOOK);
#if !defined(__linux__)
    /* That was the only report. If it is an old one, of a connection that had this number before,
     * the next one who waits only asks once more than necessary. */
    if (what & KR_POLL_OUT) f->asked &= ~KR_POLL_OUT;
#endif
    kr_sys_unlock(&f->lock);
    kr_poll_wake_all(won, ready);
}

/* Rounded up, or the last part of a millisecond would keep it busy. */
KR_UNUSED static int kr_poll_ms(int64_t limit) {
    if (limit == KR_TIME_NEVER) return -1;
    int64_t left = kr_time_left(limit);
    left = left / 1000000 + (left % 1000000 != 0);
    return left < INT_MAX ? (int)left : INT_MAX;
}

#define KR_POLL_EVENTS 512

typedef struct KrPollEvents {
#if defined(__linux__)
    struct epoll_event all[KR_POLL_EVENTS];
#else
    struct kevent all[KR_POLL_EVENTS];
#endif
    int len;
    bool stop; /* one of them was from `kr_poll_stop_waiting` */
} KrPollEvents;

/* Gets what has arrived. It waits for that, or for `kr_poll_stop_waiting`, but at most for so long.
 * With less than 0 there is no limit. */
KR_UNUSED static void kr_poll_get(KrPollEvents* e, int ms) {
    int fd = atomic_load(&kr_poll_all.fd);
#if defined(__linux__)
    e->len = epoll_wait(fd, e->all, KR_POLL_EVENTS, ms);
    /* Take the call out before anything else. Whoever calls after this wakes up another poller. */
    for (int i = 0; i < e->len; i++) {
        uint64_t times;
        if (e->all[i].data.fd != kr_poll_all.wake) continue;
        ssize_t got = read(kr_poll_all.wake, &times, sizeof(times));
        (void)got;
        break;
    }
#else
    const struct timespec most = {ms / 1000, ms % 1000 * 1000000};
    e->len = kevent(fd, NULL, 0, e->all, KR_POLL_EVENTS, ms < 0 ? NULL : &most);
#endif
    if (e->len < 0 && errno != EINTR) kr_fatal("could not wait for connections");
}

KR_UNUSED static void kr_poll_handle(KrPollEvents* e) {
    KrReady ready = {{NULL, NULL, 0}};
    e->stop = false;
    for (int i = 0; i < e->len; i++) {
#if defined(__linux__)
        int fd = e->all[i].data.fd;
        unsigned events = e->all[i].events;
        if (fd == kr_poll_all.wake) {
            e->stop = true;
            continue;
        }
        unsigned what = 0;
        if (events & ~(unsigned)EPOLLOUT) what |= KR_POLL_IN; /* also errors */
        if (events & ~(unsigned)(EPOLLIN | EPOLLRDHUP | EPOLLPRI)) what |= KR_POLL_OUT;
        /* Without the end, an error or an urgent byte, a read gives all it can. */
        bool simple = (events & ~(unsigned)(EPOLLIN | EPOLLOUT)) == 0;
        kr_poll_event(fd, what, !simple ? KR_POLL_UNKNOWN : (events & EPOLLIN) != 0 ? 1u : 0u, &ready);
#else
        const struct kevent* k = &e->all[i];
        if (k->filter == EVFILT_USER) {
            e->stop = true;
        } else if (k->filter == EVFILT_WRITE) {
            kr_poll_event((int)k->ident, KR_POLL_OUT, 0, &ready);
        } else {
            bool known = (k->flags & (EV_EOF | EV_ERROR)) == 0 && k->data < (int64_t)KR_POLL_UNKNOWN;
            unsigned long long left = k->data > 0 ? (unsigned long long)k->data : 1u;
            kr_poll_event((int)k->ident, KR_POLL_IN, known ? left : KR_POLL_UNKNOWN, &ready);
        }
#endif
    }
    kr_ready_end(&ready);
}

/* Looks without waiting. Returns how much had arrived. */
KR_UNUSED static int kr_poll_look(void) {
    KrPollEvents e;
    if (atomic_load(&kr_tasks.polled) != KR_TIME_NEVER) {
        atomic_store(&kr_tasks.polled, kr_time_timer_ns());
    }
    kr_poll_get(&e, 0);
    kr_poll_handle(&e);
    if (e.stop) {
        /* That was for a poller, so say it again. */
        kr_sys_lock(&kr_tasks.lock);
        if (kr_tasks.poll_calls > 0) kr_poll_stop_waiting();
        kr_sys_unlock(&kr_tasks.lock);
    }
    return e.len;
}

/* The same until there is nothing more, or almost. */
KR_UNUSED static void kr_poll_look_all(void) {
    for (int i = 0; i < 100 && kr_poll_look() == KR_POLL_EVENTS; i++) {}
}

/* This worker has nothing to do, and waits for connections until it has. The caller holds
 * the lock of `kr_tasks`, but not after this. */
KR_UNUSED static void kr_worker_poll(KrWorker* w) {
    KrTasks* p = &kr_tasks;
    KrPollEvents e;
    p->pollers++;
    atomic_store(&p->polled, KR_TIME_NEVER);
    kr_sys_unlock(&p->lock);
    kr_poll_get(&e, kr_stack_has_spare(w) ? KR_STACK_SPARE_MS : -1);
    if (e.len == 0) {
        kr_stack_rest(w);
        kr_poll_get(&e, -1);
    }
    kr_sys_lock(&p->lock);
    int64_t now = kr_time_timer_ns();
    size_t looks = atomic_fetch_add(&p->polls, 1u) - p->polls_then;
    p->polls_then += looks + 1u;
    p->pollers--;
    w->searching = true;
    if (p->poll_calls > 0) {
        /* Whoever has called has also counted it. */
        p->poll_calls--;
        /* This one can have heard the call for the other one too. */
        if (p->poll_calls > 0) kr_poll_stop_waiting();
    } else {
        atomic_fetch_add(&p->searching, 1u);
        atomic_fetch_add(&p->awake, 1u);
        if (kr_watcher_has_to_look()) kr_watcher_ask();
        if (now - p->poll_stopped >= KR_TASKS_RUSH_NS) {
            p->rush = 0;
            if (looks <= 2 && ++p->poll_pauses >= KR_TASKS_PAUSES) atomic_store(&p->poll_calm, true);
        } else if (++p->rush >= KR_TASKS_RUSH) {
            p->poll_pauses = 0;
            if (atomic_exchange(&p->poll_calm, false) && p->pollers > p->poll_calls) kr_tasks_call_poller();
        }
        p->poll_stopped = now;
    }
    if (p->pollers == 0) {
        atomic_store(&p->polled, now);
        /* Another worker finds nothing to do, and becomes a poller. */
        bool can = p->idle != NULL || p->threads < p->most_threads;
        size_t awake = atomic_load(&p->awake), allowed = atomic_load(&p->allowed);
        bool room = allowed > KR_POLL_FEW ? awake <= allowed : awake < allowed; /* see `kr_worker_sleep` */
        if (atomic_load(&p->poll_calm) && can && room) kr_tasks_wake_worker();
    }
    /* Somebody who has been called does not wait any more. */
    if (p->pollers == p->poll_calls && !p->poll_watched) {
        p->poll_watched = true;
        kr_watcher_wake();
    }
    kr_sys_unlock(&p->lock);
    /* It has more than it can do at once, so others should wake up and help. */
    if (e.len > 1) kr_worker_stop_searching(w);
    kr_poll_handle(&e);
}

KR_UNUSED static void kr_poll_stop_waiting(void) {
#if defined(__linux__)
    uint64_t one = 1;
    ssize_t n = write(kr_poll_all.wake, &one, sizeof(one));
    (void)n; /* it only fails if the poller has to wake up anyway */
#else
    struct kevent e;
    EV_SET(&e, 0, EVFILT_USER, 0, NOTE_TRIGGER, 0, NULL);
    kr_poll_tell(atomic_load(&kr_poll_all.fd), &e, 1);
#endif
}

/* ---- For tasks ---- */

#define KR_POLL_MOST 2

/* What is known about the file. Look at it before trying to use the file. */
KR_UNUSED static unsigned long long kr_poll_state(int fd) {
    KrPollFile* f = kr_poll_known(fd);
    return f == NULL ? KR_POLL_NEW : atomic_load(&f->state);
}

/* The caller has read `n` bytes, less than it had asked for. Or it has found nothing, and
 * `n` is SIZE_MAX. `seen` is from before that. */
KR_UNUSED static void kr_poll_has_read(int fd, unsigned long long seen, size_t n) {
    KrPollFile* f = kr_poll_known(fd);
    if (f == NULL || n < (seen & KR_POLL_LEFT)) return;
    /* This also stops early if the other side has sent an open file with its bytes. */
    if (n != SIZE_MAX && atomic_load(&f->local)) return;
    atomic_compare_exchange_strong(&f->state, &seen, seen & ~KR_POLL_LEFT);
}

/* Whether there was nothing to read. Only the next change can end that. */
KR_UNUSED static bool kr_poll_is_empty(unsigned long long seen) { return (seen & KR_POLL_LEFT) == 0; }

/* Lets only this task wait until there are more changes than in `seen` for one of the
 * files. Returns a KrPollWin, or KR_WAIT_TIMED_OUT. After KR_POLL_FAILED the task has to
 * wait in another way. `stop` can be NULL. Otherwise this also ends if it is set and somebody
 * calls `kr_poll_stop_all`. */
KR_UNUSED static int kr_poll_park(const struct pollfd* p, size_t n, const unsigned long long* seen,
                                  int64_t limit, const atomic_bool* stop) {
    if (kr_poll_open() != 0) return KR_POLL_FAILED;
    KrWait wait;
    KrPollWait w[KR_POLL_MOST];
    KrPollFile* f[KR_POLL_MOST] = {NULL};
    kr_wait_start(&wait);
    int won = 0; /* not 0 if there is no reason to wait */
    for (size_t i = 0; i < n && won == 0; i++) {
        if (p[i].fd < 0) continue; /* `poll` skips these too */
        KrPollFile* file = kr_poll_file(p[i].fd);
        if (file == NULL) {
            won = KR_POLL_FAILED;
            break;
        }
        w[i] = (KrPollWait){.wait = &wait};
        if (p[i].events & POLLIN) w[i].what |= KR_POLL_IN;
        if (p[i].events & POLLOUT) w[i].what |= KR_POLL_OUT;
        if (stop != NULL) w[i].what |= KR_POLL_STOPS;
        kr_sys_lock(&file->lock);
        if (atomic_load(&file->state) / KR_POLL_CHANGE != seen[i] / KR_POLL_CHANGE) {
            won = KR_POLL_LOOK;
        } else if (stop != NULL && atomic_load(stop)) {
            /* If it is set later, `kr_poll_stop_all` still has to get this lock. */
            won = KR_POLL_STOPPED;
        } else {
            f[i] = file;
            kr_poll_list_add(file, &w[i]);
            unsigned what = w[i].what & (KR_POLL_IN | KR_POLL_OUT);
            if (kr_poll_ask(file, p[i].fd, what) != 0) won = KR_POLL_FAILED;
        }
        kr_sys_unlock(&file->lock);
    }
    /* Even without a reason to wait, somebody may already be about to wake it up. */
    if (won != 0 && kr_wait_win(&wait, won)) kr_wait_end(&wait);
    else won = kr_wait(&wait, won == 0 ? limit : KR_TIME_NEVER);
    for (size_t i = 0; i < n; i++) {
        if (f[i] == NULL) continue;
        kr_sys_lock(&f[i]->lock);
        kr_poll_list_remove(f[i], &w[i]);
        kr_sys_unlock(&f[i]->lock);
    }
    return won;
}

/* ---- Tasks that start later ----
 *
 * A server can have a lot of visitors who say nothing for a long time, or who don't read the
 * answer. A task for each one would need a stack. So there is only a note of what to start when
 * something arrives, or when there is room to write more.
 *
 * A note waits just as a task does: it is in the list of its file, and in the limits. The
 * one who wins puts `task` in a queue. Only the worker that takes it out gives it a stack.
 * So if thousands become ready at once, they use the same few stacks, one after the other. */

typedef enum KrNoteLooks {
    KR_NOTE_LOOKS, /* it looks whether there is something to read, or room, before the task starts */
    KR_NOTE_TRIES, /* the task looks itself, and can wait again */
    KR_NOTE_SURE,  /* there is something, even if the system does not know it: start at once */
} KrNoteLooks;

typedef struct KrNote {
    KrTask task;       /* without a stack */
    KrSpawnWait place; /* first for what it waits for, and then maybe for a place */
    KrPollWait poll;
    KrPollFile* file; /* or NULL, see `kr_note_spawn` */
    unsigned version; /* of the file. If that has another one now, `fd` is not ours */
    int fd;
    int won; /* 0 until there is a reason to start */
    bool counts;             /* `kr_tasks_wait` waits for it */
    KrNoteLooks looks;
    const atomic_bool* stop; /* or NULL */
    _Alignas(16) uint8_t args[];
} KrNote;

#define KR_NOTE_STOPPED (-4) /* the same as KR_ERR_STOPPED in sys.h */

/* What the new task gets to know. */
KR_UNUSED static int kr_note_why(int won) {
    switch (won) {
    case KR_POLL_LOOK: return 0;
    case KR_WAIT_TIMED_OUT: return ETIMEDOUT;
    case KR_POLL_STOPPED: return KR_NOTE_STOPPED;
    default: return EBADF;
    }
}

/* For KR_POLL_IN, this returns 0 if a read would find nothing, and KR_POLL_LOOK if it would give
 * something or find the end or an error. For KR_POLL_OUT, 0 means that there is no room to write,
 * and KR_POLL_LOOK that there is some, or an error. KR_POLL_CLOSED means that there is no such file. */
KR_UNUSED static int kr_poll_peek(int fd, unsigned what) {
#if !defined(__linux__)
    /* On macOS, `poll` can take a quarter of a millisecond to find nothing. This is fast, and
     * the next read still gets the same bytes, or the same error. On Linux the error would be
     * gone, but there `poll` is fast.
     *
     * MSG_DONTWAIT must not be added here. Only one thread at a time can read from a connection or look into it. With
     * that flag, macOS doesn't wait for the other one, and says EAGAIN although there is something. Then a task would
     * sleep, and nobody would wake it up, because the report came before. Without it, this waits a microsecond for the
     * other one, and never for bytes, because every connection has O_NONBLOCK, see `kr_net_prepare`. */
    if (what == KR_POLL_IN) {
        char c;
        ssize_t got;
        do got = recv(fd, &c, 1, MSG_PEEK);
        while (got < 0 && errno == EINTR);
        if (got >= 0) return KR_POLL_LOOK;
        if (errno == EAGAIN || errno == EWOULDBLOCK) return 0;
        if (errno == EBADF) return KR_POLL_CLOSED;
        /* For something that is no connection, only `poll` knows. */
        if (errno != ENOTSOCK && errno != ENOTCONN) return KR_POLL_LOOK;
    }
#endif
    struct pollfd p = {fd, what == KR_POLL_IN ? POLLIN : POLLOUT, 0};
    int n;
    do n = poll(&p, 1, 0);
    while (n < 0 && errno == EINTR);
    if (n == 0) return 0;
    return n > 0 && (p.revents & POLLNVAL) ? KR_POLL_CLOSED : KR_POLL_LOOK;
}

/* What it waits for: KR_POLL_IN or KR_POLL_OUT. */
KR_UNUSED static unsigned kr_note_what(const KrNote* n) { return n->poll.what & (KR_POLL_IN | KR_POLL_OUT); }

/* Whether the system can have reported already what this waits for. */
KR_UNUSED static bool kr_note_missed(const KrPollFile* f, unsigned what) {
    if (what == KR_POLL_IN) return !kr_poll_is_empty(atomic_load(&f->state));
#if defined(__linux__)
    return true;
#else
    return false; /* after a report about room, it is not in `asked` any more */
#endif
}

/* The caller holds the lock of the file. Returns 0 if the note waits from now on. Without the
 * lock, it can have started already, and be gone. Otherwise it does not wait, and this returns
 * the reason to start at once, or an error of the system as a negative number. */
KR_UNUSED static int kr_note_wait(KrNote* n) {
    KrPollFile* f = n->file;
    KrWait* w = &n->place.wait;
    atomic_store(&w->won, 0);
    atomic_store(&n->task.state, KR_TASK_WAITS);
    if (n->stop != NULL && atomic_load(n->stop)) return KR_POLL_STOPPED;
    if (n->looks == KR_NOTE_SURE) return KR_POLL_LOOK;
    unsigned what = kr_note_what(n);
    if ((f->asked & what) == 0) {
        /* If there is something already, the system reports that first. */
        int err = kr_poll_ask(f, n->fd, what);
        if (err != 0) return -err;
    } else if (kr_note_missed(f, what)) {
        int won = kr_poll_peek(n->fd, what);
        if (won != 0) return won;
    }
    kr_poll_list_add(f, &n->poll);
    if (w->limit != KR_TIME_NEVER) kr_limits_add(w);
    return 0;
}

/* The same for a limit that has passed already. This never waits, so nobody else can find the note. Through the lists,
 * it would only start when the watcher looks at the time again. Returns the reason to start. */
KR_UNUSED static int kr_note_late(KrNote* n) {
    atomic_store(&n->task.state, KR_TASK_WAITS);
    if (n->stop != NULL && atomic_load(n->stop)) return KR_POLL_STOPPED;
    if (n->looks == KR_NOTE_SURE) return KR_POLL_LOOK;
    int won = kr_poll_peek(n->fd, kr_note_what(n));
    return won != 0 ? won : KR_WAIT_TIMED_OUT;
}

/* A note that waits for nothing yet. It has a copy of `args`. */
KR_UNUSED static KrNote* kr_note_new(int64_t limit, bool counts, void (*run)(void* args), const void* args, size_t size) {
    if (size > SIZE_MAX - sizeof(KrNote)) kr_fatal("out of memory");
    KrNote* n = (KrNote*)kr_xmalloc(sizeof(KrNote) + size);
    memset(n, 0, sizeof(*n));
    memcpy(n->args, args, size);
    n->task.run = run;
    n->task.args = n->args;
    n->task.size = size;
    n->task.is_note = true;
    n->task.serves = kr_serves_here();
    n->place.wait.task = &n->task;
    n->place.wait.limit = limit;
    n->poll.wait = &n->place.wait;
    n->counts = counts;
    kr_tasks_open();
    if (counts) kr_tasks_began(n->task.serves);
    /* If there was no task yet, nobody waits for connections or limits. */
    if (!atomic_load(&kr_tasks.watched)) {
        kr_sys_lock(&kr_tasks.lock);
        if (!atomic_load(&kr_tasks.watched)) kr_tasks_add_worker();
        kr_sys_unlock(&kr_tasks.lock);
    }
    return n;
}

/* Starts `run` in a new task now, as after the end of a wait. If there are as many tasks as there can be, the note
 * waits for a place, and not the caller. `kr_spawn` keeps the caller for that, and if all tasks do it at once, none ever
 * ends. It needs nothing from the system but memory. `args` stay as they are, so the first number has to be right. */
KR_UNUSED static void kr_note_spawn(void (*run)(void* args), const void* args, size_t size) {
    KrNote* n = kr_note_new(KR_TIME_NEVER, true, run, args, size);
    atomic_store(&n->task.state, KR_TASK_WAITS);
    kr_wait_win(&n->place.wait, KR_POLL_LOOK);
    kr_wait_wake(&n->place.wait);
}

/* Starts `run` in a new task when there is something to read, or for KR_POLL_OUT when there is room
 * to write. Also at the end, after an error, after the limit, or if `stop` is set and somebody
 * calls `kr_poll_stop_all`. The first bytes of `args` are an `int` that says why, see `kr_note_why`.
 *
 * Returns 0, or an error of the system. Then nothing starts, and the arguments still belong
 * to the caller. */
KR_UNUSED static int kr_poll_note(int fd, unsigned what, int64_t limit, const atomic_bool* stop, bool counts,
                                  KrNoteLooks looks, void (*run)(void* args), const void* args, size_t size) {
    int err = kr_poll_open();
    if (err != 0) return err;
    KrPollFile* f = kr_poll_file(fd);
    if (f == NULL) return fd < 0 ? EBADF : EMFILE;
    KrNote* n = kr_note_new(limit, counts, run, args, size);
    n->poll.what = stop != NULL ? what | KR_POLL_STOPS : what;
    n->file = f;
    n->fd = fd;
    n->looks = looks;
    n->stop = stop;
    bool is_late = kr_time_left(limit) == 0;
    kr_sys_lock(&f->lock);
    n->version = f->version;
    int won = is_late ? kr_note_late(n) : kr_note_wait(n);
    kr_sys_unlock(&f->lock);
    if (won == 0) return 0;
    if (won > 0 || is_late) {
        kr_wait_win(&n->place.wait, won);
        kr_wait_wake(&n->place.wait);
        return 0;
    }
    if (counts) kr_tasks_ended(n->task.serves);
    kr_free(n, sizeof(KrNote) + size);
    return -won;
}

/* Wakes up everybody who waits with a `stop`, because it is set now. */
KR_UNUSED static void kr_poll_stop_all(void) {
    KrReady ready = {{NULL, NULL, 0}};
    for (size_t i = 0; i < KR_POLL_PARTS; i++) {
        KrPollFile* part = atomic_load(&kr_poll_all.parts[i]);
        for (size_t k = 0; part != NULL && k < KR_POLL_PART; k++) {
            kr_sys_lock(&part[k].lock);
            KrPollWait* won = kr_poll_list_win(&part[k], KR_POLL_STOPS, KR_POLL_STOPPED);
            kr_sys_unlock(&part[k].lock);
            kr_poll_wake_all(won, &ready);
        }
    }
    kr_ready_end(&ready);
}

/* Why this note starts, or 0 if it waits again. Then it can be gone already. */
KR_UNUSED static int kr_note_won(KrNote* n, bool has_place) {
    KrWait* w = &n->place.wait;
    KrPollFile* f = n->file;
    int won = n->won;
    /* Whoever closes the connection needs this lock. So while we have it, `fd` cannot become
     * the connection of somebody else. */
    kr_sys_lock(&f->lock);
    if (!has_place) {
        /* After this, nobody can find it any more. */
        kr_poll_list_remove(f, &n->poll);
        if (w->limit != KR_TIME_NEVER) kr_limits_remove(w);
        won = atomic_load(&w->won);
    }
    if (f->version != n->version) {
        won = KR_POLL_CLOSED;
    } else if (!has_place && won == KR_WAIT_TIMED_OUT) {
        /* Something can have arrived in time that has not been reported yet. */
        int there = kr_poll_peek(n->fd, kr_note_what(n));
        if (there != 0) won = there;
    } else if (!has_place && won == KR_POLL_LOOK && n->looks == KR_NOTE_LOOKS) {
        won = kr_poll_peek(n->fd, kr_note_what(n));
        /* If the report came late, somebody has already used what it was about. */
        if (won == 0) won = kr_note_wait(n);
        if (won < 0) won = KR_POLL_LOOK; /* the task finds the error itself */
    }
    kr_sys_unlock(&f->lock);
    return won;
}

/* A worker has taken this note out of a queue. Returns a real task for it. Or NULL if there is
 * nothing more to do now: it waits again, for the same or because there are too many tasks, or it
 * needed no task. */
KR_UNUSED static KrTask* kr_note_start(KrTask* t) {
    KrTasks* p = &kr_tasks;
    KrNote* n = (KrNote*)(void*)t;
    KrWait* w = &n->place.wait;
    bool has_place = n->won != 0; /* it had a reason before, and has waited for a place */
    int won = KR_POLL_LOOK;
    if (n->file != NULL) {
        won = kr_note_won(n, has_place);
        if (won == 0) return NULL;
        int why = kr_note_why(won);
        memcpy(n->args, &why, sizeof(why));
    }
    if (!n->counts) {
        /* This is a short part of the runtime. It cannot wait for a place, because others
         * may only give theirs back after it has run. */
        t->run(t->args);
        kr_free(n, sizeof(KrNote) + t->size);
        return NULL;
    }
    if (!has_place && !kr_place_try()) {
        n->won = won;
        kr_sys_lock(&p->lock);
        /* Nobody can give it a place before this ends, because that needs the lock too. */
        has_place = kr_place_wait(&n->place);
        if (!has_place) {
            atomic_store(&w->won, 0);
            atomic_store(&t->state, KR_TASK_WAITS);
        }
        kr_sys_unlock(&p->lock);
        if (!has_place) return NULL;
    }
    KrTask* started = kr_task_new(kr_worker_here(), t->serves, t->run, t->args, t->size);
    kr_free(n, sizeof(KrNote) + t->size);
    return started;
}

/* ---- Waiting like `poll` ---- */

/* Like `poll`, but in a task only the task waits. Returns how many are ready, 0 after
 * the limit, or an error of the system as a negative number.
 *
 * `seen` can be NULL. Otherwise the caller has just tried to use the first file, will try
 * again after this, and `seen` has the state of every file from before it tried. Then a
 * task does not ask the system again before the limit. So the answer is always that the first
 * file is ready, and that can be wrong. */
KR_UNUSED static int kr_poll(struct pollfd* p, size_t n, int64_t limit, const unsigned long long* seen) {
    if (n > KR_POLL_MOST) return -EINVAL;
    bool park = kr_task_here() != NULL;
    unsigned long long now[KR_POLL_MOST];
    for (;;) {
        /* What came in time may not have been reported yet. So the last thing before 0 is always a question
         * to the system, and it begins after the limit. */
        bool late = kr_time_left(limit) == 0;
        if (late || !park || seen == NULL) {
            for (size_t i = 0; i < n; i++) now[i] = kr_poll_state(p[i].fd);
            if (!park) kr_c_keeps_thread();
            int ready = poll(p, (nfds_t)n, park ? 0 : kr_poll_ms(limit));
            if (ready > 0) return ready;
            if (ready < 0 && errno == EAGAIN) kr_task_sleep_ms(1); /* macOS is short of memory */
            else if (ready < 0 && errno != EINTR) return -errno;
        }
        if (late) return 0;
        if (!park) continue;
        int won = kr_poll_park(p, n, seen != NULL ? seen : now, limit, NULL);
        if (won == KR_POLL_CLOSED) {
            p[0].revents = POLLNVAL;
            return 1;
        }
        /* It keeps the thread, and waits like any other thread. */
        if (won == KR_POLL_FAILED) park = false;
        if (won == KR_POLL_LOOK && seen != NULL) {
            p[0].revents = p[0].events;
            return 1;
        }
    }
}

/* For a new file, before anybody waits for it. An earlier one with the same number may
 * have been closed without `kr_poll_close`. If somebody still waits for that one, they
 * get POLLNVAL, and not what arrives for the new one. */
KR_UNUSED static void kr_poll_start(int fd) {
    KrPollFile* f = kr_poll_known(fd);
    if (f == NULL) return;
    kr_sys_lock(&f->lock);
    f->asked = 0;
    f->version++;
    /* One more change, so that nobody mixes it up with the earlier one. */
    atomic_store(&f->state, (atomic_load(&f->state) | KR_POLL_LEFT) + 1u + KR_POLL_NEW);
    atomic_store(&f->local, false);
    atomic_store(&f->large, false);
    KrPollWait* won = kr_poll_list_win(f, KR_POLL_IN | KR_POLL_OUT, KR_POLL_CLOSED);
    kr_sys_unlock(&f->lock);
    kr_poll_wake_all(won, NULL);
}

/* It is a Unix socket. Call this after `kr_poll_start`. */
KR_UNUSED static void kr_poll_set_local(int fd) {
    KrPollFile* f = kr_poll_file(fd);
    if (f != NULL) atomic_store(&f->local, true);
}

KR_UNUSED static bool kr_poll_is_local(int fd) {
    KrPollFile* f = kr_poll_known(fd);
    return f != NULL && atomic_load(&f->local);
}

/* Closes a file that tasks may still wait for. They get POLLNVAL. Without this, they
 * could go on waiting for the next file that gets the same number. */
KR_UNUSED static void kr_poll_close(int* fd) {
    KrPollFile* f = kr_poll_known(*fd);
    if (f == NULL) {
        if (*fd >= 0) close(*fd);
        *fd = -1;
        return;
    }
    kr_sys_lock(&f->lock);
    KrPollWait* won = kr_poll_list_win(f, KR_POLL_IN | KR_POLL_OUT, KR_POLL_CLOSED);
#if defined(__linux__)
    struct epoll_event e; /* old systems want one, but do not use it */
    memset(&e, 0, sizeof(e));
    if (f->asked != 0) epoll_ctl(atomic_load(&kr_poll_all.fd), EPOLL_CTL_DEL, *fd, &e);
#endif
    f->asked = 0;
    f->version++;
    close(*fd);
    *fd = -1;
    kr_sys_unlock(&f->lock);
    kr_poll_wake_all(won, NULL);
}

#endif
