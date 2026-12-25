/* Checks src/runtime/sync.h.
 *
 *   sync_test shared       values with several owners
 *   sync_test lock         locks
 *   sync_test channel      channels
 *   sync_test tasks        tasks, their limit, and threads that end
 *   sync_test changes      tasks while their limit goes up and down
 *   sync_test no_threads   tasks when the system refuses new threads
 *   sync_test waits        many tasks that wait for locks
 *   sync_test panic WHAT   mistakes that have to end the program with a message
 */
#define KR_TASKS 1
#include "kraken_rt.h"
#include "clock.h"
#include <pthread.h>
#include <stdatomic.h>

/* Lets a test pretend that the system refuses new threads. */
static atomic_bool refuse_threads;
static int test_pthread_create(pthread_t* t, const pthread_attr_t* a, void* (*run)(void*), void* arg) {
    return refuse_threads ? EAGAIN : pthread_create(t, a, run, arg);
}
#define pthread_create test_pthread_create
#include "sync.h"
#undef pthread_create

#define CHECK(ok, what)                                                                  \
    do {                                                                                 \
        if (!(ok)) {                                                                     \
            fprintf(stderr, "FAILED: %s (line %d)\n", what, __LINE__);                   \
            exit(1);                                                                     \
        }                                                                                \
    } while (0)

#define THREADS 8

/* Runs `run` on several threads and waits for them. */
static void on_threads(void* (*run)(void*), void* arg) {
    pthread_t threads[THREADS];
    for (int i = 0; i < THREADS; i++) CHECK(pthread_create(&threads[i], NULL, run, arg) == 0, "thread");
    for (int i = 0; i < THREADS; i++) pthread_join(threads[i], NULL);
}

static int64_t ms_since(int64_t start) { return (kr_time_timer_ns() - start) / 1000000; }

/* ---- Shared ---- */

typedef struct Value {
    kr_i128 number; /* the type with the largest alignment */
    KrStr text;
} Value;

static atomic_int values_dropped;

static void value_release(void* v) {
    if (!kr_shared_release(v)) return;
    Value* value = (Value*)v;
    /* Not a fair change while others look at it, so this is only right for the last. */
    value->number++;
    kr_str_drop(&value->text);
    atomic_fetch_add(&values_dropped, 1);
    kr_shared_free(v, sizeof(Value));
}

static void* use_shared(void* arg) {
    for (int i = 0; i < 2000; i++) {
        void* own = kr_shared_keep(arg);
        const Value* v = (const Value*)own;
        CHECK(v->number == 7 && v->text.len == 5 && v->text.ptr[0] == 'h', "the shared value");
        value_release(own);
    }
    value_release(arg);
    return NULL;
}

static void shared(void) {
    for (int round = 0; round < 20; round++) {
        Value* v = (Value*)kr_shared_new(sizeof(Value));
        CHECK((uintptr_t)v % 16u == 0, "alignment");
        v->number = 7;
        v->text = kr_str_from_view(kr_strview_lit("hello", 5));
        for (int i = 1; i < THREADS; i++) kr_shared_keep(v);
        on_threads(use_shared, v);
        CHECK(atomic_load(&values_dropped) == round + 1, "dropped once");
    }
}

/* ---- Locks ---- */

typedef struct Counter {
    KrMutex lock;
    int64_t count;
} Counter;

static void* use_lock(void* arg) {
    Counter* c = (Counter*)arg;
    for (int i = 0; i < 5000; i++) {
        kr_mutex_lock(c->lock);
        c->count++;
        kr_mutex_unlock(c->lock);
    }
    return NULL;
}

static void lock(void) {
    Counter first = {kr_mutex_new(), 0};
    kr_mutex_lock(first.lock);
    kr_mutex_unlock(first.lock);
    Counter moved = first; /* a Kraken value can move in memory */
    memset(&first, 0, sizeof(first));
    on_threads(use_lock, &moved);
    CHECK(moved.count == THREADS * 5000, "every step counts");
    kr_mutex_drop(&moved.lock);
    kr_mutex_drop(&moved.lock);
}

/* ---- Channels ---- */

typedef struct Message {
    int64_t from;
    int64_t number;
    KrStr text;
} Message;

#define MESSAGES 3000
static atomic_int senders_left;
static atomic_llong total;
static atomic_int next_thread;

