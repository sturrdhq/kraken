/* Tests what the runtime does when a thread runs out of stack.
 *
 *   stack_test recurse         endless recursion on the main thread
 *   stack_test big             large arrays on the main thread
 *   stack_test thread-recurse  the same two on another thread
 *   stack_test thread-big
 *   stack_test many            eight threads run out of stack at the same moment
 *   stack_test clash           a frame that is larger than the rest of the stack and
 *                              the guard below it, with another thread's data next
 *   stack_test wild            a bad pointer, which is not a stack overflow
 *   stack_test thread-wild     the same on another thread
 *   stack_test near            a bad pointer to 1 MB below the stack
 *   stack_test sent            another process sends SIGSEGV
 *   stack_test threads         2,000 threads start and end, and leave nothing
 *   stack_test bounds          the runtime knows where the main stack is
 *
 * All but the last two must end the program. The test in src/runtime.rs checks how.
 */
#include "kraken_rt.h"
#include <errno.h>
#include <pthread.h>
#include <signal.h>
#include <stdatomic.h>
#include <sys/mman.h>
#include <unistd.h>

#define CHECK(ok, what)                                        \
    do {                                                       \
        if (!(ok)) {                                           \
            fprintf(stderr, "FAILED: %s (line %d)\n", what, __LINE__); \
            exit(1);                                           \
        }                                                      \
    } while (0)

static volatile int never = 0;

/* Threads that still have to get close to the end of their stack. */
static atomic_int waiting_for = 0;

static void wait_near_the_end(uintptr_t here) {
#if !defined(KR_SANITIZER_ACTIVE)
    static _Thread_local bool waited = false;
    if (waited || here > kr_stack_guard.low + 32 * 1024) return;
    waited = true;
    atomic_fetch_sub(&waiting_for, 1);
    while (atomic_load(&waiting_for) > 0) {}
#endif
    (void)here;
}

KR_NOINLINE static int recurse(int n) {
    volatile char some[200];
    some[n % 200] = (char)n;
    wait_near_the_end((uintptr_t)some);
    if (never) return 0;
    return recurse(n + 1) + some[(n + 1) % 200];
}

/* Writes the far end first, as a Kraken array does. */
KR_NOINLINE static int big(void) {
    volatile char large[12 * 1024 * 1024];
    for (size_t i = 0; i < sizeof(large); i += 4096) large[i] = 1;
    return large[0];
}

KR_NOINLINE static int wild(void) {
    int* volatile bad = (int*)16;
    *bad = 1;
    return 0;
}

#if !defined(KR_SANITIZER_ACTIVE)
KR_NOINLINE static int near(void) {
    char* bad = (char*)(kr_stack_guard.low - 1024 * 1024);
    /* Under an emulator, something else can be here. */
    mmap(bad, 16384, PROT_NONE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED, -1, 0);
    *(volatile char*)bad = 1;
    return 0;
}

static int bounds(void) {
    KrStackGuard g = kr_stack_guard;
    struct rlimit limit;
    CHECK(getrlimit(RLIMIT_STACK, &limit) == 0, "getrlimit");
    size_t size = g.high - g.low;
    CHECK(size + 65536 > limit.rlim_cur && size < limit.rlim_cur + 65536, "wrong stack size");
#if defined(__linux__)
    char line[1000];
    FILE* maps = fopen("/proc/self/maps", "r");
    CHECK(maps != NULL, "/proc/self/maps");
    while (fgets(line, sizeof(line), maps)) {
        uintptr_t from, to;
        if (!strstr(line, "[stack]") || sscanf(line, "%" SCNxPTR "-%" SCNxPTR, &from, &to) != 2) continue;
        /* Under an emulator, this can be the emulator's stack. */
        if ((uintptr_t)line < from || (uintptr_t)line >= to) continue;
        CHECK(to == g.high, "wrong end of the stack");
    }
    fclose(maps);
#endif
    printf("ok\n");
    return 0;
}
#else
static int near(void) { return wild(); }
static int bounds(void) { return 0; }
#endif

typedef int (*Job)(void);
static int recurse_from_0(void) { return recurse(0); }

static void* guarded(void* arg) {
    kr_stack_guard_start();
    int r = (*(Job*)arg)();
    kr_stack_guard_end();
    return r ? arg : NULL;
}

