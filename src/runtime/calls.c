/* ============================================================================
 * The list of functions that led to a crash
 *
 * The compiler puts a table into the program, from the addresses where functions go on
 * after a call to names and places. `src/calls.rs` says what is in it. Without the table,
 * this shows nothing.
 *
 * A program crashes when something is wrong already, for example because no memory or no
 * stack is left. So this needs no other memory than the stack, and each read of the table
 * checks its limits. It writes without stdio, because a signal handler can't use that.
 *
 * This file is compiled once and then kept in the cache. KR_CLEANS_UP says that the program
 * has the library which finds the way back through the functions.
 * ============================================================================ */
#if defined(__APPLE__)
#define _DARWIN_C_SOURCE 1
#else
#define _GNU_SOURCE 1
#endif
#include <errno.h>
#include <signal.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>
#include <sys/types.h>
#include <sys/ucontext.h>
#include <unistd.h>

/* For all files of the program, but not for others. */
#define KR_LISTS __attribute__((visibility("hidden")))

#if defined(__APPLE__)
/* Without the table, both are the same place. */
extern const uint8_t kr_calls_start[] __asm("section$start$__TEXT$__kr_calls");
extern const uint8_t kr_calls_end[] __asm("section$end$__TEXT$__kr_calls");
#else
extern const uint8_t kr_calls_start[] __attribute__((weak, visibility("hidden")));
extern const uint8_t kr_calls_end[] __attribute__((weak, visibility("hidden")));
#if defined(KR_CLEANS_UP)
#include <unwind.h>
#elif defined(__GLIBC__)
#include <execinfo.h>
#endif
#endif

/* So many are shown from the start of the list, and from its end. The rest is only counted. */
#define KR_CALLS_SHOWN 16u

typedef struct KrCall {
    uint32_t name; /* a place in the table, or 0 */
    uint32_t line; /* 0 if it isn't known */
    uint32_t col;
    uint32_t times;
} KrCall;

typedef struct KrCallList {
    const uint8_t* table;
    uint32_t size;
    size_t shown;
    const void* at;              /* the place of the check that failed, or NULL if the message has none */
    KrCall now;                  /* the last one, until another one comes */
    KrCall last[KR_CALLS_SHOWN]; /* the last ones that aren't shown yet, in a circle */
    size_t waiting;
    size_t used;
    char text[1024];
} KrCallList;

static void kr_calls_write(KrCallList* l) {
    size_t done = 0;
    while (done < l->used) {
        ssize_t n = write(STDERR_FILENO, l->text + done, l->used - done);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) break;
        done += (size_t)n;
    }
    l->used = 0;
}

static void kr_calls_byte(KrCallList* l, char c) {
    if (l->used == sizeof(l->text)) kr_calls_write(l);
    l->text[l->used++] = c;
}

static void kr_calls_text(KrCallList* l, const char* text) {
    while (*text) kr_calls_byte(l, *text++);
}

static void kr_calls_number(KrCallList* l, uint64_t n) {
    char digits[20];
    size_t count = 0;
    do digits[count++] = (char)('0' + n % 10u); while ((n /= 10u) > 0);
    while (count > 0) kr_calls_byte(l, digits[--count]);
}

/* The next number of the table, or 0 at its end. */
static uint32_t kr_calls_next(const KrCallList* l, uint32_t* at) {
    uint32_t n = 0;
    for (unsigned shift = 0; shift < 32u && *at < l->size; shift += 7u) {
        uint8_t byte = l->table[(*at)++];
        n |= (uint32_t)(byte & 0x7fu) << shift;
        if (byte < 0x80u) return n;
    }
    return 0;
}

/* The same for a place: the number says how far it is before `from`. */
static uint32_t kr_calls_back(const KrCallList* l, uint32_t* at, uint32_t from) {
    uint32_t far = kr_calls_next(l, at);
    return far > 0 && far < from ? from - far : 0;
}

static uint32_t kr_calls_u32(const KrCallList* l, uint64_t at) {
    uint32_t n = 0;
    if (at + sizeof(n) <= l->size) memcpy(&n, l->table + at, sizeof(n));
    return n;
}

static void kr_calls_from_table(KrCallList* l, uint32_t at) {
    while (at < l->size && l->table[at]) kr_calls_byte(l, (char)l->table[at++]);
}

static void kr_calls_place(KrCallList* l, const KrCall* c) {
    uint32_t at = c->name;
    kr_calls_from_table(l, kr_calls_back(l, &at, at));
    kr_calls_byte(l, ':');
    kr_calls_number(l, c->line);
    kr_calls_byte(l, ':');
    kr_calls_number(l, c->col);
}

