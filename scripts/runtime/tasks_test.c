/* Checks src/runtime/tasks.h.
 *
 *   tasks_test moves       tasks that go on on another thread
 *   tasks_test registers   what a function keeps while it waits
 *   tasks_test many        10,000 tasks that wait at once
 *   tasks_test storm       many short tasks that start others, and lose none
 *   tasks_test wakes       a task that comes just when the last worker goes to sleep
 *   tasks_test blocked     tasks that keep all threads
 *   tasks_test full        many tasks that wait in `spawn`
 *   tasks_test places      starts and ends when only a few tasks may live
 *   tasks_test lowered     a limit that gets lower just when a task starts or ends
 *   tasks_test limits      waits that end by themselves, and waits that others end
 *   tasks_test os_threads  tasks with a thread of their own
 *   tasks_test memory      stacks give back what they do not need
 *   tasks_test parked      the program ends while tasks wait
 *   tasks_test running     the program ends while tasks run
 *   tasks_test turns       tasks that take turns do not keep the watcher busy
 *   tasks_test quiet       nothing runs while all tasks wait
 *   tasks_test order       tasks that have begun go on before new ones start, but nobody waits forever
 *   tasks_test put_back    when a worker has to sleep, its tasks and the shared ones keep their order
 *   tasks_test stolen      whatever a worker takes from another one does not wait beside a free processor
 *   tasks_test news        whoever has got news goes before those that yield, and nobody waits forever
 *   tasks_test reuse       a new task gets the stack of one that has just been woken up
 *   tasks_test visitors    a server that stops waits only for what belongs to its visitors
 *   tasks_test race        a mistake that ThreadSanitizer has to find
 *   tasks_test leak        a mistake that LeakSanitizer has to find
 *   tasks_test panic WHAT  mistakes that have to end the program with a message
 */
#define KR_TASKS 1
#include "kraken_rt.h"
#include "clock.h"
#include <pthread.h>
#include <sched.h>
#include <stdatomic.h>
#include <unwind.h>

/* Counts how often a thread wakes up the watcher. */
static atomic_int signals;
#define pthread_cond_signal(c) \
    (atomic_fetch_add(&signals, (void*)(c) == (void*)&kr_tasks.look), pthread_cond_signal(c))

/* Whoever comes to this place in tasks.h first stops there until `may_go_on`. */
static atomic_int pause_at;
static atomic_bool is_paused;
static atomic_bool may_go_on;

static void place_pause(int where) {
    int wanted = where;
    if (atomic_load(&pause_at) != where || !atomic_compare_exchange_strong(&pause_at, &wanted, 0)) return;
    atomic_store(&is_paused, true);
    while (!atomic_load(&may_go_on)) sched_yield();
}
#define KR_PLACE_PAUSE(where) place_pause(where)

#include "sync.h"
#include <sys/resource.h>
#if defined(__APPLE__)
#include <mach/mach.h>
#endif

#define CHECK(ok, what)                                                                  \
    do {                                                                                 \
        if (!(ok)) {                                                                     \
            fprintf(stderr, "FAILED: %s (line %d)\n", what, __LINE__);                   \
            exit(1);                                                                     \
        }                                                                                \
    } while (0)

/* The sanitizers make everything slower and use more memory. */
#if defined(KR_SANITIZER_ACTIVE)
#define SLOW 1
#else
#define SLOW 0
#endif

/* For what always ends, unless something is stuck. On a very busy computer, a minute was too
 * short for that. */
#define STUCK_MS 300000

static atomic_int ended;
static atomic_int arrived;

static int64_t ms_since(int64_t start) { return (kr_time_timer_ns() - start) / 1000000; }

static void wait_for(atomic_int* what, int wanted) {
    int64_t start = kr_time_timer_ns();
    while (atomic_load(what) < wanted) {
        CHECK(ms_since(start) < STUCK_MS, "this takes too long");
        kr_time_sleep_ms(1);
    }
}

static void all_end(int wanted) {
    CHECK(kr_tasks_wait(STUCK_MS), "every task ends");
    CHECK(atomic_load(&ended) == wanted, "every task ran once");
    atomic_store(&ended, 0);
}

/* ---- A gate: tasks wait until somebody opens it ---- */

typedef struct Gate {
    pthread_mutex_t lock;
    KrWait** waits;
    size_t len;
    bool open;
} Gate;

static Gate gate = {.lock = PTHREAD_MUTEX_INITIALIZER};

static void gate_wait(void) {
    KrWait w;
    kr_wait_start(&w);
    kr_sys_lock(&gate.lock);
    gate.waits = (KrWait**)kr_xrealloc(gate.waits, gate.len * sizeof(KrWait*), (gate.len + 1) * sizeof(KrWait*));
    gate.waits[gate.len++] = &w;
    kr_sys_unlock(&gate.lock);
    atomic_fetch_add(&arrived, 1);
    CHECK(kr_wait(&w, KR_TIME_NEVER) == 7, "what the winner gave");
}

static void gate_open(void) {
    kr_sys_lock(&gate.lock);
    for (size_t i = 0; i < gate.len; i++) {
        KrWait* w = gate.waits[i];
        CHECK(kr_wait_win(w, 7), "nobody else has won");
        CHECK(!kr_wait_win(w, 8), "only one can win");
        kr_wait_wake(w);
    }
    kr_free(gate.waits, gate.len * sizeof(KrWait*));
    gate.waits = NULL;
    gate.len = 0;
    kr_sys_unlock(&gate.lock);
    atomic_store(&arrived, 0);
}

/* ---- Moving ---- */

/* Asks each time, because the compiler cannot know what this points to. */
static int* where_errno_is(void) { return &errno; }
static int* (*volatile ask_errno)(void) = where_errno_is;
/* Linux promises the compiler that this never changes in a function. */
static pthread_t (*volatile ask_thread)(void) = pthread_self;
#if defined(KR_SMALL_MAX) /* the own allocator */
static KrAllocState* where_blocks_are(void) { return &kr_tls; }
static KrAllocState* (*volatile ask_blocks)(void) = where_blocks_are;
#define RIGHT_BLOCKS() (kr_tls_here() == ask_blocks())
#else
#define RIGHT_BLOCKS() true
#endif

/* For ThreadSanitizer, two tasks on one thread are two threads that change the same
 * `errno`. That is no mistake, so it should not look here. */
#if defined(KR_TASKS_TSAN)
KR_HANDOVER static void set_errno(int v) { errno = v; }
#else
#define set_errno(v) (errno = (v))
#endif

static atomic_int moves;

/* It is important that all of this is in one function. */
static KR_NOINLINE void move(void* args) {
    int id;
    memcpy(&id, args, sizeof(id));
    char* kept = (char*)kr_xmalloc(40);
    memset(kept, id, 40);
    for (int i = 0; i < 300; i++) {
        pthread_t before = ask_thread();
        set_errno(1000 + id);
        CHECK(errno == 1000 + id && &errno == ask_errno(), "errno before");
        char* block = (char*)kr_xmalloc(40);
        CHECK(block != kept, "a new block");
        memset(block, id + 1, 40);
        CHECK(RIGHT_BLOCKS(), "the blocks before");

        kr_task_yield();

        CHECK(&errno == ask_errno(), "errno of the thread that runs this now");
        CHECK(RIGHT_BLOCKS(), "the blocks of the thread that runs this now");
        set_errno(2000 + id);
        CHECK(errno == 2000 + id, "errno after");
        char* other = (char*)kr_xmalloc(40);
        CHECK(other != kept && other != block, "a new block after");
        memset(other, id + 2, 40);
        CHECK(block[0] == (char)(id + 1) && block[39] == (char)(id + 1), "nobody else used it");
        kr_free(block, 40);
        kr_free(kept, 40);
        kept = other;
        id++;
        if (kr_task_here() == NULL) CHECK(false, "this is a task");
        if (!pthread_equal(before, ask_thread())) atomic_fetch_add(&moves, 1);
    }
    kr_free(kept, 40);
    atomic_fetch_add(&ended, 1);
}

static void moving(void) {
    int64_t start = kr_time_timer_ns();
    do {
        for (int i = 0; i < 64; i++) kr_spawn(move, &i, sizeof(i));
        all_end(64);
        CHECK(ms_since(start) < STUCK_MS, "tasks have to move");
    } while (atomic_load(&moves) < 100);
}

/* ---- Registers ---- */

/* The compiler may use an instruction that needs a stack that is a multiple of 16. */
static KR_NOINLINE uintptr_t stack_place(void) {
    _Alignas(16) char part[16];
    char* p = part;
    __asm__ volatile("" : "+r"(p) : : "memory");
    return (uintptr_t)p;
}

typedef struct Large {
    kr_i128 number;
    uint8_t bytes[100];
} Large;

static KR_NOINLINE void keeps(void* args) {
    CHECK((uintptr_t)args % 16 == 0, "room for any type");
    CHECK(stack_place() % 16 == 0, "the stack is a multiple of 16");
    Large l;
    memcpy(&l, args, sizeof(l));
    uint64_t seed = (uint64_t)l.number;
    /* More than there are registers that a function has to keep. */
    uint64_t a[12];
    double d[12];
    for (int i = 0; i < 12; i++) {
        a[i] = seed + (uint64_t)i;
        d[i] = (double)seed + i;
    }
    for (int round = 0; round < 200; round++) {
        uint64_t a0 = a[0], a1 = a[1], a2 = a[2], a3 = a[3], a4 = a[4], a5 = a[5];
        uint64_t a6 = a[6], a7 = a[7], a8 = a[8], a9 = a[9], a10 = a[10], a11 = a[11];
        double d0 = d[0], d1 = d[1], d2 = d[2], d3 = d[3], d4 = d[4], d5 = d[5];
        double d6 = d[6], d7 = d[7], d8 = d[8], d9 = d[9], d10 = d[10], d11 = d[11];
        kr_task_yield();
        uint64_t ints[12] = {a0, a1, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11};
        double floats[12] = {d0, d1, d2, d3, d4, d5, d6, d7, d8, d9, d10, d11};
        for (int i = 0; i < 12; i++) {
            CHECK(ints[i] == seed + (uint64_t)(round * 3 + i), "integers stay");
            CHECK(floats[i] == (double)seed + round * 0.5 + i, "floats stay");
            a[i] = ints[i] + 3;
            d[i] = floats[i] + 0.5;
        }
    }
    CHECK(l.bytes[99] == (uint8_t)seed, "the arguments stay");
    atomic_fetch_add(&ended, 1);
}

typedef struct Huge {
    uint8_t bytes[100000];
} Huge;

static KR_NOINLINE void takes_huge(void* args) {
    Huge* h = (Huge*)args;
    kr_task_yield();
    for (size_t i = 0; i < sizeof(h->bytes); i++) CHECK(h->bytes[i] == (uint8_t)(i * 7), "large arguments");
    atomic_fetch_add(&ended, 1);
}

static void takes_none(void* args) {
    (void)args;
    atomic_fetch_add(&ended, 1);
}

