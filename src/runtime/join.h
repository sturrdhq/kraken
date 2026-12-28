/* ============================================================================
 * Waiting for the result of a task
 *
 * Part of KRAKEN_SYNC_H. A task and the one that waits for it share a small block with the
 * result. Its first word says how far they are, so they need no lock:
 *
 *   KR_JOIN_RUNS     the task has not ended, and nobody waits yet. The address of the KrTask plus 1 says the same
 *   a KrWait         the task has not ended, and this one waits
 *   KR_JOIN_DONE     the result is in the block
 *   KR_JOIN_CRASHED  there is no result
 *   KR_JOIN_ALONE    nobody will ask for the result
 *
 * The task changes it once, when it ends, and the other side once, when it waits or goes
 * away. Whoever comes second gets the block: it drops the result and frees the memory. This
 * file does not know the type of the result, so the compiler adds the code for both.
 * ============================================================================ */
#ifndef KR_STD_JOIN
#define KR_STD_JOIN

/* A KrWait is never at one of these addresses. */
#define KR_JOIN_RUNS ((uintptr_t)0)
#define KR_JOIN_DONE ((uintptr_t)1)
#define KR_JOIN_CRASHED ((uintptr_t)2)
#define KR_JOIN_ALONE ((uintptr_t)3)

KR_UNUSED static inline bool kr_join_runs(uintptr_t state) {
    return state == KR_JOIN_RUNS || (state > KR_JOIN_ALONE && state % 2u == 1u);
}

/* The start of the block. The result comes after it. */
typedef struct KrJoin {
    atomic_uintptr_t state;
} KrJoin;

KR_UNUSED static KrJoin* kr_join_new(size_t size) {
    KrJoin* j = (KrJoin*)kr_xmalloc(size);
    atomic_init(&j->state, KR_JOIN_RUNS);
    return j;
}

/* The task has ended, with KR_JOIN_DONE or KR_JOIN_CRASHED. Returns true if the block
 * belongs to the task now. If not, it may be gone already. */
KR_UNUSED static bool kr_join_end(KrJoin* j, uintptr_t how) {
    uintptr_t before = atomic_exchange_explicit(&j->state, how, memory_order_acq_rel);
    if (before == KR_JOIN_ALONE) return true;
    if (!kr_join_runs(before)) {
        KrWait* w = (KrWait*)before;
        kr_wait_win(w, 1); /* nobody else can */
        kr_wait_wake(w);
    }
    return false;
}

/* Waits until the task has ended. The block belongs to the caller then. Returns false if
 * the task has crashed, so there is no result. */
KR_UNUSED static bool kr_join_wait(KrJoin* j) {
    uintptr_t now = atomic_load_explicit(&j->state, memory_order_acquire);
    if (kr_join_runs(now)) {
        KrWait w;
        const uintptr_t task = now - now % 2u;
        kr_wait_start(&w);
        if (atomic_compare_exchange_strong_explicit(&j->state, &now, (uintptr_t)&w, memory_order_acq_rel,
                                                    memory_order_acquire)) {
            if (w.task != NULL && task != 0) kr_task_awaits((KrTask*)task);
            kr_wait(&w, KR_TIME_NEVER);
            now = atomic_load_explicit(&j->state, memory_order_acquire);
        } else {
            kr_wait_end(&w);
        }
    }
    return now == KR_JOIN_DONE;
}

/* Nobody will wait for the task. After KR_JOIN_RUNS, the block belongs to the task. If not,
 * it belongs to the caller, and only after KR_JOIN_DONE it has a result. */
KR_UNUSED static uintptr_t kr_join_leave(KrJoin* j) {
    uintptr_t before = atomic_exchange_explicit(&j->state, KR_JOIN_ALONE, memory_order_acq_rel);
    return kr_join_runs(before) ? KR_JOIN_RUNS : before;
}

/* A task has this on its stack while it makes the result, as a variable with
 * `cleanup(kr_join_crash)`. If it comes to that with a block, the task has crashed. */
typedef struct KrJoinTask {
    KrJoin* join; /* or NULL once the result is there */
    size_t size;
} KrJoinTask;

KR_UNUSED static void kr_join_crash(KrJoinTask* t) {
    if (t->join != NULL && kr_join_end(t->join, KR_JOIN_CRASHED)) kr_free(t->join, t->size);
}

#endif
