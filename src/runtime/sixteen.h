/* ---- 16 bytes at once ----
 *
 * For the check of UTF-8 and for `std/bytes`. In a large program, only the runtime and the part with the library have this. */

static inline uint64_t kr_utf8_word(const uint8_t* p) {
    uint64_t w;
    memcpy(&w, p, sizeof(w));
#if __BYTE_ORDER__ == __ORDER_BIG_ENDIAN__
    w = __builtin_bswap64(w); /* the first byte is always the lowest */
#endif
    return w;
}

#if defined(__aarch64__) || defined(__x86_64__)
#define KR_UTF8_FAST 1
typedef uint8_t KrBytes16 __attribute__((vector_size(16)));

#if defined(__aarch64__)
#define KR_UTF8_CODE KR_UNUSED

static inline bool kr_utf8_can(void) { return true; }

KR_UTF8_CODE static inline KrBytes16 kr_utf8_pick(KrBytes16 table, KrBytes16 at) {
    KrBytes16 out;
    __asm__("tbl %0.16b, {%1.16b}, %2.16b" : "=w"(out) : "w"(table), "w"(at));
    return out;
}
#else
#include <cpuid.h>
#define KR_UTF8_CODE KR_UNUSED __attribute__((target("ssse3")))
typedef char KrChars16 __attribute__((vector_size(16)));

/* Nearly every x86-64 processor since 2006 has the instruction for the tables. */
static inline bool kr_utf8_can(void) {
    static int can; /* 0 until somebody has looked, then 1 for no and 2 for yes */
    int known = __atomic_load_n(&can, __ATOMIC_RELAXED);
    if (KR_UNLIKELY(known == 0)) {
        unsigned a, b, c, d;
        known = __get_cpuid(1, &a, &b, &c, &d) && (c & bit_SSSE3) != 0 ? 2 : 1;
        __atomic_store_n(&can, known, __ATOMIC_RELAXED);
    }
    return known == 2;
}

KR_UTF8_CODE static inline KrBytes16 kr_utf8_pick(KrBytes16 table, KrBytes16 at) {
    return (KrBytes16)__builtin_ia32_pshufb128((KrChars16)table, (KrChars16)at);
}
#endif

KR_UTF8_CODE static inline KrBytes16 kr_utf8_load(const uint8_t* p) {
    KrBytes16 v;
    memcpy(&v, p, sizeof(v));
    return v;
}

/* Whether one of the bits is set that `bits` has in each byte. */
KR_UTF8_CODE static inline bool kr_utf8_any(KrBytes16 v, uint64_t bits) {
    uint64_t w[2];
    memcpy(w, &v, sizeof(w));
    return ((w[0] | w[1]) & bits) != 0;
}

KR_UTF8_CODE static inline bool kr_utf8_none(KrBytes16 mistakes) { return !kr_utf8_any(mistakes, UINT64_MAX); }

/* The bytes from `i` on, fewer than 16, with zeros behind them. The text has at least 16. These are its last 16 bytes, moved to
 * the front. A copy of so few bytes would take longer. */
KR_UTF8_CODE static inline KrBytes16 kr_utf8_rest(const uint8_t* p, size_t i, size_t len) {
    static const uint8_t places[32] = {0,   1,   2,   3,   4,   5,   6,   7,   8,   9,   10,  11,  12,  13,  14,  15,
                                       255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255};
    return kr_utf8_pick(kr_utf8_load(p + len - 16), kr_utf8_load(places + 16 - (len - i)));
}
#endif
/* ---- */
