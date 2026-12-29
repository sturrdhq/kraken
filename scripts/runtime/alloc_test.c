/* Stress test for the default allocator in src/runtime.rs, with real threads.
 *
 *   alloc_test handoff   one thread allocates, another frees
 *   alloc_test swap      threads swap blocks of every size and check contents
 *   alloc_test exits     thousands of short threads that end holding memory
 *   alloc_test order     exact reuse rules on one thread
 *   alloc_test own       threads get back the blocks that they freed, and then those of others
 *   alloc_test crowd     more threads than places, all at once
 *   alloc_test mixed     one thread uses every size again and again
 *   alloc_test sizes     each round needs another size, on one thread and on many
 *   alloc_test keep-here   small blocks are kept while large ones come and go
 *   alloc_test keep-there  the same, but another thread frees the large ones
 *   alloc_test large     threads grow, shrink and swap blocks of many MB
 *   alloc_test large-last  threads need the same few sizes again and again
 *   alloc_test large-sizes  many sizes in turn, and all places are taken
 *   alloc_test large-direct  a kept block behind another, and addresses that look the same
 *   alloc_test large-once  one block grows, and leaves little behind
 *   alloc_test large-turn  many blocks grow in turn, and leave little behind
 *   alloc_test large-behind  zeros and growing blocks take kept pages behind them
 *   alloc_test large-again  many blocks grow one after the other
 *   alloc_test large-zeros  the same with a new block of zeros for each size
 *
 * Each test runs in its own process, so its memory use can be measured. At the
 * end, every byte taken from the system for small blocks must be in
 * the shared lists exactly once. A leak or a block in two lists breaks the sum.
 *
 * Add -DSCALE=N to do N times more work.
 */
#define _POSIX_C_SOURCE 200809L
/* As in kraken_rt.h, which only comes after these headers. */
#if defined(__APPLE__)
#define _DARWIN_C_SOURCE 1
#else
#define _GNU_SOURCE 1
#endif
#include <pthread.h>
#include <stdatomic.h>
#include <stdlib.h>
#include <sys/mman.h>
#include <sys/resource.h>

static atomic_size_t slab_bytes;
static atomic_long large_live;
static atomic_long mapped_live;

static void* counted_malloc(size_t n) {
    /* The tests never ask for this much, so it can only be a slab. */
    if (n >= 256u * 1024u) atomic_fetch_add(&slab_bytes, n);
    else atomic_fetch_add(&large_live, 1);
    return malloc(n);
}
static void* counted_calloc(size_t a, size_t b) {
    atomic_fetch_add(&large_live, 1);
    return calloc(a, b);
}
static void counted_free(void* p) {
    if (p != NULL) atomic_fetch_sub(&large_live, 1);
    free(p);
}
/* Only on macOS do large blocks come from `mmap`. */
#if defined(__APPLE__)
static atomic_long mapped_calls;
static void* counted_mmap(void* place, size_t n, int allowed, int flags, int file, off_t at) {
    void* p = mmap(place, n, allowed, flags, file, at);
    if (p != MAP_FAILED) atomic_fetch_add(&mapped_live, (long)n);
    atomic_fetch_add(&mapped_calls, 1);
    return p;
}
static int counted_munmap(void* p, size_t n) {
    atomic_fetch_sub(&mapped_live, (long)n);
    return munmap(p, n);
}
#define mmap counted_mmap
#define munmap counted_munmap
#endif

#define KR_FAST_ALLOC
#define malloc counted_malloc
#define calloc counted_calloc
#define free counted_free
#include "kraken_rt.h"
#include "most_memory.h"

#ifndef SCALE
#define SCALE 1
#endif

#define MIB ((size_t)1024 * 1024)

#define CHECK(cond, ...)                          \
    do {                                          \
        if (!(cond)) {                            \
            fprintf(stderr, "FAILED: " __VA_ARGS__); \
            fprintf(stderr, " (line %d)\n", __LINE__); \
            exit(1);                              \
        }                                         \
    } while (0)

static uint32_t next_random(uint32_t* s) {
    *s ^= *s << 13;
    *s ^= *s >> 17;
    *s ^= *s << 5;
    return *s;
}

static pthread_t start(void* (*fn)(void*), void* arg) {
    pthread_t t;
    CHECK(pthread_create(&t, NULL, fn, arg) == 0, "pthread_create");
    return t;
}

static void join(pthread_t t) {
    CHECK(pthread_join(t, NULL) == 0, "pthread_join");
}

static size_t list_len(void* list) {
    size_t n = 0;
    for (; list != NULL; list = kr_block_word(list, 0)) n++;
    return n;
}

/* Adds up the lists of one size in a place, and checks the links in both directions. */
static size_t place_blocks(const char* test, const KrPlace* p, size_t c) {
    size_t blocks = 0;
    void* newer = NULL;
    for (void* b = p->newest[c]; newer != p->oldest[c]; b = kr_block_word(b, 1)) {
        CHECK(b != NULL, "%s: the newest list leads to the oldest one", test);
        size_t n = list_len(b);
        CHECK(n >= 2 && n <= kr_batch_len(c) + 1u, "%s: a list of size %zu in a place has %zu blocks", test, c * 16, n);
        CHECK(newer == NULL || kr_block_word(kr_block_word(b, 0), 1) == newer, "%s: link to the newer list", test);
        blocks += n;
        newer = b;
    }
    CHECK((p->newest[c] == NULL) == (p->oldest[c] == NULL), "%s: only one end of the lists", test);
    return blocks;
}

/* Only the main thread is left. Gives back what it holds, then adds up every
 * list. */
