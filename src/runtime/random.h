/* The random numbers of `std/random` that come without a generator of the program's own. Only a program that uses them
 * has this.
 *
 * Each thread has a state of 8 bytes, so nobody waits for anybody. It starts with random bytes of the system, when the
 * thread needs its first number. The library makes the number out of the state, see `stdlib/random/random.kr`.
 *
 * A program in several parts sets KR_RANDOM_PARTS, and has this file in the header of all parts and a second time in the
 * part that keeps the state, after KR_RANDOM_HERE. */

#if !defined(KRAKEN_RANDOM_H)
#define KRAKEN_RANDOM_H
#if defined(KR_RANDOM_PARTS)
#define KR_RANDOM_LINK
extern _Thread_local uint64_t kr_random_state;
#else
#define KR_RANDOM_LINK KR_UNUSED static
static _Thread_local uint64_t kr_random_state;
#endif

KR_RANDOM_LINK KR_NOINLINE KR_COLD KR_CALM uint64_t kr_random_start(void);

/* With tasks, this has to stay a function of its own: a task can go on on another thread after a wait, and the compiler
 * looks up only once in a function where the state is. */
#if defined(KR_RANDOM_TASKS)
#define KR_RANDOM_INLINE KR_NOINLINE
#else
#define KR_RANDOM_INLINE inline
#endif

/* The next state of this thread. The number to add is the one in `Random.next`. */
KR_UNUSED KR_CALM static KR_RANDOM_INLINE uint64_t kr_random_step(void) {
    uint64_t state = kr_random_state;
    if (KR_UNLIKELY(state == 0)) state = kr_random_start();
    return kr_random_state = state + 0x2d358dccaa6c78a5ULL;
}
#endif

#if !defined(KR_RANDOM_PARTS) || defined(KR_RANDOM_HERE)
#if defined(KR_RANDOM_PARTS)
_Thread_local uint64_t kr_random_state;
#endif

/* 0 stands for a thread that hasn't started. The state comes to it once in 2^64 numbers, and then this starts again. */
KR_RANDOM_LINK KR_NOINLINE KR_COLD KR_CALM uint64_t kr_random_start(void) {
    uint64_t state = 0;
    while (state == 0) kr_random_bytes((uint8_t*)&state, sizeof(state));
    return state;
}
#endif
