/* ============================================================================
 * std/sync: shared values, locks and channels
 *
 * Needs KRAKEN_RUNTIME_H with KR_TASKS, clock.h and tasks.h before it.
 *
 * These parts do not know the type of the values. They only move bytes, and the
 * compiler adds the code that drops a value.
 * ============================================================================ */
#ifndef KR_STD_SYNC
#define KR_STD_SYNC

/* ---- Locks ----
 *
 * A lock belongs to the task that locked it, or to the thread if no task did. So a task
 * can wait for something else while it has the lock, and go on on another thread.
 *
 * Whoever unlocks wakes up the one who has waited the longest. Somebody else can still be
 * faster than that one, which saves a lot of time if a lock is often in use. But after
 * 1 ms of waiting, the lock is handed over directly. So nobody waits forever. */

#define KR_LOCK_WAITED ((uintptr_t)2) /* somebody is in the list */
#define KR_LOCK_PATIENCE_NS 1000000

typedef enum KrLockWin {
    KR_LOCK_TRY = 1, /* the lock was free a moment ago */
    KR_LOCK_GIVEN,
} KrLockWin;

typedef struct KrLockWait {
    KrWait wait;
    struct KrLockWait* next;
    uintptr_t who;
    int64_t since;
} KrLockWait;

typedef struct KrLock {
    /* 0 while it is free. While somebody is in the list, it has KR_LOCK_WAITED as well, or
     * the lock was free a moment ago and one is awake to try again. */
    atomic_uintptr_t holder;
    pthread_mutex_t lock; /* for the list */
    KrLockWait* first;
    KrLockWait* last;
} KrLock;

/* Others keep the address of the lock, but a Kraken value can move in memory. So the lock
 * has its own place, and this only points to it. */
typedef struct KrMutex {
    KrLock* lock;
} KrMutex;

KR_UNUSED static KrMutex kr_mutex_new(void) {
    KrMutex m = {(KrLock*)kr_xmalloc(sizeof(KrLock))};
    memset(m.lock, 0, sizeof(*m.lock));
    kr_mutex_start(&m.lock->lock);
    return m;
}

/* Not the same for any two that exist. The last two bits of an address are 0. */
KR_UNUSED static uintptr_t kr_lock_me(void) {
    KrTask* t = kr_task_here();
    return t != NULL ? (uintptr_t)t : (uintptr_t)pthread_self() | 1u;
}

KR_UNUSED KR_NOINLINE static void kr_mutex_lock_slow(KrLock* l, uintptr_t me) {
    if ((atomic_load(&l->holder) & ~KR_LOCK_WAITED) == me) {
        kr_panic("this task waits for a lock that it holds itself");
    }
    KrLockWait w = {.who = me, .since = 0};
    for (;;) {
        kr_sys_lock(&l->lock);
        uintptr_t waited = l->first != NULL ? KR_LOCK_WAITED : 0;
        uintptr_t holder = atomic_load(&l->holder);
        for (;;) {
            bool free = holder == 0;
            uintptr_t next = free ? me | waited : holder | KR_LOCK_WAITED;
            if (!atomic_compare_exchange_weak(&l->holder, &holder, next)) continue;
            if (!free) break;
            kr_sys_unlock(&l->lock);
            return;
        }
        kr_wait_start(&w.wait);
        if (w.since == 0) {
            w.since = kr_time_timer_ns();
            w.next = NULL;
            if (l->first == NULL) l->first = &w;
            else l->last->next = &w;
            l->last = &w;
        } else { /* it has waited before, so it stays the first */
            w.next = l->first;
            if (l->first == NULL) l->last = &w;
            l->first = &w;
        }
        kr_sys_unlock(&l->lock);
        if (kr_wait(&w.wait, KR_TIME_NEVER) == KR_LOCK_GIVEN) return;
    }
}

KR_UNUSED static void kr_mutex_lock(KrMutex m) {
    uintptr_t me = kr_lock_me();
    uintptr_t nobody = 0;
    if (!atomic_compare_exchange_strong(&m.lock->holder, &nobody, me)) {
        kr_mutex_lock_slow(m.lock, me);
    }
}

KR_UNUSED KR_NOINLINE static void kr_mutex_unlock_slow(KrLock* l) {
    kr_sys_lock(&l->lock);
    KrLockWait* w = l->first;
    l->first = w->next;
    uintptr_t waited = l->first != NULL ? KR_LOCK_WAITED : 0;
    bool give = kr_time_timer_ns() - w->since > KR_LOCK_PATIENCE_NS;
    atomic_store(&l->holder, give ? w->who | waited : 0);
    kr_wait_win(&w->wait, give ? KR_LOCK_GIVEN : KR_LOCK_TRY);
    kr_sys_unlock(&l->lock);
    kr_wait_wake(&w->wait);
}

/* Only the task that locked it can do this. */
KR_UNUSED static void kr_mutex_unlock(KrMutex m) {
    uintptr_t me = kr_lock_me();
    uintptr_t holder = me;
    if (atomic_compare_exchange_strong(&m.lock->holder, &holder, 0)) return;
    if (holder != (me | KR_LOCK_WAITED)) kr_panic("could not unlock");
    kr_mutex_unlock_slow(m.lock);
}

/* Nobody may hold the lock. Drop the value that it guards as well. */
KR_UNUSED static void kr_mutex_drop(KrMutex* m) {
    if (m->lock == NULL) return;
    if (atomic_load(&m->lock->holder) != 0) kr_panic("dropped a lock that is still in use");
    pthread_mutex_destroy(&m->lock->lock);
    kr_free(m->lock, sizeof(KrLock));
    m->lock = NULL;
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
    kr_sys_lock(&c->lock);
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
    kr_sys_unlock(&c->lock);
    return result;
}

/* Moves the oldest value out of the channel. After `kr_channel_close` this still
 * gives what is left, and then KR_CHANNEL_CLOSED. */
KR_UNUSED static KrChannelResult kr_channel_take(KrChannel* c, void* value, int64_t timeout_ms) {
    int64_t limit = kr_time_limit(timeout_ms);
    kr_sys_lock(&c->lock);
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
    kr_sys_unlock(&c->lock);
    return result;
}

/* No more values can go in. Everybody who waits stops waiting. */
KR_UNUSED static void kr_channel_close(KrChannel* c) {
    kr_sys_lock(&c->lock);
    c->closed = true;
    pthread_cond_broadcast(&c->filled);
    pthread_cond_broadcast(&c->emptied);
    kr_sys_unlock(&c->lock);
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

#endif