static void check_all_returned(const char* test) {
    kr_thread_exit(&kr_tls);
    size_t total = 0;
    for (size_t c = 1; c < KR_CLASSES; c++) {
        KrSharedClass* sh = &kr_shared[c];
        size_t blocks = 0, ready = 0;
        for (size_t i = 0; i < KR_PLACES; i++) {
            CHECK(kr_places[i].threads == 0, "%s: a thread that ended still has a place", test);
            size_t n = place_blocks(test, &kr_places[i], c);
            blocks += n;
            if (n > 0) ready |= (size_t)1 << i;
        }
        for (void* b = sh->lists; b != NULL; b = kr_block_word(b, 1)) {
            size_t n = list_len(b);
            CHECK(n <= kr_batch_len(c), "%s: a list of size %zu has %zu blocks", test, c * 16, n);
            blocks += n;
            ready |= KR_ENDED;
        }
        size_t loose = list_len(sh->loose);
        CHECK(loose == sh->loose_len && loose < kr_batch_len(c), "%s: loose count", test);
        blocks += loose;
        if (loose > 0) ready |= KR_ENDED;
        CHECK(ready == atomic_load(&sh->ready), "%s: ready bits", test);
        total += blocks * c * 16u;
    }
    for (KrSlabRest* r = kr_slab_rests; r != NULL; r = r->next) total += r->size;
    size_t taken = atomic_load(&slab_bytes);
    CHECK(total == taken, "%s: took %zu bytes from the system, lists hold %zu", test, taken, total);
    CHECK(atomic_load(&large_live) == 0, "%s: large blocks leaked", test);
}

/* ---- handoff ------------------------------------------------------------- */

#define RING 1024u
static _Atomic(void*) ring[RING];

static size_t handoff_size(size_t i) {
    static const size_t sizes[] = {16, 24, 48, 100, 256, 512};
    return sizes[i % 6u];
}

static void* handoff_free(void* arg) {
    size_t n = *(size_t*)arg;
    for (size_t i = 0; i < n; i++) {
        void* p;
        while ((p = atomic_load_explicit(&ring[i % RING], memory_order_acquire)) == NULL) sched_yield();
        atomic_store_explicit(&ring[i % RING], NULL, memory_order_release);
        size_t v;
        memcpy(&v, p, sizeof(v));
        CHECK(v == i, "handoff: block %zu holds %zu", i, v);
        kr_free(p, handoff_size(i));
    }
    return NULL;
}

static void handoff(void) {
    size_t n = (size_t)1000000 * SCALE, bytes = 0;
    pthread_t t = start(handoff_free, &n);
    for (size_t i = 0; i < n; i++) {
        size_t size = handoff_size(i);
        void* p = kr_xmalloc(size);
        memcpy(p, &i, sizeof(i));
        bytes += size;
        while (atomic_load_explicit(&ring[i % RING], memory_order_acquire) != NULL) sched_yield();
        atomic_store_explicit(&ring[i % RING], p, memory_order_release);
    }
    join(t);
    size_t used = atomic_load(&slab_bytes);
    printf("handoff: passed %zu MiB between threads using %.2f MiB\n", bytes / MIB,
           (double)used / (double)MIB);
    CHECK(used <= 2u * MIB, "handoff: memory grew to %zu bytes", used);
    check_all_returned("handoff");
}

/* ---- swap ---------------------------------------------------------------- */

#define SLOTS 512u

typedef struct Block {
    size_t size;
    uint32_t tag;
} Block; /* followed by bytes that depend on `tag` */

static _Atomic(Block*) slots[SLOTS];

static size_t pick_size(uint32_t r) {
    return (r & 15u) == 0 ? 513u + (r >> 4) % 200u : 16u + (r >> 4) % 497u;
}

static void fill(Block* b, size_t size, uint32_t tag) {
    b->size = size;
    b->tag = tag;
    memset(b + 1, (int)(uint8_t)tag, size - sizeof(Block));
}

static void check_block(const Block* b) {
    const uint8_t* p = (const uint8_t*)(b + 1);
    for (size_t i = 0; i < b->size - sizeof(Block); i++) {
        CHECK(p[i] == (uint8_t)b->tag, "swap: a block was changed by someone else");
    }
}

static void* swap_worker(void* arg) {
    uint32_t rng = *(uint32_t*)arg;
    for (size_t i = 0; i < (size_t)60000 * SCALE; i++) {
        uint32_t r = next_random(&rng);
        size_t size = pick_size(next_random(&rng));
        Block* b;
        if (r % 4u == 0) {
            b = (Block*)kr_xcalloc(1, size);
            const uint8_t* p = (const uint8_t*)b;
            for (size_t j = 0; j < size; j++) CHECK(p[j] == 0, "swap: calloc gave old bytes");
        } else {
            b = (Block*)kr_xmalloc(size);
        }
        CHECK(((uintptr_t)b & 15u) == 0, "swap: block is not aligned");
        fill(b, size, r);
        if (r % 7u == 0) {
            size_t grown = pick_size(next_random(&rng));
            size_t kept = (size < grown ? size : grown) - sizeof(Block);
            b = (Block*)kr_xrealloc(b, size, grown);
            const uint8_t* p = (const uint8_t*)(b + 1);
            for (size_t j = 0; j < kept; j++) CHECK(p[j] == (uint8_t)r, "swap: realloc lost bytes");
            fill(b, grown, r);
        }
        b = atomic_exchange_explicit(&slots[(r >> 8) % SLOTS], b, memory_order_acq_rel);
        if (b != NULL) {
            check_block(b);
            kr_free(b, b->size);
        }
    }
    return NULL;
}

static void swap(void) {
    enum { THREADS = 6 };
    pthread_t t[THREADS];
    uint32_t seeds[THREADS];
    for (uint32_t i = 0; i < THREADS; i++) {
        seeds[i] = 77u + i * 1000003u;
        t[i] = start(swap_worker, &seeds[i]);
    }
    for (int i = 0; i < THREADS; i++) join(t[i]);
    for (size_t i = 0; i < SLOTS; i++) {
        Block* b = atomic_exchange(&slots[i], NULL);
        if (b == NULL) continue;
        check_block(b);
        kr_free(b, b->size);
    }
    check_all_returned("swap");
    printf("swap: ok\n");
}

/* ---- exits --------------------------------------------------------------- */

/* Each thread frees what an earlier thread left and leaves blocks for a later
 * one, so blocks always outlive the thread that allocated them. */