static void on_threads(Job job, int count) {
    pthread_t t[8];
    atomic_store(&waiting_for, count);
    for (int i = 0; i < count; i++) CHECK(pthread_create(&t[i], NULL, guarded, &job) == 0, "start");
    for (int i = 0; i < count; i++) pthread_join(t[i], NULL);
}

/* Below this thread's stack is one guard, and right below that is data of another
 * thread. The large array reaches past both. On Linux only a program built with
 * -fstack-clash-protection notices the guard. macOS always checks. */
#define CLASH_DATA ((size_t)2 * 1024 * 1024)
#define CLASH_GUARD ((size_t)64 * 1024)
#define CLASH_STACK ((size_t)512 * 1024)

KR_NOINLINE static int clash_job(void) {
    volatile char large[1024 * 1024];
    for (size_t i = 0; i < 65536; i++) large[i] = 1;
    return large[0];
}

static void clash(void) {
    size_t size = CLASH_DATA + CLASH_GUARD + CLASH_STACK;
    char* data = (char*)mmap(NULL, size, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    CHECK(data != MAP_FAILED, "mmap");
    CHECK(mprotect(data + CLASH_DATA, CLASH_GUARD, PROT_NONE) == 0, "mprotect");
    pthread_attr_t attr;
    pthread_t t;
    Job job = clash_job;
    CHECK(pthread_attr_init(&attr) == 0, "attr");
    CHECK(pthread_attr_setstack(&attr, data + CLASH_DATA + CLASH_GUARD, CLASH_STACK) == 0, "stack");
    CHECK(pthread_create(&t, &attr, guarded, &job) == 0, "start");
    pthread_join(t, NULL);
    for (size_t i = 0; i < CLASH_DATA; i++) CHECK(data[i] == 0, "another thread's data changed");
    CHECK(false, "the array fitted, so this tested nothing");
}

static void* start_and_end(void* arg) {
    kr_stack_guard_start();
#if !defined(KR_SANITIZER_ACTIVE)
    KrStackGuard g = kr_stack_guard;
    stack_t now;
    CHECK(g.own != NULL && g.low != 0, "no guard on this thread");
    CHECK((uintptr_t)&g > g.low && (uintptr_t)&g < g.high, "wrong stack");
    CHECK(sigaltstack(NULL, &now) == 0 && now.ss_sp == g.own, "handler stack not used");
    kr_stack_guard_end();
    CHECK(kr_stack_guard.own == NULL && kr_stack_guard.low == 0, "guard not removed");
    CHECK(sigaltstack(NULL, &now) == 0 && (now.ss_flags & SS_DISABLE), "handler stack still used");
    *(void**)arg = g.own;
#else
    kr_stack_guard_end();
    (void)arg;
#endif
    return NULL;
}

static void threads(void) {
    void* own = NULL;
    for (int i = 0; i < 2000; i++) {
        pthread_t t;
        CHECK(pthread_create(&t, NULL, start_and_end, &own) == 0, "start");
        pthread_join(t, NULL);
        /* Only memory that is gone gives this error. */
        if (own) CHECK(msync(own, 1, MS_ASYNC) != 0 && errno == ENOMEM, "handler stack not freed");
    }
    printf("ok\n");
}

int main(int argc, char** argv) {
    const char* mode = argc > 1 ? argv[1] : "";
    if (strcmp(mode, "recurse") == 0) return recurse(0);
    else if (strcmp(mode, "big") == 0) return big();
    else if (strcmp(mode, "thread-recurse") == 0) on_threads(recurse_from_0, 1);
    else if (strcmp(mode, "thread-big") == 0) on_threads(big, 1);
    else if (strcmp(mode, "many") == 0) on_threads(recurse_from_0, 8);
    else if (strcmp(mode, "clash") == 0) clash();
    else if (strcmp(mode, "wild") == 0) return wild();
    else if (strcmp(mode, "near") == 0) return near();
    else if (strcmp(mode, "bounds") == 0) return bounds();
    else if (strcmp(mode, "thread-wild") == 0) on_threads(wild, 1);
    else if (strcmp(mode, "sent") == 0) {
        kill(getpid(), SIGSEGV);
        sleep(5);
    } else if (strcmp(mode, "threads") == 0) threads();
    else {
        fprintf(stderr, "usage: stack_test recurse|big|thread-recurse|thread-big|many|clash|"
                        "wild|thread-wild|near|sent|threads|bounds\n");
        return 2;
    }
    return 0;
}
