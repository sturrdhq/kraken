/* ============================================================================
 * Crashes of one task
 *
 * Part of KRAKEN_SYNC_H. A crash is a mistake that the program finds itself, such as an index
 * that is too large. In a program that can start tasks (KR_CLEANS_UP), it ends only its task.
 *
 * `kr_crash` walks up the stack of the task. In each function, the cleaning code runs that
 * clang has made for its variables with `__attribute__((cleanup))`. For that, all code of the
 * program needs `-fexceptions`. At `kr_crash_catch`, the walk ends, and the code there goes on.
 *
 * The whole program ends if
 * - there is no `kr_crash_catch` above, so in the main function
 * - the crash is between `kr_crash_off` and `kr_crash_on`. That is while the task holds a lock,
 *   because the value inside can be half changed, and in a `close` that runs by itself
 * - a task crashes again while it is cleaning up.
 * ============================================================================ */
#ifndef KR_STD_CRASH
#define KR_STD_CRASH

/* For ThreadSanitizer, a task and its worker are two threads. So it should not look at what the few
 * functions use that work for both. */
#define KR_NO_THREAD_CHECK KR_UNUSED __attribute__((no_sanitize("thread")))

#if defined(KR_CLEANS_UP)

#include <setjmp.h>
#include <stdatomic.h>
#include <unwind.h>

/* A call of `kr_crash_catch`. It is higher on the stack than all that a crash cleans, so it
 * is still there afterwards. */
typedef struct KrCatch {
    struct _Unwind_Exception walk;
    uintptr_t sp;     /* where the stack was when it called the function */
    bool is_expected; /* see `kr_crash_is_expected` */
    jmp_buf back;
} KrCatch;

/* What a task or a thread has to know about crashes. */
typedef struct KrCrashes {
    KrCatch* catch; /* the last one, or NULL */
    unsigned off;   /* a crash ends the program, unless this is 0 */
    uint16_t after;   /* if it crashes now: after so many others that it comes from, see `kr_join_panic` */
    uint16_t awaited; /* the same for the last task that this has waited for, and that has crashed */
    struct KrShown* shown; /* the line that it makes, see `kr_show_start` */
} KrCrashes;

static KrCrashes* kr_crashes_here(void); /* in tasks.h */

static atomic_bool kr_crashed; /* any task, at any time, without the expected ones */

/* The system calls this for each function on the stack, before it runs the cleaning code. */
KR_UNUSED static _Unwind_Reason_Code kr_crash_step(int version, _Unwind_Action actions,
                                                   _Unwind_Exception_Class kind, struct _Unwind_Exception* walk,
                                                   struct _Unwind_Context* at, void* catch) {
    (void)version, (void)actions, (void)kind, (void)walk;
    KrCatch* c = (KrCatch*)catch;
    if (_Unwind_GetCFA(at) >= c->sp) _longjmp(c->back, 1);
    return _URC_NO_REASON;
}

#if defined(KR_CALLED_BY_C)
static void kr_c_says_why(const KrCrashes* here); /* in callbacks.h */
#else
#define kr_c_says_why(here) ((void)0)
#endif

/* Closes what the task owns and ends the task, or ends the program if that is not possible. */
KR_CRASH_LINK KR_NOINLINE KR_COLD _Noreturn void kr_crash(void) {
    KrCrashes* here = kr_crashes_here();
    if (here->catch == NULL || here->off > 0) {
        kr_c_says_why(here);
        kr_writers_crash(false);
        abort();
    }
    if (!here->catch->is_expected) atomic_store(&kr_crashed, true);
    here->off = 1; /* until `kr_crash_catch` goes on */
    memset(&here->catch->walk, 0, sizeof(here->catch->walk));
    _Unwind_ForcedUnwind(&here->catch->walk, kr_crash_step, here->catch);
    kr_fatal("could not clean up after the crash"); /* a function was built without `-fexceptions` */
}

/* Runs the function, and returns whether it has crashed. If so, everything that it owned is
 * closed. Only the calls of `kr_crash_off` in the function itself count for it. So it has to
 * release every lock that it takes. */
KR_NOINLINE KR_NO_THREAD_CHECK static bool kr_crash_catch(void (*run)(void* arg), void* arg) {
    KrCrashes* here = kr_crashes_here();
    const KrCrashes before = *here;
    KrCatch c;
    c.is_expected = false;
#if defined(__aarch64__)
    __asm__("mov %0, sp" : "=r"(c.sp));
#else
    __asm__("movq %%rsp, %0" : "=r"(c.sp));
#endif
    bool crashed = _setjmp(c.back) != 0;
    if (!crashed) {
        *here = (KrCrashes){&c, 0, 0, 0, NULL};
        /* If clang knew the function, it could make it a part of this one. Then the walk would end
         * before the cleaning code of the function. */
        __asm__("" : "+r"(run));
        run(arg);
    }
    *kr_crashes_here() = before; /* a task can be on another thread now, but its data is the same */
    return crashed;
}

/* In a test, a crash that `sync.catch_panic` catches is not a mistake. So the function that it runs
 * calls this first, and the exit code stays 0. */
KR_NO_THREAD_CHECK static void kr_crash_is_expected(void) { kr_crashes_here()->catch->is_expected = true; }

/* A crash between these two ends the whole program. They can be nested. */
KR_CRASH_LINK KR_NO_THREAD_CHECK void kr_crash_off(void) { kr_crashes_here()->off++; }
KR_CRASH_LINK KR_NO_THREAD_CHECK void kr_crash_on(void) { kr_crashes_here()->off--; }

KR_CRASH_LINK KR_UNUSED KR_NO_THREAD_CHECK struct KrShown** kr_shown_here(void) { return &kr_crashes_here()->shown; }

/* The exit code of the program: not 0 if there was a crash, apart from the expected ones. */
KR_CRASH_LINK KR_UNUSED int kr_exit_code(int code) { return code == 0 && atomic_load(&kr_crashed) ? 1 : code; }

#else
#define kr_crash_off() ((void)0)
#define kr_crash_on() ((void)0)
#endif

#endif