static void* exits_worker(void* arg) {
    uint32_t rng = (uint32_t)(uintptr_t)arg * 2654435761u | 1u;
    for (int i = 0; i < 300; i++) {
        uint32_t r = next_random(&rng);
        size_t size = pick_size(next_random(&rng));
        Block* b = (Block*)kr_xmalloc(size);
        fill(b, size, r);
        b = atomic_exchange_explicit(&slots[(r >> 8) % SLOTS], b, memory_order_acq_rel);
        if (b != NULL) {
            check_block(b);
            kr_free(b, b->size);
        }
    }
    return NULL;
}

/* A thread that only frees, and one that does nothing at all. */
static void* exits_free_only(void* arg) {
    Block* b = atomic_exchange(&slots[(uintptr_t)arg % SLOTS], NULL);
    if (b != NULL) kr_free(b, b->size);
    return NULL;
}
static void* exits_idle(void* arg) {
    return arg;
}

static void exits(void) {
    enum { AT_ONCE = 8 };
    for (uintptr_t round = 0; round < 250u * SCALE; round++) {
        pthread_t t[AT_ONCE];
        for (uintptr_t i = 0; i < AT_ONCE; i++) {
            void* id = (void*)(round * AT_ONCE + i + 1u);
            t[i] = start(i == 0 ? exits_free_only : i == 1 ? exits_idle : exits_worker, id);
        }
        for (int i = 0; i < AT_ONCE; i++) join(t[i]);
    }
    size_t used = atomic_load(&slab_bytes);
    printf("exits: %d threads used %.2f MiB\n", 250 * SCALE * AT_ONCE, (double)used / (double)MIB);
    CHECK(used <= 8u * MIB, "exits: memory grew to %zu bytes", used);
    for (size_t i = 0; i < SLOTS; i++) {
        Block* b = atomic_exchange(&slots[i], NULL);
        if (b != NULL) kr_free(b, b->size);
    }
    check_all_returned("exits");
}

/* ---- order --------------------------------------------------------------- */

static void order(void) {
    /* The block freed last is used first. */
    void* a = kr_xmalloc(40);
    void* b = kr_xmalloc(40);
    kr_free(a, 40);
    kr_free(b, 40);
    CHECK(kr_xmalloc(33) == b, "order: same size class, newest block first");
    CHECK(kr_xmalloc(48) == a, "order: then the one before it");
    kr_free(a, 40);
    kr_free(b, 40);

    /* Freeing and allocating the same amount again takes no new memory and gives
     * the blocks back in reverse, however the amount lines up with the batch
     * size. */
    enum { MOST = 1200 };
    static void* p[MOST];
    for (size_t c = 1; c < KR_CLASSES; c++) {
        for (size_t n = 1; n <= MOST; n = n * 3u / 2u + 1u) {
            for (size_t i = 0; i < n; i++) p[i] = kr_xmalloc(c * 16u);
            for (size_t i = 0; i < n; i++) kr_free(p[i], c * 16u);
            size_t before = kr_tls.slab_rem;
            size_t slabs = atomic_load(&slab_bytes);
            for (int round = 0; round < 3; round++) {
                for (size_t i = n; i-- > 0;) {
                    void* q = kr_xmalloc(c * 16u);
                    CHECK(q == p[i], "order: %zu blocks of %zu bytes, wrong order", n, c * 16u);
                }
                for (size_t i = 0; i < n; i++) kr_free(p[i], c * 16u);
            }
            CHECK(before == kr_tls.slab_rem && slabs == atomic_load(&slab_bytes),
                  "order: %zu blocks of %zu bytes used new memory", n, c * 16u);
        }
    }
    check_all_returned("order");

    /* The state still works after the thread has given everything back. */
    size_t used = 0;
    while (kr_shared[4].lists != NULL || kr_shared[4].loose != NULL) {
        CHECK(used < MOST, "order: blocks of ended threads are not used");
        p[used++] = kr_xmalloc(64);
    }
    CHECK((atomic_load(&kr_shared[4].ready) & KR_ENDED) == 0, "order: ready bit of ended threads");
    while (used > 0) kr_free(p[--used], 64);
    for (int i = 0; i < 1000; i++) p[i] = kr_xmalloc(64);
    for (int i = 0; i < 1000; i++) kr_free(p[i], 64);
    check_all_returned("order, second time");
    printf("order: ok\n");
}

/* ---- own ----------------------------------------------------------------- */

enum { OWN_THREADS = 8, OWN_BATCHES = 10, OWN_BLOCKS = OWN_BATCHES * 256 };
static void* own_blocks[OWN_THREADS][OWN_BLOCKS];
static atomic_size_t own_turn;

/* The threads take turns, so the order is the same in every run. */
static void own_begin(size_t id, size_t step) {
    while (atomic_load_explicit(&own_turn, memory_order_acquire) != step * OWN_THREADS + id) sched_yield();
}
static void own_end(void) {
    atomic_fetch_add_explicit(&own_turn, 1u, memory_order_release);
}

static void* own_worker(void* arg) {
    size_t id = (size_t)(uintptr_t)arg;
    void** mine = own_blocks[id];
    size_t step = 0;
    own_begin(id, step++);
    for (size_t i = 0; i < OWN_BLOCKS; i++) mine[i] = kr_xmalloc(64);
    own_end();
    for (int round = 0; round < 3; round++) {
        own_begin(id, step++);
        for (size_t i = 0; i < OWN_BLOCKS; i++) kr_free(mine[i], 64);
        own_end();
        own_begin(id, step++);
        for (size_t i = OWN_BLOCKS; i-- > 0;) {
            CHECK(kr_xmalloc(64) == mine[i], "own: thread %zu got a block that another one freed", id);
        }
        own_end();
    }
    own_begin(id, step++);
    for (size_t i = 0; i < OWN_BLOCKS; i++) kr_free(mine[i], 64);
    own_end();

    /* The first thread needs more than its own. The others keep up to two batches
     * each, and all the rest must be used before new memory. */
    own_begin(id, step++);
    if (id == 0) {
        size_t before = kr_tls.slab_rem, slabs = atomic_load(&slab_bytes);
        size_t n = OWN_BLOCKS + (OWN_THREADS - 1) * (OWN_BATCHES - 2) * 256;
        void** p = (void**)kr_xmalloc(n * sizeof(void*));
        for (size_t i = 0; i < n; i++) p[i] = kr_xmalloc(64);
        CHECK(before == kr_tls.slab_rem && slabs == atomic_load(&slab_bytes), "own: new memory while others had free blocks");
        CHECK(p[OWN_BLOCKS - 1] == mine[0], "own: the thread's own blocks come first");
        CHECK(p[OWN_BLOCKS] == own_blocks[1][255], "own: then the oldest list of the next thread");
        for (size_t i = 0; i < n; i++) kr_free(p[i], 64);
        kr_free(p, n * sizeof(void*));
    }
    own_end();
    own_begin(id, step++); /* All stay until here, so that nobody gets the place of another one. */
    own_end();
    return NULL;
}

