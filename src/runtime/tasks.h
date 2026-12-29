/* ============================================================================
 * `spawn`: many tasks on a few threads
 *
 * Needs KRAKEN_RUNTIME_H with KR_TASKS, and clock.h before it. KRAKEN_SYNC_H already
 * has this file in it.
 *
 * Each task has its own stack. A task that waits gives its thread to another task, and
 * later goes on where it was, maybe on another thread. That only happens inside
 * `kr_wait`, `kr_task_yield` and what calls them, never in the middle of other code.
 *
 * There are three kinds of code here:
 * - Code of a task runs on the stack of the task.
 * - Code of a worker runs on the normal stack of a thread. It picks the next task,
 *   and cleans up after a task that has ended.
 * - Code of the watcher runs on one more thread. It ends waits that took too long, and
 *   adds a worker when the others are busy for a long time.
 *
 * Anything can also be called from a thread that is not a worker, such as the main one or
 * one that `spawn_os` has started. A wait there keeps the thread.
 * ============================================================================ */
#ifndef KR_STD_TASKS
#define KR_STD_TASKS

#if !defined(KR_TASKS)
#error "a program with tasks needs `#define KR_TASKS 1` before the Kraken runtime"
#endif

#include <fcntl.h>
#include <pthread.h>
#include <sched.h>
#include <stdatomic.h>
#include <sys/mman.h>
#include <unistd.h>

/* ---- The sanitizers ----
 *
 * They have to know which stack is in use. */

#if defined(__has_feature)
#if __has_feature(address_sanitizer)
#define KR_TASKS_ASAN 1
#include <sanitizer/asan_interface.h>
#include <sanitizer/common_interface_defs.h>
#include <sanitizer/lsan_interface.h>
#endif
#if __has_feature(thread_sanitizer)
#define KR_TASKS_TSAN 1
void* __tsan_get_current_fiber(void);
void* __tsan_create_fiber(unsigned flags);
void __tsan_destroy_fiber(void* fiber);
void __tsan_switch_to_fiber(void* fiber, unsigned flags);
void __tsan_acquire(void* at);
void __tsan_release(void* at);
/* Without this flag, ThreadSanitizer believes that all tasks of one thread wait for
 * each other. Then it does not report it if they use something at the same time. */
#define KR_TSAN_NO_ORDER 1u
#endif
#endif

/* These few functions hand over between a task and its worker. */
#define KR_HANDOVER KR_NOINLINE KR_NO_THREAD_CHECK

/* What this task or thread did before `gives`, has happened for whoever `takes` it. */
KR_UNUSED static inline void kr_order_give(void* at) {
#if defined(KR_TASKS_TSAN)
    __tsan_release(at);
#else
    (void)at;
#endif
}

KR_UNUSED static inline void kr_order_take(void* at) {
#if defined(KR_TASKS_TSAN)
    __tsan_acquire(at);
#else
    (void)at;
#endif
}

/* ---- Locks and conditions of the system ---- */

/* Locking twice from one thread would wait forever. One kind of lock notices that, but it
 * is slower. So only programs that are built for finding mistakes use it. */
#if defined(__OPTIMIZE__) && !defined(KR_TASKS_ASAN) && !defined(KR_TASKS_TSAN)
#define KR_MUTEX_KIND PTHREAD_MUTEX_NORMAL
#else
#define KR_MUTEX_KIND PTHREAD_MUTEX_ERRORCHECK
#endif

KR_UNUSED static void kr_mutex_start(pthread_mutex_t* lock) {
    pthread_mutexattr_t attr;
    if (pthread_mutexattr_init(&attr) != 0 ||
        pthread_mutexattr_settype(&attr, KR_MUTEX_KIND) != 0 ||
        pthread_mutex_init(lock, &attr) != 0) {
        kr_fatal("could not make a lock");
    }
    pthread_mutexattr_destroy(&attr);
}

KR_UNUSED static void kr_sys_lock(pthread_mutex_t* lock) {
    if (pthread_mutex_lock(lock) != 0) kr_fatal("could not lock");
}

KR_UNUSED static void kr_sys_unlock(pthread_mutex_t* lock) {
    if (pthread_mutex_unlock(lock) != 0) kr_fatal("could not unlock");
}

KR_UNUSED static void kr_cond_start(pthread_cond_t* c) {
#if defined(__APPLE__)
    bool ok = pthread_cond_init(c, NULL) == 0;
#else
    /* The normal clock can jump when somebody sets it. */
    pthread_condattr_t attr;
    bool ok = pthread_condattr_init(&attr) == 0 &&
              pthread_condattr_setclock(&attr, CLOCK_MONOTONIC) == 0 &&
              pthread_cond_init(c, &attr) == 0;
    pthread_condattr_destroy(&attr);
#endif
    if (!ok) kr_fatal("could not make a condition");
}

/* Returns false if the limit has passed. It can also return early, so always look
 * again at what you wait for, also after false. */
KR_UNUSED static bool kr_cond_wait(pthread_cond_t* c, pthread_mutex_t* lock, int64_t limit) {
    if (limit == KR_TIME_NEVER) {
        pthread_cond_wait(c, lock);
        return true;
    }
    int64_t left = kr_time_left(limit);
    if (left == 0) return false;
#if defined(__APPLE__)
    const struct timespec t = {(time_t)(left / 1000000000), (long)(left % 1000000000)};
    return pthread_cond_timedwait_relative_np(c, lock, &t) != ETIMEDOUT;
#else
    const struct timespec t = {(time_t)(limit / 1000000000), (long)(limit % 1000000000)};
    return pthread_cond_timedwait(c, lock, &t) != ETIMEDOUT;
#endif
}

/* ---- Threads ---- */

/* As much stack as the main thread normally has. macOS gives others only 512 KB,
 * and a Kraken program can have large arrays there. The system only uses memory for
 * the part that a thread has touched. */
#define KR_THREAD_STACK ((size_t)8 << 20)

/* Starts a thread that nobody waits for. Returns 0 or an error. */
KR_UNUSED static int kr_thread_start(void* (*run)(void*), void* arg) {
    pthread_t thread;
    pthread_attr_t attr;
    int err = pthread_attr_init(&attr);
    if (err != 0) return err;
    err = pthread_attr_setdetachstate(&attr, PTHREAD_CREATE_DETACHED);
    if (err == 0) err = pthread_attr_setstacksize(&attr, KR_THREAD_STACK);
    if (err == 0) err = pthread_create(&thread, &attr, run, arg);
    pthread_attr_destroy(&attr);
    return err;
}

/* ---- What a task is ---- */

/* The stack of a task is as large as that of a thread. Nobody can touch the part just
 * below it, so a task that needs more ends with a message. */
#define KR_TASK_STACK KR_THREAD_STACK
#define KR_TASK_GUARD ((size_t)64 << 10)

/* Larger arguments do not go on the stack. */
#define KR_TASK_ARGS_MOST ((size_t)4096)

typedef enum KrTaskState {
    KR_TASK_RUNS = 0, /* or it is in a queue */
    KR_TASK_WAITS,
    KR_TASK_WOKEN, /* before it had really stopped. The number of the queue for it is added to this. */
} KrTaskState;

/* This is at the top of its stack, followed by the arguments. A task that starts later has no
 * stack yet, see events.h. */
typedef struct KrTask {
    _Alignas(16) void* sp; /* where its stack is, while it does not run */
    struct KrTask* next;
    void (*run)(void* args);
    void* args;
    size_t size;
    uint8_t* low; /* the lowest byte of its stack, or NULL if it has not started */
    atomic_int state;
    /* Only for whoever has the task just now, because the two share a byte. */
    bool is_note : 1;     /* waits for a connection before it starts, see events.h */
    bool goes_first : 1;  /* was ready before all in the shared list, see `kr_worker_sleep` */
    atomic_bool hurries;  /* it was just given a lock, see KR_GIVEN */
    atomic_uchar hurried; /* how often, since it was last in KR_IN_TURN */
    bool serves;          /* belongs to the visitors of a server, see `kr_serves_here` */
#if defined(KR_TASKS_ASAN)
    void* fake;
#endif
#if defined(KR_TASKS_TSAN)
    void* fiber;
#endif
#if defined(KR_CLEANS_UP)
    KrCrashes crashes;
#endif
} KrTask;

/* ---- Workers ---- */

#define KR_THREADS_MOST ((size_t)256)
#define KR_QUEUE_SIZE 256u /* a power of 2 */

/* Why a task gave the thread back. */
typedef enum KrTaskStop {
    KR_STOP_WAITS,
    KR_STOP_YIELDS,
    KR_STOP_YIELDS_WITH_LOCK,
    KR_STOP_ENDED,
} KrTaskStop;

/* Tasks that are ready. One that has got a lock or a value from another task need not wait until
 * thousands of others have had their turn. But after it, the next one in turn has to come. So whoever comes
 * back again and again does not hold up the others.
 *
 * New tasks have no stack yet. If all of them began at once, thousands would soon wait for something, each
 * with its stack, before the first ones could end. So as long as some are in KR_FIRST, a worker only begins a
 * new one after another one has ended, or if it has not begun one for KR_NEW_EVERY_NS. If that happens again
 * and again and none ends, it does so more and more often. Counting turns instead does not work: if a task
 * needs a hundred turns until it ends, and a new one begins after every eighth, there are more and more.
 *
 * If nobody is in KR_FIRST, new ones and those in turn take turns. But if a new one ends at once, the next new
 * one can follow, for about KR_NEW_FOLLOW_US. So whoever starts many small ones and then yields lets them go
 * first. After a large one, which needs KR_NEW_LARGE_US, somebody in turn is next. So many large ones do not
 * hold up a server, or a lock that others want. */
typedef enum KrKind {
    KR_FIRST,
    KR_IN_TURN, /* those that waited for a connection or a time */
    KR_YIELDED, /* those that let others go first, and those that get a slow lock, see kr_worker_next_in_turn */
    KR_NEW,
    KR_TAKEN,   /* new ones that a worker has taken from the shared list before it needs them */
    KR_AWAITED, /* new ones that a task waits for, see `kr_worker_next_new` */
    KR_QUEUES,
    KR_GIVEN = KR_QUEUES, /* see below */
    KR_KINDS,
} KrKind;

/* For the shared lists and the turns, there is only one kind of new ones. */
#define KR_KIND_IN_LISTS(kind) ((kind) == KR_TAKEN || (kind) == KR_AWAITED ? KR_NEW : (KrKind)(kind))

/* KR_GIVEN are tasks that have just been given a lock. Nobody else can have the lock before that task has run.
 * If the workers began new tasks in that time, each of those could come to the lock and wait there, with
 * everything that it already owns. So a lock that somebody has had for a moment too long could make thousands
 * of them wait.
 *
 * So the first worker that is done with its task takes such a one next. It is not left to the worker that gave
 * it the lock, because the task there could go on for a long time. But every eighth time, a worker takes one of
 * the others. And without a turn in KR_IN_TURN, a task can only do this a few times. Otherwise some could take a
 * lock again and again, and the others would nearly never get a turn. */
#define KR_TASK_HURRIES 4u

#ifndef KR_NEW_EVERY_NS
#define KR_NEW_EVERY_NS 200000
#endif

/* `ends` has the length in its lowest 16 bits, and above that the place of the first one. Each time that some
 * are taken, that number changes. If they were the last ones, it goes on by KR_QUEUE_SIZE, which is the same
 * place. So whoever has looked before that notices it. */
typedef struct KrQueue {
    atomic_uint_least64_t ends;
    _Atomic(KrTask*) all[KR_QUEUE_SIZE];
} KrQueue;

#define KR_QUEUE_PLACE ((uint64_t)1 << 16)

typedef struct KrTaskList {
    KrTask* first;
    KrTask* last;
    atomic_size_t len;
} KrTaskList;

typedef struct KrWorker {
    /* Its own tasks. Only this thread adds at the tail. Everybody takes at the head. */
    KrQueue ready[KR_QUEUES];

    /* Goes up when a task starts to run here and when it stops. So it is odd while one
     * runs. */
    atomic_uint runs;
    atomic_bool stuck; /* the watcher saw no change between two looks */
    unsigned seen;     /* what it saw the last time */

    /* These are only for the thread itself. */
    void* sp; /* where its own stack is, while a task runs */
    KrTask* now;
#if defined(KR_CALLED_BY_C)
    KrTask* below; /* the task that has called C, while that calls Kraken. Then `now` is NULL */
#endif
    KrTaskStop stop;
    bool went_first; /* its last task was one of KR_FIRST */
    bool new_next;   /* the last one of the others was not a new one */
    bool took_new;   /* its last task was a new one, and nobody was in KR_FIRST */
    bool new_follows;  /* it has just done a new one, which was small and ended at once */
    bool new_had_time; /* new ones have followed each other for long enough, or the last one was large */
    int64_t new_since; /* when the first of them began, in ticks */
    int64_t new_from;  /* when the last one ended, or the first one began */
    int64_t new_large; /* a new one that needs so many ticks is large */
    int64_t new_long;  /* for so many ticks, they may follow each other */
    bool new_may;    /* a new one may begin, because one has ended */
    unsigned news;   /* so many new ones have begun here */
    unsigned refills; /* so often there was none left in KR_TAKEN */
    atomic_size_t join_waits; /* so often a task here has begun to wait for the end of another one */
    atomic_size_t join_ends;  /* so often a task that ended here had one that waited for it */
    unsigned newer;        /* so many of them began before the oldest one, since that last had its turn */
    int64_t oldest_at;     /* `new_since` at that time */
    int64_t oldest_waits;  /* so many ticks */
    bool takes_oldest;
    atomic_bool runs_oldest;  /* the task that runs now is the last oldest one */
    atomic_bool oldest_joins; /* that one has started others and waits for them */
    unsigned look_at; /* so many has this worker looked at, whether they have some there */
    struct KrWorker* has_taken; /* another one with some in KR_TAKEN, seen by `kr_worker_begins_new` */
    int64_t began;   /* when the last one did that had to wait for this moment */
    int64_t sooner;  /* so much earlier than after KR_NEW_EVERY_NS the next one may begin */
    int64_t looked;  /* when this worker last read the clock for that */
    unsigned skips;  /* so many turns without the clock come after each one with it */
    unsigned skipped;
    int more;            /* so many more have begun than ended here since it was last looked at */
    bool early;          /* then it was too early for the next one */
    int64_t begun_until; /* the new tasks that began here are enough until then */
    int64_t nap;         /* so long, if it is too early */
    uint64_t others_seen; /* when it last thought about tasks that aren't here, in kr_quick_ticks */
    uint64_t others_wait; /* it does so again after so many of them */
    bool shared_next;     /* the next one in turn is one of the shared ones */
    bool shared_last;     /* that was so for the last one */
    unsigned others;      /* so many in KR_IN_TURN went since the last one in KR_YIELDED */
    unsigned yields;      /* so many of those have gone here */
    unsigned holder_yields; /* so often a task with a lock has yielded here */
    uintptr_t low;   /* its own stack */
    uintptr_t high;
    KrTask* spare;  /* the stacks of tasks that have ended, see `kr_stack_end`, or NULL */
    unsigned spares;
    unsigned turns;
    uint32_t random;
    bool searching; /* also set by whoever wakes it up */
#if defined(KR_TASKS_ASAN)
    const void* asan_low;
    size_t asan_size;
#endif
#if defined(KR_TASKS_TSAN)
    void* fiber;
#endif

    /* These need the lock of `kr_tasks`. */
    bool used;
    bool woken;
    struct KrWorker* next_idle;
    pthread_cond_t wake;
} KrWorker;

