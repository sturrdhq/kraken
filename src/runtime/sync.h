/* ============================================================================
 * std/sync and `spawn`: tasks, shared values, locks and channels
 *
 * Needs KRAKEN_RUNTIME_H and clock.h before it.
 *
 * These parts do not know the type of the values. They only move bytes, and the
 * compiler adds the code that drops a value.
 * ============================================================================ */
#ifndef KR_STD_SYNC
#define KR_STD_SYNC

#include <errno.h>
#include <pthread.h>
#include <stdatomic.h>

/* ---- Locks ---- */

/* The system's lock may not move in memory, but a Kraken value can. So the lock has
 * its own place, and this only points to it. */
typedef struct KrMutex {
    pthread_mutex_t* lock;
} KrMutex;

/* Locking twice from one thread would wait forever. This kind of lock notices. */
KR_UNUSED static void kr_mutex_start(pthread_mutex_t* lock) {
    pthread_mutexattr_t attr;
    if (pthread_mutexattr_init(&attr) != 0 ||
        pthread_mutexattr_settype(&attr, PTHREAD_MUTEX_ERRORCHECK) != 0 ||
        pthread_mutex_init(lock, &attr) != 0) {
        kr_panic("could not make a lock");
    }
    pthread_mutexattr_destroy(&attr);
}

KR_UNUSED static KrMutex kr_mutex_new(void) {
    KrMutex m = {(pthread_mutex_t*)kr_xmalloc(sizeof(pthread_mutex_t))};
    kr_mutex_start(m.lock);
    return m;
}

KR_UNUSED static void kr_mutex_lock(KrMutex m) {
    int err = pthread_mutex_lock(m.lock);
    if (err == EDEADLK) kr_panic("this task waits for a lock that it holds itself");
    if (err != 0) kr_panic("could not lock");
}

/* Only the thread that locked it can do this. */
KR_UNUSED static void kr_mutex_unlock(KrMutex m) {
    if (pthread_mutex_unlock(m.lock) != 0) kr_panic("could not unlock");
}

/* Nobody may hold the lock. Drop the value that it guards as well. */
KR_UNUSED static void kr_mutex_drop(KrMutex* m) {
    if (m->lock == NULL) return;
    if (pthread_mutex_destroy(m->lock) != 0) kr_panic("dropped a lock that is still in use");
    kr_free(m->lock, sizeof(pthread_mutex_t));
    m->lock = NULL;
}

/* ---- Waiting for a change ---- */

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
    if (!ok) kr_panic("could not make a condition");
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

/* ---- Shared[T] ----
 *
 * A value with a count of its owners. The value cannot change, so it needs no lock.
 * The count is just before the value, at a distance that suits any type. */

#define KR_SHARED_HEAD ((size_t)16)

KR_UNUSED static atomic_size_t* kr_shared_count(void* value) {
    return (atomic_size_t*)(void*)((uint8_t*)value - KR_SHARED_HEAD);
}

/* Room for a value of `size` bytes, with one owner. */
KR_UNUSED static void* kr_shared_new(size_t size) {
    if (size > SIZE_MAX - KR_SHARED_HEAD) kr_panic("out of memory");
    void* value = (uint8_t*)kr_xmalloc(KR_SHARED_HEAD + size) + KR_SHARED_HEAD;
    atomic_init(kr_shared_count(value), 1u);
    return value;
}

/* Adds an owner. */
KR_UNUSED static void* kr_shared_keep(void* value) {
    /* Whoever calls this is an owner, so the value stays here without more care. */
    size_t before = atomic_fetch_add_explicit(kr_shared_count(value), 1u, memory_order_relaxed);
    if (before > SIZE_MAX / 2u) kr_panic("too many owners of one shared value");
    return value;
}

/* Takes an owner away. After true there are none left: drop the value and then call
 * `kr_shared_free`. */
KR_UNUSED static bool kr_shared_release(void* value) {
    /* The last owner has to see everything the others did before they let go. */
    return atomic_fetch_sub_explicit(kr_shared_count(value), 1u, memory_order_acq_rel) == 1u;
}