static void* send_or_take(void* arg) {
    KrChannel* c = (KrChannel*)arg;
    int me = atomic_fetch_add(&next_thread, 1);
    int64_t last[THREADS];
    for (int i = 0; i < THREADS; i++) last[i] = -1;
    Message m;
    if (me % 2 == 0) {
        for (int64_t i = 0; i < MESSAGES; i++) {
            m = (Message){me, i, kr_str_from_view(kr_strview_lit("text", 4))};
            CHECK(kr_channel_send(c, &m, -1) == KR_CHANNEL_OK, "send");
        }
        if (atomic_fetch_sub(&senders_left, 1) == 1) kr_channel_close(c);
    } else {
        while (kr_channel_take(c, &m, -1) == KR_CHANNEL_OK) {
            CHECK(m.number > last[m.from], "one sender's messages stay in order");
            last[m.from] = m.number;
            CHECK(m.text.len == 4 && m.text.ptr[3] == 't', "the message");
            kr_str_drop(&m.text);
            atomic_fetch_add(&total, m.number + 1);
        }
    }
    CHECK(!kr_channel_release(c), "the test still owns it");
    return NULL;
}

static void* send_when_full(void* arg) {
    int v = 1;
    CHECK(kr_channel_send((KrChannel*)arg, &v, -1) == KR_CHANNEL_CLOSED, "closing wakes senders");
    return NULL;
}

static void* take_when_empty(void* arg) {
    int v = 1;
    CHECK(kr_channel_take((KrChannel*)arg, &v, -1) == KR_CHANNEL_CLOSED, "closing wakes receivers");
    return NULL;
}

static void* close_soon(void* arg) {
    kr_time_sleep_ms(50);
    kr_channel_close((KrChannel*)arg);
    return NULL;
}

static void channel_free(KrChannel* c) {
    CHECK(kr_channel_release(c), "the last owner");
    kr_channel_free(c);
}

