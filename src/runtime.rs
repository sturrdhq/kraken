//! Self-contained C11 runtime header (`kraken_rt.h`) embedded into generated C files.
//! Zero external dependencies beyond standard C11 libc + `<math.h>`.

pub static KRAKEN_RUNTIME_H: &str = concat!(
    r#"#define _POSIX_C_SOURCE 200809L
/* The signal handler below needs more than POSIX has. */
#if defined(__APPLE__) && !defined(_DARWIN_C_SOURCE)
#define _DARWIN_C_SOURCE 1
#elif defined(__linux__) && !defined(_GNU_SOURCE)
#define _GNU_SOURCE 1
#endif
#include <errno.h>
#include <fcntl.h>
#include <float.h>
#include <inttypes.h>
#include <limits.h>
#include <math.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include <errno.h>
#include <poll.h>
#include <sys/stat.h>
#include <sys/uio.h>
#include <time.h>
#if defined(__linux__)
#include <stdio_ext.h>
#include <sys/random.h>
#endif

/* ============================================================================
 * Kraken C11 Runtime (v0.1)
 * ============================================================================ */

/* Like the flag in `c_flags`, for somebody who compiles this file with other flags. */
#if defined(__clang__)
#pragma STDC FP_CONTRACT OFF
#endif

typedef __int128 kr_i128;
typedef unsigned __int128 kr_u128;

#ifndef __has_builtin
#define __has_builtin(x) 0
#endif
#if __has_builtin(__builtin_popcountg)
#define KR_COUNT_ONES_128(x) __builtin_popcountg((kr_u128)(x))
#else
#define KR_COUNT_ONES_128(x) (__builtin_popcountll((uint64_t)((kr_u128)(x) >> 64)) + __builtin_popcountll((uint64_t)(x)))
#endif

#if defined(__GNUC__) || defined(__clang__)
#define KR_UNUSED __attribute__((unused))
#define KR_NOINLINE __attribute__((noinline))
/* For small helpers in loops, too. `clang` keeps a helper as a call if it takes the loop for one that hardly ever runs, as
 * after many `if`s in a long function. Then the place in the text goes through memory in every step: 1251 ns for a
 * text of 1000 bytes instead of 294. Measure before you use it: the slice of a text got slower with it in loops that were good. */
#define KR_INLINE static inline __attribute__((always_inline))
#define KR_COLD __attribute__((cold))
#define KR_HIDDEN __attribute__((visibility("hidden")))
/* A function that never crashes, or only in a way that ends the whole program. */
#define KR_CALM __attribute__((nothrow))
#define KR_LIKELY(x) __builtin_expect(!!(x), 1)
#define KR_UNLIKELY(x) __builtin_expect(!!(x), 0)
#else
#define KR_UNUSED
#define KR_NOINLINE
#define KR_INLINE static inline
#define KR_COLD
#define KR_HIDDEN
#define KR_CALM
#define KR_LIKELY(x) (x)
#define KR_UNLIKELY(x) (x)
#endif
/* For code where the size counts and the time doesn't. */
#if defined(__has_attribute)
#if __has_attribute(minsize)
#define KR_COMPACT __attribute__((minsize))
#endif
#endif
#if !defined(KR_COMPACT)
#define KR_COMPACT
#endif
/* Two calls of such a function never become one. So each has a place of its own for the list of functions. */
#if defined(__has_attribute)
#if __has_attribute(nomerge)
#define KR_NOMERGE __attribute__((nomerge))
#endif
#endif
#if !defined(KR_NOMERGE)
#define KR_NOMERGE
#endif
/* A parameter that leads to a value that is the function's own. It keeps no pointer to it. */
#if defined(__has_attribute)
#if __has_attribute(noescape)
#define KR_ITS_OWN * restrict __attribute__((noescape))
#endif
#endif
#if !defined(KR_ITS_OWN)
#define KR_ITS_OWN * restrict
#endif
/* All of what a `&` points to can be read as long as the function runs. Only x86-64 is told, see `param` in codegen_c.rs. */
#if !defined(KR_READABLE)
#if defined(__x86_64__)
#define KR_READABLE static 1
#else
#define KR_READABLE
#endif
#endif
/* A call of such a function never becomes a jump, also not if it is the last thing that a function does. So the function
   that called it is still there for the message of a crash. */
#if defined(__has_attribute)
#if __has_attribute(not_tail_called)
#define KR_KEEPS_CALLER __attribute__((not_tail_called))
#endif
#endif
#if !defined(KR_KEEPS_CALLER)
#define KR_KEEPS_CALLER
#endif
/* In such a function, no call becomes a jump. It gives back the result of another one as it is, or gives a part of its own
   argument on, and would be missing in the message of a crash. */
#if defined(__has_attribute)
#if __has_attribute(disable_tail_calls)
#define KR_NO_JUMPS __attribute__((disable_tail_calls))
#endif
#endif
#if !defined(KR_NO_JUMPS)
#define KR_NO_JUMPS
#endif
/* These tell the compiler what is always true and what never runs, so that it can leave out a test. */
#if defined(__OPTIMIZE__) && defined(__GNUC__)
#define KR_ALWAYS(c) do { if (!(c)) __builtin_unreachable(); } while (0)
#define KR_NEVER __builtin_unreachable()
/* Behind an `if`, so that it stays a branch and becomes no conditional move. */
#define KR_KEEP_BRANCH __asm__ volatile("")
/* After a call, so that it doesn't become a jump. */
#define KR_COMES_BACK __asm__ volatile("")
#else
#define KR_ALWAYS(c) ((void)0)
#define KR_NEVER kr_fatal("unreachable")
#define KR_KEEP_BRANCH ((void)0)
#define KR_COMES_BACK ((void)0)
#endif
/* Fills `count` slots of a `Deque` that are empty with junk, so that reading one by mistake shows. Only without `-O`, or
 * with `-DKR_JUNK_IN_SLOTS` for tests. */
#if !defined(__OPTIMIZE__) || defined(KR_JUNK_IN_SLOTS)
#define KR_EMPTIED(slots, count) memset((slots), 0xAA, (count) * sizeof *(slots))
#define KR_EXPECTS_EMPTY(is_empty) do { if (!(is_empty)) kr_fatal("a slot isn't empty"); } while (0)
#else
#define KR_EMPTIED(slots, count) ((void)0)
#define KR_EXPECTS_EMPTY(is_empty) ((void)0)
#endif
/* `(KrOpt_x){true, value}` where a `KrOpt_x` has no `is_some` would put `true` into the value. */
#if defined(__clang__)
#pragma clang diagnostic error "-Wexcess-initializers"
#endif

#if defined(__SANITIZE_ADDRESS__) || defined(__SANITIZE_THREAD__)
#define KR_SANITIZER_ACTIVE 1
#elif defined(__has_feature)
#if __has_feature(address_sanitizer) || __has_feature(thread_sanitizer) || \
    __has_feature(memory_sanitizer) || __has_feature(leak_sanitizer)
#define KR_SANITIZER_ACTIVE 1
#endif
#endif

#define KR_I128_MIN ((kr_i128)((kr_u128)1 << 127))
#define KR_I128_MAX ((kr_i128)(((kr_u128)1 << 127) - 1))
#define KR_U128_MAX (~(kr_u128)0)

/* What happens after the message of a crash. If the program can start tasks, only the task ends: `kr_crash` in
   KRAKEN_SYNC_H closes what it owned. In all other programs, everything ends. */
#if defined(KR_CLEANS_UP)
#if !defined(KR_CRASH_LINK)
#define KR_CRASH_LINK static
#endif
KR_CRASH_LINK _Noreturn void kr_crash(void);
#endif

"#,
    include_str!("runtime/writer_hooks.h"),
    r#"
#if !defined(KR_CLEANS_UP) && defined(KR_WRITERS)
KR_UNUSED KR_COLD static _Noreturn void kr_crash(void) {
    kr_writers_crash(false);
    abort();
}
#elif !defined(KR_CLEANS_UP)
#define kr_crash abort
#endif

/* Shows the functions that led here, with the place of each call. `src/runtime/calls.c` does that, if the compiler has
   added it with the table that it needs. It is in a file of its own, so that not every build has to compile it.
   `has_place` says that the message has the place of the crash already. */
KR_COLD static void kr_calls_show(bool has_place);
#if defined(KR_SHOWS_CALLS)
/* The stack in use ends at `high`, or 0 if that isn't known. While a task does something on the stack of its worker, the
   functions that led there are on its own stack, from `above_low` to `above_high`. */
typedef struct KrCallStacks {
    uintptr_t high;
    uintptr_t above_low;
    uintptr_t above_high;
} KrCallStacks;
extern void kr_calls_list(bool has_place, KrCallStacks stacks) KR_HIDDEN;
extern void kr_calls_list_overflow(const void* context, KrCallStacks stacks) KR_HIDDEN;
#endif

/* KR_C_PRINTED: C code has printed something that the C library still has. */
#if defined(__APPLE__)
#define KR_C_PRINTED (stdout->_p != stdout->_bf._base)
#define KR_STDOUT_FD (stdout->_file) /* `fileno` would lock the file again */
#elif defined(__GLIBC__)
#define KR_C_PRINTED (__fpending(stdout) != 0)
#define KR_STDOUT_FD fileno(stdout)
#else
#define KR_C_PRINTED true
#define KR_STDOUT_FD fileno(stdout)
#endif

/* A crash can come while the task makes a line, when a value shows itself. Then this prints what the line has so far, see
   `kr_show_start`. It comes after the message, because it waits if another task prints and nobody reads the output. */
#if defined(KR_SHOWS)
KR_COLD static void kr_show_cut(void);
KR_UNUSED KR_COLD static bool kr_show_is_open(void); /* whether there is such a line */
#else
#define kr_show_cut() ((void)0)
#define kr_show_is_open() false
#endif

/* The lock keeps the messages of two threads apart. */
KR_UNUSED KR_NOINLINE KR_COLD KR_CALM static void kr_panic_show(const char* msg) {
    kr_writers_before_crash(kr_show_is_open());
    if (KR_C_PRINTED) fflush(stdout); /* it would wait for a task that prints, even if there is nothing */
    flockfile(stderr);
    fprintf(stderr, "kraken panic: %s\n", msg);
    kr_calls_show(false);
    funlockfile(stderr);
    kr_show_cut();
}

/* A crash without a message, because it comes from another one that had one. */
KR_UNUSED KR_NOINLINE KR_COLD KR_NOMERGE static _Noreturn void kr_panic_quiet(void) {
    kr_writers_before_crash(kr_show_is_open());
    if (KR_C_PRINTED) fflush(stdout);
    kr_show_cut();
    kr_crash();
}

KR_UNUSED KR_NOINLINE KR_COLD KR_NOMERGE static _Noreturn void kr_panic(const char* msg) {
    kr_panic_show(msg);
    kr_crash();
}

/* Like `kr_panic`, but always ends the whole program. */
KR_UNUSED KR_NOINLINE KR_COLD KR_CALM static _Noreturn void kr_fatal(const char* msg) {
    kr_panic_show(msg);
    kr_writers_crash(false);
    abort();
}

/* Where a check is in the source, for the message if it fails. */
typedef struct KrAt {
    const char* file;
    unsigned line;
    unsigned col : 29;
    /* Which numbers of the check can be negative: 1 for the index or the start of a part, 2 for the end of a part. */
    unsigned below : 2;
    /* The part was written with `..=`, and its end is one more than the last position. */
    unsigned with_last : 1;
} KrAt;

/* Crashes with a message about a failed check. `at` can be NULL. */
#define KR_PANIC_SHOW(at, format, ...) do { \
    kr_writers_before_crash(kr_show_is_open()); \
    if (KR_C_PRINTED) fflush(stdout); \
    flockfile(stderr); \
    if ((at) == NULL) fprintf(stderr, "kraken panic: " format "\n", __VA_ARGS__); \
    else fprintf(stderr, "kraken panic: " format "\n  --> %s:%u:%u\n", __VA_ARGS__, (at)->file, (at)->line, (unsigned)(at)->col); \
    kr_calls_show((at) != NULL); \
    funlockfile(stderr); \
    kr_show_cut(); \
    kr_crash(); \
} while (0)

KR_UNUSED KR_NOINLINE KR_COLD KR_NOMERGE static _Noreturn void kr_panic_at(const char* msg, const KrAt* at) {
    KR_PANIC_SHOW(at, "%s", msg);
}

/* `n` came from a number that can be negative, if `is_signed`. Then this makes it positive, and returns the sign to show. */
KR_UNUSED static inline const char* kr_sign(size_t* n, bool is_signed) {
    if (!is_signed || *n <= SIZE_MAX / 2u) return "";
    *n = 0u - *n;
    return "-";
}
#define KR_BELOW(at, which) ((at) != NULL && ((at)->below & (which)) != 0u)

KR_UNUSED KR_NOINLINE KR_COLD KR_NOMERGE static _Noreturn void kr_panic_oob(size_t idx, size_t len, const KrAt* at) {
    const char* sign = kr_sign(&idx, KR_BELOW(at, 1u));
    KR_PANIC_SHOW(at, "list index out of bounds: index %s%zu, len %zu", sign, idx, len);
}

KR_UNUSED KR_NOINLINE KR_COLD KR_NOMERGE static _Noreturn void kr_panic_array_oob(size_t idx, size_t len, const KrAt* at) {
    const char* sign = kr_sign(&idx, KR_BELOW(at, 1u));
    KR_PANIC_SHOW(at, "array index out of bounds: index %s%zu, len %zu", sign, idx, len);
}

/* `bytes` bytes from `idx` on are too many. `below` says that `idx` was a number that can be negative. */
KR_UNUSED KR_NOINLINE KR_COLD KR_NOMERGE static _Noreturn void kr_panic_bytes(const char* of, size_t bytes, size_t idx, bool below, size_t len, const KrAt* at) {
    const char* sign = kr_sign(&idx, below);
    KR_PANIC_SHOW(at, "%s index out of bounds: %zu bytes at index %s%zu, len %zu", of, bytes, sign, idx, len);
}

KR_UNUSED KR_NOINLINE KR_COLD KR_NOMERGE static _Noreturn void kr_panic_room(size_t more, const char* one, const char* many, const KrAt* at) {
    KR_PANIC_SHOW(at, "not enough memory for %zu more %s", more, more == 1u ? one : many);
}

/* False if the system refuses so much memory. It only refuses very large sizes: macOS gives a program far more than the
 * computer has, as long as nobody writes to it. */
KR_UNUSED KR_NOINLINE static bool kr_can_have(size_t bytes) {
    if (bytes < (size_t)1 << 30) return true;
    void* volatile p = malloc(bytes);
    bool can = p != NULL;
    free(p);
    return can;
}

/* So many items fit into a list after the first `push`. Most lists stay short, so this is as little as in Rust. But the
 * smallest block has 16 bytes, and small items fill it. */
KR_UNUSED static inline size_t kr_first_room(size_t item) { return item < 4u ? 16u / item : item <= 1024u ? 4u : 1u; }

/* The new size of a list or a text with `len` of `cap` items that needs room for `more`. If it had room before, it gets at
 * least twice as much, so that many small calls aren't slow. */
KR_UNUSED KR_NOINLINE static size_t kr_room(size_t len, size_t cap, size_t more, size_t size, const char* one, const char* many, const KrAt* at) {
    size_t most = SIZE_MAX / 2u / size;
    if (len <= most && more <= most - len) {
        size_t room = len + more;
        if (cap <= most / 2u && room < cap * 2u) room = cap * 2u;
        if (kr_can_have(room * size)) return room;
    }
    kr_panic_room(more, one, many, at);
}

#define KR_DOTS(at) ((at) != NULL && (at)->with_last != 0u ? "..=" : "..")

/* The end of a part, as it is in the program. With `..=`, `to` is one more if the last position was below 2^62, and the
 * same if not. So only 2^62 itself is shown wrong, as one less. */
KR_UNUSED static inline size_t kr_written_end(size_t to, const KrAt* at) {
    return at != NULL && at->with_last != 0u && to <= SIZE_MAX / 4u + 1u ? to - 1u : to;
}

KR_UNUSED KR_NOINLINE KR_COLD KR_NOMERGE static _Noreturn void kr_panic_part(size_t from, size_t to, size_t len, const KrAt* at) {
    bool is_inside = from <= len && to <= len;
    to = kr_written_end(to, at);
    if (is_inside) KR_PANIC_SHOW(at, "list part starts at %zu, but ends at %zu", from, to);
    const char* sign_from = kr_sign(&from, KR_BELOW(at, 1u));
    const char* sign_to = kr_sign(&to, KR_BELOW(at, 2u));
    KR_PANIC_SHOW(at, "list part out of bounds: %s%zu%s%s%zu, len %zu", sign_from, from, KR_DOTS(at), sign_to, to, len);
}

#if defined(KR_TASKS)
/* ============================================================================
 * Data of a thread, in programs with tasks
 *
 * A task that has waited can go on on another thread. But the compiler looks up only
 * once in a function where the data of the thread is, and would then use the data of
 * the old thread. So these functions look it up each time. The compiler cannot see
 * what they return, and does not move anything past them.
 * ============================================================================ */

#include <errno.h>

#define KR_THREAD_DATA(type, name, where)                 \
    KR_UNUSED KR_NOINLINE static type* name(void) {       \
        type* here = (where);                             \
        __asm__ volatile("" : "+r"(here) : : "memory");   \
        return here;                                      \
    }

KR_THREAD_DATA(int, kr_errno_here, &errno)
#undef errno
#define errno (*kr_errno_here())
#endif

/* ============================================================================
 * Stack overflow
 *
 * A thread that runs out of stack touches memory just past the end of it, and
 * the system sends SIGSEGV or SIGBUS. The handler prints a message and ends the
 * program like any other panic. It needs a small stack of its own, because the
 * normal one is full.
 *
 * Any other bad memory access ends the program as if there was no handler, so
 * core dumps and debuggers still show where it happened.
 *
 * A signal handler may not use stdio. So unlike other panics, this one cannot
 * write out printed text that is still waiting in a buffer.
 *
 * The main thread is set up before `main`. Any other thread has to call
 * `kr_stack_guard_start` first and `kr_stack_guard_end` last. Without that, a
 * stack overflow still ends the program, but without a message.
 *
 * The sanitizers find stack overflows themselves, so this is off with them. It
 * is also off on Linux if a system header came before this file, as in some
 * tests, because the functions it needs are hidden then.
 * ============================================================================ */

#if defined(KR_SANITIZER_ACTIVE) || (defined(__GLIBC__) && !defined(__USE_GNU))

KR_UNUSED static void kr_stack_guard_start(void) {}
KR_UNUSED static void kr_stack_guard_end(void) {}
#if defined(KR_TASKS)
KR_UNUSED static void kr_stack_guard_use(uintptr_t low, uintptr_t high) { (void)low; (void)high; }
KR_UNUSED static void kr_stack_guard_below(uintptr_t low, uintptr_t high) { (void)low; (void)high; }
KR_UNUSED static void kr_stack_guard_back(void) {}
KR_UNUSED static void kr_stack_guard_own(uintptr_t* low, uintptr_t* high) { *low = *high = 0; }
#endif

#else

#include <pthread.h>
#include <signal.h>
#include <stdatomic.h>
#include <sys/mman.h>
#include <sys/resource.h>
#include <unistd.h>
#if defined(__linux__)
#include <sys/auxv.h>
#endif

/* How far past the end of the stack the first bad access can be. */
#define KR_STACK_EDGE ((uintptr_t)(64 * 1024))
#define KR_HANDLER_STACK ((size_t)(64 * 1024))

typedef struct KrStackGuard {
    uintptr_t low; /* this thread's stack, or 0 if not known */
    uintptr_t high;
    uintptr_t above_low; /* that of the task, while it does something on the stack of its worker */
    uintptr_t above_high;
    void* own;     /* the stack for the handler */
    size_t own_size;
} KrStackGuard;

static _Thread_local KrStackGuard kr_stack_guard;

static uintptr_t kr_stack_pointer(const ucontext_t* c) {
#if defined(__APPLE__) && defined(__aarch64__)
    return (uintptr_t)__darwin_arm_thread_state64_get_sp(c->uc_mcontext->__ss);
#elif defined(__APPLE__) && defined(__x86_64__)
    return (uintptr_t)c->uc_mcontext->__ss.__rsp;
#elif defined(__linux__) && defined(__aarch64__)
    return (uintptr_t)c->uc_mcontext.sp;
#elif defined(__linux__) && defined(__x86_64__)
    return (uintptr_t)c->uc_mcontext.gregs[REG_RSP];
#else
    (void)c;
    return UINTPTR_MAX;
#endif
}

static void kr_on_bad_access(int sig, siginfo_t* info, void* context) {
    const KrStackGuard* g = &kr_stack_guard;
    uintptr_t at = (uintptr_t)info->si_addr;
    /* A function with large arrays can move the stack pointer far past the end
     * before it touches anything. */
    uintptr_t sp = kr_stack_pointer((const ucontext_t*)context);
    uintptr_t bottom = sp < g->low ? sp : g->low;
    /* A signal from another program has no address. On Linux its `si_code` is 0 or
     * less, and on macOS the address is 0. */
    if (info->si_code > 0 && g->low != 0 && at < g->high && at + KR_STACK_EDGE >= bottom) {
        static atomic_flag reported = ATOMIC_FLAG_INIT;
        static const char msg[] = "kraken panic: stack overflow\n";
        while (atomic_flag_test_and_set(&reported)) pause(); /* another thread is ending it */
        kr_writers_crash(true);
        ssize_t n = write(STDERR_FILENO, msg, sizeof(msg) - 1);
        (void)n;
#if defined(KR_SHOWS_CALLS)
        kr_calls_list_overflow(context, (KrCallStacks){g->high, g->above_low, g->above_high});
#endif
        abort();
    }
    /* The signal is blocked until this handler returns, and then ends the program
     * at the bad access. */
    struct sigaction normal;
    memset(&normal, 0, sizeof(normal));
    normal.sa_handler = SIG_DFL;
    sigaction(sig, &normal, NULL);
    raise(sig);
}

/* Finds the current thread's stack. */
static void kr_stack_bounds(KrStackGuard* g, bool main_thread) {
    uintptr_t low = 0, high = 0;
#if defined(__APPLE__)
    (void)main_thread;
    high = (uintptr_t)pthread_get_stackaddr_np(pthread_self());
    low = high - pthread_get_stacksize_np(pthread_self());
#elif defined(__linux__)
    if (main_thread) {
        /* `pthread_getattr_np` would read /proc, which a sandbox can refuse. The
         * name of the program is the last thing on the stack, before one empty
         * word. The stack can grow down from there to its limit. */
        const char* name = (const char*)getauxval(AT_EXECFN);
        uintptr_t page = (uintptr_t)sysconf(_SC_PAGESIZE);
        struct rlimit size;
        if (name == NULL || getrlimit(RLIMIT_STACK, &size) != 0) return;
        high = (uintptr_t)name + strlen(name) + 1 + sizeof(void*);
        high = (high + page - 1) & ~(page - 1);
        /* With `ulimit -s unlimited` the stack has no end to find. */
        if (size.rlim_cur == RLIM_INFINITY || size.rlim_cur >= high) return;
        low = high - ((uintptr_t)size.rlim_cur & ~(page - 1));
    } else {
        pthread_attr_t attr;
        void* start = NULL;
        size_t size = 0;
        if (pthread_getattr_np(pthread_self(), &attr) != 0) return;
        if (pthread_attr_getstack(&attr, &start, &size) == 0) {
            low = (uintptr_t)start;
            high = low + size;
        }
        pthread_attr_destroy(&attr);
    }
#else
    (void)main_thread;
#endif
    uintptr_t here = (uintptr_t)&low;
    if (here <= low || here >= high) return;
    g->low = low;
    g->high = high;
}