static void registers(void) {
    for (int i = 0; i < 100; i++) {
        Large l = {.number = 1000 + i};
        l.bytes[99] = (uint8_t)(1000 + i);
        kr_spawn(keeps, &l, sizeof(l));
    }
    all_end(100);
    static Huge h;
    for (size_t i = 0; i < sizeof(h.bytes); i++) h.bytes[i] = (uint8_t)(i * 7);
    for (int i = 0; i < 20; i++) kr_spawn(takes_huge, &h, sizeof(h));
    for (int i = 0; i < 20; i++) kr_spawn(takes_none, NULL, 0);
    all_end(40);
}

/* ---- Many ---- */

/* The memory that this program uses now, in bytes. */
static size_t memory_now(void) {
#if defined(__APPLE__)
    task_vm_info_data_t info;
    mach_msg_type_number_t n = TASK_VM_INFO_COUNT;
    CHECK(task_info(mach_task_self(), TASK_VM_INFO, (task_info_t)&info, &n) == KERN_SUCCESS, "memory");
    return (size_t)info.phys_footprint;
#else
    size_t all = 0;
    size_t used = 0;
    FILE* f = fopen("/proc/self/statm", "r");
    CHECK(f != NULL && fscanf(f, "%zu %zu", &all, &used) == 2, "memory");
    fclose(f);
    return used * (size_t)sysconf(_SC_PAGESIZE);
#endif
}

static size_t threads_now(void) {
    pthread_mutex_t* l = kr_tasks_lock();
    size_t n = kr_tasks.threads;
    kr_sys_unlock(l);
    return n;
}

static void at_gate(void* args) {
    char* text = *(char**)args;
    gate_wait();
    CHECK(strcmp(text, "mine") == 0, "what the task has");
    kr_free(text, 16);
    atomic_fetch_add(&ended, 1);
}

static void spawn_at_gate(void) {
    char* text = (char*)kr_xmalloc(16);
    memcpy(text, "mine", 5);
    kr_spawn(at_gate, &text, sizeof(text));
}

static void many(void) {
    const int n = SLOW ? 2000 : 10000;
    kr_tasks_limit((size_t)n);
    for (int round = 0; round < 3; round++) {
        size_t before = memory_now();
        for (int i = 0; i < n; i++) spawn_at_gate();
        wait_for(&arrived, n);
        CHECK(!kr_tasks_wait(0), "they still wait");
        CHECK(threads_now() <= KR_THREADS_MOST, "just a few threads");
        size_t after = memory_now();
        if (!SLOW && after > before) {
            CHECK((after - before) / (size_t)n < (size_t)64 << 10, "less than 64 KB for each task");
        }
        gate_open();
        all_end(n);
    }
}

/* ---- Storm ---- */

static void grow(void* args) {
    int depth;
    memcpy(&depth, args, sizeof(depth));
    if (depth > 0) {
        depth--;
        kr_spawn(grow, &depth, sizeof(depth));
        if (depth % 3 == 0) kr_task_yield();
        kr_spawn(grow, &depth, sizeof(depth));
        if (depth % 4 == 0) kr_task_sleep_ms(1);
    }
    atomic_fetch_add(&ended, 1);
}

#define STORMS (SLOW ? 1 : 4)

static void* grow_outside(void* arg) {
    (void)arg;
    int depth = 9;
    for (int i = 0; i < STORMS; i++) kr_spawn(grow, &depth, sizeof(depth));
    return NULL;
}

static void storm(void) {
    kr_sys_unlock(kr_tasks_lock()); /* this sets everything up */
    size_t most = kr_tasks.most;
    CHECK(most >= 16384 && most <= 65536, "the normal limit");
#if defined(__APPLE__)
    CHECK(most == 65536, "the normal limit of a Mac");
#endif
    kr_tasks_limit(16384);
    for (int round = 0; round < (SLOW ? 1 : 5); round++) {
        pthread_t threads[4];
        for (int i = 0; i < 4; i++) CHECK(pthread_create(&threads[i], NULL, grow_outside, NULL) == 0, "thread");
        for (int i = 0; i < 4; i++) pthread_join(threads[i], NULL);
        all_end(4 * STORMS * 1023);
    }
}

/* ---- Wakes ---- */

/* Nothing else happens here, so nobody else would find a task that was forgotten. */
static void wakes(void) {
    uint32_t x = 1;
    for (int i = 0; i < (SLOW ? 3000 : 20000); i++) {
        kr_spawn(takes_none, NULL, 0);
        CHECK(kr_tasks_wait(STUCK_MS), "a task was forgotten");
        x = x * 1103515245u + 12345u;
        int64_t until = kr_time_timer_ns() + (int64_t)((x >> 16) % 20000u);
        while (kr_time_timer_ns() < until) {}
    }
    atomic_store(&ended, 0);
}

/* ---- Blocked ---- */

static atomic_int keep_threads;

/* Does not wait like a task, so it keeps its thread. */
static void keeps_thread(void* args) {
    bool busy;
    memcpy(&busy, args, sizeof(busy));
    atomic_fetch_add(&arrived, 1);
    while (atomic_load(&keep_threads) != 0) {
        if (!busy) kr_time_sleep_ms(1);
    }
    atomic_fetch_sub(&arrived, 1);
}

static void naps(void* args) {
    (void)args;
    for (int i = 0; i < 5; i++) kr_task_sleep_ms(1);
    atomic_fetch_add(&ended, 1);
}

/* After a task that was stuck has stopped, no more threads than normal may be awake. */
static void nobody_is_stuck(void) {
    kr_tasks_lock();
    size_t normal = kr_processors() < kr_tasks.most ? kr_processors() : kr_tasks.most;
    CHECK(kr_tasks.stuck == 0, "no worker is marked any more");
    CHECK(atomic_load(&kr_tasks.allowed) == normal, "as many threads as normal");
    for (size_t i = 0; i < KR_THREADS_MOST; i++) CHECK(!atomic_load(&kr_workers[i].stuck), "no mark");
    kr_sys_unlock(&kr_tasks.lock);
}

static void blocked(void) {
    /* As many as there are processors, and then nothing for a while. So the watcher sleeps
     * when the next task comes, and only the watcher can help it. */
    atomic_store(&keep_threads, 1);
    int all = (int)kr_processors();
    bool calculates = false;
    for (int i = 0; i < all; i++) kr_spawn(keeps_thread, &calculates, sizeof(calculates));
    wait_for(&arrived, all);
    kr_time_sleep_ms(50);
    kr_spawn(naps, NULL, 0);
    wait_for(&ended, 1);
    atomic_store(&keep_threads, 0);
    all_end(1);
    nobody_is_stuck();

    for (int round = 0; round < 5; round++) {
        atomic_store(&keep_threads, 1);
        int n = (int)kr_processors() * 2 + 3;
        if (n > 150) n = 150;
        for (int i = 0; i < n; i++) {
            bool busy = i == 0; /* one of them calculates */
            kr_spawn(keeps_thread, &busy, sizeof(busy));
        }
        /* The others have to run although all the first threads are taken. */
        for (int i = 0; i < 100; i++) kr_spawn(naps, NULL, 0);
        wait_for(&ended, 100);
        wait_for(&arrived, n);
        kr_sys_lock(&kr_tasks.lock);
        CHECK(kr_tasks.stuck > 0, "some are stuck now");
        kr_sys_unlock(&kr_tasks.lock);
        atomic_store(&keep_threads, 0);
        all_end(100);
        CHECK(atomic_load(&arrived) == 0, "these have ended too");
        nobody_is_stuck();
    }
}

/* ---- Full ---- */

static atomic_bool all_there;
static atomic_bool was_full;

/* Sleeps until so many have waited in `spawn` at once that they would keep every thread. */
static void sleeps_until_full(void* args) {
    (void)args;
    while (!atomic_load(&was_full)) {
        kr_task_sleep_ms(1);
        kr_sys_lock(&kr_tasks.lock);
        if (kr_tasks.waiting >= KR_THREADS_MOST) atomic_store(&was_full, true);
        kr_sys_unlock(&kr_tasks.lock);
    }
    atomic_fetch_add(&ended, 1);
}

static void starts_one(void* args) {
    (void)args;
    while (!atomic_load(&all_there)) kr_task_yield();
    kr_spawn(takes_none, NULL, 0);
    atomic_fetch_add(&ended, 1);
}

/* More tasks wait in `spawn` than there can be threads. The others still go on, and make
 * room for them. */
static void full(void) {
    for (int round = 0; round < 2; round++) {
        CHECK(260 > KR_THREADS_MOST, "more than there can be threads");
        kr_tasks_limit(300);
        for (int i = 0; i < 40; i++) kr_spawn(sleeps_until_full, NULL, 0);
        for (int i = 0; i < 260; i++) kr_spawn(starts_one, NULL, 0);
        atomic_store(&all_there, true); /* so there is no free place for any of them */
        all_end(40 + 260 + 260);
        atomic_store(&all_there, false);
        atomic_store(&was_full, false);
    }
}

/* ---- Places ----
 *
 * Only a few tasks may live, so each start and each end is about the last free place. */

static atomic_int places_used;
static atomic_int places_most;

static void uses_place(void) {
    int most = atomic_load(&places_most);
    CHECK(atomic_fetch_add(&places_used, 1) < most, "no more tasks than the limit");
    CHECK(kr_tasks.live <= (size_t)most, "not even those that have not started yet");
}

/* Starts the next one, and ends. So at most one task of each chain waits in `spawn`. */
static void place_chain(void* args) {
    int more;
    memcpy(&more, args, sizeof(more));
    uses_place();
    if (more-- > 0) kr_spawn(place_chain, &more, sizeof(more));
    atomic_fetch_sub(&places_used, 1);
    atomic_fetch_add(&ended, 1);
}

static void place_thread(void* args) {
    int n;
    memcpy(&n, args, sizeof(n));
    int none = 0;
    for (int i = 0; i < n; i++) kr_spawn(place_chain, &none, sizeof(none));
    atomic_fetch_add(&ended, 1);
}

static void places_are_free(void) {
    kr_tasks_lock();
    CHECK(kr_tasks.live == 0 && kr_tasks.waiting == 0, "all places are free");
    CHECK(!kr_tasks.full && kr_tasks.spawn_first == NULL, "nobody waits for one");
    kr_sys_unlock(&kr_tasks.lock);
}

static void waits_at_gate(void* args) {
    (void)args;
    gate_wait();
    atomic_fetch_add(&ended, 1);
}