static void channel(void) {
    int v;
    /* Every way that the values can lie in the ring. */
    for (int room = 1; room < 5; room++) {
        KrChannel* c = kr_channel_new((size_t)room, sizeof(int));
        int in = 0;
        int out = 0;
        for (int start = 0; start < room; start++) {
            for (int len = 0; len <= room; len++) {
                for (int i = 0; i < len; i++, in++) CHECK(kr_channel_send(c, &in, 0) == 0, "send");
                if (len == room) CHECK(kr_channel_send(c, &in, 0) == KR_CHANNEL_TIMED_OUT, "full");
                for (int i = 0; i < len; i++, out++) {
                    CHECK(kr_channel_take(c, &v, 0) == 0 && v == out, "take");
                }
                CHECK(kr_channel_take(c, &v, 0) == KR_CHANNEL_TIMED_OUT, "empty");
            }
            CHECK(kr_channel_send(c, &in, 0) == 0 && kr_channel_take(c, &v, 0) == 0, "move on");
            in++;
            out++;
        }
        channel_free(c);
    }

    /* It grows while values are in it, from every position in the ring. */
    const size_t most[] = {KR_CHANNEL_NO_LIMIT, SIZE_MAX / 2, 100};
    for (size_t k = 0; k < 3; k++) {
        for (int before = 0; before <= 8; before++) {
            KrChannel* c = kr_channel_new(most[k], sizeof(int));
            int in = 0;
            int out = 0;
            for (int i = 0; i < before; i++, in++) CHECK(kr_channel_send(c, &in, 0) == 0, "send");
            for (int i = 0; i < before; i++, out++) CHECK(kr_channel_take(c, &v, 0) == 0 && v == out, "take");
            for (int i = 0; i < 100; i++, in++) CHECK(kr_channel_send(c, &in, 0) == 0, "send");
            CHECK(kr_channel_send(c, &in, 0) == (k == 2 ? KR_CHANNEL_TIMED_OUT : KR_CHANNEL_OK), "limit");
            for (int i = 0; i < 100; i++, out++) CHECK(kr_channel_take(c, &v, 0) == 0 && v == out, "take");
            channel_free(c);
        }
    }

    KrChannel* c = kr_channel_new(2, sizeof(int));
    int64_t start = kr_time_timer_ns();
    CHECK(kr_channel_take(c, &v, 60) == KR_CHANNEL_TIMED_OUT, "take with a limit");
    v = 1;
    CHECK(kr_channel_send(c, &v, 0) == 0, "send");
    v = 2;
    CHECK(kr_channel_send(c, &v, 0) == 0, "send");
    CHECK(kr_channel_send(c, &v, 60) == KR_CHANNEL_TIMED_OUT, "send with a limit");
    CHECK(ms_since(start) >= 119 && ms_since(start) < 10000, "the limits");
    kr_channel_close(c);
    kr_channel_close(c);
    CHECK(kr_channel_send(c, &v, -1) == KR_CHANNEL_CLOSED, "send after closing");
    CHECK(kr_channel_take(c, &v, -1) == 0 && v == 1, "what was left");
    CHECK(kr_channel_take(c, &v, -1) == 0 && v == 2, "what was left");
    CHECK(kr_channel_take(c, &v, -1) == KR_CHANNEL_CLOSED, "nothing left");
    channel_free(c);

    /* Closing while everybody waits. */
    for (int full = 0; full < 2; full++) {
        c = kr_channel_new(1, sizeof(int));
        if (full) CHECK(kr_channel_send(c, &v, 0) == 0, "send");
        pthread_t closer;
        CHECK(pthread_create(&closer, NULL, close_soon, c) == 0, "thread");
        on_threads(full ? send_when_full : take_when_empty, c);
        pthread_join(closer, NULL);
        if (full) CHECK(kr_channel_take(c, &v, 0) == 0, "take");
        channel_free(c);
    }

    /* Values of 0 bytes. */
    c = kr_channel_new(3, 0);
    for (int i = 0; i < 3; i++) CHECK(kr_channel_send(c, NULL, 0) == 0, "send nothing");
    CHECK(kr_channel_send(c, NULL, 0) == KR_CHANNEL_TIMED_OUT, "full");
    CHECK(kr_channel_take(c, NULL, 0) == 0, "take nothing");
    channel_free(c);

    /* Many senders and receivers. */
    for (int k = 0; k < 2; k++) {
        c = kr_channel_new(k == 0 ? 5 : KR_CHANNEL_NO_LIMIT, sizeof(Message));
        atomic_store(&senders_left, THREADS / 2);
        atomic_store(&total, 0);
        atomic_store(&next_thread, 0);
        for (int i = 0; i < THREADS; i++) kr_channel_keep(c);
        on_threads(send_or_take, c);
        int64_t wanted = (int64_t)(THREADS / 2) * MESSAGES * (MESSAGES + 1) / 2;
        CHECK(atomic_load(&total) == wanted, "every message arrives once");
        channel_free(c);
    }
}

/* ---- Tasks ---- */

static atomic_int running;
static atomic_int most_running;
static atomic_int ended;

typedef struct Work {
    KrStr text;
    int depth;
    int ms;
} Work;

static void begin(void) {
    int now = atomic_fetch_add(&running, 1) + 1;
    int most = atomic_load(&most_running);
    while (now > most && !atomic_compare_exchange_weak(&most_running, &most, now)) {}
}

static void end(void) {
    atomic_fetch_sub(&running, 1);
    atomic_fetch_add(&ended, 1);
}

static void work(void* args) {
    Work w;
    memcpy(&w, args, sizeof(w));
    begin();
    CHECK(w.text.len == 11 && w.text.ptr[10] == 'd', "the argument");
    kr_str_drop(&w.text);
    if (w.ms > 0) kr_time_sleep_ms(w.ms);
    if (w.depth > 0) {
        for (int i = 0; i < 2; i++) {
            Work next = {kr_str_from_view(kr_strview_lit("hello world", 11)), w.depth - 1, 0};
            kr_spawn(work, &next, sizeof(next));
        }
    }
    end();
}

static void spawn(int depth, int ms) {
    Work w = {kr_str_from_view(kr_strview_lit("hello world", 11)), depth, ms};
    kr_spawn(work, &w, sizeof(w));
}

/* Ends when this many tasks have run at once. Tasks that only sleep for a while may run
 * one after the other when the computer is busy. */
static void together(void* args) {
    int wanted;
    memcpy(&wanted, args, sizeof(wanted));
    int64_t start = kr_time_timer_ns();
    begin();
    while (atomic_load(&most_running) < wanted) {
        CHECK(ms_since(start) < 60000, "tasks have to run at once");
        kr_time_sleep_ms(1);
    }
    end();
}

