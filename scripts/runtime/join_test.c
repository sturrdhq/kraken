/* Checks src/runtime/join.h. It needs `-fexceptions`.
 *
 *   join_test each       every order of ending, crashing, waiting and leaving
 *   join_test memory     the block is freed in each of these orders
 *   join_test many SEED  many tasks that wait for each other, end, crash and leave by chance
 *   join_test race N     a task ends in the moment in which somebody waits or leaves, N times
 *   join_test cost N     N tasks with a number as the result, for measuring
 *
 * Each result owns some memory. In the end, none may be left, and none may be freed twice.
 */
#define KR_TASKS 1
#define KR_CLEANS_UP 1
#include "kraken_rt.h"
#include "clock.h"
#include "sync.h"
#include <sys/resource.h>

#define CHECK(ok, what)                                                                  \
    do {                                                                                 \
        if (!(ok)) {                                                                     \
            fprintf(stderr, "FAILED: %s (line %d)\n", what, __LINE__);                   \
            _exit(1);                                                                    \
        }                                                                                \
    } while (0)

/* ---- A result, and what the compiler writes for `sync.spawn` ---- */

static atomic_long alive;   /* results and arguments that are not closed yet */
static atomic_long crashes; /* tasks that should have crashed */

typedef struct Text {
    int64_t* memory;
    int64_t number;
    int64_t more[3]; /* so it needs several words */
} Text;

static Text text_new(int64_t number) {
    Text t = {(int64_t*)kr_xmalloc(sizeof(int64_t)), number, {number, number, number}};
    *t.memory = number;
    atomic_fetch_add(&alive, 1);
    return t;
}

static void text_close(Text* t) {
    if (t->memory == NULL) return;
    CHECK(*t->memory == t->number && t->more[2] == t->number, "a result is not what it was");
    *t->memory = -1;
    kr_free(t->memory, sizeof(int64_t));
    t->memory = NULL;
    atomic_fetch_sub(&alive, 1);
}

/* What a task does before it gives its result. */
typedef struct Work {
    int64_t number;
    int32_t sleep_ms;
    int32_t yields;
    bool crashes;
    struct Join* waits_for; /* or NULL */
} Work;

typedef struct Join {
    KrJoin join;
    Text result;
} Join;

typedef struct Args {
    Join* join;
    Work work;
    Text arg;
} Args;

static Text wait_for(Join* j);

static volatile size_t nine = 9;

KR_NOINLINE static Text work_do(Work w, Text arg_in) {
    __attribute__((cleanup(text_close))) Text arg = arg_in;
    int64_t sum = arg.number;
    if (w.sleep_ms > 0) kr_task_sleep_ms(w.sleep_ms);
    for (int i = 0; i < w.yields; i++) kr_task_yield();
    if (w.waits_for != NULL) {
        __attribute__((cleanup(text_close))) Text other = wait_for(w.waits_for);
        CHECK(other.number >= 0, "a result that nobody made");
    }
    if (w.crashes) kr_panic_oob(nine, 3, NULL);
    return text_new(sum);
}

static void tramp(void* raw) {
    Args a;
    memcpy(&a, raw, sizeof(a));
    __attribute__((cleanup(kr_join_crash))) KrJoinTask here = {&a.join->join, sizeof(Join)};
    a.join->result = work_do(a.work, a.arg);
    here.join = NULL;
    if (kr_join_end(&a.join->join, KR_JOIN_DONE)) {
        text_close(&a.join->result);
        kr_free(a.join, sizeof(Join));
    }
}

static Join* start(Work w, bool own_thread) {
    if (w.crashes) atomic_fetch_add(&crashes, 1);
    Args a = {(Join*)kr_join_new(sizeof(Join)), w, text_new(w.number)};
    if (own_thread) kr_spawn_os(tramp, &a, sizeof(a));
    else kr_spawn(tramp, &a, sizeof(a));
    return a.join;
}

/* Like `wait()`, but it can also say that the task has crashed. */
static bool wait_or_none(Join* j, Text* out) {
    bool done = kr_join_wait(&j->join);
    if (done) *out = j->result;
    kr_free(j, sizeof(Join));
    return done;
}

static Text wait_for(Join* j) {
    Text t;
    if (!wait_or_none(j, &t)) kr_panic("the task has crashed, so it has no result");
    return t;
}