static void places(void) {
    /* A thread waits for the only place. */
    int one = 1;
    atomic_store(&places_most, 1);
    kr_tasks_limit(1);
    kr_spawn(waits_at_gate, NULL, 0);
    wait_for(&arrived, 1);
    kr_spawn_os(place_thread, &one, sizeof(one));
    while (!kr_tasks.full) kr_time_sleep_ms(1);
    gate_open();
    all_end(3);
    places_are_free();

    /* More tasks than a new limit allows. After them, no more threads than that may be awake. */
    kr_tasks_limit(8);
    for (int i = 0; i < 8; i++) kr_spawn(waits_at_gate, NULL, 0);
    wait_for(&arrived, 8);
    kr_tasks_limit(2);
    gate_open();
    all_end(8);
    nobody_is_stuck();
    places_are_free();

    int links = SLOW ? 3000 : 30000;
    int threads = links / 5;
    for (int round = 0; round < 3; round++) {
        /* With two chains and three places, one task can always go on. At the moment when a task
         * has ended, but nobody has its place yet, it must not look as if all of them wait. */
        atomic_store(&places_most, round == 2 ? 6 : 3);
        kr_tasks_limit(3);
        for (int i = 0; i < 2; i++) kr_spawn(place_chain, &links, sizeof(links));
        for (int i = 0; i < 2 && round > 0; i++) kr_spawn_os(place_thread, &threads, sizeof(threads));
        int all = 2 * (links + 1) + (round > 0 ? 2 * (threads + 1) : 0);
        for (size_t most = 3; round == 2 && atomic_load(&ended) < all; most = most % 6 + 1) {
            if (most >= 3) kr_tasks_limit(most);
            kr_time_sleep_ms(1);
        }
        all_end(all);
        places_are_free();
    }
}

/* Keeps its thread until another task has run. */
static atomic_bool other_ran;

static void needs_other(void* args) {
    (void)args;
    atomic_fetch_add(&arrived, 1);
    while (!atomic_load(&other_ran)) sched_yield();
    atomic_fetch_add(&ended, 1);
}

static void is_other(void* args) {
    (void)args;
    atomic_store(&other_ran, true);
    atomic_fetch_add(&ended, 1);
}

static void starts_other(void* args) {
    (void)args;
    kr_spawn(is_other, NULL, 0);
    atomic_fetch_add(&ended, 1);
}

/* While somebody is at this place, the limit goes down to 1. */
static void limit_falls(void) {
    int64_t start = kr_time_timer_ns();
    while (!atomic_load(&is_paused)) {
        CHECK(ms_since(start) < STUCK_MS, "nobody comes to this place");
        kr_time_sleep_ms(1);
    }
    kr_tasks_limit(1);
    atomic_store(&may_go_on, true);
}

static void lowered(void) {
    for (int round = 0; round < 10; round++) {
        /* A new task has seen a free place. Now it lives although there is only one, and the other
         * one needs it to go on. */
        kr_tasks_limit(8);
        atomic_store(&other_ran, false);
        kr_spawn(needs_other, NULL, 0);
        wait_for(&arrived, 1);
        atomic_store(&arrived, 0);
        atomic_store(&is_paused, false);
        atomic_store(&may_go_on, false);
        atomic_store(&pause_at, 1);
        kr_spawn_os(starts_other, NULL, 0);
        limit_falls();
        all_end(3);
        nobody_is_stuck();
        places_are_free();

        /* A task has ended, but it has not looked at the limit yet. */
        kr_tasks_limit(8);
        kr_spawn(waits_at_gate, NULL, 0);
        wait_for(&arrived, 1);
        atomic_store(&is_paused, false);
        atomic_store(&may_go_on, false);
        atomic_store(&pause_at, 2);
        kr_spawn(is_other, NULL, 0);
        limit_falls();
        while (kr_tasks.live > 1) kr_time_sleep_ms(1);
        gate_open();
        all_end(2);
        nobody_is_stuck();
        places_are_free();
    }
}

/* The third chain takes the last free place at any moment. Then all of them wait. */
static void places_all_wait(void) {
    int links = 1000000000;
    alarm(100); /* if nobody finds out */
    atomic_store(&places_most, 3);
    kr_tasks_limit(3);
    for (int i = 0; i < 2; i++) kr_spawn(place_chain, &links, sizeof(links));
    kr_time_sleep_ms(kr_time_timer_ns() / 1000 % 20);
    kr_spawn(place_chain, &links, sizeof(links));
    kr_tasks_wait(-1);
}

/* Nobody may start the next one before both are there, or it would take the last free place. */
static atomic_int both_there;

static void place_chain_of_two(void* args) {
    atomic_fetch_add(&both_there, 1);
    while (atomic_load(&both_there) < 2) kr_task_yield();
    place_chain(args);
}

/* Two wait, and then the last one that could go on ends. The new limit gives them no place. */
static void places_after_the_last(void) {
    int one = 1;
    alarm(100);
    atomic_store(&places_most, 3);
    kr_tasks_limit(3);
    kr_spawn(waits_at_gate, NULL, 0);
    wait_for(&arrived, 1);
    for (int i = 0; i < 2; i++) kr_spawn(place_chain_of_two, &one, sizeof(one));
    for (size_t waiting = 0; waiting < 2; kr_time_sleep_ms(1)) {
        kr_tasks_lock();
        waiting = kr_tasks.waiting;
        kr_sys_unlock(&kr_tasks.lock);
    }
    kr_tasks_limit(2);
    gate_open();
    kr_tasks_wait(-1);
}

/* ---- Limits ---- */

static void sleeps(void* args) {
    int ms;
    memcpy(&ms, args, sizeof(ms));
    int64_t start = kr_time_timer_ns();
    kr_task_sleep_ms(ms);
    CHECK(kr_time_timer_ns() - start >= (int64_t)ms * 1000000, "not too early");
    atomic_fetch_add(&ended, 1);
}

/* One waits, and another one wakes it up at about the time when its limit passes. */
typedef struct Race {
    pthread_mutex_t lock;
    KrWait* wait; /* NULL if nobody waits */
    int given;
    int got;
    int timed_out;
    atomic_bool over;
} Race;

static Race race_data = {.lock = PTHREAD_MUTEX_INITIALIZER};

static void race_waits(void* args) {
    (void)args;
    Race* r = &race_data;
    for (int i = 0; i < 400; i++) {
        KrWait w;
        kr_wait_start(&w);
        kr_sys_lock(&r->lock);
        r->wait = &w;
        kr_sys_unlock(&r->lock);
        int got = kr_wait(&w, kr_time_timer_ns() + 200000 + i * 1000);
        kr_sys_lock(&r->lock);
        r->wait = NULL;
        if (got == KR_WAIT_TIMED_OUT) r->timed_out++;
        else r->got += got;
        kr_sys_unlock(&r->lock);
    }
    atomic_store(&r->over, true);
}

static void race_wakes(void* args) {
    (void)args;
    Race* r = &race_data;
    for (int i = 0; !atomic_load(&r->over); i++) {
        kr_sys_lock(&r->lock);
        if (r->wait != NULL && kr_wait_win(r->wait, 1 + i % 5)) {
            r->given += 1 + i % 5;
            kr_wait_wake(r->wait);
        }
        kr_sys_unlock(&r->lock);
        int64_t until = kr_time_timer_ns() + 150000 + (i % 10) * 20000;
        while (kr_time_timer_ns() < until && !atomic_load(&r->over)) kr_task_yield();
    }
}

static void* race_on_thread(void* arg) {
    race_waits(arg);
    return NULL;
}

static _Atomic(KrWait*) long_wait;

static void waits_long(void* args) {
    (void)args;
    KrWait w;
    kr_wait_start(&w);
    atomic_store(&long_wait, &w);
    CHECK(kr_wait(&w, kr_time_limit(100000)) == 1, "woken up before its limit");
    atomic_fetch_add(&ended, 1);
}

static size_t limits_left(void) {
    size_t n = 0;
    for (size_t i = 0; i < KR_LIMITS_LISTS; i++) {
        kr_sys_lock(&kr_limits[i].lock);
        n += kr_limits[i].len;
        kr_sys_unlock(&kr_limits[i].lock);
    }
    return n;
}

/* Adds and removes limits in any order, and looks each time whether the list is right. */
static void limits_order(void) {
    enum { WAITS = 300 };
    static KrWait waits[WAITS]; /* no tasks, so all of them are in the same list */
    KrLimits* l = kr_limits_of(NULL);
    uint32_t x = 7;
    int64_t far = kr_time_limit(3600000);
    int64_t last = 0;
    for (int step = 0; step < 6000; step++) {
        x = x * 1103515245u + 12345u;
        KrWait* w = &waits[(x >> 16) % WAITS];
        /* First there are more and more, and in the end none. */
        bool adds = step < 3000 || (step < 5000 && (x >> 8) % 2u == 0);
        if (w->slot != 0) {
            kr_limits_remove(w);
            last = w->limit;
            CHECK(w->slot == 0, "it is gone");
        } else if (adds) {
            w->limit = far + (int64_t)((x >> 4) % 1000u);
            kr_limits_add(w);
        }
        if (step == 5999) {
            for (int i = 0; i < WAITS; i++) {
                if (waits[i].slot != 0) last = waits[i].limit;
                kr_limits_remove(&waits[i]);
            }
        }
        int64_t first = KR_TIME_NEVER;
        size_t n = 0;
        kr_sys_lock(&l->lock);
        for (int i = 0; i < WAITS; i++) {
            if (waits[i].slot == 0) continue;
            KrLimit at = l->heap[l->slots[waits[i].slot]];
            CHECK(at.wait == &waits[i] && at.limit == waits[i].limit, "each is where it should be");
            if (at.limit < first) first = at.limit;
            n++;
        }
        /* A large one that is empty gives its memory back later. */
        if (n == 0 && l->room > KR_LIMITS_KEPT) first = last + KR_LIMITS_EMPTY_NS;
        CHECK(l->len == n && atomic_load(&l->first) == first, "the first one is known");
        for (size_t i = 2; i <= n; i++) CHECK(l->heap[i].limit >= l->heap[i / 2].limit, "in order");
        kr_sys_unlock(&l->lock);
    }
}

/* About 110 for each list. */
#define SPREAD 7040
static _Atomic(KrWait*) spread_waits[SPREAD];
/* Whether each task also waits for 5 ms at the end, in the same list as before. */
static atomic_bool spread_sleeps;

static void spread_task(void* args) {
    int i;
    memcpy(&i, args, sizeof(i));
    KrWait w;
    kr_wait_start(&w);
    atomic_store(&spread_waits[i], &w);
    CHECK(kr_wait(&w, kr_time_limit(600000)) == 1, "woken up before its limit");
    if (atomic_load(&spread_sleeps)) kr_task_sleep_ms(5);
    atomic_fetch_add(&ended, 1);
}

/* All of them wait at the same time. */
static void spread_start(void) {
    for (int i = 0; i < SPREAD; i++) kr_spawn(spread_task, &i, sizeof(i));
    while (limits_left() < SPREAD) kr_time_sleep_ms(1);
}

static void spread_end(void) {
    for (int i = 0; i < SPREAD; i++) {
        KrWait* w = atomic_load(&spread_waits[i]);
        CHECK(kr_wait_win(w, 1), "nobody else has won");
        kr_wait_wake(w);
    }
    all_end(SPREAD);
    CHECK(limits_left() == 0, "none are left");
}

/* If most tasks used the same list, they would wait for its lock. */
static void limits_spread(void) {
    spread_start();
    for (size_t i = 0; i < KR_LIMITS_LISTS; i++) {
        kr_sys_lock(&kr_limits[i].lock);
        CHECK(kr_limits[i].len < 3u * SPREAD / KR_LIMITS_LISTS, "the lists have about the same length");
        kr_sys_unlock(&kr_limits[i].lock);
    }
    spread_end();
}