/* ---- All tasks ----
 *
 * How many workers should be awake
 * - `allowed` of them: as many as there are processors, and one more for each worker
 *   whose task has not stopped for a while. That one may be reading a slow file, or
 *   calculating. The watcher marks these workers as stuck. A worker takes its mark away
 *   as soon as the task stops, so the extra ones go back to sleep.
 * - If fewer are awake, whoever makes a task ready also wakes up a worker, unless one is
 *   already searching. A worker that finds something and was the only one searching
 *   wakes up the next, if there is more to do.
 * - If as many are awake, the watcher looks every 10 ms who is stuck. It only does that
 *   while tasks are ready that nobody runs. Whoever asks for that says so in `looks`, so
 *   the others need not wake it up again.
 *
 * Nobody may be forgotten
 * - A worker first says that it stops, and then looks once more at all queues. Whoever
 *   makes a task ready first puts it in a queue, and then looks who is awake. So at
 *   least one of the two sees the other.
 *
 * Who waits for connections (see events.h)
 * - A worker without work first looks whether something has arrived. So while there is a
 *   lot to do, every worker gets its own tasks, and none has to sleep and wake up.
 * - A worker that has nothing else to do, the poller. If something arrives, it runs that task
 *   itself, so no other thread has to wake up.
 * - With one or two processors, nobody becomes a poller while as many are awake as may be. That one would
 *   hear everything, could run nothing, and would give it all to those who are awake. They would never run out
 *   of work, so it would never end, and each request would need two switches between threads. With more
 *   processors that ends by itself, and without a poller all of them would sleep and wake up all the time.
 * - A worker that has run many tasks in a row also looks, if nobody has for a while.
 * - If nobody has looked for 1 ms, the watcher wakes up a worker to become the poller. If all are
 *   busy, it looks at the connections itself, at least every 10 ms. It does that until there is a
 *   poller and nothing has arrived for 1 ms.
 * - With few visitors, the watcher would have to wake up twice for each request, only to find that
 *   there is a poller again. So while little arrives, there are two pollers. When one of them runs a
 *   task, the other one is there for whatever comes next. While a lot arrives, the watcher is awake
 *   anyway, and a second poller would only take work away from the first. */

/* How many tasks can live at once, unless the program says something else. On Linux each
 * one needs two areas of memory, and many systems allow a program 65,530. So this uses at
 * most half of what the system allows. */
#define KR_TASKS_MOST ((size_t)65536)
#define KR_TASKS_MOST_SAFE ((size_t)16384)
#define KR_TASKS_IDLE_MS 10000
#define KR_TASKS_LOOK_MS 10
/* A lot arrives if so many pollers in a row stop so soon after the one before. And little arrives
 * after so many longer pauses without that, in which nearly no worker has looked. On macOS, the system
 * wakes up both pollers each time, so there two of them are only worth it with really few visitors. */
#define KR_TASKS_RUSH 16u
#if defined(KR_TASKS_RUSH_NS) /* the tests choose it */
#elif defined(__APPLE__)
#define KR_TASKS_RUSH_NS 1000000
#else
#define KR_TASKS_RUSH_NS 25000
#endif
#define KR_TASKS_PAUSES 3u
#define KR_POLL_FEW 2u /* so many processors are few, see "Who waits for connections" */
#define KR_TASKS_POLL_NS 200000 /* after this long, a busy worker looks at the connections */
#define KR_STACKS_KEPT ((size_t)256)

typedef struct KrTasks {
    pthread_mutex_t lock;
    pthread_cond_t ended; /* no task is left, in one of the two counters */
    pthread_cond_t look;  /* the watcher has something to do */

    KrTaskList shared[KR_KINDS]; /* ready, for any worker */

    /* A busy server changes `serving` and `live` for each request, so that needs no lock. */
    atomic_size_t left;    /* all that have not ended, also those that `spawn` holds, but without the next ones */
    atomic_size_t serving; /* the same for those that belong to the visitors of a server */
    atomic_size_t live;    /* both without those that `spawn` holds, and without those of `spawn_os` */
    atomic_size_t most; /* how many may live */
    atomic_bool full;   /* somebody waits in `spawn`. Only changes with the lock. */
    size_t waiting;     /* tasks that wait there */
    struct KrSpawnWait* spawn_first; /* all that wait there, also threads */
    struct KrSpawnWait* spawn_last;

    size_t threads;
    size_t most_threads;
    size_t processors;
    size_t stuck;           /* how many workers are marked as stuck */
    atomic_bool look_helps; /* `allowed` can still go up */
    atomic_bool looks;      /* the watcher looks every 10 ms, or was asked to */
    atomic_size_t awake;
    atomic_size_t allowed;
    atomic_size_t searching;
    atomic_size_t slots; /* only the first of `kr_workers` have ever been used */
    KrWorker* idle;      /* the newest first */
    int64_t idle_ms;     /* how long a worker sleeps before it ends */

    atomic_bool watched; /* the watcher exists. Only changes with the lock. */

    size_t pollers;       /* they sleep until something arrives on a connection. Not in `idle` */
    atomic_bool poll_calm; /* little arrives, so there are two of them. Only changes with the lock. */
    size_t poll_calls;    /* how many of them have been called for something else, and have not heard
                           * it yet. Any of them can come. Whoever calls counts it as awake. */
    unsigned rush;        /* how many pollers in a row have stopped soon after the one before */
    int64_t poll_stopped; /* when the last one did because something had arrived */
    unsigned poll_pauses; /* how many longer pauses there were since a lot has arrived */
    size_t polls_then;    /* what `polls` was then */
    atomic_size_t polls;  /* how often a worker has looked at the connections */
    atomic_llong polled;  /* when somebody last did, or KR_TIME_NEVER while a poller waits */
    bool poll_watched;    /* the watcher looks whether there is a poller again */
    atomic_llong watcher_until; /* when it wakes up by itself, or 0 while it is awake */

    pthread_mutex_t stacks_lock;
    KrTask* stacks; /* of tasks that have ended */
    size_t stacks_len;
} KrTasks;

static KrTasks kr_tasks;
static KrWorker kr_workers[KR_THREADS_MOST];
static pthread_once_t kr_tasks_once = PTHREAD_ONCE_INIT;
static atomic_bool kr_tasks_are_open;

static _Thread_local KrWorker* kr_worker;
KR_THREAD_DATA(KrWorker*, kr_worker_place, &kr_worker)

/* The worker that runs this code, or NULL on other threads. After a wait it can be
 * another one, so do not keep it. */
KR_UNUSED static KrWorker* kr_worker_here(void) { return *kr_worker_place(); }

/* The task that runs this code, or NULL. */
KR_HANDOVER static KrTask* kr_task_here(void) {
    KrWorker* w = *kr_worker_place();
    return w == NULL ? NULL : w->now;
}

/* The task that has called C, if C has called this code, or NULL. See callbacks.h. */
#if defined(KR_CALLED_BY_C)
KR_NO_THREAD_CHECK static KrTask* kr_task_below(void) {
    KrWorker* w = *kr_worker_place();
    return w == NULL ? NULL : w->below;
}
#else
KR_UNUSED static inline KrTask* kr_task_below(void) { return NULL; }
#endif

static _Thread_local bool kr_os_serves;
KR_THREAD_DATA(bool, kr_os_serves_place, &kr_os_serves)

/* Whether the task or thread that runs this code belongs to the visitors of a server. What it starts does too. So a
 * server that stops waits for a task that a page has started, but not for one that `main` has started. */
KR_UNUSED static bool kr_serves_here(void) {
    KrTask* t = kr_task_here();
    if (t == NULL) t = kr_task_below();
    return t != NULL ? t->serves : *kr_os_serves_place();
}

#if defined(KR_CLEANS_UP)
static _Thread_local KrCrashes kr_thread_crashes;
KR_THREAD_DATA(KrCrashes, kr_thread_crashes_place, &kr_thread_crashes)

KR_UNUSED static KrCrashes* kr_crashes_here(void) {
    KrTask* t = kr_task_here();
    return t != NULL ? &t->crashes : kr_thread_crashes_place();
}
#endif

#ifndef KR_PROCESSORS /* also in os.h, which does not need this file */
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

/* The caller holds the lock. */
KR_UNUSED static void kr_tasks_allow(void) {
    size_t n = kr_tasks.processors + kr_tasks.stuck;
    /* After `kr_tasks_limit` more tasks can live than the limit, and each may need the
     * others to go on. */
    size_t live = atomic_load(&kr_tasks.live);
    size_t most = atomic_load(&kr_tasks.most);
    if (live > most) most = live;
    if (most > KR_THREADS_MOST) most = KR_THREADS_MOST;
    kr_tasks.most_threads = most;
    atomic_store(&kr_tasks.look_helps, n < most);
    atomic_store(&kr_tasks.allowed, n < most ? n : most);
}

KR_UNUSED static size_t kr_tasks_most_normal(void) {
#if defined(__linux__)
    char text[32] = "";
    int fd = open("/proc/sys/vm/max_map_count", O_RDONLY | O_CLOEXEC);
    ssize_t n = fd < 0 ? 0 : read(fd, text, sizeof(text) - 1u);
    if (fd >= 0) close(fd);
    size_t most = n > 0 ? (size_t)strtoull(text, NULL, 10) / 4u : 0;
    if (most < KR_TASKS_MOST_SAFE) return KR_TASKS_MOST_SAFE;
    return most < KR_TASKS_MOST ? most : KR_TASKS_MOST;
#else
    return KR_TASKS_MOST;
#endif
}

static void kr_limits_start(void);

KR_UNUSED static void kr_tasks_start(void) {
    kr_mutex_start(&kr_tasks.lock);
    kr_mutex_start(&kr_tasks.stacks_lock);
    kr_cond_start(&kr_tasks.ended);
    kr_cond_start(&kr_tasks.look);
    kr_limits_start();
    atomic_store(&kr_tasks.most, kr_tasks_most_normal());
    kr_tasks.idle_ms = KR_TASKS_IDLE_MS;
    kr_tasks.processors = kr_processors();
    kr_tasks_allow();
    atomic_store_explicit(&kr_tasks_are_open, true, memory_order_release);
}

KR_UNUSED static void kr_tasks_open(void) {
    if (atomic_load_explicit(&kr_tasks_are_open, memory_order_acquire)) return;
    if (pthread_once(&kr_tasks_once, kr_tasks_start) != 0) kr_fatal("could not set up tasks");
}

KR_UNUSED static pthread_mutex_t* kr_tasks_lock(void) {
    kr_tasks_open();
    kr_sys_lock(&kr_tasks.lock);
    return &kr_tasks.lock;
}

/* ---- Stacks ---- */

/* Room for a task and its arguments, at the top of a stack. */
KR_UNUSED static size_t kr_task_top(size_t size) {
    return (sizeof(KrTask) + (size > KR_TASK_ARGS_MOST ? 0 : size) + 15u) & ~(size_t)15;
}

KR_UNUSED static uint8_t* kr_stack_new(void) {
    int flags = MAP_PRIVATE | MAP_ANONYMOUS;
#if defined(MAP_NORESERVE)
    flags |= MAP_NORESERVE;
#endif
#if defined(MAP_STACK)
    flags |= MAP_STACK;
#endif
    size_t all = KR_TASK_GUARD + KR_TASK_STACK;
    uint8_t* start = (uint8_t*)mmap(NULL, all, PROT_READ | PROT_WRITE, flags, -1, 0);
    if (start == MAP_FAILED || mprotect(start, KR_TASK_GUARD, PROT_NONE) != 0) {
        kr_fatal("no memory for the stack of another task");
    }
#if defined(MADV_NOHUGEPAGE)
    /* Otherwise Linux may use 2 MB of memory for a task that needs 4 KB. */
    madvise(start + KR_TASK_GUARD, KR_TASK_STACK, MADV_NOHUGEPAGE);
#endif
    return start + KR_TASK_GUARD;
}

/* The stacks that are kept only use this much memory each. That is one page on a Mac. */
#define KR_STACK_WARM ((size_t)16 << 10)

/* A stack that is kept has this at its end. */
KR_UNUSED static KrTask* kr_stack_keep(uint8_t* low, KrTask* next) {
    KrTask* t = (KrTask*)(void*)(low + KR_TASK_STACK - kr_task_top(0));
    t->low = low;
    t->next = next;
    return t;
}

/* Keeps the stack for any worker, or gives it back. */
KR_UNUSED static void kr_stack_drop(uint8_t* low) {
    size_t lower = KR_TASK_STACK - KR_STACK_WARM;
    /* Give back what the task used of the lower part. */
#if defined(__APPLE__)
    /* `madvise` is slower here, and the system then counts too little memory if a task
     * uses the stack again. */
    int flags = MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED;
    bool clean = mmap(low, lower, PROT_READ | PROT_WRITE, flags, -1, 0) == (void*)low;
#else
    bool clean = madvise(low, lower, MADV_DONTNEED) == 0;
#endif
    kr_sys_lock(&kr_tasks.stacks_lock);
    bool keep = clean && kr_tasks.stacks_len < KR_STACKS_KEPT;
    if (keep) {
        kr_tasks.stacks = kr_stack_keep(low, kr_tasks.stacks);
        kr_tasks.stacks_len++;
    }
    kr_sys_unlock(&kr_tasks.stacks_lock);
    if (!keep) munmap(low - KR_TASK_GUARD, KR_TASK_GUARD + KR_TASK_STACK);
}

/* Even a busy worker cleans one of so many stacks. It chooses them at random, because the same
 * stacks can come back in the same order again and again. Then some would never be cleaned. */
#define KR_STACK_CLEAN_EACH 16u /* a power of 2 */

/* A worker keeps so many. If each task starts others and waits for them, the number of stacks in use goes up and
 * down by a few all the time. With 4, a tree of tasks took 18 % more processor time (AMD, 4 processors). The most
 * memory that a server needed was the same with 1, 4 and 8, because a worker gives them back after a second without
 * work, see KR_STACK_SPARE_MS. Only right after tasks that had used 600 KB of their stack each, a server with two
 * workers had 10.8 MB, and 7.2 with 4. */
#define KR_STACK_SPARES 8u

KR_UNUSED static uint32_t kr_worker_random(KrWorker* w) {
    w->random = w->random * 1103515245u + 12345u;
    return w->random >> 8;
}

/* A task has ended, and its worker is back on its own stack. The worker keeps a few stacks as they
 * are. A busy server starts a task for each request, and cleaning the stack needs the system. But if a
 * task has used a lot, that may not stay for long. */
KR_UNUSED static void kr_stack_end(KrWorker* w, uint8_t* low) {
#if defined(KR_TASKS_ASAN)
    __lsan_unregister_root_region(low, KR_TASK_STACK);
    /* A function takes its marks away when it returns. Only the first few never return, and
     * they are at the top. For the whole stack this would write 1 MB each time. */
    __asan_unpoison_memory_region(low + KR_TASK_STACK - KR_STACK_WARM, KR_STACK_WARM);
#endif
    kr_order_take(&w->spare);
    bool clean = kr_worker_random(w) % KR_STACK_CLEAN_EACH == 0;
    KrTask* oldest = NULL;
    if (clean && w->spare != NULL) {
        KrTask** at = &w->spare;
        while ((*at)->next != NULL) at = &(*at)->next;
        oldest = *at;
        *at = NULL;
        w->spares--;
    }
    bool keep = !clean && w->spares < KR_STACK_SPARES;
    if (keep) {
        w->spare = kr_stack_keep(low, w->spare);
        w->spares++;
    }
    kr_order_give(&w->spare);
    if (oldest != NULL) kr_stack_drop(oldest->low);
    if (!keep) kr_stack_drop(low);
}

/* Takes a stack that the worker has kept, or returns NULL. */
KR_UNUSED static uint8_t* kr_stack_spare(KrWorker* w) {
    if (w == NULL) return NULL;
    kr_order_take(&w->spare);
    KrTask* t = w->spare;
    uint8_t* low = t == NULL ? NULL : t->low;
    if (t != NULL) {
        w->spare = t->next;
        w->spares--;
    }
    kr_order_give(&w->spare);
    return low;
}