static void kr_calls_line(KrCallList* l, const KrCall* c) {
    if (c->name == 0) {
        kr_calls_text(l, "     ...\n");
        return;
    }
    bool is_first = l->shown++ == 0;
    if (is_first && c->line > 0 && l->at == NULL) {
        kr_calls_text(l, "  --> ");
        kr_calls_place(l, c);
        kr_calls_byte(l, '\n');
    }
    kr_calls_text(l, is_first ? "     in " : "     called by ");
    uint32_t at = c->name;
    (void)kr_calls_next(l, &at); /* its file */
    kr_calls_from_table(l, at);
    if (!is_first && c->line > 0) {
        kr_calls_text(l, " at ");
        kr_calls_place(l, c);
    }
    if (c->times > 1u) {
        kr_calls_text(l, " (");
        kr_calls_number(l, c->times);
        kr_calls_text(l, " times)");
    }
    kr_calls_byte(l, '\n');
}

/* Shows the one before, or keeps it if there are many. */
static void kr_calls_flush(KrCallList* l) {
    if (l->now.times == 0) return;
    if (l->shown < KR_CALLS_SHOWN) kr_calls_line(l, &l->now);
    else l->last[l->waiting++ % KR_CALLS_SHOWN] = l->now;
}

static void kr_calls_add(KrCallList* l, KrCall c) {
    KrCall* now = &l->now;
    if (now->times > 0 && c.name == now->name) {
        /* A function that calls the one for its own loop. */
        if (c.line == 0) return;
        bool is_first = l->shown == 0 && now->times == 1u;
        if (!is_first && c.line == now->line && c.col == now->col) {
            now->times++;
            return;
        }
    }
    kr_calls_flush(l);
    *now = c;
    now->times = 1;
}

/* The last of `count` addresses in the table that is not after `address`, or `count`. `first` is the place of the first. */
static uint32_t kr_calls_find(const KrCallList* l, uint32_t first, uint32_t count, int64_t address) {
    uint32_t low = 0, high = count;
    while (low < high) {
        uint32_t middle = low + (high - low) / 2u;
        if ((int32_t)kr_calls_u32(l, first + 8u * (uint64_t)middle) <= address) low = middle + 1u;
        else high = middle;
    }
    return low > 0 ? low - 1u : count;
}

#define KR_CALLS_HEAD 16u

/* The name of the function with the check that failed, or 0. */
static uint32_t kr_calls_name_of_check(const KrCallList* l) {
    uint32_t functions = kr_calls_u32(l, 8), checks = kr_calls_u32(l, 12);
    if (l->at == NULL || functions > l->size / 8u) return 0;
    uint32_t first = KR_CALLS_HEAD + functions * 8u;
    uint32_t i = kr_calls_find(l, first, checks, (int64_t)(uintptr_t)l->at - (int64_t)(uintptr_t)l->table);
    return i < checks ? kr_calls_u32(l, first + 8u * (uint64_t)i + 4u) : 0;
}

static void kr_calls_chain(KrCallList* l, uint32_t call) {
    while (call > 0) {
        uint32_t next = call;
        KrCall c = {.name = kr_calls_back(l, &next, call)};
        c.line = kr_calls_next(l, &next);
        c.col = kr_calls_next(l, &next);
        kr_calls_add(l, c);
        /* The one that comes next was written before. So this ends, also if the table is wrong. */
        call = kr_calls_back(l, &next, call);
    }
}

/* clang has put equal calls from several functions together, and `call` is what they have in common. The others are at
 * `at`, in the pieces from `pieces` on. The check that failed says which one it is. */
static void kr_calls_unclear(KrCallList* l, uint32_t call, uint32_t at, uint32_t pieces) {
    uint32_t name = l->now.times == 0 ? kr_calls_name_of_check(l) : 0, peek = call;
    if (name == 0 || kr_calls_back(l, &peek, call) == name) {
        kr_calls_chain(l, call);
        return;
    }
    for (uint32_t left = kr_calls_next(l, &at); left > 0 && at < l->size; left--) {
        uint32_t one = kr_calls_back(l, &at, pieces);
        peek = one;
        if (kr_calls_back(l, &peek, one) == name) {
            kr_calls_chain(l, one);
            return;
        }
    }
    kr_calls_add(l, (KrCall){.name = name});
    kr_calls_add(l, (KrCall){.name = 0});
    kr_calls_chain(l, call);
}

/* The table counts in instructions, or in bytes if those can start anywhere. */
#if defined(__aarch64__)
#define KR_CALLS_STEP 4u
#else
#define KR_CALLS_STEP 1u
#endif

