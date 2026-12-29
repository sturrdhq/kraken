/* Checks src/runtime/crash.h. It needs `-fexceptions`.
 *
 *   crash_test closes     a crash closes what its task owns, the last one first
 *   crash_test catches    `kr_crash_catch`, also one inside another
 *   crash_test moves      cleaning code that waits goes on on other threads
 *   crash_test many       many crashes at once, on tasks and threads, and no memory is lost
 *   crash_test code N     tasks end, and the exit code is what `kr_exit_code(N)` gives
 *   crash_test ends WHAT  crashes that have to end the program
 */
#define KR_TASKS 1
#define KR_CLEANS_UP 1
#include "kraken_rt.h"
#include "clock.h"
#include "sync.h"
#include "most_memory.h"

#define CHECK(ok, what)                                                                  \
    do {                                                                                 \
        if (!(ok)) {                                                                     \
            fprintf(stderr, "FAILED: %s (line %d)\n", what, __LINE__);                   \
            _exit(1);                                                                    \
        }                                                                                \
    } while (0)

/* ---- Something to close ----
 *
 * Each one writes its number into the log when it closes, and owns some memory. */

typedef struct Log {
    int len;
    int closed[4000];
} Log;

typedef struct Thing {
    Log* log;
    int number;
    void* memory;
} Thing;

static void thing_close(Thing* t) {
    if (t->memory == NULL) return;
    if (t->log != NULL) t->log->closed[t->log->len++] = t->number;
    kr_free(t->memory, 100);
    t->memory = NULL;
}

#define OWN(name, log, number) \
    __attribute__((cleanup(thing_close))) Thing name = {log, number, kr_xmalloc(100)}

static volatile size_t nine = 9;

KR_NOINLINE static void crash(void) { kr_panic_oob(nine, 3, NULL); }

KR_NOINLINE static void deep(Log* log, int number) {
    OWN(t, log, number);
    if (number == 0) crash();
    deep(log, number - 1);
    t.number = -1; /* so this is no tail call, and shows if it goes on */
}

static void in_task(void (*run)(void*), void* arg) {
    kr_spawn(run, &arg, sizeof(arg));
    CHECK(kr_tasks_wait(60000), "the task ends");
}

/* ---- closes ---- */

static void crash_with_two(void* arg) {
    Log* log = *(Log**)arg;
    OWN(first, log, 1);
    OWN(second, log, 2);
    { OWN(gone, log, 3); }
    crash();
    log->closed[log->len++] = -1;
}

static void crash_deep(void* arg) { deep(*(Log**)arg, 3000); }

static void end_well(void* arg) {
    OWN(t, *(Log**)arg, 7);
}

/* A task that crashes had the last sender or the last receiver of a channel. */
static void sender_drop(KrChannel** c) {
    if (kr_channel_drop_sender(*c)) kr_channel_free(*c);
}

static void receiver_drop(KrChannel** c) {
    int v;
    if (!kr_channel_leave_receiver(*c)) return;
    while (kr_channel_take(*c, &v, 0) == KR_CHANNEL_OK) {}
    if (kr_channel_receiver_done(*c)) kr_channel_free(*c);
}

static void crash_with_sender(void* arg) {
    __attribute__((cleanup(sender_drop))) KrChannel* c = *(KrChannel**)arg;
    CHECK(kr_channel_send(c, &(int){1}, -1) == KR_CHANNEL_OK, "send");
    kr_task_sleep_ms(20); /* so that somebody waits */
    crash();
}

static void crash_with_receiver(void* arg) {
    __attribute__((cleanup(receiver_drop))) KrChannel* c = *(KrChannel**)arg;
    kr_task_sleep_ms(20);
    crash();
}

static void sides_of_channel(void) {
    int v = 0;
    KrChannel* c = kr_channel_new(1, sizeof(int));
    kr_spawn(crash_with_sender, &c, sizeof(c));
    CHECK(kr_channel_take(c, &v, 60000) == KR_CHANNEL_OK && v == 1, "what it had sent");
    CHECK(kr_channel_take(c, &v, 60000) == KR_CHANNEL_CLOSED, "nobody waits for a task that has crashed");
    receiver_drop(&c);
    c = kr_channel_new(1, sizeof(int));
    kr_spawn(crash_with_receiver, &c, sizeof(c));
    CHECK(kr_channel_send(c, &v, 60000) == KR_CHANNEL_OK, "send");
    CHECK(kr_channel_send(c, &v, 60000) == KR_CHANNEL_CLOSED, "nobody can take it any more");
    sender_drop(&c);
    CHECK(kr_tasks_wait(60000), "both tasks have ended");
}

