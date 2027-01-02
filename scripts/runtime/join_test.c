/* Checks src/runtime/join.h. It needs `-fexceptions`.
 *
 *   join_test each       every order of ending, crashing, waiting and leaving
 *   join_test memory     the block is freed in each of these orders
 *   join_test many SEED  many tasks that wait for each other, end, crash and leave by chance
 *   join_test race N     a task ends in the moment in which somebody waits or leaves, N times
 *   join_test tree N US  each task calculates for US microseconds, starts two others and waits for them, N deep
 *   join_test old        a task that nobody waits for gets its turn although others are waited for all the time
 *   join_test queue N    one thread puts N tasks into a queue and takes some from both ends, others steal
 *   join_test cost N     N tasks with a number as the result, for measuring
 *
 * Each result owns some memory. In the end, none may be left, and none may be freed twice.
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
    else kr_spawn_join(tramp, &a, sizeof(a), &a.join->join.state);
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
        while (kr_join_runs(atomic_load(&j->join.state))) kr_task_sleep_ms(1);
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

#define MIB ((size_t)1 << 20)
#define BIG MIB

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

static void run_memory(void) {
    size_t before = most_memory();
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
    CHECK(most_memory() < before + 60 * MIB, "the memory is used again");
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
        kr_spawn_join(number_tramp, &a, sizeof(a), &a.join->join.state);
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

/* ---- tree ---- */

static atomic_long with_stack;
static atomic_long most_with_stack;

static NumberJoin* number_start(int64_t (*fn)(int64_t), int64_t n) {
    NumberArgs a = {(NumberJoin*)kr_join_new(sizeof(NumberJoin)), fn, n};
    kr_spawn_join(number_tramp, &a, sizeof(a), &a.join->join.state);
    return a.join;
}

static int64_t number_wait(NumberJoin* j) {
    CHECK(kr_join_wait(&j->join), "no task here crashes");
    int64_t n = j->result;
    kr_free(j, sizeof(NumberJoin));
    return n;
}

/* If the system stops the only worker for long, the watcher lets a second one come. Even if that one runs nothing, it
 * can take half of the queue, and give it back behind the others. So here the watcher does not help. If another worker
 * has a turn all the same, a round does not count, and the test goes on until one worker has done all. */
static _Atomic(KrWorker*) one_worker;
static atomic_bool one_did_all;

static void only_one_worker(void) {
    alarm(100); /* if that never happens */
    kr_tasks_lock();
    kr_tasks.processors = 1;
    kr_tasks_allow();
    atomic_store(&kr_tasks.look_helps, false);
    atomic_store(&kr_tasks.looks, false); /* or it looks once more, and then helps again */
    kr_sys_unlock(&kr_tasks.lock);
}

static void round_starts(void) {
    atomic_store(&one_worker, NULL);
    atomic_store(&one_did_all, true);
}

static void on_this_worker(void) {
    KrWorker* w = kr_worker_here();
    KrWorker* first = NULL;
    if (!atomic_compare_exchange_strong(&one_worker, &first, w) && first != w) atomic_store(&one_did_all, false);
}

static int64_t takes_long(int64_t us);
static int64_t tree_us; /* so long each task calculates */

static int64_t tree(int64_t depth) {
    on_this_worker();
    if (tree_us > 0) takes_long(tree_us);
    long now = atomic_fetch_add(&with_stack, 1) + 1;
    long most = atomic_load(&most_with_stack);
    while (now > most && !atomic_compare_exchange_weak(&most_with_stack, &most, now)) {}
    int64_t n = 1;
    if (depth > 0) {
        NumberJoin* left = number_start(tree, depth - 1);
        NumberJoin* right = number_start(tree, depth - 1);
        n += number_wait(left);
        n += number_wait(right);
    }
    atomic_fetch_sub(&with_stack, 1);
    return n;
}

/* How many have a stack must not depend on the time that each of them needs. */
static void run_tree(int64_t depth, int64_t us) {
    tree_us = us;
    const int64_t all = ((int64_t)2 << depth) - 1;
    for (int i = 0; i < 4; i++) CHECK(number_wait(number_start(tree, depth)) == all, "each task counts once");
    all_gone("tree");
    only_one_worker();
    do {
        round_starts();
        atomic_store(&most_with_stack, 0);
        CHECK(number_wait(number_start(tree, depth)) == all, "each task counts once");
        all_gone("tree");
    } while (!atomic_load(&one_did_all));
    long most = atomic_load(&most_with_stack);
    if (getenv("SHOW") != NULL) fprintf(stderr, "at most %ld of %ld have a stack\n", most, (long)all);
    CHECK(most <= all / 24, "most tasks begin only when somebody waits for them");
}

/* ---- old ---- */

#define OLD_ONES 20

static atomic_int old_began;

static void old_one(void* raw) {
    (void)raw;
    on_this_worker();
    atomic_fetch_add(&old_began, 1);
}