/* Starts `n` tasks that all run at once. */
static void spawn_together(int n) {
    atomic_store(&most_running, 0);
    for (int i = 0; i < n; i++) kr_spawn(together, &n, sizeof(n));
}

static atomic_int step;

static void wait_for_step(int wanted) {
    while (atomic_load(&step) < wanted) kr_time_sleep_ms(1);
}

static void end_at_step(void* args) {
    int when;
    memcpy(&when, args, sizeof(when));
    wait_for_step(when);
}

/* Uses more than 4 KB of stack for each level, and touches all of it. */
static KR_NOINLINE int deep(int levels) {
    volatile char part[4096];
    for (size_t i = 0; i < sizeof(part); i += 512) part[i] = 1;
    return levels == 0 ? part[0] : deep(levels - 1) + part[512];
}

static void large_stack(void* args) {
    (void)args;
    CHECK(deep(1400) == 1401, "room for 6 MB on the stack");
    atomic_fetch_add(&ended, 1);
}

/* One of two tasks that need each other. */
static void meet(void* args) {
    KrChannel* c[2];
    memcpy(c, args, sizeof(c));
    int v = 1;
    CHECK(kr_channel_send(c[0], &v, 20000) == KR_CHANNEL_OK, "send");
    CHECK(kr_channel_take(c[1], &v, 20000) == KR_CHANNEL_OK, "the other task has to run too");
}

/* Starts more tasks than can run, one after the other. */
static void start_many(void* args) {
    (void)args;
    for (int i = 0; i < 50; i++) spawn(0, 1);
}

static size_t threads_now(void) {
    pthread_mutex_t* l = kr_tasks_lock();
    size_t n = kr_tasks.threads;
    kr_sys_unlock(l);
    return n;
}

/* How long a thread waits for a task before it ends. */
static void idle_time(int64_t ms) {
    pthread_mutex_t* l = kr_tasks_lock();
    kr_tasks.idle_ms = ms;
    kr_sys_unlock(l);
}

static void tasks(void) {
    CHECK(kr_tasks_wait(-1), "nothing to wait for");
    kr_tasks_limit(4);
    for (int i = 0; i < 3000; i++) spawn(0, 0);
    CHECK(kr_tasks_wait(-1) && atomic_load(&ended) == 3000, "every task ran");
    spawn_together(4);
    for (int i = 0; i < 40; i++) spawn(0, 5);
    CHECK(kr_tasks_wait(-1), "wait");
    CHECK(atomic_load(&most_running) == 4, "as many at once as the limit");
    CHECK(threads_now() <= 4, "no more threads than the limit");

    /* Tasks that start tasks. */
    kr_tasks_limit(64);
    atomic_store(&ended, 0);
    spawn(5, 0);
    CHECK(kr_tasks_wait(-1) && atomic_load(&ended) == 63, "tasks of tasks");

    int64_t start = kr_time_timer_ns();
    int when = 1;
    kr_spawn(end_at_step, &when, sizeof(when));
    CHECK(!kr_tasks_wait(0), "still running");
    CHECK(!kr_tasks_wait(50), "still running after a while");
    CHECK(ms_since(start) >= 50, "it waited");
    atomic_store(&step, 1);
    CHECK(kr_tasks_wait(-1), "ended");
    atomic_store(&ended, 0);
    spawn(0, 100);
    CHECK(kr_tasks_wait(-1) && atomic_load(&ended) == 1, "it waited until the end");

    /* Two tasks in a row never get the same thread, also when just one is waiting. */
    KrChannel* c[2] = {kr_channel_new(1, sizeof(int)), kr_channel_new(1, sizeof(int))};
    KrChannel* other[2] = {c[1], c[0]};
    for (int i = 0; i < 50; i++) {
        kr_tasks_limit(1);
        while (threads_now() != 1) {
            CHECK(ms_since(start) < 60000, "one thread stays");
            kr_time_sleep_ms(1);
        }
        kr_tasks_limit(8);
        kr_spawn(meet, c, sizeof(c));
        kr_spawn(meet, other, sizeof(other));
        CHECK(kr_tasks_wait(-1), "wait");
    }
    channel_free(c[0]);
    channel_free(c[1]);

    /* A task that often waits in `spawn` is no reason to panic. */
    kr_tasks_limit(3);
    atomic_store(&ended, 0);
    kr_spawn(start_many, NULL, 0);
    CHECK(kr_tasks_wait(-1) && atomic_load(&ended) == 50, "a task that starts many");
    kr_tasks_limit(64);

    kr_spawn(large_stack, NULL, 0);
    CHECK(kr_tasks_wait(-1), "wait");

    /* A lower limit ends the threads that are too many. */
    idle_time(600000);
    spawn_together(20);
    CHECK(kr_tasks_wait(-1) && threads_now() >= 20, "many threads");
    kr_tasks_limit(3);
    start = kr_time_timer_ns();
    while (threads_now() > 3) {
        /* Sooner than threads that only have nothing to do. */
        CHECK(ms_since(start) < 60000, "threads above the limit have to end");
        kr_time_sleep_ms(1);
    }
    atomic_store(&most_running, 0);
    for (int i = 0; i < 12; i++) spawn(0, 5);
    CHECK(kr_tasks_wait(-1) && atomic_load(&most_running) <= 3, "the lower limit");

    /* Threads with nothing to do end, and tasks work after that. */
    const int idle_ms = 5;
    idle_time(idle_ms);
    kr_tasks_limit(8);
    spawn_together(8); /* so that every thread sees the new time */
    start = kr_time_timer_ns();
    while (threads_now() > 0) {
        CHECK(ms_since(start) < 20000, "idle threads have to end");
        kr_time_sleep_ms(1);
    }
    /* Give each thread just enough time to be about to end. */
    atomic_store(&ended, 0);
    for (int i = 0; i < 100; i++) {
        spawn(0, 0);
        kr_time_sleep_ms(idle_ms - 1 + i % 3);
    }
    CHECK(kr_tasks_wait(-1) && atomic_load(&ended) == 100, "every task ran");
}