/* What `kr_calls_at` says about code that isn't in the table, and about a function that has called something already. */
#define KR_UNKNOWN UINT32_MAX
#define KR_HAS_CALLED (UINT32_MAX - 1u)

/* Adds the functions for the machine code at `pc`: the one that it was written in, and those that clang put that one
 * into. After a call, `pc` is the place where the function goes on. Returns how far `pc` is from the start of the
 * function, or one of the two above. */
static uint32_t kr_calls_at(KrCallList* l, uintptr_t pc, bool is_after_call) {
    int64_t from = (int64_t)(pc - (is_after_call ? 1u : 0u)) - (int64_t)(uintptr_t)l->table;
    uint32_t count = kr_calls_u32(l, 8), i = kr_calls_find(l, KR_CALLS_HEAD, count, from);
    if (i >= count) return KR_UNKNOWN;
    uint64_t entry = KR_CALLS_HEAD + 8u * (uint64_t)i;
    uint64_t far = (uint64_t)(from - (int32_t)kr_calls_u32(l, entry));
    uint32_t pieces = kr_calls_u32(l, entry + 4u), at = pieces;
    uint64_t size = (uint64_t)kr_calls_next(l, &at) * KR_CALLS_STEP;
    uint32_t name = kr_calls_back(l, &at, pieces);
    uint32_t first = kr_calls_next(l, &at); /* 0, or 1 more than the end of the first call */
    if (far >= size) return KR_UNKNOWN;
    /* A piece ends after its last byte. */
    uint32_t offset = (uint32_t)(far / KR_CALLS_STEP), end = 0, call = 0, last = pieces;
    bool is_unclear = false, has_passed = false;
    for (uint32_t more; (more = kr_calls_next(l, &at)) > 0; has_passed = true) {
        uint32_t what = kr_calls_next(l, &at);
        is_unclear = what & 1u;
        /* How far this call is from the one before, and in which direction. */
        uint32_t move = what / 4u;
        call = what < 2u ? 0 : what & 2u ? last + move : last - move;
        if (call > 0) last = call;
        end += more;
        if (end > offset) break;
        for (uint32_t left = is_unclear ? kr_calls_next(l, &at) : 0; left > 0 && at < l->size; left--) {
            (void)kr_calls_next(l, &at);
        }
        call = 0;
        is_unclear = false;
    }
    /* If no call ends here, this is where the stack was full. */
    if (first > 0 && !(is_after_call && end == offset + 1u)) {
        if (name > 0) kr_calls_add(l, (KrCall){.name = name});
    } else if (is_unclear) {
        kr_calls_unclear(l, call, at, pieces);
    } else {
        kr_calls_chain(l, call);
    }
    bool has_called = first > 0 ? first > 1u && offset + 1u >= first : has_passed;
    return has_called ? KR_HAS_CALLED : (uint32_t)far;
}

static bool kr_calls_begin(KrCallList* l, const void* at) {
    /* As numbers, because clang takes two arrays for different places. */
    uintptr_t size = (uintptr_t)kr_calls_end - (uintptr_t)kr_calls_start;
    if (size < KR_CALLS_HEAD || size > INT32_MAX || memcmp(kr_calls_start, "krcalls1", 8) != 0) return false;
    l->table = kr_calls_start;
    l->size = (uint32_t)size;
    l->at = at;
    l->now.times = 0;
    l->shown = l->waiting = l->used = 0;
    return true;
}

static void kr_calls_finish(KrCallList* l) {
    kr_calls_flush(l);
    size_t kept = l->waiting < KR_CALLS_SHOWN ? l->waiting : KR_CALLS_SHOWN;
    if (l->waiting > kept) {
        kr_calls_text(l, "     ... ");
        kr_calls_number(l, l->waiting - kept);
        kr_calls_text(l, " more\n");
    }
    for (size_t i = l->waiting - kept; i < l->waiting; i++) kr_calls_line(l, &l->last[i % KR_CALLS_SHOWN]);
    kr_calls_write(l);
}

#if defined(__APPLE__)

/* On macOS, each function that calls another one keeps two addresses at the start of its part of the stack: that of
 * the same two of its caller, and where the caller goes on. */
static bool kr_calls_can_read(uintptr_t frame, uintptr_t stack_end) {
    return frame > 0 && frame % sizeof(void*) == 0 && (stack_end == 0 || frame + 2u * sizeof(void*) <= stack_end);
}

