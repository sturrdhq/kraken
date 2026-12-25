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

/* ---- Locks ---- */

/* The system's lock may not move in memory, but a Kraken value can. So the lock has
 * its own place, and this only points to it.
 *
 * It belongs to the thread that locked it. So between locking and unlocking, a task may
 * wait for another lock or a channel, but may not call `kr_wait` or `kr_task_yield`. */
typedef struct KrMutex {
    pthread_mutex_t* lock;
} KrMutex;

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

#endif