static size_t limits_room(size_t most) {
    size_t room = 0;
    for (size_t i = 0; i < KR_LIMITS_LISTS; i++) {
        kr_sys_lock(&kr_limits[i].lock);
        if (kr_limits[i].room > most) room += kr_limits[i].room;
        kr_sys_unlock(&kr_limits[i].lock);
    }
    return room;
}

/* Many tasks wait at the same time, and later none. Then the lists give their memory back, but not while
 * they get empty and full again all the time. */
static void limits_memory(void) {
    size_t before = 0;
    for (int round = 0; round < 6; round++) {
        spread_start();
        size_t room = limits_room(KR_LIMITS_KEPT);
        CHECK(room >= SPREAD, "they had to grow for this");
        /* Their limits were 10 minutes. */
        CHECK(room >= before, "nothing was freed");
        before = room;
        spread_end();
    }
    /* Now the last limit in each list is a short one. */
    spread_start();
    atomic_store(&spread_sleeps, true);
    int64_t start = kr_time_timer_ns();
    spread_end();
    atomic_store(&spread_sleeps, false);
    while (limits_room(KR_LIMITS_KEPT) > 0) {
        CHECK(ms_since(start) < STUCK_MS, "they are freed");
        kr_time_sleep_ms(1);
    }
    CHECK(ms_since(start) >= 1000, "but not at once");
    /* A small list keeps its memory, and nobody comes by for it. */
    static KrWait few[KR_LIMITS_KEPT - 1];
    for (size_t i = 0; i < KR_LIMITS_KEPT - 1; i++) {
        few[i].limit = kr_time_limit(600000);
        kr_limits_add(&few[i]);
    }
    for (size_t i = 0; i < KR_LIMITS_KEPT - 1; i++) kr_limits_remove(&few[i]);
    CHECK(kr_limits_of(NULL)->room == KR_LIMITS_KEPT && kr_limits_first() == KR_TIME_NEVER, "it stays");
    spread_start();
    spread_end();
}

/* 256 neighbours use most of the 64 lists, whatever their size, with a stack and without one. */
static void limits_lists(void) {
    for (size_t apart = 208; apart <= 2064; apart += 16) {
        size_t real = apart <= 2048 ? apart : KR_TASK_GUARD + KR_TASK_STACK;
        bool used[KR_LIMITS_LISTS] = {false};
        int lists = 0;
        for (size_t i = 0; i < 256; i++) {
            size_t list = (size_t)(kr_limits_of((const KrTask*)(uintptr_t)(0x100000000u + i * real)) - kr_limits);
            if (!used[list]) lists++;
            used[list] = true;
        }
        CHECK(lists >= 48, "nearly all lists are used");
    }
}

static void limits(void) {
    limits_lists();
    int64_t start = kr_time_timer_ns();
    kr_task_sleep_ms(20);
    CHECK(ms_since(start) >= 20, "on the main thread");
    kr_tasks_limit(8000);
    limits_order();
    limits_spread();
    limits_memory();
    const int n = 3000;
    uint32_t x = 1;
    for (int i = 0; i < n; i++) {
        x = x * 1103515245u + 12345u;
        int ms = (int)((x >> 16) % 300u);
        kr_spawn(sleeps, &ms, sizeof(ms));
    }
    all_end(n);
    CHECK(limits_left() == 0, "none are left");

    /* A wait that is shorter than all others is not late. */
    atomic_store(&long_wait, NULL);
    kr_spawn(waits_long, NULL, 0);
    while (atomic_load(&long_wait) == NULL) kr_time_sleep_ms(1);
    kr_time_sleep_ms(5);
    int sooner = 10;
    kr_spawn(sleeps, &sooner, sizeof(sooner));
    wait_for(&ended, 1);
    CHECK(kr_wait_win(atomic_load(&long_wait), 1), "the long one still waits");
    kr_wait_wake(atomic_load(&long_wait));
    all_end(2);

    for (int on_thread = 0; on_thread < 2; on_thread++) {
        atomic_store(&race_data.over, false);
        race_data.given = race_data.got = race_data.timed_out = 0;
        pthread_t t;
        kr_spawn(race_wakes, NULL, 0);
        if (on_thread) CHECK(pthread_create(&t, NULL, race_on_thread, NULL) == 0, "thread");
        else kr_spawn(race_waits, NULL, 0);
        if (on_thread) pthread_join(t, NULL);
        CHECK(kr_tasks_wait(STUCK_MS), "both end");
        CHECK(race_data.given == race_data.got, "nothing is lost, and nothing arrives twice");
    }
}

/* ---- Memory ---- */

static KR_NOINLINE int deep(int levels) {
    char part[4096];
    for (size_t i = 0; i < sizeof(part); i += 512) part[i] = 1;
    /* Otherwise the compiler makes a loop of this that uses only one of them. */
    char* p = part;
    __asm__ volatile("" : "+r"(p) : : "memory");
    return levels == 0 ? p[0] : deep(levels - 1) + p[512];
}

static void uses_much(void* args) {
    (void)args;
    CHECK(deep(900) == 901, "about 4 MB of the stack");
    gate_wait();
    atomic_fetch_add(&ended, 1);
}

/* Keeps a worker busy: each task starts the next one. */
static atomic_bool chain_over;
static atomic_int chains;
static atomic_long links; /* how many tasks that were */

static void chain(void* args) {
    (void)args;
    atomic_fetch_add(&links, 1);
    if (atomic_load(&chain_over)) atomic_fetch_sub(&chains, 1);
    else kr_spawn(chain, NULL, 0);
}

/* Its worker has no other stack after that, so it keeps this one. */
static void uses_much_and_chains(void* args) {
    uses_much(args);
    atomic_fetch_add(&chains, 1);
    kr_spawn(chain, NULL, 0);
}

static size_t memory_below(size_t most) {
    size_t now = memory_now();
    for (int i = 0; i < 20000 && now >= most; i++) {
        kr_time_sleep_ms(1);
        now = memory_now();
    }
    return now;
}

static void memory(void) {
    const int n = 100;
    size_t before = memory_now();
    for (int round = 0; round < 3; round++) {
        for (int i = 0; i < n; i++) kr_spawn(uses_much, NULL, 0);
        wait_for(&arrived, n);
        size_t most = memory_now();
        CHECK(SLOW || most > before + ((size_t)n << 21), "they use a lot");
        gate_open();
        all_end(n);
        size_t most_after = before + ((size_t)n << 18);
        CHECK(SLOW || memory_below(most_after) < most_after, "and give it back");
        kr_sys_lock(&kr_tasks.stacks_lock);
        size_t kept = kr_tasks.stacks_len;
        kr_sys_unlock(&kr_tasks.stacks_lock);
        CHECK(kept <= KR_STACKS_KEPT, "only so many stacks stay");
    }

    /* Also if the workers always have something to do. */
    atomic_store(&chains, 64);
    for (int i = 0; i < 64; i++) kr_spawn(chain, NULL, 0);
    kr_time_sleep_ms(50);
    before = memory_now();
    for (int i = 0; i < n; i++) kr_spawn(uses_much_and_chains, NULL, 0);
    wait_for(&arrived, n);
    CHECK(SLOW || memory_now() > before + ((size_t)n << 21), "they use a lot");
    gate_open();
    wait_for(&ended, n);
    /* That needs a while, but not a certain time: it depends on how many tasks end. */
    long enough = atomic_load(&links) + 3000000;
    size_t most_after = before + ((size_t)8 << 20); /* two of them have used that much */
    while (!SLOW && memory_now() >= most_after) {
        CHECK(atomic_load(&links) < enough, "and give it back");
        kr_time_sleep_ms(1);
    }
    atomic_store(&chain_over, true);
    CHECK(kr_tasks_wait(STUCK_MS) && atomic_load(&chains) == 0, "nobody is left");
}

/* ---- Work on the stack of the worker ---- */

typedef struct Below {
    unsigned times;
    uintptr_t at;
    double half;
    uintptr_t caller; /* a function on the stack of the task, or 0 */
    bool found;
} Below;

static _Unwind_Reason_Code looks_for_caller(struct _Unwind_Context* at, void* args) {
    Below* b = (Below*)args;
    if ((uintptr_t)_Unwind_GetRegionStart(at) == b->caller) b->found = true;
    return _URC_NO_REASON;
}

static void needs_much(void* args) {
    Below* b = (Below*)args;
    /* That is how a crash finds the functions that led to it. */
    _Unwind_Backtrace(looks_for_caller, b);
    CHECK(b->found || b->caller == 0, "the way back leads to the stack of the task");
    b->at = (uintptr_t)__builtin_frame_address(0);
    CHECK(b->at % 16 == 0, "a stack as the system wants it");
    CHECK(deep(900) == 901, "about 4 MB of the stack");
    b->half = (double)b->times / 2.0;
    b->times++;
}

/* Lets the worker do what needs much, and waits. Its own stack stays small. */
static void calls_below(void* args) {
    volatile unsigned mine[1000];
    for (unsigned i = 0; i < 1000; i++) mine[i] = i * *(unsigned*)args;
    double before = (double)*(unsigned*)args / 3.0;
    for (unsigned round = 0; round < 3; round++) {
        Below b = {.times = *(unsigned*)args + round, .caller = (uintptr_t)calls_below};
        kr_task_call_below(needs_much, &b);
        CHECK(b.times == *(unsigned*)args + round + 1u, "it ran once");
        CHECK(b.half == (double)(*(unsigned*)args + round) / 2.0 && before == (double)*(unsigned*)args / 3.0, "numbers");
        for (unsigned i = 0; i < 1000; i++) CHECK(mine[i] == i * *(unsigned*)args, "what it uses is still there");
        uintptr_t low = (uintptr_t)kr_task_here()->low;
        CHECK(b.at < low || b.at >= low + KR_TASK_STACK, "not on the stack of the task");
        if (round == 1) gate_wait();
        else kr_task_yield();
    }
    atomic_fetch_add(&ended, 1);
}

static void below(void) {
    Below b = {.times = 7};
    kr_task_call_below(needs_much, &b); /* outside of a task, it is a normal call */
    CHECK(b.times == 8, "it ran once");
    const int n = 100;
#if defined(__linux__)
    size_t before = memory_now();
#endif
    for (int round = 0; round < 3; round++) {
        for (int i = 0; i < n; i++) {
            unsigned times = (unsigned)i + 1u;
            kr_spawn(calls_below, &times, sizeof(times));
        }
        wait_for(&arrived, n);
#if defined(__linux__)
        /* Each thread has used 4 MB of its own stack. On a busy computer there are more threads than processors,
         * because the watcher starts one more for each task that gets no time for a while. */
        size_t used = memory_now();
        size_t threads = threads_now();
        bool is_small = used < before + ((size_t)n << 15) + ((threads + 1u) * 5u << 20);
        if (!SLOW && !is_small) {
            fprintf(stderr, "%zu KB before, %zu KB now, %zu threads\n", before >> 10, used >> 10, threads);
        }
        CHECK(SLOW || is_small, "tasks stay small");
#endif
        /* Now all tasks wait, so the threads that were too many for a moment have nothing to do and end. */
        int64_t start = kr_time_timer_ns();
        while (threads_now() > 4u * kr_processors() + 16u) {
            CHECK(ms_since(start) < STUCK_MS, "threads that nobody needs end");
            kr_time_sleep_ms(1);
        }
        gate_open();
        all_end(n);
    }
}

