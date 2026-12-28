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
 * 1 ms of waiting, the lock is handed over directly. So nobody waits forever.
 *
 * Whoever is given the lock runs before the new tasks, see KR_GIVEN. But that takes time from the others. So
 * if nearly everybody has the lock for long, they wait for their turn like all others. */

#define KR_LOCK_WAITED ((uintptr_t)2) /* somebody is in the list */
#define KR_LOCK_PATIENCE_NS 1000000
#define KR_LOCK_SLOW_NS 20000 /* this is long */
#define KR_LOCK_SLOW_MOST 8u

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
    _Atomic int64_t from; /* while somebody is in the list: the holder has had it at least since then */
    unsigned slow;        /* goes up when somebody has had it for long, and down when not */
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
    uintptr_t held_by = atomic_load(&l->holder) & ~KR_LOCK_WAITED;
    if (held_by == me || (held_by != 0 && held_by == (uintptr_t)kr_task_below())) {
        kr_fatal("this task waits for a lock that it holds itself");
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
            if (waited) atomic_store_explicit(&l->from, kr_time_timer_ns(), memory_order_relaxed);
            kr_sys_unlock(&l->lock);
            return;
        }
        int64_t now = kr_time_timer_ns();
        /* Nobody was in the list when the other one got the lock, so that one has not noted when it was. */
        if (!(holder & KR_LOCK_WAITED)) atomic_store_explicit(&l->from, now, memory_order_relaxed);
        kr_wait_start(&w.wait);
        if (w.since == 0) {
            w.since = now;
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
        if (kr_wait(&w.wait, KR_TIME_NEVER) == KR_LOCK_GIVEN) {
            atomic_store_explicit(&l->from, kr_time_timer_ns(), memory_order_relaxed);
            return;
        }
    }
}

/* Takes the lock if it is free. All that matters here is `holder`, and that whoever has the lock sees what the
 * last one did with it. So this only has to be an "acquire", and the unlock a "release". The full order of
 * `atomic_compare_exchange_strong` makes an update cost half as much again on Apple's processors. */
KR_UNUSED static bool kr_mutex_take(KrLock* l, uintptr_t me) {
    uintptr_t nobody = 0;
    return atomic_compare_exchange_strong_explicit(&l->holder, &nobody, me, memory_order_acquire,
                                                   memory_order_relaxed);
}

KR_UNUSED static void kr_mutex_lock(KrMutex m) {
    uintptr_t me = kr_lock_me();
    if (!kr_mutex_take(m.lock, me)) kr_mutex_lock_slow(m.lock, me);
    kr_crash_off(); /* the value could be half changed */
}

/* Returns false if somebody else has it. */
KR_UNUSED static bool kr_mutex_try(KrMutex m) {
    if (!kr_mutex_take(m.lock, kr_lock_me())) return false;
    kr_crash_off();
    return true;
}

KR_UNUSED KR_NOINLINE static void kr_mutex_unlock_slow(KrLock* l) {
    kr_sys_lock(&l->lock);
    KrLockWait* w = l->first;
    l->first = w->next;
    uintptr_t waited = l->first != NULL ? KR_LOCK_WAITED : 0;
    int64_t now = kr_time_timer_ns();
    bool give = now - w->since > KR_LOCK_PATIENCE_NS;
    bool slow = now - atomic_load_explicit(&l->from, memory_order_relaxed) > KR_LOCK_SLOW_NS;
    if (slow && l->slow < KR_LOCK_SLOW_MOST) l->slow++;
    else if (!slow && l->slow > 0) l->slow--;
    atomic_store(&l->holder, give ? w->who | waited : 0);
    kr_wait_win(&w->wait, give ? KR_LOCK_GIVEN : KR_LOCK_TRY);
    bool is_slow = l->slow >= KR_LOCK_SLOW_MOST / 2u;
    kr_sys_unlock(&l->lock);
    KrTask* t = w->wait.task;
    if (is_slow) {
        /* Those that need no lock don't have to wait for each of them. */
        kr_wait_wake_as(&w->wait, KR_YIELDED, NULL);
        return;
    }
    if (give && t != NULL && atomic_load_explicit(&t->hurried, memory_order_relaxed) < KR_TASK_HURRIES) {
        atomic_store_explicit(&t->hurries, true, memory_order_relaxed);
    }
    kr_wait_wake(&w->wait);
}