static void leave(Join* j) {
    uintptr_t before = kr_join_leave(&j->join);
    if (before == KR_JOIN_RUNS) return;
    if (before == KR_JOIN_DONE) text_close(&j->result);
    kr_free(j, sizeof(Join));
}

static void all_gone(const char* what) {
    kr_tasks_wait(-1);
    if (atomic_load(&alive) != 0) fprintf(stderr, "%s: %ld\n", what, atomic_load(&alive));
    CHECK(atomic_load(&alive) == 0, "something was not closed, or closed twice");
}

/* ---- each ---- */

/* `when`: 0 the other side comes first, 1 the task has ended before, 2 it can be either. */
static void one(int when, bool crashes_too, bool leaves, bool own_thread) {
    Work w = {7, when == 0 ? 20 : 0, 0, crashes_too, NULL};
    Join* j = start(w, own_thread);
    if (when == 1) {
        while (atomic_load(&j->join.state) == KR_JOIN_RUNS) kr_task_sleep_ms(1);
    }
    if (leaves) {
        leave(j);
        return;
    }
    Text t;
    bool done = wait_or_none(j, &t);
    CHECK(done == !crashes_too, "whether the task has crashed");
    if (done) {
        CHECK(t.number == 7, "another result");
        text_close(&t);
    }
}

static void every_order(void* unused) {
    (void)unused;
    for (int i = 0; i < 24; i++) one(i % 3, i / 3 % 2 == 1, i / 6 % 2 == 1, i / 12 == 1);
}

/* It waits for a task that crashes, so it crashes as well. */
static void run_each(void) {
    every_order(NULL);
    all_gone("from the main thread");
    kr_spawn(every_order, NULL, 0);
    all_gone("from a task");
    kr_spawn_os(every_order, NULL, 0);
    all_gone("from a thread");
    Join* first = start((Work){1, 5, 0, true, NULL}, false);
    Join* second = start((Work){2, 0, 0, false, first}, false);
    Join* third = start((Work){3, 0, 0, false, second}, false);
    Text t;
    CHECK(!wait_or_none(third, &t), "a crash goes on to those who wait");
    all_gone("a chain");
}

/* ---- memory ----
 *
 * If one of the orders kept its block, 100 times 1 MB would be too much. AddressSanitizer keeps freed memory
 * for a while, so this is not for it. */

#define BIG ((size_t)1 << 20)

typedef struct BigArgs {
    KrJoin* join;
    int sleep_ms;
    bool crashes;
} BigArgs;

static void big_tramp(void* raw) {
    BigArgs a;
    memcpy(&a, raw, sizeof(a));
    __attribute__((cleanup(kr_join_crash))) KrJoinTask here = {a.join, BIG};
    memset(a.join + 1, 7, BIG - sizeof(KrJoin));
    if (a.sleep_ms > 0) kr_task_sleep_ms(a.sleep_ms);
    if (a.crashes) kr_panic_oob(nine, 3, NULL);
    here.join = NULL;
    if (kr_join_end(a.join, KR_JOIN_DONE)) kr_free(a.join, BIG);
}

static long most_kb(void) {
    struct rusage used;
    getrusage(RUSAGE_SELF, &used);
#if defined(__APPLE__)
    used.ru_maxrss /= 1024;
#endif
    return used.ru_maxrss;
}

static void run_memory(void) {
    long before = most_kb();
    for (int i = 0; i < 100 * 8; i++) {
        bool leaves = i & 1, crashes_too = i & 2, first = i & 4;
        BigArgs a = {kr_join_new(BIG), first ? 0 : 1, crashes_too};
        kr_spawn(big_tramp, &a, sizeof(a));
        if (first) {
            while (atomic_load(&a.join->state) == KR_JOIN_RUNS) sched_yield();
        }
        if (leaves) {
            if (kr_join_leave(a.join) != KR_JOIN_RUNS) kr_free(a.join, BIG);
        } else {
            CHECK(kr_join_wait(a.join) == !crashes_too, "whether the task has crashed");
            kr_free(a.join, BIG);
        }
    }
    kr_tasks_wait(-1);
    CHECK(most_kb() < before + 60 * 1024, "the memory is used again");
}

/* ---- many ---- */

static uint64_t random_next(uint64_t* seed) {
    uint64_t x = (*seed += 0x9e3779b97f4a7c15u);
    x = (x ^ (x >> 30)) * 0xbf58476d1ce4e5b9u;
    x = (x ^ (x >> 27)) * 0x94d049bb133111ebu;
    return x ^ (x >> 31);
}