/* If any of this fails, the program still works. It only has no message for a
 * stack overflow. */
static void kr_stack_guard_set(bool main_thread) {
    KrStackGuard* g = &kr_stack_guard;
    if (g->own != NULL) return;
    kr_stack_bounds(g, main_thread);
    if (g->low == 0) return;
    /* Keep a handler stack that something else has set. */
    stack_t st;
    if (sigaltstack(NULL, &st) != 0 || (st.ss_flags & SS_DISABLE) == 0) return;
    size_t size = KR_HANDLER_STACK;
#if defined(__linux__) && defined(AT_MINSIGSTKSZ)
    /* Processors with large vector registers need more. */
    size += (size_t)getauxval(AT_MINSIGSTKSZ);
#endif
    void* own = mmap(NULL, size, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (own == MAP_FAILED) return;
    memset(&st, 0, sizeof(st));
    st.ss_sp = own;
    st.ss_size = size;
    if (sigaltstack(&st, NULL) != 0) {
        munmap(own, size);
        return;
    }
    g->own = own;
    g->own_size = size;
}

KR_UNUSED static void kr_stack_guard_start(void) {
    kr_stack_guard_set(false);
}

KR_UNUSED static void kr_stack_guard_end(void) {
    KrStackGuard* g = &kr_stack_guard;
    if (g->own != NULL) {
        stack_t st;
        memset(&st, 0, sizeof(st));
        st.ss_flags = SS_DISABLE;
        st.ss_size = g->own_size; /* macOS checks it here too */
        if (sigaltstack(&st, NULL) == 0) munmap(g->own, g->own_size);
    }
    memset(g, 0, sizeof(*g));
}

#if defined(KR_TASKS)
/* A task has its own stack. The thread that runs it calls this just before and just
 * after, so the handler looks at the stack that is in use. */
KR_UNUSED static void kr_stack_guard_use(uintptr_t low, uintptr_t high) {
    atomic_signal_fence(memory_order_seq_cst);
    kr_stack_guard.low = low;
    kr_stack_guard.high = high;
    atomic_signal_fence(memory_order_seq_cst);
}

/* The same around something that a task does on the stack of its worker. */
KR_UNUSED static void kr_stack_guard_below(uintptr_t low, uintptr_t high) {
    kr_stack_guard.above_low = kr_stack_guard.low;
    kr_stack_guard.above_high = kr_stack_guard.high;
    kr_stack_guard_use(low, high);
}

KR_UNUSED static void kr_stack_guard_back(void) {
    kr_stack_guard_use(kr_stack_guard.above_low, kr_stack_guard.above_high);
    kr_stack_guard.above_low = kr_stack_guard.above_high = 0;
}

KR_UNUSED static void kr_stack_guard_own(uintptr_t* low, uintptr_t* high) {
    *low = kr_stack_guard.low;
    *high = kr_stack_guard.high;
}
#endif

__attribute__((constructor)) static void kr_stack_guard_init(void) {
    static const int signals[] = {SIGSEGV, SIGBUS};
    for (size_t i = 0; i < sizeof(signals) / sizeof(signals[0]); i++) {
        /* Keep a handler that something else has set, such as a debugging tool.
         * The flags say nothing: on macOS they can be left over from the program
         * that started this one. */
        struct sigaction act;
        if (sigaction(signals[i], NULL, &act) != 0 || act.sa_handler != SIG_DFL) continue;
        memset(&act, 0, sizeof(act));
        act.sa_sigaction = kr_on_bad_access;
        act.sa_flags = SA_SIGINFO | SA_ONSTACK;
        sigemptyset(&act.sa_mask);
        sigaction(signals[i], &act, NULL);
    }
    kr_stack_guard_set(true);
}

#define KR_HAS_STACK_GUARD 1
#endif

KR_COLD static void kr_calls_show(bool has_place) {
#if !defined(KR_SHOWS_CALLS)
    (void)has_place;
#elif defined(KR_HAS_STACK_GUARD)
    const KrStackGuard* g = &kr_stack_guard;
    kr_calls_list(has_place, (KrCallStacks){g->high, g->above_low, g->above_high});
#else
    kr_calls_list(has_place, (KrCallStacks){0, 0, 0});
#endif
}

/* ============================================================================
 * Sized-Free Runtime Allocator
 *
 * Three compile-time modes:
 *   1. `-DKR_CHECK_ALLOC_SIZE`: stores a 16-byte header recording exact size +
 *      magic and aborts if `kr_free` / `kr_xrealloc` passes a mismatched size
 *      or frees twice.
 *   2. `-DKR_PLAIN_MALLOC` (or under a sanitizer / custom `malloc` macro):
 *      delegates directly to system `malloc`/`calloc`/`realloc`/`free`.
 *      `-DKR_FAST_ALLOC` turns this off, to test mode 3 under a sanitizer.
 *   3. Default: fast headerless per-thread size-class free lists (16..512 B in
 *      16-byte steps, 16-byte aligned, 256 KiB bump slabs). Memory freed from
 *      small classes is reused by any thread rather than returned to the OS.
 * ============================================================================ */

#if defined(KR_CHECK_ALLOC_SIZE)

#define KR_ALLOC_LIVE_MAGIC 0x4B52414C4C4F4331ULL
#define KR_ALLOC_DEAD_MAGIC 0x4B52465245454430ULL

typedef struct KrAllocHdr {
    uint64_t magic;
    size_t size;
} KrAllocHdr;

KR_UNUSED static inline void* kr_xmalloc(size_t size) {
    if (size == 0) return NULL;
    if (size > SIZE_MAX - 16u) kr_fatal("out of memory");
    uint8_t* raw = (uint8_t*)malloc(size + 16u);
    if (!raw) kr_fatal("out of memory");
    KrAllocHdr hdr = { KR_ALLOC_LIVE_MAGIC, size };
    memcpy(raw, &hdr, sizeof(hdr));
    return raw + 16u;
}

KR_UNUSED static inline void* kr_xcalloc(size_t count, size_t size) {
    if (count == 0 || size == 0) return NULL;
    if (count > SIZE_MAX / size) kr_fatal("out of memory");
    size_t total = count * size;
    if (total > SIZE_MAX - 16u) kr_fatal("out of memory");
    uint8_t* raw = (uint8_t*)calloc(1u, total + 16u);
    if (!raw) kr_fatal("out of memory");
    KrAllocHdr hdr = { KR_ALLOC_LIVE_MAGIC, total };
    memcpy(raw, &hdr, sizeof(hdr));
    return raw + 16u;
}

KR_UNUSED static inline void kr_free(void* ptr, size_t size) {
    if (ptr == NULL) return;
    uint8_t* raw = (uint8_t*)ptr - 16u;
    KrAllocHdr hdr;
    memcpy(&hdr, raw, sizeof(hdr));
    if (hdr.magic != KR_ALLOC_LIVE_MAGIC) {
        kr_fatal("double free or corrupted allocation");
    }
    if (hdr.size != size) {
        fflush(stdout);
        fprintf(
            stderr,
            "kraken panic: allocator size mismatch on free: allocated %zu, freed %zu\n",
            hdr.size,
            size
        );
        abort();
    }
    hdr.magic = KR_ALLOC_DEAD_MAGIC;
    hdr.size = 0;
    memcpy(raw, &hdr, sizeof(hdr));
    free(raw);
}

KR_UNUSED static inline void* kr_xrealloc(void* ptr, size_t old_size, size_t new_size) {
    if (new_size == 0) {
        kr_free(ptr, old_size);
        return NULL;
    }
    if (ptr == NULL) {
        if (old_size != 0) {
            kr_fatal("allocator size mismatch: realloc NULL with non-zero old size");
        }
        return kr_xmalloc(new_size);
    }
    uint8_t* raw = (uint8_t*)ptr - 16u;
    KrAllocHdr hdr;
    memcpy(&hdr, raw, sizeof(hdr));
    if (hdr.magic != KR_ALLOC_LIVE_MAGIC) {
        kr_fatal("realloc on freed or corrupted allocation");
    }
    if (hdr.size != old_size) {
        fflush(stdout);
        fprintf(
            stderr,
            "kraken panic: allocator size mismatch on realloc: allocated %zu, passed %zu\n",
            hdr.size,
            old_size
        );
        abort();
    }
    if (new_size > SIZE_MAX - 16u) kr_fatal("out of memory");
    uint8_t* nraw = (uint8_t*)realloc(raw, new_size + 16u);
    if (!nraw) kr_fatal("out of memory");
    hdr.size = new_size;
    memcpy(nraw, &hdr, sizeof(hdr));
    return nraw + 16u;
}

#elif !defined(KR_FAST_ALLOC) && \
    (defined(KR_PLAIN_MALLOC) || defined(KR_SANITIZER_ACTIVE) || defined(malloc))

KR_UNUSED static inline void* kr_xmalloc(size_t size) {
    if (size == 0) return NULL;
    void* p = malloc(size);
    if (!p) kr_fatal("out of memory");
    return p;
}

KR_UNUSED static inline void* kr_xcalloc(size_t count, size_t size) {
    if (count == 0 || size == 0) return NULL;
    if (count > SIZE_MAX / size) kr_fatal("out of memory");
    void* p = calloc(count, size);
    if (!p) kr_fatal("out of memory");
    return p;
}

KR_UNUSED static inline void kr_free(void* ptr, size_t size) {
    (void)size;
    if (ptr != NULL) free(ptr);
}

KR_UNUSED static inline void* kr_xrealloc(void* ptr, size_t old_size, size_t new_size) {
    (void)old_size;
    if (new_size == 0) {
        if (ptr != NULL) free(ptr);
        return NULL;
    }
    void* p = realloc(ptr, new_size);
    if (!p) kr_fatal("out of memory");
    return p;
}

#else

#include <pthread.h>
#include <stdatomic.h>

/* How blocks move between threads:
 *
 * A thread allocates from its own lists and frees to its own lists, without a
 * lock, even when another thread allocated the block. After each batch of
 * frees, the thread keeps the newest batch and moves any older blocks to its
 * place in `kr_places`, so a list never holds more than two batches. When a list
 * is empty, the thread takes blocks from its own place, then from ended threads,
 * then from the places of others, and only then uses new memory. So a thread
 * that only frees supplies the threads that allocate, and memory stops growing.
 *
 * With one place for all threads, most blocks came back to another thread than
 * the one that freed them. Each processor then waited for memory in the cache of
 * another one, and building trees on 8 threads took twice the cycles.
 *
 * On one thread, blocks still come back in the reverse of the order they were
 * freed. This matters for speed: data that is dropped and built again keeps its
 * neighbours close together in memory.
 *
 * A thread that ends gives everything it holds to `kr_shared` and
 * `kr_slab_rests`. The lists in its place stay there.
 *
 * A free block stores the next free block in its first word. The first block of
 * a list in `kr_shared` or in a place stores the next older list in its second
 * word. In a place, the second block of a list stores the next newer list in its
 * second word. The smallest block is 16 bytes, so both fit.
 */

#define KR_SMALL_MAX ((size_t)512)
#define KR_CLASSES 33
#define KR_SLAB_MIN ((size_t)(256 * 1024))
#define KR_SLAB_MAX ((size_t)(4 * 1024 * 1024))
#define KR_BATCH_BYTES ((size_t)(16 * 1024))
#define KR_BATCH_MAX ((size_t)256)
/* How many lists with a gap a thread looks at before it asks the system for memory: of one size, and of all. */
#define KR_CUT_TRIES 2u
#define KR_CUT_GAPS ((size_t)4)
/* With large requests it is one list for each 128 KB that it is about to ask for. */
#define KR_CUT_LOOK ((size_t)(128 * 1024))

/* All zero is a valid start: with no blocks and no room, both the first
 * allocation and the first free of a thread take the slow path. */
typedef struct KrClass {
    void* head;   /* free blocks, newest first */
    void* bottom; /* the first block freed since the last check, or NULL if a
                   * block was allocated from the list since then */
    size_t room;  /* frees left before the next check */
} KrClass;

typedef struct KrAllocState {
    KrClass cls[KR_CLASSES];
    uint8_t* slab_cur; /* new memory */
    size_t slab_rem;
    size_t slab_next;
    struct KrPlace* place; /* NULL until the thread needs one */
    size_t cut_class;      /* where `kr_slab_from_lists` goes on, less 1 */
    uint32_t map_wait;     /* new maps left before one is counted, see map.h */
    uint32_t map_random;
} KrAllocState;
#define KR_HAS_ALLOC_STATE

/* Lists that a thread doesn't need now. Threads share a place if there are more
 * than KR_PLACES of them. */
typedef struct KrPlace {
    _Alignas(128) pthread_mutex_t lock;
    unsigned threads; /* how many use it, guarded by `kr_slab_rests_lock` */
    bool set_up;      /* whether `lock` is, guarded in the same way */
    /* Lists of two blocks up to one batch and one block. The link from the oldest
     * list to an older one is not cleared, and nothing follows it. */
    void* newest[KR_CLASSES];
    void* oldest[KR_CLASSES];
} KrPlace;

#define KR_PLACES 32u
#define KR_ENDED ((size_t)1 << KR_PLACES)

/* Blocks from ended threads. */
typedef struct KrSharedClass {
    _Alignas(128) pthread_mutex_t lock;
    void* lists;         /* lists of one batch each, newest first */
    void* loose;         /* less than one batch */
    size_t loose_len;
    atomic_size_t ready; /* a bit for each place with lists of this size, and
                          * KR_ENDED. Read without a lock as a hint */
} KrSharedClass;

/* The unused end of a slab whose thread has ended. */
typedef struct KrSlabRest {
    struct KrSlabRest* next;
    size_t size;
} KrSlabRest;

static _Thread_local KrAllocState kr_tls;
#if defined(KR_TASKS)
KR_THREAD_DATA(KrAllocState, kr_tls_here, &kr_tls)
#else
#define kr_tls_here() (&kr_tls)
#endif
static KrPlace kr_places[KR_PLACES];
static KrSharedClass kr_shared[KR_CLASSES] = {
    [0 ... KR_CLASSES - 1] = { .lock = PTHREAD_MUTEX_INITIALIZER }
};
static pthread_mutex_t kr_slab_rests_lock = PTHREAD_MUTEX_INITIALIZER;
static KrSlabRest* kr_slab_rests;

KR_UNUSED static inline void* kr_block_word(const void* block, size_t word) {
    void* v;
    memcpy(&v, (const uint8_t*)block + word * sizeof(void*), sizeof(void*));
    return v;
}

KR_UNUSED static inline void kr_block_set_word(void* block, size_t word, void* v) {
    memcpy((uint8_t*)block + word * sizeof(void*), &v, sizeof(void*));
}

KR_UNUSED static inline size_t kr_batch_len(size_t c) {
    size_t n = KR_BATCH_BYTES / (c << 4);
    return n < KR_BATCH_MAX ? n : KR_BATCH_MAX;
}

KR_UNUSED static void kr_lock(pthread_mutex_t* m) {
    if (pthread_mutex_lock(m) != 0) kr_fatal("could not lock the allocator");
}

KR_UNUSED static void kr_unlock(pthread_mutex_t* m) {
    if (pthread_mutex_unlock(m) != 0) kr_fatal("could not unlock the allocator");
}

/* The caller holds the lock of the blocks that `bit` stands for. A thread that
 * sees the bit also sees that the lock of the place is set up. */
KR_UNUSED static void kr_ready_set(size_t c, size_t bit, bool ready) {
    if (ready) atomic_fetch_or_explicit(&kr_shared[c].ready, bit, memory_order_release);
    else atomic_fetch_and_explicit(&kr_shared[c].ready, ~bit, memory_order_release);
}

/* The caller holds the lock of the place. */
KR_UNUSED static void kr_place_link(KrPlace* p, size_t c, void* list) {
    void* older = p->newest[c];
    kr_block_set_word(list, 1, older);
    p->newest[c] = list;
    if (older != NULL) {
        kr_block_set_word(kr_block_word(older, 0), 1, list);
    } else {
        p->oldest[c] = list;
        kr_ready_set(c, (size_t)1 << (p - kr_places), true);
    }
}

KR_UNUSED static void kr_place_push(KrPlace* p, size_t c, void* list) {
    kr_lock(&p->lock);
    kr_place_link(p, c, list);
    kr_unlock(&p->lock);
}

/* A thread takes the newest list from its own place. From the place of another
 * thread it takes the oldest one, because that thread needs its newest ones next.
 * The caller holds the lock of the place. */
KR_UNUSED static void* kr_place_unlink(KrPlace* p, size_t c, bool own) {
    void* list = own ? p->newest[c] : p->oldest[c];
    if (list != NULL && p->newest[c] == p->oldest[c]) {
        p->newest[c] = NULL;
        p->oldest[c] = NULL;
        kr_ready_set(c, (size_t)1 << (p - kr_places), false);
    } else if (list != NULL && own) {
        p->newest[c] = kr_block_word(list, 1);
    } else if (list != NULL) {
        p->oldest[c] = kr_block_word(kr_block_word(list, 0), 1);
    }
    return list;
}

KR_UNUSED static void* kr_place_pop(KrPlace* p, size_t c, bool own) {
    kr_lock(&p->lock);
    void* list = kr_place_unlink(p, c, own);
    kr_unlock(&p->lock);
    return list;
}

/* Joins the blocks of ended threads into full batches, so that many short
 * threads do not leave many tiny lists. */
KR_UNUSED static void kr_shared_push_loose(size_t c, void* list) {
    KrSharedClass* sh = &kr_shared[c];
    kr_lock(&sh->lock);
    if (list != NULL) kr_ready_set(c, KR_ENDED, true);
    while (list != NULL) {
        void* next = kr_block_word(list, 0);
        kr_block_set_word(list, 0, sh->loose);
        sh->loose = list;
        sh->loose_len++;
        if (sh->loose_len == kr_batch_len(c)) {
            kr_block_set_word(sh->loose, 1, sh->lists);
            sh->lists = sh->loose;
            sh->loose = NULL;
            sh->loose_len = 0;
        }
        list = next;
    }
    kr_unlock(&sh->lock);
}

KR_UNUSED static void* kr_ended_pop(size_t c) {
    KrSharedClass* sh = &kr_shared[c];
    kr_lock(&sh->lock);
    void* list = sh->lists;
    if (list != NULL) {
        sh->lists = kr_block_word(list, 1);
    } else {
        list = sh->loose;
        sh->loose = NULL;
        sh->loose_len = 0;
    }
    if (sh->lists == NULL && sh->loose == NULL) kr_ready_set(c, KR_ENDED, false);
    kr_unlock(&sh->lock);
    return list;
}

/* Returns a list, or NULL if there are none. */
KR_UNUSED static void* kr_shared_pop(KrPlace* own, size_t c) {
    size_t ready = atomic_load_explicit(&kr_shared[c].ready, memory_order_acquire);
    if (ready == 0) return NULL;
    size_t at = (size_t)(own - kr_places);
    void* list = NULL;
    if ((ready >> at & 1u) != 0) list = kr_place_pop(own, c, true);
    if (list == NULL && (ready & KR_ENDED) != 0) list = kr_ended_pop(c);
    for (size_t i = 1; i < KR_PLACES && list == NULL; i++) {
        size_t other = (at + i) % KR_PLACES;
        if ((ready >> other & 1u) != 0) list = kr_place_pop(&kr_places[other], c, false);
    }
    return list;
}

/* Returns the first place that the fewest threads use. */
KR_UNUSED static KrPlace* kr_place_find(void) {
    kr_lock(&kr_slab_rests_lock);
    KrPlace* p = &kr_places[0];
    for (size_t i = 1; i < KR_PLACES && p->threads > 0; i++) {
        if (kr_places[i].threads < p->threads) p = &kr_places[i];
    }
    p->threads++;
    if (!p->set_up && pthread_mutex_init(&p->lock, NULL) != 0) kr_fatal("could not set up the allocator");
    p->set_up = true;
    kr_unlock(&kr_slab_rests_lock);
    return p;
}

/* Runs when a thread ends. The state is left as if the thread had never
 * allocated, so it still works if something allocates after this. */
KR_UNUSED static void kr_thread_exit(void* arg) {
    KrAllocState* st = (KrAllocState*)arg;
    for (size_t c = 1; c < KR_CLASSES; c++) {
        if (st->cls[c].head != NULL) kr_shared_push_loose(c, st->cls[c].head);
    }
    size_t rem = st->slab_rem;
    if (rem >= KR_SMALL_MAX) {
        KrSlabRest* rest = (KrSlabRest*)(void*)st->slab_cur;
        rest->size = rem;
        kr_lock(&kr_slab_rests_lock);
        rest->next = kr_slab_rests;
        kr_slab_rests = rest;
        kr_unlock(&kr_slab_rests_lock);
    } else if (rem > 0) {
        kr_block_set_word(st->slab_cur, 0, NULL);
        kr_shared_push_loose(rem >> 4, st->slab_cur);
    }
    /* The lists in the place stay there, for others and for the next thread. */
    if (st->place != NULL) {
        kr_lock(&kr_slab_rests_lock);
        st->place->threads--;
        kr_unlock(&kr_slab_rests_lock);
    }
    memset(st, 0, sizeof(*st));
}

#if defined(__APPLE__)
/* What C++ `thread_local` destructors use on macOS. A pthread key is not safe
 * here, because macOS may free thread-local variables before it runs the key's
 * destructor. */
extern void _tlv_atexit(void (*func)(void*), void* arg);

KR_UNUSED static void kr_thread_register(KrAllocState* st) {
    st->place = kr_place_find();
    _tlv_atexit(kr_thread_exit, st);
}
#else
static pthread_key_t kr_thread_key;
static pthread_once_t kr_thread_key_once = PTHREAD_ONCE_INIT;

KR_UNUSED static void kr_thread_key_init(void) {
    if (pthread_key_create(&kr_thread_key, kr_thread_exit) != 0) {
        kr_fatal("could not set up the allocator");
    }
}

KR_UNUSED static void kr_thread_register(KrAllocState* st) {
    st->place = kr_place_find();
    if (pthread_once(&kr_thread_key_once, kr_thread_key_init) != 0 ||
        pthread_setspecific(kr_thread_key, st) != 0) {
        kr_fatal("could not set up the allocator");
    }
}
#endif

/* Runs once per batch of frees, and on the first free of this size. */
KR_UNUSED KR_NOINLINE static void kr_free_slow(KrAllocState* st, void* ptr, size_t c) {
    if (st->place == NULL) kr_thread_register(st);
    KrClass* cl = &st->cls[c];
    size_t batch = kr_batch_len(c);
    /* Find the last block of the newest batch. With no allocations since the
     * last check, that is `bottom`. Otherwise, count. */
    void* last = cl->bottom;
    if (last == NULL) {
        last = cl->head;
        for (size_t len = 1; len < batch && last != NULL; len++) {
            last = kr_block_word(last, 0);
        }
    }
    void* older = last != NULL ? kr_block_word(last, 0) : NULL;
    /* A list in a place needs two blocks, so a single one stays here. */
    if (older != NULL && kr_block_word(older, 0) != NULL) {
        kr_block_set_word(last, 0, NULL);
        kr_place_push(st->place, c, older);
    }
    kr_block_set_word(ptr, 0, cl->head);
    cl->head = ptr;
    cl->bottom = ptr;
    cl->room = batch - 1u;
}

KR_UNUSED static inline void kr_free_small(KrAllocState* st, void* ptr, size_t c) {
    KrClass* cl = &st->cls[c];
    void* head = cl->head;
    size_t room = cl->room;
    if (room == 0) {
        kr_free_slow(st, ptr, c);
        return;
    }
    cl->head = ptr;
    cl->room = room - 1u;
    kr_block_set_word(ptr, 0, head);
}

/* Returns the size of a list in bytes if its blocks lie side by side without a gap, or 0. `low` gets the lowest address. */
KR_UNUSED static size_t kr_blocks_run(void* list, size_t c, uint8_t** low) {
    size_t b = c << 4;
    uintptr_t first = (uintptr_t)list;
    uintptr_t at = first;
    /* The list is in the reverse of the order in which the blocks were freed. */
    size_t step = (uintptr_t)kr_block_word(list, 0) < first ? (size_t)0 - b : b;
    uintptr_t next;
    for (;;) {
        next = (uintptr_t)kr_block_word((void*)at, 0);
        uintptr_t expected = at + step;
        /* Without this, the compiler takes `next` for the next address, as the two are the same. Then each load waits for the
         * one before it. */
        __asm__("" : "+r"(expected));
        if (next != expected) break;
        at += step;
    }
    if (next != 0) return 0;
    *low = (uint8_t*)(at < first ? at : first);
    return (at < first ? first - at : at - first) + b;
}

/* Values that were made one after the other are often freed in the same order too, for example the old tables of many maps that
 * grow. Then whole lists of freed blocks are one piece of memory. Before a thread asks the system for more, it cuts such a
 * piece into blocks of the size that it needs. Lists that are neighbours are joined first, because the end of each piece is
 * too small for a block and leaves a gap.
 *
 * Most of these blocks aren't in the cache. So if the lists have gaps, it only looks at a few of them, and the next time it
 * goes on with the size where it stopped. */
KR_UNUSED static bool kr_slab_from_lists(KrAllocState* st) {
    KrPlace* p = st->place;
    size_t own = (size_t)1 << (p - kr_places);
    size_t looks = st->slab_next / KR_CUT_LOOK;
    if (looks < KR_CUT_GAPS) looks = KR_CUT_GAPS;
    size_t gaps = 0;
    for (size_t i = 1; i < KR_CLASSES; i++) {
        size_t c = st->cut_class + 1u;
        if ((atomic_load_explicit(&kr_shared[c].ready, memory_order_relaxed) & own) != 0) {
            uint8_t* start = NULL;
            size_t size = 0;
            kr_lock(&p->lock);
            for (size_t tries = 0; size < KR_SLAB_MIN && p->oldest[c] != NULL;) {
                uint8_t* low = NULL;
                size_t more = kr_blocks_run(p->oldest[c], c, &low);
                if (more < KR_SMALL_MAX) {
                    if (size > 0) break;
                    /* A list with a gap goes to the other end, so that it isn't in the way of the next ones. */
                    kr_place_link(p, c, kr_place_unlink(p, c, false));
                    gaps++;
                    if (++tries == KR_CUT_TRIES || gaps == looks) break;
                    continue;
                }
                if (size > 0 && low + more != start && start + size != low) break;
                if (size == 0 || low < start) start = low;
                size += more;
                kr_place_unlink(p, c, false);
            }
            kr_unlock(&p->lock);
            if (size > 0) {
                st->slab_cur = start;
                st->slab_rem = size;
                return true;
            }
        }
        st->cut_class = (st->cut_class + 1u) % (KR_CLASSES - 1u);
        if (gaps == looks) break;
    }
    return false;
}

KR_UNUSED static void kr_new_slab(KrAllocState* st) {
    size_t rem = st->slab_rem;
    st->slab_rem = 0;
    /* Less than one block of the size needed, so this always fits a class. */
    if (rem > 0) kr_free_small(st, st->slab_cur, rem >> 4);

    kr_lock(&kr_slab_rests_lock);
    KrSlabRest* rest = kr_slab_rests;
    if (rest != NULL) kr_slab_rests = rest->next;
    kr_unlock(&kr_slab_rests_lock);
    if (rest != NULL) {
        st->slab_rem = rest->size;
        st->slab_cur = (uint8_t*)rest;
        return;
    }
    if (kr_slab_from_lists(st)) return;

    size_t slab_sz = st->slab_next ? st->slab_next : KR_SLAB_MIN;
    st->slab_cur = (uint8_t*)malloc(slab_sz);
    if (!st->slab_cur) kr_fatal("out of memory");
    st->slab_rem = slab_sz;
    st->slab_next = slab_sz < KR_SLAB_MAX ? slab_sz * 2u : KR_SLAB_MAX;
}

/* The thread's list is empty. Uses a shared batch, or else new memory. */
KR_UNUSED KR_NOINLINE static void* kr_alloc_slow(KrAllocState* st, size_t c) {
    if (st->place == NULL) kr_thread_register(st);
    KrClass* cl = &st->cls[c];
    void* list = kr_shared_pop(st->place, c);
    if (list != NULL) {
        cl->head = kr_block_word(list, 0);
        return list;
    }

    size_t b = c << 4;
    if (st->slab_rem < b) kr_new_slab(st);
    void* p = st->slab_cur;
    st->slab_cur += b;
    st->slab_rem -= b;
    return p;
}

#if defined(__APPLE__)
/* mach/mach.h and mach/mach_vm.h would add 11 ms to every build. */
#include <mach/boolean.h>
#include <mach/kern_return.h>
#include <mach/vm_inherit.h>
#include <mach/vm_prot.h>
#include <mach/vm_statistics.h>
#include <mach/vm_types.h>
extern mach_port_t mach_task_self_;
extern kern_return_t mach_vm_remap(
    mach_port_t to_task, mach_vm_address_t* to, mach_vm_size_t size, mach_vm_offset_t mask, int flags,
    mach_port_t from_task, mach_vm_address_t from, boolean_t copy, vm_prot_t* now, vm_prot_t* most,
    vm_inherit_t inherit
);

/* Large blocks on macOS. If a large block of `malloc` has grown, macOS keeps it
 * after `free` and usually doesn't use it again, until 400 MB or more lie there.
 * So blocks of this size or more come straight from the system. They can grow
 * without a copy. A few freed ones are kept for the next large block, because
 * new pages from the system take longer than a copy into old ones.
 *
 * Each list that grows to this size leaves its last block of `malloc` behind,
 * half as large as this, and nothing may ever ask for that size again. So with
 * 512 KB, 100 lists of 480 KB needed 84 MB instead of 57. */
#define KR_LARGE ((size_t)(64 * 1024))
#define KR_KEPT_BYTES ((size_t)(128 * 1024 * 1024))
#define KR_KEPT 256u /* All of them are looked at while other threads wait. */
/* Only a few of these are kept, so that a program that rests doesn't hold much. */
#define KR_HUGE ((size_t)(8 * 1024 * 1024))

typedef struct KrLarge {
    uint8_t* ptr;
    size_t size; /* whole pages */
} KrLarge;

static pthread_mutex_t kr_kept_lock = PTHREAD_MUTEX_INITIALIZER;
static KrLarge kr_kept[KR_KEPT]; /* The first `kr_kept_count` are in use. */
static size_t kr_kept_count;
/* The same in short, so that the processor can compare several at once: the lowest 32 bits of the page number where each one
 * starts and ends, and its size in units of 16 KB with the index in the lowest 8 bits. */
static uint32_t kr_kept_start[KR_KEPT];
static uint32_t kr_kept_end[KR_KEPT];
static uint32_t kr_kept_size[KR_KEPT];
/* For each size below 3 MB, in units of 16 KB, the block of this size that was freed last, or NULL. A program often needs
 * the same sizes again and again, for example a buffer for each request. Here they are found without a search. */
#define KR_LAST 192u
static uint8_t* kr_last[KR_LAST];
static uint64_t kr_last_used[KR_LAST / 64u]; /* one bit for each size */
/* What was left when a block of `kr_last` was cut, for the last few cuts. When the first part is freed, the two become one
 * again. Without this, many sizes in turn would cut all blocks into smaller and smaller ones. */
#define KR_RESTS 8u /* The loops over them stay loops: written out eight times, they make every program larger. */
static KrLarge kr_rest[KR_RESTS];
static size_t kr_rest_next;
static size_t kr_kept_bytes; /* in all three */

/* The lock is only held for a moment. A thread that sleeps until then loses far more time, so it tries again first. */
KR_NOINLINE static void kr_kept_wait(void) {
    for (size_t i = 0; i < 40u; i++) {
        if (pthread_mutex_trylock(&kr_kept_lock) == 0) return;
#pragma clang loop unroll(disable)
        for (size_t k = 0; k < 8u; k++) {
#if defined(__aarch64__)
            __asm__ volatile("isb");
#else
            __asm__ volatile("pause");
#endif
        }
    }
    kr_lock(&kr_kept_lock);
}

/* 16 KB is a multiple of the page size on every Mac. */
static size_t kr_whole_pages(size_t size) {
    if (size > SIZE_MAX / 2u) kr_fatal("out of memory");
    return (size + 16383u) & ~(size_t)16383u;
}

/* `place` is only a wish. */
static uint8_t* kr_map(void* place, size_t size) {
    void* p = mmap(place, size, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    if (p == MAP_FAILED) kr_fatal("out of memory");
    return (uint8_t*)p;
}

static uint32_t kr_page(const uint8_t* p) { return (uint32_t)((uintptr_t)p >> 12); }

KR_NOINLINE static void kr_kept_put(size_t i, KrLarge b) {
    kr_kept[i] = b;
    kr_kept_start[i] = kr_page(b.ptr);
    kr_kept_end[i] = kr_page(b.ptr + b.size);
    kr_kept_size[i] = (uint32_t)(b.size >> 14 << 8 | i);
}

/* Where `page` is in the array, or `KR_KEPT`. It has no early end, because then the compiler can't compare several at once. */
KR_NOINLINE static size_t kr_kept_find(const uint32_t* pages, uint32_t page) {
    uint32_t found = 0;
#pragma clang loop interleave_count(2)
    for (uint32_t i = 0; i < (uint32_t)kr_kept_count; i++) {
        uint32_t here = pages[i] == page ? i + 1u : 0;
        found = here > found ? here : found;
    }
    return found == 0 ? KR_KEPT : found - 1u;
}

typedef struct KrKeptFit {
    uint32_t best; /* The smallest that has at least `units`, or `UINT32_MAX`. */
    uint32_t most; /* The largest. If there are none, 0. */
} KrKeptFit;

/* Both as in `kr_kept_size`. */
KR_NOINLINE static KrKeptFit kr_kept_fit(uint32_t units) {
    KrKeptFit f = {UINT32_MAX, 0};
#pragma clang loop interleave_count(2)
    for (uint32_t i = 0; i < (uint32_t)kr_kept_count; i++) {
        uint32_t k = kr_kept_size[i];
        uint32_t fits = k >= units << 8 ? k : UINT32_MAX;
        f.best = fits < f.best ? fits : f.best;
        f.most = k > f.most ? k : f.most;
    }
    return f;
}

/* Takes `size` bytes of a kept block, or all if it has less. The caller holds the lock. */
KR_NOINLINE static KrLarge kr_large_cut(size_t i, size_t size) {
    KrLarge k = kr_kept[i];
    KrLarge b = {k.ptr, k.size < size ? k.size : size};
    if (b.size < k.size) {
        kr_kept_put(i, (KrLarge){k.ptr + b.size, k.size - b.size});
    } else {
        kr_kept_count--;
        if (i < kr_kept_count) kr_kept_put(i, kr_kept[kr_kept_count]);
        kr_kept[kr_kept_count].ptr = NULL;
    }
    return b;
}

/* Gives a block a place among the others. Kept blocks that lie side by side become one. If all places are taken, the
 * smallest block loses its place, and the caller has to give it back to the system. Otherwise the pointer is NULL. The
 * caller holds the lock. */
KR_NOINLINE static KrLarge kr_large_settle(KrLarge b) {
    KrLarge away = {NULL, 0};
    /* Two addresses can have the same 32 bits. */
    size_t before = kr_kept_find(kr_kept_end, kr_page(b.ptr));
    if (before < KR_KEPT && kr_kept[before].ptr + kr_kept[before].size == b.ptr) {
        KrLarge k = kr_large_cut(before, SIZE_MAX);
        b = (KrLarge){k.ptr, k.size + b.size};
    }
    size_t behind = kr_kept_find(kr_kept_start, kr_page(b.ptr + b.size));
    if (behind < KR_KEPT && kr_kept[behind].ptr == b.ptr + b.size) b.size += kr_large_cut(behind, SIZE_MAX).size;
    if (kr_kept_count == KR_KEPT) {
        uint32_t least = kr_kept_fit(0).best;
        away = b;
        if (kr_kept[least & 255u].size < b.size) away = kr_large_cut(least & 255u, SIZE_MAX);
        kr_kept_bytes -= away.size;
        if (away.ptr == b.ptr) return away;
    }
    kr_kept_put(kr_kept_count++, b);
    return away;
}

/* The smallest size in `kr_last` that is not below `units`, or 0. */
KR_NOINLINE static size_t kr_last_find(size_t units) {
    if (units >= KR_LAST) return 0;
    size_t i = units / 64u;
    uint64_t used = kr_last_used[i] & UINT64_MAX << units % 64u;
    while (used == 0) {
        if (++i == KR_LAST / 64u) return 0;
        used = kr_last_used[i];
    }
    return i * 64u + (size_t)__builtin_ctzll(used);
}

static uint8_t* kr_last_out(size_t units) {
    uint8_t* p = kr_last[units];
    kr_last[units] = NULL;
    kr_last_used[units / 64u] &= ~((uint64_t)1 << units % 64u);
    return p;
}

/* As with `kr_large_settle`, the caller has to give back what it returns. */
static KrLarge kr_last_put(KrLarge b) {
    size_t units = b.size >> 14;
    if (units >= KR_LAST) return kr_large_settle(b);
    KrLarge old = {kr_last[units], b.size};
    kr_last[units] = b.ptr;
    kr_last_used[units / 64u] |= (uint64_t)1 << units % 64u;
    return old.ptr != NULL ? kr_large_settle(old) : old;
}

/* Keeps the rest of a block that was cut. The caller has to give back what it returns. */
static KrLarge kr_rest_put(KrLarge rest) {
    KrLarge* place = &kr_rest[kr_rest_next++ % KR_RESTS];
    KrLarge old = *place;
    *place = rest;
    return old.ptr != NULL ? kr_large_settle(old) : old;
}

/* Takes `size` bytes of a rest, or all if it has less. */
static size_t kr_rest_cut(KrLarge* rest, size_t size) {
    if (size > rest->size) size = rest->size;
    rest->size -= size;
    rest->ptr = rest->size > 0 ? rest->ptr + size : NULL;
    return size;
}

/* The rest that begins at `end`, or NULL. */
static KrLarge* kr_rest_find(const uint8_t* end) {
#pragma clang loop unroll(disable)
    for (size_t i = 0; i < KR_RESTS; i++) {
        if (kr_rest[i].ptr == end) return &kr_rest[i];
    }
    return NULL;
}

/* Moves all blocks in `kr_last` and `kr_rest` to the others. Returns whether there were any. */
KR_NOINLINE static bool kr_large_settle_all(void) {
    bool any = false;
    size_t i = 0;
#pragma clang loop unroll(disable)
    while (true) {
        KrLarge b;
        if (i < KR_RESTS) {
            b = kr_rest[i];
            kr_rest[i++] = (KrLarge){NULL, 0};
            if (b.ptr == NULL) continue;
        } else {
            size_t units = kr_last_find(0);
            if (units == 0) return any;
            b = (KrLarge){kr_last_out(units), units << 14};
        }
        any = true;
        KrLarge away = kr_large_settle(b);
        if (away.ptr != NULL) munmap(away.ptr, away.size);
    }
}

/* Gives the smallest blocks back to the system, until they had `size` bytes together. Blocks of that size stay, so it can
 * fail. The caller holds the lock. */
KR_NOINLINE static bool kr_large_make_room(size_t size) {
    kr_large_settle_all();
    for (size_t gone = 0; gone < size;) {
        size_t i = kr_kept_fit(0).best & 255u;
        if (kr_kept_count == 0 || kr_kept[i].size >= size) return false;
        KrLarge away = kr_large_cut(i, SIZE_MAX);
        gone += away.size;
        kr_kept_bytes -= away.size;
        munmap(away.ptr, away.size);
    }
    return true;
}

/* Keeps the block for the next large one, or gives it back to the system. */
static void kr_large_keep(KrLarge b) {
    KrLarge away = b;
    kr_kept_wait();
    if ((b.size < KR_HUGE || kr_kept_bytes <= 3u * b.size || kr_large_make_room(b.size)) &&
        b.size <= KR_KEPT_BYTES - kr_kept_bytes) {
        kr_kept_bytes += b.size;
        KrLarge* rest = kr_rest_find(b.ptr + b.size);
        if (rest != NULL) b.size += kr_rest_cut(rest, SIZE_MAX);
        away = kr_last_put(b);
    }
    kr_unlock(&kr_kept_lock);
    if (away.ptr != NULL) munmap(away.ptr, away.size);
}

/* Takes `size` bytes of the smallest kept block that has them. If there is none, it takes the largest that has at least
 * `least`. If there is none either, the pointer is NULL. */
static KrLarge kr_large_take(size_t size, size_t least) {
    KrLarge b = {NULL, 0};
    KrLarge away = {NULL, 0};
    size_t units = size >> 14;
    kr_kept_wait();
    do {
        size_t last = kr_last_find(units);
        if (last == units) {
            b = (KrLarge){kr_last_out(last), size};
            break;
        }
        KrKeptFit f = kr_kept_fit(size > KR_KEPT_BYTES ? UINT32_MAX >> 8 : (uint32_t)units);
        size_t best = last > 0 && last < f.best >> 8 ? last : f.best >> 8;
        KrLarge* rest = NULL;
#pragma clang loop unroll(disable)
        for (size_t i = 0; i < KR_RESTS; i++) {
            size_t has = kr_rest[i].size >> 14;
            if (has < units || has >= best) continue;
            rest = &kr_rest[i];
            best = has;
        }
        if (rest != NULL) {
            b.ptr = rest->ptr;
            b.size = kr_rest_cut(rest, size);
        } else if (last > 0 && last == best) {
            b = (KrLarge){kr_last_out(last), size};
            away = kr_rest_put((KrLarge){b.ptr + size, (last << 14) - size});
        } else if (f.best != UINT32_MAX) {
            b = kr_large_cut(f.best & 255u, size);
        } else if (kr_large_settle_all()) {
            continue; /* Together with others, they can be large enough. */
        } else if (kr_kept_count > 0 && kr_kept[f.most & 255u].size >= least) {
            b = kr_large_cut(f.most & 255u, size);
        }
        break;
    } while (true);
    kr_kept_bytes -= b.size;
    kr_unlock(&kr_kept_lock);
    if (away.ptr != NULL) munmap(away.ptr, away.size);
    return b;
}

/* Takes up to `most` bytes that begin at `end`, if at least `least` of them are kept. */
static size_t kr_large_behind(const uint8_t* end, size_t least, size_t most) {
    size_t got = 0;
    kr_kept_wait();
    KrLarge* rest = kr_rest_find(end);
    if (rest != NULL && rest->size >= least) got = kr_rest_cut(rest, most);
    while (got == 0) {
        size_t i = kr_kept_find(kr_kept_start, kr_page(end));
        if (i < KR_KEPT && kr_kept[i].ptr == end && kr_kept[i].size >= least) got = kr_large_cut(i, most).size;
        if (got == 0 && !kr_large_settle_all()) break;
    }
    kr_kept_bytes -= got;
    kr_unlock(&kr_kept_lock);
    return got;
}

/* A block that grows takes the kept pages behind it, or moves to a larger kept block. Only then it gets new pages:
 * otherwise, lists that grow in several tasks would take new ones again and again, while others wait. */
static void* kr_large_resize(KrLarge b, size_t size, bool zeros) {
    if (size < b.size) munmap(b.ptr + size, b.size - size);
    if (size <= b.size) return b.ptr;
    size_t behind = kr_large_behind(b.ptr + b.size, size - b.size, size - b.size);
    if (behind == 0) {
        KrLarge other = kr_large_take(size, size);
        if (other.ptr != NULL) {
            memcpy(other.ptr, b.ptr, b.size);
            if (zeros) memset(other.ptr + b.size, 0, size - b.size);
            kr_large_keep(b);
            return other.ptr;
        }
        behind = kr_large_behind(b.ptr + b.size, 1, size - b.size);
    }
    if (zeros && behind > 0) memset(b.ptr + b.size, 0, behind);
    b.size += behind;
    if (size == b.size) return b.ptr;
    uint8_t* more = kr_map(b.ptr + b.size, size - b.size);
    if (more == b.ptr + b.size) return b.ptr;
    munmap(more, size - b.size);
    /* Something else is behind it, so the pages move to another place. They are
     * only copied if the system refuses that. */
    uint8_t* p = kr_map(NULL, size);
    mach_vm_address_t to = (mach_vm_address_t)(uintptr_t)p;
    vm_prot_t now, most;
    kern_return_t moved = mach_vm_remap(
        mach_task_self_, &to, b.size, 0, VM_FLAGS_FIXED | VM_FLAGS_OVERWRITE, mach_task_self_,
        (mach_vm_address_t)(uintptr_t)b.ptr, FALSE, &now, &most, VM_INHERIT_COPY
    );
    if (moved != KERN_SUCCESS) memcpy(p, b.ptr, b.size);
    munmap(b.ptr, b.size);
    return p;
}

typedef enum KrLargeUse {
    KR_LARGE_GROWS, /* It will probably grow more. */
    KR_LARGE_STAYS,
    KR_LARGE_ZEROS, /* It keeps its size, and all bytes have to be 0. */
} KrLargeUse;

/* If no kept block is large enough, one that grows takes the largest, because it soon needs the pages. One that keeps
 * its size only takes one that is at most a quarter too small: when a map doubles its table, the smaller blocks have to
 * stay for the small tables of the next map. */
KR_UNUSED KR_NOINLINE static void* kr_large_new(size_t bytes, KrLargeUse use) {
    size_t size = kr_whole_pages(bytes);
    KrLarge b = kr_large_take(size, use == KR_LARGE_GROWS ? 0 : size - size / 4u);
    if (b.ptr == NULL) return kr_map(NULL, size);
    /* New pages are all zero already. */
    if (use == KR_LARGE_ZEROS) memset(b.ptr, 0, b.size);
    return kr_large_resize(b, size, use == KR_LARGE_ZEROS);
}

KR_UNUSED KR_NOINLINE static void kr_large_free(void* ptr, size_t bytes) {
    KrLarge b = {(uint8_t*)ptr, kr_whole_pages(bytes)};
    kr_large_keep(b);
}
#endif

/* `size` is 1 to KR_SMALL_MAX. */
KR_UNUSED static inline void* kr_xmalloc_small(KrAllocState* st, size_t size) {
    size_t c = (size + 15u) >> 4;
    KrClass* cl = &st->cls[c];
    void* f = cl->head;
    if (f != NULL) {
        cl->head = kr_block_word(f, 0);
        cl->bottom = NULL;
        return f;
    }
    /* Only use new memory if no freed block of this size is waiting. */
    size_t b = c << 4;
    if (st->slab_rem >= b &&
        atomic_load_explicit(&kr_shared[c].ready, memory_order_relaxed) == 0) {
        void* p = st->slab_cur;
        st->slab_cur += b;
        st->slab_rem -= b;
        return p;
    }
    return kr_alloc_slow(st, c);
}

KR_UNUSED static inline void* kr_xmalloc(size_t size) {
    if (size == 0) return NULL;
    if (size > KR_SMALL_MAX) {
#if defined(__APPLE__)
        if (size >= KR_LARGE) return kr_large_new(size, KR_LARGE_STAYS);
#endif
        void* p = malloc(size);
        if (!p) kr_fatal("out of memory");
        return p;
    }
    return kr_xmalloc_small(kr_tls_here(), size);
}

/* For a caller that needs the state of its thread too. Finding it takes time on macOS. */
KR_UNUSED static inline void* kr_xmalloc_on(KrAllocState* st, size_t size) {
    return size <= KR_SMALL_MAX ? kr_xmalloc_small(st, size) : kr_xmalloc(size);
}

KR_UNUSED static inline void kr_free(void* ptr, size_t size) {
    if (ptr == NULL || size == 0) return;
    if (size > KR_SMALL_MAX) {
#if defined(__APPLE__)
        if (size >= KR_LARGE) {
            kr_large_free(ptr, size);
            return;
        }
#endif
        free(ptr);
        return;
    }
    kr_free_small(kr_tls_here(), ptr, (size + 15u) >> 4);
}

KR_UNUSED static inline void* kr_xcalloc(size_t count, size_t size) {
    if (count == 0 || size == 0) return NULL;
    if (count > SIZE_MAX / size) kr_fatal("out of memory");
    size_t total = count * size;
    if (total > KR_SMALL_MAX) {
#if defined(__APPLE__)
        if (total >= KR_LARGE) return kr_large_new(total, KR_LARGE_ZEROS);
#endif
        void* p = calloc(count, size);
        if (!p) kr_fatal("out of memory");
        return p;
    }
    void* p = kr_xmalloc(total);
    memset(p, 0, total);
    return p;
}

KR_UNUSED static inline void* kr_xrealloc(void* ptr, size_t old_size, size_t new_size) {
    if (new_size == 0) {
        kr_free(ptr, old_size);
        return NULL;
    }
    if (ptr == NULL) {
        return kr_xmalloc(new_size);
    }
    bool same_kind = old_size > KR_SMALL_MAX && new_size > KR_SMALL_MAX;
#if defined(__APPLE__)
    if (old_size >= KR_LARGE && new_size >= KR_LARGE) {
        KrLarge b = {(uint8_t*)ptr, kr_whole_pages(old_size)};
        return kr_large_resize(b, kr_whole_pages(new_size), false);
    }
    if (old_size >= KR_LARGE || new_size >= KR_LARGE) same_kind = false;
#endif
    if (same_kind) {
        void* p = realloc(ptr, new_size);
        if (!p) kr_fatal("out of memory");
        return p;
    }
    if (old_size <= KR_SMALL_MAX && new_size <= KR_SMALL_MAX) {
        size_t oc = (old_size + 15u) >> 4;
        size_t nc = (new_size + 15u) >> 4;
        if (oc == nc) return ptr;
    }
#if defined(__APPLE__)
    void* q = new_size >= KR_LARGE ? kr_large_new(new_size, KR_LARGE_GROWS) : kr_xmalloc(new_size);
#else
    void* q = kr_xmalloc(new_size);
#endif
    size_t copy_n = old_size < new_size ? old_size : new_size;
    if (copy_n > 0) memcpy(q, ptr, copy_n);
    kr_free(ptr, old_size);
    return q;
}

#endif

#if !defined(KR_HAS_ALLOC_STATE)
#define kr_xmalloc_on(st, size) kr_xmalloc(size)
#endif

/* ============================================================================
 * Strings: `KrStrView` (&str) and `KrStr` (owned str)
 * ============================================================================ */

typedef struct KrStrView {
    const uint8_t* ptr;
    size_t len;
} KrStrView;

typedef struct KrStr {
    uint8_t* ptr;
    size_t len;
    size_t cap;
} KrStr;

/* `none` is the length SIZE_MAX, because an empty text has the pointer NULL. */
typedef struct KrOpt_strview {
    KrStrView val;
} KrOpt_strview;

typedef struct KrRes_str_strview {
    bool is_ok;
    union {
        KrStr ok;
        KrStrView err;
    } u;
} KrRes_str_strview;

KR_UNUSED static inline KrStrView kr_strview_lit(const char* s, size_t len) {
    KrStrView v;
    v.ptr = (const uint8_t*)s;
    v.len = len;
    return v;
}

KR_UNUSED static inline KrStrView kr_str_as_view(const KrStr* s) {
    KrStrView v;
    v.ptr = s->ptr;
    v.len = s->len;
    return v;
}

/* Reads a view as a `str`. The result doesn't own the text, so it must never be dropped. */
KR_UNUSED static inline KrStr kr_view_as_str(KrStrView v) {
    return (KrStr){.ptr = (uint8_t*)v.ptr, .len = v.len, .cap = 0};
}

KR_UNUSED KR_NOINLINE KR_COLD KR_NOMERGE static _Noreturn void kr_panic_assert(KrStrView msg, const KrAt* at) {
    int len = msg.ptr == NULL ? 0 : msg.len < INT_MAX ? (int)msg.len : INT_MAX;
    KR_PANIC_SHOW(at, "assertion failed%s%.*s", len > 0 ? ": " : "", len, len > 0 ? (const char*)msg.ptr : "");
}

/* A text of 1 to 8 bytes in one number, with zeros behind it. */
KR_UNUSED static inline uint64_t kr_short_text(const uint8_t* from, size_t len) {
    if (len < 4u) return from[0] | (uint64_t)from[len / 2u] << (len / 2u * 8u) | (uint64_t)from[len - 1u] << (len * 8u - 8u);
    uint32_t first;
    uint32_t last;
    memcpy(&first, from, 4);
    memcpy(&last, from + len - 4, 4);
    return first | (uint64_t)last << (len * 8u - 32u);
}

/* Copies a text to `to`, where there is room for it, and returns the place after it. Up to 32 bytes, it copies the first half
 * and the last half, and the two can overlap. That takes about 1.5 ns, and a call of `memcpy` 3 to 5. Only on ARM with Linux,
 * `memcpy` is as fast for one length and much faster if each text has another one. */
KR_UNUSED static inline uint8_t* kr_put_text(uint8_t* to, const uint8_t* from, size_t len) {
#if defined(__aarch64__) && !defined(__APPLE__)
    if (len > 0) memcpy(to, from, len);
#else
    if (len > 32u) {
        memcpy(to, from, len);
    } else if (len >= 16u) {
        kr_u128 first;
        kr_u128 last;
        memcpy(&first, from, 16);
        memcpy(&last, from + len - 16, 16);
        memcpy(to, &first, 16);
        memcpy(to + len - 16, &last, 16);
    } else if (len >= 8u) {
        uint64_t first;
        uint64_t last;
        memcpy(&first, from, 8);
        memcpy(&last, from + len - 8, 8);
        memcpy(to, &first, 8);
        memcpy(to + len - 8, &last, 8);
    } else if (len >= 4u) {
        uint32_t first;
        uint32_t last;
        memcpy(&first, from, 4);
        memcpy(&last, from + len - 4, 4);
        memcpy(to, &first, 4);
        memcpy(to + len - 4, &last, 4);
    } else if (len > 0) {
        uint8_t middle = from[len / 2u];
        uint8_t last = from[len - 1u];
        to[0] = from[0];
        to[len / 2u] = middle;
        to[len - 1u] = last;
    }
#endif
    return to + len;
}

KR_UNUSED static inline KrStr kr_str_from_view(KrStrView v) {
    KrStr s;
    s.len = v.len;
    s.cap = v.len;
    if (v.len == 0) {
        s.ptr = NULL;
    } else {
        s.ptr = (uint8_t*)kr_xmalloc(v.len);
        memcpy(s.ptr, v.ptr, v.len);
    }
    return s;
}

KR_UNUSED static inline KrStr kr_str_clone(KrStr s) {
    return kr_str_from_view(kr_str_as_view(&s));
}

/* The text of a list that was given away, without the room that it had for more. Up to 512 bytes, that is a copy if a smaller
 * block is enough. A larger block gets smaller where it is. That can take longer than the check for UTF-8, so a larger block
 * stays as it is, as in Rust, if it has less than 1 KB to spare, and not more than the text is long. */
KR_UNUSED static KrStr kr_str_fit(KrStr s) {
    size_t spare = s.cap - s.len;
    if (spare > 0 && (s.cap <= 512 || spare >= 1024 || spare > s.len)) {
        s.ptr = (uint8_t*)kr_xrealloc(s.ptr, s.cap, s.len);
        s.cap = s.len;
    }
    return s;
}

KR_UNUSED static inline void kr_str_drop(KrStr* s) {
    if (s->ptr != NULL) {
        kr_free(s->ptr, s->cap);
    }
    s->ptr = NULL;
    s->len = 0;
    s->cap = 0;
}

/* Whether two places have the same `n` bytes, for an `n` from 1 to 32 that the compiler knows, as the length of a text that
 * is written in the program. `clang` can compare a `memcmp` with 0 without a call too, but at `-O3` it often puts a step in
 * between, and then it doesn't see any more that only this matters. Two loads can have some bytes in common.
 *
 * `KR_FIXED` asks for that. A function that does has to be `KR_INLINE`, because in a large program `clang` would keep one
 * copy for all callers, which doesn't know the length. */
#if defined(__OPTIMIZE__)
#define KR_FIXED(n) (__builtin_constant_p(n) && (n) > 0 && (n) <= 32)
#else
#define KR_FIXED(n) 0
#endif

KR_UNUSED KR_INLINE uint64_t kr_differ_8(const uint8_t* a, const uint8_t* b, size_t at) {
    uint64_t x, y;
    memcpy(&x, a + at, 8);
    memcpy(&y, b + at, 8);
    return x ^ y;
}

KR_UNUSED KR_INLINE uint32_t kr_differ_4(const uint8_t* a, const uint8_t* b, size_t at) {
    uint32_t x, y;
    memcpy(&x, a + at, 4);
    memcpy(&y, b + at, 4);
    return x ^ y;
}

KR_UNUSED KR_INLINE bool kr_same_fixed(const uint8_t* a, const uint8_t* b, size_t n) {
    if (n > 16) {
        uint64_t first = kr_differ_8(a, b, 0) | kr_differ_8(a, b, 8);
        return (first | kr_differ_8(a, b, n - 16) | kr_differ_8(a, b, n - 8)) == 0;
    }
    if (n >= 8) return (kr_differ_8(a, b, 0) | kr_differ_8(a, b, n - 8)) == 0;
    if (n >= 4) return (kr_differ_4(a, b, 0) | kr_differ_4(a, b, n - 4)) == 0;
    return ((a[0] ^ b[0]) | (a[n / 2] ^ b[n / 2]) | (a[n - 1] ^ b[n - 1])) == 0;
}

KR_UNUSED static inline bool kr_strview_same(KrStrView a, KrStrView b) {
    if (a.len != b.len) return false;
    if (a.len == 0 || a.ptr == b.ptr) return true;
    return memcmp(a.ptr, b.ptr, a.len) == 0;
}

KR_UNUSED KR_INLINE bool kr_strview_eq(KrStrView a, KrStrView b) {
    if (KR_FIXED(b.len)) return a.len == b.len && kr_same_fixed(a.ptr, b.ptr, b.len);
    if (KR_FIXED(a.len)) return a.len == b.len && kr_same_fixed(a.ptr, b.ptr, a.len);
    return kr_strview_same(a, b);
}

/* `memcmp` with a declaration of its own. An empty text can have no address, and the headers of Linux forbid that even for 0
 * bytes, although it works everywhere. A check for 0 bytes before each call made sorting short texts up to 7 % slower. */
#define KR_LABEL_OF(prefix, name) #prefix name
#define KR_LABEL(prefix, name) KR_LABEL_OF(prefix, name)
extern int kr_memcmp(const void* a, const void* b, size_t n) __asm__(KR_LABEL(__USER_LABEL_PREFIX__, "memcmp")) __attribute__((__pure__, __nothrow__));

/* Below 0 if `a` comes before `b`. It has the shape of the comparison in Rust: with an `int`, clang needs more code, and sorting
 * gets a tenth slower. */
KR_UNUSED static inline int64_t kr_strview_cmp(KrStrView a, KrStrView b) {
    size_t m = a.len < b.len ? a.len : b.len;
    int64_t r = kr_memcmp(a.ptr, b.ptr, m);
    return r != 0 ? r : (int64_t)a.len - (int64_t)b.len;
}

KR_UNUSED static inline bool kr_str_eq(KrStr a, KrStr b) {
    return kr_strview_eq(kr_str_as_view(&a), kr_str_as_view(&b));
}

KR_UNUSED static inline int64_t kr_str_cmp(KrStr a, KrStr b) {
    return kr_strview_cmp(kr_str_as_view(&a), kr_str_as_view(&b));
}

KR_UNUSED static inline bool kr_is_utf8_boundary(const uint8_t* ptr, size_t len, size_t idx) {
    if (idx == 0 || idx == len) return true;
    if (idx > len) return false;
    return (ptr[idx] & 0xC0u) != 0x80u;
}

KR_UNUSED static inline KrOpt_strview kr_strview_slice_opt(KrStrView s, size_t start, size_t end) {
    KrOpt_strview out;
    if (start > end || end > s.len ||
        !kr_is_utf8_boundary(s.ptr, s.len, start) ||
        !kr_is_utf8_boundary(s.ptr, s.len, end)) {
        out.val.ptr = NULL;
        out.val.len = SIZE_MAX;
        return out;
    }
    out.val.ptr = s.ptr + start;
    out.val.len = end - start;
    return out;
}

/* `from..to` isn't a part of the text `s`: it's too long, it's the wrong way round, or it cuts a character in two. */
KR_UNUSED KR_NOINLINE KR_COLD KR_NOMERGE static _Noreturn void kr_panic_text_part(KrStrView s, size_t from, size_t to, const KrAt* at) {
    size_t written = kr_written_end(to, at);
    if (from > s.len || to > s.len) {
        const char* sign_from = kr_sign(&from, KR_BELOW(at, 1u));
        const char* sign_to = kr_sign(&written, KR_BELOW(at, 2u));
        KR_PANIC_SHOW(at, "text part out of bounds: %s%zu%s%s%zu, len %zu", sign_from, from, KR_DOTS(at), sign_to, written, s.len);
    }
    if (from > to) KR_PANIC_SHOW(at, "text part starts at %zu, but ends at %zu", from, written);
    bool is_start = !kr_is_utf8_boundary(s.ptr, s.len, from);
    size_t first = is_start ? from : to;
    size_t end = first;
    while (!kr_is_utf8_boundary(s.ptr, s.len, first)) first--;
    while (!kr_is_utf8_boundary(s.ptr, s.len, end)) end++;
    KR_PANIC_SHOW(at, "text part %zu%s%zu %s in the middle of `%.*s` (bytes %zu..%zu)", from, KR_DOTS(at), written, is_start ? "starts" : "ends",
        (int)(end - first), (const char*)s.ptr + first, first, end);
}

/* `s[a..=b]` isn't a part of the text `s`, see `kr_strview_slice_last`. */
KR_UNUSED KR_NOINLINE KR_COLD KR_NOMERGE static _Noreturn void kr_panic_text_last(KrStrView s, const KrAt* at) {
    KR_PANIC_SHOW(at, "text part is out of bounds, ends before it starts, or cuts a character in two, len %zu", s.len);
}

KR_UNUSED static inline KrStrView kr_strview_slice_checked(KrStrView s, size_t start, size_t end, const KrAt* at) {
    KrOpt_strview o = kr_strview_slice_opt(s, start, end);
    if (o.val.len == SIZE_MAX) {
        kr_panic_text_part(s, start, end, at);
    }
    return o.val;
}

/* For `s[a..=b]`. In fast code the message comes without the numbers: a loop that has to keep them took up to 13 % more time. */
KR_UNUSED static inline KrStrView kr_strview_slice_last(KrStrView s, size_t start, size_t end, const KrAt* at) {
    KrOpt_strview o = kr_strview_slice_opt(s, start, end);
    if (o.val.len == SIZE_MAX) {
#if defined(__OPTIMIZE__)
        kr_panic_text_last(s, at);
#else
        kr_panic_text_part(s, start, end, at);
#endif
    }
    return o.val;
}

KR_UNUSED static inline bool kr_is_ascii_space(uint8_t b) {
    return b == ' ' || b == '\t' || b == '\n' || b == '\r' || b == '\v' || b == '\f';
}

/* White space as `trim` takes it away: what Unicode calls White_Space. */
KR_UNUSED static inline bool kr_is_space(uint32_t c) {
    if (c < 0x80u) return (c == ' ') | (c - '\t' < 5u);
    return c == 0x85u || c == 0xA0u || c == 0x1680u || c - 0x2000u <= 0xAu || c == 0x2028u || c == 0x2029u
        || c == 0x202Fu || c == 0x205Fu || c == 0x3000u;
}

/* How many bytes the white space at `p` has if it isn't ASCII, or 0 if something else is there.
 * These are the characters that Unicode calls White_Space, the same ones as in Rust and Go. */
KR_UNUSED static inline size_t kr_wide_space(const uint8_t* p, size_t len) {
    /* U+0085 and U+00A0, the no-break space */
    if (p[0] == 0xC2u) return len >= 2 && (p[1] == 0x85u || p[1] == 0xA0u) ? 2 : 0;
    if (p[0] < 0xE1u || p[0] > 0xE3u || len < 3) return 0;
    uint32_t code = (uint32_t)p[0] << 16 | (uint32_t)p[1] << 8 | p[2];
    bool is_space = (code >= 0xE28080u && code <= 0xE2808Au) /* U+2000 to U+200A */
        || code == 0xE280A8u || code == 0xE280A9u || code == 0xE280AFu /* U+2028, U+2029, U+202F */
        || code == 0xE19A80u || code == 0xE2819Fu || code == 0xE38080u; /* U+1680, U+205F, U+3000 */
    return is_space ? 3 : 0;
}

/* `trim` for a text with a character at one of its ends that isn't ASCII. */
KR_UNUSED KR_NOINLINE static KrStrView kr_strview_trim_wide(KrStrView s) {
    while (s.len > 0) {
        size_t n = s.ptr[0] < 0x80u ? kr_is_ascii_space(s.ptr[0]) : kr_wide_space(s.ptr, s.len);
        if (n == 0) break;
        s.ptr += n;
        s.len -= n;
    }
    while (s.len > 0) {
        const uint8_t* end = s.ptr + s.len;
        size_t n = 0;
        if (end[-1] < 0x80u) {
            n = kr_is_ascii_space(end[-1]);
        } else if (s.len >= 2 && end[-2] == 0xC2u) {
            n = kr_wide_space(end - 2, 2);
        } else if (s.len >= 3 && end[-3] >= 0xE1u) {
            n = kr_wide_space(end - 3, 3);
        }
        if (n == 0) break;
        s.len -= n;
    }
    return s;
}

/* `trim` for bytes, where only the white space of ASCII counts. */
KR_UNUSED static inline KrStrView kr_bytes_trim(KrStrView s) {
    const uint8_t* p = s.ptr;
    const uint8_t* end = p + s.len;
    /* Most ends are letters, and one comparison is enough for those. */
    while (p != end && *p <= ' ' && kr_is_ascii_space(*p)) p++;
    while (end != p && end[-1] <= ' ' && kr_is_ascii_space(end[-1])) end--;
    s.ptr = p;
    s.len = (size_t)(end - p);
    return s;
}

KR_UNUSED static inline KrStrView kr_strview_trim(KrStrView s) {
    size_t start = 0;
    size_t end = s.len;
    while (start < end && kr_is_ascii_space(s.ptr[start])) start++;
    while (end > start && kr_is_ascii_space(s.ptr[end - 1])) end--;
    KrStrView out;
    out.ptr = s.ptr + start;
    out.len = end - start;
    if (start < end && (s.ptr[start] >= 0x80u || s.ptr[end - 1] >= 0x80u)) return kr_strview_trim_wide(out);
    return out;
}

"#,
    include_str!("runtime/sixteen.h"),
    r#"
#define KR_UTF8_MARKS UINT64_C(0x8080808080808080)

/* Not 0 if one of the next 32 bytes isn't ASCII. */
static inline uint64_t kr_utf8_marks_32(const uint8_t* p) {
    return (kr_utf8_word(p) | kr_utf8_word(p + 8) | kr_utf8_word(p + 16) | kr_utf8_word(p + 24)) & KR_UTF8_MARKS;
}

static inline uint64_t kr_utf8_marks_64(const uint8_t* p) { return kr_utf8_marks_32(p) | kr_utf8_marks_32(p + 32); }

/* How many bytes the character at `i` has, where a byte that isn't ASCII is. 0 if it isn't valid UTF-8. */
static inline size_t kr_utf8_size(const uint8_t* p, size_t i, size_t len) {
    uint8_t b = p[i];
    if (b >= 0xC2u && b <= 0xDFu) return len - i >= 2 && (p[i + 1] & 0xC0u) == 0x80u ? 2 : 0;
    /* The second byte has a smaller range after some first bytes. That rules
     * out codes that are too long, surrogates, and codes above 10FFFF. */
    size_t extra;
    uint8_t low = 0x80u;
    uint8_t high = 0xBFu;
    if (b >= 0xE0u && b <= 0xEFu) {
        extra = 2;
        if (b == 0xE0u) low = 0xA0u;
        if (b == 0xEDu) high = 0x9Fu;
    } else if (b >= 0xF0u && b <= 0xF4u) {
        extra = 3;
        if (b == 0xF0u) low = 0x90u;
        if (b == 0xF4u) high = 0x8Fu;
    } else {
        return 0;
    }
    if (len - i <= extra) return 0;
    if (p[i + 1] < low || p[i + 1] > high) return 0;
    for (size_t k = 2; k <= extra; k++) {
        if ((p[i + k] & 0xC0u) != 0x80u) return 0;
    }
    return extra + 1u;
}

/* Whether the text is valid UTF-8 from `i` on, where a character starts. One character after the other, for a processor that
 * can't do more, and for names. */
KR_UNUSED static bool kr_utf8_simple(const uint8_t* p, size_t i, size_t len) {
    while (i < len) {
        if (p[i] >= 0x80u) {
            size_t size = kr_utf8_size(p, i, len);
            if (size == 0) return false;
            i += size;
        } else if (len - i >= 8) {
            /* The lowest mark is that of the first byte that isn't ASCII. */
            uint64_t marks = kr_utf8_word(p + i) & KR_UTF8_MARKS;
            i += marks == 0 ? 8 : (size_t)__builtin_ctzll(marks) / 8;
        } else {
            i++;
        }
    }
    return true;
}

/* ---- The check for UTF-8, 16 bytes at a time ----
 *
 * This is the way of John Keiser and Daniel Lemire ("Validating UTF-8 in less than one instruction per byte", 2020). Each byte
 * is looked at together with the one before it: three tables, for the two halves of the first byte and the upper half of the
 * second one, say which mistakes are possible. A mistake that is possible in all three is one. The third and fourth byte of a
 * character are the only ones that follow another byte of that kind, so there the bit for that has to be set. */
#if defined(KR_UTF8_FAST)
/* Not 0 where a byte of `now` doesn't fit to the ones before it. `before` has the 16 bytes in front of `now`. */
KR_UTF8_CODE static inline KrBytes16 kr_utf8_mistakes(KrBytes16 before, KrBytes16 now) {
    enum {
        CUT = 1,        /* a first byte, and no other one after it */
        ALONE = 2,      /* an ASCII byte, and one of the others after it */
        LONG_3 = 4,     /* E0 80..9F */
        HIGH = 8,       /* F4 90..BF, F5..FF 90..BF */
        SURROGATE = 16, /* ED A0..BF */
        LONG_2 = 32,    /* C0, C1 */
        LONG_4 = 64,    /* F0 80..8F, and F5..FF 80..8F */
        TWICE = 128,    /* two of the others in a row, which is right for the third and fourth byte */
        ANY = CUT | ALONE | TWICE,
        OVER = ANY | HIGH | LONG_4
    };
    const KrBytes16 first_high = {ALONE, ALONE, ALONE, ALONE, ALONE, ALONE, ALONE, ALONE, TWICE, TWICE, TWICE, TWICE,
                                  CUT | LONG_2, CUT, CUT | LONG_3 | SURROGATE, CUT | HIGH | LONG_4};
    const KrBytes16 first_low = {ANY | LONG_2 | LONG_3 | LONG_4, ANY | LONG_2, ANY, ANY, ANY | HIGH, OVER, OVER, OVER,
                                 OVER, OVER, OVER, OVER, OVER, OVER | SURROGATE, OVER, OVER};
    const KrBytes16 second_high = {CUT, CUT, CUT, CUT, CUT, CUT, CUT, CUT, ALONE | TWICE | LONG_2 | LONG_3 | LONG_4,
                                   ALONE | TWICE | LONG_2 | LONG_3 | HIGH, ALONE | TWICE | LONG_2 | SURROGATE | HIGH,
                                   ALONE | TWICE | LONG_2 | SURROGATE | HIGH, CUT, CUT, CUT, CUT};
    KrBytes16 one = __builtin_shufflevector(before, now, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30);
    KrBytes16 two = __builtin_shufflevector(before, now, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29);
    KrBytes16 three = __builtin_shufflevector(before, now, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28);
    KrBytes16 found = kr_utf8_pick(first_high, one >> 4) & kr_utf8_pick(first_low, one & 15) & kr_utf8_pick(second_high, now >> 4);
    KrBytes16 third_or_fourth = (KrBytes16)(two >= 0xE0) | (KrBytes16)(three >= 0xF0);
    return found ^ (third_or_fourth & TWICE);
}

/* Not 0 if `last` ends in the middle of a character. */
KR_UTF8_CODE static inline KrBytes16 kr_utf8_cut(KrBytes16 last) {
    const KrBytes16 most = {255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 0xEF, 0xDF, 0xBF};
    return (KrBytes16)(last > most);
}

/* Most texts are short, and each has another length. A loop would end after another number of turns each time, and a processor
 * that has guessed wrong loses as much time as the check of a short text takes. So up to 64 bytes there is no loop, and the
 * same is done for all lengths. A text that ends in zeros shows a last character that was cut off. */

/* Up to 15 bytes, with zeros behind them. */
KR_UTF8_CODE KR_NOINLINE static bool kr_utf8_to_15(uint64_t low, uint64_t high) {
    typedef uint64_t Words __attribute__((vector_size(16)));
    return kr_utf8_none(kr_utf8_mistakes((KrBytes16){0}, (KrBytes16)(Words){low, high}));
}

/* 16 to 31 bytes: the first 16, and the rest. */
KR_UTF8_CODE KR_NOINLINE static bool kr_utf8_to_31(const uint8_t* p, size_t len) {
    KrBytes16 a = kr_utf8_load(p);
    return kr_utf8_none(kr_utf8_mistakes((KrBytes16){0}, a) | kr_utf8_mistakes(a, kr_utf8_rest(p, 16, len)));
}

/* 32 to 64 bytes: always four times 16. Some bytes are looked at twice. */
KR_UTF8_CODE KR_NOINLINE static bool kr_utf8_to_64(const uint8_t* p, size_t len) {
    const uint8_t* third = p + (len > 48 ? 32 : 16);
    KrBytes16 a = kr_utf8_load(p);
    KrBytes16 last = kr_utf8_load(p + len - 16);
    return kr_utf8_none(kr_utf8_mistakes((KrBytes16){0}, a) | kr_utf8_mistakes(a, kr_utf8_load(p + 16)) |
                        kr_utf8_mistakes(kr_utf8_load(third - 16), kr_utf8_load(third)) |
                        kr_utf8_mistakes(kr_utf8_load(p + len - 32), last) | kr_utf8_cut(last));
}

/* More than 64 bytes. The first `i` of them are ASCII. */
KR_UTF8_CODE KR_NOINLINE static bool kr_utf8_from_65(const uint8_t* p, size_t i, size_t len) {
    KrBytes16 before = {0};
    for (; len - i >= 64; i += 64) {
        KrBytes16 a = kr_utf8_load(p + i);
        KrBytes16 b = kr_utf8_load(p + i + 16);
        KrBytes16 c = kr_utf8_load(p + i + 32);
        KrBytes16 d = kr_utf8_load(p + i + 48);
        KrBytes16 found;
        if (kr_utf8_any(a | b | c | d, KR_UTF8_MARKS)) {
            found = kr_utf8_mistakes(before, a) | kr_utf8_mistakes(a, b) | kr_utf8_mistakes(b, c) | kr_utf8_mistakes(c, d);
        } else {
            /* Only ASCII, so the one possible mistake is a character in front of it that was cut off. */
            found = kr_utf8_cut(before);
        }
        if (!kr_utf8_none(found)) return false;
        before = d;
    }
    for (; len - i >= 16; i += 16) {
        KrBytes16 now = kr_utf8_load(p + i);
        if (!kr_utf8_none(kr_utf8_mistakes(before, now))) return false;
        before = now;
    }
    return kr_utf8_none(kr_utf8_mistakes(before, kr_utf8_rest(p, i, len)));
}
#endif

/* Whether the bytes are valid UTF-8. Most text is ASCII, so this looks for that first. */
KR_UNUSED static inline __attribute__((always_inline)) bool kr_utf8_check(const uint8_t* p, size_t len, bool tables) {
    size_t i = 0;
    if (len < 16) {
        /* The whole text in two numbers. Their parts overlap, so no loop has to count what is left. */
        uint64_t low;
        uint64_t high = 0;
        if (len >= 8) {
            low = kr_utf8_word(p);
            high = kr_utf8_word(p + len - 8);
            if (((low | high) & KR_UTF8_MARKS) == 0) return true;
            high = high >> 1 >> (8 * (16 - len) - 1); /* in two steps, because a shift by 64 isn't allowed */
        } else if (len >= 4) {
            uint32_t first;
            uint32_t last;
            memcpy(&first, p, 4);
            memcpy(&last, p + len - 4, 4);
            if (((first | last) & UINT32_C(0x80808080)) == 0) return true;
            low = first | (uint64_t)last << 8 * (len - 4);
        } else {
            if (len == 0) return true;
            uint64_t middle = p[len / 2];
            uint64_t last = p[len - 1];
            low = p[0];
            if ((low | middle | last) < 0x80u) return true;
            low |= middle << 8 * (len / 2) | last << 8 * (len - 1);
        }
#if defined(KR_UTF8_FAST)
        if (tables && kr_utf8_can()) return kr_utf8_to_15(low, high);
#endif
    } else if (len < 32) {
        uint64_t all = kr_utf8_word(p) | kr_utf8_word(p + 8) | kr_utf8_word(p + len - 16) | kr_utf8_word(p + len - 8);
        if ((all & KR_UTF8_MARKS) == 0) return true;
#if defined(KR_UTF8_FAST)
        if (tables && kr_utf8_can()) return kr_utf8_to_31(p, len);
#endif
    } else if (len <= 64) {
        if ((kr_utf8_marks_32(p) | kr_utf8_marks_32(p + len - 32)) == 0) return true;
#if defined(KR_UTF8_FAST)
        if (tables && kr_utf8_can()) return kr_utf8_to_64(p, len);
#endif
    } else {
        while (len - i >= 64 && kr_utf8_marks_64(p + i) == 0) i += 64;
        if (len - i < 64 && kr_utf8_marks_64(p + len - 64) == 0) return true;
#if defined(KR_UTF8_FAST)
        if (tables && kr_utf8_can()) return kr_utf8_from_65(p, i, len);
#endif
    }
    return kr_utf8_simple(p, i, len);
}

KR_UNUSED static bool kr_utf8_is_valid(const uint8_t* p, size_t len) { return kr_utf8_check(p, len, true); }

/* The same for names and paths from the system. They are short and mostly ASCII, and a program that checks only such texts, as
 * those of its arguments, doesn't need the tables. */
KR_UNUSED static bool kr_utf8_name_is_valid(const uint8_t* p, size_t len) { return kr_utf8_check(p, len, false); }

KR_UNUSED static inline bool kr_utf8_valid(KrStrView s) {
    return kr_utf8_is_valid(s.ptr, s.len);
}

/* The most bytes for one call of `read` or `write`: macOS refuses more than 2 GB. */
#ifndef KR_SYS_MOST /* a test makes this small */
#define KR_SYS_MOST ((size_t)1 << 30)
#endif

#define KR_READ_TOO_LARGE (-1)

/* Reads until the end. `size` is what the system says the size is, and only a guess: a file can change while this reads it,
 * and files in /proc and pipes say 0. Returns 0, the `errno` of the system, or KR_READ_TOO_LARGE for more than `max` bytes.
 * After an error, `out` is empty.
 *
 * Not inline: its 4,096 bytes of stack would be in the function of the program that reads, and functions that call each other
 * then get 2,600 levels deep instead of 137,000. */
KR_UNUSED KR_NOINLINE static int kr_read_to_end(int fd, size_t size, size_t max, KrStr* out) {
    KrStr got = {NULL, 0, size < max ? size : max};
    got.ptr = (uint8_t*)kr_xmalloc(got.cap);
    int err = 0;
    for (;;) {
        /* With a full block, this mostly finds the end, and then the block doesn't have to grow for it. It has room for a page
         * because some files in /proc/sys only answer the first read, and with less room they leave out the rest. */
        uint8_t piece[4096];
        bool is_full = got.len == got.cap;
        size_t room = is_full ? sizeof(piece) : got.cap - got.len;
        if (room > KR_SYS_MOST) room = KR_SYS_MOST;
        ssize_t n = read(fd, is_full ? piece : got.ptr + got.len, room);
        if (n == 0) break;
        if (n < 0) {
            if (errno == EINTR) continue;
            err = errno;
            break;
        }
        if ((size_t)n > max - got.len) {
            err = KR_READ_TOO_LARGE;
            break;
        }
        if (is_full) {
            size_t cap = got.len + (size_t)n;
            if (cap < got.cap * 2u) cap = got.cap * 2u;
            got.ptr = (uint8_t*)kr_xrealloc(got.ptr, got.cap, cap);
            got.cap = cap;
            memcpy(got.ptr + got.len, piece, (size_t)n);
        }
        got.len += (size_t)n;
    }
    if (err != 0 || got.len == 0) kr_str_drop(&got);
    *out = got;
    return err;
}

/* What does not say its size, such as a pipe or a device, may never end. */
#define KR_READ_UNKNOWN_MOST ((size_t)64 << 20)

KR_UNUSED static KrRes_str_strview kr_read_file_failed(const char* why) {
    KrRes_str_strview res;
    res.is_ok = false;
    res.u.err = kr_strview_lit(why, strlen(why));
    return res;
}

/* Not inline, because of its `struct stat`, see `kr_read_to_end`. */
KR_UNUSED KR_NOINLINE static KrRes_str_strview kr_read_file(KrStrView path) {
    /* C ends a path at the first zero byte, so "secret.txt\0.png" would open
     * "secret.txt". */
    if (path.len > 0 && memchr(path.ptr, 0, path.len) != NULL) return kr_read_file_failed("path contains a zero byte");
    size_t cpath_sz = path.len + 1u;
    char* cpath = (char*)kr_xmalloc(cpath_sz);
    if (path.len > 0) memcpy(cpath, path.ptr, path.len);
    cpath[path.len] = '\0';
    int fd;
    do fd = open(cpath, O_RDONLY | O_CLOEXEC);
    while (fd < 0 && errno == EINTR);
    kr_free(cpath, cpath_sz);
    if (fd < 0) return kr_read_file_failed("could not open file");
    struct stat st;
    size_t size = fstat(fd, &st) == 0 && S_ISREG(st.st_mode) && st.st_size > 0 ? (size_t)st.st_size : 0;
    KrRes_str_strview res;
    int err = kr_read_to_end(fd, size, size + KR_READ_UNKNOWN_MOST, &res.u.ok);
    close(fd);
    if (err != 0) return kr_read_file_failed(err == KR_READ_TOO_LARGE ? "file is larger than allowed" : "error reading file");
    if (!kr_utf8_valid(kr_str_as_view(&res.u.ok))) {
        kr_str_drop(&res.u.ok);
        return kr_read_file_failed("file is not valid UTF-8 text");
    }
    res.is_ok = true;
    return res;
}

/* ============================================================================
 * Hashing for Maps (with random keys for each run)
 *
 * The keys are read from the operating system once, before `main` starts, so no
 * other thread can be running yet and a hash never has to check for them.
 * Nobody outside the program knows them, so nobody can choose map keys that
 * clash.
 *
 * Strings and 128-bit integers use SipHash-1-3. A random starting value for
 * FNV-1a would not be enough, because some strings clash under FNV-1a whatever
 * value it starts from.
 *
 * Integers up to 64 bits use the upper half of `x * mul`, and `add`, with a random
 * `mul` of 128 bits and a random `add`. Then comes a mixing step that never gives two
 * numbers the same result. Any two integers chosen without knowing `mul` and `add` are
 * at most twice as likely to share a slot as two random numbers. This is much faster
 * than SipHash.
 * ============================================================================ */

typedef struct KrHashKeys {
    uint64_t sip[2];
    kr_u128 int_mul;
    uint64_t int_add;
    uint64_t int_mix;
    uint64_t loop_xor;
    uint64_t loop_mul;
} KrHashKeys;

static KrHashKeys kr_hash_keys;

#if defined(__APPLE__)
/* `_POSIX_C_SOURCE` hides this declaration in <stdlib.h>. */
extern void arc4random_buf(void* buf, size_t nbytes);
#endif

KR_UNUSED static bool kr_random_from_device(uint8_t* out, size_t len) {
    int fd = open("/dev/urandom", O_RDONLY | O_CLOEXEC);
    if (fd < 0) return false;
    size_t got = 0;
    while (got < len) {
        ssize_t n = read(fd, out + got, len - got);
        if (n > 0) {
            got += (size_t)n;
        } else if (n < 0 && errno == EINTR) {
            continue;
        } else {
            break;
        }
    }
    close(fd);
    return got == len;
}

KR_UNUSED static void kr_random_bytes(uint8_t* out, size_t len) {
#if defined(__APPLE__)
    arc4random_buf(out, len);
#else
    size_t got = 0;
#if defined(__linux__)
    while (got < len) {
        ssize_t n = getrandom(out + got, len - got, 0);
        if (n > 0) {
            got += (size_t)n;
        } else if (n == 0 || errno != EINTR) {
            break;
        }
    }
#endif
    if (got < len && !kr_random_from_device(out, len)) {
        kr_fatal("could not read random bytes from the operating system");
    }
#endif
}

__attribute__((constructor)) static void kr_hash_keys_init(void) {
    uint8_t raw[sizeof(kr_hash_keys)];
    kr_random_bytes(raw, sizeof(raw));
    memcpy(&kr_hash_keys, raw, sizeof(raw));
    kr_hash_keys.int_mix |= 1u;
    /* For `kr_map_go`, which has bit 0 of each byte, and gets bit `i ^ loop_xor` of the top byte for byte `i`. */
    kr_hash_keys.loop_xor &= 7u;
    kr_hash_keys.loop_mul = 0;
    for (unsigned i = 0; i < 8u; i++) kr_hash_keys.loop_mul |= 1ULL << (56u + (i ^ kr_hash_keys.loop_xor) - 8u * i);
}

typedef struct KrSip {
    uint64_t v0, v1, v2, v3;
} KrSip;

KR_UNUSED static inline uint64_t kr_rotl64(uint64_t x, unsigned r) {
    return (x << r) | (x >> (64u - r));
}

KR_UNUSED static inline void kr_sip_round(KrSip* s) {
    s->v0 += s->v1;
    s->v1 = kr_rotl64(s->v1, 13u) ^ s->v0;
    s->v0 = kr_rotl64(s->v0, 32u);
    s->v2 += s->v3;
    s->v3 = kr_rotl64(s->v3, 16u) ^ s->v2;
    s->v0 += s->v3;
    s->v3 = kr_rotl64(s->v3, 21u) ^ s->v0;
    s->v2 += s->v1;
    s->v1 = kr_rotl64(s->v1, 17u) ^ s->v2;
    s->v2 = kr_rotl64(s->v2, 32u);
}

/* `salt` is a number of the table, see map.h. */
KR_UNUSED static inline KrSip kr_sip_start(uint64_t salt) {
    KrSip s;
    s.v0 = kr_hash_keys.sip[0] ^ salt ^ 0x736f6d6570736575ULL;
    s.v1 = kr_hash_keys.sip[1] ^ 0x646f72616e646f6dULL;
    s.v2 = kr_hash_keys.sip[0] ^ salt ^ 0x6c7967656e657261ULL;
    s.v3 = kr_hash_keys.sip[1] ^ 0x7465646279746573ULL;
    return s;
}

KR_UNUSED static inline void kr_sip_add(KrSip* s, uint64_t m) {
    s->v3 ^= m;
    kr_sip_round(s);
    s->v0 ^= m;
}

KR_UNUSED static inline uint64_t kr_sip_finish(KrSip* s, uint64_t last) {
    kr_sip_add(s, last);
    s->v2 ^= 0xffu;
    kr_sip_round(s);
    kr_sip_round(s);
    kr_sip_round(s);
    return s->v0 ^ s->v1 ^ s->v2 ^ s->v3;
}

KR_UNUSED static inline uint64_t kr_load_le32(const uint8_t* p) {
    return (uint64_t)p[0] | (uint64_t)p[1] << 8 | (uint64_t)p[2] << 16 | (uint64_t)p[3] << 24;
}

KR_UNUSED static inline uint64_t kr_load_le64(const uint8_t* p) {
    return kr_load_le32(p) | kr_load_le32(p + 4) << 32;
}

/* Reads the last 0 to 7 bytes. Some reads overlap, which is harmless: both
 * reads put the same byte in the same place. */
KR_UNUSED static inline uint64_t kr_load_le_tail(const uint8_t* p, size_t len) {
    if (len >= 4u) {
        return kr_load_le32(p) | kr_load_le32(p + len - 4u) << (8u * (len - 4u));
    }
    if (len == 0) return 0;
    size_t mid = len >> 1;
    return (uint64_t)p[0] | (uint64_t)p[mid] << (8u * mid) |
           (uint64_t)p[len - 1u] << (8u * (len - 1u));
}

KR_UNUSED static inline uint64_t kr_hash_key_bytes(const uint8_t* data, size_t len, uint64_t salt) {
    KrSip s = kr_sip_start(salt);
    size_t left = len;
    while (left >= 8u) {
        kr_sip_add(&s, kr_load_le64(data));
        data += 8;
        left -= 8u;
    }
    return kr_sip_finish(&s, (uint64_t)len << 56 | kr_load_le_tail(data, left));
}

/* For everything that isn't a map. */
KR_UNUSED static inline uint64_t kr_hash_bytes(const uint8_t* data, size_t len) { return kr_hash_key_bytes(data, len, 0); }

/* The lowest bits of the result are not good ones. `kr_map_start` takes the middle ones. */
KR_UNUSED static inline uint64_t kr_hash_u64(uint64_t x, uint64_t salt) {
    x ^= salt;
    x = (uint64_t)(((kr_u128)(uint64_t)kr_hash_keys.int_mul * x) >> 64) + (uint64_t)(kr_hash_keys.int_mul >> 64) * x +
        kr_hash_keys.int_add;
    x ^= x >> 32;
    return x * kr_hash_keys.int_mix;
}

KR_UNUSED static inline uint64_t kr_hash_u128(kr_u128 x, uint64_t salt) {
    KrSip s = kr_sip_start(salt);
    kr_sip_add(&s, (uint64_t)x);
    kr_sip_add(&s, (uint64_t)(x >> 64));
    return kr_sip_finish(&s, (uint64_t)16 << 56);
}

/* ============================================================================
 * Checked Division / Remainder & Saturating Float-to-Int Cast Helpers
 * ============================================================================ */

KR_UNUSED static inline int8_t kr_div_i8(int8_t a, int8_t b, const KrAt* at) {
    if (KR_UNLIKELY(b == 0)) kr_panic_at("division by zero", at);
    if (KR_UNLIKELY(a == INT8_MIN && b == -1)) kr_panic_at("integer overflow in division", at);
    return (int8_t)(a / b);
}

KR_UNUSED static inline int8_t kr_rem_i8(int8_t a, int8_t b, const KrAt* at) {
    if (KR_UNLIKELY(b == 0)) kr_panic_at("remainder by zero", at);
    if (KR_UNLIKELY(a == INT8_MIN && b == -1)) kr_panic_at("integer overflow in remainder", at);
    return (int8_t)(a % b);
}

KR_UNUSED static inline int16_t kr_div_i16(int16_t a, int16_t b, const KrAt* at) {
    if (KR_UNLIKELY(b == 0)) kr_panic_at("division by zero", at);
    if (KR_UNLIKELY(a == INT16_MIN && b == -1)) kr_panic_at("integer overflow in division", at);
    return (int16_t)(a / b);
}

KR_UNUSED static inline int16_t kr_rem_i16(int16_t a, int16_t b, const KrAt* at) {
    if (KR_UNLIKELY(b == 0)) kr_panic_at("remainder by zero", at);
    if (KR_UNLIKELY(a == INT16_MIN && b == -1)) kr_panic_at("integer overflow in remainder", at);
    return (int16_t)(a % b);
}

KR_UNUSED static inline int32_t kr_div_i32(int32_t a, int32_t b, const KrAt* at) {
    if (KR_UNLIKELY(b == 0)) kr_panic_at("division by zero", at);
    if (KR_UNLIKELY(a == INT32_MIN && b == -1)) kr_panic_at("integer overflow in division", at);
    return a / b;
}

KR_UNUSED static inline int32_t kr_rem_i32(int32_t a, int32_t b, const KrAt* at) {
    if (KR_UNLIKELY(b == 0)) kr_panic_at("remainder by zero", at);
    if (KR_UNLIKELY(a == INT32_MIN && b == -1)) kr_panic_at("integer overflow in remainder", at);
    return a % b;
}

KR_UNUSED static inline int64_t kr_div_i64(int64_t a, int64_t b, const KrAt* at) {
    if (KR_UNLIKELY(b == 0)) kr_panic_at("division by zero", at);
    if (KR_UNLIKELY(a == INT64_MIN && b == -1)) kr_panic_at("integer overflow in division", at);
    return a / b;
}

KR_UNUSED static inline int64_t kr_rem_i64(int64_t a, int64_t b, const KrAt* at) {
    if (KR_UNLIKELY(b == 0)) kr_panic_at("remainder by zero", at);
    if (KR_UNLIKELY(a == INT64_MIN && b == -1)) kr_panic_at("integer overflow in remainder", at);
    return a % b;
}

KR_UNUSED static inline ptrdiff_t kr_div_isize(ptrdiff_t a, ptrdiff_t b, const KrAt* at) {
    if (KR_UNLIKELY(b == 0)) kr_panic_at("division by zero", at);
    if (KR_UNLIKELY(a == PTRDIFF_MIN && b == -1)) kr_panic_at("integer overflow in division", at);
    return a / b;
}

KR_UNUSED static inline ptrdiff_t kr_rem_isize(ptrdiff_t a, ptrdiff_t b, const KrAt* at) {
    if (KR_UNLIKELY(b == 0)) kr_panic_at("remainder by zero", at);
    if (KR_UNLIKELY(a == PTRDIFF_MIN && b == -1)) kr_panic_at("integer overflow in remainder", at);
    return a % b;
}

KR_UNUSED static inline uint64_t kr_div_u64(uint64_t a, uint64_t b, const KrAt* at) {
    if (KR_UNLIKELY(b == 0)) kr_panic_at("division by zero", at);
    return a / b;
}

KR_UNUSED static inline uint64_t kr_rem_u64(uint64_t a, uint64_t b, const KrAt* at) {
    if (KR_UNLIKELY(b == 0)) kr_panic_at("remainder by zero", at);
    return a % b;
}

/* `x as int` for a number with decimals: they are cut off, NaN becomes 0, and a number that doesn't fit becomes the nearest
 * limit. C leaves all of that open. But from version 14 on, clang promises it for a plain cast if it gets
 * `-fno-strict-float-cast-overflow`, and on ARM that is a single instruction. `KR_CASTS_FIT` says that it gets the flag.
 * The clang of Apple counts differently: its 14.0.0 doesn't promise that yet. */
#if defined(KR_CASTS_FIT) && __clang_major__ >= (defined(__apple_build_version__) ? 15 : 14)
#define KR_FLOAT_TO(name, type, v) ((type)(v))
#else
#define KR_FLOAT_TO(name, type, v) kr_f64_to_##name((double)(v))
KR_UNUSED static inline int8_t kr_f64_to_i8(double v) {
    if (isnan(v)) return 0;
    if (v <= -128.0) return INT8_MIN;
    if (v >= 127.0) return INT8_MAX;
    return (int8_t)v;
}

KR_UNUSED static inline int16_t kr_f64_to_i16(double v) {
    if (isnan(v)) return 0;
    if (v <= -32768.0) return INT16_MIN;
    if (v >= 32767.0) return INT16_MAX;
    return (int16_t)v;
}

KR_UNUSED static inline int32_t kr_f64_to_i32(double v) {
    if (isnan(v)) return 0;
    if (v <= -2147483648.0) return INT32_MIN;
    if (v >= 2147483647.0) return INT32_MAX;
    return (int32_t)v;
}

KR_UNUSED static inline int64_t kr_f64_to_i64(double v) {
    if (isnan(v)) return 0;
    if (v <= -0x1p63) return INT64_MIN;
    if (v >= 0x1p63) return INT64_MAX;
    return (int64_t)v;
}

KR_UNUSED static inline ptrdiff_t kr_f64_to_isize(double v) {
    return sizeof(ptrdiff_t) == 8 ? (ptrdiff_t)kr_f64_to_i64(v) : (ptrdiff_t)kr_f64_to_i32(v);
}

KR_UNUSED static inline uint8_t kr_f64_to_u8(double v) {
    if (isnan(v) || v <= 0.0) return 0;
    if (v >= 255.0) return UINT8_MAX;
    return (uint8_t)v;
}

KR_UNUSED static inline uint16_t kr_f64_to_u16(double v) {
    if (isnan(v) || v <= 0.0) return 0;
    if (v >= 65535.0) return UINT16_MAX;
    return (uint16_t)v;
}

KR_UNUSED static inline uint32_t kr_f64_to_u32(double v) {
    if (isnan(v) || v <= 0.0) return 0;
    if (v >= 4294967295.0) return UINT32_MAX;
    return (uint32_t)v;
}

KR_UNUSED static inline uint64_t kr_f64_to_u64(double v) {
    if (isnan(v) || v <= 0.0) return 0;
    if (v >= 0x1p64) return UINT64_MAX;
    return (uint64_t)v;
}

KR_UNUSED static inline size_t kr_f64_to_usize(double v) {
    return sizeof(size_t) == 8 ? (size_t)kr_f64_to_u64(v) : (size_t)kr_f64_to_u32(v);
}
#endif

/* 128 bits, without the function that clang would call. Most numbers fit into 64 bits. The others have no decimals, so their
 * 53 bits only have to be moved to the left. */
KR_UNUSED static inline kr_u128 kr_f64_moved(double v) {
    uint64_t bits;
    memcpy(&bits, &v, sizeof(bits));
    return (kr_u128)((bits & 0xFFFFFFFFFFFFFu) | 0x10000000000000u) << ((bits >> 52 & 0x7FFu) - 1075u);
}

KR_UNUSED static inline kr_i128 kr_f64_to_i128(double v) {
    if (KR_LIKELY(v > -0x1p63 && v < 0x1p63)) return (int64_t)v;
    if (isnan(v)) return 0;
    if (v <= -0x1p127) return KR_I128_MIN;
    if (v >= 0x1p127) return KR_I128_MAX;
    return v < 0.0 ? -(kr_i128)kr_f64_moved(v) : (kr_i128)kr_f64_moved(v);
}

KR_UNUSED static inline kr_u128 kr_f64_to_u128(double v) {
    if (KR_LIKELY(v >= 0.0 && v < 0x1p64)) return (uint64_t)v;
    if (isnan(v) || v <= 0.0) return 0;
    if (v >= 0x1p128) return KR_U128_MAX;
    return kr_f64_moved(v);
}

/* `x.min(y)` and `x.max(y)`. If one of the two is a nan, the result is the other one. C leaves open whether
 * -0.0 or 0.0 is the smaller one, and x86-64 just takes the second. On ARM it is -0.0, so it is everywhere.
 *
 * Other ways were measured on x86-64. The least of a list / of each pair in two lists / a sum of such results, in
 * ms, with clang 18, and nearly the same with clang 21:
 *   this one                                       41 / 8.4 / 14
 *   `f64::min` of Rust 1.93, either zero           38 / 5.8 / 13
 *   `fmin` alone, either zero                      38 / 5.8 / 13, a list with clang 21: 9.5
 *   `isnan` first, then `signbit` if a == b        16 / 17 / 15
 *   `a < b`, then `b < a`, each with a jump        5.6 / 95 / 101
 *   no jumps: masks, choices, or both orders       37 to 103 / 6.4 to 15 / 17 to 22
 * `__builtin_fminimum_num` of clang 20 and 21 gives the wrong zero.
 *
 * On ARM the processor knows it, but clang 14 to 18 don't: if they know both numbers while they build, they
 * calculate the result themselves and take the first zero. clang 19 to 21 are right. So a -0.0 that is known goes
 * the long way. One case is left: a loop whose numbers are all known. clang writes out its rounds one after the
 * other, from about 9 rounds on only after it has answered `__builtin_constant_p`. Always going the long way would be
 * right there too, but the larger of each pair then takes 1.25 times as long, and `x.max(0.0).min(1.0)` 2.8 times. */
#if defined(__aarch64__)
#define KR_IS_KNOWN_MINUS_ZERO(x) (__builtin_constant_p(x) && (x) == 0 && signbit(x))
#define KR_KNOWS_ZEROS(a, b) (!KR_IS_KNOWN_MINUS_ZERO(a) && !KR_IS_KNOWN_MINUS_ZERO(b))
#else
#define KR_KNOWS_ZEROS(a, b) false
#endif
#define KR_MIN_MAX(name, type, bits, op, c_name)                              \
    KR_UNUSED static inline type name(type a, type b) {                       \
        if (KR_KNOWS_ZEROS(a, b) || a != b) return c_name(a, b);              \
        bits x, y;                                                            \
        memcpy(&x, &a, sizeof(x));                                            \
        memcpy(&y, &b, sizeof(y));                                            \
        x = x op y; /* a and b are equal, so only the sign of a 0 can change */ \
        memcpy(&a, &x, sizeof(a));                                            \
        return a;                                                             \
    }
/* In front of the loop that looks for the smallest or largest number of 64 bits. x86-64 can't compare two of them side by
 * side in one instruction, but clang does it with several, which takes 5 times as long as one number after the other.
 * `KR_FIRST` is where that loop starts. Item 0 is the best one already. With an even length, ARM takes it again, so that no
 * item is left over behind the loop: that saves up to half the time. On x86-64 it would take up to 4 times as long. */
#if defined(__x86_64__)
#define KR_ONE_BY_ONE _Pragma("clang loop vectorize(disable)")
#define KR_FIRST(n) 1
#else
#define KR_ONE_BY_ONE
#define KR_FIRST(n) ((n) & 1)
#endif
/* `KR_IF_SHORT(max, i32, 4)` goes in front of that loop, for numbers of 32 and 64 bits. In a short list, clang takes one item
 * after the other. ARM is faster with 4 or 2 side by side there too: the last ones of the list first, then all from the start
 * on, so some can be in it twice. */
#if defined(__aarch64__)
#define KR_IF_SHORT(op, name, lanes) if (_n >= lanes && _n < 8 * lanes) _best = kr_short_##op##_##name((const void*)_xs, _n); else
#define KR_SHORT_OF(name, type, lanes, op)                                    \
    KR_UNUSED static inline type name(const type* xs, size_t n) {             \
        typedef type V __attribute__((vector_size(16)));                      \
        V best, x;                                                            \
        memcpy(&best, xs + (n - lanes), sizeof(V));                           \
        _Pragma("clang loop vectorize(disable) interleave(disable) unroll(disable)") \
        for (size_t i = 0; i + lanes < n; i += lanes) {                       \
            memcpy(&x, xs + i, sizeof(V));                                    \
            best = __builtin_elementwise_##op(best, x);                       \
        }                                                                     \
        return __builtin_reduce_##op(best);                                   \
    }
KR_SHORT_OF(kr_short_min_i32, int32_t, 4, min)
KR_SHORT_OF(kr_short_max_i32, int32_t, 4, max)
KR_SHORT_OF(kr_short_min_u32, uint32_t, 4, min)
KR_SHORT_OF(kr_short_max_u32, uint32_t, 4, max)
KR_SHORT_OF(kr_short_min_i64, int64_t, 2, min)
KR_SHORT_OF(kr_short_max_i64, int64_t, 2, max)
KR_SHORT_OF(kr_short_min_u64, uint64_t, 2, min)
KR_SHORT_OF(kr_short_max_u64, uint64_t, 2, max)
#else
#define KR_IF_SHORT(op, name, lanes)
#endif
KR_MIN_MAX(kr_min_f32, float, uint32_t, |, fminf)
KR_MIN_MAX(kr_max_f32, float, uint32_t, &, fmaxf)
KR_MIN_MAX(kr_min_f64, double, uint64_t, |, fmin)
KR_MIN_MAX(kr_max_f64, double, uint64_t, &, fmax)
/* `xs.min()` and `xs.max()` for floats, with at least one item: the same as `x.min(y)` for one item after the other. In a
 * long list, several items go side by side, and the last ones can be in it twice. */
#if defined(__aarch64__)
/* ARM has that as one instruction. It is written by hand for two reasons: up to clang 18, a loop with `fmax` takes one item
 * at a time, which takes 2.5 to 5 times as long, and if clang knows the numbers, it gives the wrong zero (see above). */
#define KR_MIN_MAX_OF(name, type, lanes, v, s, op, across)                    \
    KR_UNUSED static type name(const type* xs, size_t n) {                    \
        typedef type V __attribute__((vector_size(16)));                      \
        type best = xs[0];                                                    \
        if (lanes == 4 && n >= 4 && n < 16) {                                 \
            V last, one;                                                      \
            memcpy(&last, xs + (n - 4), sizeof(V));                           \
            for (size_t i = 0; i + 4 < n; i += 4) {                           \
                memcpy(&one, xs + i, sizeof(V));                              \
                __asm__(op " %0." v ", %0." v ", %1." v : "+w"(last) : "w"(one)); \
            }                                                                 \
            __asm__(across " %" s "0, %1." v : "=w"(best) : "w"(last));       \
            return best;                                                      \
        }                                                                     \
        if (n < 4 * lanes) {                                                  \
            for (size_t i = 1; i < n; i++) __asm__(op " %" s "0, %" s "0, %" s "1" : "+w"(best) : "w"(xs[i])); \
            return best;                                                      \
        }                                                                     \
        V m[4], x[4];                                                         \
        memcpy(m, xs, sizeof(m));                                             \
        for (size_t i = 4 * lanes; i < n; i += 4 * lanes) {                   \
            memcpy(x, xs + (n - i >= 4 * lanes ? i : n - 4 * lanes), sizeof(x)); \
            for (size_t j = 0; j < 4; j++) __asm__(op " %0." v ", %0." v ", %1." v : "+w"(m[j]) : "w"(x[j])); \
        }                                                                     \
        for (size_t j = 1; j < 4; j++) __asm__(op " %0." v ", %0." v ", %1." v : "+w"(m[0]) : "w"(m[j])); \
        __asm__(across " %" s "0, %1." v : "=w"(best) : "w"(m[0]));           \
        return best;                                                          \
    }
KR_MIN_MAX_OF(kr_min_of_f32, float, 4, "4s", "s", "fminnm", "fminnmv")
KR_MIN_MAX_OF(kr_max_of_f32, float, 4, "4s", "s", "fmaxnm", "fmaxnmv")
KR_MIN_MAX_OF(kr_min_of_f64, double, 2, "2d", "d", "fminnm", "fminnmp")
KR_MIN_MAX_OF(kr_max_of_f64, double, 2, "2d", "d", "fmaxnm", "fmaxnmp")
#else
/* x86-64 needs several instructions for it, so it uses `x < m ? x : m`, which is one and keeps `m` if `x` is a nan. It can't
 * tell -0.0 from 0.0, and `worst` is also what is left if all are nan. For these two results, `_zero` and `_worst` look at all
 * items once more, several at once. The empty `__asm__` keeps the two questions apart: clang makes one test with 20
 * instructions out of them, which took longer than a list with 3 items. A short list has its loop at the place of the call. */
#define KR_MIN_MAX_OF(name, type, bits, k, sign, worst, one)                 \
    KR_UNUSED static __attribute__((noinline)) type name##_zero(const type* xs, size_t n) { \
        const type zero = one((type)0.0, (type)-0.0);                        \
        bits want;                                                           \
        bool any = false;                                                    \
        memcpy(&want, &zero, sizeof(want));                                  \
        for (size_t i = 0; i < n; i++) {                                     \
            bits x;                                                          \
            memcpy(&x, &xs[i], sizeof(x));                                   \
            any |= x == want;                                                \
        }                                                                    \
        return any ? zero : -zero;                                           \
    }                                                                        \
    KR_UNUSED static __attribute__((noinline)) type name##_worst(const type* xs, size_t n) { \
        bool none = true;                                                    \
        for (size_t i = 0; i < n; i++) none &= xs[i] != worst;               \
        return none ? xs[0] : worst;                                         \
    }                                                                        \
    KR_UNUSED static inline type name##_sure(const type* xs, size_t n, type best) { \
        if (best == 0) return name##_zero(xs, n);                            \
        __asm__("" : "+x"(best));                                            \
        return best == worst ? name##_worst(xs, n) : best;                   \
    }                                                                        \
    KR_UNUSED static __attribute__((noinline)) type name##_wide(const type* xs, size_t n) { \
        type m[k];                                                           \
        for (size_t j = 0; j < k; j++) m[j] = xs[j] sign worst ? xs[j] : worst; \
        for (size_t i = k; i < n; i += k) {                                  \
            const type* x = xs + (n - i >= k ? i : n - k);                   \
            for (size_t j = 0; j < k; j++) m[j] = x[j] sign m[j] ? x[j] : m[j]; \
        }                                                                    \
        for (size_t j = 1; j < k; j++) m[0] = m[j] sign m[0] ? m[j] : m[0];  \
        return name##_sure(xs, n, m[0]);                                     \
    }                                                                        \
    KR_UNUSED static inline type name(const type* xs, size_t n) {            \
        if (n >= 2 * k) return name##_wide(xs, n);                           \
        type best = worst;                                                   \
        for (size_t i = 0; i < n; i++) best = xs[i] sign best ? xs[i] : best; \
        return name##_sure(xs, n, best);                                     \
    }