KR_UNUSED static void kr_shared_free(void* value, size_t size) {
    kr_free((uint8_t*)value - KR_SHARED_HEAD, KR_SHARED_HEAD + size);
}

/* ---- Channel[T] ----
 *
 * A queue. A sender waits while it is full, and a receiver while it is empty. Any
 * number of tasks can use both ends. The values come out in the order they went in.
 *
 * With KR_CHANNEL_NO_LIMIT it is never full. Then nothing slows the senders down, so
 * if the receivers cannot keep up, it takes more and more memory. */

#define KR_CHANNEL_NO_LIMIT SIZE_MAX

typedef struct KrChannel {
    pthread_mutex_t lock;
    pthread_cond_t filled;  /* there is a value to take */
    pthread_cond_t emptied; /* there is room for a value */
    atomic_size_t owners;
    size_t most;  /* how many it may hold */
    size_t size;  /* of one value */
    uint8_t* items;
    size_t room;  /* how many fit in `items` now */
    size_t first; /* where the oldest one is */
    size_t len;
    bool closed;
} KrChannel;

typedef enum KrChannelResult {
    KR_CHANNEL_OK = 0,
    KR_CHANNEL_CLOSED,
    KR_CHANNEL_TIMED_OUT,
} KrChannelResult;

KR_UNUSED static KrChannel* kr_channel_new(size_t most, size_t size) {
    if (most == 0) kr_panic("a channel needs room for at least one value");
    KrChannel* c = (KrChannel*)kr_xmalloc(sizeof(KrChannel));
    memset(c, 0, sizeof(*c));
    kr_mutex_start(&c->lock);
    kr_cond_start(&c->filled);
    kr_cond_start(&c->emptied);
    atomic_init(&c->owners, 1u);
    c->most = most;
    c->size = size;
    return c;
}

/* Makes room for more, with the oldest value at the start. */
KR_UNUSED static void kr_channel_grow(KrChannel* c) {
    size_t room = c->room == 0 ? 8u : c->room <= SIZE_MAX / 2u ? c->room * 2u : SIZE_MAX;
    if (room > c->most) room = c->most;
    if (c->size > 0) {
        if (room > SIZE_MAX / c->size) kr_panic("out of memory");
        uint8_t* items = (uint8_t*)kr_xmalloc(room * c->size);
        if (c->items != NULL) {
            size_t to_end = c->room - c->first;
            if (to_end > c->len) to_end = c->len;
            memcpy(items, c->items + c->first * c->size, to_end * c->size);
            memcpy(items + to_end * c->size, c->items, (c->len - to_end) * c->size);
            kr_free(c->items, c->room * c->size);
        }
        c->items = items;
    }
    c->room = room;
    c->first = 0;
}

/* Moves the value into the channel. If the result is not KR_CHANNEL_OK, the value
 * still belongs to the caller. */
KR_UNUSED static KrChannelResult kr_channel_send(KrChannel* c, const void* value, int64_t timeout_ms) {
    int64_t limit = kr_time_limit(timeout_ms);
    KrMutex lock = {&c->lock};
    kr_mutex_lock(lock);
    bool in_time = true;
    while (c->len == c->most && !c->closed && in_time) {
        in_time = kr_cond_wait(&c->emptied, &c->lock, limit);
    }
    KrChannelResult result = KR_CHANNEL_OK;
    if (c->closed) {
        result = KR_CHANNEL_CLOSED;
    } else if (c->len == c->most) {
        result = KR_CHANNEL_TIMED_OUT;
    } else {
        if (c->len == c->room) kr_channel_grow(c);
        size_t at = c->len < c->room - c->first ? c->first + c->len : c->len - (c->room - c->first);
        if (c->size > 0) memcpy(c->items + at * c->size, value, c->size);
        c->len++;
        pthread_cond_signal(&c->filled);
    }
    kr_mutex_unlock(lock);
    return result;
}

/* Moves the oldest value out of the channel. After `kr_channel_close` this still
 * gives what is left, and then KR_CHANNEL_CLOSED. */