typedef struct Group {
    uint64_t seed;
    int depth;
} Group;

static void group(void* raw) {
    Group g;
    memcpy(&g, raw, sizeof(g));
    Join* open[16];
    size_t len = 0;
    for (int i = 0; i < 200; i++) {
        uint64_t r = random_next(&g.seed);
        if (len == 16 || (len > 0 && r % 3 == 0)) {
            size_t at = (size_t)(r >> 8) % len;
            Join* j = open[at];
            open[at] = open[--len];
            if (r >> 16 & 1) {
                Text t;
                if (wait_or_none(j, &t)) text_close(&t);
            } else {
                leave(j);
            }
            continue;
        }
        Work w = {(int64_t)(r >> 40), r >> 20 & 15 ? 0 : 1, (int32_t)(r >> 24 & 3), (r >> 28 & 15) == 0, NULL};
        if (len > 0 && (r >> 32 & 3) == 0) w.waits_for = open[--len];
        open[len++] = start(w, (r >> 34 & 63) == 0);
        if (g.depth > 0 && (r >> 36 & 31) == 0) {
            Group next = {r, g.depth - 1};
            kr_spawn(group, &next, sizeof(next));
        }
    }
    while (len > 0) leave(open[--len]);
}

static void run_many(uint64_t seed) {
    for (uint64_t i = 0; i < 24; i++) {
        Group g = {seed * 1000 + i, 2};
        kr_spawn(group, &g, sizeof(g));
    }
    Group g = {seed * 1000 + 99, 2};
    group(&g);
    all_gone("many");
}

/* ---- race ---- */

static void run_race(int64_t n) {
    for (int64_t i = 0; i < n; i++) {
        Join* j = start((Work){i, 0, 0, i % 97 == 0, NULL}, false);
        /* The other side comes a bit later each time. */
        for (volatile int64_t k = 0; k < i % 400 * 4; k++) {}
        if (i % 2 == 0) {
            leave(j);
            continue;
        }
        Text t;
        if (wait_or_none(j, &t)) {
            CHECK(t.number == i, "another result");
            text_close(&t);
        } else {
            CHECK(i % 97 == 0, "a task that has not crashed");
        }
    }
    all_gone("race");
}

/* ---- cost ---- */

typedef struct NumberJoin {
    KrJoin join;
    int64_t result;
} NumberJoin;

typedef struct NumberArgs {
    NumberJoin* join;
    int64_t (*fn)(int64_t);
    int64_t n;
} NumberArgs;

static int64_t number_work(int64_t n) {
    int64_t x = n;
    for (int64_t i = 0; i < 50; i++) x = (x * 31 + i) % 1000003;
    return x;
}

static void number_tramp(void* raw) {
    NumberArgs a;
    memcpy(&a, raw, sizeof(a));
    __attribute__((cleanup(kr_join_crash))) KrJoinTask here = {&a.join->join, sizeof(NumberJoin)};
    a.join->result = a.fn(a.n);
    here.join = NULL;
    if (kr_join_end(&a.join->join, KR_JOIN_DONE)) kr_free(a.join, sizeof(NumberJoin));
}

static void run_cost(int64_t n) {
    NumberJoin** all = kr_xmalloc((size_t)n * sizeof(*all));
    for (int64_t i = 0; i < n; i++) {
        NumberArgs a = {(NumberJoin*)kr_join_new(sizeof(NumberJoin)), number_work, i};
        kr_spawn(number_tramp, &a, sizeof(a));
        all[i] = a.join;
    }
    int64_t total = 0;
    for (int64_t i = 0; i < n; i++) {
        if (kr_join_wait(&all[i]->join)) total += all[i]->result;
        kr_free(all[i], sizeof(NumberJoin));
    }
    kr_free(all, (size_t)n * sizeof(*all));
    printf("%lld\n", (long long)total);
}

int main(int argc, char** argv) {
    const char* what = argc > 1 ? argv[1] : "";
    int64_t n = argc > 2 ? strtoll(argv[2], NULL, 10) : 1;
    if (strcmp(what, "each") == 0) run_each();
    else if (strcmp(what, "memory") == 0) run_memory();
    else if (strcmp(what, "many") == 0) run_many((uint64_t)n);
    else if (strcmp(what, "race") == 0) run_race(n);
    else if (strcmp(what, "cost") == 0) run_cost(n);
    else return 2;
    return 0;
}