static int64_t takes_long(int64_t us) {
    on_this_worker();
    int64_t end = kr_time_timer_ns() + us * 1000;
    while (kr_time_timer_ns() < end) {}
    return us;
}

/* It starts some that nobody waits for, and then goes on starting others and waiting for them. */
static int64_t always_waits(int64_t us) {
    for (int i = 0; i < OLD_ONES; i++) kr_spawn(old_one, NULL, 0);
    int64_t n = 0;
    while (atomic_load(&old_began) < OLD_ONES && n < 100000) {
        number_wait(number_start(takes_long, us));
        n++;
    }
    return n;
}

static void run_old(void) {
    only_one_worker();
    for (int i = 0; i < 20;) {
        round_starts();
        /* If the others need little time, more of them can go first. */
        const bool is_long = i % 2 == 1;
        atomic_store(&old_began, 0);
        int64_t n = number_wait(number_start(always_waits, is_long ? 200 : 0));
        const char* kind = is_long ? "long" : "short";
        if (getenv("SHOW") != NULL) fprintf(stderr, "%s: %lld began before them\n", kind, (long long)n);
        all_gone("old");
        if (!atomic_load(&one_did_all)) continue;
        CHECK(n <= KR_NEWER_MOST + OLD_ONES * 4, "those that nobody waits for also get their turn");
        i++;
    }
}

/* ---- requests ---- */

#define REQUESTS 100 /* with the two others of each, they fit into the queue of the worker */

static KrWait gates[REQUESTS];
static atomic_int gates_ready;
static bool with_gates;
static int64_t ended[REQUESTS];
static atomic_int ended_len;
static int64_t begun_parts[2][REQUESTS];
static atomic_int begun_parts_len[2];

static int64_t part(int64_t n) {
    const int which = n >= REQUESTS;
    begun_parts[which][atomic_fetch_add(&begun_parts_len[which], 1)] = n % REQUESTS;
    return takes_long(5);
}

/* It starts two others and waits for them. */
static int64_t request(int64_t n) {
    if (with_gates) {
        kr_wait_start(&gates[n]);
        atomic_fetch_add(&gates_ready, 1);
        kr_wait(&gates[n], KR_TIME_NEVER);
    }
    NumberJoin* a = number_start(part, n);
    NumberJoin* b = number_start(part, n + REQUESTS);
    on_this_worker();
    int64_t us = number_wait(a) + number_wait(b);
    ended[atomic_fetch_add(&ended_len, 1)] = n;
    return us;
}

static int64_t starts_requests(int64_t count) {
    NumberJoin* all[REQUESTS];
    for (int64_t i = 0; i < count; i++) all[i] = number_start(request, i);
    if (with_gates) {
        while (atomic_load(&gates_ready) < count) kr_task_sleep_ms(1);
        for (int64_t i = 0; i < count; i++) {
            kr_wait_win(&gates[i], 1);
            kr_wait_wake(&gates[i]);
        }
    } else {
        kr_task_yield();
    }
    int64_t us = 0;
    for (int64_t i = 0; i < count; i++) us += number_wait(all[i]);
    return us;
}

/* How many that came later went before one, at most. */
static int64_t most_overtaken(const int64_t* order) {
    int64_t most = 0;
    for (int i = 0; i < REQUESTS; i++) {
        int64_t later = 0;
        for (int k = 0; k < i; k++) later += order[k] > order[i];
        if (later > most) most = later;
    }
    return most;
}

static void run_requests(void) {
    only_one_worker();
    for (int i = 0; i < 10;) {
        round_starts();
        with_gates = i % 2 == 1;
        atomic_store(&ended_len, 0);
        for (int which = 0; which < 2; which++) atomic_store(&begun_parts_len[which], 0);
        atomic_store(&gates_ready, 0);
        CHECK(number_wait(number_start(starts_requests, REQUESTS)) == REQUESTS * 10, "each of them ends");
        all_gone("requests");
        if (!atomic_load(&one_did_all)) continue;
        const int64_t first = most_overtaken(begun_parts[0]), second = most_overtaken(begun_parts[1]), most = most_overtaken(ended);
        if (getenv("SHOW") != NULL) {
            fprintf(stderr, "%s: overtaken by at most %lld, %lld, %lld\n", with_gates ? "woken" : "new", (long long)first,
                    (long long)second, (long long)most);
        }
        /* The ends are only shown. If a request also has to wait for its second part, it goes behind all that can go on.
         * So if the worker gets slower or faster in the middle, those whose second part has ended by then end before it,
         * which can be a third of all. They still begin in order, and all together take as long as before. */
        const int64_t limit = (int64_t)KR_QUEUE_LAST;
        CHECK(first <= limit && second <= limit, "what requests start begins nearly in the order in which they came");
        i++;
    }
}

/* ---- in order ---- */

#define IN_ORDER 20 /* more than KR_QUEUE_LAST */

static int64_t begun[IN_ORDER];
static atomic_int begun_len;