/* Takes all of them. */
KR_UNUSED static KrTask* kr_stack_spares(KrWorker* w) {
    kr_order_take(&w->spare);
    KrTask* all = w->spare;
    w->spare = NULL;
    w->spares = 0;
    kr_order_give(&w->spare);
    return all;
}

KR_UNUSED static void kr_stack_drop_all(KrTask* t) {
    while (t != NULL) {
        KrTask* next = t->next;
        kr_stack_drop(t->low);
        t = next;
    }
}

/* After so long without anything to do, a worker gives back what the last task has used, because that
 * can be a lot. Doing this each time that it sleeps would cost a server with few visitors two calls of
 * the system and some new pages for each request. */
#define KR_STACK_SPARE_MS 1000

KR_UNUSED static bool kr_stack_has_spare(KrWorker* w) {
    kr_order_take(&w->spare);
    bool has = w->spare != NULL;
    kr_order_give(&w->spare);
    return has;
}

KR_UNUSED static void kr_stack_rest(KrWorker* w) {
    kr_stack_drop_all(kr_stack_spares(w));
}

/* For a new task. `w` is the worker that runs this code, or NULL. */
KR_UNUSED static uint8_t* kr_stack_get(KrWorker* w) {
    uint8_t* low = kr_stack_spare(w);
    if (low == NULL) {
        kr_sys_lock(&kr_tasks.stacks_lock);
        KrTask* t = kr_tasks.stacks;
        if (t != NULL) {
            kr_tasks.stacks = t->next;
            kr_tasks.stacks_len--;
        }
        kr_sys_unlock(&kr_tasks.stacks_lock);
        low = t != NULL ? t->low : kr_stack_new();
    }
#if defined(KR_TASKS_ASAN)
    __lsan_register_root_region(low, KR_TASK_STACK);
#endif
    return low;
}

/* ---- Switching ----
 *
 * Saves on the stack what a C function has to keep for its caller, stores where that
 * is, and goes on with another stack in the same way. A new stack looks as if it had
 * stopped just before `kr_task_main`.
 *
 * clang has to think that every variable that other files can see may change here. The
 * random numbers need that, see `kr_random_moved`. So neither this nor a function that
 * waits may be `pure` or `const`, and `-flto` isn't possible. */

#if defined(__has_attribute)
#if __has_attribute(disable_sanitizer_instrumentation)
#define KR_NO_SANITIZER __attribute__((disable_sanitizer_instrumentation))
#endif
#endif
#if !defined(KR_NO_SANITIZER)
#define KR_NO_SANITIZER
#endif

KR_NO_SANITIZER __attribute__((naked, noinline, unused)) static void
kr_switch(void** from KR_UNUSED, void* to KR_UNUSED) {
#if defined(__aarch64__)
    __asm__("sub sp, sp, #176\n"
            "stp x19, x20, [sp]\n"
            "stp x21, x22, [sp, #16]\n"
            "stp x23, x24, [sp, #32]\n"
            "stp x25, x26, [sp, #48]\n"
            "stp x27, x28, [sp, #64]\n"
            "stp x29, x30, [sp, #80]\n"
            "stp d8, d9, [sp, #96]\n"
            "stp d10, d11, [sp, #112]\n"
            "stp d12, d13, [sp, #128]\n"
            "stp d14, d15, [sp, #144]\n"
            "str x30, [sp, #160]\n" /* where to go on */
            "mov x9, sp\n"
            "str x9, [x0]\n"
            "mov sp, x1\n"
            "ldp x19, x20, [sp]\n"
            "ldp x21, x22, [sp, #16]\n"
            "ldp x23, x24, [sp, #32]\n"
            "ldp x25, x26, [sp, #48]\n"
            "ldp x27, x28, [sp, #64]\n"
            "ldp x29, x30, [sp, #80]\n"
            "ldp d8, d9, [sp, #96]\n"
            "ldp d10, d11, [sp, #112]\n"
            "ldp d12, d13, [sp, #128]\n"
            "ldp d14, d15, [sp, #144]\n"
            "ldr x9, [sp, #160]\n"
            "add sp, sp, #176\n"
            "ret x9\n");
#elif defined(__x86_64__)
    __asm__("pushq %rbp\n"
            "pushq %rbx\n"
            "pushq %r12\n"
            "pushq %r13\n"
            "pushq %r14\n"
            "pushq %r15\n"
            "subq $8, %rsp\n"
            "stmxcsr (%rsp)\n" /* how to round floats */
            "fnstcw 4(%rsp)\n"
            "movq %rsp, (%rdi)\n"
            "movq %rsi, %rsp\n"
            "ldmxcsr (%rsp)\n"
            "fldcw 4(%rsp)\n"
            "addq $8, %rsp\n"
            "popq %r15\n"
            "popq %r14\n"
            "popq %r13\n"
            "popq %r12\n"
            "popq %rbx\n"
            "popq %rbp\n"
            "retq\n");
#else
#error "tasks need arm64 or x86-64"
#endif
}

/* Prepares a new stack. `top` is a multiple of 16. */
KR_UNUSED static void* kr_switch_prepare(uint8_t* top, void (*main)(void)) {
    uint64_t at;
    memcpy(&at, &main, sizeof(at));
#if defined(__aarch64__)
    /* The registers x29 and x30 are 0, so a debugger knows that nothing comes before. */
    uint64_t saved[22] = {0};
    saved[20] = at;
#else
    /* A function expects a stack that is a multiple of 16, after its caller has pushed 8
     * bytes. The last value stands for those. It is 0, so nothing comes before. */
    uint64_t saved[9] = {0};
    uint32_t mxcsr;
    uint16_t fcw;
    __asm__("stmxcsr %0\n fnstcw %1" : "=m"(mxcsr), "=m"(fcw));
    memcpy(&saved[0], &mxcsr, sizeof(mxcsr));
    memcpy((uint8_t*)&saved[0] + 4, &fcw, sizeof(fcw));
    saved[7] = at;
#endif
    return memcpy(top - sizeof(saved), saved, sizeof(saved));
}

/* Notes in the program that say where a function keeps what its caller needs. Not every build has them. */
#if defined(__GCC_HAVE_DWARF2_CFI_ASM)
#define KR_CFI(note) note "\n"
#else
#define KR_CFI(note) ""
#endif

/* Calls `run(args)` on another stack. `sp` is a multiple of 16. If the program crashes in there, the list of calls goes on
 * with the caller of this, on its own stack: on Linux because of the notes, and on macOS because x29 or rbp leads there. */
KR_NO_SANITIZER __attribute__((naked, noinline, unused)) static void
kr_call_on(void* args KR_UNUSED, void (*run)(void* args) KR_UNUSED, void* sp KR_UNUSED) {
#if defined(__aarch64__)
    __asm__("stp x29, x30, [sp, #-16]!\n"
            "mov x29, sp\n"
            KR_CFI(".cfi_def_cfa x29, 16")
            KR_CFI(".cfi_offset x30, -8")
            KR_CFI(".cfi_offset x29, -16")
            "mov sp, x2\n"
            "blr x1\n"
            "mov sp, x29\n"
            "ldp x29, x30, [sp], #16\n"
            "ret\n");
#else
    __asm__("pushq %rbp\n"
            "movq %rsp, %rbp\n"
            KR_CFI(".cfi_def_cfa %rbp, 16")
            KR_CFI(".cfi_offset %rbp, -16")
            "movq %rdx, %rsp\n"
            "callq *%rsi\n"
            "movq %rbp, %rsp\n"
            "popq %rbp\n"
            "retq\n");
#endif
}

/* ---- Queues ---- */

KR_UNUSED static inline unsigned kr_ends_len(uint64_t ends) { return (unsigned)(ends % KR_QUEUE_PLACE); }

/* The place of the task that has `n` before it. */
KR_UNUSED static inline _Atomic(KrTask*)* kr_queue_at(KrQueue* q, uint64_t ends, unsigned n) {
    return &q->all[(ends / KR_QUEUE_PLACE + n) % KR_QUEUE_SIZE];
}

/* Only for the worker itself. Returns false if the queue is full. */
KR_UNUSED static bool kr_queue_put(KrQueue* q, KrTask* t) {
    uint64_t ends = atomic_load_explicit(&q->ends, memory_order_acquire);
    unsigned len = kr_ends_len(ends);
    if (len == KR_QUEUE_SIZE) return false;
    atomic_store_explicit(kr_queue_at(q, ends, len), t, memory_order_relaxed);
    atomic_fetch_add(&q->ends, 1u);
    return true;
}

KR_UNUSED static bool kr_queue_push(KrQueue* q, KrTask* t) {
    /* Often this is a task, and the worker below it takes `t` out again. That is the same
     * thread, but not for ThreadSanitizer. */
    kr_order_give(t);
    return kr_queue_put(q, t);
}

/* Only for the worker itself. */
KR_UNUSED static KrTask* kr_queue_pop(KrQueue* q) {
    uint64_t ends = atomic_load_explicit(&q->ends, memory_order_acquire);
    while (kr_ends_len(ends) > 0) {
        KrTask* t = atomic_load_explicit(kr_queue_at(q, ends, 0), memory_order_relaxed);
        if (atomic_compare_exchange_weak(&q->ends, &ends, ends + KR_QUEUE_PLACE - 1u)) return t;
    }
    return NULL;
}

/* Only for the worker itself. Whether `t` is the next one. */
KR_UNUSED static bool kr_queue_is_next(KrQueue* q, KrTask* t) {
    uint64_t ends = atomic_load_explicit(&q->ends, memory_order_acquire);
    return kr_ends_len(ends) > 0 && atomic_load_explicit(kr_queue_at(q, ends, 0), memory_order_relaxed) == t;
}

/* So many of the last ones are looked at. */
#define KR_QUEUE_LAST 16u

/* Only for the worker itself. How many come after `t`, or KR_QUEUE_LAST if it is not one of the last ones. */
KR_UNUSED static unsigned kr_queue_after(KrQueue* q, uint64_t ends, KrTask* t) {
    unsigned len = kr_ends_len(ends);
    for (unsigned n = 0; n < KR_QUEUE_LAST && n < len; n++) {
        if (atomic_load_explicit(kr_queue_at(q, ends, len - 1u - n), memory_order_relaxed) == t) return n;
    }
    return KR_QUEUE_LAST;
}

/* Only for the worker itself. Takes `t` if it is one of the last ones. Those that come after it are in no queue for a
 * moment, see `kr_worker_steal`. */
KR_UNUSED static bool kr_queue_take(KrQueue* q, KrTask* t) {
    KrTask* others[KR_QUEUE_LAST];
    uint64_t ends = atomic_load_explicit(&q->ends, memory_order_acquire);
    for (;;) {
        unsigned after = kr_queue_after(q, ends, t);
        if (after == KR_QUEUE_LAST) return false;
        unsigned at = kr_ends_len(ends) - after;
        for (unsigned i = 0; i < after; i++) {
            others[i] = atomic_load_explicit(kr_queue_at(q, ends, at + i), memory_order_relaxed);
        }
        const uint64_t rest = ends + KR_QUEUE_SIZE * KR_QUEUE_PLACE - (after + 1u);
        if (!atomic_compare_exchange_weak(&q->ends, &ends, rest)) continue;
        for (unsigned i = 0; i < after; i++) (void)kr_queue_put(q, others[i]);
        return true;
    }
}

/* The same. */
KR_UNUSED static unsigned kr_queue_len(KrQueue* q) {
    return kr_ends_len(atomic_load_explicit(&q->ends, memory_order_acquire));
}

/* The same. */
KR_UNUSED static bool kr_queue_is_empty(KrQueue* q) { return kr_queue_len(q) == 0; }

/* Moves half of the tasks of another worker into the own queue, which is empty, and
 * returns one of them. */
KR_UNUSED static KrTask* kr_queue_steal(KrQueue* q, KrQueue* from) {
    uint64_t own = atomic_load_explicit(&q->ends, memory_order_relaxed);
    uint64_t ends = atomic_load_explicit(&from->ends, memory_order_acquire);
    for (;;) {
        unsigned n = kr_ends_len(ends);
        n -= n / 2u;
        if (n == 0) return NULL;
        KrTask* t = NULL;
        for (unsigned i = 0; i < n; i++) {
            t = atomic_load_explicit(kr_queue_at(from, ends, i), memory_order_relaxed);
            atomic_store_explicit(kr_queue_at(q, own, i), t, memory_order_relaxed);
        }
        /* This only works if nobody has taken any of them in the meantime. More can have come. */
        const uint64_t first = ends / KR_QUEUE_PLACE;
        while (ends / KR_QUEUE_PLACE == first) {
            if (!atomic_compare_exchange_weak(&from->ends, &ends, ends + n * KR_QUEUE_PLACE - n)) continue;
            if (n > 1u) atomic_fetch_add(&q->ends, n - 1u);
            return t;
        }
    }
}

KR_UNUSED static void kr_list_push_task(KrTaskList* list, KrTask* t) {
    kr_order_take(t);
    t->next = NULL;
    if (list->first == NULL) list->first = t;
    else list->last->next = t;
    list->last = t;
    atomic_fetch_add(&list->len, 1u);
}

/* If new tasks are small, the workers would mostly wait for the lock if each of them took one at a time. So after
 * a small one, a worker takes up to so many. */
#define KR_TAKEN_MOST 16u

KR_UNUSED KR_NOINLINE static KrTask* kr_shared_pop_some(KrWorker* w, KrKind kind) {
    KrTaskList* list = &kr_tasks.shared[kind];
    /* The tasks that a new one starts here are next, and not behind those that were taken. */
    KrKind to = kind == KR_NEW ? KR_TAKEN : kind;
    size_t most = kind == KR_GIVEN ? 1u : kind != KR_NEW ? KR_QUEUE_SIZE / 2u : w->new_follows ? KR_TAKEN_MOST : 1u;
    kr_sys_lock(&kr_tasks.lock);
    size_t n = atomic_load(&list->len);
    size_t part = n / (atomic_load(&kr_tasks.awake) + 1u) + 1u;
    if (part > most) part = most;
    KrTask* t = list->first;
    size_t taken = 0;
    while (list->first != NULL && taken < part) {
        KrTask* next = list->first->next;
        /* The first one runs now, so nobody asks for its mark. Writing one here would keep the lock from all others until
         * this processor has the memory of the task. Those in KR_TAKEN always go first, so they need none either. */
        if (taken > 0) {
            if (to != KR_TAKEN) list->first->goes_first = true;
            if (!kr_queue_push(&w->ready[to], list->first)) break;
        }
        list->first = next;
        taken++;
    }
    if (list->first == NULL) list->last = NULL;
    atomic_fetch_sub(&list->len, taken);
    kr_sys_unlock(&kr_tasks.lock);
    return t;
}

/* Takes this worker's part of the shared tasks of a kind, and returns one of them. */
KR_UNUSED static KrTask* kr_shared_pop_tasks(KrWorker* w, KrKind kind) {
    return atomic_load(&kr_tasks.shared[kind].len) > 0 ? kr_shared_pop_some(w, kind) : NULL;
}

/* Several tasks that become ready together. They need the lock only once. */
typedef struct KrReady {
    KrTaskList list;
} KrReady;

/* How many tasks are ready but do not run. */
KR_UNUSED static size_t kr_tasks_ready(void) {
    size_t n = 0;
    size_t slots = atomic_load(&kr_tasks.slots);
    for (int kind = 0; kind < KR_KINDS; kind++) {
        n += atomic_load(&kr_tasks.shared[kind].len);
        for (size_t i = 0; i < slots && kind < KR_QUEUES; i++) {
            n += kr_ends_len(atomic_load(&kr_workers[i].ready[kind].ends));
        }
    }
    return n;
}

/* ---- Waking up workers ---- */

static void* kr_worker_run(void* worker);
static void* kr_watcher_run(void* unused);

/* These are in events.h. */
static bool kr_poll_is_open(void);
static bool kr_poll_is_late(void);
static int kr_poll_look(void);
static void kr_poll_look_all(void);
static void kr_poll_stop_waiting(void);
static void kr_worker_poll(KrWorker* w);
static KrTask* kr_task_start(KrWorker* w, KrTask* t);
static KrTask* kr_note_start(KrTask* t);