static void* spawn_often(void* arg) {
    (void)arg;
    for (int i = 0; i < 400; i++) spawn(0, 0);
    return NULL;
}

/* The limit goes up and down while many others start tasks. */
static void changes(void) {
    idle_time(1);
    pthread_t threads[THREADS];
    for (int i = 0; i < THREADS; i++) {
        CHECK(pthread_create(&threads[i], NULL, spawn_often, NULL) == 0, "thread");
    }
    uint32_t x = 1;
    while (atomic_load(&ended) < THREADS * 400) {
        x = x * 1103515245u + 12345u;
        kr_tasks_limit(1u + (x >> 16) % 5u);
        if (x >> 28 == 0) kr_time_sleep_ms(2);
    }
    for (int i = 0; i < THREADS; i++) pthread_join(threads[i], NULL);
    CHECK(kr_tasks_wait(-1) && atomic_load(&ended) == THREADS * 400, "every task ran once");
}

static void no_threads(void) {
    kr_tasks_limit(50);
    spawn_together(2);
    while (atomic_load(&most_running) < 2) kr_time_sleep_ms(1);
    refuse_threads = true;
    size_t threads = threads_now();
    for (int i = 0; i < 20; i++) spawn(0, 1);
    CHECK(kr_tasks_wait(-1) && atomic_load(&ended) == 22, "the threads there are do it all");
    CHECK(threads_now() == threads, "no new threads");
    CHECK((size_t)atomic_load(&most_running) <= threads, "one task for each thread");
}

/* ---- Waiting tasks ---- */

static atomic_int here;

static void until(atomic_int* what, int wanted) {
    int64_t start = kr_time_timer_ns();
    while (atomic_load(what) < wanted) {
        CHECK(ms_since(start) < 60000, "this takes too long");
        kr_time_sleep_ms(1);
    }
}

typedef struct Held {
    KrMutex lock;
    int64_t count;
    int inside;
} Held;

static Held held;

/* Keeps the lock while it waits, so it can go on on another thread before it unlocks. */
static void lock_and_wait(void* args) {
    int times;
    memcpy(&times, args, sizeof(times));
    atomic_fetch_add(&here, 1);
    for (int i = 0; i < times; i++) {
        kr_mutex_lock(held.lock);
        CHECK(held.inside++ == 0, "only one at a time");
        held.count++;
        if (i % 2 == 0) kr_task_yield();
        if (i % 50 == 49) kr_task_sleep_ms(1);
        CHECK(held.inside-- == 1, "still only one");
        kr_mutex_unlock(held.lock);
    }
    atomic_fetch_add(&ended, 1);
}