/* ---- Threads of their own ---- */

static pthread_t os_threads[8];
static KrMutex os_lock;
static int os_sum; /* needs the lock */

/* Waits in every way there is, and stays on its thread. */
static void stays(void* args) {
    int id;
    memcpy(&id, args, sizeof(id));
    os_threads[id] = ask_thread();
    CHECK(kr_task_here() == NULL && kr_worker_here() == NULL, "not a worker");
    CHECK((uintptr_t)args % 16 == 0, "room for any type");
    for (int i = 0; i < 50; i++) {
        kr_mutex_lock(os_lock);
        os_sum++;
        kr_task_yield();
        kr_mutex_unlock(os_lock);
        if (i % 10 == 0) kr_task_sleep_ms(1);
    }
    gate_wait();
    CHECK(pthread_equal(os_threads[id], ask_thread()), "the same thread");
    CHECK(deep(1400) == 1401, "room for 6 MB on the stack");
    atomic_fetch_add(&ended, 1);
}

typedef struct Both {
    KrChannel* to;
    KrChannel* from;
    void* shared;
} Both;

#define NUMBERS 2000

/* Sends each number on, and adds one. */
static void passes_on(void* args) {
    Both b;
    memcpy(&b, args, sizeof(b));
    int v;
    while (kr_channel_take(b.from, &v, STUCK_MS) == KR_CHANNEL_OK) {
        v += *(int*)b.shared;
        CHECK(kr_channel_send(b.to, &v, STUCK_MS) == KR_CHANNEL_OK, "send");
    }
    kr_channel_close(b.to);
    if (kr_shared_release(b.shared)) kr_shared_free(b.shared, sizeof(int));
    atomic_fetch_add(&ended, 1);
}

/* Few enough that all of them stay with the thread until it ends. */
static void uses_blocks(void* args) {
    (void)args;
    void* blocks[100];
    for (int i = 0; i < 100; i++) blocks[i] = memset(kr_xmalloc(256), 1, 256);
    for (int i = 0; i < 100; i++) kr_free(blocks[i], 256);
    atomic_fetch_add(&ended, 1);
}

static void starts_both(void* args) {
    (void)args;
    kr_spawn(takes_none, NULL, 0);
    kr_spawn_os(takes_none, NULL, 0);
    atomic_fetch_add(&ended, 1);
}

static void own_threads(void) {
    os_lock = kr_mutex_new();
    for (int i = 0; i < 8; i++) kr_spawn_os(stays, &i, sizeof(i));
    wait_for(&arrived, 8);
    CHECK(!kr_tasks_wait(20), "they are not at the end yet");
    CHECK(threads_now() == 0 && !kr_tasks.watched, "no threads for tasks");
    for (int i = 0; i < 8; i++) {
        for (int k = 0; k < i; k++) CHECK(!pthread_equal(os_threads[i], os_threads[k]), "one for each");
    }
    /* They do not count for the limit. */
    kr_tasks_limit(1);
    for (int i = 0; i < 20; i++) kr_spawn(takes_none, NULL, 0);
    wait_for(&ended, 20);
    gate_open();
    all_end(28);
    CHECK(os_sum == 8 * 50, "the lock");
    kr_mutex_drop(&os_lock);

    /* A thread, a task and the main thread pass numbers on. */
    kr_tasks_limit(100);
    KrChannel* c[3];
    for (int i = 0; i < 3; i++) c[i] = kr_channel_new(4, sizeof(int));
    void* one = kr_shared_new(sizeof(int));
    *(int*)one = 1;
    Both a = {c[1], c[0], kr_shared_keep(one)};
    Both b = {c[2], c[1], one};
    kr_spawn_os(passes_on, &a, sizeof(a));
    kr_spawn(passes_on, &b, sizeof(b));
    int sent = 0;
    for (int got = 0; got < NUMBERS; got++) {
        for (; sent < NUMBERS && sent < got + 4; sent++) {
            CHECK(kr_channel_send(c[0], &sent, STUCK_MS) == KR_CHANNEL_OK, "send");
        }
        int v;
        CHECK(kr_channel_take(c[2], &v, STUCK_MS) == KR_CHANNEL_OK && v == got + 2, "in order");
    }
    kr_channel_close(c[0]);
    all_end(2);
    for (int i = 0; i < 3; i++) kr_channel_free(c[i]);

    static Huge h;
    for (size_t i = 0; i < sizeof(h.bytes); i++) h.bytes[i] = (uint8_t)(i * 7);
    for (int i = 0; i < 20; i++) kr_spawn_os(takes_huge, &h, sizeof(h));
    for (int i = 0; i < 20; i++) kr_spawn_os(starts_both, NULL, 0);
    all_end(80);

    /* A thread gives back its blocks when it ends. Otherwise these would keep 100 MB. */
    const int n = SLOW ? 100 : 3000;
    size_t before = memory_now();
    for (int i = 0; i < n; i++) {
        kr_spawn_os(uses_blocks, NULL, 0);
        if (i % 4 == 3) CHECK(kr_tasks_wait(STUCK_MS), "wait");
    }
    all_end(n);
    CHECK(SLOW || memory_now() < before + ((size_t)25 << 20), "the next threads use the blocks");
}

/* ---- The end of the program ---- */

static void parked(void) {
    for (int i = 0; i < 50; i++) spawn_at_gate();
    int ms = 60000;
    for (int i = 0; i < 50; i++) kr_spawn(sleeps, &ms, sizeof(ms));
    wait_for(&arrived, 50);
    /* The memory of tasks that wait is not lost, so the sanitizers say nothing. */
}

static int64_t cpu_us(void) {
    struct rusage u;
    getrusage(RUSAGE_SELF, &u);
    return (int64_t)(u.ru_utime.tv_sec + u.ru_stime.tv_sec) * 1000000 + u.ru_utime.tv_usec + u.ru_stime.tv_usec;
}

static void runs_on(void* args) {
    (void)args;
    atomic_fetch_add(&arrived, 1);
    for (size_t i = 0;; i++) {
        size_t size = 16 + i * 37 % 5000;
        char* block = (char*)kr_xmalloc(size);
        block[0] = 1;
        if (i % 7 == 0) kr_task_yield();
        kr_free(block, size);
    }
}

static void ends_at_once(void* args) { (void)args; }

static void spawns_on(void* args) {
    (void)args;
    atomic_fetch_add(&arrived, 1);
    for (;;) kr_spawn(ends_at_once, NULL, 0);
}

/* `main` returns after this. */
static void running(void) {
    for (int i = 0; i < 10; i++) kr_spawn(runs_on, NULL, 0);
    for (int i = 0; i < 2; i++) kr_spawn(spawns_on, NULL, 0);
    for (int i = 0; i < 2; i++) kr_spawn_os(runs_on, NULL, 0);
    wait_for(&arrived, 14);
}

static atomic_bool turns_over;
static atomic_llong turns_taken;

static void takes_turns(void* args) {
    (void)args;
    long long n = 0;
    for (; !atomic_load(&turns_over); n++) kr_task_yield();
    atomic_fetch_add(&turns_taken, n);
}

/* Every processor has a task that is ready again at once. The watcher has to look at that
 * now and then, but not every time. */
static void turns(void) {
    for (size_t i = 0; i < kr_processors(); i++) kr_spawn(takes_turns, NULL, 0);
    kr_time_sleep_ms(50);
    int64_t start = kr_time_timer_ns();
    int before = atomic_load(&signals);
    kr_time_sleep_ms(300);
    int sent = atomic_load(&signals) - before;
    int64_t took = ms_since(start);
    atomic_store(&turns_over, true);
    CHECK(kr_tasks_wait(STUCK_MS), "they end");
    if (sent > took) {
        fprintf(stderr, "%d signals in %lld ms, %lld turns\n", sent, (long long)took, atomic_load(&turns_taken));
        CHECK(false, "the watcher is woken up all the time");
    }
}

static void quiet(void) {
    kr_tasks_limit(1000);
    for (int i = 0; i < 500; i++) spawn_at_gate();
    wait_for(&arrived, 500);
    /* As many tasks as there are processors keep a thread, and nothing else is ready. */
    atomic_store(&arrived, 0);
    atomic_store(&keep_threads, 1);
    int ms = 1000;
    int sleepers = 0;
    /* On a busy computer, one try can seem to cost something. */
    for (int again = 0;; again++) {
        for (size_t i = 0; i < kr_processors(); i++) kr_spawn(sleeps, &ms, sizeof(ms));
        sleepers += (int)kr_processors();
        kr_time_sleep_ms(100);
        int64_t start = cpu_us();
        kr_time_sleep_ms(500);
        bool quiet_now = SLOW || cpu_us() - start < 20000;
        if (quiet_now && !atomic_load(&kr_tasks.looks)) break;
        CHECK(again < 5, quiet_now ? "the watcher sleeps too" : "waiting costs no time");
        wait_for(&ended, sleepers);
    }
    gate_open();
    all_end(500 + sleepers);
}

/* ---- Reuse ---- */

#define REUSE 64
static _Atomic(KrWait*) reuse_waits[REUSE];

static void reuse_ends(void* args) {
    int i;
    memcpy(&i, args, sizeof(i));
    KrWait w;
    kr_wait_start(&w);
    atomic_store(&reuse_waits[i], &w);
    CHECK(kr_wait(&w, KR_TIME_NEVER) == 1, "woken up");
    atomic_fetch_add_explicit(&ended, 1, memory_order_relaxed);
}

/* It goes on after that. So if ThreadSanitizer does not know the order of the two, it says so
 * when the stack of the other one is used again. The counters must not tell it either. */
static void reuse_wakes(void* args) {
    int i;
    memcpy(&i, args, sizeof(i));
    KrWait* w;
    while ((w = atomic_load_explicit(&reuse_waits[i], memory_order_acquire)) == NULL) kr_task_yield();
    atomic_store_explicit(&reuse_waits[i], NULL, memory_order_relaxed);
    CHECK(kr_wait_win(w, 1), "nobody else wins");
    kr_wait_wake(w);
    for (int k = 0; k < 20; k++) kr_task_yield();
    atomic_fetch_add_explicit(&ended, 1, memory_order_relaxed);
}

static void reuse(void) {
    /* With few threads, both tasks are often on the same one. */
    kr_tasks_lock();
    kr_tasks.processors = 2;
    kr_tasks_allow();
    kr_sys_unlock(&kr_tasks.lock);
    for (int round = 0; round < 100; round++) {
        for (int i = 0; i < REUSE; i++) {
            kr_spawn(reuse_ends, &i, sizeof(i));
            kr_spawn(reuse_wakes, &i, sizeof(i));
        }
        all_end(2 * REUSE);
    }
}

/* ---- Order ---- */

