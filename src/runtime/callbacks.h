/* ============================================================================
 * C calls functions of Kraken
 *
 * Part of KRAKEN_SYNC_H, after tasks.h and before sync.h.
 *
 * The C code below the function belongs to one thread: its locks and `errno` do, and it does not
 * expect to go on in another one. So a task that waits in such a function keeps its thread. For
 * that, the worker forgets its task until C is done. Then a wait looks like one of a thread that
 * has no tasks. Before it, the worker lets one more run in its place.
 * ============================================================================ */
#ifndef KR_STD_CALLBACKS
#define KR_STD_CALLBACKS

#if defined(KR_CALLED_BY_C)

/* From here on, the task keeps its thread. It can already be like that. */
KR_CRASH_LINK KR_NO_THREAD_CHECK KrHeld kr_c_hold(void) {
    KrWorker* w = *kr_worker_place();
    if (w == NULL || w->now == NULL) return (KrHeld){NULL, NULL};
    KrHeld held = {w, w->now};
    w->below = w->now;
    w->now = NULL;
    return held;
}

KR_CRASH_LINK KR_NO_THREAD_CHECK void kr_c_let_go(KrHeld held) {
    if (held.task == NULL) return;
    KrWorker* w = (KrWorker*)held.worker;
    w->now = (KrTask*)held.task;
    w->below = NULL;
}

#if defined(KR_CLOSURE_C_FREES)
static void kr_closures_wait(void); /* in closures.h */
#else
#define kr_closures_wait() ((void)0)
#endif

/* A wait is about to begin. If it keeps the thread of a task, one more worker may be awake, as if the
 * watcher had marked this one as stuck. But that would only see it after 10 ms or 20 ms. The mark goes
 * when the task stops. */
KR_UNUSED static void kr_c_keeps_thread(void) {
    kr_closures_wait();
    KrWorker* w = *kr_worker_place();
    if (w == NULL || w->below == NULL || atomic_load(&w->stuck)) return;
    kr_sys_lock(&kr_tasks.lock);
    if (!atomic_exchange(&w->stuck, true)) {
        kr_tasks.stuck++;
        kr_tasks_allow();
        if (kr_tasks_need_worker() && kr_tasks_ready() > 0) kr_tasks_add_worker();
    }
    kr_sys_unlock(&kr_tasks.lock);
}

/* A panic ends the whole program. Says so if that is only because C has called this function: while a
 * task keeps its thread, `kr_crash` can't see that it is a task. If it holds a lock, that is the reason. */
KR_COLD KR_NOINLINE static void kr_c_says_why(const KrCrashes* here) {
    KrTask* t = kr_task_below();
    if (t == NULL || here->off > 0 || t->crashes.off > 0) return;
    fputs("C called this function, so the whole program ends\n", stderr);
}

/* So many tasks wait in a function that C has called. */
static atomic_size_t kr_c_waits;

#define KR_C_WAIT_SAY_MS 1000

/* A wait begins that can keep the thread of a task. If all threads are kept like that, no other task
 * can run. Something else can still end one of the waits, such as the main thread, so the program
 * goes on. But it says why it stands still. The caller holds the lock of `w`. */
KR_UNUSED static void kr_c_wait_starts(KrWait* w, int64_t limit) {
    static atomic_flag said = ATOMIC_FLAG_INIT;
    if (kr_task_below() == NULL) return;
    if (atomic_fetch_add(&kr_c_waits, 1u) + 1u < KR_THREADS_MOST) return;
    int64_t until = kr_time_limit(KR_C_WAIT_SAY_MS);
    if (limit < until) return;
    while (!w->woken && kr_cond_wait(&w->wake, &w->lock, until)) {}
    bool is_full = !w->woken && atomic_load(&kr_c_waits) >= KR_THREADS_MOST && kr_tasks_ready() > 0;
    if (!is_full || atomic_flag_test_and_set(&said)) return;
    fprintf(stderr, "kraken: %zu tasks wait in functions that C has called. Each keeps a thread, and there can be no more, so the other tasks have to wait\n", KR_THREADS_MOST);
}

KR_UNUSED static void kr_c_wait_ends(void) {
    if (kr_task_below() != NULL) atomic_fetch_sub(&kr_c_waits, 1u);
}

#endif

#endif