KR_UNUSED static KrChannelResult kr_channel_take(KrChannel* c, void* value, int64_t timeout_ms) {
    int64_t limit = kr_time_limit(timeout_ms);
    KrMutex lock = {&c->lock};
    kr_mutex_lock(lock);
    bool in_time = true;
    while (c->len == 0 && !c->closed && in_time) {
        in_time = kr_cond_wait(&c->filled, &c->lock, limit);
    }
    KrChannelResult result = KR_CHANNEL_OK;
    if (c->len > 0) {
        if (c->size > 0) memcpy(value, c->items + c->first * c->size, c->size);
        c->first = c->first + 1u == c->room ? 0 : c->first + 1u;
        c->len--;
        pthread_cond_signal(&c->emptied);
    } else {
        result = c->closed ? KR_CHANNEL_CLOSED : KR_CHANNEL_TIMED_OUT;
    }
    kr_mutex_unlock(lock);
    return result;
}

/* No more values can go in. Everybody who waits stops waiting. */
KR_UNUSED static void kr_channel_close(KrChannel* c) {
    KrMutex lock = {&c->lock};
    kr_mutex_lock(lock);
    c->closed = true;
    pthread_cond_broadcast(&c->filled);
    pthread_cond_broadcast(&c->emptied);
    kr_mutex_unlock(lock);
}

/* Adds an owner. */
KR_UNUSED static KrChannel* kr_channel_keep(KrChannel* c) {
    size_t before = atomic_fetch_add_explicit(&c->owners, 1u, memory_order_relaxed);
    if (before > SIZE_MAX / 2u) kr_panic("too many owners of one channel");
    return c;
}

/* Takes an owner away. After true there are none left: take out and drop the values
 * that are still inside, and then call `kr_channel_free`. */
KR_UNUSED static bool kr_channel_release(KrChannel* c) {
    return atomic_fetch_sub_explicit(&c->owners, 1u, memory_order_acq_rel) == 1u;
}