static void kr_calls_walk(KrCallList* l, uintptr_t frame, uintptr_t stack_end) {
    /* A handler for signals has a stack of its own. */
    if (frame > stack_end) stack_end = 0;
    while (kr_calls_can_read(frame, stack_end)) {
        const uintptr_t* saved = (const uintptr_t*)frame;
        if (saved[1] == 0) break;
        (void)kr_calls_at(l, saved[1], true);
        if (saved[0] <= frame) break;
        frame = saved[0];
    }
}

KR_LISTS void kr_calls_list(const void* at, uintptr_t stack_end) {
    KrCallList l;
    if (!kr_calls_begin(&l, at)) return;
    kr_calls_walk(&l, (uintptr_t)__builtin_frame_address(0), stack_end);
    kr_calls_finish(&l);
}

/* The stack is full, and `context` says where. */
KR_LISTS void kr_calls_list_overflow(const void* context, uintptr_t stack_end) {
    KrCallList l;
    if (!kr_calls_begin(&l, NULL)) return;
    const ucontext_t* c = (const ucontext_t*)context;
#if defined(__aarch64__)
    uintptr_t pc = (uintptr_t)__darwin_arm_thread_state64_get_pc(c->uc_mcontext->__ss);
    uintptr_t frame = (uintptr_t)__darwin_arm_thread_state64_get_fp(c->uc_mcontext->__ss);
#else
    uintptr_t pc = (uintptr_t)c->uc_mcontext->__ss.__rip;
    uintptr_t frame = (uintptr_t)c->uc_mcontext->__ss.__rbp;
#endif
    uint32_t far = kr_calls_at(&l, pc, false);
    /* At its start, a function hasn't written the two addresses yet. */
#if defined(__aarch64__)
    uintptr_t back = (uintptr_t)__darwin_arm_thread_state64_get_lr(c->uc_mcontext->__ss);
    bool is_start = far != KR_HAS_CALLED;
#else
    uintptr_t sp = (uintptr_t)c->uc_mcontext->__ss.__rsp;
    bool is_start = far <= 1u && kr_calls_can_read(sp, stack_end);
    uintptr_t back = is_start ? ((const uintptr_t*)sp)[far] : 0;
#endif
    if (is_start && kr_calls_can_read(frame, stack_end) && ((const uintptr_t*)frame)[1] != back) {
        (void)kr_calls_at(&l, back, true);
    }
    kr_calls_walk(&l, frame, stack_end);
    kr_calls_finish(&l);
}

#else

#if defined(KR_CLEANS_UP)
static _Unwind_Reason_Code kr_calls_step(struct _Unwind_Context* at, void* list) {
    int is_here = 0;
    uintptr_t pc = _Unwind_GetIPInfo(at, &is_here);
    if (pc == 0) return _URC_END_OF_STACK;
    (void)kr_calls_at((KrCallList*)list, pc, !is_here);
    return _URC_NO_REASON;
}
#endif

KR_LISTS void kr_calls_list(const void* at, uintptr_t stack_end) {
    (void)stack_end;
    KrCallList l;
    if (!kr_calls_begin(&l, at)) return;
#if defined(KR_CLEANS_UP)
    _Unwind_Backtrace(kr_calls_step, &l);
#elif defined(__GLIBC__)
    /* Such a program has only one thread. As long as nothing writes to this, it needs no memory. */
    static void* found[64 * 1024];
    int count = backtrace(found, (int)(sizeof(found) / sizeof(found[0])));
    for (int i = 0; i < count; i++) (void)kr_calls_at(&l, (uintptr_t)found[i], true);
#endif
    kr_calls_finish(&l);
}

/* Both ways above also lead from the handler of a signal to the function that ran out of stack. */
KR_LISTS void kr_calls_list_overflow(const void* context, uintptr_t stack_end) {
#if !defined(KR_CLEANS_UP)
    /* `backtrace` can load a library, and that needs memory. If the stack ended inside of `malloc`, it would wait for
     * itself. So this shows nothing if the stack ended outside of the program. */
    extern const char __executable_start[] __attribute__((weak, visibility("hidden")));
    extern const char __etext[] __attribute__((weak, visibility("hidden")));
    const ucontext_t* c = (const ucontext_t*)context;
#if defined(__aarch64__)
    uintptr_t pc = (uintptr_t)c->uc_mcontext.pc;
#elif defined(__x86_64__)
    uintptr_t pc = (uintptr_t)c->uc_mcontext.gregs[REG_RIP];
#else
#error "this needs arm64 or x86-64"
#endif
    if (pc < (uintptr_t)__executable_start || pc >= (uintptr_t)__etext) return;
#endif
    (void)context;
    kr_calls_list(NULL, stack_end);
}

#endif