/* The caller holds the lock. */
KR_UNUSED static void kr_watcher_wake(void) {
    /* It only has to be woken up once. */
    if (atomic_exchange(&kr_tasks.watcher_until, 0) != 0) pthread_cond_signal(&kr_tasks.look);
}

/* All workers that may be awake are, so only the watcher can help a task that is ready. */
KR_UNUSED static bool kr_watcher_can_help(void) {
    return atomic_load(&kr_tasks.awake) >= atomic_load(&kr_tasks.allowed) &&
           atomic_load(&kr_tasks.look_helps);
}

KR_UNUSED static bool kr_watcher_has_to_look(void) {
    return kr_watcher_can_help() && !atomic_load(&kr_tasks.looks);
}

/* The caller holds the lock. */
KR_UNUSED static void kr_watcher_ask(void) {
    atomic_store(&kr_tasks.looks, true);
    kr_watcher_wake();
}

/* Lets a poller do something else. There has to be one that nobody has called yet. The caller holds the
 * lock. */
KR_UNUSED static void kr_tasks_call_poller(void) {
    atomic_fetch_add(&kr_tasks.searching, 1u);
    atomic_fetch_add(&kr_tasks.awake, 1u);
    kr_tasks.poll_calls++;
    kr_poll_stop_waiting();
}

/* Wakes up a worker that is no poller, or starts one. The caller holds the lock. */
KR_UNUSED static bool kr_tasks_wake_worker(void) {
    if (!atomic_load(&kr_tasks.watched)) {
        /* Without the watcher, some waits would never end. */
        if (kr_thread_start(kr_watcher_run, NULL) != 0) kr_fatal("could not start a thread");
        atomic_store(&kr_tasks.watched, true);
    }
    KrWorker* w = kr_tasks.idle;
    if (w == NULL) {
        size_t i = 0;
        while (i < KR_THREADS_MOST && kr_workers[i].used) i++;
        if (i == KR_THREADS_MOST) return false;
        w = &kr_workers[i];
    }
    /* It starts by searching. Saying so here keeps others from waking up one more. */
    w->searching = true;
    atomic_fetch_add(&kr_tasks.searching, 1u);
    atomic_fetch_add(&kr_tasks.awake, 1u);
    if (w == kr_tasks.idle) {
        kr_tasks.idle = w->next_idle;
        w->woken = true;
        pthread_cond_signal(&w->wake);
    } else if (kr_thread_start(kr_worker_run, w) == 0) {
        w->used = true;
        kr_tasks.threads++;
        size_t slots = (size_t)(w - kr_workers) + 1u;
        if (slots > atomic_load(&kr_tasks.slots)) atomic_store(&kr_tasks.slots, slots);
    } else {
        /* The system allows no more threads now, so use the ones there are. */
        atomic_fetch_sub(&kr_tasks.searching, 1u);
        atomic_fetch_sub(&kr_tasks.awake, 1u);
        if (kr_tasks.threads == 0) kr_fatal("could not start a thread");
        return false;
    }
    if (kr_watcher_has_to_look()) kr_watcher_ask();
    return true;
}

/* Wakes up any worker, or starts one. The caller holds the lock. */
KR_UNUSED static bool kr_tasks_add_worker(void) {
    if (kr_tasks.idle != NULL || kr_tasks.pollers == kr_tasks.poll_calls) return kr_tasks_wake_worker();
    kr_tasks_call_poller();
    if (kr_watcher_has_to_look()) kr_watcher_ask();
    return true;
}

KR_UNUSED static bool kr_tasks_need_worker(void) {
    return atomic_load(&kr_tasks.searching) == 0 &&
           atomic_load(&kr_tasks.awake) < atomic_load(&kr_tasks.allowed);
}

/* Call this after there is something new in a queue. */
KR_UNUSED static void kr_tasks_look(void) {
    if (!kr_tasks_need_worker() && !kr_watcher_has_to_look()) return;
    kr_sys_lock(&kr_tasks.lock);
    if (kr_tasks_need_worker()) kr_tasks_add_worker();
    else if (kr_watcher_has_to_look()) kr_watcher_ask();
    kr_sys_unlock(&kr_tasks.lock);
}

/* Puts it into the queue of the worker that runs this code, if there is room. */
KR_UNUSED static bool kr_task_ready_here(KrWorker* w, KrTask* t, KrKind kind) {
    t->goes_first = atomic_load_explicit(&kr_tasks.shared[kind].len, memory_order_relaxed) == 0;
    return kr_queue_push(&w->ready[kind], t);
}

/* `w` is the worker that runs this code, or NULL. */
KR_UNUSED static void kr_task_ready_on(KrWorker* w, KrTask* t, KrKind kind) {
    if (kind == KR_IN_TURN || kind == KR_YIELDED) atomic_store_explicit(&t->hurried, 0, memory_order_relaxed);
    if (atomic_load_explicit(&t->hurries, memory_order_relaxed)) {
        atomic_store_explicit(&t->hurries, false, memory_order_relaxed);
        atomic_fetch_add_explicit(&t->hurried, 1u, memory_order_relaxed);
        kind = KR_GIVEN;
    }
    if (w == NULL || kind == KR_GIVEN || !kr_task_ready_here(w, t, kind)) {
        kr_sys_lock(&kr_tasks.lock);
        kr_list_push_task(&kr_tasks.shared[kind], t);
        kr_sys_unlock(&kr_tasks.lock);
    }
    kr_tasks_look();
}

/* It can run in its turn, but it may have to wait until `kr_ready_end`. */
KR_UNUSED static void kr_ready_add(KrReady* r, KrTask* t) {
    KrWorker* w = kr_worker_here();
    atomic_store_explicit(&t->hurried, 0, memory_order_relaxed);
    if (w != NULL && kr_task_ready_here(w, t, KR_IN_TURN)) kr_tasks_look();
    else kr_list_push_task(&r->list, t);
}

KR_UNUSED static void kr_ready_end(KrReady* r) {
    if (r->list.first == NULL) return;
    KrTaskList* to = &kr_tasks.shared[KR_IN_TURN];
    kr_sys_lock(&kr_tasks.lock);
    if (to->first == NULL) to->first = r->list.first;
    else to->last->next = r->list.first;
    to->last = r->list.last;
    atomic_fetch_add(&to->len, atomic_load(&r->list.len));
    kr_sys_unlock(&kr_tasks.lock);
    kr_tasks_look();
}

/* ---- Waiting ----
 *
 * This is what everything that waits is made of.
 *
 * 1. The waiter calls `kr_wait_start`, and puts its KrWait where others can find it, such
 *    as in the list of a channel.
 * 2. It calls `kr_wait`.
 * 3. Whoever wants to wake it up calls `kr_wait_win`. Only the first one gets true. It
 *    can then still prepare something, and calls `kr_wait_wake`. After that the KrWait
 *    may be gone.
 * 4. `kr_wait` returns what the winner gave to `kr_wait_win`.
 * 5. The waiter takes its KrWait out of every list before it goes on. Those who look at
 *    these lists hold a lock while they use it, so it cannot go away too early. */

#define KR_WAIT_TIMED_OUT (-1)

typedef struct KrWait {
    atomic_int won; /* 0 while nobody has won */
    KrTask* task;   /* or NULL on a thread that is not a worker. That uses the next three. */
    pthread_mutex_t lock;
    pthread_cond_t wake;
    bool woken;
    int64_t limit;
    size_t slot;         /* in the list of limits, or 0 */
    struct KrWait* next; /* for whoever ends several waits at once */
} KrWait;

KR_UNUSED static void kr_wait_start(KrWait* w) {
    atomic_init(&w->won, 0);
    w->task = kr_task_here();
    w->woken = false;
    w->slot = 0;
    if (w->task == NULL) {
        kr_mutex_start(&w->lock);
        kr_cond_start(&w->wake);
    }
}

/* `what` cannot be 0. */
KR_UNUSED static bool kr_wait_win(KrWait* w, int what) {
    int nobody = 0;
    return atomic_compare_exchange_strong(&w->won, &nobody, what);
}

/* Only for the one who has won, and only once. The task goes into the queue `kind`. With `ready`, the caller wakes up
 * several, all in turn, and then calls `kr_ready_end`. */
KR_UNUSED static void kr_wait_wake_as(KrWait* w, KrKind kind, KrReady* ready) {
    KrTask* t = w->task;
    if (t == NULL) {
        kr_sys_lock(&w->lock);
        w->woken = true;
        pthread_cond_signal(&w->wake);
        kr_sys_unlock(&w->lock);
        return;
    }
    kr_order_give(t);
    if (kind == KR_FIRST && t->low == NULL) kind = KR_IN_TURN;
    /* If it has not really stopped yet, its worker sees this and keeps it going. */
    if (atomic_exchange(&t->state, KR_TASK_WOKEN + (int)kind) == KR_TASK_WAITS) {
        atomic_store(&t->state, KR_TASK_RUNS);
        if (ready != NULL) kr_ready_add(ready, t);
        else kr_task_ready_on(kr_worker_here(), t, kind);
    }
}

/* `ready` can be NULL. Then it is the only one, and goes first. */
KR_UNUSED static void kr_wait_wake_with(KrWait* w, KrReady* ready) {
    kr_wait_wake_as(w, ready == NULL ? KR_FIRST : KR_IN_TURN, ready);
}

KR_UNUSED static void kr_wait_wake(KrWait* w) { kr_wait_wake_with(w, NULL); }

/* For a wait that has started, but where `kr_wait` is not needed after all. */
KR_UNUSED static void kr_wait_end(KrWait* w) {
    if (w->task != NULL) return;
    pthread_cond_destroy(&w->wake);
    pthread_mutex_destroy(&w->lock);
}

/* ---- Waiting in `spawn` ---- */

typedef struct KrSpawnWait {
    KrWait wait;
    struct KrSpawnWait* next;
#if defined(KR_CALLED_BY_C)
    bool in_c; /* a task waits here, in a function that C has called. Then `wait` has no task */
#endif
} KrSpawnWait;

KR_UNUSED static inline bool kr_spawn_in_c(const KrSpawnWait* w) {
#if defined(KR_CALLED_BY_C)
    return w->in_c;
#else
    (void)w;
    return false;
#endif
}

/* A test stops here, to change the limit in exactly this moment. */
#ifndef KR_PLACE_PAUSE
#define KR_PLACE_PAUSE(where) ((void)0)
#endif

/* Takes a place for one more task, if one is free. Returns how many tasks live then, or 0. */
KR_UNUSED static size_t kr_place_take(void) {
    size_t live = atomic_load(&kr_tasks.live);
    do {
        if (live >= atomic_load(&kr_tasks.most)) return 0;
        KR_PLACE_PAUSE(1);
    } while (!atomic_compare_exchange_weak(&kr_tasks.live, &live, live + 1u));
    return live + 1u;
}

/* The same without the lock. Whoever waits already comes first. */
KR_UNUSED static bool kr_place_try(void) {
    if (atomic_load(&kr_tasks.full)) return false;
    size_t live = kr_place_take();
    if (live == 0) return false;
    /* `kr_tasks_limit` may have made the limit lower in between. It sets the limit, and then
     * `kr_tasks_allow` looks at `live`. This does it the other way round, so at least one of the two
     * sees that there are more tasks than the limit. Each of them may need a thread. */
    if (KR_UNLIKELY(live > atomic_load(&kr_tasks.most))) {
        kr_sys_lock(&kr_tasks.lock);
        kr_tasks_allow();
        kr_sys_unlock(&kr_tasks.lock);
        if (kr_tasks_ready() > 0) kr_tasks_look();
    }
    return true;
}

/* For when `kr_place_try` has found none. The caller holds the lock. Returns true if it has a place
 * after all. Otherwise `w` waits until `kr_spawn_admit` gives it one. */
KR_UNUSED static bool kr_place_wait(KrSpawnWait* w) {
#if defined(KR_CALLED_BY_C)
    w->in_c = w->wait.task == NULL && kr_task_below() != NULL;
#endif
    KrTasks* p = &kr_tasks;
    w->next = NULL;
    if (p->spawn_first != NULL) {
        p->spawn_last->next = w;
    } else {
        /* First say that somebody waits, and then look again. Whoever gives a place back does that
         * first, and then looks whether somebody waits. So at least one of the two sees the other. */
        atomic_store(&p->full, true);
        if (kr_place_take() > 0) {
            atomic_store(&p->full, false);
            return true;
        }
        p->spawn_first = w;
    }
    p->spawn_last = w;
    return false;
}

/* Whether a task that has a place itself waits there, and no thread, or a task that has not started. */
KR_UNUSED static inline bool kr_spawn_has_place(const KrSpawnWait* w) {
    return kr_spawn_in_c(w) || (w->wait.task != NULL && w->wait.task->low != NULL);
}

/* Gives the free places to those who have waited the longest. The caller holds the lock,
 * and wakes them up after that. */
KR_UNUSED static KrSpawnWait* kr_spawn_admit(void) {
    KrTasks* p = &kr_tasks;
    KrSpawnWait* first = p->spawn_first;
    KrSpawnWait* last = NULL;
    while (p->spawn_first != NULL && kr_place_take() > 0) {
        last = p->spawn_first;
        p->spawn_first = last->next;
        if (kr_spawn_has_place(last)) p->waiting--;
        kr_wait_win(&last->wait, 1);
    }
    if (p->spawn_first == NULL) atomic_store(&p->full, false);
    if (last == NULL) return NULL;
    last->next = NULL;
    return first;
}

KR_UNUSED static void kr_spawn_wake(KrSpawnWait* w) {
    while (w != NULL) {
        KrSpawnWait* next = w->next; /* it is gone after this */
        kr_wait_wake(&w->wait);
        w = next;
    }
}

/* How many tasks wait for the end of another one. That can be too many while others run, but never so many that it
 * looks as if nobody could go on, if the caller has read `live` before this. The order matters: first `live`, then
 * all waits, then all ends. If a wait is seen, but not its end, the task that has ended still has its place in that
 * `live`, because it counts the end before it gives the place back. And it does not wait itself, or the same goes for
 * the one that it waited for. So there is always one in `live` that is not in the sum. */
KR_UNUSED static size_t kr_tasks_in_join(void) {
    size_t slots = atomic_load(&kr_tasks.slots);
    size_t waits = 0;
    size_t ends = 0;
    for (size_t i = 0; i < slots; i++) waits += atomic_load(&kr_workers[i].join_waits);
    for (size_t i = 0; i < slots; i++) ends += atomic_load(&kr_workers[i].join_ends);
    return waits > ends ? waits - ends : 0;
}

/* What `kr_wait` gives in `spawn` if no place can ever become free. */
#define KR_SPAWN_NEVER 2

/* The caller holds the lock. If each task that has a place waits for one, or for the end of another task, none of them
 * can go on. Then the one that has waited the longest for a place gets none. The caller wakes it up after that. If a
 * place is free here, a task has just ended, and gives it to somebody as soon as it has the lock. */
KR_UNUSED static KrSpawnWait* kr_spawn_check(void) {
    KrTasks* p = &kr_tasks;
    if (KR_LIKELY(p->waiting == 0)) return NULL;
    size_t live = atomic_load(&p->live); /* before the counters, see `kr_tasks_in_join` */
    if (live < atomic_load(&p->most)) return NULL;
    if (p->waiting < live && p->waiting + kr_tasks_in_join() < live) return NULL;
    KrSpawnWait* before = NULL;
    KrSpawnWait* w = p->spawn_first;
    while (!kr_spawn_has_place(w)) {
        before = w;
        w = w->next;
    }
    if (before == NULL) p->spawn_first = w->next;
    else before->next = w->next;
    if (p->spawn_last == w) p->spawn_last = before;
    if (p->spawn_first == NULL) atomic_store(&p->full, false);
    p->waiting--;
    w->next = NULL;
    kr_wait_win(&w->wait, KR_SPAWN_NEVER);
    return w;
}