static void own(void) {
    pthread_t t[OWN_THREADS];
    for (size_t i = 0; i < OWN_THREADS; i++) t[i] = start(own_worker, (void*)(uintptr_t)i);
    for (int i = 0; i < OWN_THREADS; i++) join(t[i]);
    check_all_returned("own");
    printf("own: ok\n");
}

/* ---- crowd --------------------------------------------------------------- */

enum { CROWD = 100, CROWD_HOLDS = 600 };
static atomic_int crowd_here;
static atomic_int crowd_most;

/* There are more threads than places, so some share one. They take and give back whole
 * lists of a few sizes, swap blocks, and end at different times. */
static void* crowd_worker(void* arg) {
    size_t id = (size_t)(uintptr_t)arg;
    uint32_t rng = 99u + (uint32_t)id * 7919u;
    kr_free(kr_xmalloc(16), 16); /* now it has a place */
    int here = atomic_fetch_add(&crowd_here, 1) + 1;
    int most = atomic_load(&crowd_most);
    while (here > most && !atomic_compare_exchange_weak(&crowd_most, &most, here)) {}
    if (id < CROWD) {
        while (atomic_load(&crowd_most) < CROWD) sched_yield();
    }
    static const size_t sizes[] = {48, 512, 496, 64};
    Block** mine = (Block**)calloc(CROWD_HOLDS, sizeof(Block*));
    CHECK(mine != NULL, "crowd: calloc");
    for (size_t round = 0; round < 40u * SCALE; round++) {
        size_t size = sizes[(id + round / 8u) % 4u];
        size_t n = 1u + next_random(&rng) % CROWD_HOLDS;
        for (size_t i = 0; i < n; i++) {
            mine[i] = (Block*)kr_xmalloc(size);
            fill(mine[i], size, next_random(&rng));
        }
        for (size_t i = 0; i < n; i++) {
            Block* b = mine[i];
            uint32_t r = next_random(&rng);
            if (r % 2u == 0) b = atomic_exchange_explicit(&slots[(r >> 8) % SLOTS], b, memory_order_acq_rel);
            if (b == NULL) continue;
            check_block(b);
            kr_free(b, b->size);
        }
    }
    free(mine);
    atomic_fetch_sub(&crowd_here, 1);
    return NULL;
}

static void crowd(void) {
    for (uintptr_t round = 0; round < 3; round++) {
        pthread_t t[CROWD];
        for (uintptr_t i = 0; i < CROWD; i++) t[i] = start(crowd_worker, (void*)(round * CROWD + i));
        for (int i = 0; i < CROWD; i++) join(t[i]);
    }
    for (size_t i = 0; i < SLOTS; i++) {
        Block* b = atomic_exchange(&slots[i], NULL);
        if (b == NULL) continue;
        check_block(b);
        kr_free(b, b->size);
    }
    check_all_returned("crowd");
    printf("crowd: %d threads at once used %.2f MiB\n", CROWD, (double)atomic_load(&slab_bytes) / (double)MIB);
}

/* ---- mixed --------------------------------------------------------------- */

/* The same blocks are allocated and freed each round, but in a random order.
 * Blocks of one size must not use new memory while other blocks wait. */
static void mixed(void) {
    enum { COUNT = 32 * 700, ROUNDS = 60 };
    static struct { void* p; size_t size; } b[COUNT];
    size_t needed = 0;
    for (size_t i = 0; i < COUNT; i++) {
        b[i].size = (i % 32u + 1u) * 16u;
        needed += b[i].size;
    }
    uint32_t rng = 5;
    for (int round = 0; round < ROUNDS * SCALE; round++) {
        for (int step = 0; step < 2; step++) {
            for (size_t i = COUNT - 1; i > 0; i--) {
                size_t j = next_random(&rng) % (i + 1u);
                void* p = b[i].p;
                size_t size = b[i].size;
                b[i] = b[j];
                b[j].p = p;
                b[j].size = size;
            }
            for (size_t i = 0; i < COUNT; i++) {
                if (step == 0) b[i].p = kr_xmalloc(b[i].size);
                else kr_free(b[i].p, b[i].size);
            }
        }
    }
    size_t used = atomic_load(&slab_bytes) - kr_tls.slab_rem;
    printf("mixed: needed %.2f MiB, used %.2f MiB\n", (double)needed / (double)MIB,
           (double)used / (double)MIB);
    CHECK(used <= needed + needed / 4u, "mixed: memory grew to %zu bytes", used);
    check_all_returned("mixed");
}

/* ---- sizes --------------------------------------------------------------- */

enum { SIZES_COUNT = 4000, SIZES_THREADS = 40, SIZES_BLOCKS = 700 };

/* Each round needs blocks of another size, and frees them in the order of `way`: 0 as they were made, 1 the other way round,
 * 2 in a random order, 3 like 0 but some of them go to other threads. */
static void sizes_round(Block** b, size_t count, size_t size, unsigned way, uint32_t* rng) {
    for (size_t i = 0; i < count; i++) {
        b[i] = (Block*)kr_xmalloc(size);
        fill(b[i], size, next_random(rng));
    }
    for (size_t i = count - 1u; way == 2 && i > 0; i--) {
        size_t j = next_random(rng) % (i + 1u);
        Block* one = b[i];
        b[i] = b[j];
        b[j] = one;
    }
    for (size_t i = 0; i < count; i++) {
        Block* one = b[way == 1 ? count - 1u - i : i];
        if (way == 3 && i % 64u == 0) {
            one = atomic_exchange_explicit(&slots[next_random(rng) % SLOTS], one, memory_order_acq_rel);
            if (one == NULL) continue;
        }
        check_block(one);
        kr_free(one, one->size);
    }
}