static void one_worker(void) {
    kr_tasks_lock();
    kr_tasks.processors = 1;
    kr_tasks_allow();
    kr_sys_unlock(&kr_tasks.lock);
}

static atomic_int fresh_started;

static void is_fresh(void* args) {
    (void)args;
    atomic_fetch_add(&fresh_started, 1);
    for (volatile int i = 0; i < 2000; i++) {}
    atomic_fetch_add(&ended, 1);
}

#define HANDOVERS 200
static KrChannel* there;
static KrChannel* back;
static atomic_int started_before; /* how many new ones came before the two had ended */

/* These two only ever wait for each other. */
static void hands_over(void* args) {
    (void)args;
    for (int i = 0, go = 1; go; i++) {
        go = i < HANDOVERS || atomic_load(&fresh_started) == 0;
        CHECK(kr_channel_send(there, &go, -1) == KR_CHANNEL_OK, "send");
        if (go) CHECK(kr_channel_take(back, &go, -1) == KR_CHANNEL_OK, "take");
    }
    atomic_store(&started_before, atomic_load(&fresh_started));
    atomic_fetch_add(&ended, 1);
}

static void hands_back(void* args) {
    (void)args;
    for (int go = 1; go;) {
        CHECK(kr_channel_take(there, &go, -1) == KR_CHANNEL_OK, "take");
        if (go) CHECK(kr_channel_send(back, &go, -1) == KR_CHANNEL_OK, "send");
    }
    atomic_fetch_add(&ended, 1);
}

/* With one worker, nothing else runs before this has made all of them. */
static void makes_all(void* args) {
    int n;
    memcpy(&n, args, sizeof(n));
    size_t before = memory_now();
    /* These two begin first, and then go on before the others. */
    kr_spawn(hands_over, NULL, 0);
    kr_spawn(hands_back, NULL, 0);
    for (int i = 0; i < n; i++) kr_spawn(is_fresh, NULL, 0);
    size_t after = memory_now();
    CHECK(SLOW || after < before || (after - before) / (size_t)n < 1000, "a new task needs no stack");
    atomic_fetch_add(&ended, 1);
}

static void yields_until_fresh(void* args) {
    (void)args;
    while (atomic_load(&fresh_started) == 0) kr_task_yield();
    atomic_fetch_add(&ended, 1);
}

static atomic_int least_yields;

static void yields_to_fresh(void* args) {
    (void)args;
    int yields = 0;
    kr_spawn(is_fresh, NULL, 0);
    for (; atomic_load(&fresh_started) == 0; yields++) kr_task_yield();
    if (yields < atomic_load(&least_yields)) atomic_store(&least_yields, yields);
    atomic_fetch_add(&ended, 1);
}

static void order(void) {
    const int n = 5000;
    there = kr_channel_new(1, sizeof(int));
    back = kr_channel_new(1, sizeof(int));
    one_worker();
    /* If the computer is busy, the watcher would add a worker in the middle of this, and then the numbers
     * say nothing. */
    atomic_store(&kr_tasks.look_helps, false);
    int least = n;
    int most = 0;
    for (int round = 0; round < 5; round++) {
        atomic_store(&fresh_started, 0);
        kr_spawn(makes_all, &n, sizeof(n));
        all_end(n + 3);
        if (atomic_load(&started_before) < least) least = atomic_load(&started_before);
        if (atomic_load(&started_before) > most) most = atomic_load(&started_before);
    }
    if (getenv("SHOW") != NULL) printf("%d to %d new ones began before\n", least, most);
    CHECK(least < n / 4 && most > HANDOVERS, "those that have begun and the new ones take turns");

    /* A task that yields lets a new one go first. */
    atomic_store(&least_yields, n);
    for (int round = 0; round < 20; round++) {
        atomic_store(&fresh_started, 0);
        kr_spawn(yields_to_fresh, NULL, 0);
        all_end(2);
    }
    CHECK(atomic_load(&least_yields) <= 1, "one yield is enough");

    /* But if they always have something to do, the new one still gets its turn. */
    for (int round = 0; round < 20; round++) {
        atomic_store(&fresh_started, 0);
        kr_spawn(hands_over, NULL, 0);
        kr_spawn(hands_back, NULL, 0);
        kr_spawn(yields_until_fresh, NULL, 0);
        kr_time_sleep_ms(1);
        kr_spawn(is_fresh, NULL, 0);
        all_end(4);
    }
    kr_channel_free(there);
    kr_channel_free(back);
}

/* ---- Others go first ---- */

#define NEWS_ROUNDS 41

static atomic_bool busy_over;
static atomic_int busy_us; /* so long is one turn */
static atomic_int yield_turns;
static atomic_bool yield_counts; /* from now on */
static atomic_int yield_all;     /* so many tasks have had three turns since then */
static atomic_int yield_tasks;   /* of so many */
static atomic_int yield_needed;  /* so many turns there were until all had three */
static atomic_int hand_turns;
static atomic_int news_before; /* so many turns there were when the news came */
static int news_waits[NEWS_ROUNDS];

static void busy_turn(atomic_int* turns) {
    int64_t until = kr_time_timer_ns() + (int64_t)atomic_load(&busy_us) * 1000;
    while (kr_time_timer_ns() < until) {}
    atomic_fetch_add(turns, 1);
}

static void busy_yields(void* args) {
    (void)args;
    for (int n = 0; !atomic_load(&busy_over);) {
        busy_turn(&yield_turns);
        if (atomic_load(&yield_counts) && ++n == 3) {
            int all = atomic_fetch_add(&yield_all, 1) + 1;
            if (all == atomic_load(&yield_tasks)) atomic_store(&yield_needed, atomic_load(&yield_turns));
        }
        kr_task_yield();
    }
    atomic_fetch_add(&ended, 1);
}

/* There is only one worker, so nobody has a turn during this. If the main thread did it, the system could stop it in
 * the middle, and the others would go on. */
static void yields_count_now(void* args) {
    (void)args;
    atomic_store(&yield_turns, 0);
    atomic_store(&yield_counts, true);
    atomic_fetch_add(&ended, 1);
}

typedef struct Pair {
    _Atomic(KrWait*) waits[2];
} Pair;

typedef struct Half {
    Pair* pair;
    int me;
} Half;

/* As if a connection had news for it. */
static void wake_in_turn(KrWait* w) {
    KrReady ready = {{NULL, NULL, 0}};
    kr_wait_wake_with(w, &ready);
    kr_ready_end(&ready);
}

/* Two of them wake each other, so one of them always has something to do. */
static void busy_hands(void* args) {
    Half h;
    memcpy(&h, args, sizeof(h));
    _Atomic(KrWait*)* others = &h.pair->waits[1 - h.me];
    bool goes = h.me == 0;
    while (goes && atomic_load(others) == NULL) kr_task_yield();
    for (;; goes = true) {
        KrWait* other = NULL;
        if (goes) {
            busy_turn(&hand_turns);
            bool over = atomic_load(&busy_over);
            other = atomic_exchange(others, NULL);
            CHECK(kr_wait_win(other, over ? 8 : 7), "nobody else wakes it");
            if (over) {
                wake_in_turn(other);
                break;
            }
        }
        KrWait w;
        kr_wait_start(&w);
        atomic_store(&h.pair->waits[h.me], &w);
        if (goes) wake_in_turn(other);
        if (kr_wait(&w, KR_TIME_NEVER) != 7) break;
    }
    atomic_fetch_add(&ended, 1);
}

static _Atomic(KrWait*) news_wait;

static void waits_for_news(void* args) {
    (void)args;
    for (int i = 0; i < NEWS_ROUNDS; i++) {
        KrWait w;
        kr_wait_start(&w);
        atomic_store(&news_wait, &w);
        kr_wait(&w, KR_TIME_NEVER);
        news_waits[i] = atomic_load(&yield_turns) + atomic_load(&hand_turns) - atomic_load(&news_before);
        atomic_store(&news_before, -1);
    }
    atomic_fetch_add(&ended, 1);
}

static int by_size(const void* a, const void* b) {
    return *(const int*)a - *(const int*)b;
}

/* So many tasks that yield, and so many pairs that don't, are busy on one worker. If `middle` isn't NULL, this
 * thread has news for another task again and again, and `middle` gets how many turns that one waited. */
static void busy(int yields, int pairs, int us, int* middle) {
    Pair all[8] = {0};
    CHECK(pairs <= 8, "room for all pairs");
    atomic_store(&busy_over, false);
    atomic_store(&busy_us, us);
    atomic_store(&yield_counts, false);
    atomic_store(&yield_all, 0);
    atomic_store(&yield_tasks, yields);
    atomic_store(&yield_needed, 0);
    atomic_store(&yield_turns, 0);
    atomic_store(&hand_turns, 0);
    if (middle != NULL) kr_spawn(waits_for_news, NULL, 0);
    for (int i = 0; i < yields; i++) kr_spawn(busy_yields, NULL, 0);
    for (int i = 0; i < pairs; i++) {
        for (int me = 0; me < 2; me++) {
            Half h = {&all[i], me};
            kr_spawn(busy_hands, &h, sizeof(h));
        }
    }
    bool from_start = yields > (int)KR_QUEUE_SIZE;
    if (from_start) {
        kr_spawn(yields_count_now, NULL, 0);
    } else {
        kr_time_sleep_ms(20);
        atomic_store(&yield_turns, 0);
        atomic_store(&hand_turns, 0);
    }
    if (middle != NULL) {
        for (int i = 0; i < NEWS_ROUNDS; i++) {
            KrWait* w;
            while ((w = atomic_exchange(&news_wait, NULL)) == NULL) kr_time_sleep_ms(1);
            CHECK(kr_wait_win(w, 7), "nobody else wakes it");
            atomic_store(&news_before, atomic_load(&yield_turns) + atomic_load(&hand_turns));
            wake_in_turn(w);
            while (atomic_load(&news_before) >= 0) kr_time_sleep_ms(1);
        }
        qsort(news_waits, NEWS_ROUNDS, sizeof(int), by_size);
        *middle = news_waits[NEWS_ROUNDS / 2];
    } else if (from_start) {
        while (atomic_load(&yield_needed) == 0) kr_time_sleep_ms(1);
    } else {
        while (atomic_load(&yield_turns) + atomic_load(&hand_turns) < 20000) kr_time_sleep_ms(1);
    }
    int y = atomic_load(from_start ? &yield_needed : &yield_turns);
    int h = atomic_load(&hand_turns);
    if (getenv("SHOW") != NULL) {
        printf("%d that yield, %d pairs: %d and %d turns", yields, pairs, y, h);
        if (middle != NULL) printf(", news waited for %d, at most %d", *middle, news_waits[NEWS_ROUNDS - 1]);
        printf("\n");
    }
    atomic_store(&busy_over, true);
    all_end(yields + 2 * pairs + (middle != NULL ? 1 : 0) + (from_start ? 1 : 0));
    atomic_store(&yield_turns, y);
    atomic_store(&hand_turns, h);
}