/* Counts one more in a counter that only this worker changes. That is so frequent that it must not cost anything. */
KR_UNUSED static inline void kr_join_count(atomic_size_t* counter) {
    atomic_store_explicit(counter, atomic_load_explicit(counter, memory_order_relaxed) + 1u, memory_order_release);
}

/* This task ends, and another one has waited for that. Its place is still taken. */
KR_UNUSED static void kr_task_was_joined(void) { kr_join_count(&kr_worker_here()->join_ends); }

/* Counts one more in `serving` or in `left`. */
KR_UNUSED static void kr_tasks_began(bool serves) {
    atomic_fetch_add(serves ? &kr_tasks.serving : &kr_tasks.left, 1u);
}

/* One of these has ended. */
KR_UNUSED static void kr_tasks_ended(bool serves) {
    if (atomic_fetch_sub(serves ? &kr_tasks.serving : &kr_tasks.left, 1u) != 1u) return;
    /* Whoever waits for this looks at the counter with the lock. So with it, nobody misses the signal. */
    kr_sys_lock(&kr_tasks.lock);
    pthread_cond_broadcast(&kr_tasks.ended);
    kr_sys_unlock(&kr_tasks.lock);
}

/* ---- Running a task ---- */

/* A task has just started or gone on, on the thread of this worker. */
KR_HANDOVER static void kr_task_on(KrWorker* w, KrTask* t) {
#if defined(KR_TASKS_ASAN)
    __sanitizer_finish_switch_fiber(t->fake, &w->asan_low, &w->asan_size);
#endif
#if defined(KR_TASKS_TSAN)
    /* The thread made its own data, such as `errno`, before any task ran there. */
    kr_order_take(&w->fiber);
#endif
    (void)w;
    (void)t;
}

#if defined(KR_TASKS_ASAN)
/* With AddressSanitizer, a variable whose address is used isn't on the stack, but in a frame of a "fake stack". The leak
 * checker only looks at the fake stack of what a thread runs right now. So at the end of the program, it reported
 * everything that only such a variable of a waiting task owns. That is why a task shows it these frames while it waits.
 *
 * The address of each frame in use is on the real stack. There are 11 sizes of frames, from 64 bytes on, and those of one
 * size lie next to each other. So one range for each size is enough, however deep the calls go. */
#define KR_FAKE_SIZES 11u

typedef struct KrFakes {
    char* low[KR_FAKE_SIZES];
    char* high[KR_FAKE_SIZES];
} KrFakes;

/* `from` is where the used part of the stack begins. */
__attribute__((no_sanitize("address"), noinline)) static void kr_fakes_show(KrFakes* shown, KrTask* t, void** from) {
    memset(shown, 0, sizeof *shown);
    void* fake = __asan_get_current_fake_stack();
    if (fake == NULL) return;
    for (void** at = from; at < (void**)(void*)(t->low + KR_TASK_STACK); at++) {
        void *low = NULL, *high = NULL;
        if (__asan_addr_is_in_fake_stack(fake, *at, &low, &high) == NULL) continue;
        uint32_t i = 0;
        while (i < KR_FAKE_SIZES - 1 && ((size_t)64 << i) < (size_t)((char*)high - (char*)low)) i++;
        if (shown->low[i] == NULL || (char*)low < shown->low[i]) shown->low[i] = (char*)low;
        if ((char*)high > shown->high[i]) shown->high[i] = (char*)high;
    }
    for (uint32_t i = 0; i < KR_FAKE_SIZES; i++) {
        if (shown->low[i] != NULL) __lsan_register_root_region(shown->low[i], (size_t)(shown->high[i] - shown->low[i]));
    }
}

__attribute__((no_sanitize("address"), noinline)) static void kr_fakes_hide(KrFakes* shown) {
    for (uint32_t i = 0; i < KR_FAKE_SIZES; i++) {
        if (shown->low[i] != NULL) __lsan_unregister_root_region(shown->low[i], (size_t)(shown->high[i] - shown->low[i]));
    }
}

/* Some addresses are only in registers. The first line writes those into the frame of the function that uses this, which
 * lies around its frame address. */
#define KR_FAKES_SHOW(shown, t) \
    __builtin_unwind_init();    \
    kr_fakes_show(shown, t, (void**)__builtin_frame_address(0) - 32)
#endif

/* Gives the thread back to the worker. Returns when the task goes on, maybe on another
 * thread. */
KR_HANDOVER static void kr_task_stop(KrTask* t, KrTaskStop why) {
    KrWorker* w = *kr_worker_place();
    w->stop = why;
#if defined(KR_TASKS_ASAN)
    KrFakes fakes;
    if (why != KR_STOP_ENDED) {
        KR_FAKES_SHOW(&fakes, t);
    }
    __sanitizer_start_switch_fiber(why == KR_STOP_ENDED ? NULL : &t->fake, w->asan_low, w->asan_size);
#endif
#if defined(KR_TASKS_TSAN)
    __tsan_switch_to_fiber(w->fiber, KR_TSAN_NO_ORDER);
#endif
    kr_switch(&t->sp, w->sp);
    kr_task_on(*kr_worker_place(), t);
#if defined(KR_TASKS_ASAN)
    kr_fakes_hide(&fakes);
#endif
}

typedef struct KrBelow {
    void (*run)(void* args);
    void* args;
    KrWorker* worker;
    KrTask* task;
} KrBelow;

KR_HANDOVER static void kr_task_run_below(void* below) {
    KrBelow* b = (KrBelow*)below;
#if defined(KR_TASKS_ASAN)
    __sanitizer_finish_switch_fiber(NULL, NULL, NULL);
#endif
    b->run(b->args);
#if defined(KR_TASKS_ASAN)
    __sanitizer_start_switch_fiber(NULL, b->task->low, KR_TASK_STACK);
#endif
}

/* Calls `run(args)` on the stack of the worker, which nobody uses while this task runs. That is for work that needs a lot
 * of stack for a moment, such as the start of a TLS connection. A task keeps what it has used of its own stack, also while
 * it waits, and with 1,000 connections that would be many MB. Giving it back to the system takes more time than this, also
 * because the task needs new pages later.
 *
 * `run` can't wait and can't call Kraken code, because then another task could get this thread. */
KR_HANDOVER static void kr_task_call_below(void (*run)(void* args), void* args) {
    KrTask* t = kr_task_here();
    if (t == NULL) {
        run(args);
        return;
    }
    KrWorker* w = *kr_worker_place();
    KrBelow b = {run, args, w, t};
    kr_stack_guard_below(w->low, w->high);
#if defined(KR_TASKS_ASAN)
    KrFakes fakes;
    KR_FAKES_SHOW(&fakes, t);
    void* fake = NULL;
    __sanitizer_start_switch_fiber(&fake, w->asan_low, w->asan_size);
#endif
#if defined(KR_TASKS_TSAN)
    /* With the 0, what one of them did before has happened for the other. */
    __tsan_switch_to_fiber(w->fiber, 0);
#endif
    kr_call_on(&b, kr_task_run_below, (void*)((uintptr_t)w->sp & ~(uintptr_t)15));
#if defined(KR_TASKS_ASAN)
    __sanitizer_finish_switch_fiber(fake, NULL, NULL);
    kr_fakes_hide(&fakes);
#endif
#if defined(KR_TASKS_TSAN)
    __tsan_switch_to_fiber(t->fiber, 0);
#endif
    kr_stack_guard_back();
}

/* A crash only gets as far as this. */
KR_UNUSED static void kr_task_run(void (*run)(void* args), void* args) {
#if defined(KR_CLEANS_UP)
    kr_crash_catch(run, args);
#else
    run(args);
#endif
}

/* Where every task starts. */
KR_HANDOVER static KrTask* kr_task_arrive(void) {
    KrWorker* w = *kr_worker_place();
    KrTask* t = w->now;
    kr_task_on(w, t);
    return t;
}

KR_UNUSED static void kr_task_main(void) {
    KrTask* t = kr_task_arrive();
    kr_order_take(t);
    kr_task_run(t->run, t->args);
    if (t->size > KR_TASK_ARGS_MOST) kr_free(t->args, t->size);
    kr_order_give(t);
    kr_task_stop(t, KR_STOP_ENDED);
    kr_fatal("a task went on after its end");
}

/* Runs the task until it stops, and returns why it did. */
KR_HANDOVER static KrTaskStop kr_worker_switch(KrWorker* w, KrTask* t) {
    w->now = t;
    kr_stack_guard_use((uintptr_t)t->low, (uintptr_t)t->low + KR_TASK_STACK);
#if defined(KR_TASKS_ASAN)
    void* fake = NULL;
    __sanitizer_start_switch_fiber(&fake, t->low, KR_TASK_STACK);
#endif
#if defined(KR_TASKS_TSAN)
    __tsan_switch_to_fiber(t->fiber, KR_TSAN_NO_ORDER);
#endif
    kr_switch(&w->sp, t->sp);
#if defined(KR_TASKS_ASAN)
    __sanitizer_finish_switch_fiber(fake, NULL, NULL);
#endif
    kr_stack_guard_use(w->low, w->high);
    w->now = NULL;
    return w->stop;
}

/* The task has ended. Nothing uses its stack any more. */
KR_UNUSED static void kr_task_clean_up(KrWorker* w, KrTask* t) {
    kr_order_take(t);
    const bool serves = t->serves;
#if defined(KR_TASKS_TSAN)
    __tsan_destroy_fiber(t->fiber);
#endif
    kr_stack_end(w, t->low);
    /* Only these two need the lock: after `kr_tasks_limit` there were too many, or somebody waits.
     * For both, the order counts: first `live`, then the others. See `kr_place_try` and
     * `kr_place_wait`. */
    KrTasks* p = &kr_tasks;
    size_t live = atomic_fetch_sub(&p->live, 1u);
    KR_PLACE_PAUSE(2);
    bool too_many = live > atomic_load(&p->most);
    if (too_many || atomic_load(&p->full)) {
        kr_sys_lock(&p->lock);
        if (too_many) kr_tasks_allow();
        KrSpawnWait* next = kr_spawn_admit();
        kr_sys_unlock(&p->lock);
        kr_spawn_wake(next);
    }
    kr_tasks_ended(serves);
}

/* The task that was stuck has stopped, so one worker less is needed. */
KR_UNUSED KR_NOINLINE static void kr_worker_not_stuck(KrWorker* w) {
    kr_sys_lock(&kr_tasks.lock);
    if (atomic_exchange(&w->stuck, false)) {
        kr_tasks.stuck--;
        kr_tasks_allow();
    }
    kr_sys_unlock(&kr_tasks.lock);
}

/* If new tasks begin and none ends, there are more and more that wait, each with its stack. If they all want
 * the same lock, they also take time from the one that has it. So all workers together begin only one in
 * KR_BEGIN_NS more than have ended, which is about the time that making its stack takes. Some may begin at
 * once, so nobody waits while there is little to do. */
#ifndef KR_BEGIN_NS
#define KR_BEGIN_NS 10000
#endif
#define KR_BEGIN_AT_ONCE 8
#define KR_NEW_FOLLOW_US 500
#define KR_NEW_LARGE_US 50
#define KR_NAP_NS 50000

/* The time in ticks, for how long something took. On ARM, reading it costs nearly nothing: the system has one
 * counter, which grows evenly and is the same for all processors, and a register says how fast it grows. x86-64
 * has one for each processor, and Linux only uses it while its own checks find that they agree. A program can't
 * know that, so there and everywhere else this is the clock. */
KR_UNUSED static int64_t kr_ticks(void) {
#if defined(__aarch64__)
    int64_t n;
    __asm__ volatile("mrs %0, cntvct_el0" : "=r"(n));
    return n;
#else
    return kr_time_timer_ns();
#endif
}

/* Something that grows with the time, for a guess of how long something took. On x86-64 it can be different on each
 * processor, and it grows by 1 to 5 in a nanosecond. */
KR_UNUSED static uint64_t kr_quick_ticks(void) {
#if defined(__x86_64__)
    return __builtin_ia32_rdtsc();
#else
    return (uint64_t)kr_ticks();
#endif
}

KR_UNUSED static int64_t kr_ticks_in_us(int64_t us) {
#if defined(__aarch64__)
    int64_t in_second;
    __asm__ volatile("mrs %0, cntfrq_el0" : "=r"(in_second));
    return in_second * us / 1000000;
#else
    return us * 1000;
#endif
}

/* About a quarter of KR_TASKS_POLL_NS. */
KR_UNUSED static uint64_t kr_quick_ticks_to_wait(void) {
#if defined(__x86_64__)
    return KR_TASKS_POLL_NS / 2; /* 0.02 to 0.1 ms */
#else
    return (uint64_t)kr_ticks_in_us(KR_TASKS_POLL_NS / 4000);
#endif
}

/* A new task has ended without stopping before. Whether the next new one can follow, although others may be in
 * turn: only if this one was small, and if they have not done so for long. */
KR_UNUSED static bool kr_worker_ends_at_once(KrWorker* w) {
    int64_t now = kr_ticks();
    w->new_follows = now - w->new_from < w->new_large && now - w->new_since < w->new_long;
    w->new_from = now;
    if (!w->new_follows) w->new_had_time = true;
    return w->new_follows;
}

/* A worker calls this after each turn. Others can have got news in the meantime, and if this worker always has
 * something to do itself, they would wait for long. So now and then it looks at the connections, KR_TASKS_POLL_NS
 * after the last look of anybody, and takes one of the shared tasks next. It does so before the task that has just
 * stopped goes back into its queue, so whoever has got news goes first. */
KR_INLINE void kr_worker_sees_others(KrWorker* w) {
    uint64_t now = kr_quick_ticks();
    if (now - w->others_seen < w->others_wait) return;
    w->others_seen = now;
    w->shared_next = true;
    if (!kr_poll_is_open() || !kr_poll_is_late()) return;
    atomic_fetch_add(&kr_tasks.polls, 1u);
    kr_poll_look();
}

KR_UNUSED static void kr_worker_do(KrWorker* w, KrTask* t) {
    kr_order_take(t);
    if (t->low == NULL) {
        t = t->is_note ? kr_note_start(t) : kr_task_start(w, t);
        if (t == NULL) { /* it waits again, or needed no task */
            kr_worker_sees_others(w);
            return;
        }
    }
    atomic_fetch_add(&w->runs, 1u);
    KrTaskStop why = kr_worker_switch(w, t);
    atomic_fetch_add(&w->runs, 1u);
    if (atomic_load(&w->stuck)) kr_worker_not_stuck(w);
    kr_worker_sees_others(w);
    if (why == KR_STOP_ENDED) {
        w->new_may = true;
        w->sooner = 0;
        if (w->more > -KR_BEGIN_AT_ONCE) w->more--;
        /* It needs its stack no longer, so another new one can go before those in turn. */
        if (w->took_new || atomic_load_explicit(&w->runs_oldest, memory_order_relaxed)) {
            const bool follows = kr_worker_ends_at_once(w);
            if (w->took_new) w->new_next = follows;
        }
        kr_task_clean_up(w, t);
    } else if (why == KR_STOP_YIELDS) {
        /* It lets somebody else go first, also if only new ones are there. */
        if (kr_queue_is_empty(&w->ready[KR_IN_TURN]) && kr_queue_is_empty(&w->ready[KR_YIELDED])) {
            w->went_first = false;
            w->new_next = true;
        }
        kr_task_ready_on(w, t, KR_YIELDED);
    } else if (why == KR_STOP_YIELDS_WITH_LOCK) {
        /* Others may wait for its lock. So it goes on before new tasks begin, which could want the lock too.
         * But every eighth time, one of the others is next, because it may wait for that one. And now and then,
         * that can be a new one, also if none has ended. */
        if (++w->holder_yields % 8u != 0) w->went_first = false;
        if (w->holder_yields % 64u == 0) w->new_may = true;
        kr_task_ready_on(w, t, KR_FIRST);
    } else {
        /* From this moment on, somebody else can run it, so do not touch it again. Unless
         * it was already woken up while it was stopping. */
        int runs = KR_TASK_RUNS;
        if (!atomic_compare_exchange_strong(&t->state, &runs, KR_TASK_WAITS)) {
            atomic_store(&t->state, KR_TASK_RUNS);
            kr_task_ready_on(w, t, (KrKind)(runs - KR_TASK_WOKEN));
        }
    }
}