static void* sizes_worker(void* arg) {
    uint32_t rng = 7u + (uint32_t)(uintptr_t)arg * 7919u;
    Block** b = (Block**)calloc(SIZES_BLOCKS, sizeof(Block*));
    CHECK(b != NULL, "sizes: calloc");
    for (int round = 0; round < 60 * SCALE; round++) {
        uint32_t r = next_random(&rng);
        sizes_round(b, SIZES_BLOCKS, (1u + (r >> 4) % 32u) * 16u, r % 4u, &rng);
    }
    free(b);
    return NULL;
}

/* Freed blocks that lie side by side have to become blocks of another size, before a thread takes new memory. */
static void sizes(void) {
    static Block* b[SIZES_COUNT];
    uint32_t rng = 3;
    for (size_t round = 0; round < 64; round++) {
        sizes_round(b, SIZES_COUNT, (1u + round * 5u % 32u) * 16u, round < 32u ? 0 : 1, &rng);
    }
    size_t used = atomic_load(&slab_bytes) - kr_tls.slab_rem;
    size_t largest = (size_t)SIZES_COUNT * 512u;
    printf("sizes: the largest round needed %.2f MiB, all used %.2f MiB\n", (double)largest / (double)MIB,
           (double)used / (double)MIB);
    /* With new memory for each size it would be more than 16 times as much. */
    CHECK(used <= 8u * largest, "sizes: memory grew to %zu bytes", used);

    pthread_t t[SIZES_THREADS];
    for (uintptr_t i = 0; i < SIZES_THREADS; i++) t[i] = start(sizes_worker, (void*)i);
    for (int i = 0; i < SIZES_THREADS; i++) join(t[i]);
    for (size_t i = 0; i < SLOTS; i++) {
        Block* one = atomic_exchange(&slots[i], NULL);
        if (one == NULL) continue;
        check_block(one);
        kr_free(one, one->size);
    }
    check_all_returned("sizes");
}

/* ---- keep ---------------------------------------------------------------- */

/* Each step keeps one small block, which needs new memory now and then, and uses
 * some large blocks for a moment. The new memory must not go to large blocks
 * while freed large blocks wait. */
#define KEEP_STEPS ((size_t)20000 * SCALE)
#define KEEP_HERE 60u  /* large blocks in each step, freed by the same thread */
#define KEEP_THERE 32u /* the same, freed by another thread */

static size_t keep_there_size(size_t i) {
    return i % KEEP_THERE == KEEP_THERE - 1u ? 496u : 512u;
}

static void* keep_free(void* arg) {
    for (size_t i = 0; i < KEEP_STEPS * KEEP_THERE; i++) {
        void* p;
        while ((p = atomic_load_explicit(&ring[i % RING], memory_order_acquire)) == NULL) sched_yield();
        atomic_store_explicit(&ring[i % RING], NULL, memory_order_release);
        kr_free(p, keep_there_size(i));
    }
    return arg;
}

static void keep_done(const char* where, void** kept) {
    size_t used = atomic_load(&slab_bytes);
    printf("keep: freed on %s, kept %.2f MiB, used %.2f MiB\n", where,
           (double)(KEEP_STEPS * 16u) / (double)MIB, (double)used / (double)MIB);
    CHECK(used <= KEEP_STEPS * 16u + 4u * MIB, "keep: memory grew to %zu bytes", used);
    for (size_t i = 0; i < KEEP_STEPS; i++) kr_free(kept[i], 16);
    check_all_returned("keep");
}

static void keep_here(void** kept) {
    for (size_t step = 0; step < KEEP_STEPS; step++) {
        void* large[KEEP_HERE];
        kept[step] = kr_xmalloc(16);
        for (size_t i = 0; i < KEEP_HERE; i++) large[i] = kr_xmalloc(512);
        for (size_t i = 0; i < KEEP_HERE; i++) kr_free(large[i], 512);
    }
    keep_done("the same thread", kept);
}

static void keep_there(void** kept) {
    pthread_t t = start(keep_free, NULL);
    for (size_t step = 0; step < KEEP_STEPS; step++) {
        kept[step] = kr_xmalloc(16);
        for (size_t i = 0; i < KEEP_THERE; i++) {
            size_t n = step * KEEP_THERE + i;
            void* p = kr_xmalloc(keep_there_size(n));
            while (atomic_load_explicit(&ring[n % RING], memory_order_acquire) != NULL) sched_yield();
            atomic_store_explicit(&ring[n % RING], p, memory_order_release);
        }
    }
    join(t);
    keep_done("another thread", kept);
}

/* ---- large --------------------------------------------------------------- */

#define LARGE_MOST (24 * MIB)
#define LARGE_THREADS 3u

typedef struct Large {
    uint8_t* ptr;
    size_t size;
    uint32_t seed;
} Large;

static pthread_mutex_t large_lock = PTHREAD_MUTEX_INITIALIZER;
static Large large_swap[2];

/* One byte in each 1,000 is enough to see a page that is missing or wrong. */
static void large_fill(Large* l, size_t from) {
    for (size_t i = (from + 999u) / 1000u * 1000u; i < l->size; i += 1000u) l->ptr[i] = (uint8_t)(i / 1000u * 7u + l->seed);
    if (l->size > from) l->ptr[l->size - 1u] = (uint8_t)((l->size - 1u) / 1000u * 7u + l->seed);
}

static void large_check(const Large* l, size_t size) {
    for (size_t i = 0; i < size; i += 1000u) {
        CHECK(l->ptr[i] == (uint8_t)(i / 1000u * 7u + l->seed), "large: byte %zu of %zu is wrong", i, l->size);
    }
}

static size_t large_size(uint32_t* s) {
    /* Often exactly at the size where another kind of block begins, or next to it. */
    if (next_random(s) % 4u == 0) return MIB / 16u - 1u + next_random(s) % 3u;
    return 1u + (size_t)next_random(s) % (next_random(s) % 3u == 0 ? MIB : LARGE_MOST);
}

