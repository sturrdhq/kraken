#ifndef KRAKEN_CLOSURES_H
#define KRAKEN_CLOSURES_H
/* Function values that can be a closure with variables of its own. Only for a program that has such a closure, and only
 * for the types it goes into: all other function values are plain addresses.
 *
 * A function is its address, as always. A closure is the address of its block, with the top bit set. No address in a
 * program has that bit: x86-64 and arm64 give the upper half of all addresses to the kernel. All copies of a closure
 * share its block, which counts them. After the counter, a block looks like the closures that are only used during a call:
 * first the code, then the variables. */

#define KR_CLOSURE_BIT ((uintptr_t)1 << 63)

/* Set before this if the program can have several tasks. */
#if defined(KR_CLOSURE_TASKS)
#include <stdatomic.h>
#endif

typedef struct KrClosureBlock {
#if defined(KR_CLOSURE_TASKS)
    _Atomic size_t count;
#else
    size_t count;
#endif
    void (*close)(struct KrClosureBlock*); /* closes the variables and frees the block */
} KrClosureBlock;

/* True for a closure with variables. `none` is NULL, so that isn't one. */
KR_UNUSED static inline bool kr_is_closure(uintptr_t f) { return (intptr_t)f < 0; }

/* The closure that its code gets, which is right behind the counter. */
KR_UNUSED static inline void const* kr_closure_of(uintptr_t f) { return (KrClosureBlock*)(f & ~KR_CLOSURE_BIT) + 1; }

/* Starts a block of `size` bytes, which has one owner. */
KR_UNUSED static inline KrClosureBlock* kr_closure_new(size_t size, void (*close)(KrClosureBlock*)) {
    KrClosureBlock* kept = (KrClosureBlock*)kr_xmalloc(size);
    if (KR_UNLIKELY(kr_is_closure((uintptr_t)kept))) kr_fatal("Kraken can't keep a closure in the memory of this computer");
#if defined(KR_CLOSURE_TASKS)
    atomic_init(&kept->count, 1);
#else
    kept->count = 1;
#endif
    kept->close = close;
    return kept;
}

/* One more owner. */
KR_UNUSED static inline uintptr_t kr_closure_copy(uintptr_t f) {
    if (kr_is_closure(f)) {
        KrClosureBlock* kept = (KrClosureBlock*)(f & ~KR_CLOSURE_BIT);
#if defined(KR_CLOSURE_TASKS)
        size_t before = atomic_fetch_add_explicit(&kept->count, 1, memory_order_relaxed);
        if (before > SIZE_MAX / 2u) kr_fatal("too many owners of one closure");
#else
        kept->count++;
#endif
    }
    return f;
}

/* One owner less. The last one closes it. */
KR_UNUSED static inline void kr_closure_drop(uintptr_t f) {
    if (!kr_is_closure(f)) return;
    KrClosureBlock* kept = (KrClosureBlock*)(f & ~KR_CLOSURE_BIT);
#if defined(KR_CLOSURE_TASKS)
    /* The last owner has to see everything the others did before they let go. Only that one needs to look for it. */
    if (atomic_fetch_sub_explicit(&kept->count, 1, memory_order_release) != 1) return;
    (void)atomic_load_explicit(&kept->count, memory_order_acquire);
#else
    if (--kept->count != 0) return;
#endif
    kept->close(kept);
}

/* For C code that owns a function value until the end of a block, also if a crash ends it. */
KR_UNUSED static inline void kr_closure_end(uintptr_t* f) { kr_closure_drop(*f); }
#define KR_OWN_CLOSURE(f) __attribute__((cleanup(kr_closure_end))) KR_UNUSED uintptr_t owned_closure = (uintptr_t)(f)
#endif /* KRAKEN_CLOSURES_H */