/* ---- The life of a worker ---- */

KR_UNUSED static void kr_worker_stop_searching(KrWorker* w) {
    if (!w->searching) return;
    w->searching = false;
    /* Those who made a task ready in the meantime relied on this worker. */
    if (atomic_fetch_sub(&kr_tasks.searching, 1u) == 1u && kr_tasks_ready() > 0) kr_tasks_look();
}

/* Sleeps until there is something to do. Returns false if the thread should end. */
KR_UNUSED static bool kr_worker_sleep(KrWorker* w) {
    KrTasks* p = &kr_tasks;
    kr_sys_lock(&p->lock);
    /* If no task can go on, each worker comes here. The last one sees what all others have counted. */
    KrSpawnWait* never = kr_spawn_check();
    if (KR_UNLIKELY(never != NULL)) {
        kr_sys_unlock(&p->lock);
        kr_spawn_wake(never);
        return true;
    }
    /* If too many are awake, it can have tasks left. Those that were ready before the shared ones go to the front of
     * the list, all others to its end. With long turns, a worker may have to sleep after each one. If all went to the
     * front, those at the end would never have a turn. If all went to the end, some could go round forever, because
     * whoever wakes up takes several and does one. This way, if there is one worker, nobody waits for more than one
     * turn of each other task. With several it can be a few times as many, because they may give back in any order. */
    for (int kind = 0; kind < KR_QUEUES; kind++) {
        KrTaskList mine = {NULL, NULL, 0};
        KrTaskList* to = &p->shared[KR_KIND_IN_LISTS(kind)];
        for (KrTask* t; (t = kr_queue_pop(&w->ready[kind])) != NULL;) {
            kr_order_take(t);
            bool goes_first = kind == KR_TAKEN || t->goes_first || to->first == NULL;
            kr_list_push_task(goes_first ? &mine : to, t);
        }
        if (mine.first == NULL) continue;
        mine.last->next = to->first;
        if (to->first == NULL) to->last = mine.last;
        to->first = mine.first;
        atomic_fetch_add(&to->len, atomic_load(&mine.len));
    }
    atomic_fetch_sub(&p->awake, 1u);
    if (w->searching) atomic_fetch_sub(&p->searching, 1u);
    w->searching = false;
    bool stay = p->threads <= p->most_threads;
    if (stay && kr_tasks_need_worker() && kr_tasks_ready() > 0) {
        w->searching = true;
        atomic_fetch_add(&p->searching, 1u);
        atomic_fetch_add(&p->awake, 1u);
        if (kr_watcher_has_to_look()) kr_watcher_ask();
        kr_sys_unlock(&p->lock);
        return true;
    }
    if (kr_watcher_has_to_look()) kr_watcher_ask();
    /* If the others keep all processors busy, it could not run what it hears. */
    bool can_run = atomic_load(&p->allowed) > KR_POLL_FEW || atomic_load(&p->awake) < atomic_load(&p->allowed);
    if (stay && can_run && kr_poll_is_open() && p->pollers < (atomic_load(&p->poll_calm) ? 2u : 1u)) {
        kr_worker_poll(w);
        return true;
    }
    if (stay) {
        w->woken = false;
        w->next_idle = p->idle;
        p->idle = w;
        int64_t limit = kr_time_limit(p->idle_ms);
        int64_t first = kr_time_limit(p->idle_ms < KR_STACK_SPARE_MS ? p->idle_ms : KR_STACK_SPARE_MS);
        while (!w->woken && p->threads <= p->most_threads) {
            if (kr_cond_wait(&w->wake, &p->lock, kr_stack_has_spare(w) ? first : limit)) continue;
            if (!kr_stack_has_spare(w)) break;
            kr_sys_unlock(&p->lock);
            kr_stack_rest(w);
            kr_sys_lock(&p->lock);
        }
        stay = w->woken;
        if (!stay) {
            KrWorker** at = &p->idle;
            while (*at != w) at = &(*at)->next_idle;
            *at = w->next_idle;
        }
    }
    KrTask* spares = NULL;
    if (!stay) {
        p->threads--;
        spares = kr_stack_spares(w); /* a new worker can have this place as soon as the lock is free */
        w->used = false;
        /* With fewer threads there may be room to wake up another one. */
        if (kr_tasks_need_worker() && kr_tasks_ready() > 0) kr_tasks_add_worker();
    }
    kr_sys_unlock(&p->lock);
    kr_stack_drop_all(spares);
    return stay;
}

/* Whether nobody has looked at the connections for a while. */
KR_UNUSED static bool kr_poll_is_late(void) {
    return kr_poll_is_open() && kr_time_timer_ns() - atomic_load(&kr_tasks.polled) > KR_TASKS_POLL_NS;
}

KR_UNUSED static bool kr_worker_has_new(KrWorker* w) {
    return !kr_queue_is_empty(&w->ready[KR_NEW]) || !kr_queue_is_empty(&w->ready[KR_TAKEN]) ||
           !kr_queue_is_empty(&w->ready[KR_AWAITED]) ||
           atomic_load(&kr_tasks.shared[KR_NEW].len) > 0;
}

/* This worker does one of that kind now. */
KR_UNUSED static void kr_worker_takes(KrWorker* w, KrKind kind) {
    atomic_store_explicit(&w->runs_oldest, w->takes_oldest, memory_order_relaxed);
    if (w->takes_oldest) atomic_store_explicit(&w->oldest_joins, false, memory_order_relaxed);
    w->takes_oldest = false;
    w->took_new = kind == KR_NEW && !w->went_first;
    w->went_first = kind == KR_FIRST;
    if (kind == KR_FIRST) return;
    w->new_next = kind != KR_NEW;
    if (kind == KR_NEW) {
        w->more++;
        if (!w->new_follows) w->new_since = w->new_from = kr_ticks();
    }
    w->new_follows = false;
}

/* Takes half of the tasks of another worker, and returns one of them. The own queue of that kind is empty. For a moment
 * they are in no queue. Whoever looks just then sees none, and can go to sleep. So once they are here, somebody has
 * to look again, or they could wait behind the first one although a processor is free. A worker that searches does so
 * in `kr_worker_stop_searching`. */
KR_UNUSED static KrTask* kr_worker_steal(KrWorker* w, KrWorker* from, KrKind kind) {
    KrTask* t = kr_queue_steal(&w->ready[kind], &from->ready[kind]);
    if (!w->searching && !kr_queue_is_empty(&w->ready[kind])) kr_tasks_look();
    return t;
}

/* Another worker with some in KR_TAKEN, or NULL. Most of them can sleep, if many were needed before. So this passes
 * over a few that have none, and goes on after them the next time. */
KR_UNUSED static KrWorker* kr_worker_with_taken(KrWorker* w) {
    size_t slots = atomic_load(&kr_tasks.slots);
    for (size_t i = 0; i < 8 && i < slots; i++) {
        KrWorker* from = &kr_workers[((size_t)(w - kr_workers) + ++w->look_at) % slots];
        if (from != w && !kr_queue_is_empty(&from->ready[KR_TAKEN])) return from;
    }
    return NULL;
}

KR_UNUSED static KrTask* kr_worker_next_taken(KrWorker* w) {
    KrTask* t = kr_queue_pop(&w->ready[KR_TAKEN]);
    if (t != NULL) return t;
    /* Another worker can have a large task now, and those that it has taken wait behind it. They are older than
     * the ones in the shared list. */
    KrWorker* from = w->has_taken;
    w->has_taken = NULL;
    if (from == NULL && ++w->refills % 4u == 0) from = kr_worker_with_taken(w);
    return from == NULL ? NULL : kr_worker_steal(w, from, KR_TAKEN);
}

/* The oldest of the new ones here. But those that somebody waits for go first, in their order. Otherwise, if each
 * task starts others and waits for them, nearly all of them would begin before the first one ends, each with its
 * stack. After KR_NEWER_LEAST that went first, the oldest one has its turn all the same, or it could wait forever. If
 * it ends at once, the next oldest one follows, see KR_NEW_FOLLOW_US. But if it also did nothing but start others and
 * wait for them, the next one has its turn only after KR_NEWER_MOST, or after KR_OLDEST_US. */
#define KR_NEWER_LEAST 3u
#define KR_NEWER_MOST 31u
#define KR_OLDEST_US 1000

KR_UNUSED static KrTask* kr_worker_oldest_new(KrWorker* w) {
    KrTask* t = kr_queue_pop(&w->ready[KR_NEW]);
    if (t == NULL) return NULL;
    w->newer = 0;
    w->oldest_at = w->new_since;
    w->takes_oldest = true;
    return t;
}

KR_UNUSED static KrTask* kr_worker_next_new(KrWorker* w) {
    KrQueue* awaited = &w->ready[KR_AWAITED];
    if (kr_queue_is_empty(awaited)) return kr_worker_oldest_new(w);
    const bool joins = atomic_load_explicit(&w->oldest_joins, memory_order_relaxed);
    const bool later = joins && w->new_since - w->oldest_at < w->oldest_waits;
    const bool follows = !joins && w->newer == 0 && w->new_follows;
    const unsigned most = later ? KR_NEWER_MOST : follows ? 0 : KR_NEWER_LEAST;
    KrTask* t = w->newer < most ? NULL : kr_worker_oldest_new(w);
    if (t != NULL) return t;
    w->newer++;
    t = kr_queue_pop(awaited);
    return t != NULL ? t : kr_worker_oldest_new(w);
}

KR_UNUSED static KrTask* kr_worker_next_own(KrWorker* w, KrKind kind) {
    return kind == KR_NEW ? kr_worker_next_new(w) : kr_queue_pop(&w->ready[kind]);
}

KR_UNUSED static KrTask* kr_worker_next_of(KrWorker* w, KrKind kind) {
    /* If a task here starts others all the time, those that a thread has started also need a turn. */
    bool own_last = kind == KR_NEW && ++w->news % 8u == 0;
    KrTask* t = own_last ? NULL : kr_worker_next_own(w, kind);
    if (t == NULL && kind == KR_NEW) t = kr_worker_next_taken(w);
    if (t == NULL) t = kr_shared_pop_tasks(w, kind);
    if (t == NULL && own_last) t = kr_worker_next_own(w, kind);
    if (t != NULL) kr_worker_takes(w, kind);
    return t;
}

/* One of the shared tasks in turn, if it is time for that. Never two in a row, or those that are here could wait
 * forever. */
KR_UNUSED static KrTask* kr_worker_next_shared(KrWorker* w) {
    w->shared_next = false;
    w->shared_last = !w->shared_last;
    if (!w->shared_last) return NULL;
    KrTask* t = kr_shared_pop_tasks(w, KR_IN_TURN);
    if (t == NULL) w->shared_last = false;
    else kr_worker_takes(w, KR_IN_TURN);
    return t;
}

/* The next one in turn. Those that let others go first come after all who have something new to do, also if that
 * has only just arrived. If there is always somebody, they get as many turns as if all were in the same queue, but
 * at most every second one. */
KR_UNUSED static KrTask* kr_worker_next_in_turn(KrWorker* w) {
    unsigned yielded = kr_queue_len(&w->ready[KR_YIELDED]);
    bool only_others = yielded == 0 && atomic_load(&kr_tasks.shared[KR_YIELDED].len) == 0;
    if (only_others || (size_t)w->others * (yielded > 0 ? yielded : 1u) <= kr_queue_len(&w->ready[KR_IN_TURN])) {
        KrTask* t = w->shared_next ? kr_worker_next_shared(w) : NULL;
        if (t == NULL) t = kr_worker_next_of(w, KR_IN_TURN);
        w->others = only_others ? 0 : w->others + 1u;
        if (t != NULL || only_others) return t;
    }
    /* If there are too many for the queue here, the others also get their turns. */
    KrTask* t = ++w->yields % 16u == 0 ? kr_shared_pop_tasks(w, KR_YIELDED) : NULL;
    if (t == NULL) t = kr_worker_next_of(w, KR_YIELDED);
    else kr_worker_takes(w, KR_YIELDED);
    if (t == NULL) return kr_worker_next_of(w, KR_IN_TURN); /* somebody else has taken it */
    w->others = 0;
    return t;
}

/* How long this worker should take for one more. */
KR_UNUSED static int64_t kr_worker_share(void) {
    size_t awake = atomic_load(&kr_tasks.awake);
    return (int64_t)(awake < 20u ? awake : 20u) * KR_BEGIN_NS;
}

/* If most of the new ones end soon, it is never too early, and nobody needs the clock. */
KR_UNUSED static bool kr_worker_can_be_early(KrWorker* w) {
    return w->early || w->more >= KR_BEGIN_AT_ONCE / 2;
}

/* Whether this worker should do something else first, or nothing, before it begins one more. */
KR_UNUSED static bool kr_worker_is_early(KrWorker* w) {
    if (!kr_worker_can_be_early(w)) return false;
    int64_t now = kr_time_timer_ns();
    int64_t share = kr_worker_share();
    int64_t least = now - share * KR_BEGIN_AT_ONCE;
    if (w->begun_until < least) w->begun_until = least;
    /* While others are in KR_FIRST, new ones begin without coming here. That was long ago, so it does not have to
     * make up for all of them now. */
    if (w->more > KR_BEGIN_AT_ONCE) w->more = KR_BEGIN_AT_ONCE;
    w->begun_until += w->more * share;
    w->more = 0;
    w->nap = w->begun_until - now;
    w->early = w->nap >= KR_NAP_NS;
    return w->early;
}

/* A task from another worker. Most of the time there is none, so this looks at each worker only once. */
KR_UNUSED static KrTask* kr_worker_search(KrWorker* w, bool* early) {
    KrWorker* has[KR_QUEUES] = {NULL};
    size_t slots = atomic_load(&kr_tasks.slots);
    size_t at = kr_worker_random(w) % slots;
    for (size_t i = 0; i < slots; i++) {
        KrWorker* from = &kr_workers[at];
        if (++at == slots) at = 0;
        if (from == w) continue;
        for (int kind = 0; kind < KR_QUEUES; kind++) {
            if (has[kind] == NULL && !kr_queue_is_empty(&from->ready[kind])) has[kind] = from;
        }
    }
    for (int kind = 0; kind < KR_QUEUES; kind++) {
        if (has[kind] == NULL) continue;
        if (kind >= KR_NEW && (*early || (*early = kr_worker_is_early(w)))) return NULL;
        KrTask* t = kr_worker_steal(w, has[kind], (KrKind)kind);
        if (t == NULL) continue;
        kr_worker_takes(w, KR_KIND_IN_LISTS(kind));
        return t;
    }
    return NULL;
}

/* This worker has begun new tasks for long enough, and nobody is in turn here. Another worker can have many who
 * are, and only takes one of them now and then because it begins new ones too. So this one takes half of them. */
KR_UNUSED KR_NOINLINE static KrTask* kr_worker_help_in_turn(KrWorker* w) {
    w->new_had_time = false;
    size_t slots = atomic_load(&kr_tasks.slots);
    size_t at = kr_worker_random(w) % slots;
    for (size_t i = 0; i < slots; i++) {
        KrWorker* from = &kr_workers[at];
        if (++at == slots) at = 0;
        if (from == w) continue;
        KrKind kind = kr_queue_is_empty(&from->ready[KR_IN_TURN]) ? KR_YIELDED : KR_IN_TURN;
        if (kr_queue_is_empty(&from->ready[kind])) continue;
        KrTask* t = kr_worker_steal(w, from, kind);
        if (t == NULL) continue;
        kr_worker_takes(w, kind);
        return t;
    }
    return NULL;
}