static void* large_thread(void* arg) {
    uint32_t s = (uint32_t)(uintptr_t)arg * 7919u;
    Large l = {NULL, 0, 0};
    for (size_t step = 0; step < 150u * SCALE; step++) {
        uint32_t what = next_random(&s) % 6u;
        if (l.ptr == NULL || what == 0) {
            large_check(&l, l.size);
            kr_free(l.ptr, l.size);
            l = (Large){NULL, large_size(&s), next_random(&s)};
            if (next_random(&s) % 2u == 0) {
                l.ptr = (uint8_t*)kr_xcalloc(l.size, 1);
                for (size_t i = 0; i < l.size; i += 1000u) CHECK(l.ptr[i] == 0, "large: byte %zu isn't 0", i);
            } else {
                l.ptr = (uint8_t*)kr_xmalloc(l.size);
            }
            large_fill(&l, 0);
        } else if (what == 1) {
            /* Another thread goes on with this block. */
            Large* other = &large_swap[next_random(&s) % 2u];
            pthread_mutex_lock(&large_lock);
            Large mine = l;
            l = *other;
            *other = mine;
            pthread_mutex_unlock(&large_lock);
            large_check(&l, l.size);
        } else {
            size_t old = l.size;
            size_t size = what == 2 ? large_size(&s) : old * 2u <= LARGE_MOST ? old * 2u : old / 3u + 1u;
            l.ptr = (uint8_t*)kr_xrealloc(l.ptr, old, size);
            l.size = size;
            large_check(&l, old < size ? old : size);
            large_fill(&l, 0);
        }
    }
    kr_free(l.ptr, l.size);
    return NULL;
}

/* The same few sizes again and again, and a few blocks at the same time. */
static void* large_last_thread(void* arg) {
    uint32_t s = (uint32_t)(uintptr_t)arg * 7919u;
    enum { HELD = 11 };
    Large held[HELD] = {{NULL, 0, 0}};
    for (size_t step = 0; step < 1500u * SCALE; step++) {
        /* Sometimes only one or two of them change, sometimes all. */
        Large* l = &held[next_random(&s) % (step / 100u % 3u == 0 ? 2u : HELD)];
        large_check(l, l->size);
        if (l->ptr != NULL && l->size < 8u * 16384u && next_random(&s) % 3u == 0) {
            l->ptr = (uint8_t*)kr_xrealloc(l->ptr, l->size, l->size + 16384u);
            large_check(l, l->size);
            l->size += 16384u;
            large_fill(l, 0);
            continue;
        }
        kr_free(l->ptr, l->size);
        *l = (Large){NULL, (4u + next_random(&s) % 4u) * 16384u, next_random(&s)};
        bool zeros = next_random(&s) % 4u == 0;
        l->ptr = (uint8_t*)(zeros ? kr_xcalloc(l->size, 1) : kr_xmalloc(l->size));
        for (size_t i = 0; zeros && i < l->size; i += 1000u) CHECK(l->ptr[i] == 0, "large-last: byte %zu isn't 0", i);
        large_fill(l, 0);
    }
    for (size_t i = 0; i < HELD; i++) {
        large_check(&held[i], held[i].size);
        kr_free(held[i].ptr, held[i].size);
    }
    return NULL;
}

/* The bytes in all kept blocks. */
static size_t large_kept(void) {
    size_t kept = 0;
#if defined(__APPLE__)
    for (size_t i = 0; i < KR_KEPT; i++) kept += kr_kept[i].ptr != NULL ? kr_kept[i].size : 0;
    for (size_t i = 0; i < KR_LAST; i++) kept += kr_last[i] != NULL ? i << 14 : 0;
    for (size_t i = 0; i < KR_RESTS; i++) kept += kr_rest[i].size;
    CHECK(kept > 0 && kept == kr_kept_bytes && kept <= KR_KEPT_BYTES, "%zu bytes are kept, %zu counted", kept, kr_kept_bytes);
#endif
    return kept;
}

/* All places are taken by small blocks. Then a program needs many sizes in turn, like a server with a buffer for each
 * request. After a few rounds, each size has to find its own block again. */
static void large_sizes(void) {
#if defined(__APPLE__)
    enum { SMALL = 600, SIZES = 64, WARM = 4, ROUNDS = 50 };
    static uint8_t* small[SMALL];
    static uint8_t* own[SIZES];
    for (size_t i = 0; i < SMALL; i++) small[i] = (uint8_t*)kr_xmalloc((4u + i % 5u) * 16384u);
    for (size_t i = 0; i < SMALL; i += 2u) kr_free(small[i], (4u + i % 5u) * 16384u);
    CHECK(kr_kept_count == KR_KEPT, "large-sizes: only %zu places are taken", kr_kept_count);
    for (size_t round = 0; round < ROUNDS; round++) {
        for (size_t k = 0; k < SIZES; k++) {
            size_t size = (5u + k) * 16384u;
            uint8_t* p = (uint8_t*)kr_xmalloc(size);
            CHECK(round < WARM || p == own[k], "large-sizes: round %zu, size %zu has another block", round, size);
            own[k] = p;
            p[0] = 1;
            p[size - 1u] = 1;
            kr_free(p, size);
        }
    }
    large_kept();
    /* Two blocks of one size: only one has a place of its own. The other has to stay too, and a small one goes. */
    size_t size = 150u * 16384u;
    uint8_t* wall = (uint8_t*)kr_xmalloc(size + 16384u);
    uint8_t* a = (uint8_t*)kr_xmalloc(size);
    uint8_t* wall2 = (uint8_t*)kr_xmalloc(size + 16384u);
    uint8_t* b = (uint8_t*)kr_xmalloc(size);
    long live = atomic_load(&mapped_live);
    kr_free(a, size);
    kr_free(b, size);
    large_kept();
    live = atomic_load(&mapped_live) - live;
    CHECK(live < 0 && live > -(long)size, "large-sizes: %ld bytes went back to the system", -live);
    live = atomic_load(&mapped_live);
    a = (uint8_t*)kr_xmalloc(size);
    b = (uint8_t*)kr_xmalloc(size);
    CHECK(atomic_load(&mapped_live) == live, "large-sizes: a large block went away, and the small ones stayed");
    kr_free(a, size);
    kr_free(b, size);
    /* A very large block that is needed again and again stays too, and small ones go for it. */
    CHECK(kr_kept_bytes > 3u * KR_HUGE, "large-sizes: only %zu bytes are kept", kr_kept_bytes);
    size_t before = kr_kept_bytes;
    kr_free(kr_xmalloc(KR_HUGE), KR_HUGE);
    CHECK(large_kept() <= before, "large-sizes: %zu bytes are kept, %zu before", kr_kept_bytes, before);
    long calls = atomic_load(&mapped_calls);
    for (size_t i = 0; i < 20u; i++) kr_free(kr_xmalloc(KR_HUGE), KR_HUGE);
    calls = atomic_load(&mapped_calls) - calls;
    CHECK(calls == 0, "large-sizes: the very large block came from the system %ld times", calls);
    kr_free(wall, size + 16384u);
    kr_free(wall2, size + 16384u);
    for (size_t i = 1; i < SMALL; i += 2u) kr_free(small[i], (4u + i % 5u) * 16384u);
    large_kept();
#endif
}

