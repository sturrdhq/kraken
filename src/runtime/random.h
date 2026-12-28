/* The random numbers of `std/random` that come without a generator of the program's own. Only a program with this module
 * has it.
 *
 * Each thread has a state of its own, so nobody waits for anybody. It starts with random bytes of the system, when the
 * thread needs its first number. The library makes the number out of the state, see `stdlib/random/random.kr`.
 *
 * A program in several parts sets KR_RANDOM_PARTS, and has this file in the header of all parts and a second time in the
 * part that keeps the state, after KR_RANDOM_HERE. */

#if !defined(KRAKEN_RANDOM_H)
#define KRAKEN_RANDOM_H
#if defined(KR_RANDOM_PARTS)
#define KR_RANDOM_LINK
#else
#define KR_RANDOM_LINK KR_UNUSED static
#endif

/* No value of a program has this type, so clang knows that a list can't be at the same address. Then the state stays in a
 * register while a loop fills or shuffles a list. */
#if defined(__BITINT_MAXWIDTH__)
typedef unsigned _BitInt(64) KrRandomState;
#else
typedef uint64_t KrRandomState;
#endif

typedef struct {
    KrRandomState state;
    bool is_started;
} KrRandom;

#if defined(KR_RANDOM_PARTS)
extern _Thread_local KrRandom kr_random;
#else
static _Thread_local KrRandom kr_random;
#endif

KR_RANDOM_LINK KR_NOINLINE KR_COLD KR_CALM uint64_t kr_random_start(void);

/* ThreadSanitizer does not look at `kr_random_here` and `kr_random_step`, the only two functions that read or write a
 * state. All tasks of a thread use the same one. They can't do that at the same time, because a thread runs only one task
 * at once, and none of them stops between the read and the write. But for ThreadSanitizer each task is a thread, so it
 * would report nearly every program where several tasks take numbers.
 *
 * It could be told about the order instead. But then it would believe that everything else in these tasks is in order
 * too, and miss real mistakes. What it can't find any more is two threads with one state. `tasks_never_share_a_state`
 * tests that. */

/* The state of this thread. A loop asks only once whether it is started, because clang knows that it is afterwards. */
KR_UNUSED KR_CALM __attribute__((no_sanitize("thread"))) static inline KrRandomState* kr_random_here(void) {
    if (KR_UNLIKELY(!kr_random.is_started)) {
        kr_random.state = kr_random_start();
        kr_random.is_started = true;
    }
    return &kr_random.state;
}

#if defined(KR_RANDOM_TASKS)
/* A task can go on on another thread after a wait, and then it needs the state of that one. But clang looks up only once
 * in a function where the data of the thread is.
 *
 * So with tasks, only `kr_random_place` knows where the state is. It is `const`: with the same argument, one call is
 * enough. The argument is a variable that nobody ever writes. clang can't know that, because every file could write it.
 * After each call that it can't look into, such as a wait, it reads the variable again, and then it also has to ask for
 * the place again. A loop without a wait asks once. It is a `short`, because hardly any program writes those in a loop,
 * and other types can't be at the same address.
 *
 * This would break with `-flto`, because clang would see that nobody writes the variable, and with `pure` or `const` at a
 * function that waits. Two threads would then use one state, and the same numbers would come twice. */
extern short kr_random_moved;
KR_RANDOM_LINK KR_NOINLINE KR_CALM __attribute__((const)) KrRandomState* kr_random_place(short moved);
#endif

/* The next state of this thread. The number to add is the one in `Random.next`. */
KR_UNUSED KR_CALM __attribute__((no_sanitize("thread"))) static inline uint64_t kr_random_step(void) {
#if defined(KR_RANDOM_TASKS)
    KrRandomState* state = kr_random_place(kr_random_moved);
#else
    KrRandomState* state = kr_random_here();
#endif
    return (uint64_t)(*state += 0x2d358dccaa6c78a5ULL);
}
#endif

#if !defined(KR_RANDOM_PARTS) || defined(KR_RANDOM_HERE)
#if defined(KR_RANDOM_PARTS)
_Thread_local KrRandom kr_random;
#endif

KR_RANDOM_LINK KR_NOINLINE KR_COLD KR_CALM uint64_t kr_random_start(void) {
    uint64_t state;
    kr_random_bytes((uint8_t*)&state, sizeof(state));
    return state;
}

#if defined(KR_RANDOM_TASKS)
short kr_random_moved;

/* The `asm` uses the argument. Otherwise clang could see that it makes no difference, and leave it out in the calls. */
KR_RANDOM_LINK KR_NOINLINE KR_CALM __attribute__((const)) KrRandomState* kr_random_place(short moved) {
    KrRandomState* state = kr_random_here();
    __asm__ volatile("" : "+r"(state) : "r"((int)moved));
    return state;
}
#endif
#endif