static int64_t begins(int64_t n) {
    on_this_worker();
    begun[atomic_fetch_add(&begun_len, 1)] = n;
    return n;
}

static int64_t starts_and_waits(int64_t count) {
    NumberJoin* all[IN_ORDER];
    int64_t sum = 0;
    for (int64_t i = 0; i < count; i++) all[i] = number_start(begins, i);
    for (int64_t i = 0; i < count; i++) sum += number_wait(all[i]);
    return sum;
}

/* If a task waits for others in the order in which it has started them, they also begin in that order. */
static void run_in_order(void) {
    only_one_worker();
    for (int i = 0; i < 100;) {
        round_starts();
        atomic_store(&begun_len, 0);
        int64_t sum = number_wait(number_start(starts_and_waits, IN_ORDER));
        CHECK(sum == IN_ORDER * (IN_ORDER - 1) / 2, "each of them ends");
        all_gone("in order");
        if (!atomic_load(&one_did_all)) continue;
        for (int k = 0; k < IN_ORDER; k++) CHECK(begun[k] == k, "they begin in the order in which they were started");
        i++;
    }
}

/* ---- queue ---- */

#define THIEVES 3

static KrQueue shared_queue;
static atomic_bool all_put;
static atomic_uchar* seen; /* how often each of them was taken */
static size_t seen_len;

/* A queue only passes the addresses on, so here they are numbers. */
static void saw(KrTask* t) {
    size_t i = (size_t)(uintptr_t)t / 16u - 1u;
    CHECK(i < seen_len, "it is one that was put in");
    CHECK(atomic_fetch_add(&seen[i], 1) == 0, "nobody else has taken it");
}

static void* steals(void* raw) {
    (void)raw;
    KrQueue* own = (KrQueue*)calloc(1, sizeof(KrQueue));
    CHECK(own != NULL, "memory");
    for (;;) {
        bool last = atomic_load(&all_put);
        KrTask* t = kr_queue_steal(own, &shared_queue);
        if (t == NULL && last) break;
        for (; t != NULL; t = kr_queue_pop(own)) saw(t);
    }
    free(own);
    return NULL;
}

static void run_queue(int64_t n) {
    seen_len = (size_t)n;
    seen = (atomic_uchar*)calloc(seen_len, 1);
    CHECK(seen != NULL, "memory");
    pthread_t thieves[THIEVES];
    for (int i = 0; i < THIEVES; i++) CHECK(pthread_create(&thieves[i], NULL, steals, NULL) == 0, "a thread");
    uint64_t seed = 7;
    size_t taken = 0;
    for (size_t next = 0; next < seen_len;) {
        uint64_t r = random_next(&seed);
        for (size_t i = 0; i < (r >> 8 & 31) && next < seen_len; i++, next++) {
            KrTask* t = (KrTask*)(uintptr_t)((next + 1u) * 16u);
            while (!kr_queue_put(&shared_queue, t)) {
                KrTask* other = kr_queue_pop(&shared_queue);
                if (other != NULL) saw(other); /* if not, the others have just taken all */
            }
        }
        KrTask* wanted = (KrTask*)(uintptr_t)((next - (r >> 16) % 20u % (next + 1u)) * 16u);
        KrTask* t = NULL;
        if (r % 4u == 0) t = kr_queue_pop(&shared_queue);
        else if (r % 4u < 3u && wanted != NULL && kr_queue_take(&shared_queue, wanted)) t = wanted;
        if (t == NULL) continue;
        saw(t);
        taken++;
    }
    for (KrTask* t; (t = kr_queue_pop(&shared_queue)) != NULL;) saw(t);
    atomic_store(&all_put, true);
    for (int i = 0; i < THIEVES; i++) pthread_join(thieves[i], NULL);
    for (size_t i = 0; i < seen_len; i++) CHECK(atomic_load(&seen[i]) == 1, "each one was taken");
    if (getenv("SHOW") != NULL) fprintf(stderr, "%zu of %zu were taken here\n", taken, seen_len);
    free(seen);
}

int main(int argc, char** argv) {
    const char* what = argc > 1 ? argv[1] : "";
    int64_t n = argc > 2 ? strtoll(argv[2], NULL, 10) : 1;
    if (strcmp(what, "each") == 0) run_each();
    else if (strcmp(what, "memory") == 0) run_memory();
    else if (strcmp(what, "many") == 0) run_many((uint64_t)n);
    else if (strcmp(what, "race") == 0) run_race(n);
    else if (strcmp(what, "tree") == 0) run_tree(n, argc > 3 ? strtoll(argv[3], NULL, 10) : 0);
    else if (strcmp(what, "old") == 0) run_old();
    else if (strcmp(what, "requests") == 0) run_requests();
    else if (strcmp(what, "in_order") == 0) run_in_order();
    else if (strcmp(what, "queue") == 0) run_queue(n);
    else if (strcmp(what, "cost") == 0) run_cost(n);
    else return 2;
    return 0;
}