KR_MIN_MAX_OF(kr_min_of_f32, float, uint32_t, 16, <, INFINITY, kr_min_f32)
KR_MIN_MAX_OF(kr_max_of_f32, float, uint32_t, 16, >, -INFINITY, kr_max_f32)
KR_MIN_MAX_OF(kr_min_of_f64, double, uint64_t, 8, <, INFINITY, kr_min_f64)
KR_MIN_MAX_OF(kr_max_of_f64, double, uint64_t, 8, >, -INFINITY, kr_max_f64)
#endif

/* ============================================================================
 * Printing Helpers (space-separated values + newline)
 * ============================================================================ */

/* ---- Values as text ----
 *
 * `print` and formatted text both use these, so they always look the same. Each
 * one writes at most KR_FMT_MOST bytes, without a zero byte at the end, and
 * returns how many. */
#define KR_FMT_MOST 64u
#define KR_FMT_SPEC_MOST 360u

/* The 8 digits of a number, one in each byte, with the first digit in the lowest one. */
KR_UNUSED static inline uint64_t kr_eight_digits(uint32_t number) {
    uint64_t v = (uint64_t)(number % 10000u) << 32 | number / 10000u;
    uint64_t hundreds = ((v * 10486u) >> 20) & UINT64_C(0x0000007f0000007f);
    v = (v - 100u * hundreds) << 16 | hundreds;
    uint64_t tens = ((v * 103u) >> 10) & UINT64_C(0x000f000f000f000f);
    return (v - 10u * tens) << 8 | tens;
}