/* Two cases that need another thread at the right moment, or addresses that are far apart, so they are built by hand. */
static void large_direct(void) {
#if defined(__APPLE__)
    const size_t u = 16384;
    /* A block whose bytes have to be 0 grows into a kept one that is full of ones. */
    uint8_t* p = kr_map(NULL, 10u * u);
    memset(p, 0, 6u * u);
    memset(p + 6u * u, 255, 4u * u);
    kr_large_keep((KrLarge){p + 6u * u, 4u * u});
    uint8_t* q = (uint8_t*)kr_large_resize((KrLarge){p, 6u * u}, 10u * u, true);
    CHECK(q == p, "large-direct: the block has moved");
    for (size_t i = 0; i < 10u * u; i++) CHECK(q[i] == 0, "large-direct: byte %zu isn't 0", i);
    /* One that can't grow there moves to another kept block, and its new bytes have to be 0 too. */
    p = kr_map(NULL, 40u * u);
    memset(p, 0, 6u * u);
    memset(p + 20u * u, 255, 20u * u);
    kr_large_keep((KrLarge){p + 20u * u, 20u * u});
    q = (uint8_t*)kr_large_resize((KrLarge){p, 6u * u}, 20u * u, true);
    CHECK(q == p + 20u * u, "large-direct: the block didn't move to the kept one");
    for (size_t i = 0; i < 20u * u; i++) CHECK(q[i] == 0, "large-direct: byte %zu isn't 0 after the move", i);
    kr_large_settle_all();
    while (kr_kept_count > 0) kr_kept_bytes -= kr_large_cut(0, SIZE_MAX).size;
    /* A kept block whose page number has the same lowest 32 bits as the end of ours, and one like that at the start. The
     * thread checker doesn't allow memory that far away. */
#if !defined(__has_feature) || !__has_feature(thread_sanitizer)
    uint8_t* a = kr_map(NULL, 24u * u);
    size_t apart = (size_t)1 << 44;
    int fixed = MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED;
    CHECK(mmap(a, 8u * u, PROT_NONE, fixed, -1, 0) == a, "large-direct: no wall in front");
    CHECK(mmap(a + 16u * u, 8u * u, PROT_NONE, fixed, -1, 0) == a + 16u * u, "large-direct: no wall behind");
    uint8_t* ours = a + 8u * u;
    uint8_t* front = a + apart;
    uint8_t* back = a + 16u * u + apart;
    CHECK(mmap(front, 8u * u, PROT_READ | PROT_WRITE, fixed, -1, 0) == front, "large-direct: no memory in front");
    CHECK(mmap(back, 8u * u, PROT_READ | PROT_WRITE, fixed, -1, 0) == back, "large-direct: no memory behind");
    CHECK(kr_page(front + 8u * u) == kr_page(ours) && kr_page(back) == kr_page(ours + 8u * u), "large-direct: other bits");
    kr_large_keep((KrLarge){front, 8u * u});
    kr_large_settle_all();
    kr_large_keep((KrLarge){back, 8u * u});
    kr_large_settle_all();
    CHECK(kr_large_behind(ours + 8u * u, 1, 8u * u) == 0, "large-direct: took a block that isn't behind");
    kr_large_keep((KrLarge){ours, 8u * u});
    kr_large_settle_all();
    size_t kept = 0;
    for (size_t i = 0; i < kr_kept_count; i++) {
        CHECK(kr_kept[i].size == 8u * u, "large-direct: a block with %zu bytes is kept", kr_kept[i].size);
        kept += kr_kept[i].size;
    }
    CHECK(kr_kept_count == 3u && kept == kr_kept_bytes, "large-direct: %zu blocks, %zu bytes", kr_kept_count, kept);
#endif
#endif
}

static void large(void* (*thread)(void*)) {
    pthread_t t[LARGE_THREADS];
    long before = atomic_load(&mapped_live);
    for (size_t i = 0; i < LARGE_THREADS; i++) t[i] = start(thread, (void*)(uintptr_t)(i + 1u));
    for (size_t i = 0; i < LARGE_THREADS; i++) join(t[i]);
    for (size_t i = 0; i < 2u; i++) kr_free(large_swap[i].ptr, large_swap[i].size);
    size_t kept = large_kept();
    long live = atomic_load(&mapped_live) - before;
    CHECK(live == (long)kept, "large: %ld bytes came from the system, %zu are kept", live, kept);
}

static void needs_little(const char* test, size_t limit) {
#if !defined(KR_SANITIZER_ACTIVE)
    size_t most = most_memory();
    CHECK(most < limit, "%s: needed %zu bytes", test, most);
#else
    (void)test;
    (void)limit;
#endif
}

/* The bytes in use and the program itself. If blocks of 4 MB came from `malloc` on macOS, this would need 4 MB more. */
static void large_once(void) {
    size_t size = 8;
    uint8_t* p = (uint8_t*)kr_xmalloc(size);
    for (; size < 8u * MIB; size *= 2u) {
        memset(p, 1, size);
        p = (uint8_t*)kr_xrealloc(p, size, size * 2u);
    }
    memset(p, 1, 5u * MIB + MIB / 2u);
    needs_little("large-once", 8u * MIB + MIB / 2u);
    kr_free(p, size);
}