KR_UNUSED static void kr_channel_free(KrChannel* c) {
    pthread_cond_destroy(&c->filled);
    pthread_cond_destroy(&c->emptied);
    pthread_mutex_destroy(&c->lock);
    if (c->items != NULL) kr_free(c->items, c->room * c->size);
    kr_free(c, sizeof(*c));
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

/* ---- Tasks ----
 *
 * `spawn` gives each task a thread. A thread that is done waits a while for the next
 * task. When the most threads are busy, `spawn` waits for one of them, so a server
 * that gets too many visitors accepts them more slowly and does not run out of
 * memory. */

#define KR_TASKS_MOST ((size_t)256)
#define KR_TASKS_IDLE_MS 10000

typedef struct KrTask {
    struct KrTask* next;
    void (*run)(void* args);
    size_t size;
    _Alignas(16) uint8_t args[];
} KrTask;

typedef struct KrTasks {
    pthread_mutex_t lock;
    pthread_cond_t given; /* a thread can start on a task */
    pthread_cond_t free;  /* `spawn` can go on */
    pthread_cond_t ended; /* no task is left */
    KrTask* first; /* given to an idle thread that has not woken up yet */
    KrTask* last;
    size_t given_count;
    size_t left;    /* tasks that have not ended, also those that `spawn` holds */
    size_t threads;
    size_t idle;    /* threads that wait for a task */
    size_t waiting; /* threads whose task waits in `spawn` */
    size_t most;
    int64_t idle_ms; /* how long a thread waits before it ends */
} KrTasks;

static KrTasks kr_tasks;
static pthread_once_t kr_tasks_once = PTHREAD_ONCE_INIT;
static _Thread_local bool kr_in_task;

KR_UNUSED static void kr_tasks_start(void) {
    kr_mutex_start(&kr_tasks.lock);
    kr_cond_start(&kr_tasks.given);
    kr_cond_start(&kr_tasks.free);
    kr_cond_start(&kr_tasks.ended);
    kr_tasks.most = KR_TASKS_MOST;
    kr_tasks.idle_ms = KR_TASKS_IDLE_MS;
}

KR_UNUSED static KrMutex kr_tasks_lock(void) {
    KrMutex lock = {&kr_tasks.lock};
    if (pthread_once(&kr_tasks_once, kr_tasks_start) != 0) kr_panic("could not set up tasks");
    kr_mutex_lock(lock);
    return lock;
}

/* The next task for this thread, or NULL if the thread should end. */
KR_UNUSED static KrTask* kr_task_next(void) {
    KrTasks* p = &kr_tasks;
    KrTask* t = NULL;
    /* A thread above the limit leaves at once. A task that was given is not for it, but
     * for one of the idle threads. */
    if (p->threads <= p->most) {
        int64_t limit = kr_time_limit(p->idle_ms);
        bool in_time = true;
        p->idle++;
        pthread_cond_signal(&p->free);
        while (p->first == NULL && p->threads <= p->most && in_time) {
            in_time = kr_cond_wait(&p->given, &p->lock, limit);
        }
        p->idle--;
        t = p->first;
    }
    if (t != NULL) {
        p->first = t->next;
        p->given_count--;
    } else {
        p->threads--;
        /* Wake up everybody in `spawn`. With one thread less, all that are left may be
         * waiting there, and only a task among them can notice that. */
        pthread_cond_broadcast(&p->free);
    }
    return t;
}

KR_UNUSED static void* kr_task_thread(void* first) {
    kr_stack_guard_start();
    kr_in_task = true;
    for (KrTask* t = (KrTask*)first; t != NULL;) {
        t->run(t->args);
        kr_free(t, sizeof(KrTask) + t->size);
        KrMutex lock = kr_tasks_lock();
        if (--kr_tasks.left == 0) pthread_cond_broadcast(&kr_tasks.ended);
        t = kr_task_next();
        kr_mutex_unlock(lock);
    }
    kr_stack_guard_end();
    return NULL;
}

/* Runs `run` with a copy of these bytes on another thread. The bytes are the
 * arguments that move into the task, so the task drops them. */
KR_UNUSED static void kr_spawn(void (*run)(void* args), const void* args, size_t size) {
    if (size > SIZE_MAX - sizeof(KrTask)) kr_panic("out of memory");
    KrTask* t = (KrTask*)kr_xmalloc(sizeof(KrTask) + size);
    t->next = NULL;
    t->run = run;
    t->size = size;
    if (size > 0) memcpy(t->args, args, size);
    KrTasks* p = &kr_tasks;
    KrMutex lock = kr_tasks_lock();
    p->left++;
    for (;;) {
        if (p->idle > p->given_count) {
            if (p->first == NULL) p->first = t;
            else p->last->next = t;
            p->last = t;
            p->given_count++;
            pthread_cond_signal(&p->given);
            break;
        }
        if (p->threads < p->most) {
            if (kr_thread_start(kr_task_thread, t) == 0) {
                p->threads++;
                break;
            }
            /* The system allows no more threads now, so use the ones there are. */
            if (p->threads == 0) kr_panic("could not start a thread");
        }
        if (kr_in_task && ++p->waiting == p->threads) {
            kr_panic("too many tasks: all of them wait to start another one");
        }
        kr_cond_wait(&p->free, &p->lock, KR_TIME_NEVER);
        if (kr_in_task) p->waiting--;
    }
    kr_mutex_unlock(lock);
}

/* How many tasks can run at once. */
KR_UNUSED static void kr_tasks_limit(size_t most) {
    if (most == 0) kr_panic("the limit has to allow at least one task");
    KrMutex lock = kr_tasks_lock();
    kr_tasks.most = most;
    pthread_cond_broadcast(&kr_tasks.given);
    pthread_cond_broadcast(&kr_tasks.free);
    kr_mutex_unlock(lock);
}

/* Waits until every task has ended. Returns false if that took too long. */
KR_UNUSED static bool kr_tasks_wait(int64_t timeout_ms) {
    if (kr_in_task) kr_panic("a task cannot wait until every task has ended");
    int64_t limit = kr_time_limit(timeout_ms);
    KrMutex lock = kr_tasks_lock();
    while (kr_tasks.left > 0 && kr_cond_wait(&kr_tasks.ended, &kr_tasks.lock, limit)) {}
    bool all = kr_tasks.left == 0;
    kr_mutex_unlock(lock);
    return all;
}

#endif