typedef uint64_t KrTwoLongs __attribute__((vector_size(16)));
typedef uint32_t KrFourWords __attribute__((vector_size(16)));
typedef uint16_t KrEightHalves __attribute__((vector_size(16)));

/* Two numbers below 10^8 as 16 digits, each from 0 to 9. */
KR_UNUSED static inline KrTwoLongs kr_sixteen_digits(uint32_t upper, uint32_t lower) {
    /* Each step splits all parts in two. The upper half of a part is first in the text, so it goes to the lower bits. */
    const uint64_t split = (UINT64_C(10000) << 32) - 1u;
    KrTwoLongs all = {((uint64_t)upper << 32) - upper / 10000u * split, ((uint64_t)lower << 32) - lower / 10000u * split};
    KrFourWords words = (KrFourWords)all;
    words = (words << 16) - ((words * 10486u) >> 20) * ((100u << 16) - 1u);
    KrEightHalves halves = (KrEightHalves)words;
    halves = (halves << 8) - ((halves * 103u) >> 10) * ((10u << 8) - 1u);
    return (KrTwoLongs)halves;
}

KR_UNUSED static inline void kr_fmt_eight_digits(uint32_t number, uint8_t* out) {
    uint64_t text = kr_eight_digits(number) | UINT64_C(0x3030303030303030);
    memcpy(out, &text, 8);
}