static void closes(void) {
    static Log log;
    static const int want[] = {3, 2, 1};
    in_task(crash_with_two, &log);
    CHECK(log.len == 3 && memcmp(log.closed, want, sizeof(want)) == 0, "the last one closes first");

    log.len = 0;
    in_task(crash_deep, &log);
    CHECK(log.len == 3001, "every function on the stack");
    for (int i = 0; i <= 3000; i++) CHECK(log.closed[i] == i, "the innermost function first");

    log.len = 0;
    in_task(end_well, &log);
    CHECK(log.len == 1 && log.closed[0] == 7, "other tasks go on");

    log.len = 0;
    Log* p = &log;
    kr_spawn_os(crash_with_two, &p, sizeof(p));
    CHECK(kr_tasks_wait(60000) && log.len == 3, "a thread of its own ends in the same way");

    sides_of_channel();
}

/* ---- catches ---- */

static void crash_inside(void* arg) { deep((Log*)arg, 2); }

static void no_crash(void* arg) { ((Log*)arg)->closed[((Log*)arg)->len++] = 50; }

static void catch_and_crash(void* arg) {
    Log* log = (Log*)arg;
    OWN(t, log, 20);
    CHECK(kr_crash_catch(crash_inside, log), "the inner one crashes");
    CHECK(log->len == 3, "only the inner one is closed");
    crash();
}

/* A crash can also be caught while a lock is held, or while another crash is being cleaned up. */
static void close_and_catch(Log** log) {
    CHECK(kr_crash_catch(crash_inside, *log), "a crash in the cleaning code, but caught");
    (*log)->closed[(*log)->len++] = 30;
}

static void crash_twice(void* arg) {
    __attribute__((cleanup(close_and_catch))) Log* log = (Log*)arg;
    OWN(t, log, 31);
    crash();
}

static void catch_all(void* arg) {
    Log* log = *(Log**)arg;
    for (int round = 0; round < 3; round++) {
        log->len = 0;
        CHECK(!kr_crash_catch(no_crash, log) && log->len == 1, "no crash");
        log->len = 0;
        CHECK(kr_crash_catch(catch_and_crash, log), "the outer one crashes too");
        static const int want[] = {0, 1, 2, 20};
        CHECK(log->len == 4 && memcmp(log->closed, want, sizeof(want)) == 0, "both are closed");

        log->len = 0;
        KrMutex m = kr_mutex_new();
        kr_mutex_lock(m);
        CHECK(kr_crash_catch(crash_inside, log) && log->len == 3, "caught while it holds a lock");
        kr_mutex_unlock(m);
        kr_mutex_drop(&m);

        log->len = 0;
        CHECK(kr_crash_catch(crash_twice, log), "a crash inside the cleaning of another");
        static const int both[] = {31, 0, 1, 2, 30};
        CHECK(log->len == 5 && memcmp(log->closed, both, sizeof(both)) == 0, "the outer one is finished");
    }
    log->len = 0;
    crash_inside(log);
}

static void catches(void) {
    static Log log;
    Log* p = &log;
    in_task(catch_all, &log);
    CHECK(log.len == 3, "the task itself can still crash");
    kr_spawn_os(catch_all, &p, sizeof(p));
    CHECK(kr_tasks_wait(60000) && log.len == 3, "on a thread");
    log.len = 0;
    CHECK(kr_crash_catch(crash_inside, &log) && log.len == 3, "on the main thread");
}

/* ---- moves ---- */

#define MOVES 200

static atomic_int moved;

typedef struct Slow {
    KrChannel* c;
    pthread_t thread;
} Slow;

/* Waits, so other tasks run in between, and this one often goes on on another thread. */
static void slow_close(Slow* s) {
    for (int i = 0; i < 20; i++) {
        int v = i;
        CHECK(kr_channel_send(s->c, &v, -1) == KR_CHANNEL_OK, "send");
        kr_task_sleep_ms(i % 2);
        CHECK(kr_channel_take(s->c, &v, -1) == KR_CHANNEL_OK, "take");
    }
    if (!pthread_equal(s->thread, pthread_self())) atomic_fetch_add(&moved, 1);
}

static void crash_slowly(void* arg) {
    Log log = {0};
    __attribute__((cleanup(slow_close))) Slow a = {*(KrChannel**)arg, pthread_self()};
    OWN(t, &log, 1);
    __attribute__((cleanup(slow_close))) Slow b = {*(KrChannel**)arg, pthread_self()};
    kr_task_sleep_ms(2); /* others start and crash on this thread before this one does */
    deep(&log, 5);
}

/* Others crash while this one has the lock. That is no reason to end the program. */
static void lock_slowly(void* arg) {
    KrMutex m = *(KrMutex*)arg;
    for (int i = 0; i < 20; i++) {
        kr_mutex_lock(m);
        kr_task_sleep_ms(1);
        kr_mutex_unlock(m);
    }
}