/* Only the task that locked it can do this. */
KR_UNUSED static void kr_mutex_unlock(KrMutex m) {
    kr_crash_on();
    uintptr_t me = kr_lock_me();
    uintptr_t holder = me;
    if (atomic_compare_exchange_strong_explicit(&m.lock->holder, &holder, 0, memory_order_release,
                                                memory_order_relaxed)) {
        return;
    }
    if (holder != (me | KR_LOCK_WAITED)) kr_fatal("could not unlock");
    kr_mutex_unlock_slow(m.lock);
}

/* Nobody may hold the lock. Drop the value that it guards as well. */
KR_UNUSED static void kr_mutex_drop(KrMutex* m) {
    if (m->lock == NULL) return;
    if (atomic_load(&m->lock->holder) != 0) kr_fatal("dropped a lock that is still in use");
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
    if (size > SIZE_MAX - KR_SHARED_HEAD) kr_fatal("out of memory");
    void* value = (uint8_t*)kr_xmalloc(KR_SHARED_HEAD + size) + KR_SHARED_HEAD;
    atomic_init(kr_shared_count(value), 1u);
    return value;
}

/* Adds an owner. */
KR_UNUSED static void* kr_shared_keep(void* value) {
    /* Whoever calls this is an owner, so the value stays here without more care. */
    size_t before = atomic_fetch_add_explicit(kr_shared_count(value), 1u, memory_order_relaxed);
    if (before > SIZE_MAX / 2u) kr_fatal("too many owners of one shared value");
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
 * number of tasks can use both ends. The values come out in the order they went in, and
 * whoever has waited the longest is the first to go on.
 *
 * With KR_CHANNEL_NO_LIMIT it is never full. Then nothing slows the senders down, so
 * if the receivers cannot keep up, it takes more and more memory.
 *
 * To put a thread to sleep and to wake it costs more than to send many small values. If a
 * thread is faster than the receivers, it would sleep once for each value. So a thread, not a
 * task, sleeps until half of the channel is empty, and then sends many at once. Its value goes
 * in at its turn, only the thread goes on later, and at most KR_CHANNEL_NAP_NS after it began
 * to wait. As soon as a second sender waits, both go on when their value is in. */

#define KR_CHANNEL_NO_LIMIT SIZE_MAX
#if !defined(KR_CHANNEL_NAP_NS) /* a test has its own */
#define KR_CHANNEL_NAP_NS 100000
#endif
#define KR_CHANNEL_NAP_ROOM 8u  /* with less room, half of it is not worth it */
#define KR_CHANNEL_NO_NAPS 32u  /* so many waits do without, after one that was too short */
/* So many looks at the lock, before a thread sleeps there. With 20, eight threads that take small values are
 * so fast that the channel is mostly empty, and then they sleep for each value. */
#define KR_CHANNEL_LOOKS 5

/* One who waits for a channel, or for one of the channels of a `select`. The lock of the
 * channel guards all of it. */
typedef struct KrChannelWait {
    KrWait* wait;
    int won;     /* what the winner gives to `kr_wait_win`, and 1 more after closing */
    void* value; /* where the value comes from or goes to */
    bool listed;
    bool naps;   /* it goes on when half of the channel is empty */
    struct KrChannelWait* next;
    struct KrChannelWait* before;
} KrChannelWait;

typedef struct KrChannelList {
    KrChannelWait* first;
    KrChannelWait* last;
} KrChannelList;

typedef struct KrChannel {
    pthread_mutex_t lock;
    KrChannelList senders; /* they only wait while it is full */
    KrChannelList takers;  /* they only wait while it is empty */
    atomic_size_t senders_left;
    atomic_size_t takers_left;
    atomic_bool one_side_done; /* one side is gone, and does not use this any more */
    size_t most;  /* how many it may hold */
    size_t size;  /* of one value */
    uint8_t* items;
    size_t room;  /* how many fit in `items` now */
    size_t first; /* where the oldest one is */
    size_t len;
    KrWait* napping; /* a sender whose value is in, but that still sleeps */
    unsigned no_naps;
    bool closed;
} KrChannel;

typedef enum KrChannelResult {
    KR_CHANNEL_OK = 0,
    KR_CHANNEL_CLOSED,
    KR_CHANNEL_TIMED_OUT,
} KrChannelResult;

KR_UNUSED KR_KEEPS_CALLER static KrChannel* kr_channel_new(size_t most, size_t size) {
    if (most == 0) kr_panic("a channel needs room for at least one value");
    KrChannel* c = (KrChannel*)kr_xmalloc(sizeof(KrChannel));
    memset(c, 0, sizeof(*c));
    kr_mutex_start(&c->lock);
    atomic_init(&c->senders_left, 1u);
    atomic_init(&c->takers_left, 1u);
    atomic_init(&c->one_side_done, false);
    c->most = most;
    c->size = size;
    return c;
}

/* Makes room for more, with the oldest value at the start. */
KR_UNUSED static void kr_channel_grow(KrChannel* c) {
    size_t room = c->room == 0 ? 8u : c->room <= SIZE_MAX / 2u ? c->room * 2u : SIZE_MAX;
    if (room > c->most) room = c->most;
    if (c->size > 0) {
        if (room > SIZE_MAX / c->size) kr_fatal("out of memory");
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

/* In this part, the caller holds the lock of the channel. If there is somebody to wake up,
 * the caller does that after unlocking. */

KR_UNUSED static void kr_channel_list_add(KrChannelList* list, KrChannelWait* w) {
    w->listed = true;
    w->next = NULL;
    w->before = list->last;
    if (list->last == NULL) list->first = w;
    else list->last->next = w;
    list->last = w;
}

KR_UNUSED static void kr_channel_list_remove(KrChannelList* list, KrChannelWait* w) {
    if (!w->listed) return;
    w->listed = false;
    if (w->before == NULL) list->first = w->next;
    else w->before->next = w->next;
    if (w->next == NULL) list->last = w->before;
    else w->next->before = w->before;
}

/* The first one in the list who still waits, or NULL. Others can be there too: a `select`
 * that another channel or its limit has already ended. */
KR_UNUSED static KrChannelWait* kr_channel_list_win(KrChannelList* list, bool closed) {
    for (KrChannelWait* w; (w = list->first) != NULL;) {
        kr_channel_list_remove(list, w);
        if (kr_wait_win(w->wait, w->won + (closed ? 1 : 0))) return w;
    }
    return NULL;
}

KR_UNUSED static void kr_channel_put(KrChannel* c, const void* value) {
    if (c->len == c->room) kr_channel_grow(c);
    size_t at = c->len < c->room - c->first ? c->first + c->len : c->len - (c->room - c->first);
    if (c->size > 0) memcpy(c->items + at * c->size, value, c->size);
    c->len++;
}

/* One more sender is about to wait, so nobody sleeps longer than until its value is in. Returns one whose value is
 * in already. */
KR_UNUSED static KrWait* kr_channel_end_nap(KrChannel* c) {
    KrWait* napping = c->napping;
    c->napping = NULL;
    if (c->senders.first != NULL) c->senders.first->naps = false;
    return napping;
}

/* Can a send or a take end now? */
KR_UNUSED static bool kr_channel_ready(const KrChannel* c, bool send) {
    return c->closed || (send ? c->len < c->most : c->len > 0);
}

/* Sends or takes. It has to be ready. */
KR_UNUSED static KrChannelResult kr_channel_do(KrChannel* c, bool send, void* value, KrWait** wake) {
    if (send) {
        if (c->closed) return KR_CHANNEL_CLOSED;
        KrChannelWait* taker = kr_channel_list_win(&c->takers, false);
        if (taker == NULL) {
            kr_channel_put(c, value);
        } else {
            if (c->size > 0) memcpy(taker->value, value, c->size);
            *wake = taker->wait;
        }
        return KR_CHANNEL_OK;
    }
    if (c->len == 0) return KR_CHANNEL_CLOSED;
    if (c->size > 0) memcpy(value, c->items + c->first * c->size, c->size);
    c->first = c->first + 1u == c->room ? 0 : c->first + 1u;
    c->len--;
    KrChannelWait* sender = kr_channel_list_win(&c->senders, false);
    if (sender != NULL) {
        kr_channel_put(c, sender->value);
        if (sender->naps) c->napping = sender->wait;
        else *wake = sender->wait;
    } else if (c->napping != NULL && c->len <= c->most / 2u) {
        *wake = c->napping;
        c->napping = NULL;
    }
    return KR_CHANNEL_OK;
}

/* From here on, the caller does not hold it. */

/* Some ten nanoseconds in which the processor does nothing. */
KR_UNUSED static void kr_processor_rest(void) {
#if defined(__x86_64__)
    __builtin_ia32_pause();
#elif defined(__aarch64__)
    __asm__ volatile("isb");
#endif
}

/* Nobody has this lock for longer than it takes to copy a value. So looking a few times is mostly
 * enough, and much cheaper than to sleep. With one processor, whoever has it cannot go on meanwhile. */
KR_UNUSED static void kr_channel_lock(KrChannel* c) {
    for (int i = kr_tasks.processors > 1u ? KR_CHANNEL_LOOKS : 0; i > 0; i--) {
        if (pthread_mutex_trylock(&c->lock) == 0) return;
        for (int k = 0; k < 4; k++) kr_processor_rest();
    }
    kr_sys_lock(&c->lock);
}

/* Only for a thread. Whether it was woken before `limit`. It still has to call `kr_wait` or `kr_wait_end`. */
KR_UNUSED static bool kr_wait_woken(KrWait* w, int64_t limit) {
    kr_sys_lock(&w->lock);
    while (!w->woken && kr_cond_wait(&w->wake, &w->lock, limit)) {
    }
    bool woken = w->woken;
    kr_sys_unlock(&w->lock);
    return woken;
}

/* The caller is in the list with `naps`. Returns whether its value is in and it can go on. */
KR_UNUSED static bool kr_channel_nap(KrChannel* c, KrChannelWait* w) {
    if (kr_wait_woken(w->wait, kr_time_timer_ns() + KR_CHANNEL_NAP_NS)) return false; /* `kr_wait` ends it */
    kr_channel_lock(c);
    bool in = c->napping == w->wait;
    if (in) c->napping = NULL;
    else if (w->listed) c->no_naps = KR_CHANNEL_NO_NAPS;
    w->naps = false;
    kr_sys_unlock(&c->lock);
    if (in) kr_wait_end(w->wait);
    return in;
}

KR_UNUSED static KrChannelResult kr_channel_use(KrChannel* c, bool send, void* value, int64_t timeout_ms) {
    KrChannelList* list = send ? &c->senders : &c->takers;
    kr_channel_lock(c);
    if (kr_channel_ready(c, send)) {
        KrWait* wake = NULL;
        KrChannelResult result = kr_channel_do(c, send, value, &wake);
        kr_sys_unlock(&c->lock);
        if (wake != NULL) kr_wait_wake(wake);
        return result;
    }
    if (timeout_ms == 0) {
        kr_sys_unlock(&c->lock);
        return KR_CHANNEL_TIMED_OUT;
    }
    KrWait wait;
    kr_wait_start(&wait);
    KrChannelWait w = {.wait = &wait, .won = 1, .value = value};
    KrWait* napping = send ? kr_channel_end_nap(c) : NULL;
    if (send && timeout_ms < 0 && wait.task == NULL && c->most >= KR_CHANNEL_NAP_ROOM && napping == NULL &&
        list->first == NULL) {
        if (c->no_naps > 0) c->no_naps--;
        else w.naps = true;
    }
    bool naps = w.naps;
    kr_channel_list_add(list, &w);
    kr_sys_unlock(&c->lock);
    if (napping != NULL) kr_wait_wake(napping);
    if (naps && kr_channel_nap(c, &w)) return KR_CHANNEL_OK;
    int won = kr_wait(&wait, kr_time_limit(timeout_ms));
    if (won != KR_WAIT_TIMED_OUT) return won == 1 ? KR_CHANNEL_OK : KR_CHANNEL_CLOSED;
    kr_sys_lock(&c->lock);
    kr_channel_list_remove(list, &w);
    kr_sys_unlock(&c->lock);
    return KR_CHANNEL_TIMED_OUT;
}

/* Moves the value into the channel. If the result is not KR_CHANNEL_OK, the value
 * still belongs to the caller. */
KR_UNUSED static KrChannelResult kr_channel_send(KrChannel* c, const void* value, int64_t timeout_ms) {
    return kr_channel_use(c, true, (void*)(uintptr_t)value, timeout_ms); /* it only reads it */
}

/* Moves the oldest value out of the channel. After `kr_channel_close` this still
 * gives what is left, and then KR_CHANNEL_CLOSED. */
KR_UNUSED static KrChannelResult kr_channel_take(KrChannel* c, void* value, int64_t timeout_ms) {
    return kr_channel_use(c, false, value, timeout_ms);
}

/* No more values can go in. Everybody who waits stops waiting, and a sender keeps its value. */
KR_UNUSED static void kr_channel_close(KrChannel* c) {
    KrChannelWait* all = NULL;
    kr_sys_lock(&c->lock);
    c->closed = true;
    for (int i = 0; i < 2; i++) {
        KrChannelList* list = i == 0 ? &c->senders : &c->takers;
        for (KrChannelWait* w; (w = kr_channel_list_win(list, true)) != NULL;) {
            w->next = all;
            all = w;
        }
    }
    KrWait* napping = c->napping;
    c->napping = NULL;
    kr_sys_unlock(&c->lock);
    if (napping != NULL) kr_wait_wake(napping);
    while (all != NULL) {
        KrChannelWait* next = all->next; /* it is gone after this */
        kr_wait_wake(all->wait);
        all = next;
    }
}

/* Whether nothing more will come: it is closed, and nothing is left inside. This stays so. */
KR_UNUSED static bool kr_channel_has_ended(KrChannel* c) {
    kr_sys_lock(&c->lock);
    bool ended = c->closed && c->len == 0;
    kr_sys_unlock(&c->lock);
    return ended;
}

/* The two sides of a channel. A new one has one sender and one receiver, and there can be more of
 * both. When the last one of a side goes away, the channel is closed. So nobody waits for a side that
 * is gone.
 *
 * Both sides can go away at the same moment, and each has something to do after that. So the memory
 * belongs to the one that has finished last, and not to the one that sees that both are gone. */

KR_UNUSED static KrChannel* kr_channel_keep_on(KrChannel* c, atomic_size_t* side) {
    size_t before = atomic_fetch_add_explicit(side, 1u, memory_order_relaxed);
    if (before > SIZE_MAX / 2u) kr_fatal("too many owners of one channel");
    return c;
}

/* Returns whether that was the last one. */
KR_UNUSED static bool kr_channel_leave(KrChannel* c, atomic_size_t* side) {
    if (atomic_fetch_sub_explicit(side, 1u, memory_order_acq_rel) != 1u) return false;
    kr_channel_close(c);
    return true;
}

/* Returns whether the other side was done before. */
KR_UNUSED static bool kr_channel_side_done(KrChannel* c) {
    return atomic_exchange_explicit(&c->one_side_done, true, memory_order_acq_rel);
}

/* One more sender. */
KR_UNUSED static KrChannel* kr_channel_keep_sender(KrChannel* c) {
    return kr_channel_keep_on(c, &c->senders_left);
}

/* One more receiver. */
KR_UNUSED static KrChannel* kr_channel_keep_receiver(KrChannel* c) {
    return kr_channel_keep_on(c, &c->takers_left);
}

/* A sender goes away. After the last one, the receivers get what is left, and then
 * KR_CHANNEL_CLOSED. After true, call `kr_channel_free`. */
KR_UNUSED static bool kr_channel_drop_sender(KrChannel* c) {
    return kr_channel_leave(c, &c->senders_left) && kr_channel_side_done(c);
}

/* A receiver goes away. After the last one, every send gets KR_CHANNEL_CLOSED, also those that wait.
 * Then this returns true: take out and drop the values that are still inside, and after that call
 * `kr_channel_receiver_done`. One of them can be a sender of this same channel. */
KR_UNUSED static bool kr_channel_leave_receiver(KrChannel* c) {
    return kr_channel_leave(c, &c->takers_left);
}

/* After true, call `kr_channel_free`. */
KR_UNUSED static bool kr_channel_receiver_done(KrChannel* c) { return kr_channel_side_done(c); }

KR_UNUSED static void kr_channel_free(KrChannel* c) {
    pthread_mutex_destroy(&c->lock);
    if (c->items != NULL) kr_free(c->items, c->room * c->size);
    kr_free(c, sizeof(*c));
}

/* ---- select ----
 *
 * Waits for several channels at once, and does the first send or take that can end. If
 * more than one can, it picks any of them, so none has to wait forever.
 *
 * It is in the lists of all channels at once, but all of these entries share one KrWait.
 * So only one channel can win. It never holds the locks of two channels. */

typedef struct KrCase {
    KrChannel* channel;
    void* value; /* the one to send, or the place for the one it takes */
    bool send;
} KrCase;

typedef struct KrSelectCase {
    KrChannelWait wait;
    size_t turn; /* which case comes at this place of the random order */
} KrSelectCase;

#define KR_SELECT_SMALL 8

KR_UNUSED static void kr_select_shuffle(KrSelectCase* s, size_t n) {
    /* SplitMix64. Each call uses the next `n` numbers. */
    const uint64_t step = 0x9e3779b97f4a7c15u;
    static atomic_uint_least64_t used;
    uint64_t x = atomic_fetch_add_explicit(&used, step * n, memory_order_relaxed);
    for (size_t i = 0; i < n; i++) {
        x += step;
        uint64_t z = (x ^ (x >> 30)) * 0xbf58476d1ce4e5b9u;
        z = (z ^ (z >> 27)) * 0x94d049bb133111ebu;
        size_t k = (size_t)((z ^ (z >> 31)) % (i + 1u));
        s[i].turn = i;
        s[i].turn = s[k].turn;
        s[k].turn = i;
    }
}

KR_UNUSED static int kr_select_in(KrSelectCase* s, KrCase* cases, size_t n, int64_t timeout_ms, KrChannelResult* result) {
    kr_select_shuffle(s, n);
    KrWait* wake = NULL;
    for (size_t k = 0; k < n; k++) {
        KrCase* a = &cases[s[k].turn];
        kr_sys_lock(&a->channel->lock);
        bool ready = kr_channel_ready(a->channel, a->send);
        if (ready) *result = kr_channel_do(a->channel, a->send, a->value, &wake);
        kr_sys_unlock(&a->channel->lock);
        if (!ready) continue;
        if (wake != NULL) kr_wait_wake(wake);
        return (int)s[k].turn;
    }
    *result = KR_CHANNEL_TIMED_OUT;
    if (timeout_ms == 0) return -1;

    KrWait wait;
    kr_wait_start(&wait);
    int chosen = -1;
    bool someone_won = false;
    size_t listed = 0;
    while (listed < n && chosen < 0 && !someone_won) {
        size_t i = s[listed].turn;
        KrCase* a = &cases[i];
        KrChannelWait* w = &s[listed].wait;
        KrWait* napping = NULL;
        kr_sys_lock(&a->channel->lock);
        if (!kr_channel_ready(a->channel, a->send)) {
            if (a->send) napping = kr_channel_end_nap(a->channel);
            *w = (KrChannelWait){.wait = &wait, .won = 2 + 2 * (int)i, .value = a->value};
            kr_channel_list_add(a->send ? &a->channel->senders : &a->channel->takers, w);
            listed++;
        } else if (kr_wait_win(&wait, 1)) {
            /* It has become ready since the first look. */
            *result = kr_channel_do(a->channel, a->send, a->value, &wake);
            chosen = (int)i;
        } else {
            someone_won = true;
        }
        kr_sys_unlock(&a->channel->lock);
        if (napping != NULL) kr_wait_wake(napping);
    }
    if (chosen >= 0) {
        kr_wait_end(&wait);
        if (wake != NULL) kr_wait_wake(wake);
    } else {
        int won = kr_wait(&wait, kr_time_limit(timeout_ms));
        if (won != KR_WAIT_TIMED_OUT) {
            chosen = (won - 2) / 2;
            *result = won % 2 == 0 ? KR_CHANNEL_OK : KR_CHANNEL_CLOSED;
        }
    }
    for (size_t k = 0; k < listed; k++) {
        KrCase* a = &cases[s[k].turn];
        kr_sys_lock(&a->channel->lock);
        kr_channel_list_remove(a->send ? &a->channel->senders : &a->channel->takers, &s[k].wait);
        kr_sys_unlock(&a->channel->lock);
    }
    return chosen;
}

/* Returns which case it was, or -1 if the time is over. With 0 ms it does not wait, and
 * with less than 0 there is no limit. A closed channel is also ready, and then `result`
 * is KR_CHANNEL_CLOSED. Only if it is KR_CHANNEL_OK, a value has moved, and only that of
 * this case. The same channel can be there more than once. */
KR_UNUSED KR_KEEPS_CALLER static int kr_select(KrCase* cases, size_t n, int64_t timeout_ms, KrChannelResult* result) {
    if (n == 0 && timeout_ms < 0) kr_panic("a `select` without channels would wait forever");
    if (n > INT32_MAX / 4) kr_fatal("out of memory");
    KrSelectCase small[KR_SELECT_SMALL];
    size_t size = n * sizeof(KrSelectCase);
    KrSelectCase* s = n <= KR_SELECT_SMALL ? small : (KrSelectCase*)kr_xmalloc(size);
    int chosen = kr_select_in(s, cases, n, timeout_ms, result);
    if (s != small) kr_free(s, size);
    return chosen;
}

#endif