/* `number` is below 10^16. */
KR_UNUSED static inline void kr_fmt_sixteen_digits(uint64_t number, uint8_t* out) {
    KrTwoLongs text = kr_sixteen_digits((uint32_t)(number / 100000000u), (uint32_t)(number % 100000000u));
    text |= UINT64_C(0x3030303030303030);
    memcpy(out, &text, 16);
}

/* Up to 8 digits, without zeros at the start. It always writes 8 bytes. */
KR_UNUSED static inline size_t kr_fmt_short(uint32_t v, uint8_t* out) {
    if (v < 10u) {
        out[0] = (uint8_t)('0' + v);
        return 1;
    }
    uint64_t digits = kr_eight_digits(v);
    size_t zeros = (size_t)__builtin_ctzll(digits) / 8u;
    digits = (digits | UINT64_C(0x3030303030303030)) >> 8u * zeros;
    memcpy(out, &digits, 8);
    return 8u - zeros;
}

/* `out` needs room for 24 bytes. */
KR_UNUSED static size_t kr_fmt_u64(uint64_t v, uint8_t* out) {
    if (v < 100000000u) return kr_fmt_short((uint32_t)v, out);
    if (v < UINT64_C(10000000000000000)) {
        size_t n = kr_fmt_short((uint32_t)(v / 100000000u), out);
        kr_fmt_eight_digits((uint32_t)(v % 100000000u), out + n);
        return n + 8u;
    }
    size_t n = kr_fmt_short((uint32_t)(v / UINT64_C(10000000000000000)), out);
    kr_fmt_sixteen_digits(v % UINT64_C(10000000000000000), out + n);
    return n + 16u;
}