static void moves(void) {
    KrChannel* c = kr_channel_new(4, sizeof(int));
    KrMutex m[4];
    for (int i = 0; i < 4; i++) {
        m[i] = kr_mutex_new();
        kr_spawn(lock_slowly, &m[i], sizeof(m[i]));
    }
    for (int i = 0; i < MOVES; i++) kr_spawn(crash_slowly, &c, sizeof(c));
    CHECK(kr_tasks_wait(60000), "all of them end");
    for (int i = 0; i < 4; i++) kr_mutex_drop(&m[i]);
    CHECK(kr_tasks.processors == 1 || atomic_load(&moved) > 0, "some of them have moved");
    CHECK(c->len == 0, "every value was taken again");
    kr_channel_free(c);
}

/* ---- many ---- */

static atomic_int ended;

typedef struct Count {
    int unused;
} Count;

static void count_close(Count* c) {
    (void)c;
    atomic_fetch_add(&ended, 1);
}

static void crash_often(void* arg) {
    __attribute__((cleanup(count_close))) Count c = {0};
    int i = *(int*)arg;
    OWN(t, NULL, i);
    if (i % 3 == 0) return;
    deep(NULL, i % 20);
}

static void many(void) {
#if defined(KR_SANITIZER_ACTIVE)
    const int n = 3000;
#else
    const int n = 60000;
#endif
    /* On a Mac, ThreadSanitizer itself needed up to 32.5 MB more, and AddressSanitizer up to 13 MB, more on a full
     * computer. The other builds need less than 1 MB more, so they find memory that is lost. */
#if defined(KR_TASKS_TSAN)
    const size_t more = (size_t)80 << 20;
#elif defined(KR_SANITIZER_ACTIVE)
    const size_t more = (size_t)40 << 20;
#else
    const size_t more = (size_t)20 << 20;
#endif
    kr_tasks_limit(100);
    size_t before = 0;
    for (int round = 0; round < 3; round++) {
        for (int i = 0; i < n; i++) (i % 100 == 0 ? kr_spawn_os : kr_spawn)(crash_often, &i, sizeof(i));
        CHECK(kr_tasks_wait(120000), "all of them end");
        CHECK(atomic_exchange(&ended, 0) == n, "each one has cleaned up");
        const size_t most = most_memory();
        if (round == 0) before = most;
        if (most >= before + more) fprintf(stderr, "%zu MB more in round %d\n", (most - before) >> 20, round);
        CHECK(most < before + more, "the memory is used again");
    }
}

/* ---- ends ---- */

static void say_closed(int* unused) {
    (void)unused;
    CHECK(write(STDOUT_FILENO, "closed\n", 7) == 7, "write");
}

/* The second crash ends the program at once, so it closes nothing more. */
static void crash_in_close(Thing* t) {
    __attribute__((cleanup(say_closed))) int inner = 0;
    thing_close(t);
    crash();
    inner++;
}

static void end_in(const char* what);

static void end_in_task(void* arg) { end_in(*(char**)arg); }

static void end_in(const char* what) {
    if (strcmp(what, "lock") == 0) {
        KrMutex m = kr_mutex_new();
        KrMutex other = kr_mutex_new();
        kr_mutex_lock(m);
        kr_mutex_lock(other);
        kr_mutex_unlock(other);
        crash();
    } else if (strcmp(what, "off") == 0) {
        kr_crash_off();
        kr_crash_off();
        kr_crash_on();
        crash();
    } else if (strcmp(what, "close") == 0) {
        __attribute__((cleanup(crash_in_close))) Thing t = {NULL, 1, kr_xmalloc(100)};
        crash();
    } else if (strcmp(what, "fatal") == 0) {
        kr_fatal("the end");
    }
}

static void ends(const char* what) {
    if (strcmp(what, "main") == 0) crash();
    kr_spawn(end_in_task, &what, sizeof(what));
    kr_tasks_wait(60000);
    printf("still here\n");
}

int main(int argc, char** argv) {
    const char* mode = argc > 1 ? argv[1] : "";
    if (strcmp(mode, "closes") == 0) closes();
    else if (strcmp(mode, "catches") == 0) catches();
    else if (strcmp(mode, "moves") == 0) moves();
    else if (strcmp(mode, "many") == 0) many();
    else if (strcmp(mode, "code") == 0 && argc > 2) {
        static Log log;
        in_task(end_well, &log);
        CHECK(kr_exit_code(atoi(argv[2])) == atoi(argv[2]), "no crash, no other code");
        in_task(crash_with_two, &log);
        return kr_exit_code(atoi(argv[2]));
    } else if (strcmp(mode, "ends") == 0 && argc > 2) {
        ends(argv[2]);
    } else {
        fprintf(stderr, "unknown mode\n");
        return 2;
    }
    CHECK(kr_exit_code(0) == 1 && kr_exit_code(5) == 5, "the exit code");
    return 0;
}