static atomic_bool greedy;

static void lock_all_the_time(void* args) {
    (void)args;
    while (atomic_load(&greedy)) {
        kr_mutex_lock(held.lock);
        for (int i = 0; i < 100; i++) held.count++;
        kr_mutex_unlock(held.lock);
    }
}

static void lock_politely(void* args) {
    (void)args;
    for (int i = 0; i < 50; i++) {
        kr_mutex_lock(held.lock);
        held.count++;
        kr_mutex_unlock(held.lock);
        kr_task_sleep_ms(1);
    }
    atomic_store(&greedy, false);
}

static void spawn_more(void* args) {
    (void)args;
    atomic_fetch_add(&here, 1);
    spawn(0, 0);
}

static void until_all_wait(void* args) {
    (void)args;
    while (atomic_load(&step) < 1) kr_task_sleep_ms(1);
}

static void waits(void) {
    const int n = 3000;
    CHECK((size_t)n > 2 * KR_THREADS_MOST, "if each kept a thread, not all could wait at once");
    kr_tasks_limit((size_t)n + 10);
    held.lock = kr_mutex_new();
    kr_mutex_lock(held.lock);
    int times = 1;
    for (int i = 0; i < n; i++) kr_spawn(lock_and_wait, &times, sizeof(times));
    until(&here, n);
    kr_mutex_unlock(held.lock);
    CHECK(kr_tasks_wait(60000) && held.count == n, "each had the lock once");

    /* Tasks, threads and the main thread, all at once. */
    held.count = 0;
    atomic_store(&ended, 0);
    times = 300;
    for (int i = 0; i < 20; i++) kr_spawn(lock_and_wait, &times, sizeof(times));
    for (int i = 0; i < 4; i++) kr_spawn_os(lock_and_wait, &times, sizeof(times));
    lock_and_wait(&times);
    CHECK(kr_tasks_wait(60000) && atomic_load(&ended) == 25, "nobody is forgotten");
    CHECK(held.count == 25 * 300, "every step counts");

    /* After some time, the one who waits gets it before the one who is faster. */
    for (int i = 0; i < 20; i++) {
        kr_mutex_lock(held.lock);
        held.count = 0;
        times = 1;
        (i % 2 == 0 ? kr_spawn : kr_spawn_os)(lock_and_wait, &times, sizeof(times));
        for (bool waits = false; !waits;) {
            kr_time_sleep_ms(1);
            kr_sys_lock(&held.lock.lock->lock);
            waits = held.lock.lock->first != NULL;
            kr_sys_unlock(&held.lock.lock->lock);
        }
        kr_time_sleep_ms(3);
        kr_mutex_unlock(held.lock);
        kr_mutex_lock(held.lock);
        CHECK(held.count == 1, "the other one was first");
        kr_mutex_unlock(held.lock);
        CHECK(kr_tasks_wait(60000), "wait");
    }

    /* Those who take it all the time do not keep it from the others. */
    atomic_store(&greedy, true);
    for (int i = 0; i < 4; i++) kr_spawn(lock_all_the_time, NULL, 0);
    kr_spawn_os(lock_all_the_time, NULL, 0);
    kr_spawn(lock_politely, NULL, 0);
    CHECK(kr_tasks_wait(60000), "everybody gets the lock");
    kr_mutex_drop(&held.lock);

    /* Tasks that wait in `spawn` keep no threads either. The first one keeps its place, so
     * nobody can go on before it ends. */
    atomic_store(&here, 0);
    atomic_store(&ended, 0);
    atomic_store(&step, 0);
    kr_tasks_limit((size_t)n + 1);
    kr_spawn(until_all_wait, NULL, 0);
    for (int i = 0; i < n; i++) kr_spawn(spawn_more, NULL, 0);
    until(&here, n);
    atomic_store(&step, 1);
    CHECK(kr_tasks_wait(60000) && atomic_load(&ended) == n, "all could start another one");
}

/* ---- Mistakes ---- */

static void start_and_wait(void* args) {
    (void)args;
    begin();
    while (atomic_load(&most_running) < 3) kr_time_sleep_ms(1);
    kr_spawn(start_and_wait, NULL, 0);
    end();
}