KR_UNUSED static inline size_t kr_fmt_i64(int64_t v, uint8_t* out) {
    if (v >= 0) return kr_fmt_u64((uint64_t)v, out);
    out[0] = '-';
    return 1u + kr_fmt_u64(0u - (uint64_t)v, out + 1);
}

/* v / 10^16. That is v / 2^16 / 5^16, and the second part is a multiplication by 2^165 / 5^16, rounded up. The compiler
 * would call a function that takes much longer. */
KR_UNUSED static inline kr_u128 kr_without_sixteen_digits(kr_u128 v) {
    const uint64_t high = UINT64_C(0xe69594bec44de15b);
    const uint64_t low = UINT64_C(0x4c2ebe687989a9b4);
    v >>= 16;
    uint64_t a = (uint64_t)(v >> 64);
    uint64_t b = (uint64_t)v;
    kr_u128 upper = (kr_u128)a * low;
    kr_u128 lower = (kr_u128)b * high;
    kr_u128 middle = (((kr_u128)b * low) >> 64) + (uint64_t)upper + (uint64_t)lower;
    return ((kr_u128)a * high + (upper >> 64) + (lower >> 64) + (middle >> 64)) >> 37;
}

KR_UNUSED static size_t kr_fmt_u128(kr_u128 v, uint8_t* out) {
    if (v <= UINT64_MAX) return kr_fmt_u64((uint64_t)v, out);
    kr_u128 upper = kr_without_sixteen_digits(v);
    size_t n = kr_fmt_u128(upper, out);
    kr_fmt_sixteen_digits((uint64_t)v - (uint64_t)upper * UINT64_C(10000000000000000), out + n);
    return n + 16u;
}