/* Somebody else can make a task ready meanwhile, and must not rely on this worker. */
KR_UNUSED KR_NOINLINE static void kr_worker_nap(KrWorker* w) {
    kr_worker_stop_searching(w);
    struct timespec t = {0, (long)(w->nap < KR_NAP_NS * 4 ? w->nap : KR_NAP_NS * 4)};
    nanosleep(&t, NULL);
}

/* Whether a new task should begin now, although some can be in KR_FIRST. */
KR_UNUSED static bool kr_worker_begins_new(KrWorker* w) {
    bool here = kr_worker_has_new(w);
    if (here && w->new_may) {
        w->new_may = false;
        return true;
    }
    /* Reading the clock takes about as long as a short turn. So if turns are short, only some of them do. */
    if (w->skipped < w->skips) {
        w->skipped++;
        return false;
    }
    w->skipped = 0;
    int64_t now = kr_time_timer_ns();
    int64_t gap = now - w->looked;
    w->looked = now;
    if (gap > KR_NEW_EVERY_NS / 4) w->skips = 0;
    else if (gap < KR_NEW_EVERY_NS / 16 && w->skips < 16u) w->skips = w->skips * 2u + 1u;
    int64_t wait = KR_NEW_EVERY_NS - w->sooner;
    if (now - w->began < wait) return false;
    /* All other workers can always have somebody in KR_FIRST, like this one, and then nobody searches. But some new
     * ones can wait behind a large task. */
    if (!here && (w->has_taken = kr_worker_with_taken(w)) == NULL) return false;
    w->began = now;
    if (wait > kr_worker_share()) w->sooner += wait / 8;
    return true;
}

/* Now and then a worker calls this before it looks at its own tasks. Otherwise the others could wait
 * forever. */
KR_UNUSED KR_NOINLINE static KrTask* kr_worker_look_around(KrWorker* w) {
    if (w->turns % 16u == 0) return kr_shared_pop_tasks(w, KR_IN_TURN);
    KrTask* t = kr_shared_pop_tasks(w, KR_FIRST);
    if (t == NULL && kr_queue_is_empty(&w->ready[KR_FIRST])) {
        /* Another worker can be busy while such a task waits there. */
        KrWorker* from = &kr_workers[kr_worker_random(w) % atomic_load(&kr_tasks.slots)];
        if (from != w) t = kr_worker_steal(w, from, KR_FIRST);
    }
    return t;
}

/* The next task for this worker, or NULL if the thread should end. */
KR_UNUSED static KrTask* kr_worker_next(KrWorker* w) {
    for (;;) {
        if (atomic_load(&kr_tasks.awake) <= atomic_load(&kr_tasks.allowed)) {
            bool around = ++w->turns % 8u == 0;
            w->took_new = false;
            atomic_store_explicit(&w->runs_oldest, false, memory_order_relaxed);
            KrTask* t = around ? kr_worker_look_around(w) : kr_shared_pop_tasks(w, KR_GIVEN);
            bool new_next = w->new_next;
            bool early = false;
            if (t == NULL && w->went_first) {
                if (!new_next) t = kr_worker_next_in_turn(w);
                if (t == NULL && kr_worker_begins_new(w)) t = kr_worker_next_of(w, KR_NEW);
                if (t == NULL && new_next) t = kr_worker_next_in_turn(w);
            }
            if (t == NULL) t = kr_worker_next_of(w, KR_FIRST);
            if (t == NULL && !new_next) {
                t = kr_worker_next_in_turn(w);
                if (t == NULL && w->new_had_time) t = kr_worker_help_in_turn(w);
            }
            if (t == NULL) {
                early = kr_queue_is_empty(&w->ready[KR_AWAITED]) && kr_worker_can_be_early(w) && kr_worker_has_new(w) &&
                        kr_worker_is_early(w);
                if (!early) t = kr_worker_next_of(w, KR_NEW);
            }
            if (t == NULL && new_next) t = kr_worker_next_in_turn(w);
            if (t == NULL && around) t = kr_shared_pop_tasks(w, KR_GIVEN);
            if (t == NULL) {
                if (!w->searching) atomic_fetch_add(&kr_tasks.searching, 1u);
                w->searching = true;
                /* While little arrives, there is nearly never something. Then a poller hears it. */
                if (kr_poll_is_open() && !atomic_load(&kr_tasks.poll_calm)) {
                    atomic_fetch_add(&kr_tasks.polls, 1u);
                    if (kr_poll_look() > 0) t = kr_queue_pop(&w->ready[KR_IN_TURN]);
                }
                if (t == NULL) t = kr_worker_search(w, &early);
            }
            if (t != NULL) {
                if (w->searching) kr_worker_stop_searching(w);
                return t;
            }
            w->new_follows = false; /* the time until the next one is not its own */
            if (early && kr_tasks_ready() > 0) {
                kr_worker_nap(w);
                continue;
            }
        }
        if (!kr_worker_sleep(w)) return NULL;
    }
}

KR_UNUSED static void* kr_worker_run(void* worker) {
    KrWorker* w = (KrWorker*)worker;
    kr_worker = w;
    kr_stack_guard_start();
    kr_stack_guard_own(&w->low, &w->high);
    w->random = (uint32_t)(w - kr_workers) + 1u;
    w->new_large = kr_ticks_in_us(KR_NEW_LARGE_US);
    w->others_wait = kr_quick_ticks_to_wait();
    w->new_long = kr_ticks_in_us(KR_NEW_FOLLOW_US);
    w->oldest_waits = kr_ticks_in_us(KR_OLDEST_US);
#if defined(KR_TASKS_TSAN)
    w->fiber = __tsan_get_current_fiber();
    kr_order_give(&w->fiber);
#endif
    /* Whoever started this thread holds the lock until everything about it is noted. */
    kr_sys_lock(&kr_tasks.lock);
    static bool ready[KR_THREADS_MOST];
    if (!ready[w - kr_workers]) kr_cond_start(&w->wake);
    ready[w - kr_workers] = true;
    kr_sys_unlock(&kr_tasks.lock);
    for (KrTask* t; (t = kr_worker_next(w)) != NULL;) kr_worker_do(w, t);
    /* Another thread can have this place by now, so `w` is not ours any more. */
    kr_worker = NULL;
    kr_stack_guard_end();
    return NULL;
}

/* ---- Limits of waiting tasks ----
 *
 * A busy server adds and removes one for each time that it waits, and there can be tens of
 * thousands. So they are in several lists, and each one has its own lock. Which list a
 * task uses depends on where it is in memory.
 *
 * Each list is a heap: the limit at `n` is never later than those at `2n` and `2n + 1`. So
 * the first one is the earliest. The limits are in the heap itself. A KrWait is on the
 * stack of its task, and the processor may not have seen that memory for a long time, so
 * putting the heap in order must not touch it.
 *
 * A list that had many limits gives its memory back when it is empty for a second after the last one of
 * them. Not at once: on a server, a list can get empty and full again many times in a second. */

#define KR_LIMITS_BITS 6u
#define KR_LIMITS_LISTS (1u << KR_LIMITS_BITS)
#define KR_LIMITS_MANY 8u
/* With room for this many (2 KB) or less, a list keeps its memory. */
#define KR_LIMITS_KEPT 64u
#define KR_LIMITS_EMPTY_NS 1000000000

typedef struct KrLimit {
    int64_t limit;
    KrWait* wait;
    size_t slot;
} KrLimit;

typedef struct KrLimits {
    _Alignas(128) pthread_mutex_t lock;
    KrLimit* heap; /* the first one is at 1 */
    size_t len;
    size_t* slots; /* where the limit of this slot is in the heap, or the next free slot */
    size_t used;   /* how many slots have ever been used, counted from 1 */
    size_t free;   /* the first free slot, or 0 */
    size_t room;
    atomic_llong first; /* the earliest limit, or when an empty list gives its memory back */
} KrLimits;

static KrLimits kr_limits[KR_LIMITS_LISTS];

KR_UNUSED static void kr_limits_start(void) {
    for (size_t i = 0; i < KR_LIMITS_LISTS; i++) {
        kr_mutex_start(&kr_limits[i].lock);
        atomic_store(&kr_limits[i].first, KR_TIME_NEVER);
    }
}

KR_UNUSED static KrLimits* kr_limits_of(const KrTask* t) {
    /* Tasks are 8 MB apart, or a few hundred bytes if they have no stack. With only one step, some
     * of these distances would leave most lists empty. */
    uint64_t n = (uint64_t)(uintptr_t)t * 0x9e3779b97f4a7c15u;
    n = (n ^ n >> 32) * 0x9e3779b97f4a7c15u;
    return &kr_limits[n >> (64u - KR_LIMITS_BITS)];
}

/* The earliest limit of all. */
KR_UNUSED static int64_t kr_limits_first(void) {
    int64_t first = KR_TIME_NEVER;
    for (size_t i = 0; i < KR_LIMITS_LISTS; i++) {
        int64_t one = atomic_load(&kr_limits[i].first);
        if (one < first) first = one;
    }
    return first;
}

/* In this part, the caller holds the lock of the list. */

/* Puts it at `at`, or higher or lower if it has to. */
KR_UNUSED static void kr_limits_place(KrLimits* l, KrLimit x, size_t at) {
    while (at > 1 && l->heap[at / 2].limit > x.limit) {
        l->heap[at] = l->heap[at / 2];
        l->slots[l->heap[at].slot] = at;
        at /= 2;
    }
    for (size_t next; (next = at * 2) <= l->len; at = next) {
        if (next < l->len && l->heap[next + 1].limit < l->heap[next].limit) next++;
        if (l->heap[next].limit >= x.limit) break;
        l->heap[at] = l->heap[next];
        l->slots[l->heap[at].slot] = at;
    }
    l->heap[at] = x;
    l->slots[x.slot] = at;
}

/* Takes out the one at `at`. */
KR_UNUSED static KrWait* kr_limits_take(KrLimits* l, size_t at) {
    KrLimit x = l->heap[at];
    KrLimit last = l->heap[l->len--];
    if (last.slot != x.slot) kr_limits_place(l, last, at);
    l->slots[x.slot] = l->free;
    l->free = x.slot;
    x.wait->slot = 0;
    return x.wait;
}

/* `last` is the limit that was just taken out. The watcher comes by for it, or earlier. So it hears about a
 * list that is empty now without a signal, and nobody has to ask for the time. */
KR_UNUSED static void kr_limits_note_first(KrLimits* l, int64_t last) {
    int64_t first = KR_TIME_NEVER;
    if (l->len > 0) first = l->heap[1].limit;
    else if (l->room > KR_LIMITS_KEPT && last < first - KR_LIMITS_EMPTY_NS) first = last + KR_LIMITS_EMPTY_NS;
    if (first != atomic_load(&l->first)) atomic_store(&l->first, first);
}

/* From here on, the caller does not hold it. */

KR_UNUSED static void kr_limits_add(KrWait* w) {
    KrLimits* l = kr_limits_of(w->task);
    kr_sys_lock(&l->lock);
    if (l->len + 1u >= l->room) {
        size_t room = l->room == 0 ? 16u : l->room * 2u;
        l->heap = (KrLimit*)kr_xrealloc(l->heap, l->room * sizeof(KrLimit), room * sizeof(KrLimit));
        l->slots = (size_t*)kr_xrealloc(l->slots, l->room * sizeof(size_t), room * sizeof(size_t));
        l->room = room;
    }
    if (l->free != 0) {
        w->slot = l->free;
        l->free = l->slots[l->free];
    } else {
        w->slot = ++l->used;
    }
    kr_limits_place(l, (KrLimit){w->limit, w, w->slot}, ++l->len);
    kr_limits_note_first(l, KR_TIME_NEVER);
    kr_sys_unlock(&l->lock);
    /* The watcher may sleep for longer than this. */
    if (w->limit < atomic_load(&kr_tasks.watcher_until)) {
        kr_sys_lock(&kr_tasks.lock);
        kr_watcher_wake();
        kr_sys_unlock(&kr_tasks.lock);
    }
}

KR_UNUSED static void kr_limits_remove(KrWait* w) {
    KrLimits* l = kr_limits_of(w->task);
    kr_sys_lock(&l->lock);
    if (w->slot != 0) {
        kr_limits_take(l, l->slots[w->slot]);
        kr_limits_note_first(l, w->limit);
    }
    kr_sys_unlock(&l->lock);
}

/* `free` alone would keep the memory for this program, because other blocks lie around these. So the system
 * first gets all whole pages in it. */
KR_UNUSED static void kr_limits_free(void* block, size_t size) {
#if defined(__linux__)
    uintptr_t page = (uintptr_t)sysconf(_SC_PAGESIZE);
    uintptr_t from = ((uintptr_t)block + page - 1u) & ~(page - 1u);
    uintptr_t to = ((uintptr_t)block + size) & ~(page - 1u);
    if (from < to) madvise((void*)from, to - from, MADV_DONTNEED);
#endif
    kr_free(block, size);
}

/* Ends the waits whose limit has passed. Returns how many. */
KR_UNUSED static size_t kr_limits_check(void) {
    int64_t now = kr_time_timer_ns();
    if (kr_limits_first() > now) return 0;
    /* What has arrived before the limit has won. So first hear about everything that has. */
    if (kr_poll_is_open()) kr_poll_look_all();
    size_t n = 0;
    KrReady ready = {{NULL, NULL, 0}};
    for (size_t i = 0; i < KR_LIMITS_LISTS; i++) {
        KrLimits* l = &kr_limits[i];
        if (atomic_load(&l->first) > now) continue;
        KrWait* won = NULL;
        KrLimit* heap = NULL;
        size_t* slots = NULL;
        size_t room = 0;
        kr_sys_lock(&l->lock);
        if (l->len == 0 && atomic_load(&l->first) <= now) {
            /* It is still empty. Others wait for the lock, so the memory is freed after it. */
            heap = l->heap;
            slots = l->slots;
            room = l->room;
            l->heap = NULL;
            l->slots = NULL;
            l->room = l->used = l->free = 0;
        }
        while (l->len > 0 && l->heap[1].limit <= now) {
            KrWait* w = kr_limits_take(l, 1);
            /* If somebody else has won, the waiter needs this lock before it can go on. So
             * it is still there. */
            if (!kr_wait_win(w, KR_WAIT_TIMED_OUT)) continue;
            w->next = won;
            won = w;
        }
        kr_limits_note_first(l, now);
        kr_sys_unlock(&l->lock);
        if (room > 0) {
            kr_limits_free(heap, room * sizeof(KrLimit));
            kr_limits_free(slots, room * sizeof(size_t));
        }
        while (won != NULL) {
            KrWait* next = won->next; /* it is gone after this */
            kr_wait_wake_with(won, &ready);
            won = next;
            n++;
        }
    }
    kr_ready_end(&ready);
    return n;
}

#if defined(KR_CALLED_BY_C)
static void kr_c_keeps_thread(void); /* in callbacks.h */
static void kr_c_wait_starts(KrWait* w, int64_t limit);
static void kr_c_wait_ends(void);
#else
#define kr_c_keeps_thread() ((void)0)
#define kr_c_wait_starts(w, limit) ((void)0)
#define kr_c_wait_ends() ((void)0)
#endif

/* Waits until somebody has won, and returns what they gave to `kr_wait_win`. If the
 * limit comes first, that is KR_WAIT_TIMED_OUT. */