static void news(void) {
    one_worker();
    atomic_store(&kr_tasks.look_helps, false);
    int middle;
    /* Whoever has got news is next, before all who let others go first. */
    busy(64, 0, 100, &middle);
    CHECK(middle <= 3, "news go before 64 that yield");
    /* Without a yield, the shared ones are next after every second long turn. */
    busy(0, 8, 100, &middle);
    CHECK(middle <= 4, "news don't wait for 16 turns");
    /* But those that yield still get their turns, and the others at least every second one. */
    busy(1, 4, 0, NULL);
    CHECK(atomic_load(&yield_turns) > 20000 / 12, "one that yields gets its turn next to many");
    CHECK(atomic_load(&hand_turns) > atomic_load(&yield_turns), "it lets the others go first");
    busy(32, 1, 0, NULL);
    CHECK(atomic_load(&yield_turns) > 20000 / 4, "many that yield get their turns");
    CHECK(atomic_load(&hand_turns) > 20000 / 4, "the others get every second one");
    /* More than the queue of a worker has room for. */
    const int many = 3 * (int)KR_QUEUE_SIZE;
    busy(many, 0, 0, NULL);
    CHECK(atomic_load(&yield_turns) < 120 * many, "each of many that yield gets its turns");
}

/* ---- What a worker gives back ---- */

#define BACK 32 /* so many are ready on the worker, and after them so many in the shared list */

static _Atomic(KrWait*) back_waits[2 * BACK];
static int back_order[2 * BACK];
static atomic_int back_next;
static atomic_int back_step; /* 1: those on the worker are ready, 2: the others too */

static void wakes_one(int i) {
    KrWait* w = atomic_load(&back_waits[i]);
    KrReady ready = {{NULL, NULL, 0}};
    CHECK(kr_wait_win(w, 7), "nobody else wakes it");
    kr_wait_wake_with(w, &ready);
    kr_ready_end(&ready);
}

static void waits_its_turn(void* args) {
    int me;
    memcpy(&me, args, sizeof(me));
    KrWait w;
    kr_wait_start(&w);
    atomic_store(&back_waits[me], &w);
    atomic_fetch_add(&arrived, 1);
    kr_wait(&w, KR_TIME_NEVER);
    back_order[atomic_fetch_add(&back_next, 1)] = me;
    atomic_fetch_add(&ended, 1);
}

static void wakes_them_here(void* args) {
    (void)args;
    for (int i = 0; i < BACK; i++) wakes_one(i);
    atomic_store(&back_step, 1);
    while (atomic_load(&back_step) != 2) sched_yield();
    atomic_fetch_add(&ended, 1);
}

static void workers_for(size_t processors) {
    kr_tasks_lock();
    kr_tasks.processors = processors;
    kr_tasks_allow();
    kr_sys_unlock(&kr_tasks.lock);
}

/* The same, and the watcher helps nobody. Each `kr_tasks_allow` lets it help again, and it calls that
 * itself if somebody has just asked it to look. */
static void workers_alone(size_t processors) {
    kr_tasks_lock();
    kr_tasks.processors = processors;
    kr_tasks_allow();
    atomic_store(&kr_tasks.look_helps, false);
    atomic_store(&kr_tasks.looks, false);
    kr_sys_unlock(&kr_tasks.lock);
}

static void* changes_room(void* unused) {
    while (atomic_load(&back_step) != 3) {
        workers_for(2);
        kr_time_sleep_ms(1);
        workers_for(1);
        kr_time_sleep_ms(1);
    }
    return unused;
}

#define PART 8

/* The first eight are ready on this worker, then eight in the shared list, then eight on this worker again. After that,
 * the worker has to sleep. */
static void readies_three_parts(void* args) {
    KrKind kind;
    memcpy(&kind, args, sizeof(kind));
    for (int i = 0; i < 3 * PART; i++) {
        KrWait* w = atomic_load(&back_waits[i]);
        while (atomic_load(&w->task->state) != KR_TASK_WAITS) sched_yield();
        CHECK(kr_wait_win(w, 7), "nobody else wakes it");
        atomic_store(&w->task->state, KR_TASK_RUNS);
        kr_task_ready_on(i / PART == 1 ? NULL : kr_worker_here(), w->task, kind);
    }
    workers_alone(0);
    atomic_store(&back_step, 1);
    atomic_fetch_add(&ended, 1);
}

static void three_parts(KrKind kind) {
    workers_alone(1);
    atomic_store(&back_next, 0);
    atomic_store(&back_step, 0);
    for (int i = 0; i < 3 * PART; i++) kr_spawn(waits_its_turn, &i, sizeof(i));
    wait_for(&arrived, 3 * PART);
    atomic_store(&arrived, 0);
    kr_spawn(readies_three_parts, &kind, sizeof(kind));
    while (atomic_load(&back_step) != 1 || atomic_load(&kr_tasks.awake) > 0) kr_time_sleep_ms(1);
    CHECK(atomic_load(&back_next) == 0, "nobody has had a turn yet");
    workers_alone(1);
    kr_tasks_look();
    all_end(3 * PART + 1);
    int wrong = 0;
    for (int i = 0; i < 3 * PART; i++) {
        for (int k = i + 1; k < 3 * PART; k++) wrong += back_order[i] / PART > back_order[k] / PART;
    }
    if (getenv("SHOW") != NULL) printf("three parts: %d of %d wrong\n", wrong, 3 * PART * PART);
    /* Now and then a worker takes from the shared list although it has tasks of its own. */
    CHECK(wrong < PART * PART / 2, "whoever was ready first goes first, on the worker and in the shared list");
}

#define EACH_TURNS 20

typedef struct Each {
    int me;
    KrKind kind; /* it is always ready again at once, in this queue */
} Each;

static atomic_int each_turns;
static atomic_int each_longest;

static void sleeps_each_turn(void* args) {
    Each e;
    memcpy(&e, args, sizeof(e));
    waits_its_turn(&e.me);
    for (int i = 0, last = 0; i < EACH_TURNS; i++) {
        int now = atomic_fetch_add(&each_turns, 1);
        if (i > 0 && now - last > atomic_load(&each_longest)) atomic_store(&each_longest, now - last);
        last = now;
        workers_alone(0); /* so its worker has to sleep after this turn */
        if (i == EACH_TURNS - 1) break;
        if (e.kind == KR_YIELDED) {
            kr_task_yield();
            continue;
        }
        KrWait w;
        kr_wait_start(&w);
        CHECK(kr_wait_win(&w, 7), "nobody else wakes it");
        if (e.kind == KR_FIRST) kr_wait_wake(&w);
        else wake_in_turn(&w);
        kr_wait(&w, KR_TIME_NEVER);
    }
}

/* So many tasks are always ready, and the only worker has to sleep after each turn. */
static void after_each_turn(int tasks, KrKind kind) {
    workers_alone(1);
    atomic_store(&back_next, 0);
    atomic_store(&each_turns, 0);
    atomic_store(&each_longest, 0);
    for (int i = 0; i < tasks; i++) {
        Each e = {i, kind};
        kr_spawn(sleeps_each_turn, &e, sizeof(e));
    }
    wait_for(&arrived, tasks);
    atomic_store(&arrived, 0);
    while (atomic_load(&kr_tasks.awake) > 0) kr_time_sleep_ms(1);
    workers_alone(0);
    for (int i = 0; i < tasks; i++) wakes_one(i);
    for (int turn = 0; turn < tasks * EACH_TURNS; turn++) {
        workers_alone(1);
        kr_tasks_look();
        while (atomic_load(&each_turns) == turn || atomic_load(&kr_tasks.awake) > 0) sched_yield();
    }
    all_end(tasks);
    workers_alone(1);
    int longest = atomic_load(&each_longest);
    if (getenv("SHOW") != NULL) printf("%d tasks, kind %d: one waited for %d turns\n", tasks, (int)kind, longest);
    CHECK(longest <= tasks, "everybody has a turn before the first one has another");
}

#define TAKEN 40
static int taken_order[TAKEN];
static atomic_bool taken_left; /* the worker had some that it had taken when it had to sleep */

/* The tasks begin in order. One of them sees that the worker has taken some that come after it, and then the worker has
 * to sleep. */
static void begins_in_order(void* args) {
    int me;
    memcpy(&me, args, sizeof(me));
    taken_order[atomic_fetch_add(&back_next, 1)] = me;
    if (atomic_load(&back_step) == 0 && !kr_queue_is_empty(&kr_worker_here()->ready[KR_TAKEN])) {
        atomic_store(&taken_left, true);
        workers_alone(0);
        atomic_store(&back_step, 1);
    }
    atomic_fetch_add(&ended, 1);
}

static void waits_for_the_rest(void* args) {
    (void)args;
    while (atomic_load(&back_step) != 0) sched_yield();
    atomic_fetch_add(&ended, 1);
}

/* New ones that a worker has taken in advance were ready before all in the shared list. If it has to sleep, they go
 * back to the front, and with one worker all begin in the order in which they were started. */
static void puts_back_taken(void) {
    int times = 0;
    for (int round = 0; round < 200 && times < 20; round++) {
        workers_alone(1);
        atomic_store(&back_next, 0);
        atomic_store(&back_step, -1);
        atomic_store(&taken_left, false);
        kr_spawn(waits_for_the_rest, NULL, 0);
        for (int i = 0; i < TAKEN; i++) kr_spawn(begins_in_order, &i, sizeof(i));
        atomic_store(&back_step, 0);
        /* If the system stops the worker at the wrong moment, it takes only one at a time. */
        while (atomic_load(&ended) < TAKEN + 1 && atomic_load(&back_step) == 0) kr_time_sleep_ms(0);
        if (atomic_load(&back_step) == 1) {
            while (atomic_load(&kr_tasks.awake) > 0) kr_time_sleep_ms(0);
            CHECK(atomic_load(&back_next) < TAKEN, "some have not begun yet");
            workers_alone(1);
            kr_tasks_look();
        }
        all_end(TAKEN + 1);
        times += atomic_load(&taken_left);
        for (int i = 0; i < TAKEN; i++) CHECK(taken_order[i] == i, "whoever was started first begins first");
    }
    CHECK(times == 20, "a worker takes several small ones");
}