KR_UNUSED static size_t kr_fmt_i128(kr_i128 v, uint8_t* out) {
    if (v >= 0) return kr_fmt_u128((kr_u128)v, out);
    out[0] = '-';
    return 1u + kr_fmt_u128(-(kr_u128)v, out + 1);
}

KR_UNUSED static size_t kr_fmt_u128_zpad(kr_u128 v, size_t width, uint8_t* out) {
    uint8_t digits[KR_FMT_MOST];
    size_t dlen = kr_fmt_u128(v, digits);
    size_t pad = width > dlen ? width - dlen : 0u;
    if (pad > 0) memset(out, '0', pad);
    memcpy(out + pad, digits, dlen);
    return pad + dlen;
}

KR_UNUSED static size_t kr_fmt_i128_zpad(kr_i128 v, size_t width, uint8_t* out) {
    if (v >= 0) return kr_fmt_u128_zpad((kr_u128)v, width, out);
    out[0] = '-';
    size_t inner = width > 0 ? width - 1u : 0u;
    return 1u + kr_fmt_u128_zpad(-(kr_u128)v, inner, out + 1);
}

KR_UNUSED static size_t kr_fmt_u128_hex(kr_u128 v, bool upper, size_t width, uint8_t* out) {
    const char* hex = upper ? "0123456789ABCDEF" : "0123456789abcdef";
    uint8_t digits[32];
    size_t at = sizeof(digits);
    do {
        digits[--at] = (uint8_t)hex[(unsigned)(v & 0xFu)];
        v >>= 4;
    } while (v > 0);
    size_t dlen = sizeof(digits) - at;
    size_t pad = width > dlen ? width - dlen : 0u;
    if (pad > 0) memset(out, '0', pad);
    memcpy(out + pad, digits + at, dlen);
    return pad + dlen;
}

KR_UNUSED static size_t kr_fmt_i128_hex(kr_i128 v, bool upper, size_t width, uint8_t* out) {
    if (v >= 0) return kr_fmt_u128_hex((kr_u128)v, upper, width, out);
    out[0] = '-';
    size_t inner = width > 0 ? width - 1u : 0u;
    return 1u + kr_fmt_u128_hex(-(kr_u128)v, upper, inner, out + 1);
}

KR_UNUSED static inline size_t kr_fmt_text(const char* text, uint8_t* out) {
    size_t len = strlen(text);
    memcpy(out, text, len);
    return len;
}

KR_UNUSED static size_t kr_fmt_float_prec(double v, int prec, uint8_t* out) {
    if (isnan(v)) return kr_fmt_text("nan", out);
    if (isinf(v)) return kr_fmt_text(v < 0 ? "-inf" : "inf", out);
    char buf[KR_FMT_SPEC_MOST];
    int n = snprintf(buf, sizeof(buf), "%.*f", prec, v);
    if (n <= 0) return 0;
    size_t len = (size_t)n < sizeof(buf) ? (size_t)n : sizeof(buf) - 1u;
    memcpy(out, buf, len);
    return len;
}

KR_UNUSED static inline size_t kr_fmt_bool(bool b, uint8_t* out) {
    memcpy(out, b ? "true" : "fals", 4);
    out[4] = 'e';
    return b ? 4u : 5u;
}

/* Writes one character as UTF-8 and returns how many bytes it took, 1 to 4. */
KR_UNUSED static size_t kr_utf8_encode(uint32_t cp, uint8_t* out) {
    size_t n = 0;
    if (cp <= 0x7Fu) {
        out[n++] = (uint8_t)cp;
    } else if (cp <= 0x7FFu) {
        out[n++] = (uint8_t)(0xC0u | (cp >> 6));
        out[n++] = (uint8_t)(0x80u | (cp & 0x3Fu));
    } else if (cp <= 0xFFFFu) {
        out[n++] = (uint8_t)(0xE0u | (cp >> 12));
        out[n++] = (uint8_t)(0x80u | ((cp >> 6) & 0x3Fu));
        out[n++] = (uint8_t)(0x80u | (cp & 0x3Fu));
    } else {
        out[n++] = (uint8_t)(0xF0u | (cp >> 18));
        out[n++] = (uint8_t)(0x80u | ((cp >> 12) & 0x3Fu));
        out[n++] = (uint8_t)(0x80u | ((cp >> 6) & 0x3Fu));
        out[n++] = (uint8_t)(0x80u | (cp & 0x3Fu));
    }
    return n;
}

KR_UNUSED static inline size_t kr_fmt_char(uint32_t cp, uint8_t* out) {
    return kr_utf8_encode(cp, out);
}

"#,
    include_str!("runtime/floats.h"),
    r#"
/* ---- Printing ----
 *
 * A line goes out in one piece, also if other threads print at the same time. So a thread keeps the values of a line until
 * it is complete, and then hands it to the system with one call. The C library isn't asked to do that: on macOS it sends a
 * text line by line, and it loses something if a signal comes or if the file never waits. All values are ready before the
 * first one is printed, so a thread has only one such line at a time, and a long text can stay where it is. A line of more
 * than KR_LINE_MOST bytes can need several calls. Then the thread holds the output from the first one to the last. */

#define KR_OUT_MOST ((size_t)1 << 30) /* macOS refuses more than 2 GB at once */
#define KR_LINE_MOST 65536u
#define KR_LINE_TEXTS 4 /* so many long texts can stay where they are */

/* Hands all parts to the system, together if it takes them all, and changes `parts` for that. Returns 0 or why it can't.
 * The file can be one that never waits, such as a pipe that another program has set up like that. Then this waits. */
KR_UNUSED KR_NOINLINE KR_COMPACT static int kr_out_all(int fd, struct iovec* parts, int count) {
    for (;;) {
        while (count > 0 && parts->iov_len == 0) {
            parts++;
            count--;
        }
        if (count == 0) return 0;
        size_t all = 0;
        for (int i = 0; i < count; i++) all += parts[i].iov_len;
        size_t first = parts->iov_len < KR_OUT_MOST ? parts->iov_len : KR_OUT_MOST;
        bool one = count == 1 || all > KR_OUT_MOST;
        ssize_t n = one ? write(fd, parts->iov_base, first) : writev(fd, parts, count);
        if (KR_LIKELY(n == (ssize_t)all)) return 0;
        if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) {
            struct pollfd room = {fd, POLLOUT, 0};
            /* A few files can't be asked. */
            struct timespec moment = {0, 1000000};
            if (poll(&room, 1, -1) > 0 && (room.revents & POLLNVAL) != 0) nanosleep(&moment, NULL);
        } else if (n < 0 && errno != EINTR) {
            return errno;
        } else if (n == 0) {
            return EIO; /* no system does this, but it would never end */
        }
        for (size_t done = n > 0 ? (size_t)n : 0; done > 0;) {
            size_t part = done < parts->iov_len ? done : parts->iov_len;
            parts->iov_base = (uint8_t*)parts->iov_base + part;
            parts->iov_len -= part;
            done -= part;
            if (parts->iov_len == 0) {
                parts++;
                count--;
            }
        }
    }
}

/* Whether nobody can read what this output gets: the other end of the pipe is closed, the window of the terminal is gone,
 * or the program never had an output. Then the program goes on. */
KR_UNUSED KR_NOINLINE KR_COLD static bool kr_out_is_gone(int fd, int err) {
    struct stat file;
    if (err == EIO) return fstat(fd, &file) == 0 && S_ISCHR(file.st_mode);
    return err == EPIPE || err == ECONNRESET || err == EBADF;
}

/* Such as a disk that is full. */
KR_UNUSED KR_NOINLINE KR_COLD KR_NOMERGE static _Noreturn void kr_out_failed(int err) {
    char why[128] = "";
    char message[192];
#if defined(__GLIBC__) && defined(__USE_GNU)
    snprintf(message, sizeof(message), "can't write the output: %s", strerror_r(err, why, sizeof(why)));
#else
    if (strerror_r(err, why, sizeof(why)) != 0) snprintf(why, sizeof(why), "error %d", err);
    snprintf(message, sizeof(message), "can't write the output: %s", why);
#endif
    kr_panic(message);
}

typedef struct {
    size_t len;    /* of what is in `text`, or in `more` */
    size_t from;   /* what comes before this is in `parts` */
    uint8_t* more; /* NULL, or room for KR_LINE_MOST bytes, if `text` is too small. It is freed at the end of the line. */
    int count;
    bool holds;    /* a part of the line is out, so the thread holds the output until the end of the line */
    struct iovec parts[2 * KR_LINE_TEXTS + 2];
    uint8_t text[512];
} KrLine;

static _Thread_local KrLine kr_line;

/* Prints these parts of a line. Returns 0 or why it can't. Then the thread doesn't hold the output anymore. */
KR_UNUSED KR_NOINLINE static int kr_line_out(struct iovec* parts, int count, bool ends) {
    KrLine* line = &kr_line;
    if (!line->holds) {
        kr_writers_lock(stdout);
    }
    if (KR_C_PRINTED) fflush(stdout);
    int fd = KR_STDOUT_FD, err = 0;
    if (fd >= 0) {
        err = kr_out_all(fd, parts, count);
    } else { /* C code has made `stdout` something else, such as a text in memory */
        for (int i = 0; i < count; i++) fwrite(parts[i].iov_base, 1, parts[i].iov_len, stdout);
    }
    if (KR_UNLIKELY(err != 0) && kr_out_is_gone(fd, err)) err = 0;
    line->holds = !ends && err == 0;
    if (!line->holds) funlockfile(stdout);
    return err;
}

/* What is in the buffer since the last long text becomes one of the parts. */
KR_UNUSED static inline void kr_line_part(KrLine* line) {
    uint8_t* buffer = line->more != NULL ? line->more : line->text;
    line->parts[line->count++] = (struct iovec){buffer + line->from, line->len - line->from};
    line->from = line->len;
}

KR_UNUSED KR_NOINLINE static void kr_line_send(KrLine* line, bool ends) {
    kr_line_part(line);
    int err = kr_line_out(line->parts, line->count, ends);
    line->len = line->from = 0;
    line->count = 0;
    if (KR_UNLIKELY(line->more != NULL) && (ends || err != 0)) {
        free(line->more);
        line->more = NULL;
    }
    if (KR_UNLIKELY(err != 0)) kr_out_failed(err);
}

/* Makes room for `len` bytes and one more. Returns true if the text stays where it is and only got a place in the line. */
KR_UNUSED KR_NOINLINE KR_COMPACT static bool kr_line_long(KrLine* line, const uint8_t* text, size_t len) {
    for (;;) {
        size_t room = (line->more != NULL ? KR_LINE_MOST : sizeof(line->text)) - line->len;
        if (len < room) return false;
        if (len >= KR_FMT_MOST && room > 0 && line->count < 2 * KR_LINE_TEXTS) {
            kr_line_part(line);
            line->parts[line->count++] = (struct iovec){(uint8_t*)(uintptr_t)text, len};
            return true;
        }
        uint8_t* more = line->more == NULL ? (uint8_t*)malloc(KR_LINE_MOST) : NULL;
        if (more != NULL) {
            kr_line_part(line);
            line->more = more;
            line->len = line->from = 0;
        } else {
            kr_line_send(line, false);
        }
    }
}

/* Adds a value to the line, and `after`: a space, or the end of the line. A text of KR_FMT_MOST bytes or more has to stay
 * where it is until the end of the line. */
KR_UNUSED KR_NOINLINE static void kr_print_text(const uint8_t* text, size_t len, char after) {
    KrLine* line = &kr_line;
    uint8_t* buffer = line->text;
    if (KR_UNLIKELY(line->more != NULL || len >= sizeof(line->text) - line->len)) {
        if (kr_line_long(line, text, len)) len = 0;
        if (line->more != NULL) buffer = line->more;
    }
    if (len > 0) memcpy(buffer + line->len, text, len);
    line->len += len;
    buffer[line->len++] = (uint8_t)after;
    if (after == '\n') kr_line_send(line, true);
}

/* Writes a line to the error output, in one piece too. The others wait until all of it is written, as for the message of a
 * crash. If it fails, nobody could read a message about that. */
KR_UNUSED KR_NOINLINE static void kr_print_error(KrStrView text) {
    uint8_t line[512];
    struct iovec parts[2] = {{(uint8_t*)(uintptr_t)text.ptr, text.len}, {line, 1}};
    bool is_short = text.len < sizeof(line); /* then one part is faster for the system than two */
    if (is_short) {
        if (text.len > 0) memcpy(line, text.ptr, text.len);
        parts[0] = (struct iovec){line, text.len + 1u};
    }
    line[is_short ? text.len : 0] = '\n';
    kr_writers_lock(stderr);
    (void)kr_out_all(STDERR_FILENO, parts, is_short ? 1 : 2);
    funlockfile(stderr);
}

KR_UNUSED static void kr_print_u64(uint64_t v, char after) {
    uint8_t text[KR_FMT_MOST];
    kr_print_text(text, kr_fmt_u64(v, text), after);
}

KR_UNUSED static void kr_print_i64(int64_t v, char after) {
    uint8_t text[KR_FMT_MOST];
    kr_print_text(text, kr_fmt_i64(v, text), after);
}

KR_UNUSED static void kr_print_u128(kr_u128 v, char after) {
    uint8_t text[KR_FMT_MOST];
    kr_print_text(text, kr_fmt_u128(v, text), after);
}

KR_UNUSED static void kr_print_i128(kr_i128 v, char after) {
    uint8_t text[KR_FMT_MOST];
    kr_print_text(text, kr_fmt_i128(v, text), after);
}

KR_UNUSED static void kr_print_f32(float v, char after) {
    uint8_t text[KR_FMT_MOST];
    kr_print_text(text, kr_fmt_f32(v, text), after);
}

KR_UNUSED static void kr_print_f64(double v, char after) {
    uint8_t text[KR_FMT_MOST];
    kr_print_text(text, kr_fmt_f64(v, text), after);
}

KR_UNUSED static void kr_print_char(uint32_t v, char after) {
    uint8_t text[KR_FMT_MOST];
    kr_print_text(text, kr_fmt_char(v, text), after);
}

KR_UNUSED static void kr_print_bool(bool v, char after) {
    uint8_t text[KR_FMT_MOST];
    kr_print_text(text, kr_fmt_bool(v, text), after);
}

KR_UNUSED static inline void kr_print_strview(KrStrView v, char after) { kr_print_text(v.ptr, v.len, after); }
"#
);

// The C code behind the standard library. Each part goes after `KRAKEN_RUNTIME_H`,
// and only into programs that use the module, so other programs stay small. Some
// parts need others before them. Adding a part twice does no harm.

/// `KrAt` for a C file that needs nothing else of the runtime.
pub const KR_AT_TYPE: &str = "\
#define KR_HIDDEN __attribute__((visibility(\"hidden\")))
typedef struct KrAt {
    const char* file;
    unsigned line;
    unsigned col : 29;
    /* Which numbers of the check can be negative: 1 for the index or the start of a part, 2 for the end of a part. */
    unsigned below : 2;
    /* The part was written with `..=`, and its end is one more than the last position. */
    unsigned with_last : 1;
} KrAt;
";

/// Division and multiplication of 128-bit numbers. Comes after `KRAKEN_RUNTIME_H`, or what the files of a large program share.
pub static KRAKEN_WIDE_H: &str = include_str!("runtime/wide.h");

/// `std/str`.
#[allow(dead_code)] // The compiler does not have the module yet.
pub static KRAKEN_TEXT_H: &str = concat!(include_str!("runtime/text.h"), include_str!("runtime/json.h"));

/// `==` of two `Json`. Needs `KRAKEN_RUNTIME_H` or what the parts of a large program share, and a macro that the compiler writes
/// before it, see `emit_json_equal`. Only programs that compare them get it.
pub static KRAKEN_JSON_EQUAL_H: &str = include_str!("runtime/json_equal.h");

/// Writes the list of functions that led to a crash. A file of its own, which is compiled once and then kept.
pub static KRAKEN_CALLS_C: &str = include_str!("runtime/calls.c");

/// `is_letter()` of a `char`. Needs `KRAKEN_RUNTIME_H` before it.
pub static KRAKEN_LETTERS_H: &str = include_str!("runtime/letters.h");

/// The table for `KRAKEN_LETTERS_H`.
pub static KRAKEN_LETTERS_TABLE_H: &str = include_str!("runtime/letters_table.h");

/// `std/random`. Needs `KRAKEN_RUNTIME_H` before it.
pub static KRAKEN_RANDOM_H: &str = include_str!("runtime/random.h");

/// The table of a map. Needs `KRAKEN_RUNTIME_H` before it. Only programs with a map get it.
pub static KRAKEN_MAP_H: &str = include_str!("runtime/map.h");

/// 16 bytes at once, which `KRAKEN_BYTES_H` needs. It is a piece of `KRAKEN_RUNTIME_H`, so the compiler has it only once.
pub fn sixteen_h() -> &'static str {
    let from = KRAKEN_RUNTIME_H.find("/* ---- 16 bytes at once ----").expect("in the runtime");
    let len = KRAKEN_RUNTIME_H[from..].find("/* ---- */").expect("the end of it");
    &KRAKEN_RUNTIME_H[from..from + len]
}

/// `std/bytes`.
#[allow(dead_code)] // The compiler does not have the module yet.
pub static KRAKEN_BYTES_H: &str = include_str!("runtime/bytes.h");

/// The inner loops of ChaCha20 and argon2 in `std/crypto`. Only programs that use one of the two get it.
pub static KRAKEN_CRYPTO_H: &str = include_str!("runtime/crypto.h");

/// What the next parts share: errors, reading and writing. Needs `KRAKEN_TEXT_H`.
#[allow(dead_code)] // The compiler does not have the module yet.
pub static KRAKEN_SYS_H: &str = include_str!("runtime/sys.h");

/// `std/fs`. Needs `KRAKEN_TEXT_H` and `KRAKEN_SYS_H`.
#[allow(dead_code)] // The compiler does not have the module yet.
pub static KRAKEN_FS_H: &str = include_str!("runtime/fs.h");

/// `std/os`, `std/env` and `std/io`. Needs `KRAKEN_TEXT_H` and `KRAKEN_SYS_H`, and
/// `main` has to call `kr_os_start(argc, argv)` first.
#[allow(dead_code)] // The compiler does not have the module yet.
pub static KRAKEN_OS_H: &str = include_str!("runtime/os.h");

/// `os.output()` and `os.errors()`. Goes after `KRAKEN_SYNC_H`, if the program has that.
pub static KRAKEN_WRITER_H: &str = include_str!("runtime/writer.h");

/// `std/time`.
#[allow(dead_code)] // The compiler does not have the module yet.
pub static KRAKEN_CLOCK_H: &str = include_str!("runtime/clock.h");

/// Function values that can be a closure with variables of its own.
pub static KRAKEN_CLOSURES_H: &str = include_str!("runtime/closures.h");

/// `std/os.exec`. Needs `KRAKEN_TEXT_H`, `KRAKEN_SYS_H` and `KRAKEN_CLOCK_H`.
#[allow(dead_code)] // The compiler does not have the module yet.
pub static KRAKEN_EXEC_H: &str = include_str!("runtime/exec.h");

/// `std/sync` and `spawn`. Needs `KRAKEN_CLOCK_H`, and `#define KR_TASKS 1` before
/// `KRAKEN_RUNTIME_H`.
#[allow(dead_code)] // The compiler does not have the module yet.
pub static KRAKEN_SYNC_H: &str = concat!(
    include_str!("runtime/crash.h"),
    include_str!("runtime/tasks.h"),
    include_str!("runtime/callbacks.h"),
    include_str!("runtime/events.h"),
    include_str!("runtime/sync.h"),
    include_str!("runtime/join.h")
);

/// `std/net`. Needs `KRAKEN_TEXT_H`, `KRAKEN_SYS_H`, `KRAKEN_CLOCK_H` and
/// `KRAKEN_SYNC_H`.
#[allow(dead_code)] // The compiler does not have the module yet.
pub static KRAKEN_NET_H: &str = include_str!("runtime/net.h");

/// `std/sqlite`. Needs `KRAKEN_TEXT_H`, `KRAKEN_SYS_H` and `KRAKEN_CLOCK_H`, and the
/// program has to be linked with `sqlite::SOURCE`.
#[allow(dead_code)] // The compiler does not have the module yet.
pub static KRAKEN_SQLITE_H: &str = include_str!("runtime/sqlite.h");
pub static SQLITE_NAMES_H: &str = include_str!("runtime/sqlite_names.h");

/// `std/tls`. Needs `KRAKEN_NET_H` and what that needs, and the program has to be linked with
/// what `awslc::build` makes.
#[allow(dead_code)] // The compiler does not have the module yet.
pub static KRAKEN_TLS_H: &str = include_str!("runtime/tls.h");
pub static TLS_NAMES_H: &str = include_str!("runtime/tls_names.h");

/// `std/compress`. Needs `KRAKEN_TEXT_H` and `KRAKEN_SYS_H`, and the program has to be linked with
/// `libdeflate::SOURCE`.
pub static KRAKEN_COMPRESS_H: &str = include_str!("runtime/compress.h");
pub static COMPRESS_NAMES_H: &str = include_str!("runtime/compress_names.h");

pub mod sqlite;

pub mod awslc;

pub mod libdeflate;