/* Many blocks that grow in turn. On macOS, each one leaves its last block of `malloc` behind, and that has to be a small
 * one. */
static void large_turn(void) {
    enum { BLOCKS = 100 };
    static uint8_t* p[BLOCKS];
    size_t size = 32;
    for (size_t i = 0; i < BLOCKS; i++) p[i] = (uint8_t*)kr_xmalloc(size);
    for (; size < MIB / 2u; size *= 2u) {
        for (size_t i = 0; i < BLOCKS; i++) {
            memset(p[i], (int)i, size);
            p[i] = (uint8_t*)kr_xrealloc(p[i], size, size * 2u);
        }
    }
    for (size_t i = 0; i < BLOCKS; i++) {
        for (size_t k = 0; k < size / 2u; k += 1000u) CHECK(p[i][k] == i, "large-turn: byte %zu of block %zu is wrong", k, i);
        memset(p[i], (int)i, size / 16u * 15u);
    }
#if defined(__APPLE__)
    needs_little("large-turn", 66u * MIB); /* 47 MB are in use. */
#endif
    for (size_t i = 0; i < BLOCKS; i++) kr_free(p[i], size);
}

/* On macOS, a block that is split leaves its rest right behind it, and both get it back: a block that grows, and one of
 * zeros that is a bit larger than a kept one. */
static void large_behind(void) {
    for (size_t round = 0; round < 40u; round++) {
        size_t whole = 8u * MIB;
        size_t part = whole / 8u * (1u + round % 6u);
        uint8_t* p = (uint8_t*)kr_xmalloc(whole);
        memset(p, 255, whole);
        kr_free(p, whole);
        /* It takes the first part of the kept block. */
        uint8_t* first = (uint8_t*)kr_xmalloc(part);
        memset(first, 255, part);
        kr_free(first, part);
        size_t size = part + part / 5u + round;
        uint8_t* zeros = (uint8_t*)kr_xcalloc(1, size);
        for (size_t i = 0; i < size; i += 509u) CHECK(zeros[i] == 0, "large-behind: byte %zu isn't 0", i);
        CHECK(zeros[size - 1u] == 0, "large-behind: the last byte isn't 0");
        memset(zeros, (int)round, size);
        zeros = (uint8_t*)kr_xrealloc(zeros, size, whole);
        for (size_t i = 0; i < size; i += 509u) CHECK(zeros[i] == (uint8_t)round, "large-behind: byte %zu is wrong", i);
        memset(zeros, 255, whole);
        zeros = (uint8_t*)kr_xrealloc(zeros, whole, part);
        CHECK(zeros[part - 1u] == 255, "large-behind: a smaller block lost bytes");
        kr_free(zeros, part);
    }
    needs_little("large-behind", 64u * MIB);
}

/* On macOS, `realloc` and `free` alone need more than 250 MB for this. */
static void large_again(void) {
    for (size_t round = 0; round < 64u; round++) {
        size_t size = 8;
        uint8_t* p = (uint8_t*)kr_xmalloc(size);
        for (; size < 16u * MIB; size *= 2u) {
            memset(p, (int)round, size);
            p = (uint8_t*)kr_xrealloc(p, size, size * 2u);
        }
        CHECK(p[0] == round && p[size / 2u - 1u] == round, "large-again: wrong bytes");
        memset(p, 1, 12u * MIB);
        kr_free(p, size);
    }
    needs_little("large-again", 64u * MIB);
}

static void large_zeros(void) {
    for (size_t round = 0; round < 64u; round++) {
        size_t size = 1u * MIB;
        uint8_t* p = (uint8_t*)kr_xcalloc(1, size);
        while (size < 16u * MIB) {
            memset(p, 255, size);
            uint8_t* larger = (uint8_t*)kr_xcalloc(2, size);
            for (size_t i = 0; i < size * 2u; i += 1021u) CHECK(larger[i] == 0, "large-zeros: byte %zu isn't 0", i);
            CHECK(larger[size * 2u - 1u] == 0, "large-zeros: the last byte isn't 0");
            kr_free(p, size);
            p = larger;
            size *= 2u;
        }
        memset(p, 255, size);
        kr_free(p, size);
    }
    needs_little("large-zeros", 64u * MIB);
}

static void* kept_blocks[KEEP_STEPS];

int main(int argc, char** argv) {
    const char* mode = argc > 1 ? argv[1] : "";
    if (strcmp(mode, "order") == 0) order();
    else if (strcmp(mode, "own") == 0) own();
    else if (strcmp(mode, "crowd") == 0) crowd();
    else if (strcmp(mode, "mixed") == 0) mixed();
    else if (strcmp(mode, "sizes") == 0) sizes();
    else if (strcmp(mode, "keep-here") == 0) keep_here(kept_blocks);
    else if (strcmp(mode, "keep-there") == 0) keep_there(kept_blocks);
    else if (strcmp(mode, "handoff") == 0) handoff();
    else if (strcmp(mode, "swap") == 0) swap();
    else if (strcmp(mode, "exits") == 0) exits();
    else if (strcmp(mode, "large") == 0) large(large_thread);
    else if (strcmp(mode, "large-last") == 0) large(large_last_thread);
    else if (strcmp(mode, "large-sizes") == 0) large_sizes();
    else if (strcmp(mode, "large-direct") == 0) large_direct();
    else if (strcmp(mode, "large-once") == 0) large_once();
    else if (strcmp(mode, "large-turn") == 0) large_turn();
    else if (strcmp(mode, "large-behind") == 0) large_behind();
    else if (strcmp(mode, "large-again") == 0) large_again();
    else if (strcmp(mode, "large-zeros") == 0) large_zeros();
    else {
        fprintf(stderr, "usage: alloc_test handoff|swap|exits|order|own|crowd|mixed|sizes|keep-here|keep-there|large|large-last|large-sizes|large-direct|large-once|large-turn|large-behind|large-again|large-zeros\n");
        return 2;
    }
    return 0;
}