KR_UNUSED static int kr_wait(KrWait* w, int64_t limit) {
    if (w->task == NULL) {
        kr_c_keeps_thread();
        kr_sys_lock(&w->lock);
        bool in_time = true;
        kr_c_wait_starts(w, limit);
        while (!w->woken && in_time) in_time = kr_cond_wait(&w->wake, &w->lock, limit);
        /* If somebody has won just now, they still use this. */
        if (!w->woken && !kr_wait_win(w, KR_WAIT_TIMED_OUT)) {
            while (!w->woken) kr_cond_wait(&w->wake, &w->lock, KR_TIME_NEVER);
        }
        kr_sys_unlock(&w->lock);
        kr_c_wait_ends();
        kr_wait_end(w);
        return atomic_load(&w->won);
    }
    w->limit = limit;
    if (limit != KR_TIME_NEVER) kr_limits_add(w);
    kr_task_stop(w->task, KR_STOP_WAITS);
    kr_order_take(w->task);
    int won = atomic_load(&w->won);
    /* After the limit, it is not in the list any more. */
    if (limit != KR_TIME_NEVER && won != KR_WAIT_TIMED_OUT) kr_limits_remove(w);
    return won;
}

/* Lets others go first, if there are any. */
KR_UNUSED static void kr_task_yield(void) {
    KrTask* t = kr_task_here();
    bool has_lock = false;
#if defined(KR_CLEANS_UP)
    has_lock = t != NULL && t->crashes.off > 0;
#endif
    if (t == NULL) sched_yield();
    else kr_task_stop(t, has_lock ? KR_STOP_YIELDS_WITH_LOCK : KR_STOP_YIELDS);
}

/* Like `kr_time_sleep_ms`, but a task does not keep its thread. */
KR_UNUSED static void kr_task_sleep_ms(int64_t ms) {
    if (ms <= 0) return;
    if (kr_task_here() == NULL && kr_task_below() == NULL) {
        kr_c_keeps_thread();
        kr_time_sleep_ms(ms);
        return;
    }
    /* In a function that C has called, this counts as a task that keeps its thread. */
    KrWait w;
    kr_wait_start(&w);
    kr_wait(&w, kr_time_limit(ms));
}

/* ---- The watcher ---- */

/* Looks at all workers. With `mark`, it marks those whose task has not stopped since the
 * last look. The caller holds the lock. */
KR_UNUSED static void kr_watcher_look(bool mark) {
    size_t slots = atomic_load(&kr_tasks.slots);
    for (size_t i = 0; i < slots; i++) {
        KrWorker* w = &kr_workers[i];
        unsigned runs = atomic_load(&w->runs);
        if (mark && runs % 2u == 1u && runs == w->seen && !atomic_load(&w->stuck)) {
            /* First mark it, and then look again. The worker changes `runs` first, and
             * then looks for a mark. So at least one of the two sees the other. */
            atomic_store(&w->stuck, true);
            if (atomic_load(&w->runs) == runs) kr_tasks.stuck++;
            else atomic_store(&w->stuck, false);
        }
        w->seen = runs;
    }
    kr_tasks_allow();
}

KR_UNUSED static void* kr_watcher_run(void* unused) {
    (void)unused;
    KrTasks* p = &kr_tasks;
    int64_t next_look = 0;
    int64_t next_poll = 0;
    int64_t poll_ms = 1;
    int64_t rest = 0; /* no limits before this */
    size_t polls = 0;
    kr_stack_guard_start();
    kr_sys_lock(&p->lock);
    for (;;) {
        bool looks = atomic_load(&p->looks);
        if (next_look == 0 ? !looks : kr_time_left(next_look) == 0) {
            /* First say that it does not look, and then look for tasks that are ready.
             * Whoever makes a task ready does that the other way round. */
            atomic_store(&p->looks, false);
            looks = kr_watcher_can_help() && kr_tasks_ready() > 0;
            if (looks) atomic_store(&p->looks, true);
        }
        if (!looks) {
            next_look = 0;
        } else if (next_look == 0) {
            kr_watcher_look(false); /* to compare with */
            next_look = kr_time_limit(KR_TASKS_LOOK_MS);
        } else if (kr_time_left(next_look) == 0) {
            kr_watcher_look(true);
            next_look = kr_time_limit(KR_TASKS_LOOK_MS);
            for (size_t ready = kr_tasks_ready(); ready > 0; ready--) {
                if (atomic_load(&p->awake) >= atomic_load(&p->allowed)) break;
                if (!kr_tasks_add_worker()) break;
            }
            continue;
        }
        size_t now = atomic_load(&p->polls);
        if (!kr_poll_is_open() || (p->pollers > 0 && now == polls)) {
            p->poll_watched = false; /* the next time that none is left, the last one says so */
            next_poll = 0;
        } else {
            p->poll_watched = true;
            if (now != polls) next_poll = 0;
            if (next_poll == 0) poll_ms = 1;
            polls = now;
            if (next_poll != 0 && kr_time_left(next_poll) == 0 && p->pollers == 0) {
                if (p->idle == NULL || !kr_tasks_need_worker() || !kr_tasks_add_worker()) {
                    kr_sys_unlock(&p->lock);
                    poll_ms = kr_poll_look() > 0 ? 1 : poll_ms * 2;
                    kr_sys_lock(&p->lock);
                    if (poll_ms > KR_TASKS_LOOK_MS) poll_ms = KR_TASKS_LOOK_MS;
                }
                next_poll = kr_time_limit(poll_ms);
                continue; /* something can have changed */
            }
            if (next_poll == 0 || kr_time_left(next_poll) == 0) next_poll = kr_time_limit(poll_ms);
        }
        /* First say until when it sleeps, and then look for the earliest limit. Whoever
         * adds a limit does that the other way round. */
        int64_t until = looks ? next_look : KR_TIME_NEVER;
        if (next_poll != 0 && next_poll < until) until = next_poll;
        atomic_store(&p->watcher_until, until);
        int64_t first = kr_limits_first();
        if (first < rest) first = rest;
        if (first < until) atomic_store(&p->watcher_until, until = first);
        if (kr_time_left(until) > 0) kr_cond_wait(&p->look, &p->lock, until);
        atomic_store(&p->watcher_until, 0);
        if (kr_time_left(rest) == 0) {
            kr_sys_unlock(&p->lock);
            /* If there are many, it lets some more come together, and does not wake up for
             * each one. */
            if (kr_limits_check() >= KR_LIMITS_MANY) rest = kr_time_limit(1);
            kr_sys_lock(&p->lock);
        }
    }
    return NULL;
}

/* ---- Starting tasks ---- */

KR_UNUSED static KrTask* kr_task_new(KrWorker* w, bool serves, void (*run)(void* args), const void* args,
                                     size_t size) {
    uint8_t* low = kr_stack_get(w);
    uint8_t* top = low + KR_TASK_STACK - kr_task_top(size);
    KrTask* t = (KrTask*)(void*)top;
    memset(t, 0, sizeof(*t));
    t->run = run;
    t->size = size;
    t->serves = serves;
    t->low = low;
    t->args = size > KR_TASK_ARGS_MOST ? kr_xmalloc(size) : top + sizeof(KrTask);
    if (size > 0) memcpy(t->args, args, size);
    atomic_init(&t->state, KR_TASK_RUNS);
    t->sp = kr_switch_prepare(top, kr_task_main);
#if defined(KR_TASKS_TSAN)
    t->fiber = __tsan_create_fiber(0);
#endif
    kr_order_give(t);
    return t;
}

/* A task that has not started has no stack. So thousands of them can wait for their turn, and need
 * little memory. And the stack that it gets is one that this thread has just used. */
KR_UNUSED static KrTask* kr_task_fresh(KrWorker* w, bool serves, void (*run)(void* args), const void* args,
                                       size_t size) {
    /* But if this is the only new one here, and this thread has a stack to spare, it gets that now. That
     * is cheaper. */
    if (w != NULL && kr_queue_is_empty(&w->ready[KR_NEW]) && kr_stack_has_spare(w)) {
        return kr_task_new(w, serves, run, args, size);
    }
    KrTask* t = (KrTask*)kr_xmalloc(sizeof(KrTask) + size);
    memset(t, 0, sizeof(*t));
    t->run = run;
    t->size = size;
    t->serves = serves;
    t->args = t + 1;
    if (size > 0) memcpy(t->args, args, size);
    kr_order_give(t);
    return t;
}

KR_UNUSED static KrTask* kr_task_start(KrWorker* w, KrTask* t) {
    KrTask* started = kr_task_new(w, t->serves, t->run, t->args, t->size);
    kr_free(t, sizeof(KrTask) + t->size);
    return started;
}

/* All tasks that are open wait for each other, so this one can never start another. */
KR_UNUSED KR_NOINLINE KR_COLD KR_KEEPS_CALLER static _Noreturn void kr_spawn_never(bool serves) {
    char message[200];
    /* After the limit was lowered, more can be open than it allows. */
    size_t open = atomic_load(&kr_tasks.live);
    char who[80];
    if (open == 1) snprintf(who, sizeof(who), "1 is open, and it waits");
    else snprintf(who, sizeof(who), "%zu are open, and each of them waits", open);
    snprintf(message, sizeof(message),
             "too many tasks: %s for another one to end. Start fewer at the same time, or allow more with "
             "`sync.set_task_limit`", who);
    kr_tasks_ended(serves);
    kr_panic(message);
}

/* Runs `run` with a copy of these bytes in a new task. The bytes are the arguments that
 * move into the task, so the task drops them. If too many tasks have not ended yet, this
 * waits for one of them. So a server that gets too many visitors accepts them more
 * slowly, and does not run out of memory. */
KR_INLINE void kr_spawn_with(void (*run)(void* args), const void* args, size_t size, atomic_uintptr_t* join) {
    KrTasks* p = &kr_tasks;
    kr_tasks_open();
    const bool serves = kr_serves_here();
    kr_tasks_began(serves);
    if (!kr_place_try()) {
        KrSpawnWait w;
        kr_wait_start(&w.wait);
        kr_sys_lock(&p->lock);
        bool has_place = kr_place_wait(&w);
        KrSpawnWait* never = NULL;
        if (!has_place && (kr_spawn_in_c(&w) || w.wait.task != NULL)) {
            p->waiting++;
            never = kr_spawn_check();
        }
        kr_sys_unlock(&p->lock);
        kr_spawn_wake(never); /* this can be `w` */
        if (has_place) kr_wait_end(&w.wait);
        else if (kr_wait(&w.wait, KR_TIME_NEVER) == KR_SPAWN_NEVER) kr_spawn_never(serves);
    }
    KrWorker* w = kr_worker_here(); /* not earlier, see there */
    KrTask* t = kr_task_fresh(w, serves, run, args, size);
    if (join != NULL) atomic_store_explicit(join, (uintptr_t)t | 1u, memory_order_relaxed);
    kr_task_ready_on(w, t, KR_NEW);
}

KR_UNUSED static void kr_spawn(void (*run)(void* args), const void* args, size_t size) {
    kr_spawn_with(run, args, size, NULL);
}

/* The same, and somebody can wait for the result, see `KrJoin`. */
KR_UNUSED static void kr_spawn_join(void (*run)(void* args), const void* args, size_t size, atomic_uintptr_t* join) {
    kr_spawn_with(run, args, size, join);
}

/* This task waits for the end of `t` from now on, which has a place as well. If `t` is one of the last new ones here,
 * it goes first. It can have begun long ago, or be gone already, so only its address counts. */
KR_UNUSED static void kr_task_awaits(KrTask* t) {
    KrWorker* w = kr_worker_here();
    kr_join_count(&w->join_waits);
    if (atomic_load_explicit(&w->runs_oldest, memory_order_relaxed)) {
        atomic_store_explicit(&w->oldest_joins, true, memory_order_relaxed);
    }
    KrQueue* awaited = &w->ready[KR_AWAITED];
    /* If it is next anyway, it stays there. Otherwise small ones that came later could follow each other before it. */
    if (kr_queue_is_empty(awaited) && kr_queue_is_next(&w->ready[KR_NEW], t)) return;
    if (kr_queue_len(awaited) == KR_QUEUE_SIZE || !kr_queue_take(&w->ready[KR_NEW], t)) return;
    kr_queue_push(awaited, t);
    kr_tasks_look(); /* for a moment they were in no queue, see `kr_worker_steal` */
}

/* ---- A thread of its own ----
 *
 * `spawn_os` is for code that has to stay on one thread, or that never waits. The system
 * runs it like any other thread. It takes no place from the tasks, so the limit of tasks
 * does not count it. */

typedef struct KrOsTask {
    void (*run)(void* args);
    size_t size;
    bool serves;
    _Alignas(16) uint8_t args[];
} KrOsTask;

static _Thread_local bool kr_os_task;
KR_THREAD_DATA(bool, kr_os_task_place, &kr_os_task)

KR_UNUSED static void* kr_os_task_run(void* task) {
    KrOsTask* t = (KrOsTask*)task;
    const bool serves = t->serves;
    *kr_os_task_place() = true;
    *kr_os_serves_place() = serves;
    kr_stack_guard_start();
    kr_task_run(t->run, t->args);
    kr_free(t, sizeof(KrOsTask) + t->size);
    kr_stack_guard_end();
    kr_tasks_ended(serves);
    return NULL;
}

/* Like `kr_spawn`, but with a new thread that only runs this. */
KR_UNUSED static void kr_spawn_os(void (*run)(void* args), const void* args, size_t size) {
    if (size > SIZE_MAX - sizeof(KrOsTask)) kr_fatal("out of memory");
    KrOsTask* t = (KrOsTask*)kr_xmalloc(sizeof(KrOsTask) + size);
    t->run = run;
    t->size = size;
    t->serves = kr_serves_here();
    if (size > 0) memcpy(t->args, args, size);
    kr_tasks_open();
    kr_tasks_began(t->serves);
    if (kr_thread_start(kr_os_task_run, t) != 0) kr_fatal("could not start a thread");
}

/* How many tasks there can be at once, without those that have ended. */
KR_UNUSED KR_KEEPS_CALLER static void kr_tasks_limit(size_t most) {
    if (most == 0) kr_panic("the limit has to allow at least one task");
    kr_tasks_lock();
    atomic_store(&kr_tasks.most, most);
    kr_tasks_allow();
    KrSpawnWait* next = kr_spawn_admit();
    /* More threads than tasks are of no use, so some may have to end. */
    for (KrWorker* w = kr_tasks.idle; w != NULL; w = w->next_idle) pthread_cond_signal(&w->wake);
    kr_watcher_wake();
    kr_sys_unlock(&kr_tasks.lock);
    kr_spawn_wake(next);
}

/* How many tasks have not ended, or only those that belong to the visitors of a server. `left` comes first: a task can move
 * from there to `serving`, see `kr_task_serves`, and never back. */
KR_UNUSED static size_t kr_tasks_left(bool only_serving) {
    const size_t left = only_serving ? 0u : atomic_load(&kr_tasks.left);
    return left + atomic_load(&kr_tasks.serving);
}

/* Waits until every task has ended, also those of `spawn_os`. With `only_serving`, only for those that belong to the
 * visitors of a server. Returns false if that took too long. */
KR_UNUSED KR_KEEPS_CALLER static bool kr_tasks_wait_for(bool only_serving, int64_t timeout_ms) {
    if (kr_task_here() != NULL || kr_task_below() != NULL || *kr_os_task_place()) {
        kr_panic("a task cannot wait until every task has ended");
    }
    int64_t limit = kr_time_limit(timeout_ms);
    kr_tasks_lock();
    while (kr_tasks_left(only_serving) > 0 && kr_cond_wait(&kr_tasks.ended, &kr_tasks.lock, limit)) {}
    bool all = kr_tasks_left(only_serving) == 0;
    kr_sys_unlock(&kr_tasks.lock);
    return all;
}

KR_UNUSED KR_KEEPS_CALLER static bool kr_tasks_wait(int64_t timeout_ms) { return kr_tasks_wait_for(false, timeout_ms); }

/* From now on, this task belongs to the visitors of a server. */
KR_UNUSED static void kr_task_serves(void) {
    KrTask* t = kr_task_here();
    if (t == NULL || t->serves) return;
    t->serves = true;
    kr_tasks_began(true);
    kr_tasks_ended(false);
}

#endif