static void spawn_at_step_1(void* args) {
    (void)args;
    wait_for_step(1);
    int now = 0;
    kr_spawn(end_at_step, &now, sizeof(now));
}

static void* spawn_outside(void* arg) {
    (void)arg;
    int now = 0;
    kr_spawn(end_at_step, &now, sizeof(now));
    return NULL;
}

/* Until this many tasks have started or wait in `spawn`. */
static void until_left(size_t wanted) {
    for (size_t left = 0; left < wanted;) {
        pthread_mutex_t* l = kr_tasks_lock();
        left = kr_tasks.left;
        kr_sys_unlock(l);
        kr_time_sleep_ms(1);
    }
}

/* Two others wait in `spawn` before the only task that is left does. */
static void behind_others(void) {
    int later = 2;
    kr_tasks_limit(2);
    kr_spawn(spawn_at_step_1, NULL, 0);
    kr_spawn(end_at_step, &later, sizeof(later));
    kr_tasks_limit(1);
    pthread_t t;
    for (size_t i = 0; i < 2; i++) {
        CHECK(pthread_create(&t, NULL, spawn_outside, NULL) == 0, "thread");
        until_left(3 + i);
    }
    atomic_store(&step, 1);
    until_left(5);
    atomic_store(&step, 2); /* now one of the two threads ends */
    kr_tasks_wait(-1);
}

static void wait_in_task(void* args) {
    (void)args;
    kr_tasks_wait(-1);
}

static int endless(int n) {
    volatile char part[1000];
    part[n % 1000] = (char)n;
    return n < 0 ? 0 : endless(n + 1) + part[n % 1000];
}

static void overflow(void* args) {
    (void)args;
    printf("%d", endless(0));
}

static void* unlock_other(void* arg) {
    kr_mutex_unlock(*(KrMutex*)arg);
    return NULL;
}

static void panics(const char* what) {
    KrMutex m = kr_mutex_new();
    pthread_t t;
    if (strcmp(what, "twice") == 0) {
        kr_mutex_lock(m);
        kr_mutex_lock(m);
    } else if (strcmp(what, "other") == 0) {
        kr_mutex_lock(m);
        CHECK(pthread_create(&t, NULL, unlock_other, &m) == 0, "thread");
        pthread_join(t, NULL);
    } else if (strcmp(what, "all") == 0) {
        kr_tasks_limit(3);
        for (int i = 0; i < 3; i++) kr_spawn(start_and_wait, NULL, 0);
        kr_tasks_wait(-1);
    } else if (strcmp(what, "behind") == 0) {
        behind_others();
    } else if (strcmp(what, "wait") == 0) {
        kr_spawn(wait_in_task, NULL, 0);
        kr_tasks_wait(-1);
    } else if (strcmp(what, "none") == 0) {
        refuse_threads = true;
        kr_spawn(wait_in_task, NULL, 0);
    } else if (strcmp(what, "none_os") == 0) {
        refuse_threads = true;
        kr_spawn_os(wait_in_task, NULL, 0);
    } else if (strcmp(what, "stack") == 0) {
        kr_spawn(overflow, NULL, 0);
        kr_tasks_wait(-1);
    } else if (strcmp(what, "in_use") == 0) {
        kr_mutex_lock(m);
        kr_mutex_drop(&m);
    } else if (strcmp(what, "room") == 0) {
        kr_channel_new(0, 1);
    } else if (strcmp(what, "limit") == 0) {
        kr_tasks_limit(0);
    }
}

int main(int argc, char** argv) {
    const char* mode = argc > 1 ? argv[1] : "";
    if (strcmp(mode, "shared") == 0) {
        shared();
    } else if (strcmp(mode, "lock") == 0) {
        lock();
    } else if (strcmp(mode, "channel") == 0) {
        channel();
    } else if (strcmp(mode, "tasks") == 0) {
        tasks();
    } else if (strcmp(mode, "changes") == 0) {
        changes();
    } else if (strcmp(mode, "no_threads") == 0) {
        no_threads();
    } else if (strcmp(mode, "waits") == 0) {
        waits();
    } else if (strcmp(mode, "panic") == 0 && argc > 2) {
        panics(argv[2]);
        fprintf(stderr, "no panic\n");
        return 3;
    } else {
        fprintf(stderr, "unknown mode\n");
        return 2;
    }
    return 0;
}