/* A worker that has to sleep gives its tasks to the others. They were ready first, so they also go first. */
static void put_back(void) {
    workers_alone(1);
    for (int round = 0; round < 20; round++) {
        atomic_store(&back_next, 0);
        atomic_store(&back_step, 0);
        for (int i = 0; i < 2 * BACK; i++) kr_spawn(waits_its_turn, &i, sizeof(i));
        wait_for(&arrived, 2 * BACK);
        atomic_store(&arrived, 0);
        kr_spawn(wakes_them_here, NULL, 0);
        while (atomic_load(&back_step) != 1) kr_time_sleep_ms(1);
        workers_alone(0); /* so this worker has to sleep after its task */
        for (int i = BACK; i < 2 * BACK; i++) wakes_one(i);
        atomic_store(&back_step, 2);
        while (atomic_load(&kr_tasks.awake) > 0) kr_time_sleep_ms(1);
        CHECK(atomic_load(&back_next) == 0, "nobody has had a turn yet");
        workers_alone(1);
        kr_tasks_look();
        all_end(2 * BACK + 1);
        int wrong = 0;
        for (int i = 0, late = 0; i < 2 * BACK; i++) {
            if (back_order[i] >= BACK) late++;
            else wrong += late;
        }
        if (getenv("SHOW") != NULL) printf("%d of %d pairs are in the wrong order\n", wrong, BACK * BACK);
        /* Now and then a worker takes from the shared list although it has tasks of its own. */
        CHECK(wrong < BACK * BACK / 2, "those that were ready first go first");
    }
    const KrKind kinds[] = {KR_FIRST, KR_IN_TURN, KR_YIELDED};
    for (int round = 0; round < 10; round++) three_parts(KR_NEW);
    puts_back_taken();
    for (int i = 0; i < 3; i++) {
        for (int round = 0; round < 10; round++) three_parts(kinds[i]);
        for (int tasks = 2; tasks <= 10; tasks++) after_each_turn(tasks, kinds[i]);
    }
    /* A second worker wakes up and has to sleep again all the time, with tasks that are always ready. Those in
     * the shared list still get their turns. */
    pthread_t changes;
    CHECK(pthread_create(&changes, NULL, changes_room, NULL) == 0, "start a thread");
    int middle;
    busy(0, 8, 20, &middle);
    atomic_store(&back_step, 3);
    pthread_join(changes, NULL);
    CHECK(middle <= 64, "nobody waits forever at the end of the list");
}

/* ---- What a worker takes from another one ---- */

static KrWorker lends; /* nobody else knows it, so for the others its tasks are in no queue */

/* Three tasks are ready there when all other workers have gone to sleep. This one takes two of them. Its own task
 * does not end before one of the two has run. */
static void takes_two(void* args) {
    KrKind kind;
    memcpy(&kind, args, sizeof(kind));
    KrWorker* w = kr_worker_here();
    for (int i = 0; i < 3; i++) {
        KrWait* wait = atomic_load(&back_waits[i]);
        while (atomic_load(&wait->task->state) != KR_TASK_WAITS) sched_yield();
        CHECK(kr_wait_win(wait, 7), "nobody else wakes it");
        atomic_store(&wait->task->state, KR_TASK_RUNS);
        CHECK(kr_queue_push(&lends.ready[kind], wait->task), "there is room");
    }
    while (atomic_load(&kr_tasks.awake) > 1) sched_yield();
    KrTask* t = kr_worker_steal(w, &lends, kind);
    CHECK(t != NULL && kr_queue_len(&lends.ready[kind]) == 1, "it takes half of them");
    /* Not longer: after KR_TASKS_IDLE_MS a worker that sleeps ends, and then somebody looks anyway. */
    int64_t end = kr_time_timer_ns() + (int64_t)KR_TASKS_IDLE_MS / 2 * 1000000;
    while (atomic_load(&ended) == 0 && kr_time_timer_ns() < end) sched_yield();
    CHECK(atomic_load(&ended) == 1, "another worker wakes up for the second one");
    kr_task_ready_on(w, t, kind);
    kr_task_ready_on(w, kr_queue_pop(&lends.ready[kind]), kind);
    atomic_fetch_add(&ended, 1);
}

static void stolen(void) {
    workers_for(2);
    const KrKind kinds[] = {KR_FIRST, KR_IN_TURN, KR_YIELDED};
    for (int round = 0; round < 60; round++) {
        atomic_store(&back_next, 0);
        for (int i = 0; i < 3; i++) kr_spawn(waits_its_turn, &i, sizeof(i));
        wait_for(&arrived, 3);
        atomic_store(&arrived, 0);
        kr_spawn(takes_two, &kinds[round % 3], sizeof(kinds[0]));
        all_end(4);
    }
}

/* ---- Mistakes ---- */

static int raced;

static void races(void* args) {
    (void)args;
    /* Otherwise one could end before the other starts, and then it is no race. This gives
     * no order that ThreadSanitizer could see. */
    atomic_fetch_add_explicit(&arrived, 1, memory_order_relaxed);
    while (atomic_load_explicit(&arrived, memory_order_relaxed) < 2) kr_task_yield();
    for (int i = 0; i < 1000; i++) {
        raced++;
        kr_task_yield();
    }
}

static void leaks(void* args) {
    (void)args;
    char* volatile lost = (char*)malloc(100);
    CHECK(lost != NULL, "memory");
    lost = NULL;
}

static int endless(int n) {
    volatile char part[1000];
    part[n % 1000] = (char)n;
    return n < 0 ? 0 : endless(n + 1) + part[n % 1000];
}

static KR_NOINLINE int large_arrays(int n) {
    volatile char part[3 << 20];
    part[n] = (char)n;
    return n > 100 ? part[n] : large_arrays(n + 1) + part[n];
}

static void overflow(void* args) {
    int what;
    memcpy(&what, args, sizeof(what));
    for (int i = 0; i < 100; i++) kr_task_yield();
    kr_task_sleep_ms(5);
    printf("%d", what == 0 ? endless(0) : large_arrays(0));
}

static void waits_for_all(void* args) {
    (void)args;
    kr_tasks_wait(-1);
}

static void panics(const char* what) {
    if (strcmp(what, "places") == 0) places_all_wait();
    if (strcmp(what, "last_place") == 0) places_after_the_last();
    if (strncmp(what, "os_", 3) == 0) {
        int which = strcmp(what, "os_arrays") == 0;
        if (strcmp(what, "os_wait") == 0) kr_spawn_os(waits_for_all, NULL, 0);
        else kr_spawn_os(overflow, &which, sizeof(which));
        kr_tasks_wait(-1);
        return;
    }
    int which = strcmp(what, "arrays") == 0;
    /* Others that have ended, so that it gets a used stack. */
    for (int i = 0; i < 20; i++) kr_spawn(takes_none, NULL, 0);
    kr_tasks_wait(-1);
    for (int i = 0; i < 20; i++) spawn_at_gate();
    kr_spawn(overflow, &which, sizeof(which));
    kr_tasks_wait(-1);
}

/* ---- visitors ---- */

/* A task that serves visitors, and all that comes from it, belong together. */
static atomic_int served;
static atomic_bool may_end;

static void served_ends(void* args) {
    (void)args;
    kr_task_sleep_ms(20);
    CHECK(kr_serves_here(), "it belongs to them");
    atomic_fetch_add(&served, 1);
}

static void served_thread(void* args) {
    CHECK(kr_serves_here(), "a thread belongs to them too");
    kr_spawn(served_ends, NULL, 0);
    served_ends(args);
}

static void served_task(void* args) {
    int depth;
    memcpy(&depth, args, sizeof(depth));
    CHECK(kr_serves_here(), "it belongs to them");
    if (depth > 0) {
        depth--;
        kr_spawn(served_task, &depth, sizeof(depth));
    } else {
        kr_spawn_os(served_thread, NULL, 0);
    }
    served_ends(NULL);
}

static void serves(void* args) {
    CHECK(!kr_serves_here(), "not yet");
    kr_task_serves();
    kr_task_serves(); /* once more changes nothing */
    CHECK(kr_serves_here(), "now it does");
    kr_spawn(served_task, args, sizeof(int));
}

static void never_ends(void* args) {
    (void)args;
    CHECK(!kr_serves_here(), "it belongs to `main`");
    while (!atomic_load(&may_end)) kr_task_sleep_ms(1);
}

static void serves_soon(void* args) {
    int spins;
    memcpy(&spins, args, sizeof(spins));
    for (volatile int i = 0; i < spins; i++) {}
    kr_task_serves();
    for (volatile int i = 0; i < 200; i++) {}
    atomic_fetch_add(&served, 1);
}

static void visitors(void) {
    CHECK(!kr_serves_here(), "`main` doesn't");
    CHECK(kr_tasks_wait_for(true, 0), "there are none");
    kr_spawn(never_ends, NULL, 0);
    kr_spawn_os(never_ends, NULL, 0);
    for (int round = 1; round <= 3; round++) {
        int depth = 3;
        kr_spawn(serves, &depth, sizeof(depth));
        /* It counts in `left` until it says so itself. */
        while (atomic_load(&served) < 6 * (round - 1) + 1) kr_task_sleep_ms(1);
        CHECK(kr_tasks_wait_for(true, STUCK_MS), "all that belong to them end");
        CHECK(atomic_load(&served) == 6 * round, "it has waited for all of them");
        CHECK(!kr_tasks_wait(0), "the others go on");
    }
    atomic_store(&may_end, true);
    CHECK(kr_tasks_wait(STUCK_MS), "now all of them end");
    /* A task moves from one counter to the other. Whoever waits for all never sees both empty in between. */
    for (int i = 0; i < 20000; i++) {
        atomic_store(&served, 0);
        const int spins = i % 400;
        kr_spawn(serves_soon, &spins, sizeof(spins));
        while (!kr_tasks_wait(0)) {}
        CHECK(atomic_load(&served) == 1, "it has waited");
    }
}

int main(int argc, char** argv) {
    const char* mode = argc > 1 ? argv[1] : "";
    /* "net_storm" is "storm", while one of the threads waits for connections. */
    if (strncmp(mode, "net_", 4) == 0) {
        CHECK(kr_poll_open() == 0, "epoll or kqueue");
        mode += 4;
    }
    if (strcmp(mode, "moves") == 0) {
        moving();
    } else if (strcmp(mode, "registers") == 0) {
        registers();
    } else if (strcmp(mode, "many") == 0) {
        many();
    } else if (strcmp(mode, "storm") == 0) {
        storm();
    } else if (strcmp(mode, "wakes") == 0) {
        wakes();
    } else if (strcmp(mode, "blocked") == 0) {
        blocked();
    } else if (strcmp(mode, "full") == 0) {
        full();
    } else if (strcmp(mode, "places") == 0) {
        places();
    } else if (strcmp(mode, "lowered") == 0) {
        lowered();
    } else if (strcmp(mode, "limits") == 0) {
        limits();
    } else if (strcmp(mode, "os_threads") == 0) {
        own_threads();
    } else if (strcmp(mode, "memory") == 0) {
        memory();
    } else if (strcmp(mode, "below") == 0) {
        below();
    } else if (strcmp(mode, "parked") == 0) {
        parked();
    } else if (strcmp(mode, "running") == 0) {
        running();
    } else if (strcmp(mode, "turns") == 0) {
        turns();
    } else if (strcmp(mode, "quiet") == 0) {
        quiet();
    } else if (strcmp(mode, "order") == 0) {
        order();
    } else if (strcmp(mode, "put_back") == 0) {
        put_back();
    } else if (strcmp(mode, "stolen") == 0) {
        stolen();
    } else if (strcmp(mode, "news") == 0) {
        news();
    } else if (strcmp(mode, "reuse") == 0) {
        reuse();
    } else if (strcmp(mode, "visitors") == 0) {
        visitors();
    } else if (strcmp(mode, "race") == 0) {
        for (int i = 0; i < 2; i++) kr_spawn(races, NULL, 0);
        kr_tasks_wait(-1);
    } else if (strcmp(mode, "leak") == 0) {
        kr_spawn(leaks, NULL, 0);
        kr_tasks_wait(-1);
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