#[cfg(test)]
mod letters_tests;
#[cfg(test)]
mod std_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::limit::InTime;
    use std::fs;
    use std::hash::{DefaultHasher, Hasher};
    use std::os::unix::process::ExitStatusExt;
    use std::path::PathBuf;
    use std::process::Command;

    pub(super) const SANITIZE: &[&str] = &[
        "-O1",
        "-g",
        "-fsanitize=address,undefined",
        "-fno-sanitize-recover=undefined",
        "-fno-omit-frame-pointer",
    ];

    /// A temporary folder that is removed when the test ends.
    pub(super) struct TempDir(pub(super) PathBuf);

    impl TempDir {
        pub(super) fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("kraken_rt_{name}_{}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("kraken_rt.h"), KRAKEN_RUNTIME_H).unwrap();
            for (name, code) in [
                ("wide.h", KRAKEN_WIDE_H),
                ("text.h", KRAKEN_TEXT_H),
                ("map.h", KRAKEN_MAP_H),
                ("json_equal.h", KRAKEN_JSON_EQUAL_H),
                ("random.h", KRAKEN_RANDOM_H),
                ("bytes.h", KRAKEN_BYTES_H),
                ("crypto.h", KRAKEN_CRYPTO_H),
                ("sys.h", KRAKEN_SYS_H),
                ("fs.h", KRAKEN_FS_H),
                ("os.h", KRAKEN_OS_H),
                ("writer.h", KRAKEN_WRITER_H),
                ("clock.h", KRAKEN_CLOCK_H),
                ("exec.h", KRAKEN_EXEC_H),
                ("sync.h", KRAKEN_SYNC_H),
                ("net.h", KRAKEN_NET_H),
                ("sqlite.h", KRAKEN_SQLITE_H),
                ("tls.h", KRAKEN_TLS_H),
                ("compress.h", KRAKEN_COMPRESS_H),
                ("calls.c", KRAKEN_CALLS_C),
                ("most_memory.h", include_str!("../scripts/runtime/most_memory.h")),
                ("looked.h", include_str!("../scripts/runtime/looked.h")),
            ] {
                fs::write(dir.join(name), code).unwrap();
            }
            TempDir(dir)
        }

        /// Compiles a C test against the runtime and returns the program's path.
        pub(super) fn build(&self, name: &str, source: &str, flags: &[&str]) -> PathBuf {
            let c_path = self.0.join(format!("{name}.c"));
            let bin = self.0.join(name);
            fs::write(&c_path, source).unwrap();
            let out = Command::new("clang")
                .args(["-std=c11", "-fwrapv", "-Wall", "-Wextra", "-Werror"])
                .arg("-o")
                .arg(&bin)
                .arg(&c_path)
                .args(flags) // on Linux, a library has to come after what needs it
                .arg("-lm")
                .output_in_time()
                .expect("clang failed to start");
            assert!(
                out.status.success(),
                "{name} did not compile:\n{}",
                String::from_utf8_lossy(&out.stderr)
            );
            bin
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Whether these tests run in an emulator, such as amd64 Docker on an Apple silicon Mac. ThreadSanitizer can't start
    /// there, and signals get lost. Only there may a test leave something out: nobody sees what a test prints if it passes.
    /// `scripts/linux-test.sh` sets the variable.
    fn is_emulated() -> bool {
        std::env::var_os("KRAKEN_EMULATED").is_some_and(|value| !value.is_empty())
    }

    /// The flags for ThreadSanitizer, or `None` in an emulator. Anywhere else, the test fails if it can't start.
    pub(super) fn thread_sanitizer(dir: &TempDir) -> Option<&'static [&'static str]> {
        if is_emulated() {
            return None;
        }
        let threads: &[&str] = &["-O1", "-g", "-fsanitize=thread"];
        let empty = dir.build("empty", "int main(void) { return 0; }\n", threads);
        let out = Command::new(&empty).output_in_time().unwrap();
        let errors = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "ThreadSanitizer can't start, so this test would find nothing: {errors}");
        Some(threads)
    }

    pub(super) fn run(bin: &PathBuf, args: &[&str]) -> String {
        let out = Command::new(bin).args(args).output_in_time().unwrap();
        assert!(
            out.status.success(),
            "{} {args:?} failed:\n{}",
            bin.display(),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }

    pub(super) fn kraken_to_c(src: &str) -> String {
        let tokens = crate::lexer::lex(src).unwrap();
        let program = crate::parser::parse(&tokens).unwrap();
        let registry = crate::checker::check(&program).unwrap_or_else(|e| panic!("{e:?}\n{src}"));
        let module = crate::ir::lower(&program, &registry);
        crate::codegen_c::emit_c(&module, &registry)
    }

    const SIGABRT: Option<i32> = Some(6);
    const SIGSEGV: Option<i32> = Some(11);
    const STACK_MESSAGE: &str = "kraken panic: stack overflow\n";

    /// The largest stack in KB, up to `wanted`, that this system lets a program ask for.
    fn largest_stack(wanted: u32) -> u32 {
        let out = Command::new("/bin/sh").args(["-c", "ulimit -H -s"]).output_in_time().unwrap();
        // It is a number or `unlimited`.
        let most = String::from_utf8_lossy(&out.stdout).trim().parse().unwrap_or(wanted);
        if most < wanted {
            eprintln!("used a stack of {most} KB and not {wanted}, because this system allows no more");
        }
        most.min(wanted)
    }

    /// Runs a program that crashes, with a stack of this many KB. Returns the
    /// signal that ended it and its error output.
    fn run_crash(bin: &PathBuf, args: &[&str], stack_kb: u32) -> (Option<i32>, String) {
        let out = Command::new("/bin/sh")
            .args(["-c", &format!("ulimit -s {stack_kb} && exec \"$0\" \"$@\"")])
            .arg(bin)
            .args(args)
            .output_in_time()
            .unwrap();
        (out.status.signal(), String::from_utf8_lossy(&out.stderr).into_owned())
    }

    #[test]
    fn stack_overflow_prints_a_message_on_every_thread() {
        let source = include_str!("../scripts/runtime/stack_test.c");
        let dir = TempDir::new("stack");

        // An emulator can lose a signal that a program sends itself in a handler.
        let lost = dir.build(
            "lost",
            "#define _GNU_SOURCE\n#include <signal.h>\n#include <string.h>\n#include <unistd.h>\n\
             static void again(int sig, siginfo_t* i, void* c) {\n\
                 (void)i; (void)c; signal(sig, SIG_DFL); raise(sig);\n\
             }\n\
             int main(void) {\n\
                 struct sigaction act;\n\
                 memset(&act, 0, sizeof(act));\n\
                 act.sa_sigaction = again;\n\
                 act.sa_flags = SA_SIGINFO;\n\
                 sigaction(SIGSEGV, &act, NULL);\n\
                 kill(getpid(), SIGSEGV);\n\
                 return 0;\n\
             }\n",
            &[],
        );
        let loses_signals = run_crash(&lost, &[], 8192).0.is_none();
        assert!(!loses_signals || is_emulated(), "this system loses signals");

        let large = largest_stack(32768);
        std::thread::scope(|s| {
            for (name, flags) in [("stack_fast", &["-O3"][..]), ("stack_debug", &["-O0", "-g"])] {
                let dir = &dir;
                s.spawn(move || {
                    let bin = &dir.build(name, source, flags);
                    let overflow = (SIGABRT, STACK_MESSAGE.to_string());
                    for test in ["recurse", "big", "thread-recurse", "thread-big", "many"] {
                        assert_eq!(run_crash(bin, &[test], 8192), overflow, "{name} {test}");
                    }
                    // Long arguments take up part of the stack.
                    let long = "x".repeat(100_000);
                    for stack_kb in [1024, 3000, large] {
                        let got = run_crash(bin, &["recurse", &long], stack_kb);
                        assert_eq!(got, overflow, "{name} with a stack of {stack_kb} KB");
                        let got = run_crash(bin, &["bounds", &long], stack_kb);
                        assert_eq!(got, (None, String::new()), "{name} with a stack of {stack_kb} KB");
                    }
                    for test in ["wild", "thread-wild", "near", "sent"] {
                        if test != "sent" || !loses_signals {
                            let got = run_crash(bin, &[test], 8192);
                            assert_eq!(got, (SIGSEGV, String::new()), "{name} {test}");
                        }
                    }
                    run(bin, &["threads"]);
                });
            }
            // The sanitizers must still give their own reports.
            let dir = &dir;
            s.spawn(move || {
                let bin = &dir.build("stack_checked", source, SANITIZE);
                // An x86-64 emulator loses the whole report about once in 40 runs,
                // also for a C program without this runtime.
                let report = (0..3)
                    .map(|_| run_crash(bin, &["recurse"], 8192).1)
                    .find(|report| !report.is_empty())
                    .unwrap_or_default();
                assert!(report.contains("AddressSanitizer: stack-overflow"), "{report}");
                assert!(!report.contains(STACK_MESSAGE), "{report}");
                run(bin, &["threads"]);
            });
        });
    }

    /// Built the way `kraken` builds a program, because this depends on a flag in
    /// `compile_c`.
    #[test]
    fn a_large_array_cannot_reach_another_threads_data() {
        let source = include_str!("../scripts/runtime/stack_test.c")
            .replace("#include \"kraken_rt.h\"", KRAKEN_RUNTIME_H);
        let dir = TempDir::new("clash");
        for release in [true, false] {
            let bin = dir.0.join(format!("clash_{release}"));
            crate::codegen_c::compile_c(&source, &bin, release, true, &crate::c_code::CParts::default(), &crate::cpu::Cpu::default(), None).unwrap();
            let got = run_crash(&bin, &["clash"], 8192);
            assert_eq!(got, (SIGABRT, STACK_MESSAGE.to_string()), "release: {release}");
        }
    }

    #[test]
    fn kraken_programs_that_run_out_of_stack_print_a_message() {
        let recursion = r#"
fn down(n: int, seen: &mut [int; 100]) -> int {
    if n < 0 { return 0 }
    let mut mine = [n; 100]
    let i = n % 100
    mine[i] = seen[i] + 1
    let deeper = down(n + 1, &mut mine)
    return deeper + mine[i]
}
fn main() {
    let mut first = [0; 100]
    print(down(1, &mut first))
}
"#;
        // Six arrays of 2 MB each, which is the largest size that is allowed.
        let mut large_arrays = String::from("fn large(k: int) -> int {\n    let mut sum = 0\n");
        for i in 0..6 {
            large_arrays += &format!("    let mut a{i} = [k + {i}; 262144]\n    a{i}[k] = a{i}[k + 1] + 1\n");
        }
        for i in 0..6 {
            large_arrays += &format!("    for x in &a{i} {{ sum += x }}\n");
        }
        large_arrays += "    return sum\n}\nfn main() { print(large(3)) }\n";

        let dir = TempDir::new("stack_kr");
        std::thread::scope(|s| {
            for (name, src) in [("recursion", recursion), ("large_arrays", &large_arrays)] {
                let c_src = kraken_to_c(src);
                for (kind, flags) in [("fast", &["-O3"][..]), ("debug", &["-O0", "-g"])] {
                    let (dir, c_src) = (&dir, c_src.clone());
                    s.spawn(move || {
                        let bin = dir.build(&format!("{name}_{kind}"), &c_src, flags);
                        let got = run_crash(&bin, &[], 8192);
                        assert_eq!(got, (SIGABRT, STACK_MESSAGE.to_string()), "{name} {kind}");
                    });
                }
            }
        });
    }

    #[test]
    fn read_file_only_returns_text_from_the_path_it_was_given() {
        let source = kraken_to_c(
            "fn show(path: &str) {\n\
             \x20   let text = read_file(path) else err {\n\
             \x20       print(\"error:\", err)\n\
             \x20       return\n\
             \x20   }\n\
             \x20   print(text.len(), text)\n\
             }\n\
             fn main() {\n\
             \x20   show(\"good.txt\")\n\
             \x20   show(\"empty.txt\")\n\
             \x20   show(\"good.txt\\0.png\")\n\
             \x20   show(\"\\0\")\n\
             \x20   show(\"\")\n\
             \x20   show(\"missing.txt\")\n\
             \x20   show(\"picture.png\")\n\
             \x20   show(\"cut_off.txt\")\n\
             \x20   let text = read_file(\"folder\") else {\n\
             \x20       print(\"a folder is not a file\")\n\
             \x20       return\n\
             \x20   }\n\
             \x20   print(\"wrong:\", text.len())\n\
             }\n",
        );
        let dir = TempDir::new("read_file");
        fs::write(dir.0.join("good.txt"), "caf\u{e9} \u{1f980}").unwrap();
        fs::write(dir.0.join("empty.txt"), "").unwrap();
        fs::create_dir(dir.0.join("folder")).unwrap();
        fs::write(dir.0.join("picture.png"), b"\x89PNG\r\n\x1a\n").unwrap();
        fs::write(dir.0.join("cut_off.txt"), &"caf\u{e9}".as_bytes()[..4]).unwrap();
        for (name, flags) in [("read_fast", &["-O3"][..]), ("read_checked", SANITIZE)] {
            let bin = dir.build(name, &source, flags);
            let out = Command::new(&bin).current_dir(&dir.0).output_in_time().unwrap();
            assert_eq!(String::from_utf8_lossy(&out.stderr), "", "{name}");
            assert_eq!(
                String::from_utf8(out.stdout).unwrap(),
                "10 caf\u{e9} \u{1f980}\n\
                 0 \n\
                 error: path contains a zero byte\n\
                 error: path contains a zero byte\n\
                 error: could not open file\n\
                 error: could not open file\n\
                 error: file is not valid UTF-8 text\n\
                 error: file is not valid UTF-8 text\n\
                 a folder is not a file\n",
                "{name}"
            );
        }
    }

    /// A pipe and the files in `/proc` and `/sys` say that their size is 0, and `/dev/zero` never ends.
    #[test]
    fn read_file_reads_until_the_end_whatever_the_size_says() {
        let source = kraken_to_c(
            "fn show(path: &str) {\n\
             \x20   let text = read_file(path) else err {\n\
             \x20       print(path, \"error:\", err)\n\
             \x20       return\n\
             \x20   }\n\
             \x20   print(path, text.len() > 20 ? \"long\" : text.trim())\n\
             }\n\
             fn main() {\n\
             \x20   let piped = read_file(\"pipe\") else err { str(err) }\n\
             \x20   print(piped.len(), piped.ends_with(\"the end\"))\n\
             \x20   show(\"/dev/null\")\n\
             \x20   show(\"/dev/zero\")\n\
             \x20   show(\"/proc/self/status\")\n\
             \x20   show(\"/sys/kernel/mm/transparent_hugepage/enabled\")\n\
             }\n",
        );
        let dir = TempDir::new("read_to_end");
        let pipe = dir.0.join("pipe");
        assert!(Command::new("mkfifo").arg(&pipe).status().unwrap().success());
        let text = "a line\n".repeat(30_000) + "the end";
        let linux = if cfg!(target_os = "linux") {
            let pages = fs::read_to_string("/sys/kernel/mm/transparent_hugepage/enabled");
            let pages = pages.map_or("error: could not open file".to_string(), |text| {
                if text.len() > 20 { "long".to_string() } else { text.trim().to_string() }
            });
            format!("/proc/self/status long\n/sys/kernel/mm/transparent_hugepage/enabled {pages}\n")
        } else {
            "/proc/self/status error: could not open file\n\
             /sys/kernel/mm/transparent_hugepage/enabled error: could not open file\n"
                .to_string()
        };
        for (name, flags) in [("end_fast", &["-O3"][..]), ("end_checked", SANITIZE)] {
            let bin = dir.build(name, &source, flags);
            let out = std::thread::scope(|scope| {
                scope.spawn(|| fs::write(&pipe, &text).unwrap());
                Command::new(&bin).current_dir(&dir.0).output_in_time().unwrap()
            });
            assert_eq!(String::from_utf8_lossy(&out.stderr), "", "{name}");
            assert_eq!(
                String::from_utf8(out.stdout).unwrap(),
                format!("{} true\n/dev/null \n/dev/zero error: file is larger than allowed\n{linux}", text.len()),
                "{name}"
            );
        }
    }

    /// Also with names and texts that aren't in a block of the allocator, and end right before a page that can't be read. The
    /// small limits are there so that 41 names need the large table, and a few levels the slow way.
    #[test]
    fn two_json_values_are_compared_wherever_their_texts_are() {
        let source = include_str!("../scripts/runtime/json_equal_test.c");
        let dir = TempDir::new("json_equal");
        let small = ["-DKR_JSON_SOME=((size_t)40)", "-DKR_JSON_DEPTH=2u"];
        let builds = [
            ("json_equal_fast", vec!["-O3"]),
            ("json_equal_small", [&["-O3"][..], &small].concat()),
            ("json_equal_checked", SANITIZE.to_vec()),
            ("json_equal_small_checked", [SANITIZE, &small].concat()),
        ];
        std::thread::scope(|s| {
            for (name, flags) in &builds {
                let dir = &dir;
                s.spawn(move || {
                    let bin = dir.build(name, source, flags);
                    for seed in ["1", "2"] {
                        let out = run(&bin, &[seed, "3000"]);
                        assert!(out.ends_with(" pairs, all right\n"), "{name} {seed}: {out}");
                    }
                });
            }
        });
    }

    #[test]
    fn map_hash_uses_new_random_keys_each_run() {
        let source = include_str!("../scripts/runtime/hash_test.c");
        let dir = TempDir::new("hash");
        let (fast, checked) = std::thread::scope(|s| {
            let fast = s.spawn(|| dir.build("hash_fast", source, &["-O3"]));
            let checked = s.spawn(|| dir.build("hash_checked", source, SANITIZE));
            (fast.join().unwrap(), checked.join().unwrap())
        });

        // SipHash-1-3 with the key 00 01 .. 0f, of the messages 00 01 .. of these
        // lengths. Computed with separate code that also gives the SipHash-2-4
        // example in the SipHash paper.
        let known: &[(usize, u64)] = &[
            (0, 0xabac0158050fc4dc),
            (1, 0xc9f49bf37d57ca93),
            (7, 0xd3927d989bb11140),
            (8, 0x369095118d299a8e),
            (15, 0xd320d86d2a519956),
            (63, 0x9d199062b7bbb3a8),
        ];
        let known: String = known.iter().map(|(len, h)| format!("{len} {h:016x}\n")).collect();

        // The keys that `hash_test vectors` sets.
        const MUL: u128 = 0x9e3779b97f4a7c15_f39cc0605cedc835;
        let int_hash = |x: u64| {
            let h = ((MUL.wrapping_mul(x.into()) >> 64) as u64).wrapping_add(0x8000000000000001);
            format!("{:016x}\n", (h ^ (h >> 32)).wrapping_mul(0xd1342543de82ef95))
        };
        // `DefaultHasher::new()` is SipHash-1-3 with an all-zero key.
        let sip = |bytes: &[u8]| {
            let mut h = DefaultHasher::new();
            h.write(bytes);
            format!("{:016x}\n", h.finish())
        };
        let data: Vec<u8> = (0..64u32).map(|i| (i * 37 + 200) as u8).collect();
        let mut expected: String = (0..=64).map(|len| sip(&data[..len])).collect();
        for slots in [0, 4096] {
            for x in [0, 0x0123456789abcdef, u64::MAX] {
                expected += &int_hash(x ^ slots);
            }
        }
        expected += &sip(&0x0123456789abcdef_fedcba9876543210_u128.to_le_bytes());

        for bin in [&fast, &checked] {
            assert_eq!(run(bin, &["known"]), known);
            assert_eq!(run(bin, &["vectors"]), expected);
            assert_ne!(run(bin, &["key"]), run(bin, &["key"]), "two runs used the same keys");
            run(bin, &["attack"]);
        }
    }

    #[test]
    fn a_line_is_one_write_and_nothing_of_it_is_lost() {
        let dir = TempDir::new("print");
        for (name, flags) in [("print_fast", &["-O3"][..]), ("print_checked", SANITIZE)] {
            let bin = dir.build(name, include_str!("../scripts/runtime/print_test.c"), flags);
            std::thread::scope(|s| {
                for mode in ["one", "waits", "signals", "ends"] {
                    let bin = &bin;
                    s.spawn(move || run(bin, &[mode]));
                }
            });
            let out = Command::new(&bin).arg("full").arg(dir.0.join("full.txt")).output_in_time().unwrap();
            let error = String::from_utf8_lossy(&out.stderr);
            assert!(!out.status.success(), "{name}");
            assert_eq!(error, "kraken panic: can't write the output: File too large\n", "{name}");
        }
    }

    #[test]
    fn allocator_reuses_memory_across_threads() {
        let source = include_str!("../scripts/runtime/alloc_test.c");
        let dir = TempDir::new("alloc");
        let mut builds: Vec<(&str, &[&str])> =
            vec![("alloc_fast", &["-O3"]), ("alloc_checked", SANITIZE)];

        match thread_sanitizer(&dir) {
            Some(threads) => builds.push(("alloc_threads", threads)),
            None => eprintln!("left out ThreadSanitizer, because this is an emulator"),
        }

        std::thread::scope(|s| {
            for (name, flags) in builds {
                let dir = &dir;
                s.spawn(move || {
                    let bin = &dir.build(name, source, flags);
                    std::thread::scope(|s| {
                        let tests = [
                            "order", "own", "crowd", "mixed", "sizes", "keep-here", "keep-there", "handoff", "swap", "exits",
                            "large", "large-last", "large-sizes", "large-direct", "large-once", "large-turn", "large-behind", "large-again", "large-zeros",
                        ];
                        for test in tests {
                            s.spawn(move || run(bin, &[test]));
                        }
                    });
                });
            }
        });
    }

    #[test]
    fn maps_find_equal_keys_whatever_their_type() {
        // Strings of 0 to 40 bytes cover every way the hash reads its last bytes.
        // Each one is stored as a `str` and looked up as a `&str` at a new address.
        let mut body = String::from(
            r#"
    let text = str("0123456789012345678901234567890123456789")
    let mut names: [str: usize] = [:]
    let mut n: usize = 0
    while n <= 40 {
        names[str(text.slice(0, n) else "?")] = n
        n += 1
    }
    let other = str("x0123456789012345678901234567890123456789")
    let mut found: usize = 0
    n = 0
    while n <= 40 {
        let key = other.slice(1, n + 1) else "?"
        if names.contains(key) && names[key] == n { found += 1 }
        n += 1
    }
    print(found, names.len())
"#,
        );
        for ty in ["i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64", "u128", "usize"] {
            let low = if ty.starts_with('i') { "-50" } else { "0" };
            body += &r#"
    let mut m_TY: [TY: int] = [:]
    let mut k_TY: TY = LOW
    while k_TY < 100 {
        m_TY[k_TY] = 1
        k_TY += 1
    }
    let mut f_TY = 0
    k_TY = LOW
    while k_TY < 120 {
        if m_TY.contains(k_TY) { f_TY += 1 }
        k_TY += 1
    }
    print(f_TY)
"#
            .replace("TY", ty)
            .replace("LOW", low);
        }
        let src = format!("fn main() {{{body}}}\n");

        let c_src = kraken_to_c(&src);
        let expected = format!("41 41\n{}{}", "150\n".repeat(6), "100\n".repeat(6));
        let dir = TempDir::new("map_keys");
        std::thread::scope(|s| {
            for (name, flags) in [("fast", &["-O3"][..]), ("checked", SANITIZE)] {
                let (dir, c_src, expected) = (&dir, &c_src, &expected);
                s.spawn(move || assert_eq!(&run(&dir.build(name, c_src, flags), &[]), expected));
            }
        });
    }
}
